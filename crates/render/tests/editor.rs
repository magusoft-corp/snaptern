//! Editor canvas: incremental redraws must match full redraws, and stay in budget.

use std::time::Instant;

use image::{Rgba, RgbaImage};
use snaptern_core::{AnnotationId, Color, Document, Point, Rect, Shape, Style, TextAlign};
use snaptern_render::{CanvasRenderer, Viewport};

fn p(x: f32, y: f32) -> Point {
    Point::new(x, y)
}

fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::new(x, y, w, h)
}

fn ink(stroke: Color, width: f32) -> Style {
    Style {
        stroke,
        width,
        ..Style::default()
    }
}

fn hex(value: &str) -> Color {
    Color::from_hex(value).unwrap()
}

/// A busy screenshot-like background so effects have detail to sample.
fn background(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        let stripe = ((x / 7 + y / 5) % 3) as u8 * 40;
        let row = (y * 13 / h) as u8;
        Rgba([200 - stripe, 220 - row, 240 - stripe / 2, 255])
    })
}

fn text(at: Point, value: &str, size: f32, background: Option<Color>) -> Shape {
    Shape::Text {
        origin: at,
        text: value.into(),
        font_size: size,
        bold: true,
        align: TextAlign::Left,
        background,
    }
}

fn max_delta(a: &RgbaImage, b: &RgbaImage) -> (u8, usize) {
    assert_eq!(a.dimensions(), b.dimensions());
    let mut worst = 0;
    let mut count = 0;
    for (x, y) in a.as_raw().chunks(4).zip(b.as_raw().chunks(4)) {
        let delta = x.iter().zip(y).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        worst = worst.max(delta);
        count += usize::from(delta > 2);
    }
    (worst, count)
}

struct Ids {
    rect: AnnotationId,
    blur: AnnotationId,
    pixelate: AnnotationId,
    magnifier: AnnotationId,
    spotlight: AnnotationId,
    label: AnnotationId,
    arrow: AnnotationId,
}

fn effects_doc(w: u32, h: u32) -> (Document, Ids) {
    let mut doc = Document::new(background(w, h));
    let rect = doc.add(
        Shape::Rect {
            rect: r(30., 40., 90., 60.),
            corner_radius: 8.,
        },
        Style {
            fill: Some(hex("#FFD16680")),
            ..ink(hex("#E04D6B"), 5.)
        },
    );
    let arrow = doc.add(
        Shape::Arrow {
            from: p(40., 250.),
            to: p(220., 170.),
            control: Some(p(160., 260.)),
            double_headed: false,
        },
        ink(hex("#226CD7"), 6.),
    );
    let label = doc.add(
        text(
            p(250., 40.),
            "Inline text\nsecond line",
            20.,
            Some(hex("#D9F3E5")),
        ),
        ink(hex("#26694D"), 2.),
    );
    let blur = doc.add(
        Shape::Blur {
            rect: r(140., 60., 120., 50.),
            radius: 10.,
        },
        ink(Color::BLACK, 2.),
    );
    let pixelate = doc.add(
        Shape::Pixelate {
            rect: r(150., 130., 110., 40.),
            block: 9.,
        },
        ink(Color::BLACK, 2.),
    );
    doc.add(
        Shape::Highlighter {
            points: vec![p(260., 200.), p(330., 202.), p(390., 198.)],
        },
        ink(Color::YELLOW, 6.),
    );
    let magnifier = doc.add(
        Shape::Magnifier {
            source: p(190., 85.),
            center: p(360., 250.),
            radius: 45.,
            zoom: 2.2,
        },
        ink(hex("#007BE3"), 4.),
    );
    let spotlight = doc.add(
        Shape::Spotlight {
            rect: r(20., 20., 300., 200.),
            dim: 0.3,
        },
        ink(Color::BLACK, 2.),
    );
    doc.add(
        Shape::Counter {
            center: p(420., 60.),
            number: 0,
            radius: 16.,
        },
        ink(hex("#0074F5"), 2.),
    );
    (
        doc,
        Ids {
            rect,
            blur,
            pixelate,
            magnifier,
            spotlight,
            label,
            arrow,
        },
    )
}

