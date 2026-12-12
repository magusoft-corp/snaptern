use std::hint::black_box;

use image::RgbaImage;
use snaptern_core::{Background, Color, Document, Point, Rect, Rotation, Shape, Style};
use snaptern_render::{CanvasRenderer, Images, Viewport};

use crate::input::{
    K4, K5, P1080, RETINA_WINDOW, digest, drag_step, fitted, hash, ink, label, mixed_doc,
    screenshot, text,
};
use crate::runner::{BenchDef, Runner};

const GROUP: &str = "render";

pub const BENCHES: &[BenchDef] = &[
    BenchDef {
        name: "render/drag/1080p/20",
        group: GROUP,
        about: "CanvasRenderer::frame while one rect of 20 mixed annotations moves, 1080p canvas in a 1920x1080 view",
        run: |r| drag(r, P1080, 20, 6000),
    },
    BenchDef {
        name: "render/drag/1080p/100",
        group: GROUP,
        about: "CanvasRenderer::frame while one rect of 100 mixed annotations moves, 1080p canvas in a 1920x1080 view",
        run: |r| drag(r, P1080, 100, 10000),
    },
    BenchDef {
        name: "render/drag/4k/20",
        group: GROUP,
        about: "CanvasRenderer::frame while one rect of 20 mixed annotations moves, 4K canvas fitted into a 3600x2200 window",
        run: |r| drag(r, K4, 20, 3000),
    },
    BenchDef {
        name: "render/drag/4k/100",
        group: GROUP,
        about: "CanvasRenderer::frame while one rect of 100 mixed annotations moves, 4K canvas fitted into a 3600x2200 window",
        run: |r| drag(r, K4, 100, 8000),
    },
    BenchDef {
        name: "render/drag/5k/20",
        group: GROUP,
        about: "CanvasRenderer::frame while one rect of 20 mixed annotations moves, 5K canvas fitted into a 3600x2200 window",
        run: |r| drag(r, K5, 20, 3000),
    },
    BenchDef {
        name: "render/drag/5k/100",
        group: GROUP,
        about: "CanvasRenderer::frame while one rect of 100 mixed annotations moves, 5K canvas fitted into a 3600x2200 window",
        run: |r| drag(r, K5, 100, 8000),
    },
    BenchDef {
        name: "render/drag-kind/blur",
        group: GROUP,
        about: "Drag a lone 600x300 blur (radius 24) over a 4K canvas in a 3600x2200 window",
        run: |r| drag_kind(r, Kind::Blur, 400),
    },
    BenchDef {
        name: "render/drag-kind/pixelate",
        group: GROUP,
        about: "Drag a lone 600x300 pixelate (block 24) over a 4K canvas in a 3600x2200 window",
        run: |r| drag_kind(r, Kind::Pixelate, 3000),
    },
    BenchDef {
        name: "render/drag-kind/spotlight",
        group: GROUP,
        about: "Drag a lone 800x500 spotlight (dim 0.6) over a 4K canvas in a 3600x2200 window",
        run: |r| drag_kind(r, Kind::Spotlight, 250),
    },
    BenchDef {
        name: "render/drag-kind/magnifier",
        group: GROUP,
        about: "Drag a lone magnifier (radius 200, zoom 2) over a 4K canvas in a 3600x2200 window",
        run: |r| drag_kind(r, Kind::Magnifier, 500),
    },
    BenchDef {
        name: "render/drag-kind/text",
        group: GROUP,
        about: "Drag a lone two-line 50 px bold text with a pill background over a 4K canvas",
        run: |r| drag_kind(r, Kind::Text, 4000),
    },
    BenchDef {
        name: "render/drag-kind/freehand-5000",
        group: GROUP,
        about: "Drag a lone 5000-point freehand stroke over a 4K canvas in a 3600x2200 window",
        run: |r| drag_kind(r, Kind::Freehand, 200),
    },
    BenchDef {
        name: "render/drag-kind/rect-shadow",
        group: GROUP,
        about: "Drag a lone filled 700x400 rect with the default drop shadow over a 4K canvas",
        run: |r| drag_kind(r, Kind::RectShadow, 1000),
    },
    BenchDef {
        name: "render/drag-kind/rect-plain",
        group: GROUP,
        about: "Drag a lone stroked 700x400 rect without shadow over a 4K canvas (baseline for rect-shadow)",
        run: |r| drag_kind(r, Kind::RectPlain, 4000),
    },
    BenchDef {
        name: "render/app-frame/1080p/20",
        group: GROUP,
        about: "App path per pointer move: CanvasRenderer::frame (borrowed) plus one full copy standing in for imaging::to_slint (the app crate is not linkable); 1080p, 20 annotations",
        run: |r| app_frame(r, P1080, 4000),
    },
    BenchDef {
        name: "render/app-frame/4k/20",
        group: GROUP,
        about: "App path per pointer move: CanvasRenderer::frame (borrowed) plus one full copy standing in for imaging::to_slint (the app crate is not linkable); 4K in a 3600x2200 window, 20 annotations",
        run: |r| app_frame(r, K4, 1200),
    },
    BenchDef {
        name: "render/app-frame/5k/20",
        group: GROUP,
        about: "App path per pointer move: CanvasRenderer::frame (borrowed) plus one full copy standing in for imaging::to_slint (the app crate is not linkable); 5K in a 3600x2200 window, 20 annotations",
        run: |r| app_frame(r, K5, 1200),
    },
    BenchDef {
        name: "render/rebuild/1080p",
        group: GROUP,
        about: "Zoom step: CanvasRenderer::frame with a changed viewport.source, so EditorCache recomposes everything; 1080p, 20 annotations",
        run: |r| rebuild(r, P1080, 70),
    },
    BenchDef {
        name: "render/rebuild/4k",
        group: GROUP,
        about: "Zoom step: CanvasRenderer::frame with a changed viewport.source, so EditorCache recomposes everything; 4K in a 3600x2200 window, 20 annotations",
        run: |r| rebuild(r, K4, 25),
    },
    BenchDef {
        name: "render/rebuild/5k",
        group: GROUP,
        about: "Zoom step: CanvasRenderer::frame with a changed viewport.source, so EditorCache recomposes everything; 5K in a 3600x2200 window, 20 annotations",
        run: |r| rebuild(r, K5, 25),
    },
    BenchDef {
        name: "render/export/1080p/20",
        group: GROUP,
        about: "snaptern_render::export of a 1080p document with 20 annotations",
        run: |r| export(r, P1080, Extra::None, 150),
    },
    BenchDef {
        name: "render/export/4k/20",
        group: GROUP,
        about: "snaptern_render::export of a 4K document with 20 annotations",
        run: |r| export(r, K4, Extra::None, 70),
    },
    BenchDef {
        name: "render/export/5k/20",
        group: GROUP,
        about: "snaptern_render::export of a 5K document with 20 annotations",
        run: |r| export(r, K5, Extra::None, 40),
    },
    BenchDef {
        name: "render/export/4k/20-backdrop",
        group: GROUP,
        about: "snaptern_render::export of a 4K document with 20 annotations and the default backdrop enabled",
        run: |r| export(r, K4, Extra::Backdrop, 15),
    },
    BenchDef {
        name: "render/export/4k/20-crop-rotate",
        group: GROUP,
        about: "snaptern_render::export of a 4K document with 20 annotations, cropped to the central 80% and rotated 90 degrees",
        run: |r| export(r, K4, Extra::CropRotate, 50),
    },
    BenchDef {
        name: "render/background/wallpaper-2048",
        group: GROUP,
        about: "render_background of the default procedural wallpaper at 2048x1280, no blur",
        run: |r| background(r, wallpaper(), 0.0, (2048, 1280), 500),
    },
    BenchDef {
        name: "render/background/wallpaper-4096",
        group: GROUP,
        about: "render_background of the default procedural wallpaper at 4096x2560, no blur",
        run: |r| background(r, wallpaper(), 0.0, (4096, 2560), 200),
    },
    BenchDef {
        name: "render/background/mesh-blur-4096",
        group: GROUP,
        about: "render_background of a 4-colour mesh at 4096x2560 with background blur 20",
        run: |r| background(r, mesh(), 20.0, (4096, 2560), 200),
    },
    BenchDef {
        name: "render/background/thumbnails",
        group: GROUP,
        about: "background_thumbnail at 96x60 for every wallpaper and every Background preset (one picker fill)",
        run: thumbnails,
    },
    BenchDef {
        name: "render/video-markups/1080p/4",
        group: GROUP,
        about: "apply_markups on each 1080p video frame with 4 markups (arrow, rect, ellipse, text), as the styled export and the video preview do",
        run: |r| video_markups(r, P1080, 600),
    },
    BenchDef {
        name: "render/video-markups/4k/4",
        group: GROUP,
        about: "apply_markups on each 4K video frame with 4 markups (arrow, rect, ellipse, text)",
        run: |r| video_markups(r, K4, 300),
    },
    BenchDef {
        name: "render/warm-up",
        group: GROUP,
        about: "snaptern_render::warm_up (font loading) followed by one text_size, cold only",
        run: warm_up,
    },
];

