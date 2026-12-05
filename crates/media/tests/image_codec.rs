//! Still-image round trips through every save format. AVIF/HEIC/JPEG XL tests are skipped
//! when the ffmpeg in use lacks the encoder (see `image_codec::can_encode`).

use image::{Rgba, RgbaImage};
use snaptern_core::settings::ImageFormat;
use snaptern_media::image_codec::{
    can_encode, decode_image, encode_image, open_image, register_image_hooks, sniff, write_image,
};

/// Screenshot-like content: flat UI panels, coloured "text" strokes, a gradient and a
/// transparent corner.
fn screenshot(alpha: bool) -> RgbaImage {
    RgbaImage::from_fn(1100, 600, |x, y| {
        if alpha && x < 200 && y < 120 {
            return Rgba([20, 120, 220, (x % 256) as u8]);
        }
        if y < 40 {
            return Rgba([236, 236, 236, 255]);
        }
        if (300..900).contains(&x) && (100..400).contains(&y) {
            // Rows of 2 px glyph-like strokes in three colours.
            let stroke = (y / 3) % 4 == 0 && (x / 5) % 3 != 0;
            let c = match (y / 60) % 3 {
                0 => [200, 30, 30],
                1 => [20, 120, 40],
                _ => [30, 30, 30],
            };
            return if stroke {
                Rgba([c[0], c[1], c[2], 255])
            } else {
                Rgba([255, 255, 255, 255])
            };
        }
        Rgba([(x * 255 / 1100) as u8, (y * 255 / 600) as u8, 160, 255])
    })
}

fn psnr(a: &RgbaImage, b: &RgbaImage) -> f64 {
    assert_eq!(a.dimensions(), b.dimensions());
    let mse: f64 = a
        .pixels()
        .zip(b.pixels())
        .map(|(p, q)| {
            (0..3)
                .map(|i| (f64::from(p[i]) - f64::from(q[i])).powi(2))
                .sum::<f64>()
        })
        .sum::<f64>()
        / (f64::from(a.width() * a.height()) * 3.0);
    if mse == 0.0 {
        f64::INFINITY
    } else {
        10.0 * (255.0f64 * 255.0 / mse).log10()
    }
}

fn available(format: ImageFormat) -> bool {
    if snaptern_media::ffmpeg_path().is_none() && !matches!(format, ImageFormat::Jxl) {
        eprintln!("skipped: ffmpeg not found");
        return false;
    }
    let ok = can_encode(format);
    if !ok {
        eprintln!("skipped: no {} encoder", format.label());
    }
    ok
}

fn round_trip(format: ImageFormat, quality: u8, alpha: bool) -> Option<(RgbaImage, RgbaImage)> {
    if !available(format) {
        return None;
    }
    let src = screenshot(alpha);
    let bytes = encode_image(&src, format, quality).unwrap();
    assert_eq!(sniff(&bytes), Some(format), "{format:?} is recognised");
    let back = decode_image(&bytes).unwrap();
    assert_eq!(back.dimensions(), src.dimensions(), "{format:?}");
    Some((src, back))
}

#[test]
fn jxl_lossless_is_exact_with_alpha() {
    let Some((src, back)) = round_trip(ImageFormat::Jxl, 100, true) else {
        return;
    };
    assert!(src == back, "lossless JPEG XL must round-trip exactly");
}

#[test]
fn jxl_lossy_is_close() {
    let Some((src, back)) = round_trip(ImageFormat::Jxl, 80, false) else {
        return;
    };
    let p = psnr(&src, &back);
    assert!(p > 30.0, "PSNR {p:.1}");
}

#[test]
fn avif_is_close_and_keeps_alpha() {
    let Some((src, back)) = round_trip(ImageFormat::Avif, 50, true) else {
        return;
    };
    if !snaptern_media::image_codec::avif_keeps_alpha() {
        // SVT-AV1 only: transparency is blended onto white.
        assert!(back.pixels().all(|p| p[3] == 255));
        return;
    }
    let p = psnr(&src, &back);
    assert!(p > 30.0, "PSNR {p:.1}");
    // The transparent ramp comes back as a ramp (within coding error).
    let a = |img: &RgbaImage, x| i32::from(img.get_pixel(x, 60)[3]);
    for x in [0, 60, 120, 199] {
        assert!((a(&src, x) - a(&back, x)).abs() <= 12, "alpha at {x}");
    }
    assert_eq!(back.get_pixel(1000, 500)[3], 255);
}

#[test]
fn heic_is_close_and_flattens_alpha() {
    let Some((src, back)) = round_trip(ImageFormat::Heic, 50, true) else {
        return;
    };
    // Compare against the source flattened onto white (HEIC has no transparency here).
    let flat = RgbaImage::from_fn(src.width(), src.height(), |x, y| {
        let p = src.get_pixel(x, y);
        let a = u32::from(p[3]);
        let c = |v: u8| ((u32::from(v) * a + 255 * (255 - a) + 127) / 255) as u8;
        Rgba([c(p[0]), c(p[1]), c(p[2]), 255])
    });
    let p = psnr(&flat, &back);
    assert!(p > 30.0, "PSNR {p:.1}");
    assert!(back.pixels().all(|p| p[3] == 255));
}

