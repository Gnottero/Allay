#!/bin/sh
# Cross-build the Rust core for the phone and fail if the library exceeds its
# budget. Needs cargo-ndk and ANDROID_NDK_HOME (NDK r30).
set -eu
cd "$(dirname "$0")/.."

# The whole APK must stay under 10 MB; the library is most of what is not Kotlin.
budget=3000000
cargo ndk -t arm64-v8a -P 33 build --release --locked -p allay-ffi
size=$(stat -c %s "${CARGO_TARGET_DIR:-target}/aarch64-linux-android/release/liballay_ffi.so")

echo "liballay_ffi.so: $size bytes (budget $budget)"
[ "$size" -le "$budget" ]
