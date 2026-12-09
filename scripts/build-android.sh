#!/bin/sh
# Builds the Rust core for the phone and the Kotlin that calls it, then the APK.
# Needs cargo-ndk, JDK 21, ANDROID_HOME and ANDROID_NDK_HOME (NDK r30).
# Usage: scripts/build-android.sh [assembleDebug|assembleRelease]  (default release)
set -eu
cd "$(dirname "$0")/.."

lib=target/aarch64-linux-android/release/liballay_ffi.so
jni=android/app/src/main/jniLibs/arm64-v8a

cargo ndk -t arm64-v8a -P 33 build --release --locked -p allay-ffi
mkdir -p "$jni"
cp "$lib" "$jni/"
# The bindings are read from a library that keeps its symbols: the release one
# for the phone is stripped. The calls are the same on every platform.
cargo build --locked -p allay-ffi
rm -rf android/app/build/generated/uniffi
cargo run --locked -p allay-ffi --features bindgen --bin uniffi-bindgen -- \
    generate --library target/debug/liballay_ffi.so --language kotlin \
    --out-dir android/app/build/generated/uniffi
cd android
./gradlew --no-daemon "${1:-assembleRelease}"
