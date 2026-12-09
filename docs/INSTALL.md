# Installing Allay on Linux

There are no ready-made binaries yet, so Allay is built from source.

## 1. What you need

- [rustup](https://rustup.rs), which installs the pinned toolchain itself, and a
  C compiler.
- For copying received text, `wl-copy` (from `wl-clipboard`, for Wayland). For
  opening links, `xdg-open` (from `xdg-utils`).
- For choosing a device without a terminal: `rofi`, `fuzzel`, `wofi` or `zenity`.

## 2. Build and install

```sh
git clone https://github.com/Gnottero/Allay.git
cd Allay
cargo build --release
install -Dm755 target/release/allay ~/.local/bin/allay
```

`~/.local/bin` must be on your `PATH`. The commands below are run in the same
folder.

## 3. Open the firewall

Other devices need TCP port 47657, and UDP 5353 to find this one by themselves.
Skip this if you run no firewall. With `ufw`:

```sh
sudo ufw allow 47657/tcp
sudo ufw allow 5353/udp
```

With `firewalld`:

```sh
sudo firewall-cmd --permanent --add-port=47657/tcp
sudo firewall-cmd --permanent --add-service=mdns
sudo firewall-cmd --reload
```

## 4. Start the service with your session

If `allay daemon` or `allay receive` is running in a terminal, stop it first:
only one of them can use the port.

```sh
install -Dm644 dist/allay.service ~/.config/systemd/user/allay.service
systemctl --user daemon-reload
systemctl --user enable --now allay.service
allay status               # if it says not running, give it a second
```

It now starts each time you log in to your desktop, and stops when you log out.

```sh
systemctl --user status allay      # is it running
journalctl --user -u allay         # what it has done
systemctl --user restart allay
```

The journal names the files and devices involved, but never holds the text of a
message.

After several failed starts, as when something else held the port, systemd gives
up. Once the cause is gone, run `systemctl --user reset-failed allay` and start it
again.

### If it does not start at login

Desktops such as GNOME and KDE, and compositors started through `uwsm`, tell
systemd when the graphical session begins. Others do not, and then
`systemctl --user is-active graphical-session.target` says `inactive`. Start the
service from the compositor's own configuration instead, by having it run:

```sh
systemctl --user import-environment WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP
systemctl --user restart allay
```

### Receiving somewhere else

Files go to your download folder. To change that, run
`systemctl --user edit allay`, add these lines and restart the service. The empty
`ExecStart=` is needed.

```ini
[Service]
ExecStart=
ExecStart=%h/.local/bin/allay daemon --dir %h/Incoming
```

The folder must exist.

## 5. Pair your devices

Once the service runs on one computer:

```sh
allay pair                  # on that one
allay pair 192.168.1.20     # on the other, with the first one's address
```

## 6. Add "Send with Allay" to your file manager

In Dolphin (KDE):

```sh
install -Dm755 dist/allay-dolphin.desktop ~/.local/share/kio/servicemenus/allay.desktop
```

In Files (GNOME), where the entry is under **Scripts** and works in local folders:

```sh
install -Dm755 dist/allay-nautilus.sh ~/.local/share/nautilus/scripts/"Send with Allay"
```

Both entries must stay executable.

### Float the dialog on a tiling window manager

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

## When something does not work

Run `allay doctor` on both computers. It says what it finds and what to do.

## Updating

```sh
git pull
cargo build --release
install -Dm755 target/release/allay ~/.local/bin/allay
systemctl --user restart allay
```

## Removing

```sh
systemctl --user disable --now allay.service
rm ~/.config/systemd/user/allay.service ~/.local/bin/allay
rm -f ~/.local/share/kio/servicemenus/allay.desktop
rm -f ~/.local/share/nautilus/scripts/"Send with Allay"
systemctl --user daemon-reload
```

Your keys, paired devices and history stay in `~/.local/share/allay`. Delete that
folder to forget them too; the other devices then have to pair again.
