# Fresh user: Home opens, GNOME asks to add the shortcuts, Alt+A approves, Alt+Shift+4 fires.
"$BIN" > "$S/app.out" 2>&1 & APP=$!
sleep 8
press 15; sleep 2                       # Tab: make sure Home has focus
/usr/bin/python3 "$HERE/atspi_dump.py" global-shortcuts-provider > "$S/dialog.txt" 2>&1
grep -q "frame: 'Add Keyboard Shortcuts'" "$S/dialog.txt" && echo "PASS dialog shown" || echo "FAIL no dialog"
press 56 30; sleep 3                    # Alt+A: the dialog's "_Add"
echo "dconf applications: $(dconf read /org/gnome/settings-daemon/global-shortcuts/applications)"
dconf dump /org/gnome/settings-daemon/global-shortcuts/ > "$S/dconf.txt"; cat "$S/dconf.txt"
press 56 42 5; sleep 3                  # Alt+Shift+4
grep -E "global shortcut" "$S/app.log"
grep -q "global shortcuts: Active" "$S/app.log" && echo "PASS active" || echo "FAIL not active"
grep -q "global shortcut activated: capture-area" "$S/app.log" && echo "PASS capture-area fired" || echo "FAIL not fired"
kill $APP
