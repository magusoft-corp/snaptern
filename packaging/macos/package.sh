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
        ditto "$app" "$tmp/disk/Snaptern.app"
        ln -s /Applications "$tmp/disk/Applications"
        hdiutil create -volname Snaptern -srcfolder "$tmp/disk" -format UDZO "$tmp/Snaptern.dmg"
        mv "$tmp/Snaptern.dmg" "$output.dmg"
        ;;
    *) echo "Unsupported macOS package format: $format" >&2; exit 2 ;;
esac
