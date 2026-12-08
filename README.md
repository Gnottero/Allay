# Allay

Send files, folders and text between your Android phone and Linux computers,
nearby or far away. Written in Rust to stay small and fast.

> **Status: early development.** Files can be sent between two Linux computers
> from the command line. There are no releases yet, so build from source.

See the [project plan](docs/PLAN.md) for the design and roadmap, and
[CONTRIBUTING.md](CONTRIBUTING.md) to take part.

## Usage

On the computer that receives:

```sh
allay receive --dir ~/Downloads
```

It prints a fingerprint. On the computer that sends, use it with the receiver's
address:

```sh
allay send --fingerprint <fingerprint> 192.168.1.20 photos/ report.pdf
```

The receiver is asked before anything is stored. Existing files are never
overwritten, and symbolic links inside folders are skipped.

Current limits:

- The fingerprint changes every time `allay receive` starts.
- The sender is not authenticated yet: check the offer before accepting.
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
