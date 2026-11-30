#!/bin/sh
# Builds and starts the Quick Share lab in this terminal (keyboard driven).
# The same lab is also on http://127.0.0.1:7878 (press w); --web runs without the terminal interface.
set -e
cd "$(dirname "$0")"
LAB=$(pwd)
mkdir -p .cache
if [ ! -x rqs-driver/target/release/rqs-driver ] && [ -z "$PROTOC" ] && ! command -v protoc >/dev/null; then
  if [ ! -x .cache/protoc/bin/protoc ]; then
    echo "Downloading protoc (needed to build the rquickshare reference engine)..."
    curl -sSLo .cache/protoc.zip https://github.com/protocolbuffers/protobuf/releases/download/v29.3/protoc-29.3-linux-x86_64.zip
    (cd .cache && rm -rf protoc && mkdir protoc && cd protoc && unzip -q ../protoc.zip)
  fi
  export PROTOC="$LAB/.cache/protoc/bin/protoc"
fi
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-6}
echo "Building the rquickshare reference engine (first time takes a few minutes)..."
(cd rqs-driver && CARGO_TARGET_DIR="$LAB/rqs-driver/target" cargo build --release -q)
echo "Building the lab..."
CARGO_TARGET_DIR="$LAB/target" cargo build --release -q
export QS_LAB_RQS="$LAB/rqs-driver/target/release/rqs-driver"
exec "$LAB/target/release/quickshare-lab" "$@"
