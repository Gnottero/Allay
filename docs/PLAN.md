# Allay project plan

## Context
Allay is an open-source, AirDrop-like tool to send files, folders, documents and text between an Android phone and Linux PCs, near or far. It is written in Rust with a small footprint and high throughput as first-class goals. This plan records the interview decisions and the build order.

The reference desktop is Linux with a Wayland compositor, a StatusNotifierItem tray, a freedesktop notification daemon, a dmenu-style launcher and Dolphin. Some notification daemons (dunst, for one) show no clickable buttons, so Accept/Reject and Copy/Open must also be available from the tray menu and `allay accept` / `allay reject`.

## Decisions
| Topic | Decision |
|---|---|
| Platforms | Linux and Android 13+. Windows, macOS and iOS are out of scope |
| Interface | Linux: daemon + CLI, notifications, tray, launcher picker. Android: a background service you toggle like Bluetooth, written in Kotlin on the Rust core |
| Long distance | Over a VPN the user already runs (Tailscale, WireGuard, ...). No built-in relay or NAT traversal |
| Remote lookup | Remembered addresses of paired devices, plus manual hostnames |
| Nearby | Same LAN, and true offline (BLE + temporary hotspot), added after LAN is solid |
| Protocol | Own protocol |
| Trust | Paired devices are accepted automatically, guests need approval, everything is encrypted |
| 1.0 features | Files and folders, resume, text/links/clipboard, OS share integration, history, multi-send |
| Incoming text | Notification with Copy and Open; the clipboard never changes without a tap |
| Phone receiving | A Quick Settings toggle. On means reachable until you turn it off, including after a reboot |
| Licence / release | MIT OR Apache-2.0; GitHub Releases (Linux binaries + signed APK) |
| Workflow | Claude implements; the maintainer reviews, tests on real devices and merges |

**Non-goals for 1.0:** clipboard sync, LocalSend compatibility, built-in P2P, AUR/F-Droid/Play, a desktop GUI window.

## Android experience: a system feature, not an app
Everyday use never requires opening Allay.

| You want to | You do |
|---|---|
| Turn Allay on or off | Tap the Allay tile in Quick Settings (first run offers to add it) |
| Send a file, photo or link | Share sheet, with paired devices listed directly as share targets |
| Receive | Paired devices just arrive, with progress in a notification; guests get Accept / Reject |
| Be visible to everyone for 10 minutes | A button on the Allay notification |
| Pair, rename, remove devices, see history | Long-press the tile, which opens one small settings screen |

Limits set by Android, which Allay cannot remove:
- It is still an installed package, with an icon in the app drawer (it opens the same settings screen). A true built-in toggle would need to be part of the OS.
- While on, a background service must declare a notification. Allay keeps it silent and minimal.
- You will be asked once for permissions and to exempt Allay from battery optimisation.

While off, no Allay service runs and nothing listens. Sharing *from* the phone still works, starting the service just for that transfer.

## Targets (proposed numbers, measured in CI where possible)
- Daemon idle: < 10 MB RSS. During a transfer: < 30 MB, independent of file size.
- `allay` release binary < 5 MB; arm64 APK < 10 MB.
- At least 110 MB/s on wired gigabit between two PCs. Loopback benchmark at least 500 MB/s.

## Architecture
```
crates/
  allay-proto   messages and framing, no I/O (fuzzed)
  allay-core    transfer engine, pairing, trust store, resume, history
  allay-net     TCP + TLS, mDNS, address book
  allay-service the service engine (asking, receiving, sending, pairing, history) behind Ui and Platform traits
  allay-linux   notifications, tray, clipboard; later BlueZ + NetworkManager
  allay-cli     the single `allay` binary (daemon and client subcommands)
  allay-ffi     UniFFI bindings for Android
android/       Kotlin: foreground service, tile, share targets, notifications, settings screen (Compose)
docs/          PROTOCOL.md, SECURITY.md, decision records
```
`allay-core` reaches the platform only through traits (discovery, storage, user prompts), so Linux, Android and tests plug in their own.

