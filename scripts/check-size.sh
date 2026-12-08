#!/bin/sh
# Build the release binary and fail if it exceeds the size budget.
set -eu
cd "$(dirname "$0")/.."

budget=5000000
cargo build --release --locked -p wisp-cli
size=$(stat -c %s "${CARGO_TARGET_DIR:-target}/release/wisp")

echo "wisp: $size bytes (budget $budget)"
[ "$size" -le "$budget" ]