#[test]
fn incremental_frames_match_full_redraws() {
    let (mut doc, ids) = effects_doc(460, 310);
    // A fractional zoom and an offset that leaves part of the view outside the canvas.
    let view = Viewport {
        source: r(-15., -9., 470., 300.),
        width: 643,
        height: 410,
    };
    let mut renderer = CanvasRenderer::new();
    let mut step = 0;
    let mut check = |doc: &Document, selected: Option<AnnotationId>, skip, what: &str| {
        step += 1;
        let incremental = renderer.render(doc, view, selected, skip);
        let full = CanvasRenderer::new().render(doc, view, selected, skip);
        let (worst, count) = max_delta(&incremental, &full);
        assert!(
            worst <= 4 && count <= 32,
            "step {step} ({what}): incremental frame differs by up to {worst} at {count} pixels",
        );
    };

    check(&doc, None, None, "first frame");
    for i in 0..6 {
        doc.get_mut(ids.rect).unwrap().translate(23., 9.);
        check(
            &doc,
            Some(ids.rect),
            None,
            &format!("drag rect under effects {i}"),
        );
    }
    for i in 0..4 {
        doc.get_mut(ids.blur).unwrap().translate(-17., 21.);
        check(&doc, Some(ids.blur), None, &format!("drag blur {i}"));
    }
    doc.get_mut(ids.pixelate).unwrap().translate(5., -40.);
    check(&doc, Some(ids.pixelate), None, "drag pixelate onto blur");
    for i in 0..4 {
        doc.get_mut(ids.arrow)
            .unwrap()
            .move_handle(1, p(150. + i as f32 * 15., 90.));
        check(
            &doc,
            Some(ids.arrow),
            None,
            &format!("arrow tip into magnifier source {i}"),
        );
    }
    doc.get_mut(ids.magnifier)
        .unwrap()
        .move_handle(0, p(250., 200.));
    check(&doc, Some(ids.magnifier), None, "move lens");
    doc.get_mut(ids.magnifier)
        .unwrap()
        .move_handle(1, p(60., 60.));
    check(&doc, Some(ids.magnifier), None, "move magnifier source");
    check(
        &doc,
        Some(ids.label),
        Some(ids.label),
        "start inline text edit",
    );
    if let Shape::Text { text, .. } = &mut doc.get_mut(ids.label).unwrap().shape {
        text.push_str(" grows");
    }
    check(&doc, Some(ids.label), Some(ids.label), "type while skipped");
    check(&doc, Some(ids.label), None, "finish inline text edit");
    if let Shape::Spotlight { dim, .. } = &mut doc.get_mut(ids.spotlight).unwrap().shape {
        *dim = 0.55;
    }
    check(&doc, None, None, "spotlight dim");
    for i in 0..4 {
        doc.get_mut(ids.spotlight).unwrap().translate(31., -13.);
        check(
            &doc,
            Some(ids.spotlight),
            None,
            &format!("drag spotlight {i}"),
        );
    }
    doc.get_mut(ids.spotlight)
        .unwrap()
        .move_handle(0, p(140., 60.));
    check(&doc, Some(ids.spotlight), None, "resize spotlight");
    doc.get_mut(ids.rect).unwrap().hidden = true;
    check(&doc, None, None, "hide");
    doc.get_mut(ids.rect).unwrap().hidden = false;
    doc.bring_to_front(ids.rect);
    check(&doc, Some(ids.rect), None, "unhide and bring to front");
    doc.get_mut(ids.rect).unwrap().translate(60., 40.);
    check(&doc, Some(ids.rect), None, "drag topmost over everything");
    doc.send_to_back(ids.magnifier);
    check(&doc, None, None, "send magnifier to back");
    doc.remove(ids.blur);
    check(&doc, None, None, "delete blur");
    let stamp = doc.insert_image(
        RgbaImage::from_pixel(40, 30, Rgba([20, 160, 90, 255])),
        Some(p(300., 120.)),
    );
    check(&doc, Some(stamp), None, "insert image");
    doc.get_mut(stamp).unwrap().translate(-30., 10.);
    check(&doc, Some(stamp), None, "drag image");
    doc.get_mut(stamp).unwrap().style.opacity = 0.;
    check(&doc, None, None, "transparent annotation");
}

#[test]
fn selection_moves_without_trails() {
    let (doc, ids) = effects_doc(300, 200);
    let view = Viewport {
        source: doc.canvas_rect(),
        width: 300,
        height: 200,
    };
    let mut renderer = CanvasRenderer::new();
    let plain = renderer.render(&doc, view, None, None);
    renderer.render(&doc, view, Some(ids.rect), None);
    renderer.render(&doc, view, Some(ids.magnifier), None);
    assert_eq!(renderer.frame(&doc, view, None, None), &plain);
}

