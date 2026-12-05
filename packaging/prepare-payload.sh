#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 4 ]]; then
    echo "Usage: $0 <snaptern-binary> <runtime-dir> <third-party-licenses> <payload-dir>" >&2
    echo "snaptern-cli and snaptern-mcp are taken from the directory of <snaptern-binary>." >&2
    exit 2
fi

repo=$(cd "$(dirname "$0")/.." && pwd)
binary=$1
runtime=$2
notices=$3
payload=$4

if [[ -e $payload ]]; then
    echo "Payload path already exists: $payload" >&2
    exit 1
fi
for model in det.onnx english.onnx english.txt latin.onnx latin.txt u2netp.onnx rvm.onnx; do
    test -s "$runtime/models/$model"
done
test -s "$notices"

mkdir -p "$payload"
cp -R "$runtime/." "$payload/"
# ffprobe is optional (the media crate falls back to ffmpeg) and as large as ffmpeg itself.
rm -f "$payload/ffprobe" "$payload/ffprobe.exe"
install -m 755 "$binary" "$payload/$(basename "$binary")"
# Automation front ends (docs/AUTOMATION.md) live next to the app binary.
exe=
if [[ $binary == *.exe ]]; then exe=.exe; fi
for tool in snaptern-cli snaptern-mcp; do
    install -m 755 "$(dirname "$binary")/$tool$exe" "$payload/$tool$exe"
done
install -m 644 "$repo/LICENSE" "$payload/LICENSE"
install -m 644 "$notices" "$payload/THIRD_PARTY_LICENSES"
mkdir -p "$payload/licenses/inter"
install -m 644 "$repo/crates/app/ui/fonts/Inter-LICENSE.txt" "$payload/licenses/inter/LICENSE.txt"
mkdir -p "$payload/licenses/models"
install -m 644 "$repo/packaging/models-LICENSE.txt" "$payload/licenses/models/LICENSE.txt"
install -m 644 "$repo/packaging/models-SOURCE.txt" "$payload/licenses/models/SOURCE.txt"
