---
title: Automation examples and tips
sidebarLabel: Examples and tips
description: Make a 16:9 launch graphic and a 15-second demo clip with snaptern-cli or an AI agent, plus tips for clean, readable product visuals.
section: Automation and AI agents
order: 25
---

## A hero image

Goal: a 16:9 launch graphic of the sign-up page with the call to action spotlighted, an arrow pointing at it, a headline and a gradient background.

1. Capture a crisp source without desktop clutter:

   ```bash
   snaptern-cli webpage https://example.com/signup --width 1440 --height 900 --scale 2 -o signup.png
   ```

2. Check that the text you want to point at is visible:

   ```bash
   snaptern-cli ocr signup.png --find "Start free trial"
   ```

3. Apply the spec ([examples/agents/hero-screenshot.json](https://github.com/magusoft-corp/snaptern/blob/master/examples/agents/hero-screenshot.json)):

   ```json
   {
     "annotations": [
       { "type": "spotlight", "rect": { "text": "Start free trial" }, "padding": 18, "dim": 0.5 },
       { "type": "arrow", "from": [2300, 360], "to": { "text": "Start free trial" },
         "curve": 0.25, "color": "#FF3B30", "width": 10, "shadow": true },
       { "type": "text", "at": [120, 110], "text": "Ship your first deploy in 2 minutes",
         "size": 84, "bold": true, "color": "#FFFFFF", "background": "#111827E6" }
     ],
     "backdrop": { "colors": ["#7C3AED", "#DB2777"], "angle": 135, "padding": 120,
                   "radius": 24, "shadow": true, "aspect": "16:9" },
     "scale": 0.5
   }
   ```

   ```bash
   snaptern-cli annotate signup.png --spec examples/agents/hero-screenshot.json -o hero.png
   snaptern-cli convert hero.png hero.avif --quality 60
   ```

The capture is at 2x (2880×1800), so coordinates are in those pixels; `scale: 0.5` exports a 1x-sized image.
An agent does the same with `capture_webpage`, `ocr_image` and `annotate_image`, looking at each preview before the next step.

## A 15-second demo clip

Goal: a 15 s product demo with timed callouts, as MP4 for the website and as a GIF for the README.

1. Record a bit longer than needed (the tool blocks until done):

   ```bash
   snaptern-cli record --region 0,0,1280,720 --duration 20 -o raw.mp4
   ```

2. Find the moments and positions: `snaptern-cli frame raw.mp4 --time 6 -o at6.png`, then `snaptern-cli ocr at6.png --find "Deploy"`.

3. Keep 2–18 s, cut a pause at 9–10 s and add callouts ([examples/agents/demo-overlays.json](https://github.com/magusoft-corp/snaptern/blob/master/examples/agents/demo-overlays.json); times are in the source video):

   ```bash
   snaptern-cli video-edit raw.mp4 --start 2 --end 18 --cut 9-10 \
       --overlays examples/agents/demo-overlays.json --size 1080 -o demo.mp4
   snaptern-cli video-edit demo.mp4 --format gif --size 480 --fps 12 -o demo.gif
   snaptern-cli frame demo.mp4 --time 0.5 -o poster.png
   ```

The first export burns in the overlays, so the GIF made from `demo.mp4` has them too.

## Tips for agents

- Prefer `capture_webpage` over desktop screenshots for product graphics: no notifications, no other windows, retina sharpness.
- Use text targets for anything with a label; run `ocr_image` with `find` first when unsure.
- Always annotate from the original capture, not from a previous output, so changes do not stack.
- Look at the preview after every step; fix overlaps, spelling and contrast before moving on.
- One message per image: a spotlight or box, one arrow, one short headline. Numbered steps for flows.
- Check headline colors with `color_contrast`; aim for WCAG AA (4.5:1) or APCA Lc 60+.
- Run `redact_sensitive` on real data before anything leaves the machine.
- Aspect ratios: `16:9` for websites, slides and YouTube; `1:1` or `4:5` for social posts; `1.91:1` for link previews.
- Name outputs (`output`) when the user will look for them; otherwise read the returned `path`.
- Videos: record longer than needed, then trim; keep GIFs short (under 15 s), 10–15 fps, 480–720 px high.
- Tutorials: record with `microphone: true`, add `captions` and step `notes` for the silent parts, and put the returned `credits` and `chapters` in the video description.

A ready-made prompt for a launch graphic is in [examples/agents/launch-graphic-prompt.md](https://github.com/magusoft-corp/snaptern/blob/master/examples/agents/launch-graphic-prompt.md).
