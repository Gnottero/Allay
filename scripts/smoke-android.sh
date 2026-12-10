#!/bin/sh
# Starts the release APK on the connected device or emulator and checks it
# stays up and shows the core's answer. CI builds the APK but never ran it, so
# a crash on start (R8 stripping what JNA reads) went unnoticed.
set -eu
cd "$(dirname "$0")/.."
apk=android/app/build/outputs/apk/release/app-release.apk
app=io.github.gnottero.allay

# An emulator that was just started takes a while before it can install.
adb wait-for-device
until [ "$(adb shell getprop sys.boot_completed | tr -d '\r')" = 1 ]; do sleep 2; done

adb install -r "$apk" > /dev/null
adb logcat -c
adb shell am start -W -n "$app/.MainActivity" > /dev/null
sleep 5

adb shell pidof "$app" > /dev/null || { echo "FAIL: the app is not running"; adb logcat -d -b crash; exit 1; }
if adb logcat -d -b crash | grep -q "$app"; then
    echo "FAIL: the app crashed"; adb logcat -d -b crash; exit 1
fi
adb shell uiautomator dump /sdcard/ui.xml > /dev/null
if ! adb shell cat /sdcard/ui.xml | grep -q "Allay core"; then
    echo "FAIL: the screen does not show the core version"; exit 1
fi
echo "ok: the app starts and the core answers"