/// The view the editor shows: 1080p fills a 1920x1080 view, larger canvases are fitted
/// into a retina window.
fn view(doc: &Document, size: (u32, u32)) -> Viewport {
    if size == P1080 {
        Viewport {
            source: doc.canvas_rect(),
            width: 1920,
            height: 1080,
        }
    } else {
        fitted(doc, RETINA_WINDOW)
    }
}

fn assert_frame(frame: &RgbaImage, viewport: Viewport) {
    assert_eq!(
        frame.dimensions(),
        (viewport.width, viewport.height),
        "frame size"
    );
}

/// Outside the timed region: moving `id` must change the rendered pixels inside its new
/// bounds, so the drag benchmarks cannot pass by drawing a stale cached frame.
fn assert_drag_moves(
    renderer: &mut CanvasRenderer,
    doc: &mut Document,
    id: snaptern_core::AnnotationId,
    viewport: Viewport,
) {
    let before = renderer.frame(doc, viewport, Some(id), None).clone();
    let (dx, dy) = (40.0, 25.0);
    doc.get_mut(id)
        .expect("dragged annotation")
        .translate(dx, dy);
    let moved = doc.get(id).expect("dragged annotation").bounds();
    let after = renderer.frame(doc, viewport, Some(id), None);
    let scale = viewport.width as f32 / viewport.source.width;
    let px = |v: f32, origin: f32, max: u32| (((v - origin) * scale).max(0.0) as u32).min(max);
    let (x0, x1) = (
        px(moved.x, viewport.source.x, viewport.width),
        px(moved.x + moved.width, viewport.source.x, viewport.width),
    );
    let (y0, y1) = (
        px(moved.y, viewport.source.y, viewport.height),
        px(moved.y + moved.height, viewport.source.y, viewport.height),
    );
    assert!(x1 > x0 && y1 > y0, "annotation is inside the view");
    let changed =
        (y0..y1).any(|y| (x0..x1).any(|x| before.get_pixel(x, y) != after.get_pixel(x, y)));
    assert!(
        changed,
        "moving the annotation changed no pixel inside its bounds"
    );
    doc.get_mut(id)
        .expect("dragged annotation")
        .translate(-dx, -dy);
}