fn timing_doc() -> (Document, Vec<AnnotationId>) {
    let mut doc = Document::new(background(1920, 1080));
    let mut ids = Vec::new();
    for index in 0..16 {
        let x = 75. + (index % 4) as f32 * 450.;
        let y = 80. + (index / 4) as f32 * 220.;
        let shape = match index % 4 {
            0 => Shape::Arrow {
                from: p(x, y + 110.),
                to: p(x + 220., y),
                control: Some(p(x + 150., y + 150.)),
                double_headed: true,
            },
            1 => Shape::Rect {
                rect: r(x, y, 265., 120.),
                corner_radius: 18.,
            },
            2 => Shape::Ellipse {
                rect: r(x, y, 240., 120.),
            },
            _ => text(
                p(x, y),
                "Review capture\nTeam access",
                25.,
                Some(hex("#CAE5FF")),
            ),
        };
        ids.push(doc.add(shape, ink(hex("#226CD7"), 4.)));
    }
    ids.push(doc.add(
        Shape::Highlighter {
            points: vec![p(78., 959.), p(132., 960.), p(280., 953.)],
        },
        ink(Color::YELLOW, 7.),
    ));
    ids.push(doc.add(
        Shape::Blur {
            rect: r(505., 910., 160., 64.),
            radius: 12.,
        },
        ink(Color::BLUE, 3.),
    ));
    ids.push(doc.add(
        Shape::Magnifier {
            source: p(981., 700.),
            center: p(987., 966.),
            radius: 49.,
            zoom: 2.,
        },
        ink(Color::BLUE, 4.),
    ));
    ids.push(doc.add(
        Shape::Measure {
            from: p(1380., 950.),
            to: p(1735., 990.),
        },
        ink(Color::PURPLE, 3.),
    ));
    (doc, ids)
}

struct Drag {
    name: &'static str,
    target: usize,
    dx: f32,
    dy: f32,
}

/// Median and 95th percentile frame time while `drag` moves one annotation.
fn time_drag(drag: &Drag) -> (f64, f64) {
    let (mut doc, ids) = timing_doc();
    let id = ids[drag.target];
    let viewport = Viewport {
        source: doc.canvas_rect(),
        width: 1920,
        height: 1080,
    };
    let mut renderer = CanvasRenderer::new();
    std::hint::black_box(renderer.frame(&doc, viewport, Some(id), None));
    let mut times = Vec::new();
    for _ in 0..100 {
        doc.get_mut(id).unwrap().translate(drag.dx, drag.dy);
        let start = Instant::now();
        // `render` includes the 8 MB copy of the returned image.
        std::hint::black_box(renderer.render(&doc, viewport, Some(id), None));
        times.push(start.elapsed().as_secs_f64() * 1000.);
    }
    times.sort_by(f64::total_cmp);
    (times[50], times[95])
}

#[test]
#[ignore = "1080p redraw budget, run with --release"]
fn timing_1080p_drag() {
    let drags = [
        Drag {
            name: "measure",
            target: 19,
            dx: 0.5,
            dy: 0.,
        },
        Drag {
            name: "rect",
            target: 1,
            dx: 1.5,
            dy: 0.7,
        },
        Drag {
            name: "text",
            target: 3,
            dx: -1.5,
            dy: 0.5,
        },
        Drag {
            name: "arrow",
            target: 0,
            dx: 2.,
            dy: 1.,
        },
        // Moves across the blur and the magnifier source, forcing both to resample.
        Drag {
            name: "rect-under-effects",
            target: 13,
            dx: 3.,
            dy: -2.,
        },
        Drag {
            name: "blur",
            target: 17,
            dx: 2.,
            dy: -1.,
        },
        Drag {
            name: "magnifier",
            target: 18,
            dx: -2.,
            dy: -1.,
        },
    ];
    let (doc, _) = timing_doc();
    let viewport = Viewport {
        source: doc.canvas_rect(),
        width: 1920,
        height: 1080,
    };
    let mut renderer = CanvasRenderer::new();
    let start = Instant::now();
    snaptern_render::warm_up();
    let warm_up = start.elapsed().as_secs_f64() * 1000.;
    let start = Instant::now();
    renderer.frame(&doc, viewport, None, None);
    let first = start.elapsed().as_secs_f64() * 1000.;
    // A zoom or pan step recomposes everything; report the best of a few.
    let full = (0..10)
        .map(|_| {
            renderer.invalidate();
            let start = Instant::now();
            renderer.frame(&doc, viewport, None, None);
            start.elapsed().as_secs_f64() * 1000.
        })
        .fold(f64::MAX, f64::min);
    eprintln!(
        "1080p, 20 annotations: font warm-up {warm_up:.2} ms, first frame {first:.2} ms, full recompose {full:.2} ms"
    );
    let mut failures = Vec::new();
    for drag in &drags {
        let (p50, p95) = time_drag(drag);
        eprintln!(
            "  drag {:<18} p50 {p50:5.2} ms  p95 {p95:5.2} ms",
            drag.name
        );
        if p50 >= 8.0 {
            failures.push(drag.name);
        }
    }
    assert!(failures.is_empty(), "median redraw over 8 ms: {failures:?}");
}

