# Nothing approved, started in the background. Opening Settings asks GNOME right away; the user
# cancels, sees the status in Settings › Shortcuts, then Set Up Shortcuts… asks again and Add binds.
dialog() { /usr/bin/python3 "$HERE/atspi_dump.py" global-shortcuts-provider 2>&1 | grep -q "frame: 'Add Keyboard Shortcuts'"; }
status() { /usr/bin/python3 "$HERE/atspi_dump.py" snaptern 2>&1 | grep -oE "label: ['\"](Your desktop|Registering|The shortcuts work).*" | head -1; }
"$BIN" --background > "$S/app.out" 2>&1 & APP=$!
sleep 6
"$BIN" settings > "$S/app2.out" 2>&1
sleep 4
dialog && echo "PASS dialog shown when Settings opens" || echo "FAIL no dialog"
press 56 46; sleep 3                    # Alt+C: the dialog's "_Cancel"
dialog && echo "FAIL dialog still shown" || echo "PASS dialog cancelled"
/usr/bin/python3 "$HERE/press_button.py" Shortcuts; sleep 2
echo "status after cancel: $(status)"
status | grep -q "hasn't confirmed" && echo "PASS needs confirmation" || echo "FAIL status"
/usr/bin/python3 "$HERE/press_button.py" "Set Up Shortcuts…"; sleep 3
dialog && echo "PASS dialog shown again" || echo "FAIL no dialog after Set Up"
press 56 30; sleep 3                    # Alt+A: "_Add"
echo "status after add: $(status)"
status | grep -q "work in every app" && echo "PASS status active" || echo "FAIL status"
echo "dconf applications: $(dconf read /org/gnome/settings-daemon/global-shortcuts/applications)"
press 56 42 5; sleep 3                  # Alt+Shift+4
grep -E "global shortcut" "$S/app.log"
grep -q "global shortcut activated: capture-area" "$S/app.log" && echo "PASS capture-area fired" || echo "FAIL not fired"
kill $APP
