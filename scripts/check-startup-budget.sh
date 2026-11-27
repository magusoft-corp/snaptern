#!/usr/bin/env bash
set -euo pipefail

binary=$1
if output=$(timeout 20s "$binary" --startup-probe 2>&1); then
    printf '%s\n' "$output"
else
    status=$?
    printf '%s\n' "$output" >&2
    if grep -Eqi '(unknown|unrecognized|unexpected|unrecognised).{0,80}--startup-probe' <<< "$output"; then
        echo "::notice::Skipping startup budgets because the app has no --startup-probe flag yet"
        exit 0
    fi
    exit "$status"
fi

python3 - "$output" <<'PY'
import re
import sys

metrics = re.findall(r"^startup_ms=(\d+(?:\.\d+)?) rss_mb=(\d+(?:\.\d+)?)$", sys.argv[1], re.MULTILINE)
if len(metrics) != 1:
    sys.exit("Expected one --startup-probe line with startup_ms=<number> rss_mb=<number>")
startup_ms, rss_mib = map(float, metrics[0])
failures = []
if startup_ms > 200:
    failures.append(f"startup {startup_ms:g} ms exceeds 200 ms")
if rss_mib > 60:
    failures.append(f"idle RSS {rss_mib:g} MiB exceeds 60 MiB")
if failures:
    sys.exit("\n".join(failures))
PY
