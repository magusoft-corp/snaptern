# GNOME's screenshot shortcut collides, then is freed while Snaptern runs: does Alt+Shift+4 reach Snaptern?
gsettings set org.gnome.shell.keybindings show-screenshot-ui "['<Shift><Alt>4']"
sed -n '/^dconf load/,/^DCONF$/p' "$HERE/scenario-shortcuts-approved.sh" > "$S/approve.sh"; . "$S/approve.sh"
"$BIN" --background > "$S/app.out" 2>&1 & APP=$!
sleep 8
gsettings reset org.gnome.shell.keybindings show-screenshot-ui; sleep 2
press 56 42 5; sleep 3                  # Alt+Shift+4
grep -q "global shortcut activated: capture-area" "$S/app.log" && echo "PASS fired without restart" || echo "FAIL needs restart"
kill $APP; sleep 2
"$BIN" --background > "$S/app2.out" 2>&1 & APP=$!
sleep 8
press 1; sleep 1
press 56 42 5; sleep 3
grep -c "global shortcut activated: capture-area" "$S/app.log"
kill $APP
