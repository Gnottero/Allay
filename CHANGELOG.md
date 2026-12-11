# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com), and the
project follows [Semantic Versioning](https://semver.org).

## [Unreleased]

### Added
- Android: a Quick Settings tile turns Allay on and off, like Bluetooth. On
  stays on after a reboot, from the first unlock, and while on a silent
  notification shows it.
- Android: a settings screen, opened from the app icon or by long-pressing the
  tile. The phone pairs with a computer running `allay pair` by comparing the
  6-digit code; paired devices can be renamed and removed, and the history is
  shown.
- Android: while on, the phone receives files, folders and text into
  Download. Paired devices are let in without asking and their transfers
  resume after an interruption; progress shows in a notification.
  "Visible for 10 minutes" on the Allay notification lets unpaired devices
  ask, with Accept and Reject. Received text has Copy and, for a web link,
  Open.
- Android: pairing can also be started from the computer: tap "Wait for a
  computer" on the phone, then run `allay pair ADDRESS` on the computer.
- Android: while on, the phone announces itself on the local network, so
  `allay nearby` and `allay send` by name find it. Only paired devices can
  tell it is this phone, unless it is visible. The settings screen marks
  paired devices that are nearby and lists visible ones, looking only while
  it is shown.
- Android: send from the share sheet: files, photos, links and text, to one
  or several paired devices at once, even while Allay is off. Paired devices
  appear as direct share targets; Allay itself asks whom to send to. Progress
  and the result show in a notification, and a cut send resumes when the same
  thing is shared again.

### Changed
- A device name that differs from another only by characters that reorder
  text is treated as the same name, so it gets a number added.
- When a sender's connection is cut, "Transfer failed" says so in plain
  words, and tells whether sending again continues, instead of showing the
  TLS library's error.
- When a paired device cannot be reached, the message asks whether Allay is
  on there, instead of naming `allay daemon` and `allay receive`.

### Fixed
- Android: some phones drop the signal that tells Allay it was updated, so it
  stayed off. Opening Allay now turns it back on if it was left on.
- Android: the settings screen no longer crashes when Android reopens it
  after closing Allay in the background.

## [0.1.0] - 2026-12-09

The first version: Linux to Linux.

### Added
- `allay send` and `allay receive`: transfer files and folders over TLS 1.3 to a
  receiver identified by its fingerprint.
- `allay pair`, `allay devices` and `allay forget`: paired devices are accepted
  without questions, others only when the receiver is `--visible`.
- Sending by device name: mDNS discovery that only paired devices can
  recognise, and an address book that also works over a VPN.
- `allay nearby` and `allay address`.
- Interrupted transfers between paired devices continue where they stopped.
- `allay send <device> --text` sends a snippet or a link.
- `allay daemon` receives in the background, controlled with `allay status`,
  `visible`, `accept` and `reject`.
- Desktop notifications from the service: Reject and Accept for unpaired
  devices, and news of what arrived or failed.
- A tray icon for the service: its state, waiting requests with Reject and
  Accept, and a switch to be visible for 10 minutes.
- Received text can be copied, and opened if it is a web link, from its
  notification or the tray.
- `allay send --pick` chooses the device in rofi, fuzzel, wofi or zenity, and
  context menu entries for Dolphin and GNOME Files use it.
- `allay history` lists what was sent and received.
- A systemd user service that starts with the graphical session, and an install
  guide.
- The tray icon shows the progress of files being sent or received.
- `allay doctor` looks for common problems: the service, the session, missing
  tools, the firewall, discovery and whether paired devices answer.
- Sending to several devices at once, with `allay send --to A --to B` or by
  choosing several in rofi or zenity.

[Unreleased]: https://github.com/Gnottero/Allay/compare/v0.1...HEAD
[0.1.0]: https://github.com/Gnottero/Allay/releases/tag/v0.1
