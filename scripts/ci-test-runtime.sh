#!/usr/bin/env bash
# Fetch FFmpeg, ONNX Runtime and the Lite models for a CI job and point Snaptern at them.
set -euo pipefail

if [[ $# != 1 ]]; then
    echo "Usage: $0 <target-triple>" >&2
    exit 2
fi

target=$1
scripts=$(cd "$(dirname "$0")" && pwd)
runtime="$RUNNER_TEMP/snaptern-runtime"
if [[ -f $runtime/complete ]]; then
    echo "Using the cached runtime"
elif [[ $RUNNER_OS == Windows ]]; then
    bash "$scripts/fetch-windows-runtime.sh" "$target" "$runtime"
    touch "$runtime/complete"
else
    "$scripts/fetch-ffmpeg.sh" "$target" "$runtime"
    "$scripts/verify-ffmpeg.sh" "$target" "$runtime"
    "$scripts/fetch-onnxruntime.sh" "$target" "$runtime"
    "$scripts/fetch-models.sh" lite "$runtime/models"
fi
case "$RUNNER_OS" in
    Windows)
        runtime=$(cygpath -am "$runtime")
        suffix=.exe
        ort=onnxruntime.dll
        ;;
    macOS) suffix=; ort=libonnxruntime.dylib ;;
    Linux) suffix=; ort=libonnxruntime.so ;;
    *) echo "Unsupported runner OS: $RUNNER_OS" >&2; exit 2 ;;
esac
{
    echo "SNAPTERN_FFMPEG=$runtime/ffmpeg$suffix"
    echo "SNAPTERN_FFPROBE=$runtime/ffprobe$suffix"
    echo "SNAPTERN_MODELS=$runtime/models"
    echo "ORT_DYLIB_PATH=$runtime/$ort"
} >> "$GITHUB_ENV"
echo "$runtime" >> "$GITHUB_PATH"
