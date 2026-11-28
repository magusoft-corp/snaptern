# GNOME's screenshot shortcut collides, then is freed in GNOME's settings while Snaptern runs:
# Snaptern notices the change and binds again, so Alt+Shift+4 works without a restart.
gsettings set org.gnome.shell.keybindings show-screenshot-ui "['<Shift><Alt>4']"
sed -n '/^dconf load/,/^DCONF$/p' "$HERE/scenario-shortcuts-approved.sh" > "$S/approve.sh"; . "$S/approve.sh"
"$BIN" --background > "$S/app.out" 2>&1 & APP=$!
sleep 8
grep -q "Used by GNOME" "$S/app.log" && echo "PASS conflict logged" || echo "FAIL conflict not logged"
gsettings reset org.gnome.shell.keybindings show-screenshot-ui; sleep 3
grep -q "binding again" "$S/app.log" && echo "PASS bound again" || echo "FAIL not bound again"
/usr/bin/python3 "$HERE/atspi_dump.py" global-shortcuts-provider 2>&1 | grep -q "frame: 'Add Keyboard Shortcuts'" && echo "FAIL approval dialog shown again" || echo "PASS no approval dialog"
press 56 42 5; sleep 3                  # Alt+Shift+4
grep -E "global shortcut" "$S/app.log"
grep -q "global shortcut activated: capture-area" "$S/app.log" && echo "PASS fired without restart" || echo "FAIL needs restart"
kill $APP
