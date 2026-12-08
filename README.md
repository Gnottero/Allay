# Allay

Send files, folders and text between your Android phone and Linux computers,
nearby or far away. Written in Rust to stay small and fast.

> **Status: early development.** Linux computers can be paired and send files to
> each other from the command line. There are no releases yet, so build from
> source.

See the [project plan](docs/PLAN.md) for the design and roadmap, and
[CONTRIBUTING.md](CONTRIBUTING.md) to take part.

## Usage

### Pair two computers, once

```sh
allay pair                  # on one
allay pair 192.168.1.20     # on the other, with the first one's address
```

Both show a six digit code. Answer `y` on each only if the codes are the same.

### Send

```sh
allay receive --dir ~/Downloads              # on the receiver
allay send 192.168.1.20 photos/ report.pdf   # on the sender
```

Paired devices are accepted without questions. Existing files are never
overwritten, and symbolic links inside folders are skipped.

### Without pairing

Start the receiver with `--visible`, which for 10 minutes asks you about offers
from unpaired devices. The sender passes the fingerprint the receiver printed:

```sh
allay send --fingerprint <fingerprint> 192.168.1.20 report.pdf
```

`allay devices` lists paired devices and `allay forget <name>` removes one. Keys
and the device list are kept in `~/.local/share/allay` (or `$ALLAY_HOME`).

Current limits:

- Devices are reached by address; discovery by name is not there yet.
- Pairing is one way to remember an address: only the device that ran
  `allay pair <address>` shows it in `allay devices`.
- The port (47657, TCP) must be allowed by the receiver's firewall.
- Interrupted transfers start again from the beginning. If the receiver is
  killed outright, a hidden `.allay-partial-*` folder may remain.

## Planned for 1.0

- Files and folders, with resume after interruption
- Text and links
- Automatic discovery on the local network
- Long distance over a VPN you already use (Tailscale, WireGuard, ...)
- Offline transfer with no shared network
- Encrypted, with paired devices and approved guests
- On Android, a Quick Settings toggle and share-sheet targets
- On Linux, a small background service with notifications and tray

## Build from source

You need [rustup](https://rustup.rs), which installs the pinned toolchain itself,
and a C compiler.

```sh
cargo build --release
./target/release/allay --version
```

## Licence

Licensed under either [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at
your option.
