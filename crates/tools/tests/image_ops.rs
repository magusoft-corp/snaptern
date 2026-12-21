use image::{Rgba, RgbaImage};
use snaptern_core::{Rect, Shape};
use snaptern_ml::TextLine;
use snaptern_tools::image_ops::{self, *};
use snaptern_tools::spec::{self, *};
use std::path::{Path, PathBuf};

/// A checkered light-gray test image so blur, pixelate and markers all change pixels.
fn pattern(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        if (x / 6 + y / 6) % 2 == 0 {
            Rgba([235, 238, 242, 255])
        } else {
            Rgba([200, 205, 215, 255])
        }
    })
}

/// Share of pixels inside `[x, y, w, h]` that differ between `a` and `b`.
fn changed(a: &RgbaImage, b: &RgbaImage, [x, y, w, h]: [u32; 4]) -> f32 {
    let mut n = 0;
    for yy in y..y + h {
        for xx in x..x + w {
            let (p, q) = (a.get_pixel(xx, yy).0, b.get_pixel(xx, yy).0);
            if p.iter().zip(q).any(|(m, n)| m.abs_diff(n) > 6) {
                n += 1;
            }
        }
    }
    n as f32 / (w * h) as f32
}

fn parse(json: &str) -> ImageSpec {
    serde_json::from_str(json).expect("valid spec")
}

fn render(base: &RgbaImage, json: &str, lines: Option<&[TextLine]>) -> (RgbaImage, Vec<String>) {
    let (doc, warnings) = spec::to_document(&parse(json), base.clone(), lines).unwrap();
    (snaptern_render::export(&doc), warnings)
}

fn line(text: &str, rect: [f32; 4]) -> TextLine {
    TextLine {
        text: text.into(),
        bbox: Rect::new(rect[0], rect[1], rect[2], rect[3]),
        confidence: 0.99,
    }
}

fn temp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

#[test]
fn doc_example_and_roundtrip() {
    let source = include_str!("../src/spec.rs");
    let start = source.find("```json").unwrap() + "```json".len();
    let end = start + source[start..].find("```").unwrap();
    let json: String = source[start..end]
        .lines()
        .map(|l| l.trim_start().trim_start_matches("//!"))
        .collect::<Vec<_>>()
        .join("\n");
    let spec = parse(&json);
    assert_eq!(spec.annotations.len(), 5);
    assert_eq!(
        spec.backdrop.as_ref().unwrap().preset.as_deref(),
        Some("sunset")
    );
    assert!(spec.needs_ocr());
    let again: ImageSpec = serde_json::from_str(&serde_json::to_string(&spec).unwrap()).unwrap();
    assert_eq!(again, spec);

    let all = parse(include_str!("fixtures/every_annotation.json"));
    let again: ImageSpec = serde_json::from_str(&serde_json::to_string(&all).unwrap()).unwrap();
    assert_eq!(again, all);
    assert!(!all.needs_ocr());
}

#[test]
fn every_annotation_type_draws_where_expected() {
    let dir = temp();
    let logo = dir.path().join("logo.png");
    RgbaImage::from_pixel(40, 20, Rgba([20, 120, 220, 255]))
        .save(&logo)
        .unwrap();
    let base = pattern(1000, 600);
    let json = include_str!("fixtures/every_annotation.json")
        // JSON-escaped (Windows paths have backslashes).
        .replace(
            "\"LOGO_PATH\"",
            &serde_json::to_string(&logo.to_string_lossy()).unwrap(),
        );
    let (out, warnings) = render(&base, &json, None);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(out.dimensions(), base.dimensions());
    // Each annotation has its own 200×200 cell; see the fixture.
    let cells = [
        ("arrow", [30, 92, 140, 16], 0.2),
        ("line", [230, 92, 140, 16], 0.1),
        ("rect", [420, 40, 160, 120], 0.05),
        ("ellipse", [620, 40, 160, 120], 0.5),
        ("highlight", [840, 90, 120, 20], 0.9),
        ("freehand", [30, 230, 140, 140], 0.05),
        ("text", [220, 280, 120, 40], 0.5),
        ("step", [490, 290, 20, 20], 0.9),
        ("blur", [640, 260, 120, 80], 0.5),
        ("pixelate", [840, 260, 120, 80], 0.5),
        ("redact", [30, 450, 140, 100], 0.99),
        ("magnify", [270, 470, 60, 60], 0.3),
        ("image", [440, 440, 40, 20], 0.99),
    ];
    for (name, cell, min) in cells {
        let c = changed(&base, &out, cell);
        assert!(c >= min, "{name} changed only {c} of its cell");
    }
    // The empty bottom-right cell stays untouched.
    assert_eq!(changed(&base, &out, [820, 420, 160, 160]), 0.0);
    // Redact is solid black.
    assert_eq!(out.get_pixel(100, 500).0, [0, 0, 0, 255]);
    // The embedded image is placed at its rect.
    assert_eq!(out.get_pixel(460, 450).0, [20, 120, 220, 255]);
}

