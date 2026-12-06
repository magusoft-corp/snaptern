---
title: The spec format
description: The JSON spec Snaptern uses for annotations, crop, backdrop and scale, with text targets found by OCR, styles, backdrops and timed video overlays.
section: Automation and AI agents
order: 23
---

A spec describes everything applied to one image, in this order: annotations, crop, backdrop, scale.
`snaptern-cli schema spec` prints its full JSON Schema.

```json
{
  "annotations": [ { "type": "arrow", "from": [1200, 200], "to": { "text": "Pricing" } } ],
  "crop": [0, 0, 1440, 900],
  "backdrop": { "preset": "sunset", "padding": 64, "radius": 14, "shadow": true, "aspect": "16:9" },
  "scale": 1.0
}
```

**Coordinates** are pixels of the input image, origin top-left.
A point is `[x, y]`; a rectangle is `[x, y, width, height]`.

**Text targets** replace coordinates: `{ "text": "Start free trial" }` finds that text with OCR (case-insensitive, also inside a longer line) and uses its box, or its center for points.
Add `"index": 1` for the second match in reading order.
Rectangles around text targets accept `"padding"`.
A target that is not found is skipped and reported in the result's `warnings`.

**Colors** are `#RRGGBB` or `#RRGGBBAA`.
Style fields shared by the drawing annotations, all optional: `color`, `width` (stroke px), `fill`, `opacity` (0–1), `line` (`solid`, `dashed`, `dotted`), `sketch` (hand-drawn look), `shadow`.

| `type` | Fields |
|---|---|
| `arrow` | `from`, `to` (points), `curve` (0 straight, ±0.1–0.5 curved), `double_headed` |
| `line` | `from`, `to` |
| `rect` | `rect`, `radius`, `padding` |
| `ellipse` | `rect`, `padding` |
| `highlight` | `rect` (semi-transparent marker) |
| `freehand` | `points` (list of `[x, y]`) |
| `text` | `at`, `text`, `size`, `bold`, `background` (pill color) |
| `step` | `at`, `number` (counts up when omitted), `radius` |
| `blur` | `rect`, `radius`, `padding` |
| `pixelate` | `rect`, `block`, `padding` |
| `redact` | `rect`, `padding` (solid box) |
| `spotlight` | `rect`, `dim` (0–1, default 0.55), `padding` |
| `magnify` | `source` (point to enlarge), `at` (where the loupe goes), `radius`, `zoom` |
| `image` | `path`, `rect` (logo or second screenshot) |

**Backdrop**: the background is one of `preset` (a gradient or a procedural wallpaper, see `presets`), `colors` (one for a solid color, two or more for a gradient; with `"style": "mesh"` 2–6 colors blend into a smooth mesh placed by `seed`) or `image` (a picture file, scaled to cover; `blur` softens it).
The frame: `padding`, `radius` (image corners), `corners` (`"round"` or `"continuous"`), `inset` (px between the image and its frame) with `inset_color` (default: the image edge color), `border` (`{"width": 2, "color": "#FFFFFF66"}`), `aspect` (`"16:9"`, `"1:1"`, `"4:5"`…; padding grows to fit).
Shadow: `shadow: false` turns it off; `shadow_opacity`, `shadow_blur` and `shadow_distance` set it explicitly.
`angle` (default 135) applies to gradients.

```json
{ "annotations": [],
  "backdrop": { "colors": ["#0F172A", "#7C3AED", "#DB2777"], "style": "mesh", "seed": 4,
                "padding": 96, "radius": 18, "inset": 10, "inset_color": "#FFFFFF",
                "shadow_opacity": 0.45, "shadow_blur": 40, "shadow_distance": 24 } }
```

**Video overlays** are annotations with a time range in seconds of the source video:

```json
[
  { "start": 1.0, "end": 4.0, "type": "text", "at": [80, 60], "text": "Connect your repo", "size": 44, "bold": true, "color": "#FFFFFF", "background": "#111827" },
  { "start": 2.0, "end": 4.0, "type": "arrow", "from": [900, 520], "to": [640, 360] }
]
```

The CLI's `--overlays` also accepts the list wrapped as `{"overlays": [...]}`, and `--notes` accepts [step notes](../../docs/styled-video/) as `{"notes": [...]}`.
Points and rectangles are pixels of the video, or text targets found by OCR in the frame at the overlay's `start`; check them with `extract_frame` and `ocr_image`.
