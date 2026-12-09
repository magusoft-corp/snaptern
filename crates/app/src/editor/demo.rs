//! Demo states of the editor for `--screenshots` (see `crate::shots`).

use super::model::{Editor, Mods, Tool};
use super::{EditorWin, ocr};
use crate::app::App;
use crate::backdrop_ui::PictureSource;
use slint::ComponentHandle;
use snaptern_core::{
    Background, Border, Color, CornerStyle, Document, Point, Rect, ShadowStyle, Shape, Style,
    TextAlign,
};
use snaptern_ml::{QrCode, SensitiveKind, SensitiveMatch, TextLine};
use std::rc::Rc;
use std::sync::Arc;

const W: u32 = 1280;
const H: u32 = 800;

/// Geometry of the fake app window drawn by `shots::demo_image(1600, 1000)`.
const WIN_X: f32 = 200.0;
const WIN_Y: f32 = 125.0;

fn text_line_rect(line: u32) -> Rect {
    let len = 1200 * (55 + (line * 37) % 40) / 100;
    let len = (len as f32).min(1200.0 - 64.0);
    Rect::new(WIN_X + 32.0, WIN_Y + 52.0 + line as f32 * 28.0, len, 10.0)
}

fn annotate(ed: &mut Editor) {
    let doc = &mut ed.doc;
    let style = |tool| ed_style(tool);
    doc.add(
        Shape::Highlighter {
            points: line_points(text_line_rect(3), 5.0),
        },
        style(Tool::Highlighter),
    );
    doc.add(
        Shape::Blur {
            rect: text_line_rect(9).union(&text_line_rect(10)).inflate(8.0),
            radius: 14.0,
        },
        style(Tool::Blur),
    );
    doc.add(
        Shape::Rect {
            rect: Rect::new(860.0, 300.0, 380.0, 150.0),
            corner_radius: 0.0,
        },
        style(Tool::Rect),
    );
    doc.add(
        Shape::Arrow {
            from: Point::new(1380.0, 640.0),
            to: Point::new(1180.0, 470.0),
            control: Some(Point::new(1360.0, 500.0)),
            double_headed: false,
        },
        style(Tool::Arrow),
    );
    doc.add(
        Shape::Text {
            origin: Point::new(1250.0, 660.0),
            text: "New toolbar".into(),
            font_size: 40.0,
            bold: true,
            align: TextAlign::Left,
            background: Some(Color::WHITE),
        },
        style(Tool::Text),
    );
    for (x, y) in [(260.0, 260.0), (260.0, 400.0), (260.0, 540.0)] {
        doc.add(
            Shape::Counter {
                center: Point::new(x, y),
                number: 0,
                radius: 20.0,
            },
            style(Tool::Counter),
        );
    }
    doc.add(
        Shape::Ellipse {
            rect: Rect::new(520.0, 640.0, 260.0, 90.0),
        },
        Style {
            stroke: Color::GREEN,
            ..style(Tool::Ellipse)
        },
    );
}

fn ed_style(tool: Tool) -> Style {
    super::model::default_style(tool)
}

fn line_points(r: Rect, step: f32) -> Vec<Point> {
    let y = r.center().y;
    let n = (r.width / step) as usize;
    (0..=n)
        .map(|i| Point::new(r.x + i as f32 * step, y))
        .collect()
}

fn prepare(win: &Rc<EditorWin>) {
    prepare_sized(win, W, H);
}

fn prepare_sized(win: &Rc<EditorWin>, w: u32, h: u32) {
    use slint::platform::WindowEvent;
    let window = win.window.window();
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 2.0 });
    window.set_size(slint::LogicalSize::new(w as f32, h as f32));
    win.last_render.set(None);
    win.sync();
}

