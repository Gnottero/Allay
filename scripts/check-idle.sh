#!/bin/sh
# Start the service and fail if it uses more memory than allowed while idle.
set -eu
cd "$(dirname "$0")/.."

budget=${MAX_IDLE_KB:-10000}
cargo build --release --locked -p allay-cli
allay=${CARGO_TARGET_DIR:-target}/release/allay

work=$(mktemp -d)
mkdir "$work/in"
trap 'kill "${pid:-}" 2>/dev/null || true; rm -rf "$work"' EXIT
ALLAY_HOME=$work/state "$allay" daemon --dir "$work/in" --port 0 >"$work/log" &
pid=$!
# Let discovery start and settle.
sleep 10

rss=$(awk '/^VmRSS:/ { print $2 }' "/proc/$pid/status")
echo "idle memory: $rss kB (maximum $budget)"
[ "$rss" -le "$budget" ]

# Stopping it is normal, not a failure, and leaves no socket behind.
kill -TERM "$pid"
wait "$pid"
[ ! -e "$work/state/control.sock" ]
