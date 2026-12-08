# Allay

Send files, folders and text between your Android phone and Linux computers,
nearby or far away. Written in Rust to stay small and fast.

> **Status: early development.** There is nothing to install yet.

See the [project plan](docs/PLAN.md) for the design and roadmap, and
[CONTRIBUTING.md](CONTRIBUTING.md) to take part.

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

You need [rustup](https://rustup.rs); it installs the pinned toolchain itself.

```sh
cargo build --release
./target/release/allay --version
```

## Licence

Licensed under either [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at
your option.
