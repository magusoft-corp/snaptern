"""Run Windows tests as Cargo links them, then finish the doctests and screenshots."""

import json
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path


CARGO = ["cargo", "--config", ".github/ci-windows.toml", "test", "--locked", "--workspace"]
# These two tests measure wall time. Run them serially after all other work.
TIMED = ["plain_trim_is_stream_copied", "cancel_removes_partial_output"]


def run_suite(artifact, *args, threads=3):
    directory = Path(artifact["manifest_path"]).parent
    name = f"{directory.name}/{artifact['target']['name']}"
    # Its process-wide allocation counter also sees libtest worker activity.
    if name == "render/compose":
        threads = 1
    result = subprocess.run(
        [artifact["executable"], f"--test-threads={threads}", *args],
        cwd=directory,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
    )
    # Keep diagnostics from each test binary together.
    sys.stdout.buffer.write(f"\nRunning {name}\n".encode() + result.stdout)
    sys.stdout.buffer.flush()
    return result.returncode


def render(app):
    output = Path(os.environ.get("SNAPTERN_SHOTS_DIR", "out")).resolve()
    result = subprocess.call(
        [app["executable"], "--ignored", "--exact", "shots::tests::screenshots"],
        cwd=Path(app["manifest_path"]).parent,
        env={**os.environ, "SNAPTERN_SHOTS_DIR": str(output)},
    )
    if result or not any(output.glob("*.png")):
        return 1
    # Keep successful screenshots available even if an unrelated suite fails.
    if "GITHUB_OUTPUT" in os.environ:
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as outputs:
            print("shots=true", file=outputs)
    return 0


def main():
    app = None
    pending = []
    tools = []
    media = None
    # The CLI integration tests can be linked before the binaries they invoke.
    required = {"snaptern-cli", "snaptern-mcp"}
    build = CARGO + ["--no-run", "--message-format=json-render-diagnostics"]
    with ThreadPoolExecutor(max_workers=3) as pool:
        with subprocess.Popen(build, stdout=subprocess.PIPE) as cargo:
            for line in cargo.stdout:
                item = json.loads(line)
                if item["reason"] != "compiler-artifact" or not item["executable"]:
                    continue
                target = item["target"]
                if not item["profile"]["test"]:
                    if "bin" in target["kind"]:
                        required.discard(target["name"])
                    if not required:
                        for test in tools:
                            pending.append(pool.submit(run_suite, test))
                        tools.clear()
                    continue
                directory = Path(item["manifest_path"]).parent.name
                if target["name"] == "snaptern" and "bin" in target["kind"]:
                    app = item
                if directory == "tools" and required:
                    tools.append(item)
                    continue
                args = []
                if directory == "media" and target["name"] == "media":
                    media = item
                    args.extend(["--exact", *(f"--skip={test}" for test in TIMED)])
                pending.append(pool.submit(run_suite, item, *args))
        if cargo.returncode:
            return cargo.returncode
        if tools or not media or not app:
            sys.exit("Incomplete Windows test build. Check the Cargo artifact list.")
        # Cargo's --no-run excludes rustdoc. Start it only once Cargo has exited.
        pending.append(pool.submit(subprocess.call, CARGO + ["--doc"]))
        shots = render(app)
    results = [job.result() for job in pending]
    results.append(run_suite(media, "--exact", *TIMED, threads=1))
    return int(bool(shots or any(results)))


if __name__ == "__main__":
    sys.exit(main())