#[test]
fn heic_tall_capture_is_a_grid() {
    if !available(ImageFormat::Heic) {
        return;
    }
    // Taller than one HEVC picture may be: 1 × 17 tiles, the last one padded.
    let src = RgbaImage::from_fn(301, 8300, |x, y| {
        Rgba([
            (x % 256) as u8,
            (y / 40 % 256) as u8,
            if y % 64 < 4 { 0 } else { 230 },
            255,
        ])
    });
    let bytes = encode_image(&src, ImageFormat::Heic, 70).unwrap();
    let back = decode_image(&bytes).unwrap();
    assert_eq!(back.dimensions(), (301, 8300));
    let p = psnr(&src, &back);
    assert!(p > 30.0, "PSNR {p:.1}");
}

#[test]
fn heic_small_and_odd_sizes() {
    if !available(ImageFormat::Heic) {
        return;
    }
    for (w, h) in [(1, 1), (37, 513), (513, 9)] {
        let src = RgbaImage::from_fn(w, h, |x, y| Rgba([(x * 7) as u8, (y * 3) as u8, 90, 255]));
        let bytes = encode_image(&src, ImageFormat::Heic, 90).unwrap();
        let back = decode_image(&bytes).unwrap();
        assert_eq!(back.dimensions(), (w, h));
    }
}

#[test]
fn in_process_formats_round_trip() {
    let src = screenshot(true);
    for format in [ImageFormat::Png, ImageFormat::Webp] {
        let back = decode_image(&encode_image(&src, format, 100).unwrap()).unwrap();
        assert!(back == src, "{format:?} is lossless");
    }
    let jpg = decode_image(&encode_image(&src, ImageFormat::Jpeg, 90).unwrap()).unwrap();
    assert!(jpg.pixels().all(|p| p[3] == 255));
    // Fully transparent pixels became white, not black.
    let corner = jpg.get_pixel(0, 0);
    assert!(corner[0] > 200 && corner[1] > 200, "{corner:?}");
}

#[test]
fn files_open_by_content_and_through_image_hooks() {
    register_image_hooks();
    let dir = tempfile::tempdir().unwrap();
    let src = screenshot(false);
    for format in ImageFormat::ALL {
        if matches!(
            format,
            ImageFormat::Avif | ImageFormat::Heic | ImageFormat::Jxl
        ) && !available(format)
        {
            continue;
        }
        let path = dir.path().join(format!("shot.{}", format.extension()));
        write_image(&src, format, 90, &path).unwrap();
        assert!(
            !std::fs::read_dir(dir.path()).unwrap().any(|e| e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with("saving")),
            "no temporary file is left behind"
        );
        let a = open_image(&path).unwrap();
        let b = image::open(&path).unwrap().into_rgba8();
        assert_eq!(a.dimensions(), src.dimensions(), "{format:?}");
        assert!(
            a == b,
            "{format:?}: image::open goes through the same decoder"
        );
        let c = image::load_from_memory(&std::fs::read(&path).unwrap())
            .unwrap()
            .into_rgba8();
        assert!(a == c, "{format:?}: content sniffing");
    }
}

#[test]
fn write_failure_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing").join("x.png");
    assert!(write_image(&screenshot(false), ImageFormat::Png, 100, &path).is_err());
    assert!(!dir.path().join("missing").exists());
}

/// A JPEG of `w`×`h` pixels (left half red, right half blue) tagged with EXIF `orientation`,
/// the way phone cameras store portrait photos.
fn jpeg_with_orientation(w: u32, h: u32, orientation: u8) -> Vec<u8> {
    let img = RgbaImage::from_fn(w, h, |x, _| {
        if x < w / 2 {
            Rgba([255, 0, 0, 255])
        } else {
            Rgba([0, 0, 255, 255])
        }
    });
    let mut jpeg = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .to_rgb8()
        .write_to(
            &mut std::io::Cursor::new(&mut jpeg),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    #[rustfmt::skip]
    let tiff = [
        b'I', b'I', 0x2a, 0, 8, 0, 0, 0, // little-endian header, IFD at 8
        1, 0, // one entry
        0x12, 0x01, 3, 0, 1, 0, 0, 0, orientation, 0, 0, 0, // Orientation, SHORT
        0, 0, 0, 0, // no next IFD
    ];
    let mut app1 = b"Exif\0\0".to_vec();
    app1.extend_from_slice(&tiff);
    let len = (app1.len() + 2) as u16;
    let mut out = jpeg[..2].to_vec(); // SOI
    out.extend_from_slice(&[0xff, 0xe1]);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&app1);
    out.extend_from_slice(&jpeg[2..]);
    out
}

#[test]
fn jpeg_exif_orientation_is_applied() {
    let bytes = jpeg_with_orientation(40, 20, 6); // "rotate 90° clockwise to display"
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("portrait.jpg");
    std::fs::write(&path, &bytes).unwrap();
    for img in [open_image(&path).unwrap(), decode_image(&bytes).unwrap()] {
        assert_eq!(img.dimensions(), (20, 40));
        let top = img.get_pixel(10, 5);
        let bottom = img.get_pixel(10, 34);
        assert!(top[0] > 200 && top[2] < 60, "top should be red: {top:?}");
        assert!(
            bottom[2] > 200 && bottom[0] < 60,
            "bottom should be blue: {bottom:?}"
        );
    }
    // Untagged JPEGs keep their pixels as stored.
    let plain = jpeg_with_orientation(40, 20, 1);
    assert_eq!(decode_image(&plain).unwrap().dimensions(), (40, 20));
}