/// Renders `view` with the reused `renderer` and checks it against fresh renders.
fn assert_pan_matches(
    renderer: &mut CanvasRenderer,
    doc: &Document,
    view: Viewport,
    selected: Option<AnnotationId>,
    step: &str,
) {
    let panned = renderer.render(doc, view, selected, None);
    let full = CanvasRenderer::new().render(doc, view, selected, None);
    // A full render cuts drop shadows and effect inputs at the view edge, while a
    // pan keeps pixels composed against an earlier edge. Measure both against a
    // render of a larger view cropped back, where nothing is cut.
    let (width, height) = (view.width, view.height);
    let m = 60;
    let (kx, ky) = (
        width as f32 / view.source.width,
        height as f32 / view.source.height,
    );
    let larger = Viewport {
        source: r(
            view.source.x - m as f32 / kx,
            view.source.y - m as f32 / ky,
            (width + 2 * m) as f32 / kx,
            (height + 2 * m) as f32 / ky,
        ),
        width: width + 2 * m,
        height: height + 2 * m,
    };
    let uncut = CanvasRenderer::new().render(doc, larger, selected, None);
    let uncut = image::imageops::crop_imm(&uncut, m, m, width, height).to_image();
    let delta = |a: &RgbaImage, b: &RgbaImage, x: u32, y: u32| {
        a.get_pixel(x, y)
            .0
            .iter()
            .zip(b.get_pixel(x, y).0)
            .map(|(a, b)| a.abs_diff(b))
            .max()
            .unwrap()
    };
    let band = 32;
    let (mut worst, mut panned_off, mut full_off) = (0, 0, 0);
    for (x, y, _) in panned.enumerate_pixels() {
        panned_off = panned_off.max(delta(&panned, &uncut, x, y));
        full_off = full_off.max(delta(&full, &uncut, x, y));
        if x >= band && y >= band && x < width - band && y < height - band {
            worst = worst.max(delta(&panned, &full, x, y));
        }
    }
    assert!(
        worst <= 4,
        "{step}: panned frame differs from a full redraw by up to {worst}",
    );
    assert!(
        panned_off <= full_off.max(4) + 2,
        "{step}: panned frame is off by {panned_off}, a full redraw by {full_off}",
    );
}

#[test]
fn panned_frames_match_full_redraws() {
    let (mut doc, ids) = effects_doc(460, 310);
    // 1.4 device px per canvas px, starting partly outside the canvas.
    let scale = 1.4;
    let (width, height) = (300, 220);
    let at = |x: f32, y: f32| Viewport {
        source: r(x, y, width as f32 / scale, height as f32 / scale),
        width,
        height,
    };
    let mut renderer = CanvasRenderer::new();
    let mut origin = p(-20., -15.);
    // Whole device pixel steps in every direction, some larger than the halo,
    // one larger than the view, plus an edit and a selection mid-pan.
    let steps = [
        (7, 3),
        (40, 0),
        (0, 55),
        (-13, -9),
        (90, 70),
        (1, -1),
        (-60, 25),
        (400, 0),
        (-5, 120),
    ];
    for (i, (dx, dy)) in steps.into_iter().enumerate() {
        origin = p(origin.x + dx as f32 / scale, origin.y + dy as f32 / scale);
        if i == 4 {
            doc.get_mut(ids.blur).unwrap().translate(12., -8.);
        }
        let selected = (i >= 5).then_some(ids.rect);
        let step = format!("step {i} ({dx}, {dy})");
        assert_pan_matches(&mut renderer, &doc, at(origin.x, origin.y), selected, &step);
    }
}

#[test]
fn panning_a_magnifier_source_into_view_updates_the_lens() {
    let (doc, _) = effects_doc(460, 310);
    let scale = 1.4;
    let (width, height) = (300, 220);
    let at = |x: f32, y: f32| Viewport {
        source: r(x, y, width as f32 / scale, height as f32 / scale),
        width,
        height,
    };
    let mut renderer = CanvasRenderer::new();
    // The lens at (360, 250) is in view, its source around (190, 85) is not.
    renderer.render(&doc, at(200., 120.), None, None);
    // Bring the source in from the top left, far from the lens.
    let view = at(200. - 60. / scale, 120. - 60. / scale);
    assert_pan_matches(&mut renderer, &doc, view, None, "source exposed");
}
