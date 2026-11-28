# Prompt: launch graphic with Snaptern

Paste this into an agent that has the `snaptern` MCP server (see [docs/AUTOMATION.md](../../docs/AUTOMATION.md)), and fill in the brackets.

```text
Create a launch graphic for [product name]'s new [feature] using the snaptern tools.

1. capture_webpage [URL] at 1440x900, scale 2.
2. ocr_image with find "[button or label to highlight]" to confirm it is visible.
3. annotate_image from that capture with:
   - a spotlight on the text target "[button or label]" (padding 16),
   - one curved red arrow pointing at it from empty space,
   - the headline "[headline, max 7 words]" in bold white on a dark pill near the top left,
   - a backdrop with colors [#7C3AED, #DB2777], padding 120, radius 24, shadow, aspect 16:9,
   - scale 0.5.
   Save it as [folder]/launch-16x9.png.
4. Look at the preview. Fix overlaps, cut-off text or a weak arrow by editing the spec and
   annotating the original capture again.
5. Check the headline colors with color_contrast (WCAG AA at least).
6. Make a 1:1 version for social posts the same way ([folder]/launch-1x1.png).
7. Reply with both paths and one sentence on what each shows.
```

For a demo video, add:

```text
Record [the flow] for 20 seconds with record_screen, then edit_video: keep the best 15 seconds,
add three numbered text callouts at the moments each step happens, export MP4 at 1080 and a
480 px GIF at 12 fps. Use extract_frame to find positions and check the result.
```
