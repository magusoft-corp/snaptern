# Already approved user, started in the background (autostart): binds silently, Alt+Shift+4 fires.
dconf load /org/gnome/settings-daemon/global-shortcuts/ <<'DCONF'
[/]
applications=['com.magusoft.snaptern']

[com.magusoft.snaptern]
shortcuts=[('capture-area', {'shortcuts': <['<Shift><Alt>4']>, 'description': <'Capture an area'>}), ('capture-screen', {'shortcuts': <['<Shift><Alt>3']>, 'description': <'Capture the screen'>}), ('capture-window', {'shortcuts': <['<Shift><Alt>6']>, 'description': <'Capture a window'>}), ('repeat-area', {'shortcuts': <['<Shift><Alt>7']>, 'description': <'Capture the last area again'>}), ('record-screen', {'shortcuts': <['<Shift><Alt>5']>, 'description': <'Start or stop recording'>}), ('ocr-area', {'shortcuts': <['<Shift><Alt>2']>, 'description': <'Copy text from an area'>}), ('color-picker', {'shortcuts': <['<Shift><Alt>c']>, 'description': <'Pick a color'>})]
DCONF
"$BIN" --background > "$S/app.out" 2>&1 & APP=$!
sleep 8
/usr/bin/python3 "$HERE/atspi_dump.py" global-shortcuts-provider > "$S/dialog.txt" 2>&1
grep -q "Add Keyboard Shortcuts" "$S/dialog.txt" && echo "FAIL dialog shown" || echo "PASS no dialog"
press 56 42 5; sleep 3                  # Alt+Shift+4
grep -E "global shortcut" "$S/app.log"
grep -q "NeedsApproval" "$S/app.log" && echo "FAIL waited for approval" || echo "PASS no approval wait"
grep -q "global shortcuts: Active" "$S/app.log" && echo "PASS active" || echo "FAIL not active"
grep -q "global shortcut activated: capture-area" "$S/app.log" && echo "PASS capture-area fired" || echo "FAIL not fired"
/usr/bin/python3 "$HERE/atspi_dump.py" > "$S/after.txt" 2>&1
kill $APP
