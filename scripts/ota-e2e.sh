#!/usr/bin/env bash
# `pass` always succeeds, so `check && pass … || fail …` is a safe if/else here.
# shellcheck disable=SC2015
# End-to-end test of in-app updates on Linux against a local fake release feed: a real
# release is republished as version 9.9.9 and the build under test, installed as a
# tar.gz folder and as an AppImage, updates itself to it with `snaptern update`.
#
# Usage: OTA_KEY=test.key scripts/ota-e2e.sh BIN RELEASE.tar.gz RELEASE.AppImage
#   OTA_KEY  a throwaway minisign key that signs the fake release:
#            minisign -G -E -W -p test.pub -s test.key
#   BIN      the snaptern build under test (target/debug/snaptern), built with
#            SNAPTERN_TEST_UPDATE_KEY=/absolute/path/test.pub cargo build -p snaptern
#   RELEASE  a real Linux release for this CPU, e.g.
#            gh release download v0.5.0 -R magusoft-corp/snaptern -p 'Snaptern-0.5.0-linux-x64.*'
# Work files go to $OTA_TMP (default: a temporary folder). The relaunched app opens its
# window on a private Xvfb display; nothing touches the desktop or your settings.
set -uo pipefail

BIN=$(readlink -f "$1")
TARBALL=$(readlink -f "$2")
IMAGE=$(readlink -f "$3")
OTA_KEY=$(readlink -f "${OTA_KEY:?a throwaway minisign key, see the usage above}")
W=$(mktemp -d "${OTA_TMP:-${TMPDIR:-/tmp}}/snaptern-ota.XXXXXX")
NEW=9.9.9
case "$(uname -m)" in x86_64) ARCH=x64 ;; aarch64) ARCH=arm64 ;; *) echo "unsupported CPU"; exit 2 ;; esac
PKG=Snaptern-$NEW-linux-$ARCH
fails=0
pass() { echo "PASS $*"; }
fail() { echo "FAIL $*"; fails=$((fails + 1)); }
sign() { minisign -S -W -s "$OTA_KEY" -x "$1.minisig" -m "$1" > /dev/null || exit 2; }
sha() { sha256sum "$1" | cut -d' ' -f1; }
pids=()
# shellcheck disable=SC2329  # called by the EXIT trap
cleanup() {
    pkill -f "^$W/" 2>/dev/null
    kill "${pids[@]}" 2>/dev/null
    wait 2>/dev/null
}
trap cleanup EXIT

# --- The fake release: the real package republished as 9.9.9 -------------------------
mkdir -p "$W/feed" "$W/repack" "$W/home" "$W/tmp"
tar -xzf "$TARBALL" -C "$W/repack"
OLD_NAME=$(ls "$W/repack")
mv "$W/repack/$OLD_NAME" "$W/repack/$PKG"
tar -C "$W/repack" -czf "$W/feed/$PKG.tar.gz" "$PKG"
cp "$IMAGE" "$W/feed/$PKG.AppImage"
(cd "$W/feed" && sha256sum "$PKG.tar.gz" "$PKG.AppImage" > "Snaptern-$NEW-SHA256SUMS.txt")
SUMS=$W/feed/Snaptern-$NEW-SHA256SUMS.txt
sign "$SUMS"
cp "$SUMS" "$W/good-sums.txt"
NEW_APP_SHA=$(sha "$W/repack/$PKG/snaptern")
rm -rf "$W/repack"
PORT=$((20000 + RANDOM % 20000))
FEED=http://127.0.0.1:$PORT
python3 - "$W/feed" "$FEED" "$NEW" <<'PY'
import json, os, sys
feed, base, version = sys.argv[1:]
assets = [{"name": n, "size": os.path.getsize(os.path.join(feed, n)),
           "browser_download_url": f"{base}/{n}"} for n in sorted(os.listdir(feed))]
json.dump({"tag_name": "v" + version, "html_url": f"{base}/release", "draft": False,
           "prerelease": False, "body": "## What's Changed\n* Test release", "assets": assets},
          open(os.path.join(feed, "latest"), "w"))
PY
python3 -m http.server "$PORT" --bind 127.0.0.1 --directory "$W/feed" > "$W/feed.log" 2>&1 &
pids+=($!)
Xvfb ":$((PORT % 1000 + 200))" -screen 0 1280x800x24 > "$W/xvfb.log" 2>&1 &
pids+=($!)
DISPLAY_NUM=":$((PORT % 1000 + 200))"
sleep 1

# Private folders, no desktop, no notifications; the feed is the local server.
run() {
    env -u WAYLAND_DISPLAY DISPLAY="$DISPLAY_NUM" HOME="$W/home" USER=snaptern-ota TMPDIR="$W/tmp" \
        SNAPTERN_CONFIG_DIR="$W/home/config" SNAPTERN_DATA_DIR="$W/home/data" \
        SNAPTERN_CACHE_DIR="$W/home/cache" SNAPTERN_NO_NOTIFICATIONS=1 \
        SNAPTERN_UPDATE_URL="$FEED/latest" "$@"
}
# Waits until a process runs `$1` as its program (the relaunched app).
running() {
    for _ in $(seq 1 60); do
        for pid in $(pgrep -f -- "$1" 2>/dev/null); do
            [ "$(readlink "/proc/$pid/exe")" = "$2" ] && echo "$pid" && return 0
        done
        sleep 0.5
    done
    return 1
}

