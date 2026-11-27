#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 4 ]]; then
    echo "Usage: $0 <tar.gz|AppImage> <payload-dir> <output-prefix> <x86_64|aarch64>" >&2
    exit 2
fi

here=$(cd "$(dirname "$0")" && pwd)
format=$1
payload=$2
output=$3
arch=$4
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

case "$format" in
    tar.gz)
        name=$(basename "$output")
        mkdir "$tmp/$name"
        cp -a "$payload/." "$tmp/$name/"
        tar -C "$tmp" -czf "$tmp/package.tar.gz" "$name"
        mv "$tmp/package.tar.gz" "$output.tar.gz"
        ;;
    AppImage)
        # shellcheck source=../../scripts/download-verified.sh
        source "$here/../../scripts/download-verified.sh"
        case "$arch" in
            x86_64) sha=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0 ;;
            aarch64) sha=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158 ;;
            *) echo "Unsupported AppImage architecture: $arch" >&2; exit 2 ;;
        esac
        tool=$tmp/appimagetool
        url=https://github.com/AppImage/appimagetool/releases/download/1.9.1
        download_verified "$url/appimagetool-$arch.AppImage" "$tool" "$sha"
        chmod +x "$tool"

        appdir=$tmp/Snaptern.AppDir
        mkdir -p "$appdir/usr/bin" "$appdir/usr/share/applications"
        cp -a "$payload/." "$appdir/usr/bin/"
        install -m 755 "$here/AppRun" "$appdir/AppRun"
        desktop=com.magusoft.snaptern.desktop
        install -m 644 "$here/$desktop" "$appdir/usr/share/applications/$desktop"
        ln -s "usr/share/applications/$desktop" "$appdir/$desktop"
        for size in 16 32 48 64 128 256 512; do
            dir=$appdir/usr/share/icons/hicolor/${size}x${size}/apps
            mkdir -p "$dir"
            install -m 644 "$here/../../assets/icons/snaptern-$size.png" "$dir/com.magusoft.snaptern.png"
        done
        ln -s usr/share/icons/hicolor/256x256/apps/com.magusoft.snaptern.png "$appdir/com.magusoft.snaptern.png"
        ln -s com.magusoft.snaptern.png "$appdir/.DirIcon"

        # appimagetool fetches the static type2 runtime from AppImage/type2-runtime continuous.
        ARCH=$arch APPIMAGE_EXTRACT_AND_RUN=1 "$tool" --comp xz "$appdir" "$tmp/Snaptern.AppImage"
        mv "$tmp/Snaptern.AppImage" "$output.AppImage"
        ;;
    *) echo "Unsupported Linux package format: $format" >&2; exit 2 ;;
esac
