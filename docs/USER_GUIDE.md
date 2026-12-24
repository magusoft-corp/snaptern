# Snaptern — User Guide

Snaptern takes screenshots and screen recordings, lets you mark them up, read text from them and edit videos.
All of that happens on your computer, and your screenshots are never uploaded.
One optional feature uploads part of a recording: **Replace Voice** sends the speech to ElevenLabs when you ask for it.
On its own, Snaptern only asks GitHub for updates and downloads them; you can turn that off in **Settings › General**.
The speech model for captions, **Free Music** and nearby sharing use the network only when you start them or turn them on.

## Capture

| Shortcut (⌥ Option on macOS) | What it does |
|---|---|
| **Alt+Shift+4** | Capture an area. |
| **Alt+Shift+3** | Capture the full screen under the cursor. |
| **Alt+Shift+6** | Capture a window (with a soft shadow, which you can turn off in Settings › Capture). |
| **Alt+Shift+7** | Capture the last area again. |
| **Alt+Shift+5** | Record the screen, an area or a window; press it again to stop. |
| **Alt+Shift+2** | Copy text from an area (OCR). |
| **Alt+Shift+C** | Pick a color from the screen. |

By default every screenshot is copied to the clipboard and announced: click the notice to edit it, or use **Copy**, **Pin** or **Save** (unsaved ones stay in **Recent** for a day).
**Default action** in Settings › General can be **Open editor**, **Quick markup**, **Copy only** or **Save only** instead.
Saved screenshots go to `Pictures/Screenshots` and recordings to `Videos/Screencasts` (Windows: `Videos/Screen Recordings`, macOS: both on the Desktop); change them in Settings › Saving.
First launch asks for capture access and turns on **Open at login**.

You can also start captures from the menu-bar (tray) icon, the Home window (with an optional **Delay**), or the command line: `snaptern area`, `snaptern screen --delay 5`, `snaptern record`.
On GNOME and KDE (Wayland) the desktop asks once to allow screenshots and to confirm the shortcuts: confirm while Snaptern is in front.
If shortcuts don't work there, use **Set Up Shortcuts…**, **Add as Custom Shortcuts** (older GNOME) or **Open System Settings** in **Settings › Shortcuts**.
The Home window shows an image you copied elsewhere: click **Edit** or press **Ctrl+V** (⌘V) to mark it up, or run `snaptern paste`.
Quit from the tray, with the power button at the bottom of Settings, or with **Ctrl+Q** (⌘Q).

A bar at the bottom of the screen picks what to capture — **Area**, **Screen** (click a display), **Window** (or press Space) or **Freeform** — and switches between **Screenshot** and **Record**.
Drag to select an area (Shift keeps it square, arrow keys move the cursor or the selection by one pixel) or click a window.
A selected area has round handles on its corners: drag a corner or an edge to resize it, drag the round handle in the middle (or hold **Space** while dragging) to move it, and drag anywhere else — even inside it — to draw a new one.
A click keeps the selection; right-click clears it.
Area captures and recordings start with the last area selected, unless you turn off **Remember the last area** in **Settings › Capture**.
Nothing is captured until you press **Return**, double-click the selection or click **Capture**; to capture as soon as you let go of the mouse, turn off **Adjust the area before capturing** there.
While selecting, a magnifier shows the pixels under the cursor and the selection size.
The toolbar under the selection draws quick marks (arrow, rectangle, pen, text, step, blur; Cmd+Z undoes, and Cmd is Ctrl on Windows and Linux) and can **Copy Text**, **Pin**, **Record Area**, **Open in Editor** or **Save** the area.
With **Quick markup** as the **Default action**, its main button is **Copy** instead of **Capture**.
In **Record** mode, the **Mic**, **Sound** and **Camera** toggles choose whether your microphone, this computer's sound and your webcam are recorded too.
**Scrolling capture** (Home or tray, not on Wayland) captures a long page: select the part that scrolls, click **Start Scrolling Capture**, scroll slowly and click **Done**.

## Edit an image

