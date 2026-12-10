#!/bin/sh
# Fail if the release APK exceeds the 10 MB budget. Run scripts/build-android.sh first.
set -eu
cd "$(dirname "$0")/.."

budget=10000000
size=$(stat -c %s android/app/build/outputs/apk/release/app-release.apk)

echo "app-release.apk: $size bytes (budget $budget)"
[ "$size" -le "$budget" ]
