#!/usr/bin/env bash
set -euo pipefail

sudo apt-get update
sudo apt-get install -y --no-install-recommends \
    pkg-config clang libclang-dev libfontconfig1-dev libxkbcommon-dev \
    libxkbcommon-x11-dev libwayland-dev libx11-dev libx11-xcb-dev \
    libxcb1-dev libxcb-shape0-dev libxcb-xfixes0-dev libxcb-randr0-dev \
    libxcb-shm0-dev libxrandr-dev libxi-dev libxtst-dev libxdo-dev \
    libdbus-1-dev libpipewire-0.3-0 libgbm-dev \
    libegl-dev libgl-dev libgtk-3-dev libasound2-dev libpulse-dev libudev-dev xvfb xauth

# shellcheck source=/dev/null
source /etc/os-release
if [[ $VERSION_CODENAME != jammy ]]; then
    sudo apt-get install -y --no-install-recommends libpipewire-0.3-dev libspa-0.2-dev
    exit 0
fi

# pipewire-rs 0.10 needs PipeWire >= 1.0 headers, but Ubuntu 22.04 ships 0.3.48.
# Build against Ubuntu 24.04's headers and link the system 0.3.48 library, so the
# linker rejects any symbol that the 22.04 baseline does not export.
# shellcheck source-path=SCRIPTDIR source=download-verified.sh
source "$(dirname "$0")/download-verified.sh"
case "$(dpkg --print-architecture)" in
    amd64)
        mirror=http://archive.ubuntu.com/ubuntu
        pipewire_sha=c0b34ed6a34391a94c0711966dbea9b6b5a98758d88813824c05d6662e0b60c9
        spa_sha=6c99d162e23e13cacf8bc3edc312c60545281078398e52e34dc5ebb4209649dc ;;
    arm64)
        mirror=http://ports.ubuntu.com/ubuntu-ports
        pipewire_sha=98d109f570847e78247b3b90b778c689fb821af5a3962b3f99db332dd05170e8
        spa_sha=e7b5391f786a4fe793f242640dddc8aa20d3e3e25c48aad2c614d5053bec99d1 ;;
    *) echo "Unsupported architecture" >&2; exit 2 ;;
esac
arch=$(dpkg --print-architecture)
multiarch=$(dpkg-architecture -qDEB_HOST_MULTIARCH)
prefix=${PIPEWIRE_HEADERS_DIR:-${RUNNER_TEMP:-/tmp}/pipewire-1.0.5}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

rm -rf "$prefix"
for package in "libpipewire-0.3-dev $pipewire_sha" "libspa-0.2-dev $spa_sha"; do
    read -r name sha <<< "$package"
    download_verified "$mirror/pool/main/p/pipewire/${name}_1.0.5-1_$arch.deb" "$tmp/$name.deb" "$sha"
    dpkg-deb -x "$tmp/$name.deb" "$prefix"
done
libdir=$prefix/usr/lib/$multiarch
ln -sf "/usr/lib/$multiarch/libpipewire-0.3.so.0" "$libdir/libpipewire-0.3.so"
sed -i "s|^prefix=.*|prefix=$prefix/usr|" "$libdir/pkgconfig/"*.pc
# yeslogic-fontconfig-sys rebuilds, and all of Slint with it, when a link directory that
# pkg-config prints has changed, and apt changes the system one on every runner. The linker
# searches that directory anyway. fontconfig.pc also pulls in the flags of freetype2.pc.
for library in fontconfig freetype2; do
    sed "s|-L\${libdir} *||" "/usr/lib/$multiarch/pkgconfig/$library.pc" > "$libdir/pkgconfig/$library.pc"
done
pkg_config_path=$libdir/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}
PKG_CONFIG_PATH=$pkg_config_path pkg-config --modversion libpipewire-0.3
if [[ -n ${GITHUB_ENV:-} ]]; then
    echo "PKG_CONFIG_PATH=$pkg_config_path" >> "$GITHUB_ENV"
else
    echo "export PKG_CONFIG_PATH=$pkg_config_path"
fi