# --- 1. tar.gz folder ---------------------------------------------------------------
mkdir -p "$W/apps"
tar -xzf "$TARBALL" -C "$W/apps"
INSTALL=$W/apps/$OLD_NAME
cp "$BIN" "$INSTALL/snaptern"
BEFORE=$(sha "$INSTALL/snaptern")

out=$(run "$INSTALL/snaptern" update --check 2>&1)
echo "$out" | grep -q "Snaptern $NEW is available" && pass "check finds $NEW" || fail "check: $out"

# A checksum list that was altered after signing, and a signed one that doesn't match the
# package: refused, nothing changes.
refused() {
    out=$(run "$INSTALL/snaptern" update 2>&1)
    code=$?
    [ $code -ne 0 ] && echo "$out" | grep -q "$2" && pass "$1 refused" || fail "$1: $code $out"
    [ "$(sha "$INSTALL/snaptern")" = "$BEFORE" ] && pass "old version untouched" || fail "binary changed"
    leftover=$(find "$W/apps" -maxdepth 1 -name '*snaptern-update*' -print -quit)
    [ -n "$leftover" ] && fail "staging left behind: $leftover" || pass "no staging left behind"
}
sed -i "s/^[0-9a-f]\{8\}/00000000/" "$SUMS"
refused "altered checksum list" "don't match their signature"
sign "$SUMS"
refused "checksum mismatch" "published checksum"
cp "$W/good-sums.txt" "$SUMS"
sign "$SUMS"

# The real update, then Snaptern opens again (the new version's window, on Xvfb).
out=$(run "$INSTALL/snaptern" update --open 2>&1)
code=$?
echo "$out" | sed 's/^/    /' | tail -4
[ $code -eq 0 ] && pass "update finished" || fail "update exit $code"
[ "$(sha "$INSTALL/snaptern")" = "$NEW_APP_SHA" ] && pass "folder holds the new version" || fail "folder not updated"
[ -x "$INSTALL/snaptern-mcp" ] && [ -s "$INSTALL/models/det.onnx" ] && [ -x "$INSTALL/ffmpeg" ] \
    && pass "bundled tools and models replaced together" || fail "bundle incomplete"
echo "    installed: $("$INSTALL/snaptern" --version 2>&1)"
pid=$(running "^$INSTALL/snaptern\$" "$INSTALL/snaptern") \
    && pass "relaunched $INSTALL/snaptern (pid $pid)" || fail "not relaunched"
[ -n "${pid:-}" ] && kill "$pid" 2>/dev/null
marker=$W/home/cache/updates/result.json
grep -q "\"to\": \"$NEW\"" "$marker" 2>/dev/null && pass "result recorded for the next start" || fail "no result file"
python3 - "$marker" <<'PY' && pass "leftovers listed for cleanup on next start" || fail "leftovers not listed"
import json, os, sys
m = json.load(open(sys.argv[1]))
paths = m["cleanup"]
assert paths and all(os.path.basename(p).startswith(".snaptern-update") or p.endswith(".snaptern-old") for p in paths), paths
PY

# --- 2. AppImage (the build under test runs from a stand-in mount, like AppRun does) ---
mkdir -p "$W/mnt/usr/bin" "$W/apps2"
cp "$BIN" "$W/mnt/usr/bin/snaptern"
APPIMAGE_FILE="$W/apps2/My Snaptern.AppImage"
printf '\177ELFold' > "$APPIMAGE_FILE"
chmod 755 "$APPIMAGE_FILE"
out=$(run env APPIMAGE="$APPIMAGE_FILE" APPDIR="$W/mnt" APPIMAGE_EXTRACT_AND_RUN=1 \
    "$W/mnt/usr/bin/snaptern" update --open 2>&1)
code=$?
echo "$out" | sed 's/^/    /' | tail -3
[ $code -eq 0 ] && pass "AppImage update finished" || fail "AppImage update exit $code"
[ "$(sha "$APPIMAGE_FILE")" = "$(sha "$W/feed/$PKG.AppImage")" ] && pass "AppImage replaced at the same path" || fail "AppImage not replaced"
[ -x "$APPIMAGE_FILE" ] && pass "AppImage is executable" || fail "AppImage not executable"
leftover=$(find "$W/apps2" -maxdepth 1 -name '*snaptern-update*' -print -quit)
[ -n "$leftover" ] && fail "AppImage staging left: $leftover" || pass "nothing else in the AppImage folder"
pid=$(running "My Snaptern.AppImage" "$APPIMAGE_FILE") \
    && pass "relaunched the AppImage (pid $pid)" || fail "AppImage not relaunched"

# --- 3. A copy that can't update itself ------------------------------------------------
out=$(run "$BIN" update 2>&1)
echo "$out" | grep -q "built from source" && pass "source build falls back to the download page" || fail "source build: $out"

echo
[ $fails -eq 0 ] && echo "ALL PASSED" || echo "$fails FAILED"
exit $fails
