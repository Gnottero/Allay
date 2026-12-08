#!/bin/sh
# Transfer a large file between two allay processes over loopback and report
# throughput and peak memory. Fails below MIN_MBPS or above MAX_RSS_KB.
set -eu
cd "$(dirname "$0")/.."

size_mb=${SIZE_MB:-2000}
min_mbps=${MIN_MBPS:-500}
max_rss_kb=${MAX_RSS_KB:-30000}

cargo build --release --locked -q -p allay-cli
allay="${CARGO_TARGET_DIR:-target}/release/allay"

# A RAM disk keeps the disk out of the measurement.
base=/dev/shm
[ -w "$base" ] || base=${TMPDIR:-/tmp}
work=$(mktemp -d "$base/allay-bench.XXXXXX")
receiver=
trap 'kill $receiver 2>/dev/null || true; rm -rf "$work"' EXIT
mkdir "$work/in" "$work/out"
dd if=/dev/urandom of="$work/in/data" bs=1000000 count="$size_mb" status=none

# Highest resident size of process $1, sampled while it runs.
peak() {
    best=0
    while now=$(awk '/^VmHWM:/ {print $2}' "/proc/$1/status" 2>/dev/null) && [ -n "$now" ]; do
        best=$now
        sleep 0.02
    done
    echo "$best"
}

ALLAY_DISCOVERY=off ALLAY_HOME="$work/receiver" "$allay" receive --once --yes --port 0 --dir "$work/out" >"$work/log" 2>&1 &
receiver=$!
while ! grep -q '^Fingerprint: ' "$work/log"; do sleep 0.05; done
port=$(sed -n 's/^Listening on port //p' "$work/log")
fingerprint=$(sed -n 's/^Fingerprint: //p' "$work/log")
peak "$receiver" >"$work/receiver-rss" &
sampler=$!

start=$(date +%s%N)
ALLAY_HOME="$work/sender" "$allay" send --fingerprint "$fingerprint" "127.0.0.1:$port" "$work/in/data" 2>/dev/null &
sender=$!
sender_rss=$(peak "$sender")
wait "$sender"
end=$(date +%s%N)
wait "$receiver"
wait "$sampler"
receiver_rss=$(cat "$work/receiver-rss")
cmp "$work/in/data" "$work/out/data"

mbps=$((size_mb * 1000000000 / (end - start)))
echo "throughput: $mbps MB/s (minimum $min_mbps)"
echo "peak memory: sender $sender_rss kB, receiver $receiver_rss kB (maximum $max_rss_kb)"
[ "$mbps" -ge "$min_mbps" ]
[ "$sender_rss" -le "$max_rss_kb" ]
[ "$receiver_rss" -le "$max_rss_kb" ]
