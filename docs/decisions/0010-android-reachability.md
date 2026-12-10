# 0010: Keeping the phone reachable

Status: accepted

## Context
The phone has to accept a transfer while locked, until the user turns Allay
off. The spike (#56) used a Kotlin-only TCP listener in a `connectedDevice`
foreground service, on one real phone (Android 14, arm64) whose maker ships an
aggressive power manager, plus an Android 17 emulator.

## Results
- **Tile.** `startForegroundService` straight from `TileService.onClick` is
  refused on API 34 (`ForegroundServiceStartNotAllowedException`), even
  unlocked, on a real tap. It works through an invisible activity opened with
  `startActivityAndCollapse`, which then starts the service. Turning off can
  be done in the tile itself.
- **Saved state.** After a force-stop the saved "on" flag lies (service dead,
  tile still on). The app must check whether the service is running.
- **Boot.** The maker's power manager skips `BOOT_COMPLETED` by default. With
  only the battery exemption it was deferred and had not started after 15
  minutes. With the vendor's "app launch" setting on manual (all three
  switches) it starts about 2.5 minutes after boot. Nothing listens while
  locked after a reboot; reachable after the first unlock is accepted.
- **Network.** TCP answered over LAN and Tailscale, awake and in forced Doze
  with the screen off. `NsdManager` mDNS answered, in forced Doze 2 of 3
  queries.
- **Files.** In Download, `flock` fails with `ENOSYS`, for the shell user and
  for the app. It works in the app's private folder. `renameat2` with
  `NOREPLACE`, `create_new` and `statvfs` work.
- **Build.** `aws-lc-rs` builds for `aarch64-linux-android` (NDK r30, API 33).
  Core plus net as a stripped release cdylib: 1,831,752 bytes, without UniFFI
  and discovery. The APK limit is 10 MB.
- **Android 17 (emulator).** With targetSdk 37 and without
  `ACCESS_LOCAL_NETWORK`, `NsdManager.registerService` throws
  `SecurityException` (it kills the service) and an incoming TCP connection
  got no answer. With the permission granted both work.
- **Overnight, idle (8 hours, unplugged, locked, on Wi-Fi).** Asked once a
  minute over LAN and Tailscale, with the battery exemption and the vendor
  setting on and no Wi-Fi lock. LAN answered 476 of 481 times, Tailscale 478
  of 481. Each miss was a single minute; the longest gap was 140 seconds. The
  service never restarted. The phone was in light Doze nearly all night but
  never entered deep Doze on its own, probably because it has no
  significant-motion sensor. Deep Doze was only tested forced, and briefly.
  The whole phone used about 1% of its battery an hour.

## Decision
- A `connectedDevice` foreground service, started from the tile through an
  invisible activity, and from a boot receiver.
- The app checks whether the service really runs instead of trusting its saved
  state.
- Onboarding sends the user to the vendor's app-launch setting and the battery
  exemption, and says the phone is reachable after the first unlock.
- No Wi-Fi lock: the phone stayed reachable overnight without one.
- Declare `ACCESS_LOCAL_NETWORK` and `CHANGE_WIFI_MULTICAST_STATE`, and handle
  a refused permission without killing the service.
- The staging journal and its lock live in the app's private storage, because
  `flock` does not work in Download (#61).
  *Changed in #61:* the journal stays in the staging folder. Where `flock` is
  not supported, the lock is held inside the process instead: on the phone only
  the app writes there. This needs no second folder.

## Consequences
Reachability depends on a vendor setting the app cannot change for the user.
Before #61, `staging.rs` never resumed and never cleaned up on Android.

Not tested: a whole night in deep Doze (it needs a phone that enters it on its
own), whether the vendor setting is enough without the battery exemption,
Android 15 foreground-service limits on `connectedDevice`, the tile
while the phone is locked, a VPN interface on Android 17, outgoing connections
and mDNS browsing on Android 17, and a real Android 17 phone.
