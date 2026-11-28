# Another app copies an image; Home shows it and Ctrl+V opens it in the editor.
convert -size 420x260 xc:white -pointsize 30 -draw "text 20,130 'Copied image'" "$S/clip.png"
xclip -selection clipboard -t image/png -i "$S/clip.png" &
sleep 1
SNAPTERN_NO_GLOBAL_SHORTCUTS=1 "$BIN" > "$S/app.out" 2>&1 & APP=$!
sleep 6
press 29 47; sleep 1; press 29 47; sleep 3   # Ctrl+V (the first press focuses Home)
grep -E "clipboard image|editing the clipboard|live text" "$S/app.log"
kill $APP