fn fake_ocr() -> ocr::OcrResult {
    let texts = [
        "Release notes — Snaptern 1.0",
        "Capture any area, window or the full screen in one shortcut.",
        "Annotate with arrows, shapes, counters, text and highlights.",
        "Invoice #2026-114 sent to billing@example.com",
        "Blur or pixelate anything sensitive before you share.",
        "Pin screenshots on top of every window while you work.",
        "Read text from images fully offline (PaddleOCR).",
        "Call +1 415 555 0100 for support.",
        "Backdrops add gradients, padding and rounded corners.",
    ];
    let lines: Vec<TextLine> = texts
        .iter()
        .enumerate()
        .map(|(i, t)| TextLine {
            text: (*t).into(),
            bbox: text_line_rect(i as u32),
            confidence: 0.97,
        })
        .collect();
    let sensitive = vec![
        SensitiveMatch {
            kind: SensitiveKind::Email,
            text: "billing@example.com".into(),
            bbox: Rect::new(700.0, text_line_rect(3).y, 260.0, 10.0),
        },
        SensitiveMatch {
            kind: SensitiveKind::Phone,
            text: "+1 415 555 0100".into(),
            bbox: Rect::new(330.0, text_line_rect(7).y, 200.0, 10.0),
        },
    ];
    ocr::OcrResult {
        lines: Ok(lines),
        qr: vec![QrCode {
            text: "https://github.com/magusoft-corp/snaptern".into(),
            bbox: Rect::new(1200.0, 700.0, 120.0, 120.0),
        }],
        sensitive,
    }
}

