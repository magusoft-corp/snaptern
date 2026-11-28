# Fresh user cancels GNOME's dialog from Home: it must not come straight back (Home regains focus),
# and Settings › Shortcuts › Set Up Shortcuts… still asks again on request.
dialog() { /usr/bin/python3 "$HERE/atspi_dump.py" global-shortcuts-provider 2>&1 | grep -q "frame: 'Add Keyboard Shortcuts'"; }
"$BIN" > "$S/app.out" 2>&1 & APP=$!
sleep 8
dialog && echo "PASS dialog shown" || echo "FAIL no dialog"
press 56 46; sleep 4                    # Alt+C: "_Cancel"; Home gets focus back
press 15; sleep 2
dialog && echo "FAIL dialog came back" || echo "PASS dialog stays closed"
"$BIN" settings > "$S/app2.out" 2>&1; sleep 3
dialog && echo "FAIL Settings re-asked by itself" || echo "PASS Settings didn't re-ask"
/usr/bin/python3 "$HERE/press_button.py" Shortcuts; sleep 2
/usr/bin/python3 "$HERE/press_button.py" "Set Up Shortcuts…"; sleep 3
dialog && echo "PASS dialog on Set Up" || echo "FAIL no dialog on Set Up"
press 56 30; sleep 3                    # Alt+A: "_Add"
grep -E "global shortcuts:" "$S/app.log"
grep -c "global shortcuts: Asking" "$S/app.log" | sed 's/^/asked times: /'
grep -q "global shortcuts: Active" "$S/app.log" && echo "PASS active" || echo "FAIL not active"
kill $APP
