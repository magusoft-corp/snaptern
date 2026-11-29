# High-compression image formats (AVIF, HEIC, JPEG XL)

Snaptern opens and saves AVIF, HEIC/HEIF and JPEG XL next to PNG, JPEG and WebP (and still opens BMP, GIF and TIFF).
Everything stays offline and reuses the bundled FFmpeg wherever it can.
This note records the measurements behind the choices.

## What runs where

| Format | Open | Save | Added size |
|---|---|---|---|
| PNG, JPEG, WebP | `image` crate, in-process | `image` crate, in-process | – |
| AVIF | FFmpeg (libdav1d), alpha merged from the auxiliary image | FFmpeg libaom, 4:4:4 still picture, `cpu-used 6`; libsvtav1 4:2:0 as fallback | 0 |
| HEIC/HEIF | FFmpeg ≥ 7.1 (grids via stream groups, `irot`/`imir`, `clap` cropped by Snaptern) | FFmpeg libx265 → our HEIF writer (`crates/media/src/heif.rs`) | 0 |
| JPEG XL (Linux, Windows) | FFmpeg libjxl | FFmpeg libjxl, effort 7 | 0 |
| JPEG XL (macOS) | linked libjxl (`jpegxl-rs`, feature `libjxl`) | linked libjxl | ≈ 5 MB |

`snaptern_media::image_codec::register_image_hooks()` registers the new formats with the `image` crate, so every `image::open` in the app and the tools (clipboard, backdrops, thumbnails, specs) reads them too.
Display P3 files (iPhone photos: `colr` nclx primaries 12, or a "Display P3" ICC profile) are converted to sRGB after decoding.

## Decisions

### JPEG XL decoding and the macOS encoder

The BtbN FFmpeg builds for Linux and Windows have libjxl; the macOS build (martin-riedl) does not.
Options measured on a 1920×1080 and a 3840×2160 screenshot (decode, including process start for FFmpeg):

| Decoder | 1080p lossless | 4K lossless | 4K lossy (d1) | Binary size |
|---|---:|---:|---:|---:|
| FFmpeg libjxl (subprocess) | 120 ms | 530 ms | 250 ms | 0 (bundled) |
| jxl-oxide 0.12 (Rust, threaded) | 150 ms | 550 ms | 690 ms | +3.3 MB |
| jxl-rs 0.8 via `image` hook (single thread) | 230 ms | 1000 ms | 230 ms | +3.5 MB |
| libjxl 0.13 linked (`jpegxl-rs` vendored) | 17 ms | 75–115 ms | 35 ms | +5 MB |

Encoder options for macOS:

- (a) Another macOS FFmpeg with libjxl: no verified, reproducible static build exists to download; building our own FFmpeg is out of scope.
- (b) Vendored libjxl via `jpegxl-rs` (CMake, C++17): same files as FFmpeg's libjxl (identical sizes), lossless effort 7 in 120–235 ms on 2–5 MP, decodes 5–10× faster than any other option.
- (c) `zune-jpegxl` (pure Rust, lossless only): it is libjxl's effort-1 "fast lossless" — 449 KB for a screenshot where PNG is 276 KB, so it loses to PNG.
  Rejected.
- `jxl-encoder` (pure Rust port of libjxl) is AGPL-3.0-only, which Snaptern (GPL-3.0-or-later) avoids, as it avoids gifski.

Chosen: (b) on macOS only (`[target.'cfg(target_os = "macos")'.dependencies] snaptern-media = { features = ["libjxl"] }` in the app and tools).
Linux and Windows keep FFmpeg's libjxl and add nothing.
jxl-oxide was not added: it would cost 3.3 MB on every platform to duplicate what FFmpeg (or libjxl on macOS) already does at the same speed.

### AVIF: libaom 4:4:4, quality 50

Screenshots are sharp, coloured text on flat colour.
At the same file size, 4:4:4 is about 7 dB better than 4:2:0 because 4:2:0 smears coloured text (PSNR on a 1920×1200 screenshot, libaom `allintra`, `cpu-used 6`):

| Chroma | crf | Size | PSNR | SSIM |
|---|---:|---:|---:|---:|
| 4:4:4 | 26 | 91 KB | 43.1 dB | 0.9976 |
| 4:4:4 | 32 | 79 KB | 41.5 dB | 0.9957 |
| 4:4:4 | 38 | 67 KB | 39.3 dB | 0.9921 |
| 4:2:0 | 20 | 72 KB | 32.9 dB | 0.9806 |
| 4:2:0 | 32 | 55 KB | 32.4 dB | 0.9775 |
| SVT-AV1 4:2:0 | 30 | 75 KB | – | 0.9773 |