Pick a tool from the toolbar or press its letter; hover a tool for a description, keep hovering for an animated preview.
Text in the image is recognized automatically: drag over it to select and copy it, double-click a line to edit it.
Snaptern is also an image viewer: open an image (**Open…** in Home, or drop it there) and use ← / → to step through its folder, or open several to step through those.

| Key | Tool | Key | Tool |
|---|---|---|---|
| V | Select / move | T | Text |
| A | Arrow (drag the middle handle to curve it) | N | Numbered step |
| L | Line | B / X | Blur / Pixelate |
| R / O | Rectangle / Ellipse | K | Redact (solid box) |
| P | Pen — hold still at the end to turn a rough shape into a clean one | S | Spotlight |
| H | Highlighter | M / U | Magnifier / Ruler |
| C | Crop | I | Color picker |

Shift keeps lines at 45° and shapes square.
Moving, drawing or resizing a shape snaps it to the centre and edges of the image and to the edges and centres of other shapes; a pink guide line shows what it lines up with, and Alt places it freely.
**Show Grid** (**Cmd+'**, also in **More** and the right-click menu) adds a grid laid out from the centre that shapes snap to; it is never exported.
Drag the handles just outside a selected shape to resize it; a corner dragged past the opposite edge flips the shape.
Pen, highlighter and step always draw, even over a selected shape.
The inspector on the right sets color, width, fill, opacity, line style, hand-drawn style and shadow.
**Backdrop** adds a wallpaper, gradient, color or picture background, padding, corners, inset, shadow and an aspect ratio; **Use for New Screenshots** makes it the default.
**Color** shows the picked color as HEX, RGB, HSL and OKLCH and checks contrast (WCAG and APCA).
Paste or drop another image to combine screenshots on one canvas.

- **Copy Text** recognizes text (English and European languages; Chinese, Japanese and Korean with extra models), searches it, finds QR codes, and can black out or blur emails, phone and card numbers, IBANs, IP addresses and links.
- **More › Remove Background** cuts out the subject.
- **Pin to Screen** keeps a screenshot floating above other windows: scroll to resize it, Alt+scroll to change its opacity, and double-click it or press Esc to close it.

Cmd+Z undoes, Cmd+C copies (with **Close the editor after copying** in Settings › Capture the window then closes), Cmd+S saves, and Shift+Cmd+S saves a `.snaptern` project that stays editable later.

## Edit a recording

While recording, a small bar lets you pause, stop or delete the recording; the record shortcut or the tray also stops it.
When a recording stops, it opens in the video editor; **Keyboard Shortcuts** in its toolbar lists the keys.
Drag the yellow handles to trim it.
Mark a range with **I** and **O**, then press **X** to cut it out.
Add arrows, boxes, text, highlights, blur or steps and drag their timeline bars to set when they show.
Markups snap to the centre and edges of the video and to the other markups showing at that moment; Alt places one freely, and the grid button in the toolbar (**Cmd+'**) adds a grid to snap to.
Click the zoom lane under the timeline to zoom in at that moment, or the speed lane to speed up a stretch (double-click the section to change its speed).
The inspector's tabs set the **Backdrop**, **Zoom** (including **Add Zooms from Clicks**), a smooth **Cursor** with click effects, **Overlays** and **Audio**.
Zooms magnify only the video and keep the backdrop still; set **Zoom into** to **Whole frame** to zoom both.
**Overlays** also shows your webcam in a bubble and the keyboard shortcuts you pressed, if you recorded them (Settings › Recording).
**Export** saves MP4, WebM or GIF at the original size or smaller (4K, 1080p, 720p), and can change the canvas, for example to 9:16.
Plain trims save instantly without quality loss.

### Captions and step notes

**Overlays › Captions** turns the speech into captions on your computer; nothing is uploaded.
The first time, **Download Model** fetches the speech model (about 670 MB, NVIDIA's Parakeet); it understands 25 European languages, including English, Slovak, Czech and German.
Captions follow subtitle standards: up to two lines of 42 characters, each shown long enough to read and broken at natural places.
**Line rules** switch to **BBC** (shorter lines) or **Short** (one line, for vertical videos), and the captions are laid out again without transcribing.
Fix a misheard word by editing its line, or use **Find** and **Replace** for a name that comes up often; Snaptern remembers the fix for the next transcripts.

**Step notes** explain what happens where nobody speaks, such as “Click “Export””.
**Suggest Notes** writes one for each click and shortcut in a quiet stretch, reading the button's label from the screen.
Notes show as blue banners at the top, or stacked with the captions.
The captions lane under the timeline shows every caption: quiet stretches are shaded, and clicking one adds a note there.
Drag a caption to move it, drag its ends to change when it shows, and press Delete to remove it.

**Save SRT & VTT** writes subtitle files that YouTube takes as closed captions, and **Copy YouTube Chapters** turns the notes into a chapter list for the description.
Turn on **Subtitles** in the export sheet to save those files next to the video and add a subtitle track that viewers can switch on.

### Music and sound

**Audio › Free Music** searches Openverse for music you may use in monetized videos: CC0, public domain, or CC BY when you credit the artist.
Snaptern asks before it goes online; searching sends only your search words, and the editor works offline without it.
**Add File** adds music you already have; set its **Licence** under **Selected Music**, and Snaptern warns when a licence doesn't allow monetized videos.
Music loops under the whole video with a fade in and out, and **Lower music under speech** turns it down while you talk.
The music lane under the timeline shows each track; shaded parts are where the music is lowered.
**Voice** raises or lowers your voice and can reduce background noise.
**Normalize for YouTube** evens out the export at −14 LUFS, the level YouTube plays at.
**Copy Credits** copies the credit lines that the licences ask for, ready to paste into the video description.

### A new voice

**Audio › New Voice › Replace Voice…** speaks your narration in another voice with your own ElevenLabs account.
Add your API key first in **Settings › Voice**; Snaptern keeps it in the Keychain on macOS, Credential Manager on Windows or the system keyring on Linux, never in its settings or projects.
Create the key on elevenlabs.io with access to Voice Changer and Voices, and give it a credit limit.
Pick a voice from your account, check the estimate of speech and credits, and confirm that you have the rights to the voice and the speech.
**Play Sample** converts about ten seconds first; **Convert** does the rest.
Only the speech is uploaded: pauses, clicks and the computer's sound keep their recorded sound, and recordings with both audio sources keep the microphone on its own track so the computer's sound stays local.
If a recording has one mixed sound track, computer sound that plays while you speak is uploaded with your voice.
The original stays in the project: **Play the new voice** switches between the two, and cuts, speed, ducking and loudness apply to both.
Pieces already converted are kept next to the recording, so changing a cut or trying again doesn't pay for them twice.
ElevenLabs keeps uploaded speech under its own terms, and its free plan doesn't allow commercial use; Snaptern warns about that but doesn't add a credit for you.

## Nearby sharing

Snaptern sends and receives files over your Wi-Fi network with Google's **Quick Share**, so it works with Android phones and tablets, Chromebooks and Windows PCs that have Quick Share.
Nothing goes through the internet and no account is needed.

**Send.** Click **Share Nearby** in the editor toolbar, **Share…** after a video export, or **Share Nearby** on a recent capture in Home.
Devices appear as they are found.
Click one, check that both screens show the same PIN, and wait for the other person to accept.
The other device must be on the same Wi-Fi network and visible to **Everyone** (on Android: Quick Share settings › Who can share with you › Everyone).
On Linux with Bluetooth on, Snaptern sends Quick Share's Bluetooth signal while the window is open, so nearby Android phones set to Everyone appear without anyone opening Quick Share on them; elsewhere, open Quick Share on the phone.
If a phone nearby answers but is set to **Contacts** or **Your devices**, the window says so: those modes need a Google account, so switch the phone to Everyone.

**Any phone, iPhone or Mac (QR code).** Click **QR Code** in the Share Nearby window and scan the code with the other device's camera.
It opens a page on this computer where the file can be saved; it works in any browser on the same Wi-Fi and stops when the window closes.
To receive from an iPhone or any phone, choose **Receive with QR Code…** in the tray menu (or **Show QR Code…** in Settings › Sharing), scan the code and pick photos, videos or files on the page.
They are saved in the same folder as Quick Share files; **Open** in that window opens the photos and videos in Snaptern.
The address contains a random code, so only someone who sees the QR code can use it.

**Receive.** Turn on **Receive from Nearby Devices** in the tray menu (for 10 minutes), or set **Visible to nearby devices** to **10 Minutes** or **Always** in Settings › Sharing.
**10 Minutes** turns itself off after 10 minutes without incoming files; **Always** stays on while Snaptern runs.
If a firewall is on (for example `ufw` on Ubuntu), allow TCP ports 47823 and 47824 and UDP port 5353, for example with `sudo ufw allow 47823:47824/tcp` and `sudo ufw allow 5353/udp`.
When someone sends you files, a small window shows who it is, the file names and sizes, and a PIN to compare.
Accepted files go to Downloads (or the folder set in Settings › Sharing), and images and videos open in Snaptern if **Open received images and videos** is on.
Only people on your network can see this computer, and nobody can send anything without your Accept.

**AirDrop.**
On a Mac, **AirDrop…** in the Share Nearby window opens the system's AirDrop window; files sent to your Mac arrive in Downloads as usual.
On Linux, AirDrop needs OpenDrop (https://github.com/seemoo-lab/opendrop) and the OWL driver on a Wi-Fi card that supports monitor mode and frame injection; when both are running, Apple devices appear in the Share Nearby list.
Most laptop Wi-Fi cards can't do this, and no software can work around it, so Settings › Sharing says when yours can't; use the QR code instead.
On Windows AirDrop isn't possible; use the QR code.

## Updating

Snaptern checks GitHub for a new version once a day (Settings › General › **Check automatically**).
When one is out, Home shows “Snaptern 0.9.0 is available — you have 0.8.0” with its first change, and Settings › General offers it too.
**Update Now** downloads it, **Later** hides the banner until the next check, and **Skip This Version** waits for the one after.
With **Download automatically** (on by default) the download happens in the background and you are told when it is ready.
Before anything is changed, Snaptern checks that the release's SHA-256 checksums are signed with Snaptern's own key and that the download matches them.
**Restart to Update** then quits Snaptern (asking about unsaved work), replaces it and opens the new version; **Install on Quit** does it the next time you quit instead.
Snaptern never restarts on its own.

The new version replaces the old one in the same place, so shortcuts, desktop entries and AI agents set up with Snaptern keep working:

- **AppImage** — the `.AppImage` file is replaced at the same path, even if you renamed it.
- **tar.gz / portable zip folder** — the whole folder is replaced, including `snaptern-cli`, `snaptern-mcp`, FFmpeg, ONNX Runtime and the bundled models; files you added to the folder yourself are not kept on Linux, so keep them elsewhere.
- **macOS** — `Snaptern.app` is replaced in its folder; macOS may ask again for screen recording permission after an update.
- **Windows installer (MSI)** — Snaptern quits, Windows asks for permission, installs the new version and Snaptern opens again.

Some copies can't replace themselves, and Snaptern says why and offers the download page instead: a Flatpak (use your software center or `flatpak update`), a copy in a folder your account can't change (for example `/Applications` owned by an administrator, or running from the disk image), and a copy built from source.
If an update fails, the old version keeps working and the next start shows what went wrong, with **Try Again** and **Download Page**.

From a terminal, `snaptern update` does the same (download, verify, install); `--check` only reports whether there is a new version and `--open` opens Snaptern afterwards.

## Settings

Open Settings from the tray or Home; in Home, **Ctrl+,** (⌘,) opens it too.
Type in its search field, or press **Ctrl+F** (⌘F), to find any option.
Its pages are **General** (after capture, appearance, open at login, updates), **Capture** (delay, pointer, window shadow, area, editor), **Recording** (frame rate, pointer, clicks, camera, keyboard shortcuts, audio), **Saving** (folders, file names, image format), **Shortcuts**, **Text & Models** (OCR languages), **AI Agents**, **Sharing** and **Voice** (the ElevenLabs API key).
Extra recognition models go into the `models` folder shown in **Text & Models**.
**AI Agents** sets up the AI agents on this computer to take screenshots, annotate images, read text and edit videos with Snaptern.
Snaptern is free software under the GNU GPL v3.
