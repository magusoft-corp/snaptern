"""Run each test binary as soon as Cargo links it, then finish the doctests and screenshots."""

import itertools
import json
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path


CONFIG = ".github/ci-windows.toml" if sys.platform == "win32" else ".github/ci.toml"
# Windows runs these as four jobs of about the same length.
PACKAGES = {
    "all": ["--workspace"],
    "app": ["--package=snaptern"],
    "media": ["--package=snaptern-media", "--package=snaptern-capture"],
    "libraries": [
        "--workspace",
        "--exclude=snaptern",
        "--exclude=snaptern-capture",
        "--exclude=snaptern-media",
        "--exclude=snaptern-raster",
        "--exclude=snaptern-tools",
        "--exclude=snaptern-ui",
    ],
    "tools": ["--package=snaptern-tools"],
}
SHARD = sys.argv[1] if len(sys.argv) > 1 else "all"
CARGO = ["cargo", "--config", CONFIG, "test", "--locked", *PACKAGES[SHARD]]
# One core stays with rustc, which is still compiling the app while the suites run.
WORKERS = max(1, (os.cpu_count() or 1) - 1)
DISPLAYS = itertools.count(100)
# These tests enforce wall-clock deadlines, including FFmpeg shutdown after
# raw video EOF. Run each alone after compilation, rendering and other tests.
# TIMED_CRATES says which of them each job must find.
TIMED = {
    "capture/snaptern_capture": [
        "record::args::tests::raw_video_eof_finalizes_both_audio_sources_and_their_mix",
        "record::args::tests::raw_video_keeps_recording_after_both_audio_sources_end",
    ],
    "capture/x11": [
        "pause_resume_concatenates_segments",
        "start_fails_fast_with_ffmpeg_error",
    ],
    "media/snaptern_media": ["process::tests::a_kill_handle_ends_a_blocked_read"],
    "media/compose_export": [
        "cancel_leaves_no_file",
        "camera_feed_streams_forward_and_reopens_on_jumps",
    ],
    "media/media": ["plain_trim_is_stream_copied", "cancel_removes_partial_output"],
    "media/process": ["quit_with_q_and_sigint"],
    "core/snaptern_core": ["motion::tests::ten_minute_timelines_build_quickly"],
    "render/references": ["backdrop_v2::timing"],
}
TIMED_CRATES = {
    "all": {"capture", "core", "media", "render"},
    "app": set(),
    "media": {"capture", "media"},
    "libraries": {"core", "render"},
    "tools": set(),
}


def suite_name(artifact):
    return f"{Path(artifact['manifest_path']).parent.name}/{artifact['target']['name']}"


def display():
    """A private X server, so suites that grab the screen or send keys never meet."""
    if sys.platform != "linux":
        return []
    # Xvfb resets when its last client leaves and drops whoever connects meanwhile.
    screen = "-screen 0 1280x1024x24 -noreset"
    return ["xvfb-run", f"--server-num={next(DISPLAYS)}", f"--server-args={screen}"]


def run_suite(artifact, *args, threads=WORKERS):
    directory = Path(artifact["manifest_path"]).parent
    name = suite_name(artifact)
    # Its process-wide allocation counter also sees libtest worker activity.
    if name == "render/compose":
        threads = 1
    result = subprocess.run(
        [*display(), artifact["executable"], f"--test-threads={threads}", *args],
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
    expected = {name for name in TIMED if name.split("/")[0] in TIMED_CRATES[SHARD]}
    app = None
    pending = []
    tools = []
    timed = {}
    # The CLI integration tests can be linked before the binaries they invoke.
    required = {"snaptern-cli", "snaptern-mcp"}
    build = CARGO + ["--no-run", "--message-format=json-render-diagnostics"]
    with ThreadPoolExecutor(max_workers=WORKERS) as pool:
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
                name = suite_name(item)
                if name in TIMED:
                    timed[name] = item
                    args.extend(["--exact", *(f"--skip={test}" for test in TIMED[name])])
                pending.append(pool.submit(run_suite, item, *args))
        if cargo.returncode:
            return cargo.returncode
        if tools or timed.keys() != expected or bool(app) != (SHARD in ("all", "app")):
            sys.exit("Incomplete test build. Check the Cargo artifact list.")
        # Cargo's --no-run excludes rustdoc. Start it only once Cargo has exited.
        # Starting rustdoc for every crate is slow on Windows, and doctests do not
        # depend on the platform.
        if sys.platform != "win32":
            pending.append(pool.submit(subprocess.call, CARGO + ["--doc"]))
        shots = render(app) if app else 0
    results = [job.result() for job in pending]
    for name, artifact in timed.items():
        results.append(run_suite(artifact, "--exact", *TIMED[name], threads=1))
    return int(bool(shots or any(results)))


if __name__ == "__main__":
    sys.exit(main())
