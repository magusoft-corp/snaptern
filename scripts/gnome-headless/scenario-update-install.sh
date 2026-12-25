# In-app update from the window: Snaptern installed from the tar.gz finds 9.9.9 on a local
# fake feed, downloads it in the background (the default), and "Restart to Update" on the
# Home banner (pressed through AT-SPI) swaps the folder and opens the new version.
# Needs OTA_TARBALL: a real release tar.gz for this CPU (republished as 9.9.9),
# and OTA_KEY: a throwaway minisign key that the build trusts (see scripts/ota-e2e.sh).
NEW=9.9.9
case "$(uname -m)" in x86_64) ARCH=x64 ;; *) ARCH=arm64 ;; esac
PKG=Snaptern-$NEW-linux-$ARCH
mkdir -p "$S/feed" "$S/repack" "$S/apps"
tar -xzf "$OTA_TARBALL" -C "$S/repack"
OLD_NAME=$(ls "$S/repack")
mv "$S/repack/$OLD_NAME" "$S/repack/$PKG"
tar -C "$S/repack" -czf "$S/feed/$PKG.tar.gz" "$PKG"
NEW_SHA=$(sha256sum < "$S/repack/$PKG/snaptern")
rm -rf "$S/repack"
(cd "$S/feed" && sha256sum "$PKG.tar.gz" > "Snaptern-$NEW-SHA256SUMS.txt")
minisign -S -W -s "$OTA_KEY" -x "$S/feed/Snaptern-$NEW-SHA256SUMS.txt.minisig" \
    -m "$S/feed/Snaptern-$NEW-SHA256SUMS.txt" > /dev/null || echo "FAIL not signed"
PORT=$((20000 + RANDOM % 20000))
/usr/bin/python3 - "$S/feed" "http://127.0.0.1:$PORT" "$NEW" <<'PY'
import json, os, sys
feed, base, version = sys.argv[1:]
assets = [{"name": n, "size": os.path.getsize(os.path.join(feed, n)),
           "browser_download_url": f"{base}/{n}"} for n in sorted(os.listdir(feed))]
json.dump({"tag_name": "v" + version, "html_url": f"{base}/release", "draft": False,
           "prerelease": False, "body": "## What's Changed\n* Test release", "assets": assets},
          open(os.path.join(feed, "latest"), "w"))
PY
(cd "$S/feed" && exec /usr/bin/python3 -m http.server "$PORT" --bind 127.0.0.1) > "$S/feed.log" 2>&1 & FEED=$!
tar -xzf "$OTA_TARBALL" -C "$S/apps"
INSTALL=$S/apps/$OLD_NAME
cp "$BIN" "$INSTALL/snaptern"
dbus-monitor "interface='org.freedesktop.Notifications',member='Notify'" > "$S/notify.txt" 2>&1 & MON=$!
SNAPTERN_UPDATE_URL="http://127.0.0.1:$PORT/latest" "$INSTALL/snaptern" > "$S/app.out" 2>&1 & APP=$!
for _ in $(seq 1 120); do grep -q "is ready to install" "$S/app.log" 2>/dev/null && break; sleep 1; done
grep -E "update" "$S/app.log" | sed 's/^/    /'
grep -q "9.9.9 is ready to install" "$S/app.log" && echo "PASS downloaded and verified in the background" || echo "FAIL not ready"
grep -q "Snaptern 9.9.9 is ready" "$S/notify.txt" && echo "PASS notification: ready to install" || echo "FAIL no notification"
/usr/bin/python3 "$HERE/press_button.py" "Restart to Update"
for _ in $(seq 1 40); do kill -0 $APP 2>/dev/null || break; sleep 0.5; done
kill -0 $APP 2>/dev/null && echo "FAIL old version still running" || echo "PASS old version quit"
[ "$(sha256sum < "$INSTALL/snaptern")" = "$NEW_SHA" ] && echo "PASS folder swapped to $NEW" || echo "FAIL folder not swapped"
NEWPID=
for _ in $(seq 1 40); do
    for pid in $(pgrep -f "^$INSTALL/snaptern\$"); do
        [ "$(readlink /proc/$pid/exe)" = "$INSTALL/snaptern" ] && NEWPID=$pid
    done
    [ -n "$NEWPID" ] && break
    sleep 0.5
done
[ -n "$NEWPID" ] && echo "PASS new version opened (pid $NEWPID)" || echo "FAIL new version not opened"
ls -A "$S/apps" | sed 's/^/    apps: /'
kill $NEWPID $MON $FEED 2>/dev/null
