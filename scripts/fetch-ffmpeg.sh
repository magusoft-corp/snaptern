#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 ]]; then
    echo "Usage: $0 <target-triple> <dest>" >&2
    exit 2
fi

# shellcheck source-path=SCRIPTDIR source=download-verified.sh
source "$(dirname "$0")/download-verified.sh"
target=$1
dest=$2
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# BtbN retains end-of-month releases for two years. Update before Oct 2028.
tag=autobuild-2026-10-31-12-59
build=ffmpeg-n8.1.3-27-g8dca1586f4
case "$target" in
    x86_64-unknown-linux-gnu)
        archive=$build-linux64-gpl-8.1.tar.xz
        hash=41e9c565594c390622cf968d82fa4135d9e9a11d06c1515644288cbc844e3380 ;;
    aarch64-unknown-linux-gnu)
        archive=$build-linuxarm64-gpl-8.1.tar.xz
        hash=a08c0ee6e1c4e02139344b303002dcc7c37cf125d639f1fbd15dabee40fcb525 ;;
    x86_64-pc-windows-msvc)
        archive=$build-win64-gpl-8.1.zip
        hash=401dffcf14c301082e1fc03b0bc876b92ea676bfc521fc56e80a1537d137034f ;;
    aarch64-pc-windows-msvc)
        archive=$build-winarm64-gpl-8.1.zip
        hash=40029da82e02abf0d12491e23666e710b7a8943d13501594cf38e6135b95efba ;;
    x86_64-apple-darwin)
        mac_build=amd64/1783018342_8.1.2
        ffmpeg_hash=a52ef43883f44c219766d4b3bdde4e635b35465d0b704c01c3a0566b59775df9
        ffprobe_hash=5408ca588c8c72b0dde3afe676d0a7acf25ef97e55ae6eba5c7bede1cda42695 ;;
    aarch64-apple-darwin)
        mac_build=arm64/1783011502_8.1.2
        ffmpeg_hash=ef1aa60006c7b77ce170c1608c08d8e4ba1c30c5746f2ac986ded932d0ac2c3c
        ffprobe_hash=c39787f4af7a3932502d2d48db6f6feaaa836b48a73ef78c32cc3285df61dfaf ;;
    *)
        echo "Unsupported target: $target" >&2
        exit 2 ;;
esac

suffix=
if [[ $target == *-apple-darwin ]]; then
    url=https://ffmpeg.martin-riedl.de/download/macos/$mac_build
    download_verified "$url/ffmpeg.zip" "$tmp/ffmpeg.zip" "$ffmpeg_hash"
    download_verified "$url/ffprobe.zip" "$tmp/ffprobe.zip" "$ffprobe_hash"
    unzip_member "$tmp/ffmpeg.zip" ffmpeg "$tmp/ffmpeg"
    unzip_member "$tmp/ffprobe.zip" ffprobe "$tmp/ffprobe"
    cat > "$tmp/SOURCE.txt" <<SOURCE
FFmpeg 8.1.2 (GPL-3.0-or-later)
Binary build: $url
FFmpeg source: https://ffmpeg.org/releases/ffmpeg-8.1.2.tar.xz
Build details: https://ffmpeg.martin-riedl.de/info/detail/macos/$mac_build
Build scripts: https://git.martin-riedl.de/ffmpeg/build-script
SOURCE
else
    url=https://github.com/BtbN/FFmpeg-Builds/releases/download/$tag/$archive
    download_verified "$url" "$tmp/$archive" "$hash"
    if [[ $archive == *.zip ]]; then
        suffix=.exe
        root=${archive%.zip}
        for name in ffmpeg ffprobe; do
            unzip_member "$tmp/$archive" "$root/bin/$name.exe" "$tmp/$name.exe"
        done
        unzip_member "$tmp/$archive" "$root/LICENSE.txt" "$tmp/LICENSE.txt"
    else
        root=${archive%.tar.xz}
        tar -xJf "$tmp/$archive" --directory "$tmp" \
            "$root/bin/ffmpeg" "$root/bin/ffprobe" "$root/LICENSE.txt"
        mv "$tmp/$root/bin/"{ffmpeg,ffprobe} "$tmp/"
        mv "$tmp/$root/LICENSE.txt" "$tmp/"
    fi
    cat > "$tmp/SOURCE.txt" <<SOURCE
FFmpeg n8.1.3-27-g8dca1586f4 (BtbN static GPL build)
Binary build: $url
FFmpeg source: https://github.com/FFmpeg/FFmpeg/tree/8dca1586f4
Build scripts and library sources: https://github.com/BtbN/FFmpeg-Builds/tree/$tag
SOURCE
fi

mkdir -p "$dest/licenses/ffmpeg"
for name in ffmpeg ffprobe; do
    install -m 755 "$tmp/$name$suffix" "$dest/$name$suffix"
done
install -m 644 "$tmp/SOURCE.txt" "$dest/licenses/ffmpeg/SOURCE.txt"
if [[ -f $tmp/LICENSE.txt ]]; then
    install -m 644 "$tmp/LICENSE.txt" "$dest/licenses/ffmpeg/LICENSE.txt"
else
    # The macOS ZIPs only contain the executables. FFmpeg is built with --enable-version3.
    install -m 644 "$(dirname "$0")/../LICENSE" "$dest/licenses/ffmpeg/LICENSE.txt"
fi