#[test]
fn spotlight_dims_only_outside() {
    let base = pattern(400, 300);
    let (out, _) = render(
        &base,
        r#"{"annotations":[{"type":"spotlight","rect":[100,100,200,100]}]}"#,
        None,
    );
    assert_eq!(changed(&base, &out, [120, 120, 160, 60]), 0.0);
    assert!(changed(&base, &out, [0, 0, 400, 80]) > 0.95);
    assert!(out.get_pixel(10, 10)[0] < base.get_pixel(10, 10)[0] / 2 + 20);
}

#[test]
fn text_targets_resolve_with_ocr_lines() {
    let lines = [
        line("Product Pricing Docs", [100.0, 40.0, 200.0, 20.0]),
        line("Start free trial", [600.0, 40.0, 160.0, 20.0]),
        line("Pricing", [100.0, 300.0, 70.0, 20.0]),
    ];
    // Substring: "Pricing" is characters 8..15 of the first line (10 px per char).
    let found = spec::find_text(&lines, "pricing");
    assert_eq!(found.len(), 2);
    assert_eq!(found[0], Rect::new(180.0, 40.0, 70.0, 20.0));
    assert_eq!(found[1], Rect::new(100.0, 300.0, 70.0, 20.0));
    // Whole words win over parts of longer words, which are the fallback.
    let words = [
        line("Product", [0.0, 0.0, 70.0, 20.0]),
        line("Pro", [0.0, 50.0, 30.0, 20.0]),
    ];
    assert_eq!(
        spec::find_text(&words, "pro"),
        [Rect::new(0.0, 50.0, 30.0, 20.0)]
    );
    assert_eq!(spec::find_text(&words, "rod").len(), 1);

    let json = r##"{"annotations":[
        {"type":"arrow","from":[680,400],"to":{"text":"start FREE trial"}},
        {"type":"rect","rect":{"text":"Pricing","index":1},"padding":4},
        {"type":"step","at":[50,50]},
        {"type":"step","at":{"text":"Docs"}},
        {"type":"step","at":[60,60],"number":7},
        {"type":"step","at":[70,70]},
        {"type":"ellipse","rect":{"text":"Missing"}},
        {"type":"rect","rect":{"text":"Pricing","index":5}}
    ]}"##;
    let base = pattern(900, 500);
    let (doc, warnings) = spec::to_document(&parse(json), base, Some(&lines)).unwrap();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[0].contains("Missing"));
    assert!(warnings[1].contains("found only 2"));
    let shapes: Vec<&Shape> = doc.state.annotations.iter().map(|a| &a.shape).collect();
    assert_eq!(shapes.len(), 6);
    // The arrow ends on the bottom edge of the (margin-grown) target box, straight below.
    match shapes[0] {
        Shape::Arrow { from, to, .. } => {
            assert_eq!(from.x, 680.0);
            assert!((to.x - 680.0).abs() < 0.01);
            assert!(to.y > 60.0 && to.y < 70.0, "{to:?}");
        }
        s => panic!("{s:?}"),
    }
    match shapes[1] {
        Shape::Rect { rect, .. } => {
            assert!(rect.x < 100.0 - 4.0 && rect.right() > 170.0 + 4.0);
            assert!(rect.y < 296.0 && rect.bottom() > 324.0);
        }
        s => panic!("{s:?}"),
    }
    let numbers: Vec<u32> = shapes
        .iter()
        .filter_map(|s| match s {
            Shape::Counter { number, .. } => Some(*number),
            _ => None,
        })
        .collect();
    assert_eq!(numbers, [1, 2, 7, 8]);
    // A step on text sits beside it, not on it.
    match shapes[3] {
        Shape::Counter { center, radius, .. } => {
            assert!(
                center.x + radius <= 260.0 || center.x - radius >= 300.0,
                "{center:?}"
            );
        }
        s => panic!("{s:?}"),
    }
}

