# Contributing to Allay

## Workflow

1. **Start from an issue.** Open one if none exists. Bugs need steps to
   reproduce; features need a "done when" list.
2. **Branch from `main`** as `<type>/<issue>-<slug>`, for example
   `feat/12-resume`.
3. **Commit** with [Conventional Commits](https://www.conventionalcommits.org):
   `feat(net): resume interrupted transfers`. One logical change per commit,
   each one building and passing tests. Explain why in the body when it is not
   obvious.
4. **Open a pull request** that says `Closes #n`, what changed and how it was
   tested. Keep it small.
5. **CI must pass.** Pull requests are rebase-merged to keep history linear.

## Checks to run first

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
./scripts/check-size.sh
```

The tests start a private D-Bus bus, so they need `dbus-daemon` installed.

## Android

The app is in `android/`. `scripts/build-android.sh` builds the Rust core for the
phone, generates the Kotlin that calls it and builds the APK. It needs
`cargo-ndk`, JDK 21, `ANDROID_HOME` and `ANDROID_NDK_HOME` (NDK r30).
`scripts/check-apk-size.sh` then checks the 10 MB budget.

## Fuzzing

The decoders, the path check and the handling of received text are fuzzed. This
needs a nightly toolchain and `cargo install cargo-fuzz`:

```sh
cd fuzz
cargo +nightly fuzz list
mkdir -p corpus/path
cargo +nightly fuzz run path corpus/path seeds/path -- -max_total_time=300
```

A crash leaves its input in `fuzz/artifacts/`. Shrink it with
`cargo +nightly fuzz tmin`, fix the cause and add the input as a unit test.

## Rules

- `allay-proto` and `allay-core` contain no platform code.
- A new dependency must be worth its size; say why in the pull request.
- No `unsafe` outside the Android bindings.
- Update the README and `CHANGELOG.md` when behaviour changes.
- Record significant choices in [docs/decisions](docs/decisions).

## Licence

Contributions are licensed under MIT OR Apache-2.0, like the project, without
additional terms.
