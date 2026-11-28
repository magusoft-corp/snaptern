# A newer release on the (local, fake) release feed: Snaptern logs it and sends a desktop
# notification about 30 s after start.
mkdir -p "$S/feed"
cat > "$S/feed/latest" <<'JSON'
{"tag_name": "v9.9.9", "name": "Snaptern 9.9.9", "draft": false, "prerelease": false,
 "html_url": "https://github.com/magusoft-corp/snaptern/releases/tag/v9.9.9", "assets": []}
JSON
PORT=$((20000 + RANDOM % 20000))
(cd "$S/feed" && exec /usr/bin/python3 -m http.server "$PORT" --bind 127.0.0.1) > "$S/feed.log" 2>&1 & FEED=$!
dbus-monitor "interface='org.freedesktop.Notifications',member='Notify'" > "$S/notify.txt" 2>&1 & MON=$!
SNAPTERN_UPDATE_URL="http://127.0.0.1:$PORT/latest" "$BIN" --background > "$S/app.out" 2>&1 & APP=$!
sleep 45
grep -E "update check" "$S/app.log"
grep -q "update available" "$S/app.log" && echo "PASS update found" || echo "FAIL no update found"
grep -q "9.9.9 is available" "$S/notify.txt" && echo "PASS notification sent" || echo "FAIL no notification"
grep -q "Snaptern-update-check" "$S/feed.log" 2>/dev/null; grep -c "GET /latest" "$S/feed.log" | sed 's/^/feed requests: /'
kill $APP $MON $FEED 2>/dev/null