fn drag(r: &mut Runner, size: (u32, u32), count: usize, iters: usize) {
    let (mut doc, ids) = mixed_doc(screenshot(size), count);
    assert_eq!(doc.state.annotations.len(), count);
    let id = ids[1];
    let viewport = view(&doc, size);
    let mut renderer = CanvasRenderer::new();
    assert_drag_moves(&mut renderer, &mut doc, id, viewport);
    r.work(format!(
        "{}x{} frame of a {} canvas, {count} annotations",
        viewport.width,
        viewport.height,
        label(size)
    ));
    r.measure(20, iters, |i| {
        let (dx, dy) = drag_step(i);
        doc.get_mut(id)
            .expect("dragged annotation")
            .translate(dx, dy);
        let frame = renderer.frame(&doc, viewport, Some(id), None);
        assert_frame(frame, viewport);
        digest(frame)
    });
}

#[derive(Clone, Copy)]
enum Kind {
    Blur,
    Pixelate,
    Spotlight,
    Magnifier,
    Text,
    Freehand,
    RectShadow,
    RectPlain,
}

fn drag_kind(r: &mut Runner, kind: Kind, iters: usize) {
    let at = |x: f32, y: f32| Point::new(x, y);
    let (shape, style) = match kind {
        Kind::Blur => (
            Shape::Blur {
                rect: Rect::new(1200.0, 800.0, 600.0, 300.0),
                radius: 24.0,
            },
            ink(Color::BLUE, 6.0),
        ),
        Kind::Pixelate => (
            Shape::Pixelate {
                rect: Rect::new(1200.0, 800.0, 600.0, 300.0),
                block: 24.0,
            },
            ink(Color::BLUE, 6.0),
        ),
        Kind::Spotlight => (
            Shape::Spotlight {
                rect: Rect::new(1200.0, 700.0, 800.0, 500.0),
                dim: 0.6,
            },
            ink(Color::BLUE, 6.0),
        ),
        Kind::Magnifier => (
            Shape::Magnifier {
                source: at(1500.0, 600.0),
                center: at(1900.0, 1200.0),
                radius: 200.0,
                zoom: 2.0,
            },
            ink(Color::BLUE, 8.0),
        ),
        Kind::Text => (
            text(
                at(1400.0, 900.0),
                "Review capture\nTeam access",
                50.0,
                Some(Color::from_hex("#CAE5FF").expect("valid hex")),
            ),
            ink(Color::from_hex("#226CD7").expect("valid hex"), 8.0),
        ),
        Kind::Freehand => (
            Shape::Freehand {
                points: (0..5000)
                    .map(|k| {
                        let t = k as f32 / 5000.0;
                        let wobble = (hash(k) % 7) as f32 - 3.0;
                        at(
                            1000.0 + 1500.0 * t + wobble,
                            1000.0 + 400.0 * (t * 37.0).sin() + wobble,
                        )
                    })
                    .collect(),
            },
            ink(Color::RED, 8.0),
        ),
        Kind::RectShadow => (
            Shape::Rect {
                rect: Rect::new(1300.0, 800.0, 700.0, 400.0),
                corner_radius: 24.0,
            },
            Style {
                fill: Some(Color::from_hex("#CAE5FF").expect("valid hex")),
                shadow: true,
                ..ink(Color::RED, 8.0)
            },
        ),
        Kind::RectPlain => (
            Shape::Rect {
                rect: Rect::new(1300.0, 800.0, 700.0, 400.0),
                corner_radius: 24.0,
            },
            Style {
                shadow: false,
                ..ink(Color::RED, 8.0)
            },
        ),
    };
    let mut doc = Document::new(screenshot(K4));
    let id = doc.add(shape, style);
    let viewport = fitted(&doc, RETINA_WINDOW);
    let mut renderer = CanvasRenderer::new();
    assert_drag_moves(&mut renderer, &mut doc, id, viewport);
    r.work(format!(
        "{}x{} frame of a 3840x2160 canvas, 1 annotation",
        viewport.width, viewport.height
    ));
    r.measure(20, iters, |i| {
        let (dx, dy) = drag_step(i);
        doc.get_mut(id)
            .expect("dragged annotation")
            .translate(dx, dy);
        let frame = renderer.frame(&doc, viewport, Some(id), None);
        assert_frame(frame, viewport);
        digest(frame)
    });
}

