#!/usr/bin/env bash
# Enforce the startup and idle-memory budgets with the median of several runs to absorb CI noise.
set -euo pipefail

if [[ $# -lt 1 || $# -gt 2 ]]; then
    echo "Usage: $0 <snaptern-binary> [runs]" >&2
    exit 2
fi

binary=$1
runs=${2:-5}
results=()
# One discarded warm-up run fills the page cache and Mesa's shader cache. Without a GPU, Mesa
# compiles OpenGL shaders in software (~500 ms); real drivers cache them after the first launch too.
timeout 30s "$binary" --startup-probe > /dev/null 2>&1 || true
for ((i = 1; i <= runs; i++)); do
    output=$(timeout 30s "$binary" --startup-probe 2>&1) || {
        status=$?
        printf '%s\n' "$output" >&2
        echo "::error::snaptern --startup-probe failed with exit status $status" >&2
        exit "$status"
    }
    line=$(grep -E '^startup_ms=[0-9.]+ rss_mb=[0-9.]+( anon_mb=[0-9.]+)?$' <<< "$output") || {
        printf '%s\n' "$output" >&2
        echo "::error::Expected 'startup_ms=<number> rss_mb=<number>' from --startup-probe" >&2
        exit 1
    }
    echo "run $i: $line"
    results+=("$line")
done

python3 - "${results[@]}" <<'PY'
import os
import re
import statistics
import sys

STARTUP_MS = 200
RSS_MB = 60

# anon_mb (private memory) excludes shared libraries such as Mesa llvmpipe on GPU-less runners.
samples = [dict((k, float(v)) for k, v in re.findall(r"(\w+)=([0-9.]+)", line)) for line in sys.argv[1:]]
startup = statistics.median(s["startup_ms"] for s in samples)
metric = "anon_mb" if all("anon_mb" in s for s in samples) else "rss_mb"
rss = statistics.median(s[metric] for s in samples)
label = "Idle private memory" if metric == "anon_mb" else "Idle RSS"
summary = (
    f"| Metric | Median of {len(samples)} | Budget |\n|---|---:|---:|\n"
    f"| Start to first frame (warm caches) | {startup:.1f} ms | < {STARTUP_MS} ms |\n"
    f"| {label} ({metric}) | {rss:.1f} MB | < {RSS_MB} MB |\n"
)
print(summary)
if path := os.environ.get("GITHUB_STEP_SUMMARY"):
    with open(path, "a") as f:
        f.write("### Startup budgets\n\n" + summary)

failures = []
if startup >= STARTUP_MS:
    failures.append(f"median startup {startup:.1f} ms exceeds {STARTUP_MS} ms")
if rss >= RSS_MB:
    failures.append(f"median {label.lower()} {rss:.1f} MB exceeds {RSS_MB} MB")
for failure in failures:
    print(f"::error::{failure}")
sys.exit(1 if failures else 0)
PY
