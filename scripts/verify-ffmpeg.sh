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
# BtbN's Windows ARM64 build disables libvpx; WebM uses AV1 (SVT-AV1) there.
webm_video=libvpx-vp9
if [[ $target == aarch64-pc-windows-msvc ]]; then
    webm_video=libsvtav1
fi
encoders=$("$ffmpeg" -hide_banner -encoders)
for name in libx264 "$webm_video" libopus aac gif mov_text webvtt; do
    require_entry "$encoders" "$name"
done
decoders=$("$ffmpeg" -hide_banner -decoders)
for name in aac opus vorbis mp3 flac pcm_s16le subrip; do
    require_entry "$decoders" "$name"
done
demuxers=$("$ffmpeg" -hide_banner -demuxers)
for name in mp3 ogg flac wav srt; do
    require_entry "$demuxers" "$name"
done
filters=$("$ffmpeg" -hide_banner -filters)
for name in palettegen paletteuse atempo aformat volume afade adelay amix asetnsamples asplit \
    sidechaincompress afftdn alimiter loudnorm anullsrc; do
    require_entry "$filters" "$name"
done
devices=$("$ffmpeg" -hide_banner -devices)
require_entry "$devices" "$device"
if [[ $target == *-windows-msvc ]]; then
    require_entry "$filters" ddagrab
fi
