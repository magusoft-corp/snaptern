#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 3 ]]; then
    echo "Usage: $0 <payload-dir> <version> <Snaptern.app>" >&2
    exit 2
fi

here=$(cd "$(dirname "$0")" && pwd)
payload=$1
version=$2
app=$3
contents=$app/Contents
macos=$contents/MacOS
resources=$contents/Resources

mkdir -p "$macos" "$resources"
install -m 755 "$payload/snaptern" "$payload/snaptern-cli" "$payload/snaptern-mcp" "$payload/ffmpeg" \
    "$payload/libonnxruntime.dylib" "$macos/"
install -m 644 "$payload/LICENSE" "$payload/THIRD_PARTY_LICENSES" "$resources/"
cp -R "$payload/models" "$payload/licenses" "$resources/"
install -m 644 "$here/../../assets/icons/snaptern.icns" "$resources/"
install -m 644 "$here/Info.plist" "$contents/Info.plist"

/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString ${version%%[-+]*}" "$contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion ${version%%[-+]*}" "$contents/Info.plist"
plutil -lint "$contents/Info.plist"

# Sign each Mach-O explicitly (helpers first: signing the main executable checks the
# other code next to it), then seal the app bundle.
for file in "$macos/"*; do
    [ "$(basename "$file")" = snaptern ] || codesign --force --sign - "$file"
done
codesign --force --sign - "$macos/snaptern"
codesign --force --deep --sign - "$app"
codesign --verify --deep --strict "$app"