#[test]
fn targets_without_ocr_are_skipped_with_warnings() {
    let base = pattern(300, 200);
    let (out, warnings) = render(
        &base,
        r#"{"annotations":[{"type":"rect","rect":{"text":"Hello"}},{"type":"rect","rect":[10,10,50,50]}]}"#,
        None,
    );
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("OCR"), "{warnings:?}");
    assert!(changed(&base, &out, [5, 5, 60, 60]) > 0.05);
}

#[test]
fn defaults_scale_with_image_size() {
    let json = r#"{"annotations":[{"type":"arrow","from":[10,10],"to":[100,100]},{"type":"step","at":[50,50]}]}"#;
    let width = |w: u32| {
        let (doc, _) = spec::to_document(&parse(json), pattern(w, w / 2), None).unwrap();
        let a = &doc.state.annotations;
        let r = match a[1].shape {
            Shape::Counter { radius, .. } => radius,
            _ => unreachable!(),
        };
        (a[0].style.width, r)
    };
    let (small, large) = (width(800), width(2880));
    assert!(large.0 >= small.0 * 3.0, "{small:?} {large:?}");
    assert!(large.1 >= small.1 * 3.0);
    assert_eq!(width(1440), (5.0, 20.0));
}

#[test]
fn invalid_input_is_an_error() {
    let base = pattern(100, 100);
    for json in [
        r#"{"annotations":[{"type":"rect","rect":[0,0,5,5],"color":"red"}]}"#,
        r#"{"annotations":[{"type":"line","from":[0,0],"to":[5,5],"line":"wavy"}]}"#,
        r#"{"backdrop":{"preset":"nope"}}"#,
        r#"{"backdrop":{"aspect":"wide"}}"#,
        r#"{"crop":[200,200,10,10]}"#,
    ] {
        assert!(
            spec::to_document(&parse(json), base.clone(), None).is_err(),
            "{json}"
        );
    }
}

#[test]
fn backdrop_presets_and_aspect_math() {
    let names = backdrop_presets();
    let entries = image_ops::backdrop_preset_entries();
    let gradients = entries.iter().filter(|e| e.kind == "gradient").count();
    let wallpapers = entries.iter().filter(|e| e.kind == "wallpaper").count();
    assert_eq!(gradients, snaptern_core::Background::presets().len());
    assert_eq!(wallpapers, snaptern_render::wallpaper_names().len());
    assert_eq!(names.len(), entries.len());
    let unique: std::collections::BTreeSet<_> = names.iter().collect();
    assert_eq!(
        unique.len(),
        names.len(),
        "a wallpaper shares a gradient's name"
    );
    for (name, entry) in names.iter().zip(&entries) {
        assert_eq!(name, &name.to_lowercase());
        assert_eq!(name, &entry.name);
        let bg = spec::backdrop_preset(&name.to_uppercase()).unwrap();
        let is_wallpaper = matches!(bg, snaptern_core::Background::Wallpaper { .. });
        assert_eq!(is_wallpaper, entry.kind == "wallpaper", "{name}");
    }
    assert!(spec::backdrop_preset("nope").is_err());
    assert_eq!(spec::parse_aspect("16:9").unwrap(), 16.0 / 9.0);
    assert_eq!(spec::parse_aspect("4/5").unwrap(), 0.8);
    assert_eq!(spec::parse_aspect("1.5").unwrap(), 1.5);
    // Absurd sizes are refused instead of allocating giant canvases.
    assert!(spec::parse_aspect("1:100000").is_err());
    let huge = BackdropSpec {
        padding: Some(1e9),
        ..BackdropSpec::default()
    };
    assert!(spec::backdrop(&huge, 1000, 500).is_err());
    let blur = BackdropSpec {
        blur: Some(1e6),
        ..BackdropSpec::default()
    };
    assert!(spec::backdrop(&blur, 1000, 500).is_err());

    // Default: padding 6 % of the longer side.
    let b = spec::backdrop(&BackdropSpec::default(), 1000, 500).unwrap();
    assert_eq!(b.padding, 60.0);
    assert_eq!(spec::backdrop_size(1000, 500, &b), (1120, 620));

    let cases = [
        ((1000, 500), "16:9", (1120, 630)),
        ((1000, 500), "1:1", (1120, 1120)),
        ((400, 1000), "16:9", (1991, 1120)),
        ((1000, 1000), "4:5", (1120, 1400)),
    ];
    for ((w, h), aspect, expected) in cases {
        let spec = BackdropSpec {
            aspect: Some(aspect.into()),
            ..BackdropSpec::default()
        };
        let b = spec::backdrop(&spec, w, h).unwrap();
        assert_eq!(spec::backdrop_size(w, h, &b), expected, "{w}×{h} {aspect}");
        let mut doc = snaptern_core::Document::new(pattern(w, h));
        doc.state.backdrop = b;
        assert_eq!(snaptern_render::export(&doc).dimensions(), expected);
    }
}