`cpu-used 4` is 25 % smaller but 5× slower (2.5 s); `cpu-used 8` doubles the size.
AV1 tiles (`-tiles 2x2`) save 25 % time for 20 % more bytes, so they stay off.
The quality slider follows libavif's scale (crf = 63 × (100 − q) / 100); the default 50 is crf 32.
Colour is tagged as sRGB primaries and transfer, BT.709 matrix, full range; transparency is a monochrome auxiliary image.

### HEIC: one picture up to 8K, Apple-style grid above

The HEIF container is written by Snaptern (FFmpeg has no HEIF muxer): `ftyp heic/mif1`, `meta` with `hdlr pict`, `pitm`, `iloc` (v1), `iinf`/`infe` v2, `iprp` (`hvcC`, `ispe`, `colr nclx`, `pixi`, `clap`), `ipma`, `idat`, and `mdat`.

- Up to 8192 px a side the picture is one `hvc1` item, padded to even sizes (and at least 64 px, x265's minimum) and cropped back with `clap` — the layout libheif writes.
  It is about 3 % smaller than 512×512 tiles (61.4 vs 63.1 KB on a 1536×1024 crop) and needs no grid support from the reader.
- x265's CRF depends on the frame rate (the same picture at crf 25 is 103 KB at 25 fps and 197 KB at 1 fps), and FFmpeg's `untile` multiplies the rate by the tile count, so Snaptern feeds the picture at 25/tiles fps: every coded picture sees 25 fps, the rate the quality scale is calibrated at.
- Larger pictures (tall scrolling captures exceed HEVC's 16 888 px limit) become a `grid` of hidden 512×512 `hvc1` tiles sharing one `hvcC`, each an IDR picture — the layout of iPhone photos.
- x265 signals the RExt "Main Intra" profile when `keyint=1`; Snaptern keeps the Main profile and forces every frame to be an IDR picture with `-force_key_frames expr:1 -forced-idr 1` and `open-gop=0`.
- Quality follows libheif's scale (crf = (100 − q) / 2); the default 50 is crf 25.
- Transparency is flattened onto white: FFmpeg cannot merge HEIC alpha back, so a saved alpha would not survive reopening in Snaptern.
  The format hint says "No transparency".

FFmpeg 8.1 quirks handled in the decoder: it rounds `clap` crops down to even sizes and fails on 1-px crops (Snaptern decodes with `-apply_cropping codec` and crops itself), and it returns single-tile grids uncropped and odd grid sizes rounded down (Snaptern fits the result to the grid's `ispe`).

Validation: every HEIC Snaptern writes decodes with FFmpeg 8.1, libheif 1.21 (ImageMagick) and libheif 1.23.7 (pillow-heif) with identical PSNR.
Real iPhone XS Max photos (48-tile grid, −90° `irot`, Display P3) open upright and colour-converted; Nokia's conformance samples (grid, overlay with alpha, thumbnails, 10-bit 8256×5504) open.
AVIF and JPEG XL outputs were checked with libavif and libjxl (imagecodecs); lossless JPEG XL is bit-exact.

### JPEG XL: lossless by default

Lossless JPEG XL is exact and 27–56 % of Snaptern's PNG size on screenshots.
Lossy JPEG XL (XYB, Butteraugli distance from the quality slider by cjxl's formula, 90 → distance 1.0) is barely smaller than lossless on UI screenshots but wins on photos and wallpapers.
Effort 7 is libjxl's default; effort 9 saves another 10 % at 4–6× the time.

Note: libwebp's lossless encoder (not the `image` crate's) beats libjxl lossless by 2–3× on synthetic UI content (109 KB vs 284 KB on a 1920×1200 screenshot), because its LZ77 finds the repeated UI patterns.
Encoding WebP through FFmpeg's libwebp would shrink Snaptern's WebP files about 3× for ~100 ms more; that is left for a follow-up, as PNG/JPEG/WebP were kept in-process here.

## Size and speed

Screenshots: `real1` 1920×1200 code editor (dark), `real2` 2560×1440 admin table (light, coloured badges), `real3` 2880×1800 Retina desktop with photos, `light` and `wallpaper` are `docs/screenshots/editor-annotated.png` and `editor-backdrop-wallpaper.png` (2560×1600).
"vs PNG" compares with Snaptern's own PNG (fast compression).
Times on a 16-thread x86-64 laptop, Linux, encode/decode as Snaptern does it (FFmpeg subprocess included); JPEG XL on macOS (linked libjxl) in the second table.
Reproduce with `cargo run -p snaptern-media --example image_formats -- <out-dir> <images>`.

| Image | Format | Quality | Size (KB) | vs PNG | Encode (ms) | Decode (ms) |
|---|---|---|---:|---:|---:|---:|
| real1 | PNG | lossless | 506 | 100% | 24 | 12 |
| real1 | JPEG | 90 | 501 | 99% | 64 | 15 |
| real1 | WebP | lossless | 355 | 70% | 10 | 6 |
| real1 | AVIF | 50 | 82 | 16% | 541 | 73 |
| real1 | AVIF | 75 | 120 | 24% | 663 | 79 |
| real1 | HEIC | 50 | 103 | 20% | 167 | 42 |
| real1 | HEIC | 75 | 205 | 41% | 178 | 51 |
| real1 | JPEG XL | 100 | 284 | 56% | 218 | 303 |
| real1 | JPEG XL | 90 | 293 | 58% | 269 | 130 |
| real2 | PNG | lossless | 740 | 100% | 47 | 19 |
| real2 | JPEG | 90 | 680 | 92% | 116 | 22 |
| real2 | WebP | lossless | 528 | 71% | 13 | 11 |
| real2 | AVIF | 50 | 87 | 12% | 750 | 107 |
| real2 | AVIF | 75 | 129 | 18% | 836 | 121 |
| real2 | HEIC | 50 | 137 | 19% | 223 | 55 |
| real2 | JPEG XL | 100 | 387 | 52% | 318 | 395 |
| real2 | JPEG XL | 90 | 393 | 53% | 411 | 166 |
| real3 | PNG | lossless | 1486 | 100% | 67 | 26 |
| real3 | JPEG | 90 | 446 | 30% | 147 | 25 |
| real3 | WebP | lossless | 1018 | 69% | 22 | 25 |
| real3 | AVIF | 50 | 57 | 4% | 552 | 112 |
| real3 | HEIC | 50 | 71 | 5% | 230 | 62 |
| real3 | JPEG XL | 100 | 716 | 48% | 393 | 498 |
| real3 | JPEG XL | 90 | 203 | 14% | 515 | 187 |
| light | PNG | lossless | 376 | 100% | 49 | 22 |
| light | WebP | lossless | 206 | 55% | 12 | 10 |
| light | AVIF | 50 | 34 | 9% | 555 | 105 |
| light | HEIC | 50 | 38 | 10% | 194 | 49 |
| light | JPEG XL | 100 | 103 | 27% | 238 | 287 |
| wallpaper | PNG | lossless | 1312 | 100% | 55 | 26 |
| wallpaper | JPEG | 90 | 432 | 33% | 129 | 16 |
| wallpaper | WebP | lossless | 875 | 67% | 17 | 26 |
| wallpaper | AVIF | 50 | 39 | 3% | 627 | 96 |
| wallpaper | HEIC | 50 | 43 | 3% | 210 | 51 |
| wallpaper | JPEG XL | 100 | 455 | 35% | 392 | 406 |
| wallpaper | JPEG XL | 90 | 167 | 13% | 455 | 172 |


JPEG XL through the linked libjxl (macOS build, measured on the same machine):

| Image | Quality | Size (KB) | Encode (ms) | Decode (ms) |
|---|---|---:|---:|---:|
| real1 | 100 | 284 | 118 | 32 |
| real2 | 100 | 387 | 168 | 43 |
| real3 | 100 | 716 | 235 | 61 |
| real3 | 90 | 203 | 422 | 20 |
| wallpaper | 100 | 455 | 171 | 43 |

PSNR of the lossy files against the source (decoded with libavif, libheif and libjxl): AVIF 50 41.9–46.8 dB, AVIF 75 46.3–50.6 dB, HEIC 50 31.6–41.0 dB and HEIC 75 32.7–43.1 dB (4:2:0 caps coloured text near 33 dB), JPEG XL 90 38–49 dB.

## UI

- Settings › General › Saving: an "Image format" pop-up with all six formats, a one-line hint about size and where the files open, and a "Quality" slider remembered per format ("Lossless" for PNG, WebP and JPEG XL at 100).
- Editor › Export As…: a sheet with the format, its hint, quality and the resulting file size (encoded in the background 250 ms after the last change), then the save dialog.
- AVIF, HEIC and JPEG XL are written on a worker thread; the editor shows "Saving…"/"Exporting…" only when that takes over 150 ms, and quitting waits for running writes.
- Open dialogs, the viewer, drag and drop, backdrop pictures, the desktop entry, `Info.plist` and the Windows installer list `.avif`, `.heic`, `.heif`, `.hif` (open only) and `.jxl`.
- `snaptern-cli convert IN OUT [--format avif|heic|jxl|…] [--quality N]` and the MCP `convert_image` tool convert between all of them.

## Open questions

- Apple's decoders were not tested on a real device: 4:4:4 (AV1 High profile) AVIF in Safari/Preview, and single-picture HEIC with `clap`.
  Chrome and Firefox decode 4:4:4 AVIF (dav1d); libheif-made single-picture HEICs are widely opened by Photos.
- HEIC and AVIF grids with alpha, and HEIF overlays (`iovl`), open without transparency (FFmpeg limitation).
