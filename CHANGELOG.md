# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com), and the
project follows [Semantic Versioning](https://semver.org).

## [Unreleased]

### Added
- `allay send` and `allay receive`: transfer files and folders over TLS 1.3 to a
  receiver identified by its fingerprint.
- `allay pair`, `allay devices` and `allay forget`: paired devices are accepted
  without questions, others only when the receiver is `--visible`.