#[test]
fn beautify_frames_the_image() {
    let dir = temp();
    let input = dir.path().join("in.png");
    pattern(600, 400).save(&input).unwrap();
    let out = beautify(&BeautifyParams {
        input: input.clone(),
        backdrop: BackdropSpec {
            preset: Some("ocean".into()),
            padding: Some(50.0),
            ..BackdropSpec::default()
        },
        output: Some(dir.path().join("out.png")),
    })
    .unwrap();
    assert_eq!((out.width, out.height), (700, 500));
    let img = image::open(&out.path).unwrap().into_rgba8();
    // Corners show the gradient, the center the image.
    assert_ne!(img.get_pixel(2, 2).0, img.get_pixel(697, 497).0);
    assert_eq!(
        img.get_pixel(350, 250).0,
        pattern(600, 400).get_pixel(300, 200).0
    );
}

#[test]
fn crop_and_scale_apply_in_order() {
    let dir = temp();
    let input = dir.path().join("in.png");
    pattern(800, 600).save(&input).unwrap();
    let out = annotate(&AnnotateParams {
        input,
        spec: parse(
            r#"{"crop":[100,100,400,300],"backdrop":{"padding":20,"aspect":"1:1"},"scale":0.5}"#,
        ),
        output: Some(dir.path().join("out.webp")),
    })
    .unwrap();
    assert_eq!((out.width, out.height), (220, 220));
    let back = image::open(&out.path).unwrap();
    assert_eq!((back.width(), back.height()), (220, 220));
}

#[test]
fn compose_sizes() {
    let sizes = [(800, 600), (400, 400), (1000, 500)];
    let (rects, total) = compose_layout(&sizes, "row", 10.0).unwrap();
    // Common height = smallest (400): widths 533, 400, 800.
    assert_eq!(total, (533.0 + 400.0 + 800.0 + 20.0, 400.0));
    assert_eq!(rects[1], Rect::new(543.0, 0.0, 400.0, 400.0));

    let (rects, total) = compose_layout(&sizes, "column", 10.0).unwrap();
    assert_eq!(total, (400.0, 300.0 + 400.0 + 200.0 + 20.0));
    assert_eq!(rects[2], Rect::new(0.0, 720.0, 400.0, 200.0));

    let four = [(400, 300), (400, 300), (800, 600), (400, 200)];
    let (rects, total) = compose_layout(&four, "grid", 20.0).unwrap();
    assert_eq!(total, (820.0, 300.0 + 20.0 + 300.0));
    assert_eq!(rects[3], Rect::new(420.0, 320.0 + 50.0, 400.0, 200.0));
    assert!(compose_layout(&four, "spiral", 0.0).is_err());

    let dir = temp();
    let paths: Vec<PathBuf> = [(300, 200), (150, 100)]
        .iter()
        .enumerate()
        .map(|(i, (w, h))| {
            let p = dir.path().join(format!("{i}.png"));
            pattern(*w, *h).save(&p).unwrap();
            p
        })
        .collect();
    let plain = compose(&ComposeParams {
        inputs: paths.clone(),
        layout: None,
        gap: Some(20.0),
        backdrop: None,
        output: Some(dir.path().join("plain.png")),
    })
    .unwrap();
    assert_eq!((plain.width, plain.height), (150 + 20 + 150, 100));
    let framed = compose(&ComposeParams {
        inputs: paths,
        layout: Some("column".into()),
        gap: Some(20.0),
        backdrop: Some(BackdropSpec {
            padding: Some(40.0),
            ..BackdropSpec::default()
        }),
        output: Some(dir.path().join("framed.png")),
    })
    .unwrap();
    assert_eq!(
        (framed.width, framed.height),
        (150 + 80, 100 + 20 + 100 + 80)
    );
    let img = image::open(&framed.path).unwrap().into_rgba8();
    assert!(img.pixels().all(|p| p[3] == 255), "backdrop is opaque");
}