pub fn shots(app: &Rc<App>, shot: crate::shots::Shot) {
    let doc = Document::new(crate::shots::demo_image(1600, 1000));
    let Some(win) = EditorWin::create(app, doc, None) else {
        return;
    };
    {
        let mut ed = win.ed.borrow_mut();
        annotate(&mut ed);
        ed.set_tool(Tool::Rect);
        ed.selected = ed
            .doc
            .state
            .annotations
            .iter()
            .find(|a| matches!(a.shape, Shape::Rect { .. }))
            .map(|a| a.id);
    }
    prepare(&win);
    shot("editor-annotated", win.window.window(), W, H);

    // Smart guides while moving the rectangle onto the centre, then with the grid on
    // while lining its left edge up with the ellipse.
    for (name, grid, to) in [
        ("editor-guides", false, Point::new(613.0, 500.0)),
        ("editor-grid", true, Point::new(523.0, 575.0)),
    ] {
        let from = Point::new(860.0, 375.0);
        {
            let mut ed = win.ed.borrow_mut();
            ed.set_tool(Tool::Select);
            ed.grid = grid;
            ed.snap_tol = win.view.borrow().canvas_len(super::SNAP_DISTANCE);
            let m = Mods::default();
            ed.pointer_down(from, 4.0, m);
            ed.pointer_move(to, m);
        }
        prepare(&win);
        shot(name, win.window.window(), W, H);
        let mut ed = win.ed.borrow_mut();
        ed.pointer_up(to, Mods::default());
        ed.undo();
        ed.grid = false;
        ed.set_tool(Tool::Rect);
    }

    // Inline text editing.
    {
        let mut ed = win.ed.borrow_mut();
        ed.set_tool(Tool::Text);
        let id = ed
            .doc
            .state
            .annotations
            .iter()
            .find(|a| matches!(a.shape, Shape::Text { .. }))
            .map(|a| a.id);
        if let Some(id) = id {
            ed.start_text_edit(id);
        }
    }
    win.begin_text_ui();
    prepare(&win);
    shot("editor-text", win.window.window(), W, H);
    win.ed.borrow_mut().commit_text();

    // Backdrop: wallpaper, picture with blur, inset with a border and continuous corners.
    {
        let mut ed = win.ed.borrow_mut();
        ed.set_tool(Tool::Select);
        ed.selected = None;
        let b = &mut ed.doc.state.backdrop;
        b.enabled = true;
        b.background = Background::Wallpaper {
            name: "dusk".into(),
        };
        b.padding = 96.0;
        b.corner_radius = 16.0;
    }
    prepare(&win);
    shot("editor-backdrop-wallpaper", win.window.window(), W, H);
    // Kept for the README.
    shot("editor-backdrop", win.window.window(), W, H);

    {
        let picture = |name: &str| {
            Arc::new(snaptern_render::render_background(
                &Background::Wallpaper { name: name.into() },
                0.0,
                1600,
                1000,
                &snaptern_render::Images::new(),
            ))
        };
        let (main, other) = (picture("canyon"), picture("tide"));
        let thumbs = [("Canyon", &main), ("Tide", &other)]
            .into_iter()
            .map(|(label, p)| {
                (
                    PictureSource {
                        path: label.into(),
                        label: label.into(),
                    },
                    Arc::new(crate::backdrop_ui::picture_thumbnail(p)),
                )
            })
            .collect();
        let mut ed = win.ed.borrow_mut();
        ed.doc.images.insert(900, main);
        let b = &mut ed.doc.state.backdrop;
        b.background = Background::Image { image: 900 };
        b.background_blur = 18.0;
        drop(ed);
        win.backdrop_demo_pictures(thumbs);
    }
    prepare(&win);
    shot("editor-backdrop-image", win.window.window(), W, H);

    {
        let mut ed = win.ed.borrow_mut();
        let b = &mut ed.doc.state.backdrop;
        b.background = Background::Mesh {
            colors: ["#43CBFF", "#9708CC", "#5B8CFF", "#7DE2FC"]
                .iter()
                .filter_map(|c| Color::from_hex(c))
                .collect(),
            seed: 8,
        };
        b.background_blur = 0.0;
        b.inset = 18.0;
        b.corner_radius = 28.0;
        b.corner_style = CornerStyle::Continuous;
        b.border = Some(Border {
            width: 2.0,
            color: Color::rgba(255, 255, 255, 140),
        });
        b.shadow_style = Some(ShadowStyle {
            opacity: 0.45,
            blur: 40.0,
            distance: 24.0,
            angle: 90.0,
        });
    }
    prepare(&win);
    shot("editor-backdrop-inset", win.window.window(), W, H);
    win.ed.borrow_mut().doc.state.backdrop.enabled = false;

    // Color picker with an area probe and contrast check.
    {
        let mut ed = win.ed.borrow_mut();
        ed.set_tool(Tool::ColorPicker);
        let m = Mods::default();
        let r = text_line_rect(0).inflate(6.0);
        ed.pointer_down(Point::new(r.x, r.y), 2.0, m);
        ed.pointer_move(Point::new(r.right(), r.bottom()), m);
        ed.pointer_up(Point::new(r.right(), r.bottom()), m);
    }
    prepare(&win);
    shot("editor-color", win.window.window(), W, H);

    // Ruler.
    {
        let mut ed = win.ed.borrow_mut();
        ed.doc.state.scale_factor = 2.0;
        ed.set_tool(Tool::Ruler);
        let m = Mods::default();
        ed.pointer_down(Point::new(WIN_X, WIN_Y + 700.0), 2.0, m);
        ed.pointer_move(Point::new(WIN_X + 1200.0, WIN_Y + 700.0), m);
        ed.pointer_up(Point::new(WIN_X + 1200.0, WIN_Y + 700.0), m);
    }
    prepare(&win);
    shot("editor-ruler", win.window.window(), W, H);

    // Crop, with the aspect presets and size fields in the inspector (16:9, in points).
    {
        let mut ed = win.ed.borrow_mut();
        ed.set_tool(Tool::Crop);
        ed.crop_draft = Some(Rect::new(WIN_X - 40.0, WIN_Y - 40.0, 1280.0, 830.0));
        ed.set_crop_aspect(Some(16.0 / 9.0));
    }
    prepare(&win);
    shot("editor-crop", win.window.window(), W, H);
    {
        let mut ed = win.ed.borrow_mut();
        ed.set_crop_aspect(None);
        ed.set_tool(Tool::Arrow);
    }

    // OCR results, docked at the right, with "1 of 2 matches" for the search.
    win.ocr.borrow_mut().start(Point::default(), false);
    win.ocr.borrow_mut().finish(fake_ocr());
    win.ocr.borrow_mut().set_query("snaptern");
    let text = win.ocr.borrow().text();
    win.window.set_ocr_text(text.into());
    win.sync_ocr();
    prepare(&win);
    win.show_ocr_match();
    prepare(&win);
    shot("editor-ocr", win.window.window(), W, H);

    // OCR failure offers to try again.
    win.ocr.borrow_mut().start(Point::default(), false);
    win.ocr.borrow_mut().finish(ocr::OcrResult {
        lines: Err(snaptern_ml::MlError::Other(
            "The model could not be loaded.".into(),
        )),
        qr: vec![],
        sensitive: vec![],
    });
    win.sync_ocr();
    prepare(&win);
    shot("editor-ocr-failed", win.window.window(), W, H);
    win.view.borrow_mut().fit();

    // OCR without models.
    win.ocr.borrow_mut().start(Point::default(), false);
    win.ocr.borrow_mut().finish(ocr::OcrResult {
        lines: Err(snaptern_ml::MlError::ModelMissing("ocr".into())),
        qr: vec![],
        sensitive: vec![],
    });
    win.sync_ocr();
    prepare(&win);
    shot("editor-ocr-missing", win.window.window(), W, H);
    win.ocr.borrow_mut().visible = false;
    win.ocr.borrow_mut().query.clear();
    win.sync_ocr();

    // Live Text: recognized text selected across two lines with the Select tool.
    {
        let mut ed = win.ed.borrow_mut();
        ed.set_tool(Tool::Select);
        ed.selected = None;
    }
    let recognized = fake_ocr().recognized();
    win.set_live_result(recognized);
    {
        let mut live = win.live.borrow_mut();
        live.begin(super::livetext::Pos {
            line: 1,
            offset: 12,
        });
        live.extend(super::livetext::Pos {
            line: 2,
            offset: 36,
        });
    }
    prepare(&win);
    shot("editor-livetext", win.window.window(), W, H);

    // Live Text: double-clicked line turned into editable text.
    win.live.borrow_mut().clear_selection();
    win.edit_live_line(0);
    prepare(&win);
    shot("editor-livetext-edit", win.window.window(), W, H);
    {
        let mut ed = win.ed.borrow_mut();
        ed.commit_text();
        ed.undo();
        ed.set_tool(Tool::Arrow);
    }

    // Tooltips: compact after a short hover, with an animated preview after a long one.
    let anchor = |x: f32| crate::EdRect {
        x,
        y: 11.0,
        w: 30.0,
        h: 30.0,
    };
    win.tips
        .hover("tool:5", true, anchor(59.0 + 4.0 * 32.0), || {
            super::tip_content("tool:5")
        });
    win.tips.show();
    prepare(&win);
    shot("editor-tooltip-compact", win.window.window(), W, H);
    win.tips.hover("tool:1", true, anchor(59.0), || {
        super::tip_content("tool:1")
    });
    if let Some(preview) = super::tip_preview("tool:1") {
        win.tips.expand(&preview);
        win.tips.freeze(13);
    }
    prepare(&win);
    shot("editor-tooltip", win.window.window(), W, H);
    win.tips.hide();

    // Viewer mode: "2 / 5" in the toolbar and the edge chevrons.
    *win.gallery.borrow_mut() = super::gallery::Gallery::new(
        (1..=5)
            .map(|i| std::path::PathBuf::from(format!("Screenshot {i}.png")))
            .collect(),
        1,
    );
    win.ed.borrow_mut().path = Some("Screenshot 2.png".into());
    win.window.set_chevrons_pinned(true);
    prepare(&win);
    shot("editor-viewer", win.window.window(), W, H);
    // Narrow windows: icon-only pills, then tools move into the "»" menu.
    for (name, w) in [
        ("editor-viewer-1024", 1024),
        ("editor-viewer-900", 900),
        (
            "editor-viewer-narrowest",
            760 + super::WINDOW_CONTROLS_WIDTH as u32,
        ),
    ] {
        prepare_sized(&win, w, H);
        shot(name, win.window.window(), w, H);
    }
    win.window.set_chevrons_pinned(false);
    *win.gallery.borrow_mut() = super::gallery::Gallery::default();
    win.ed.borrow_mut().path = None;
    win.set_live_result(None);

    // Narrow window without viewer mode.
    prepare_sized(&win, 960, H);
    shot("editor-narrow-960", win.window.window(), 960, H);

    // A file dragged over the window.
    win.window.set_drop_hover(true);
    prepare(&win);
    shot("editor-drop", win.window.window(), W, H);
    win.window.set_drop_hover(false);

    // Selected numbered step: the Size slider.
    {
        let mut ed = win.ed.borrow_mut();
        ed.set_tool(Tool::Select);
        ed.selected = ed
            .doc
            .state
            .annotations
            .iter()
            .find(|a| matches!(a.shape, Shape::Counter { .. }))
            .map(|a| a.id);
    }
    prepare(&win);
    shot("editor-step", win.window.window(), W, H);

    // Dark appearance.
    win.window.invoke_set_dark(true);
    {
        let mut ed = win.ed.borrow_mut();
        ed.set_tool(Tool::Arrow);
        ed.selected = ed
            .doc
            .state
            .annotations
            .iter()
            .find(|a| matches!(a.shape, Shape::Arrow { .. }))
            .map(|a| a.id);
    }
    prepare(&win);
    shot("editor-dark", win.window.window(), W, H);
    // Dark crop inspector and docked OCR panel.
    {
        let mut ed = win.ed.borrow_mut();
        ed.set_tool(Tool::Crop);
        ed.crop_draft = Some(Rect::new(WIN_X - 40.0, WIN_Y - 40.0, 1280.0, 830.0));
    }
    prepare(&win);
    shot("editor-crop-dark", win.window.window(), W, H);
    win.ed.borrow_mut().set_tool(Tool::Arrow);
    win.ocr.borrow_mut().start(Point::default(), false);
    win.ocr.borrow_mut().finish(fake_ocr());
    win.ocr.borrow_mut().set_query("snaptern");
    let text = win.ocr.borrow().text();
    win.window.set_ocr_text(text.into());
    win.sync_ocr();
    prepare(&win);
    win.show_ocr_match();
    prepare(&win);
    shot("editor-ocr-dark", win.window.window(), W, H);
    win.close_ocr();
    win.window.invoke_set_dark(false);

    // Closing with unsaved edits: the save-changes sheet, light and dark.
    {
        let mut ed = win.ed.borrow_mut();
        ed.set_tool(Tool::Select);
        ed.selected = None;
        ed.path = Some("Screenshot 2026-11-28 at 10.24.31.png".into());
    }
    prepare(&win);
    assert!(win.has_unsaved_changes(), "demo document has edits");
    win.confirm_close(Box::new(|_| {}));
    shot("editor-save-prompt", win.window.window(), W, H);
    win.window.invoke_set_dark(true);
    shot("editor-save-prompt-dark", win.window.window(), W, H);
    win.window.invoke_set_dark(false);
    win.save_prompt_answered(2);
    win.ed.borrow_mut().path = None;

    // Export sheet: AVIF with its quality and file size, then JPEG XL lossless (dark).
    win.export_sheet_demo(
        snaptern_core::settings::ImageFormat::Avif,
        "File size: about 84 KB",
    );
    prepare(&win);
    shot("editor-export-avif", win.window.window(), W, H);
    win.export_sheet_demo(
        snaptern_core::settings::ImageFormat::Jxl,
        "File size: about 284 KB",
    );
    win.window.invoke_set_dark(true);
    prepare(&win);
    shot("editor-export-jxl-dark", win.window.window(), W, H);
    win.window.invoke_set_dark(false);
    win.window.set_export_open(false);
}

