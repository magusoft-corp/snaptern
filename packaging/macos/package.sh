#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 3 ]]; then
    echo "Usage: $0 <dmg|zip> <Snaptern.app> <output-prefix>" >&2
    exit 2
fi

format=$1
app=$2
output=$3
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

case "$format" in
    zip)
        ditto -c -k --keepParent "$app" "$tmp/Snaptern.zip"
        mv "$tmp/Snaptern.zip" "$output.zip"
        ;;
    dmg)
        mkdir "$tmp/disk"
        # Compress the signed files themselves so macOS can preserve that layout
        # on install. An APFS clone would skip compression of the original files.
        ditto --noclone --hfsCompression "$app" "$tmp/disk/Snaptern.app"
        codesign --verify --deep --strict "$tmp/disk/Snaptern.app"
        ln -s /Applications "$tmp/disk/Applications"
        # hdiutil intermittently fails with "Resource busy" on hosted runners.
        for attempt in 1 2 3; do
            hdiutil create -volname Snaptern -srcfolder "$tmp/disk" -format UDZO -ov "$tmp/Snaptern.dmg" && break
            if [[ $attempt == 3 ]]; then exit 1; fi
            sleep 10
        done
        hdiutil verify "$tmp/Snaptern.dmg"
        mv "$tmp/Snaptern.dmg" "$output.dmg"
        ;;
    *) echo "Unsupported macOS package format: $format" >&2; exit 2 ;;
esac