#[test]
fn contrast_values() {
    let c = contrast("#000000", "#FFFFFF").unwrap();
    assert_eq!(c.ratio, 21.0);
    assert!(c.wcag_aa && c.wcag_aaa);
    assert!((c.apca_lc - 106.0).abs() < 1.0);
    let c = contrast("#777777", "#FFFFFF").unwrap();
    assert_eq!(c.ratio, 4.48);
    assert!(!c.wcag_aa && !c.wcag_aaa);
    let c = contrast("#767676", "#FFFFFF").unwrap();
    assert!(c.wcag_aa && !c.wcag_aaa);
    let c = contrast("#FFFFFF", "#000000").unwrap();
    assert!(c.apca_lc < -100.0);
    // Half-transparent black on white ≈ mid gray.
    let c = contrast("#00000080", "#FFFFFF").unwrap();
    assert!(c.ratio > 3.0 && c.ratio < 5.0, "{}", c.ratio);
    assert!(contrast("blue", "#FFFFFF").is_err());
}

#[test]
fn convert_round_trip() {
    let dir = temp();
    let png = dir.path().join("a.png");
    let src = pattern(320, 200);
    src.save(&png).unwrap();

    let project = dir.path().join("a.snaptern");
    let r = convert(&ConvertParams {
        input: png.clone(),
        output: project.clone(),
        quality: None,
        max_size: None,
        format: None,
    })
    .unwrap();
    assert_eq!((r.width, r.height), (320, 200));
    assert_eq!(
        *snaptern_core::project::load_project(&project).unwrap().base,
        src
    );

    // An annotated project renders with its annotations.
    let (doc, _) = spec::to_document(
        &parse(r#"{"annotations":[{"type":"redact","rect":[0,0,50,50]}]}"#),
        src.clone(),
        None,
    )
    .unwrap();
    let annotated = dir.path().join("b.snaptern");
    snaptern_core::project::save_project(&doc, &annotated).unwrap();
    let back = dir.path().join("b.png");
    convert(&ConvertParams {
        input: annotated,
        output: back.clone(),
        quality: None,
        max_size: None,
        format: None,
    })
    .unwrap();
    let back = image::open(&back).unwrap().into_rgba8();
    assert_eq!(back.get_pixel(10, 10).0, [0, 0, 0, 255]);
    assert_eq!(back.get_pixel(300, 150), src.get_pixel(300, 150));

    for (name, max) in [("c.jpg", Some(160)), ("c.webp", None), ("c.png", Some(100))] {
        let out = dir.path().join(name);
        let r = convert(&ConvertParams {
            input: project.clone(),
            output: out.clone(),
            quality: Some(80),
            max_size: max,
            format: None,
        })
        .unwrap();
        let img = image::open(&out).unwrap();
        assert_eq!((img.width(), img.height()), (r.width, r.height));
        assert_eq!(r.width.max(r.height), max.unwrap_or(320));
    }
    let lossless = image::open(dir.path().join("c.webp")).unwrap().into_rgba8();
    assert_eq!(lossless, src);
    assert!(
        convert(&ConvertParams {
            input: png,
            output: dir.path().join("x.bmp"),
            quality: None,
            max_size: None,
            format: None,
        })
        .is_err()
    );
}

#[test]
fn decode_qr_finds_nothing_on_plain_images() {
    let dir = temp();
    let p = dir.path().join("plain.png");
    pattern(100, 100).save(&p).unwrap();
    assert!(decode_qr(&p).unwrap().is_empty());
}

#[test]
fn trim_bottom_removes_blank_rows() {
    let mut img = RgbaImage::from_pixel(100, 400, Rgba([255, 255, 255, 255]));
    for y in 0..150 {
        img.put_pixel(50, y, Rgba([0, 0, 0, 255]));
    }
    let trimmed = image_ops::trim_bottom(img.clone(), 100);
    assert!(
        trimmed.height() >= 150 && trimmed.height() <= 155,
        "{}",
        trimmed.height()
    );
    let kept = image_ops::trim_bottom(img, 300).height();
    assert!((300..=305).contains(&kept), "{kept}");
}

fn ocr_ready() -> bool {
    let ready = image_ops::ocr_ready();
    if !ready {
        eprintln!("skipping: OCR models or ONNX Runtime not installed");
    }
    ready
}

fn browser_ready() -> bool {
    let found = image_ops::find_browser().is_some();
    if !found {
        eprintln!("skipping: no Chrome-family browser installed");
    }
    found
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn webpage_capture_of_a_local_page() {
    if !browser_ready() {
        return;
    }
    let dir = temp();
    let r = capture_webpage(&WebpageParams {
        url: "data:text/html,<body style='margin:0;background:%23ff0000'><div style='height:300px;background:%230000ff'></div></body>".into(),
        width: Some(400),
        height: Some(240),
        scale: Some(1.0),
        output: Some(dir.path().join("page.png")),
        ..WebpageParams::default()
    })
    .unwrap();
    assert_eq!((r.width, r.height), (400, 240));
    let img = image::open(&r.path).unwrap().into_rgba8();
    assert_eq!(img.get_pixel(200, 100).0, [0, 0, 255, 255]);

    let full = capture_webpage(&WebpageParams {
        url: fixture("landing.html").to_string_lossy().into(),
        width: Some(1200),
        height: Some(300),
        full_page: true,
        scale: Some(1.0),
        output: Some(dir.path().join("full.png")),
        ..WebpageParams::default()
    })
    .unwrap();
    assert_eq!(full.width, 1200);
    assert!(full.height > 500 && full.height < 1000, "{}", full.height);
}

#[test]
fn ocr_targets_on_a_rendered_page() {
    if !ocr_ready() || !browser_ready() {
        return;
    }
    let dir = temp();
    let page = capture_webpage(&WebpageParams {
        url: fixture("landing.html").to_string_lossy().into(),
        width: Some(1280),
        height: Some(720),
        scale: Some(1.0),
        output: Some(dir.path().join("page.png")),
        ..WebpageParams::default()
    })
    .unwrap();
    let found = ocr(&OcrParams {
        input: page.path.clone(),
        find: Some("free trial".into()),
    })
    .unwrap();
    assert_eq!(found.lines.len(), 1, "{:?}", found.lines);

    let out = annotate(&AnnotateParams {
        input: page.path.clone(),
        spec: parse(
            r#"{"annotations":[{"type":"rect","rect":{"text":"Start free trial"}},
                {"type":"arrow","from":[600,400],"to":{"text":"Pricing"}},
                {"type":"rect","rect":{"text":"Not on the page"}}]}"#,
        ),
        output: Some(dir.path().join("annotated.png")),
    })
    .unwrap();
    assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);

    let redacted = redact(&RedactParams {
        input: page.path,
        kinds: None,
        texts: vec!["Acme Cloud".into()],
        patterns: Vec::new(),
        rects: Vec::new(),
        passwords: false,
        only_listed: false,
        style: None,
        output: Some(dir.path().join("redacted.png")),
    })
    .unwrap();
    let hidden: Vec<&str> = redacted.hidden.iter().map(|h| h.text.as_str()).collect();
    assert!(
        hidden.iter().any(|t| t.contains("jane.doe@example.com")),
        "{hidden:?}"
    );
    assert!(hidden.iter().any(|t| t.contains("555")), "{hidden:?}");
    assert!(hidden.contains(&"Acme Cloud"), "{hidden:?}");
}

