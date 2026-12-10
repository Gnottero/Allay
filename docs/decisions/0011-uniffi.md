# 0011: UniFFI for the Android bindings

Status: accepted

## Context
The Android app, in Kotlin, calls the Rust core. The plan named UniFFI for
generating the bindings. It is licensed MPL-2.0, which is file-level copyleft
and not in the licences `cargo-deny` allowed.

## Decision
Use UniFFI, as a dependency of `allay-ffi` only, and allow MPL-2.0 in
`deny.toml`. We do not modify it, so the MPL's duties stay with its own files,
which remain available at their source. Everything we write stays MIT OR
Apache-2.0. The Kotlin that UniFFI generates is output, not part of UniFFI.

`allay-ffi` is the one crate that may hold `unsafe` code, because the code UniFFI
generates needs it. It has its own lint table, as the workspace's cannot be
overridden. Only what the app calls goes through it, and it stays small.

The other choice was writing JNI by hand with the `jni` crate (MIT or Apache),
which avoids the licence but means more code to keep in step on both sides.

## Consequences
An APK shipped with UniFFI inside must tell recipients where its source can be had (the MPL asks this of executables); the install guide in #65 does so. A new dependency
with another licence still needs its own check. The library built for the phone
is measured in CI (`scripts/check-ffi-size.sh`) against a budget of 3 MB.

The generated Kotlin needs JNA, which is dual-licensed LGPL-2.1 or Apache-2.0.
We use it under Apache-2.0.
