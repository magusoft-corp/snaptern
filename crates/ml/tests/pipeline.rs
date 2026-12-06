use image::{GrayImage, Rgba, RgbaImage, imageops};
use snaptern_ml::*;
use std::time::Instant;

fn english() -> RgbaImage {
    image::load_from_memory(include_bytes!("fixtures/english.png"))
        .unwrap()
        .to_rgba8()
}
fn slovak() -> RgbaImage {
    image::load_from_memory(include_bytes!("fixtures/slovak.png"))
        .unwrap()
        .to_rgba8()
}
fn installed(files: &[&str]) -> bool {
    let available = runtime_path().is_some()
        && files
            .iter()
            .all(|name| model_dirs().iter().any(|d| d.join(name).is_file()));
    if !available {
        eprintln!("skipped: missing ONNX Runtime or {files:?}");
    }
    available
}

#[test]
fn qr_text_and_bounds() {
    let code = qrcode::QrCode::new("https://snaptern.example/qr").unwrap();
    let qr: GrayImage = code
        .render::<image::Luma<u8>>()
        .min_dimensions(180, 180)
        .build();
    let size = qr.width() as f32;
    let hits = decode_qr(&image::DynamicImage::ImageLuma8(qr).to_rgba8());
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].text, "https://snaptern.example/qr");
    let r = hits[0].bbox;
    assert!(
        r.x > 0. && r.y > 0. && r.width > size * 0.65 && r.right() < size && r.height > size * 0.65
    );
}

fn assert_read(text: &str, expected: &str) {
    let norm = |s: &str| s.to_lowercase().split_whitespace().collect::<String>();
    let score = strsim::normalized_levenshtein(&norm(text), &norm(expected));
    assert!(score >= 0.88, "{text:?} vs {expected:?} ({score:.3})");
}

#[test]
fn recognize_fixtures_and_1080p() {
    if !installed(&["det.onnx", "latin.onnx", "latin.txt"]) {
        return;
    }
    let mut page = RgbaImage::from_pixel(1920, 1080, Rgba([255; 4]));
    let en = english();
    let sk = slovak();
    let en_text = "Project notes and meeting schedule";
    let sk_text = "Príliš žltý kôň preskočil širokú rieku.";
    for (row, fixture) in [&en, &sk, &en, &sk, &en, &sk].into_iter().enumerate() {
        imageops::overlay(&mut page, fixture, 110, 80 + row as i64 * 85);
    }
    release_models();
    for run in 0..4 {
        let start = Instant::now();
        let lines = recognize_text(&page).unwrap();
        eprintln!("1080p six-line OCR run {run}: {:.1?}", start.elapsed());
        assert_eq!(lines.len(), 6, "{lines:?}");
        for (i, line) in lines.iter().enumerate() {
            assert_read(&line.text, if i % 2 == 0 { en_text } else { sk_text });
            assert!((95. ..155.).contains(&line.bbox.x) && line.bbox.height > 20.);
        }
    }
    release_models();
    assert_read(&lines_to_text(&recognize_text(&sk).unwrap(), true), sk_text);
}

#[test]
fn optional_recognizers() {
    let cases: [(&str, &str, &[u8], &str); 3] = [
        (
            "en",
            "english",
            include_bytes!("fixtures/english.png"),
            "Project notes and meeting schedule",
        ),
        (
            "ja",
            "chinese",
            include_bytes!("fixtures/japanese.png"),
            "会議の予定を確認します",
        ),
        (
            "ko",
            "korean",
            include_bytes!("fixtures/korean.png"),
            "회의 일정을 확인합니다",
        ),
    ];
    for (lang, name, bytes, expected) in cases {
        if !installed(&["det.onnx", &format!("{name}.onnx"), &format!("{name}.txt")]) {
            continue;
        }
        let image = image::load_from_memory(bytes).unwrap().to_rgba8();
        let mut languages = vec![lang.to_owned()];
        if lang != "en" {
            languages.push("latin".into());
        }
        let lines = recognize_text_with(&image, &OcrOptions { languages }).unwrap();
        assert_read(&lines_to_text(&lines, true), expected);
    }
}

fn subject() -> RgbaImage {
    let mut image = RgbaImage::from_pixel(1920, 1080, Rgba([240, 245, 250, 255]));
    for (x, y, p) in image.enumerate_pixels_mut() {
        let r = ((x as f32 - 960.) / 330.).powi(2) + ((y as f32 - 530.) / 375.).powi(2);
        if r < 1. {
            *p = Rgba([(200. - 45. * r) as u8, 40, 50, 180]);
        }
    }
    image
}

#[test]
fn segment_1080p() {
    let image = subject();
    for (pref, name) in [
        (BackgroundPreference::Fast, "u2netp.onnx"),
        (BackgroundPreference::Quality, "birefnet-lite.onnx"),
    ] {
        if !installed(&[name]) {
            continue;
        }
        for run in 0..2 {
            let start = Instant::now();
            let result = remove_background_with(&image, pref).unwrap();
            eprintln!("1080p {name} run {run}: {:.1?}", start.elapsed());
            assert_eq!(result.dimensions(), image.dimensions());
            assert!(result.get_pixel(0, 0)[3] < 40);
            let center = result.get_pixel(960, 530);
            assert_eq!(center.0[..3], image.get_pixel(960, 530).0[..3]);
            assert!((145..=180).contains(&center[3]), "{name} center {center:?}");
        }
        release_models();
    }
}

#[test]
fn latin_dictionary_covers_slovak_and_czech() {
    let Some(path) = model_dirs()
        .iter()
        .map(|dir| dir.join("latin.txt"))
        .find(|path| path.is_file())
    else {
        eprintln!("skipped: missing Latin dictionary");
        return;
    };
    let dictionary = std::fs::read_to_string(path).unwrap();
    for letter in "á č ď é ě í ľ ĺ ň ó ô ŕ ř š ť ú ů ý ž".split_whitespace() {
        assert!(
            dictionary.lines().any(|entry| entry == letter),
            "missing {letter}"
        );
    }
}

#[test]
fn person_matte_streams_video() {
    if !installed(&["rvm.onnx"]) {
        return;
    }
    let mut matter = snaptern_ml::PersonMatter::new();
    let frame = subject();
    let mut times = Vec::new();
    for i in 0..12 {
        let start = Instant::now();
        let matte = matter.matte(&frame, f64::from(i) / 30.0).unwrap();
        times.push(start.elapsed());
        assert_eq!(matte.dimensions(), (512, 288));
    }
    eprintln!("rvm 1080p frames: {times:.1?}");
    // A new frame size (another camera) starts afresh instead of feeding mismatched state.
    let portrait = RgbaImage::from_pixel(720, 1280, Rgba([200, 40, 50, 255]));
    assert_eq!(
        matter.matte(&portrait, 0.43).unwrap().dimensions(),
        (288, 512)
    );
    release_models();
}