/// Writes marketing demo images to `$SNAPTERN_DEMO_DIR` (for looking at them).
#[test]
fn demo_images() {
    let Some(dir) = std::env::var_os("SNAPTERN_DEMO_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    if !browser_ready() {
        return;
    }
    let page = capture_webpage(&WebpageParams {
        url: fixture("landing.html").to_string_lossy().into(),
        width: Some(1280),
        height: Some(760),
        output: Some(dir.join("page.png")),
        ..WebpageParams::default()
    })
    .unwrap();
    if image_ops::ocr_ready() {
        let lines = ocr(&OcrParams {
            input: page.path.clone(),
            find: None,
        })
        .unwrap();
        let json = serde_json::to_string_pretty(&lines.lines).unwrap();
        std::fs::write(dir.join("ocr.json"), json).unwrap();
    }
    let marketing = r##"{
        "annotations": [
            { "type": "spotlight", "rect": { "text": "Start free trial" }, "padding": 10 },
            { "type": "arrow", "from": [1900, 520], "to": { "text": "Start free trial" }, "curve": 0.2 },
            { "type": "text", "at": [1560, 560], "text": "Set up in 2 minutes", "size": 44, "bold": true,
              "background": "#111827" }
        ],
        "backdrop": { "preset": "sunset", "aspect": "16:9" }
    }"##;
    let r = annotate(&AnnotateParams {
        input: page.path.clone(),
        spec: parse(marketing),
        output: Some(dir.join("marketing.png")),
    })
    .unwrap();
    eprintln!("marketing: {r:?}");

    let steps = r##"{
        "annotations": [
            { "type": "step", "at": { "text": "Pricing" } },
            { "type": "step", "at": { "text": "Pro" } },
            { "type": "rect", "rect": { "text": "$29" }, "radius": 10, "padding": 6, "color": "#007AFF" },
            { "type": "highlight", "rect": { "text": "Unlimited projects" } },
            { "type": "ellipse", "rect": { "text": "Docs" } },
            { "type": "blur", "rect": { "text": "jane.doe@example.com" }, "padding": 4 },
            { "type": "pixelate", "rect": { "text": "+1 415 555 0132" }, "padding": 4 },
            { "type": "magnify", "source": { "text": "Priority support" }, "at": [1250, 1300], "zoom": 2.2 }
        ],
        "backdrop": {}
    }"##;
    let r = annotate(&AnnotateParams {
        input: page.path.clone(),
        spec: parse(steps),
        output: Some(dir.join("tutorial.png")),
    })
    .unwrap();
    eprintln!("tutorial: {r:?}");

    let all = include_str!("fixtures/every_annotation.json").replace("LOGO_PATH", "");
    let mut all = parse(&all);
    all.annotations.retain(|a| a.kind() != "image");
    all.backdrop = Some(BackdropSpec {
        preset: Some("mint".into()),
        ..BackdropSpec::default()
    });
    let base = dir.join("pattern.png");
    pattern(1000, 600).save(&base).unwrap();
    let r = annotate(&AnnotateParams {
        input: base,
        spec: all,
        output: Some(dir.join("every.png")),
    })
    .unwrap();
    eprintln!("every: {r:?}");

    let r = compose(&ComposeParams {
        inputs: vec![dir.join("page.png"), dir.join("tutorial.png")],
        layout: Some("row".into()),
        gap: Some(64.0),
        backdrop: Some(BackdropSpec {
            preset: Some("lavender".into()),
            ..BackdropSpec::default()
        }),
        output: Some(dir.join("compose.png")),
    })
    .unwrap();
    eprintln!("compose: {r:?}");
}

