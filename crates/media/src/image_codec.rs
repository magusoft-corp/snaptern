//! Still images in every format Snaptern opens and saves.
//!
//! * PNG, JPEG, WebP (and BMP, GIF, TIFF for opening) stay in-process with the `image` crate.
//! * AVIF: FFmpeg with libaom (4:4:4 still picture, alpha as a second item) and libdav1d.
//! * HEIC: FFmpeg's libx265 codes 512×512 tiles, [`crate::heif`] writes the grid file;
//!   FFmpeg ≥ 7.1 decodes grids (stream groups) and applies `irot`/`imir`.
//! * JPEG XL: FFmpeg's libjxl, or the statically linked libjxl with the `libjxl` feature
//!   (macOS, whose bundled FFmpeg has no libjxl).
//!
//! Display P3 AVIF/HEIC files (iPhone photos) are converted to sRGB after decoding.

use crate::process::{FfmpegProcess, SpawnOptions, hide_console};
use crate::{MediaError, ffmpeg_path, heif};
use image::{ImageEncoder, RgbaImage};
use snaptern_core::settings::ImageFormat;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Extensions of every image file Snaptern opens (lower case).
pub const OPEN_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff", "avif", "heic", "heif", "hif", "jxl",
];

/// Whether `path` has the extension of an image Snaptern opens.
pub fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| OPEN_EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

const NATIVE_JXL: bool = cfg!(feature = "libjxl");

/// Longest side of a HEIC coded as one picture (HEVC level 6 and hardware decoders top out
/// around 8K); larger images become a grid of tiles.
const HEIC_SINGLE_MAX: u32 = 8192;

/// Side of the HEVC tiles of large HEIC files (what iPhones write).
const HEIC_TILE: u32 = 512;

const JXL_CODESTREAM: &[u8] = &[0xff, 0x0a];
const JXL_CONTAINER: &[u8] = &[
    0x00, 0x00, 0x00, 0x0c, b'J', b'X', b'L', b' ', 0x0d, 0x0a, 0x87, 0x0a,
];
const AVIF_BRANDS: [&[u8; 4]; 2] = [b"avif", b"avis"];
const HEIF_BRANDS: [&[u8; 4]; 9] = [
    b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx", b"mif1", b"msf1", b"heif",
];

fn img_err(e: impl std::fmt::Display) -> MediaError {
    MediaError::Image(e.to_string())
}

/// AVIF, HEIC/HEIF or JPEG XL, recognised by content: the formats this module decodes
/// itself. `None` for everything else (left to the `image` crate).
pub fn sniff(head: &[u8]) -> Option<ImageFormat> {
    if head.starts_with(JXL_CODESTREAM) || head.starts_with(JXL_CONTAINER) {
        return Some(ImageFormat::Jxl);
    }
    if head.len() < 12 || &head[4..8] != b"ftyp" {
        return None;
    }
    let size = u32::from_be_bytes(head[..4].try_into().ok()?) as usize;
    let end = size.clamp(12, head.len());
    let brands: Vec<&[u8]> = std::iter::once(&head[8..12])
        .chain(
            head.get(16..end)
                .unwrap_or_default()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| &b[..]),
        )
        .collect();
    if brands
        .iter()
        .any(|b| AVIF_BRANDS.iter().any(|a| &a[..] == *b))
    {
        Some(ImageFormat::Avif)
    } else if brands
        .iter()
        .any(|b| HEIF_BRANDS.iter().any(|a| &a[..] == *b))
    {
        Some(ImageFormat::Heic)
    } else {
        None
    }
}

// ------------------------------------------------------------------------------ decoding

/// Opens any image Snaptern supports (content decides, not the extension).
pub fn open_image(path: &Path) -> Result<RgbaImage, MediaError> {
    let mut head = [0u8; 64];
    let n = {
        let mut f = std::fs::File::open(path)?;
        let mut n = 0;
        while n < head.len() {
            match f.read(&mut head[n..])? {
                0 => break,
                k => n += k,
            }
        }
        n
    };
    match sniff(&head[..n]) {
        Some(format) => decode_file(path, format, None),
        None => decode_upright(image::ImageReader::open(path)?.with_guessed_format()?),
    }
}