### Specs
- **Runtime:** tokio (current-thread, minimal features).
- **Transport:** TCP + TLS 1.3 (rustls, ring), one pipelined stream per session so many small files don't each cost a round trip. Chosen over QUIC for size and CPU cost; kept behind a trait.
- **Encoding:** CBOR via `minicbor` (optional fields can be added safely). Version negotiated by ALPN (`allay/1`) plus capability flags.
- **Identity:** per-device keypair and self-signed certificate; paired peers are pinned by public key fingerprint (mutual TLS).
- **Pairing:** QR code (fingerprint, addresses, one-time secret), or a 6-digit comparison code. The code uses commit-then-reveal nonces bound to the TLS session, so a man in the middle can't brute-force a match.
- **Discovery:** mDNS (`mdns-sd` on Linux, `NsdManager` on Android). Default visibility is paired-only, advertising a random nonce plus a keyed tag only paired devices recognise. "Everyone for 10 minutes" also shows the device name.
- **Remote:** fixed listening port; peers' LAN and VPN addresses are saved at pairing and on each connection, then tried in parallel.
- **Resume and integrity:** partial files kept with state; the sender checks a BLAKE3 hash of the existing prefix before continuing; each file ends with a full hash.
- **Receiver safety:** reject path traversal, absolute paths and unsafe symlinks; check free space; never overwrite (rename instead); write to a temp file then rename; limit guest request rate and size.
- **Local control:** CLI and tray talk to the daemon over a Unix socket in `$XDG_RUNTIME_DIR`.
- **History:** append-only JSON lines file (no SQLite).
- **Desktop:** `ksni` tray, D-Bus notifications, `allay send --pick` via rofi, fuzzel or wofi, a `.desktop` "Send with Allay" entry, systemd user unit.
- **Offline:** BLE finds the peer and exchanges encrypted hotspot credentials; one side opens a temporary hotspot, the other joins; the normal protocol runs over it. Linux uses `bluer` + NetworkManager D-Bus; Android uses `LocalOnlyHotspot` / `WifiNetworkSpecifier`.

## Roadmap
Each milestone ends with something you can run, and a review before the next.

| # | Delivers | Done when |
|---|---|---|
| M0 Foundations | rustup, git repo, workspace, licences, README, CI (fmt, clippy, tests, `cargo-deny`, size check); check the project name for clashes | CI is green on an empty binary |
| M1 First transfer | CLI send/receive of files and folders to a given address, TLS, path safety, progress. Receiving is manual accept only | Folder arrives byte-identical; benchmark meets the speed target |
| M2 Trust and discovery | Identity, pairing, guests, mDNS, address book, resume, text messages | Two PCs pair; a killed transfer resumes; transfer works over Tailscale |
| M3 Linux daemon | Daemon, socket, notifications, tray, clipboard actions, picker, history, multi-send, systemd unit | Daily use without a terminal; idle RAM and size targets met. Tag `v0.1` |
| M4 Android | SDK/NDK, `cargo-ndk`, UniFFI. First a spike: a service that stays reachable with the screen off and after reboot. Then tile, share targets, notifications, settings screen, QR pairing | PC can send to a locked phone with the toggle on; both directions work on LAN and Tailscale without opening the app; battery use measured over a day; APK under 10 MB. Tag `v0.2` |
| M5 Offline | First a small spike proving BLE + hotspot on real hardware, then the integration | Transfer works with the router off |
| M6 1.0 | Protocol and security docs, security review, signed releases, install guide | `v1.0.0` on GitHub Releases |

## Development workflow
Work is tracked in GitHub issues and delivered through reviewed pull requests. See [CONTRIBUTING.md](../CONTRIBUTING.md).

## Maintainability
- Small crates with one job; platform code never leaks into `proto` or `core`.
- `docs/PROTOCOL.md` is updated with every wire change; golden-byte tests catch accidental breaks.
- A short decision record for each significant choice.
- Pinned toolchain (`rust-toolchain.toml`), committed `Cargo.lock`, Dependabot, `cargo-deny` for licences and advisories.
- A new dependency must justify its size (`cargo-bloat`).
- Semantic versioning, changelog, `unsafe` forbidden except in the FFI crate.

## Risks
- **Offline mode** depends on adapter and phone support. Joining a hotspot drops a laptop's current Wi-Fi for the duration. The M5 spike decides the final design.
- **Always-reachable phone** is the main Android risk. Doze and some manufacturers' battery managers can delay or kill the service. The foreground-service type also matters: some have daily time limits or cannot start at boot (`dataSync` on Android 15, to my knowledge; `connectedDevice` is the candidate). The M4 spike settles this on a real phone.
- **Size targets** could be strained by D-Bus and UI libraries. CI measures from M0 so growth shows immediately.
- **Firewalls** may block the port or mDNS; add a `allay doctor` command in M3.

## Verification
- Unit tests per crate; fuzzing of the decoder and of path handling.
- Integration tests running two peers on loopback: folders, many small files, large files, interrupted and resumed, malicious paths, wrong fingerprint.
- CI scripts for binary size, idle RSS and loopback throughput.
- Manual device checklist per milestone (PC to laptop, phone to PC, Tailscale, router off).