/// Real screen capture; run under a virtual display, e.g.
/// `SNAPTERN_TEST_SCREEN=1 xvfb-run -a cargo test -p snaptern-tools screen_capture`.
#[test]
fn screen_capture() {
    if std::env::var_os("SNAPTERN_TEST_SCREEN").is_none() {
        return;
    }
    let displays = list_displays().unwrap();
    assert!(!displays.is_empty());
    let d = &displays[0];
    let dir = temp();
    let screen = screenshot(&ScreenshotParams {
        target: "screen".into(),
        output: Some(dir.path().join("screen.jpg")),
        ..ScreenshotParams::default()
    })
    .unwrap();
    assert_eq!(
        screen.width,
        (d.width as f32 * d.scale_factor).round() as u32
    );
    let region = screenshot(&ScreenshotParams {
        target: "region".into(),
        region: Some([d.x + 10, d.y + 20, 300, 200]),
        spec: Some(parse(
            r#"{"annotations":[{"type":"rect","rect":[10,10,100,100]}],"backdrop":{"padding":20}}"#,
        )),
        output: Some(dir.path().join("region.png")),
        ..ScreenshotParams::default()
    })
    .unwrap();
    let k = d.scale_factor;
    assert_eq!(
        (region.width, region.height),
        (
            (300.0 * k).round() as u32 + 40,
            (200.0 * k).round() as u32 + 40
        )
    );
    let all = screenshot(&ScreenshotParams {
        target: "all".into(),
        output: Some(dir.path().join("all.webp")),
        ..ScreenshotParams::default()
    })
    .unwrap();
    assert!(all.width >= screen.width);
    assert!(
        screenshot(&ScreenshotParams {
            target: "moon".into(),
            ..ScreenshotParams::default()
        })
        .is_err()
    );
}