/// Decodes with the `image` crate and applies the EXIF orientation, so a portrait phone
/// photo (landscape pixels tagged "rotate 90°") comes out upright.
fn decode_upright<R: std::io::BufRead + std::io::Seek>(
    reader: image::ImageReader<R>,
) -> Result<RgbaImage, MediaError> {
    use image::ImageDecoder;
    let mut decoder = reader.into_decoder().map_err(img_err)?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(decoder).map_err(img_err)?;
    img.apply_orientation(orientation);
    Ok(img.into_rgba8())
}

/// Decodes an image held in memory.
pub fn decode_image(bytes: &[u8]) -> Result<RgbaImage, MediaError> {
    match sniff(bytes) {
        #[cfg(feature = "libjxl")]
        Some(ImageFormat::Jxl) => crate::jxl_native::decode(bytes),
        Some(format) => {
            // FFmpeg's HEIF/AVIF demuxer needs a seekable file.
            let mut tmp = tempfile::Builder::new()
                .prefix("snaptern-decode-")
                .suffix(&format!(".{}", format.extension()))
                .tempfile()?;
            tmp.write_all(bytes)?;
            tmp.flush()?;
            decode_file(tmp.path(), format, Some(bytes))
        }
        None => decode_upright(
            image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?,
        ),
    }
}

fn decode_file(
    path: &Path,
    format: ImageFormat,
    bytes: Option<&[u8]>,
) -> Result<RgbaImage, MediaError> {
    if format == ImageFormat::Jxl && NATIVE_JXL {
        #[cfg(feature = "libjxl")]
        return match bytes {
            Some(b) => crate::jxl_native::decode(b),
            None => crate::jxl_native::decode(&std::fs::read(path)?),
        };
    }
    let info = if format == ImageFormat::Jxl {
        None
    } else {
        let owned;
        let data = match bytes {
            Some(b) => b,
            None => {
                owned = std::fs::read(path)?;
                &owned
            }
        };
        heif::inspect(data)
    };
    let info = info.unwrap_or_default();
    // FFmpeg rounds `clap` crops to even sizes (and fails on 1 px); crop here instead,
    // unless a rotation makes the coordinates FFmpeg's business.
    let own_crop = info.crop.filter(|_| !info.transformed);
    // FFmpeg exposes an auxiliary alpha image as a stream of its own; merge it when the
    // primary item is a single picture (alpha of grids and overlays is not supported).
    let mut img = match info.alpha_streams {
        Some(streams) => ffmpeg_decode(path, Some(streams), own_crop.is_some())
            .or_else(|_| ffmpeg_decode(path, None, own_crop.is_some()))?,
        None => ffmpeg_decode(path, None, own_crop.is_some())?,
    };
    // FFmpeg before 8.1 (e.g. distribution builds) returns the first tile of a grid: put
    // the tiles together here, in item order, row by row.
    if let Some((w, h)) = info.size.filter(|_| info.grid && !info.transformed)
        && (img.width() + 1 < w || img.height() + 1 < h)
    {
        let (tw, th) = (img.width().max(1), img.height().max(1));
        let (cols, rows) = (w.div_ceil(tw), h.div_ceil(th));
        if (cols * rows) as usize == info.coded {
            img = ffmpeg_decode_tiles(path, cols, rows, tw, th)?;
        }
    }
    if let Some((x, y, w, h)) = own_crop
        && x + w <= img.width()
        && y + h <= img.height()
    {
        img = image::imageops::crop_imm(&img, x, y, w, h).to_image();
    }
    // FFmpeg 8.1 returns a one-tile grid uncropped, and rounds odd grid sizes down to even
    // ones (4:2:0); the grid's `ispe` has the real size.
    if let Some((w, h)) = info.size.filter(|_| info.grid && !info.transformed)
        && img.width() + 1 >= w
        && img.height() + 1 >= h
        && (img.width(), img.height()) != (w, h)
    {
        img = fit_size(&img, w, h);
    }
    if info.primaries == Some(12) || info.icc.as_deref().is_some_and(icc_is_display_p3) {
        display_p3_to_srgb(&mut img);
    }
    Ok(img)
}

