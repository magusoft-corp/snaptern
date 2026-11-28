# GNOME's own screenshot shortcut set to Alt+Shift+4 (as on a real Ubuntu desktop): which wins?
gsettings set org.gnome.shell.keybindings show-screenshot-ui "['<Shift><Alt>4']"
sed -n '/^dconf load/,/^DCONF$/p' "$HERE/scenario-shortcuts-approved.sh" > "$S/approve.sh"; . "$S/approve.sh"
"$BIN" --background > "$S/app.out" 2>&1 & APP=$!
sleep 8
press 56 42 5; sleep 3                  # Alt+Shift+4
press 1; sleep 1                        # Escape (closes GNOME's screenshot UI if it opened)
press 56 42 4; sleep 3                  # Alt+Shift+3
grep -E "global shortcut" "$S/app.log"
grep -q "global shortcut activated: capture-area" "$S/app.log" && echo "PASS capture-area fired" || echo "FAIL capture-area not fired"
grep -q "global shortcut activated: capture-screen" "$S/app.log" && echo "PASS capture-screen fired" || echo "FAIL capture-screen not fired"
kill $APP