#[test]
fn old_backdrop_specs_resolve_unchanged() {
    use snaptern_core::{Backdrop, Background};
    // A spec written before backdrop v2 gives exactly the backdrop it always did, so the
    // rendered image is unchanged.
    let old: BackdropSpec = serde_json::from_str(
        r#"{"preset": "sunset", "padding": 64, "radius": 14, "shadow": true, "aspect": "16:9"}"#,
    )
    .unwrap();
    let expected = Backdrop {
        enabled: true,
        background: Background::presets().remove(0),
        padding: 64.0,
        corner_radius: 14.0,
        shadow: 0.6,
        aspect: Some(16.0 / 9.0),
        ..Backdrop::default()
    };
    assert_eq!(spec::backdrop(&old, 800, 600).unwrap(), expected);
    let colors: BackdropSpec =
        serde_json::from_str(r##"{"colors": ["#112233", "#000000", "#445566"], "angle": 90}"##)
            .unwrap();
    let b = spec::backdrop(&colors, 800, 600).unwrap();
    assert_eq!(
        b.background,
        Background::Gradient {
            from: parse_color("#112233").unwrap(),
            to: parse_color("#445566").unwrap(),
            angle: 90.0,
        }
    );
    assert!(b.shadow_style.is_none() && b.border.is_none() && b.inset == 0.0);
}

#[test]
fn backdrop_v2_fields() {
    use snaptern_core::{Background, CornerStyle};
    let spec: BackdropSpec = serde_json::from_str(
        r##"{"colors": ["#FF0000", "#00FF00", "#0000FF"], "style": "mesh", "seed": 7,
            "blur": 12, "inset": 6, "inset_color": "#FFFFFF", "corners": "continuous",
            "shadow_opacity": 0.5, "shadow_blur": 30, "border": {"width": 2}}"##,
    )
    .unwrap();
    let b = spec::backdrop(&spec, 400, 300).unwrap();
    assert!(matches!(&b.background, Background::Mesh { colors, seed: 7 } if colors.len() == 3));
    assert_eq!((b.background_blur, b.inset), (12.0, 6.0));
    assert_eq!(b.inset_color, Some(parse_color("#FFFFFF").unwrap()));
    assert_eq!(b.corner_style, CornerStyle::Continuous);
    let shadow = b.shadow_style.unwrap();
    assert_eq!(
        (shadow.opacity, shadow.blur, shadow.distance),
        (0.5, 30.0, 16.0)
    );
    assert_eq!(b.border.unwrap().width, 2.0);
    assert_eq!(spec::backdrop_size(400, 300, &b), (460, 360));
    let no_shadow = BackdropSpec {
        shadow: Some(false),
        shadow_blur: Some(10.0),
        ..BackdropSpec::default()
    };
    let b = spec::backdrop(&no_shadow, 400, 300).unwrap();
    assert!(b.shadow == 0.0 && b.shadow_style.is_none());

    for bad in [
        r#"{"style": "radial"}"#,
        r#"{"corners": "sharp"}"#,
        r##"{"colors": ["#000","#111","#222","#333","#444","#555","#666"], "style": "mesh"}"##,
        r#"{"inset_color": "blue"}"#,
    ] {
        let spec: BackdropSpec = serde_json::from_str(bad).unwrap();
        assert!(spec::backdrop(&spec, 100, 100).is_err(), "{bad}");
    }
    // Image backdrops need somewhere to keep the picture.
    let dir = temp();
    let picture = dir.path().join("bg.png");
    pattern(64, 48).save(&picture).unwrap();
    let with_image = BackdropSpec {
        image: Some(picture.clone()),
        ..BackdropSpec::default()
    };
    assert!(spec::backdrop(&with_image, 100, 100).is_err());
    let image_spec = ImageSpec {
        backdrop: Some(with_image),
        ..ImageSpec::default()
    };
    let (doc, _) = spec::to_document(&image_spec, pattern(200, 100), None).unwrap();
    let Background::Image { image } = doc.state.backdrop.background else {
        panic!("expected an image background");
    };
    assert_eq!(doc.images[&image].dimensions(), (64, 48));
    let missing = ImageSpec {
        backdrop: Some(BackdropSpec {
            image: Some(dir.path().join("missing.png")),
            ..BackdropSpec::default()
        }),
        ..ImageSpec::default()
    };
    assert!(spec::to_document(&missing, pattern(10, 10), None).is_err());
}