/// Draws a rectangle in the newest editor the way a mouse drag does, waits for live text
/// and closes the editor (`--memory-probe`, see memprobe.rs). Returns how long each
/// dragged frame took to render the canvas, in milliseconds.
pub(crate) fn probe_edit(width: u32, height: u32) -> Vec<f64> {
    let Some(win) = super::EDITORS.with(|e| e.borrow().last().cloned()) else {
        return Vec::new();
    };
    let window = win.window.window();
    crate::shots::draw(window, width, height);
    win.sync();
    win.ed.borrow_mut().set_tool(Tool::Rect);
    let (w, h) = (width as f32, height as f32);
    let from = (w * 0.3, h * 0.3);
    let mods = Mods::default();
    win.pointer(0, 0, from.0, from.1, mods);
    let mut frames = Vec::new();
    for i in 1..=60 {
        let t = i as f32 / 60.0;
        let started = std::time::Instant::now();
        win.pointer(2, 0, from.0 + w * 0.3 * t, from.1 + h * 0.2 * t, mods);
        win.sync();
        frames.push(started.elapsed().as_secs_f64() * 1000.0);
        crate::shots::draw(window, width, height);
    }
    win.pointer(1, 0, from.0 + w * 0.3, from.1 + h * 0.2, mods);
    win.sync();
    crate::shots::draw(window, width, height);
    let waiting = std::time::Instant::now();
    while win.live_running.get() && waiting.elapsed() < std::time::Duration::from_secs(20) {
        crate::shots::pump();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    win.close_now();
    frames
}