fn app_frame(r: &mut Runner, size: (u32, u32), iters: usize) {
    let (mut doc, ids) = mixed_doc(screenshot(size), 20);
    let id = ids[1];
    let viewport = view(&doc, size);
    let mut renderer = CanvasRenderer::new();
    r.work(format!(
        "{}x{} frame copied once, {} canvas",
        viewport.width,
        viewport.height,
        label(size)
    ));
    r.measure(20, iters, |i| {
        let (dx, dy) = drag_step(i);
        doc.get_mut(id)
            .expect("dragged annotation")
            .translate(dx, dy);
        let frame = renderer.frame(&doc, viewport, Some(id), None);
        assert_frame(frame, viewport);
        let slint = black_box(frame.as_raw().to_vec());
        assert_eq!(slint.len(), frame.len());
        digest(frame) ^ u64::from(slint[slint.len() / 2])
    });
}

fn video_markups(r: &mut Runner, size: (u32, u32), iters: usize) {
    let frame = screenshot(size);
    let (doc, _) = mixed_doc(frame.clone(), 4);
    let markups = doc.state.annotations.clone();
    let mut out = frame.clone();
    r.work(format!("{} frame, {} markups", label(size), markups.len()));
    r.measure(10, iters, |i| {
        out.copy_from_slice(&frame);
        snaptern_render::apply_markups(&mut out, &markups, i as f64 / 60.0);
        digest(&out)
    });
}

