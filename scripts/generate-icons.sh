#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../assets/icons"
for size in 16 24 32 48 64 128 256 512 1024; do
    inkscape "$PWD/snaptern.svg" --export-width="$size" --export-filename="$PWD/snaptern-$size.png"
done

convert snaptern-{16,24,32,48,64,128,256}.png snaptern.ico

# Modern ICNS entries hold PNG streams. Encode both standard and Retina sizes.
python3 - <<'PY'
from pathlib import Path
from struct import pack

icons = {
    b"icp4": 16, b"icp5": 32, b"icp6": 64, b"ic07": 128,
    b"ic08": 256, b"ic09": 512, b"ic10": 1024,
    b"ic11": 32, b"ic12": 64, b"ic13": 256, b"ic14": 512,
}
chunks = bytearray()
for kind, size in icons.items():
    png = Path(f"snaptern-{size}.png").read_bytes()
    chunks.extend(pack(">4sI", kind, 8 + len(png)))
    chunks.extend(png)
Path("snaptern.icns").write_bytes(pack(">4sI", b"icns", 8 + len(chunks)) + chunks)
PY
