# GNOME's own screenshot shortcut set to Alt+Shift+4 (as on a real Ubuntu desktop): GNOME wins,
# Snaptern warns in its log and in Settings, and Free Shortcut makes it work without a restart.
dialog() { /usr/bin/python3 "$HERE/atspi_dump.py" global-shortcuts-provider 2>&1 | grep -q "frame: 'Add Keyboard Shortcuts'"; }
gsettings set org.gnome.shell.keybindings show-screenshot-ui "['<Shift><Alt>4']"
sed -n '/^dconf load/,/^DCONF$/p' "$HERE/scenario-shortcuts-approved.sh" > "$S/approve.sh"; . "$S/approve.sh"
"$BIN" --background > "$S/app.out" 2>&1 & APP=$!
sleep 8
press 56 42 5; sleep 3                  # Alt+Shift+4: GNOME's screenshot UI
press 1; sleep 1                        # Escape
press 56 42 4; sleep 3                  # Alt+Shift+3
grep -q "global shortcut activated: capture-area" "$S/app.log" && echo "FAIL capture-area fired while GNOME has it" || echo "PASS GNOME takes capture-area"
grep -q "global shortcut activated: capture-screen" "$S/app.log" && echo "PASS capture-screen fired" || echo "FAIL capture-screen not fired"
grep -E "Used by" "$S/app.log"
grep -q "Alt+Shift+4: Used by GNOME (Take a screenshot interactively)" "$S/app.log" && echo "PASS conflict logged" || echo "FAIL conflict not logged"
"$BIN" settings > "$S/app2.out" 2>&1; sleep 4
/usr/bin/python3 "$HERE/press_button.py" Shortcuts; sleep 2
/usr/bin/python3 "$HERE/atspi_dump.py" snaptern > "$S/settings.txt" 2>&1
grep -oE "Used by GNOME[^'\"]*" "$S/settings.txt" | head -2
grep -q "Used by GNOME (Take a screenshot interactively)" "$S/settings.txt" && echo "PASS warning on the row" || echo "FAIL no warning on the row"
grep -q "Capture area is used by GNOME" "$S/settings.txt" && echo "PASS status summary" || echo "FAIL status summary"
/usr/bin/python3 "$HERE/press_button.py" "Free Shortcut"; sleep 4
echo "show-screenshot-ui: $(gsettings get org.gnome.shell.keybindings show-screenshot-ui)"
gsettings get org.gnome.shell.keybindings show-screenshot-ui | grep -q "<Shift><Alt>4" && echo "FAIL still bound in GNOME" || echo "PASS freed in GNOME"
grep -q "binding again" "$S/app.log" && echo "PASS bound again" || echo "FAIL not bound again"
dialog && echo "FAIL approval dialog shown again" || echo "PASS no approval dialog"
/usr/bin/python3 "$HERE/atspi_dump.py" snaptern > "$S/settings2.txt" 2>&1
grep -q "Used by GNOME" "$S/settings2.txt" && echo "FAIL warning still shown" || echo "PASS warning gone"
press 56 42 5; sleep 3                  # Alt+Shift+4
grep -E "global shortcut" "$S/app.log"
grep -q "global shortcut activated: capture-area" "$S/app.log" && echo "PASS capture-area fired without restart" || echo "FAIL capture-area not fired"
kill $APP
