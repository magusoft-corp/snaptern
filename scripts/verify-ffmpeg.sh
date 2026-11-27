#!/usr/bin/env bash
set -euo pipefail

target=$1
runtime=$2
case "$target" in
    *-linux-gnu) suffix=; device=x11grab ;;
    *-apple-darwin) suffix=; device=avfoundation ;;
    *-windows-msvc) suffix=.exe; device=gdigrab ;;
    *) echo "Unsupported target: $target" >&2; exit 2 ;;
esac
ffmpeg=$runtime/ffmpeg$suffix
ffprobe=$runtime/ffprobe$suffix

require_entry() {
    local listing=$1 name=$2
    if ! grep -Eq "^[[:space:]]+[^[:space:]]+[[:space:]]+$name([[:space:]]|$)" <<< "$listing"; then
        echo "Missing FFmpeg entry: $name" >&2
        exit 1
    fi
}

"$ffmpeg" -version
"$ffprobe" -version
encoders=$("$ffmpeg" -hide_banner -encoders)
for name in libx264 libvpx-vp9 libopus aac gif; do
    require_entry "$encoders" "$name"
done
filters=$("$ffmpeg" -hide_banner -filters)
for name in palettegen paletteuse; do
    require_entry "$filters" "$name"
done
devices=$("$ffmpeg" -hide_banner -devices)
require_entry "$devices" "$device"
if [[ $target == *-windows-msvc ]]; then
    require_entry "$filters" ddagrab
fi