/// The default picture of `path` as RGBA, or video streams `(colour, alpha)` merged.
/// `codec_crop_only` ignores the container's `clap`.
fn ffmpeg_decode(
    path: &Path,
    alpha: Option<(usize, usize)>,
    codec_crop_only: bool,
) -> Result<RgbaImage, MediaError> {
    let mut args: Vec<String> = Vec::new();
    if codec_crop_only {
        args.extend(["-apply_cropping".into(), "codec".into()]);
    }
    args.extend(["-i".into(), path.to_string_lossy().into_owned()]);
    if let Some((colour, alpha)) = alpha {
        args.extend([
            "-filter_complex".into(),
            format!("[0:v:{colour}][0:v:{alpha}]alphamerge[o]"),
            "-map".into(),
            "[o]".into(),
        ]);
    }
    args.extend(
        [
            "-frames:v",
            "1",
            "-pix_fmt",
            "rgba",
            "-c:v",
            "pam",
            "-f",
            "image2pipe",
            "pipe:1",
        ]
        .map(String::from),
    );
    let mut p = FfmpegProcess::spawn_with(
        &args,
        SpawnOptions {
            pipe_stdout: true,
            ..Default::default()
        },
    )?;
    let mut out = BufReader::with_capacity(1 << 20, p.take_stdout().expect("stdout piped"));
    let frame = crate::frames::read_pam(&mut out);
    // Drain anything left so ffmpeg can exit.
    let _ = std::io::copy(&mut out, &mut std::io::sink());
    drop(out);
    let waited = p.wait();
    match frame {
        Ok(Some(img)) => Ok(img),
        Ok(None) => Err(waited
            .err()
            .unwrap_or_else(|| img_err("FFmpeg decoded no picture"))),
        Err(e) => Err(waited.err().unwrap_or(e)),
    }
}

