# Background capture without permission → permission window; Allow Screenshots (window
# focused) → GNOME's dialog → Allow (Tab, Enter) → the capture goes through. Then a Deny
# stored earlier is cleared when the user chooses Allow Screenshots again.
SNAPTERN_NO_GLOBAL_SHORTCUTS=1 "$BIN" --background > "$S/app.out" 2>&1 & APP=$!
sleep 4
echo "permission before: $(PERM screenshot | head -c 120)"
"$BIN" screen; sleep 4
grep -q "permission denied" "$S/app.log" && echo "PASS background capture without permission opens the permission window"
press 56 15; sleep 1                                   # focus it (Alt+Tab)
/usr/bin/python3 "$HERE/press_button.py" "Allow Screenshots"; sleep 3
press 15; sleep 0.5; press 28; sleep 4                 # GNOME dialog: Tab to Allow, Enter
echo "permission after: $(PERM screenshot | head -c 160)"
grep -E "Screenshots allowed|capture card|desktop notification" "$S/app.log" && echo "PASS capture continued after Allow"
kill $APP

# A later background capture (what a shortcut does) now works: notification, no dialog.
SNAPTERN_NO_GLOBAL_SHORTCUTS=1 "$BIN" --background > "$S/app2.out" 2>&1 & APP=$!
sleep 4
press 1; sleep 1                                        # Esc: close any overlay left open
"$BIN" screen; sleep 4
grep -E "desktop notification [0-9]+ sent" "$S/app.log" | tail -1 && echo "PASS background screenshot after Allow"

# A Deny stored earlier: Allow Screenshots clears it so GNOME asks again.
gdbus call --session -d org.freedesktop.impl.portal.PermissionStore -o /org/freedesktop/impl/portal/PermissionStore \
    -m org.freedesktop.impl.portal.PermissionStore.SetPermission screenshot true screenshot com.magusoft.snaptern "['no']" >/dev/null
echo "permission denied earlier: $(PERM screenshot | head -c 120)"
"$BIN" screen; sleep 4
press 56 15; sleep 1
/usr/bin/python3 "$HERE/press_button.py" "Allow Screenshots"; sleep 3
press 15; sleep 0.5; press 28; sleep 4
echo "permission after re-allow: $(PERM screenshot | head -c 120)"
grep -q "cleared the denied screenshot permission" "$S/app.log" && echo "PASS earlier Deny cleared on request"
kill $APP
