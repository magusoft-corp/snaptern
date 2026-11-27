#!/usr/bin/env bash
set -euo pipefail

sudo apt-get update
sudo apt-get install -y --no-install-recommends \
    pkg-config clang libclang-dev libfontconfig1-dev libxkbcommon-dev \
    libxkbcommon-x11-dev libwayland-dev libx11-dev libx11-xcb-dev \
    libxcb1-dev libxcb-shape0-dev libxcb-xfixes0-dev libxcb-randr0-dev \
    libxcb-shm0-dev libxrandr-dev libxi-dev libxtst-dev libxdo-dev \
    libdbus-1-dev libpipewire-0.3-dev libspa-0.2-dev libgbm-dev \
    libegl-dev libgl-dev libgtk-3-dev libasound2-dev libudev-dev ffmpeg xvfb xauth