/// Decodes the `cols`×`rows` tiles of a grid file (streams in row order) as one picture.
fn ffmpeg_decode_tiles(
    path: &Path,
    cols: u32,
    rows: u32,
    tw: u32,
    th: u32,
) -> Result<RgbaImage, MediaError> {
    let tmp = std::env::temp_dir().join(format!(
        "snaptern-tiles-{}-{}.png",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let mut canvas = RgbaImage::new(cols * tw, rows * th);
    let result = (|| {
        for i in 0..cols * rows {
            let args: Vec<String> = [
                "-v",
                "error",
                "-i",
                &path.to_string_lossy(),
                "-map",
                &format!("0:v:{i}"),
                "-frames:v",
                "1",
                "-pix_fmt",
                "rgba",
                "-c:v",
                "png",
                "-update",
                "1",
                "-y",
                &tmp.to_string_lossy(),
            ]
            .map(String::from)
            .to_vec();
            FfmpegProcess::spawn_with(&args, SpawnOptions::default())?.wait()?;
            let tile = image::open(&tmp).map_err(img_err)?.into_rgba8();
            image::imageops::replace(
                &mut canvas,
                &tile,
                i64::from(i % cols * tw),
                i64::from(i / cols * th),
            );
        }
        Ok(canvas)
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

/// Crops `img` to `w`×`h`, repeating the last row/column where it is smaller.
fn fit_size(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let (sw, sh) = img.dimensions();
    RgbaImage::from_fn(w, h, |x, y| *img.get_pixel(x.min(sw - 1), y.min(sh - 1)))
}

fn icc_is_display_p3(icc: &[u8]) -> bool {
    let needle: &[u8] = b"Display P3";
    let wide: Vec<u8> = needle.iter().flat_map(|&b| [0, b]).collect();
    icc.windows(needle.len()).any(|w| w == needle) || icc.windows(wide.len()).any(|w| w == wide)
}

/// Converts Display P3 pixels (sRGB transfer, D65) to sRGB, clipping out-of-gamut colours.
pub fn display_p3_to_srgb(img: &mut RgbaImage) {
    const M: [[f32; 3]; 3] = [
        [1.224_940_2, -0.224_940_4, 0.0],
        [-0.042_056_955, 1.042_057, 0.0],
        [-0.019_637_555, -0.078_636_05, 1.098_273_6],
    ];
    let to_linear: Vec<f32> = (0..256)
        .map(|v| {
            let c = v as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
        .collect();
    const STEPS: usize = 4096;
    let to_srgb: Vec<u8> = (0..=STEPS)
        .map(|i| {
            let l = i as f32 / STEPS as f32;
            let c = if l <= 0.003_130_8 {
                l * 12.92
            } else {
                1.055 * l.powf(1.0 / 2.4) - 0.055
            };
            (c * 255.0).round().clamp(0.0, 255.0) as u8
        })
        .collect();
    for p in img.pixels_mut() {
        let lin = [
            to_linear[p[0] as usize],
            to_linear[p[1] as usize],
            to_linear[p[2] as usize],
        ];
        for (c, row) in M.iter().enumerate() {
            let v = (row[0] * lin[0] + row[1] * lin[1] + row[2] * lin[2]).clamp(0.0, 1.0);
            p[c] = to_srgb[(v * STEPS as f32).round() as usize];
        }
    }
}

/// Lets `image::open`, `image::load_from_memory` and friends decode AVIF, HEIC/HEIF and
/// JPEG XL everywhere in the process. Cheap; call once at startup.
pub fn register_image_hooks() {
    static DONE: OnceLock<()> = OnceLock::new();
    DONE.get_or_init(|| {
        for ext in ["avif", "heic", "heif", "hif", "jxl"] {
            image::hooks::register_decoding_hook(
                ext.into(),
                Box::new(|mut reader| {
                    let mut bytes = Vec::new();
                    reader.read_to_end(&mut bytes)?;
                    let img = decode_image(&bytes)
                        .map_err(|e| image::ImageError::IoError(std::io::Error::other(e)))?;
                    Ok(Box::new(Decoded(img)))
                }),
            );
        }
        const MASK: &[u8] = &[0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
        image::hooks::register_format_detection_hook("jxl".into(), JXL_CODESTREAM, None);
        image::hooks::register_format_detection_hook("jxl".into(), JXL_CONTAINER, None);
        for sig in &AVIF_SIGNATURES {
            image::hooks::register_format_detection_hook("avif".into(), sig, Some(MASK));
        }
        for sig in &HEIF_SIGNATURES {
            image::hooks::register_format_detection_hook("heic".into(), sig, Some(MASK));
        }
    });
}

/// `????ftypXXXX`: the start of an ISOBMFF file whose major brand is `XXXX`.
const fn ftyp_signature(brand: &[u8; 4]) -> [u8; 12] {
    [
        0, 0, 0, 0, b'f', b't', b'y', b'p', brand[0], brand[1], brand[2], brand[3],
    ]
}

static AVIF_SIGNATURES: [[u8; 12]; 2] = [
    ftyp_signature(AVIF_BRANDS[0]),
    ftyp_signature(AVIF_BRANDS[1]),
];

static HEIF_SIGNATURES: [[u8; 12]; 9] = {
    let mut out = [[0u8; 12]; 9];
    let mut i = 0;
    while i < 9 {
        out[i] = ftyp_signature(HEIF_BRANDS[i]);
        i += 1;
    }
    out
};

/// An already decoded picture handed to the `image` crate.
struct Decoded(RgbaImage);

impl image::ImageDecoder for Decoded {
    fn dimensions(&self) -> (u32, u32) {
        self.0.dimensions()
    }

    fn color_type(&self) -> image::ColorType {
        image::ColorType::Rgba8
    }

    fn read_image(self, buf: &mut [u8]) -> image::ImageResult<()> {
        buf.copy_from_slice(self.0.as_raw());
        Ok(())
    }

    fn read_image_boxed(self: Box<Self>, buf: &mut [u8]) -> image::ImageResult<()> {
        (*self).read_image(buf)
    }
}

// ------------------------------------------------------------------------------ encoding

/// FFmpeg's encoder list, read once.
fn ffmpeg_encoders() -> &'static str {
    static LIST: OnceLock<String> = OnceLock::new();
    LIST.get_or_init(|| {
        let Some(exe) = ffmpeg_path() else {
            return String::new();
        };
        let mut cmd = std::process::Command::new(exe);
        cmd.args(["-hide_banner", "-nostdin", "-encoders"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        hide_console(&mut cmd);
        cmd.output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    })
}

fn has_encoder(name: &str) -> bool {
    ffmpeg_encoders()
        .lines()
        .any(|l| l.split_whitespace().nth(1) == Some(name))
}

fn avif_encoder() -> Option<&'static str> {
    ["libaom-av1", "libsvtav1"]
        .into_iter()
        .find(|e| has_encoder(e))
}

/// Whether saved AVIF files keep transparency (needs FFmpeg's libaom; with SVT-AV1 only,
/// transparent pixels are blended onto white).
pub fn avif_keeps_alpha() -> bool {
    avif_encoder() == Some("libaom-av1")
}

/// Whether this installation can save `format` (AVIF, HEIC and JPEG XL need FFmpeg's
/// encoders, or the linked libjxl). Runs `ffmpeg -encoders` once.
pub fn can_encode(format: ImageFormat) -> bool {
    match format {
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Webp => true,
        ImageFormat::Avif => avif_encoder().is_some(),
        ImageFormat::Heic => has_encoder("libx265"),
        ImageFormat::Jxl => NATIVE_JXL || has_encoder("libjxl"),
    }
}

fn missing(format: ImageFormat) -> MediaError {
    MediaError::Image(format!(
        "saving {} needs an FFmpeg with its encoder, and this one has none",
        format.label()
    ))
}

/// libavif's quality scale: 100 → quantizer 0, 0 → 63.
fn avif_crf(quality: u8) -> u32 {
    (f32::from(100 - quality.min(100)) * 0.63).round() as u32
}

/// libheif's quality scale for x265: crf = (100 − quality) / 2.
fn heic_crf(quality: u8) -> u32 {
    (f32::from(100 - quality.min(100)) * 0.5).round().min(51.0) as u32
}

/// cjxl's quality → Butteraugli distance; 100 is lossless (distance 0).
fn jxl_distance(quality: u8) -> f32 {
    let q = f32::from(quality.clamp(1, 100));
    if q >= 100.0 {
        0.0
    } else if q >= 30.0 {
        0.1 + (100.0 - q) * 0.09
    } else {
        (6.4 + 2.5f32.powf((30.0 - q) / 5.0) / 6.25).min(25.0)
    }
}

fn is_opaque(img: &RgbaImage) -> bool {
    img.pixels().all(|p| p[3] == 255)
}

/// RGB with transparency blended onto white (for formats without alpha).
fn flatten_white(img: &RgbaImage) -> image::RgbImage {
    let (w, h) = img.dimensions();
    let mut rgb = image::RgbImage::new(w, h);
    for (dst, src) in rgb.pixels_mut().zip(img.pixels()) {
        let a = u16::from(src[3]);
        for i in 0..3 {
            dst[i] = ((u16::from(src[i]) * a + 255 * (255 - a) + 127) / 255) as u8;
        }
    }
    rgb
}

const COLOUR_PARAMS: &str =
    "setparams=colorspace=bt709:range=pc:color_primaries=bt709:color_trc=iec61966-2-1";

/// Encodes `img` as `format`. `quality` (1–100) applies to JPEG, AVIF, HEIC and JPEG XL
/// (100 = lossless JPEG XL); PNG and WebP are always lossless. JPEG and HEIC flatten
/// transparency onto white.
pub fn encode_image(
    img: &RgbaImage,
    format: ImageFormat,
    quality: u8,
) -> Result<Vec<u8>, MediaError> {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Err(img_err("the image is empty"));
    }
    let mut out = Vec::new();
    match format {
        ImageFormat::Png => image::codecs::png::PngEncoder::new_with_quality(
            &mut out,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Adaptive,
        )
        .write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
        .map_err(img_err)?,
        ImageFormat::Jpeg => {
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100))
                .write_image(
                    flatten_white(img).as_raw(),
                    w,
                    h,
                    image::ExtendedColorType::Rgb8,
                )
                .map_err(img_err)?
        }
        ImageFormat::Webp => image::codecs::webp::WebPEncoder::new_lossless(&mut out)
            .write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
            .map_err(img_err)?,
        ImageFormat::Heic => out = encode_heic(img, quality)?,
        #[cfg(feature = "libjxl")]
        ImageFormat::Jxl => {
            out = crate::jxl_native::encode(img, jxl_distance(quality), is_opaque(img))?
        }
        _ => {
            let tmp = tempfile::Builder::new()
                .prefix("snaptern-encode-")
                .suffix(&format!(".{}", format.extension()))
                .tempfile()?;
            ffmpeg_encode(img, format, quality, tmp.path())?;
            out = std::fs::read(tmp.path())?;
        }
    }
    Ok(out)
}

/// Encodes `img` into `path` without ever leaving a half-written file: it writes a hidden
/// sibling first and renames it over `path`.
pub fn write_image(
    img: &RgbaImage,
    format: ImageFormat,
    quality: u8,
    path: &Path,
) -> Result<(), MediaError> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp: PathBuf = path.with_file_name(format!(".{name}.snaptern-saving"));
    let written = match format {
        ImageFormat::Avif => ffmpeg_encode(img, format, quality, &tmp),
        ImageFormat::Jxl if !NATIVE_JXL => ffmpeg_encode(img, format, quality, &tmp),
        _ => encode_image(img, format, quality)
            .and_then(|bytes| std::fs::write(&tmp, bytes).map_err(Into::into)),
    };
    match written.and_then(|()| std::fs::rename(&tmp, path).map_err(Into::into)) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn s(v: impl ToString) -> String {
    v.to_string()
}

/// One raw picture on stdin; `rate` is its frame rate (x265 scales CRF with the frame rate).
fn raw_input(pix_fmt: &str, w: u32, h: u32, rate: &str) -> Vec<String> {
    vec![
        s("-f"),
        s("rawvideo"),
        s("-pix_fmt"),
        s(pix_fmt),
        s("-s"),
        format!("{w}x{h}"),
        s("-framerate"),
        s(rate),
        s("-i"),
        s("pipe:0"),
    ]
}

/// AVIF or JPEG XL through FFmpeg into `path`.
fn ffmpeg_encode(
    img: &RgbaImage,
    format: ImageFormat,
    quality: u8,
    path: &Path,
) -> Result<(), MediaError> {
    let (w, h) = img.dimensions();
    let opaque = is_opaque(img);
    let mut args = vec![s("-y")];
    let rgb;
    let pixels: &[u8] = match format {
        ImageFormat::Avif => {
            let encoder = avif_encoder().ok_or_else(|| missing(format))?;
            let aom = encoder == "libaom-av1";
            // Chroma at full resolution keeps coloured text sharp (AV1 High profile);
            // SVT-AV1 only codes 4:2:0.
            let chroma = if aom { "yuv444p" } else { "yuv420p" };
            let colour = format!(
                "scale=out_color_matrix=bt709:out_range=pc,format={chroma},{COLOUR_PARAMS}"
            );
            // SVT-AV1 can't code the one-plane alpha image the AVIF muxer needs (the
            // Windows ARM FFmpeg has no libaom): transparency is blended onto white there.
            let pixels: &[u8] = if opaque {
                args.extend(raw_input("rgba", w, h, "25"));
                args.extend([s("-vf"), colour]);
                img.as_raw()
            } else if !aom {
                rgb = flatten_white(img);
                args.extend(raw_input("rgb24", w, h, "25"));
                args.extend([s("-vf"), colour]);
                rgb.as_raw()
            } else {
                args.extend(raw_input("rgba", w, h, "25"));
                args.extend([
                    s("-filter_complex"),
                    format!(
                        "[0]split[c][a];[c]{colour}[cy];[a]alphaextract,format=gray,{COLOUR_PARAMS}[ay]"
                    ),
                    s("-map"),
                    s("[cy]"),
                    s("-map"),
                    s("[ay]"),
                ]);
                img.as_raw()
            };
            args.extend([s("-c:v"), s(encoder), s("-crf"), s(avif_crf(quality))]);
            if aom {
                args.extend(
                    [
                        "-still-picture",
                        "1",
                        "-usage",
                        "allintra",
                        "-cpu-used",
                        "6",
                    ]
                    .map(s),
                );
            } else {
                args.extend(["-preset", "8"].map(s));
            }
            args.extend([s("-frames:v"), s("1"), s("-f"), s("avif")]);
            pixels
        }
        ImageFormat::Jxl => {
            if !has_encoder("libjxl") {
                return Err(missing(format));
            }
            let pixels: &[u8] = if opaque {
                rgb = image::DynamicImage::ImageRgba8(img.clone()).into_rgb8();
                args.extend(raw_input("rgb24", w, h, "25"));
                rgb.as_raw()
            } else {
                args.extend(raw_input("rgba", w, h, "25"));
                img.as_raw()
            };
            args.extend([
                s("-c:v"),
                s("libjxl"),
                s("-distance"),
                format!("{:.3}", jxl_distance(quality)),
                s("-effort"),
                s("7"),
                s("-frames:v"),
                s("1"),
                s("-update"),
                s("1"),
                s("-f"),
                s("image2"),
            ]);
            pixels
        }
        other => {
            return Err(img_err(format!(
                "{} is not encoded with FFmpeg",
                other.label()
            )));
        }
    };
    args.push(path.to_string_lossy().into_owned());
    let mut p = FfmpegProcess::spawn(&args, true)?;
    let fed = p
        .stdin()
        .expect("stdin piped")
        .write_all(pixels)
        .map_err(MediaError::from);
    let done = p.finish();
    done?;
    fed
}

/// HEIC: libx265 codes the picture (Main profile, full-range BT.709 4:2:0) as one picture,
/// or as 512×512 tiles when a side exceeds [`HEIC_SINGLE_MAX`] (each an IDR picture);
/// [`heif::write`] stores it.
fn encode_heic(img: &RgbaImage, quality: u8) -> Result<Vec<u8>, MediaError> {
    if !has_encoder("libx265") {
        return Err(missing(ImageFormat::Heic));
    }
    let (w, h) = img.dimensions();
    // x265 refuses pictures under 64 px and 4:2:0 needs even sizes; `clap` or the grid
    // crops the padding away.
    let (tw, th, cols, rows) = if w <= HEIC_SINGLE_MAX && h <= HEIC_SINGLE_MAX {
        let even = |v: u32| (v.div_ceil(2) * 2).max(64);
        (even(w), even(h), 1, 1)
    } else {
        let tile = |v: u32| (v.div_ceil(8) * 8).clamp(64, HEIC_TILE);
        let (tw, th) = (tile(w), tile(h));
        (tw, th, w.div_ceil(tw), h.div_ceil(th))
    };
    let (pw, ph) = (cols * tw, rows * th);
    // Pad by repeating the last row/column, so the padding costs almost no bits.
    let flat = flatten_white(img);
    let mut padded = vec![0u8; (pw * ph * 3) as usize];
    for y in 0..ph {
        let src_row = y.min(h - 1);
        let dst = &mut padded[(y * pw * 3) as usize..((y + 1) * pw * 3) as usize];
        let src = &flat.as_raw()[(src_row * w * 3) as usize..((src_row + 1) * w * 3) as usize];
        dst[..src.len()].copy_from_slice(src);
        let last = [src[src.len() - 3], src[src.len() - 2], src[src.len() - 1]];
        for px in dst[src.len()..].as_chunks_mut::<3>().0 {
            *px = last;
        }
    }
    let untile = if cols * rows > 1 {
        format!("untile={cols}x{rows},")
    } else {
        String::new()
    };
    // untile multiplies the frame rate by the tile count: every tile is coded at 25 fps,
    // the rate the quality scale was calibrated at.
    let mut args = raw_input("rgb24", pw, ph, &format!("25/{}", cols * rows));
    args.extend([
        s("-vf"),
        format!("{untile}scale=out_color_matrix=bt709:out_range=pc,format=yuv420p,{COLOUR_PARAMS}"),
        s("-c:v"),
        s("libx265"),
        s("-preset"),
        s("medium"),
        s("-crf"),
        s(heic_crf(quality)),
        // Every tile an IDR picture; keyint > 1 keeps the Main profile (x265 signals the
        // RExt "Main Intra" profile for keyint=1, which Apple's decoders may refuse).
        s("-force_key_frames"),
        s("expr:1"),
        s("-forced-idr"),
        s("1"),
        s("-x265-params"),
        s("info=0:log-level=error:bframes=0:open-gop=0"),
        s("-f"),
        s("hevc"),
        s("pipe:1"),
    ]);
    let mut p = FfmpegProcess::spawn_with(
        &args,
        SpawnOptions {
            pipe_stdin: true,
            pipe_stdout: true,
            ..Default::default()
        },
    )?;
    let mut stdout = p.take_stdout().expect("stdout piped");
    let reader = std::thread::Builder::new()
        .name("heic-encode".into())
        .spawn(move || {
            let mut v = Vec::new();
            stdout.read_to_end(&mut v).map(|_| v)
        })?;
    let fed = p.stdin().expect("stdin piped").write_all(&padded);
    let done = p.finish();
    let stream = reader
        .join()
        .map_err(|_| img_err("HEIC reader thread panicked"))??;
    done?;
    fed?;
    let tiles = heif::split_hevc(&stream)?;
    if tiles.pictures.len() != (cols * rows) as usize {
        return Err(img_err(format!(
            "x265 returned {} pictures for {} tiles",
            tiles.pictures.len(),
            cols * rows
        )));
    }
    heif::write(&heif::HeifImage {
        width: w,
        height: h,
        coded_width: tw,
        coded_height: th,
        columns: cols,
        rows,
        hvcc: &heif::hvcc(&tiles)?,
        pictures: &tiles.pictures,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_new_formats_only() {
        assert_eq!(sniff(&[0xff, 0x0a, 1]), Some(ImageFormat::Jxl));
        assert_eq!(sniff(JXL_CONTAINER), Some(ImageFormat::Jxl));
        let ftyp = |major: &[u8; 4], compat: &[u8]| {
            let mut v = ((16 + compat.len()) as u32).to_be_bytes().to_vec();
            v.extend_from_slice(b"ftyp");
            v.extend_from_slice(major);
            v.extend_from_slice(&[0; 4]);
            v.extend_from_slice(compat);
            v
        };
        assert_eq!(sniff(&ftyp(b"avif", b"mif1")), Some(ImageFormat::Avif));
        assert_eq!(sniff(&ftyp(b"mif1", b"avifmiaf")), Some(ImageFormat::Avif));
        assert_eq!(sniff(&ftyp(b"heic", b"mif1")), Some(ImageFormat::Heic));
        assert_eq!(sniff(&ftyp(b"mif1", b"heic")), Some(ImageFormat::Heic));
        assert_eq!(sniff(&ftyp(b"isom", b"mp41")), None);
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n...."), None);
    }

    #[test]
    fn quality_scales() {
        assert_eq!(avif_crf(100), 0);
        assert_eq!(avif_crf(50), 32);
        assert_eq!(avif_crf(1), 62);
        assert_eq!(heic_crf(50), 25);
        assert_eq!(heic_crf(1), 50);
        assert_eq!(jxl_distance(100), 0.0);
        assert!((jxl_distance(90) - 1.0).abs() < 1e-6);
        assert!(jxl_distance(1) > jxl_distance(29));
    }

    #[test]
    fn p3_white_and_grey_stay_put() {
        let mut img = RgbaImage::from_pixel(2, 1, image::Rgba([255, 255, 255, 255]));
        img.put_pixel(1, 0, image::Rgba([128, 128, 128, 7]));
        display_p3_to_srgb(&mut img);
        assert_eq!(img.get_pixel(0, 0).0, [255, 255, 255, 255]);
        assert_eq!(img.get_pixel(1, 0).0, [128, 128, 128, 7]);
        let mut red = RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]));
        display_p3_to_srgb(&mut red);
        assert_eq!(red.get_pixel(0, 0).0[..2], [255, 0]);
    }

    #[test]
    fn extensions() {
        assert!(is_image_path(Path::new("a.HEIC")));
        assert!(is_image_path(Path::new("a.jxl")));
        assert!(!is_image_path(Path::new("a.mp4")));
    }
}