fn rebuild(r: &mut Runner, size: (u32, u32), iters: usize) {
    let (doc, _) = mixed_doc(screenshot(size), 20);
    let full = view(&doc, size);
    let c = doc.canvas_rect();
    let zoomed = Viewport {
        source: Rect::new(c.width * 0.1, c.height * 0.1, c.width * 0.8, c.height * 0.8),
        ..full
    };
    let mut renderer = CanvasRenderer::new();
    r.work(format!(
        "{}x{} full recomposition of a {} canvas",
        full.width,
        full.height,
        label(size)
    ));
    r.measure(3, iters, |i| {
        let viewport = if i % 2 == 0 { full } else { zoomed };
        let frame = renderer.frame(&doc, viewport, None, None);
        assert_frame(frame, viewport);
        digest(frame)
    });
}

#[derive(Clone, Copy)]
enum Extra {
    None,
    Backdrop,
    CropRotate,
}

fn export(r: &mut Runner, size: (u32, u32), extra: Extra, iters: usize) {
    let (mut doc, _) = mixed_doc(screenshot(size), 20);
    let (w, h) = size;
    let expected = match extra {
        Extra::None => (w, h),
        Extra::Backdrop => {
            doc.state.backdrop.enabled = true;
            let canvas = doc.state.backdrop.layout(w, h).canvas;
            (canvas.width, canvas.height)
        }
        Extra::CropRotate => {
            let (cw, ch) = (w * 8 / 10, h * 8 / 10);
            doc.state.crop = Some(Rect::new(
                (w / 10) as f32,
                (h / 10) as f32,
                cw as f32,
                ch as f32,
            ));
            doc.state.rotation = Rotation::Cw90;
            (ch, cw)
        }
    };
    r.work(format!("{}x{} flattened image", expected.0, expected.1));
    r.measure(2, iters, |_| {
        let out = snaptern_render::export(&doc);
        assert_eq!(out.dimensions(), expected, "export size");
        digest(&out)
    });
}

fn wallpaper() -> Background {
    Background::Wallpaper {
        name: snaptern_render::wallpaper_names()[0].into(),
    }
}

fn mesh() -> Background {
    Background::Mesh {
        colors: ["#FF5F6D", "#4776E6", "#43E97B", "#FEE140"]
            .map(|c| Color::from_hex(c).expect("valid hex"))
            .to_vec(),
        seed: 7,
    }
}

fn background(r: &mut Runner, bg: Background, blur: f32, (w, h): (u32, u32), iters: usize) {
    let images = Images::new();
    r.work(format!("{w}x{h} background"));
    r.measure(2, iters, |_| {
        let out = snaptern_render::render_background(&bg, blur, w, h, &images);
        assert_eq!(out.dimensions(), (w, h));
        digest(&out)
    });
}

fn thumbnails(r: &mut Runner) {
    let images = Images::new();
    let all: Vec<Background> = snaptern_render::wallpaper_names()
        .iter()
        .map(|name| Background::Wallpaper {
            name: (*name).into(),
        })
        .chain(Background::presets())
        .chain([mesh()])
        .collect();
    r.work(format!("{} thumbnails of 96x60", all.len()));
    r.measure(5, 2000, |_| {
        all.iter().fold(1, |sum, bg| {
            let out = snaptern_render::background_thumbnail(bg, 96, 60, &images);
            assert_eq!(out.dimensions(), (96, 60));
            hash(sum ^ digest(&out))
        })
    });
}

fn warm_up(r: &mut Runner) {
    r.work("fonts loaded, one text measured");
    r.measure(0, 0, |_| {
        snaptern_render::warm_up();
        let (w, h) = snaptern_render::text_size("Review capture", 25.0, true);
        assert!(w > 0.0 && h > 0.0, "text measured after warm-up");
        u64::from(w.to_bits()) << 32 | u64::from(h.to_bits())
    });
}
