#!/bin/sh
# Starts the release APK on the connected device or emulator and checks it
# stays up and shows the core's answer. CI builds the APK but never ran it, so
# a crash on start (R8 stripping what JNA reads) went unnoticed. Then turns
# Allay on and off with real taps on the Quick Settings tile.
set -eu
cd "$(dirname "$0")/.."
apk=android/app/build/outputs/apk/release/app-release.apk
app=io.github.gnottero.allay

# An emulator that was just started takes a while before it can install.
adb wait-for-device
until [ "$(adb shell getprop sys.boot_completed | tr -d '\r')" = 1 ]; do sleep 2; done

adb install -r -g "$apk" > /dev/null
adb logcat -c
adb shell am start -W -n "$app/.MainActivity" > /dev/null
sleep 5

# What is on screen. A dump fails while the screen still moves, and would leave
# the last one in place, so the old one goes first.
screen() {
    adb shell rm -f /sdcard/ui.xml
    for _ in 1 2 3 4 5; do
        adb shell uiautomator dump /sdcard/ui.xml > /dev/null 2>&1 && break
        sleep 1
    done
    adb shell cat /sdcard/ui.xml | grep -oE '<node [^>]*>'
}
# Taps the middle of the first thing on screen with the attribute $1.
tap() {
    bounds=$(screen | grep -F "$1" |
        head -1 | grep -oE 'bounds="[^"]*"' | grep -oE '[0-9]+' | tr '\n' ' ')
    [ -n "$bounds" ] || { echo "FAIL: nothing on screen called $1"; exit 1; }
    set -- $bounds
    adb shell input tap $((($1 + $3) / 2)) $((($2 + $4) / 2))
    sleep 3
}

# The app offers its tile on start, unless it is already there.
if screen | grep -q 'text="Add tile"'; then tap 'text="Add tile"'; fi

adb shell pidof "$app" > /dev/null || { echo "FAIL: the app is not running"; adb logcat -d -b crash; exit 1; }
if adb logcat -d -b crash | grep -q "$app"; then
    echo "FAIL: the app crashed"; adb logcat -d -b crash; exit 1
fi
if ! screen | grep -q "Allay core"; then
    echo "FAIL: the screen does not show the core version"; exit 1
fi
echo "ok: the app starts and the core answers"

# Opens Quick Settings. Asked while it is still closing, it may not open.
shade() {
    for _ in 1 2 3 4 5; do
        adb shell cmd statusbar expand-settings
        sleep 2
        screen | grep -q 'text="Display brightness"' && return
    done
    echo "FAIL: Quick Settings does not open"; exit 1
}
# Opens Quick Settings, on the page that holds the Allay tile, and taps it.
tap_tile() {
    shade
    # Swipes are for a 1080 x 2400 screen, like CI's emulator (profile pixel_6).
    for _ in 1 2 3; do
        screen | grep -q 'content-desc="Allay"' && break
        adb shell input swipe 900 900 150 900 300
        sleep 2
    done
    # The tile, not the notification, which shows the name as text.
    tap 'content-desc="Allay"'
    adb shell cmd statusbar collapse
}
# What the tile shows when Quick Settings opens: 2 is on, 1 is off.
tile() {
    shade
    adb shell dumpsys activity service com.android.systemui/.SystemUIService QSTileHost |
        grep -m1 "spec=custom($app/.Toggle)" | grep -oE ',state=[0-9]' | cut -d= -f2
    adb shell cmd statusbar collapse
}
running() {
    adb shell dumpsys activity services "$app/.Reachable" | grep -q 'isForeground=true.*types=0x00000010'
}
expect() { # $1 on or off, $2 what happened
    if [ "$1" = on ]; then want=2; running || { echo "FAIL: not running after $2"; exit 1; }
    else want=1; ! running || { echo "FAIL: still running after $2"; exit 1; }; fi
    # After a force-stop the tile first has to start in a new process.
    for _ in 1 2 3; do [ "$(tile)" = "$want" ] && return; done
    echo "FAIL: the tile does not show $1 after $2"; exit 1
}

tap_tile; expect on "a tap"
tap_tile; expect off "a second tap"
tap_tile; expect on "a third tap"
# The saved choice still says on, but the tile must show what really runs.
adb shell am force-stop "$app"
expect off "a force-stop"
tap_tile; expect on "a tap after the force-stop"
# Opening the app turns Allay back on when the saved choice says on (#77).
adb shell am force-stop "$app"
adb shell am start -W -n "$app/.MainActivity" > /dev/null
sleep 3
adb shell input keyevent HOME
expect on "opening the app after a force-stop"
# An update keeps Allay on.
adb install -r -g "$apk" > /dev/null
sleep 5
expect on "an update"
tap_tile; expect off "the last tap"
echo "ok: the tile turns Allay on and off"
