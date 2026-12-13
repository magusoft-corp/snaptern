#!/usr/bin/env bash
# CI and release use the same verified Lite runtime. The three downloads
# write disjoint files. Reap every job even if one of them fails.
set -euo pipefail
target=$1
dest=$2
scripts=$(dirname "$0")

(
    "$scripts/fetch-ffmpeg.sh" "$target" "$dest"
    "$scripts/verify-ffmpeg.sh" "$target" "$dest"
) &
ffmpeg=$!
"$scripts/fetch-onnxruntime.sh" "$target" "$dest" &
ort=$!
"$scripts/fetch-models.sh" lite "$dest/models" &
models=$!

status=0
for pid in "$ffmpeg" "$ort" "$models"; do
    wait "$pid" || status=1
done
exit "$status"
