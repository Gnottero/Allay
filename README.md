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
allay send laptop photos/ report.pdf         # on the sender, by device name
```

`allay devices` shows the names. On the same network the receiver is found
automatically. Elsewhere, Allay tries the addresses the two devices have told
each other, VPN ones included; you can add one yourself:

```sh
allay address laptop laptop.my-tailnet.ts.net
```

To send the same thing to several devices at once, name each with `--to`; every
other argument is then something to send:

```sh
allay send --to laptop --to desktop photos/ report.pdf
```

One that cannot be reached does not stop the others.

Send a link or a snippet the same way; it is printed on the receiver:

```sh
allay send laptop --text "https://example.org"
```

An address also works in place of a name. Paired devices are accepted without
questions. Existing files are never
overwritten, and symbolic links inside folders are skipped.

### Receive in the background

`allay daemon` receives into your download folder until you stop it, so there is
nothing to start before each transfer:

```sh
allay daemon                # or: allay daemon --dir ~/Incoming
allay status                # what it is doing
allay visible               # let unpaired devices ask, for 10 minutes
allay accept 1              # or: allay reject 1
```

It sends a desktop notification when something arrives or a transfer fails. A
request from an unpaired device comes with Reject and Accept, and `allay accept`
and `allay reject` always work too. Some notification servers, such as dunst, show
no buttons: there, open the notification's menu of actions (in dunst, middle
click by default, or whatever you bound to `context`). Clicking or dismissing a
notification never accepts anything by itself.

Text sent to it is shown in a notification and written to its output. The
notification has Copy, and Open when the text is a web link and nothing else; the
tray menu keeps the last five texts with the same two choices. Your clipboard
changes only when you choose Copy. Copying needs `wl-copy` (from `wl-clipboard`,
for Wayland) and opening needs `xdg-open`.

`allay pair` works while it runs.

The service also puts an icon in the system tray, if your panel has one. Its menu
shows what it is doing, switches visibility on and off, and has Reject and Accept
for each waiting request.

Set `ALLAY_NOTIFICATIONS=off` or `ALLAY_TRAY=off` to run without either.

### Send from the desktop

```sh
allay send --pick report.pdf photos/
```

This lists your paired devices in `rofi`, `fuzzel`, `wofi` or a `zenity` dialog
(the first one installed; on GNOME, `zenity`) and sends to the one you choose.
For several, mark each with Shift+Enter in `rofi` and then press Enter, which
sends to the marked ones only, or Ctrl+click them in `zenity`.
The outcome also arrives as a notification, so no terminal is needed.

A tiling window manager tiles the `zenity` dialog like any window, and a program
cannot ask otherwise. To float it, add a rule for its title:

```lua
-- Hyprland, Lua configuration
hl.window_rule({ name = "allay", match = { title = "^Send with Allay$" }, float = true, center = true })
```

```
# Sway
for_window [title="^Send with Allay$"] floating enable
```

For a "Send with Allay" entry in your file manager's context menu, install the
program, then the entry. Run these in the source folder, after building:

```sh
install -Dm755 target/release/allay ~/.local/bin/allay
```

In Dolphin (KDE):

```sh
install -Dm755 dist/allay-dolphin.desktop ~/.local/share/kio/servicemenus/allay.desktop
```

`~/.local/bin` must be on your `PATH`.

In Files (GNOME), where the entry is under **Scripts** and works in local folders:

```sh
install -Dm755 dist/allay-nautilus.sh ~/.local/share/nautilus/scripts/"Send with Allay"
```

Both entries must stay executable.

### History

```sh
allay history               # the latest 20 transfers
allay history --all
```

Each device keeps its own record of what it sent and received, including
transfers that failed. It holds device names, file names, sizes and the folder
files were saved in, but never the text of a message. Offers that were refused
because the device was unpaired are not recorded by the receiver. The record is
the `history` file next to your keys; delete it, and `history.1` if there is
one, to clear it. It is kept to about 2 MB.

### Without pairing

Start the receiver with `--visible`, which for 10 minutes asks you about offers
from unpaired devices. The sender passes the fingerprint the receiver printed:

```sh
allay send --fingerprint <fingerprint> 192.168.1.20 report.pdf
```

If a transfer between paired devices is interrupted, send the same thing again
and it continues where it stopped.

`allay nearby` lists what can be found on this network, `allay devices` lists
paired devices and `allay forget <name>` removes one. Keys
and the device list are kept in `~/.local/share/allay` (or `$ALLAY_HOME`).

Current limits:

- `allay receive` uses the same port as the service, so not both at once.
- Starting the service with your session comes later.
- The limit on connections from one address does not stop a device that uses many
  IPv6 addresses.
- A firewall on the receiver must allow TCP port 47657, and UDP 5353 for
  automatic discovery.
- Only transfers between paired devices can be resumed. Until then, or for 7
  days, the received part sits in a hidden `.allay-partial-*` folder.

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
