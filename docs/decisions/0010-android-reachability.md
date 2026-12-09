# 0010: Keeping the phone reachable

Status: draft. The overnight result is still missing (marked TODO below).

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
- **Overnight, idle (about 8 hours, unplugged, locked).** TODO: LAN and
  Tailscale answers and longest gap, whether Doze was reached, whether the
  service restarted, battery used.

## Decision
TODO: confirm after the overnight result. Proposed:
- A `connectedDevice` foreground service, started from the tile through an
  invisible activity, and from a boot receiver.
- The app checks whether the service really runs instead of trusting its saved
  state.
- Onboarding sends the user to the vendor's app-launch setting and the battery
  exemption, and says the phone is reachable after the first unlock.
- Declare `ACCESS_LOCAL_NETWORK` and `CHANGE_WIFI_MULTICAST_STATE`, and handle
  a refused permission without killing the service.
- The staging journal and its lock live in the app's private storage, because
  `flock` does not work in Download (#61).

## Consequences
Reachability depends on a vendor setting the app cannot change for the user.
`staging.rs` as written never resumes and never cleans on Android until #61
moves its journal.

Not tested: Android 15 foreground-service limits on `connectedDevice`, the tile
while the phone is locked, a VPN interface on Android 17, outgoing connections
and mDNS browsing on Android 17, and a real Android 17 phone.
