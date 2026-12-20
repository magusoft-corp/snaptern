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
    if [[ $target == *-windows-msvc ]]; then
        # Git Bash process startup dominates dozens of separate grep calls.
        # Match the flags and name at the start of one line, never its description.
        local pattern=$'\n'"[[:blank:]]+[^[:space:]]+[[:blank:]]+$name([[:space:]]|$)"
        if [[ $'\n'$listing =~ $pattern ]]; then return; fi
        echo "Missing FFmpeg entry: $name" >&2
        exit 1
    fi
    if ! grep -Eq "^[[:space:]]+[^[:space:]]+[[:space:]]+$name([[:space:]]|$)" <<< "$listing"; then
        echo "Missing FFmpeg entry: $name" >&2
        exit 1
    fi
}

check_entries() {
    local listing name
    listing=$("$ffmpeg" -hide_banner "-$1")
    shift
    for name in "$@"; do require_entry "$listing" "$name"; done
}

# Starting the large static executables is expensive on Windows. The
# capability lists are independent, and every check must succeed.
pids=()
check() {
    if [[ $target == *-windows-msvc ]]; then
        "$@" &
        pids+=("$!")
    else
        "$@"
    fi
}

check "$ffmpeg" -version
check "$ffprobe" -version
# BtbN's Windows ARM64 build disables libvpx; WebM uses AV1 (SVT-AV1) there.
webm_video=libvpx-vp9
if [[ $target == aarch64-pc-windows-msvc ]]; then
    webm_video=libsvtav1
fi
check check_entries encoders libx264 "$webm_video" libopus aac gif mov_text webvtt
check check_entries decoders aac opus vorbis mp3 flac pcm_s16le subrip
check check_entries demuxers mp3 ogg flac wav srt
filters=(palettegen paletteuse atempo aformat volume afade adelay amix asetnsamples asplit
    sidechaincompress afftdn alimiter loudnorm anullsrc)
if [[ $target == *-windows-msvc ]]; then filters+=(ddagrab); fi
check check_entries filters "${filters[@]}"
check check_entries devices "$device"

if [[ $target == *-windows-msvc ]]; then
    status=0
    for pid in "${pids[@]}"; do wait "$pid" || status=1; done
    exit "$status"
fi
