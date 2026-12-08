#!/bin/sh
# Build the release binary and fail if it exceeds the size budget.
set -eu
cd "$(dirname "$0")/.."

budget=5000000
cargo build --release --locked -p allay-cli
size=$(stat -c %s "${CARGO_TARGET_DIR:-target}/release/allay")

echo "allay: $size bytes (budget $budget)"
[ "$size" -le "$budget" ]
