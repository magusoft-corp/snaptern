#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 ]]; then
    echo "Usage: $0 <target-triple> <dest>" >&2
    exit 2
fi

# shellcheck source-path=SCRIPTDIR source=download-verified.sh
source "$(dirname "$0")/download-verified.sh"
case "$1" in
    x86_64-unknown-linux-gnu) rid=linux-x64; libs=(libonnxruntime.so libonnxruntime_providers_shared.so) ;;
    aarch64-unknown-linux-gnu) rid=linux-arm64; libs=(libonnxruntime.so libonnxruntime_providers_shared.so) ;;
    x86_64-apple-darwin) rid=osx-x64; libs=(libonnxruntime.dylib) ;;
    aarch64-apple-darwin) rid=osx-arm64; libs=(libonnxruntime.dylib) ;;
    x86_64-pc-windows-msvc) rid=win-x64; libs=(onnxruntime.dll onnxruntime_providers_shared.dll) ;;
    aarch64-pc-windows-msvc) rid=win-arm64; libs=(onnxruntime.dll onnxruntime_providers_shared.dll) ;;
    *) echo "Unsupported target: $1" >&2; exit 2 ;;
esac

dest=$2
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
version=1.23.2
package=microsoft.ml.onnxruntime
# The microsoft/onnxruntime GitHub repository and release files return HTTP 404.
# Microsoft's official CPU package on NuGet contains the native libraries for all six targets.
url=https://api.nuget.org/v3-flatcontainer/$package/$version/$package.$version.nupkg
sha256=25fe172f7fcdf34f2b5b02c8b997f6b88abc282956849d4af4335af23d0c4e4a
download_verified "$url" "$tmp/ort.zip" "$sha256"

for lib in "${libs[@]}"; do
    unzip_member "$tmp/ort.zip" "runtimes/$rid/native/$lib" "$tmp/$lib"
done
unzip_member "$tmp/ort.zip" LICENSE "$tmp/LICENSE"
unzip_member "$tmp/ort.zip" ThirdPartyNotices.txt "$tmp/ThirdPartyNotices.txt"

mkdir -p "$dest/licenses/onnxruntime"
for lib in "${libs[@]}"; do
    install -m 755 "$tmp/$lib" "$dest/$lib"
done
install -m 644 "$tmp/LICENSE" "$tmp/ThirdPartyNotices.txt" "$dest/licenses/onnxruntime/"
