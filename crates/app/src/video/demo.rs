//! Demo states of the video editor for `--screenshots` (see shots.rs).

use super::{Editor, captions, decoder, model, soundtrack, style, voice};
use image::RgbaImage;
use slint::ComponentHandle;
use slint::LogicalPosition;
use slint::platform::WindowEvent;
use snaptern_core::cursor::Click;
use snaptern_core::video::VideoProject;
use snaptern_core::{Annotation, Color, Point, Rect, Shape, Style, TimeRange};
use snaptern_media::{MediaError, MediaInfo};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Controls hovered for the tooltip shots (logical px in the 1200 × 760 window).
pub(super) const TOOL_ARROW: (f32, f32) = (349.0, 26.0);
pub(super) const PLAY: (f32, f32) = (579.0, 535.0);
pub(super) const RESTORE: (f32, f32) = (521.0, 618.0);
pub(super) const EXPORT: (f32, f32) = (1143.0, 26.0);

pub fn shots(app: &std::rc::Rc<crate::app::App>, shot: crate::shots::Shot) {
    let editor = Editor::new(
        app,
        Path::new("Recording 2026-11-27 at 09.12.40.mp4"),
        false,
    );
    let w = &editor.window;
    {
        let mut st = editor.state.borrow_mut();
        let source = st.project.source.clone();
        st.project = VideoProject::new(source, 24.0, 1920, 1080);
        st.info = MediaInfo {
            duration: 24.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: true,
            ..MediaInfo::default()
        };
        st.loaded = true;
        // As opened: everything below counts as unsaved edits.
        st.saved = Some(st.project.clone());
        st.position = 4.4;
        st.frame = Some(crate::shots::demo_image(1280, 720));
        st.project.set_trim(1.6, 21.8);
        st.project.add_cut(9.3, 11.4);
        st.mark_in = Some(14.2);
        st.mark_out = Some(16.6);

        // A few markups drawn on the recording, each with its own time range.
        let demo: [(Shape, Color, f32, (f64, f64)); 4] = [
            (
                Shape::Rect {
                    rect: Rect::new(288.0, 190.0, 760.0, 120.0),
                    corner_radius: 8.0,
                },
                Color::RED,
                7.0,
                (2.2, 7.4),
            ),
            (
                Shape::Arrow {
                    from: Point::new(1330.0, 560.0),
                    to: Point::new(1075.0, 300.0),
                    control: None,
                    double_headed: false,
                },
                Color::RED,
                9.0,
                (3.4, 8.2),
            ),
            (
                Shape::Counter {
                    center: Point::new(1010.0, 250.0),
                    number: 1,
                    radius: 34.0,
                },
                Color::BLUE,
                5.0,
                (12.6, 17.4),
            ),
            (
                Shape::Blur {
                    rect: Rect::new(290.0, 640.0, 520.0, 150.0),
                    radius: 18.0,
                },
                Color::RED,
                4.0,
                (13.4, 20.5),
            ),
        ];
        for (shape, color, width, (start, end)) in demo {
            let id = st.next_id;
            st.next_id += 1;
            let mut markup = Annotation::new(
                id,
                shape,
                Style {
                    stroke: color,
                    width,
                    ..Style::default()
                },
            );
            markup.time = Some(TimeRange { start, end });
            st.project.markups.push(markup);
        }
        st.color = Color::YELLOW;
        let style = Style {
            stroke: Color::BLACK,
            shadow: false,
            ..Style::default()
        };
        st.position = 4.0;
        Editor::add_markup(
            &mut st,
            Shape::Text {
                origin: Point::new(1130.0, 600.0),
                text: "Rename the file here".into(),
                font_size: 46.0,
                bold: true,
                align: snaptern_core::TextAlign::Left,
                background: Some(Color::YELLOW),
            },
            style,
        );
        // A fourth markup over the same seconds gets its own lane.
        st.position = 3.0;
        Editor::add_markup(
            &mut st,
            Shape::Counter {
                center: Point::new(1380.0, 300.0),
                number: 2,
                radius: 34.0,
            },
            Style {
                stroke: Color::BLUE,
                width: 5.0,
                ..Style::default()
            },
        );
        st.position = 4.4;
        st.selected = Some(1);
        // A click recorded just before the playhead, shown as a ripple.
        st.project.clicks = vec![Click {
            t: 4.25,
            x: 1240.0,
            y: 470.0,
        }];
        st.project.cursor.click_effect = snaptern_core::video::ClickEffect::Ripple;
        let snapshot = st.project.clone();
        st.undo.push(snapshot);
    }
    w.set_color_index(0);
    editor.show_project_info();
    w.set_loading(false);
    // A filmstrip made of the demo frame with a different wallpaper tint per thumbnail.
    let thumbs: Vec<RgbaImage> = (0..12)
        .map(|i| {
            let mut thumb = crate::shots::demo_image(200, 112);
            for p in thumb.pixels_mut() {
                let [r, g, b, _] = p.0;
                let k = i as f32 / 11.0;
                p.0 = [
                    (f32::from(r) * (1.0 - k) + f32::from(b) * k) as u8,
                    g,
                    (f32::from(b) * (1.0 - k) + f32::from(r) * k) as u8,
                    255,
                ];
            }
            thumb
        })
        .collect();
    if let Some(strip) = model::filmstrip(&thumbs) {
        w.set_filmstrip(crate::imaging::to_slint(&strip));
    }
    editor.sync_all();
    editor.render_preview();
    shot("video", w.window(), 1200, 760);

    // Moving the rectangle onto the centre line with the grid on.
    {
        editor.state.borrow_mut().grid = true;
        w.set_show_grid(true);
        let snap = Some(14.0);
        editor.canvas_press(Point::new(290.0, 250.0), 19.0, snap);
        editor.canvas_drag(Point::new(580.0, 255.0), snap);
        editor.render_preview();
        shot("video-guides", w.window(), 1200, 760);
        editor.canvas_release(Point::new(580.0, 255.0), 19.0);
        editor.undo(false);
        editor.state.borrow_mut().grid = false;
        w.set_show_grid(false);
        editor.sync_all();
        editor.render_preview();
    }

    // Tooltips, hovered with real pointer events: they draw above the canvas and the
    // timeline and stay inside the window.
    let hover = |x: f32, y: f32, wait_ms: u64| {
        w.window().show().ok();
        w.window().dispatch_event(WindowEvent::PointerExited);
        w.window().dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x, y),
        });
        for _ in (0..wait_ms).step_by(40) {
            crate::shots::advance(Duration::from_millis(40));
        }
    };
    let wait_expand =
        (crate::tooltip::EXPAND_DELAY + Duration::from_millis(200)).as_millis() as u64;
    let wait_show = (crate::tooltip::DELAY + Duration::from_millis(200)).as_millis() as u64;
    hover(TOOL_ARROW.0, TOOL_ARROW.1, wait_expand);
    editor.tips.freeze(13);
    shot("video-tooltip-tool", w.window(), 1200, 760);
    hover(PLAY.0, PLAY.1, wait_show);
    shot("video-tooltip-transport", w.window(), 1200, 760);
    hover(RESTORE.0, RESTORE.1, wait_show);
    shot("video-tooltip-timeline", w.window(), 1200, 760);
    hover(EXPORT.0, EXPORT.1, wait_show);
    shot("video-tooltip-edge", w.window(), 1200, 760);
    w.window().dispatch_event(WindowEvent::PointerExited);
    editor.tips.hide();
    w.set_shortcuts_open(true);
    shot("video-shortcuts", w.window(), 1200, 760);
    w.set_shortcuts_open(false);

    editor.open_export();
    shot("video-export-options", w.window(), 1200, 760);
    w.set_export_notice("Export cancelled. Nothing was saved.".into());
    shot("video-export-cancelled", w.window(), 1200, 760);
    w.set_export_notice("".into());
    w.set_export_message("~/Pictures/Snaptern/Recording 2026-11-27 at 09.12.40 edited.mp4".into());
    w.set_export_progress(0.42);
    w.set_export_state(1);
    shot("video-export", w.window(), 1200, 760);
    w.set_export_message("Recording 2026-11-27 at 09.12.40 edited.mp4".into());
    w.set_export_detail("in ~/Pictures/Snaptern".into());
    w.set_export_state(2);
    shot("video-export-done", w.window(), 1200, 760);
    w.set_export_message(
        "The video couldn't be exported.\nffmpeg failed: Conversion failed!".into(),
    );
    w.set_export_state(3);
    shot("video-export-failed", w.window(), 1200, 760);
    w.set_export_open(false);
    w.set_export_state(0);

    // Closing with unsaved edits: the save-changes sheet, light and dark.
    assert!(editor.is_modified(), "demo project has edits");
    editor.confirm_close(Box::new(|_| {}));
    shot("video-save-prompt", w.window(), 1200, 760);
    w.global::<crate::Theme>().invoke_set_appearance(2);
    shot("video-save-prompt-dark", w.window(), 1200, 760);
    w.global::<crate::Theme>().invoke_set_appearance(1);
    editor.save_prompt_answered(2);

    // Styling: backdrop, zoom lane and cursor inspector (video/style.rs).
    style::demo(&editor);
    w.set_inspector_tab(0);
    editor.sync_all();
    editor.render_preview();
    shot("video-backdrop", w.window(), 1200, 760);
    w.set_inspector_tab(1);
    style::demo_select_zoom(&editor, Some(2));
    editor.render_preview();
    shot("video-zoom", w.window(), 1200, 760);
    w.set_inspector_tab(2);
    style::demo_select_zoom(&editor, None);
    editor.render_preview();
    shot("video-cursor", w.window(), 1200, 760);

    // Overlays tab before captions exist: the Camera section with a webcam recorded,
    // background replaced and kept centred.
    w.set_inspector_tab(3);
    let plain = w.get_camera();
    let mut camera = plain.clone();
    camera.available = true;
    camera.enabled = true;
    camera.background = 3;
    camera.scene = 1;
    camera.auto_center = true;
    camera.person_model = true;
    w.set_camera(camera);
    shot("video-camera", w.window(), 1200, 1640);
    w.set_camera(plain);

    // The bubble dragged off its corner, reshaped to a wide squircle and selected.
    let super::Preview::Inline(renderer) = &editor.preview else {
        unreachable!("demo editors render inline")
    };
    renderer.borrow_mut().styler.still_camera = Some(demo_person(640, 480));
    let corner_camera = editor.state.borrow().project.camera;
    {
        let mut st = editor.state.borrow_mut();
        let c = &mut st.project.camera;
        c.enabled = true;
        c.shape = snaptern_core::video::CameraShape::Squircle;
        c.aspect = 16.0 / 9.0;
        c.size = 0.3;
        c.center = Some([0.34, 0.66]);
        st.bubble.selected = true;
    }
    editor.sync_all();
    editor.render_preview();
    let mut camera = w.get_camera();
    camera.available = true;
    w.set_camera(camera);
    shot("video-camera-moved", w.window(), 1200, 1640);
    {
        let mut st = editor.state.borrow_mut();
        st.project.camera = corner_camera;
        st.bubble.selected = false;
    }
    renderer.borrow_mut().styler.still_camera = None;
    editor.sync_all();

    // Captions laid out from the transcript, step notes in the quiet stretches
    // (video/captions.rs).
    captions::demo(&editor);
    w.set_inspector_tab(3);
    editor.sync_all();
    editor.render_preview();
    shot("video-captions", w.window(), 1200, 760);
    // Tall enough to show the whole inspector (no scrolling in headless shots).
    shot("video-captions-inspector", w.window(), 1200, 1640);
    editor.seek(6.6);
    shot("video-step-note", w.window(), 1200, 760);
    editor.seek(4.4);

    // Music with its licence, ducking under speech, loudness (video/soundtrack.rs).
    soundtrack::demo(&editor);
    w.set_inspector_tab(4);
    editor.sync_all();
    editor.render_preview();
    shot("video-audio", w.window(), 1200, 760);
    shot("video-audio-inspector", w.window(), 1200, 1640);
    w.global::<crate::Theme>().invoke_set_appearance(2);
    shot("video-audio-dark", w.window(), 1200, 760);
    w.global::<crate::Theme>().invoke_set_appearance(1);
    editor.app.settings.borrow_mut().video_prefs.online_music = false;
    editor.sync_sound();
    w.set_music_sheet_open(true);
    shot("video-free-music-consent", w.window(), 1200, 760);
    editor.app.settings.borrow_mut().video_prefs.online_music = true;
    editor.sync_sound();
    shot("video-free-music", w.window(), 1200, 760);
    w.set_music_sheet_open(false);

    // The narration in another voice (video/voice.rs): the switch in the inspector, then the
    // Replace Voice sheet with the account's voices.
    let demo_track = std::env::temp_dir().join("snaptern-demo-new-voice.m4a");
    let _ = std::fs::write(&demo_track, b"");
    voice::demo(&editor, demo_track);
    editor.sync_all();
    shot("video-new-voice-inspector", w.window(), 1200, 1640);
    editor.sync_voice();
    w.set_voice_rights(true);
    w.set_voice_sheet_open(true);
    shot("video-replace-voice", w.window(), 1200, 760);
    w.set_voice_sheet_open(false);
    w.set_voice_rights(false);

    editor.open_export();
    w.set_export_subtitles(true);
    shot("video-export-subtitles", w.window(), 1200, 760);
    w.set_export_open(false);
    w.set_inspector_tab(0);

    let missing = Editor::new(
        app,
        Path::new("Recording 2026-11-27 at 09.12.40.mp4"),
        false,
    );
    missing.fail(&MediaError::FfmpegMissing);
    shot("video-ffmpeg-missing", missing.window.window(), 1200, 760);

    // SNAPTERN_SHOTS_VIDEO=<file> also renders a real recording through the same probe,
    // frame and filmstrip calls the window uses (run here directly: there is no event loop).
    if let Some(path) = std::env::var_os("SNAPTERN_SHOTS_VIDEO").map(PathBuf::from) {
        let real = Editor::new(app, &path, false);
        match snaptern_media::probe(&path) {
            Ok(info) => {
                {
                    let mut st = real.state.borrow_mut();
                    st.project =
                        VideoProject::new(path.clone(), info.duration, info.width, info.height);
                    st.position = info.duration * 0.4;
                    st.frame =
                        snaptern_media::extract_frame(&path, st.position, decoder::PREVIEW_MAX.0)
                            .ok();
                    st.info = info;
                    st.loaded = true;
                }
                real.show_project_info();
                real.window.set_loading(false);
                let (width, height) = {
                    let st = real.state.borrow();
                    (st.project.width, st.project.height)
                };
                let count = model::filmstrip_count(width, height);
                if let Some(strip) = snaptern_media::thumbnails(&path, count, 112)
                    .ok()
                    .and_then(|thumbs| model::filmstrip(&thumbs))
                {
                    real.window.set_filmstrip(crate::imaging::to_slint(&strip));
                }
                real.sync_all();
                real.render_preview();
            }
            Err(e) => real.fail(&e),
        }
        shot("video-real", real.window.window(), 1200, 760);
    }
}

/// A stand-in webcam picture: a person in front of a warm wall.
fn demo_person(width: u32, height: u32) -> RgbaImage {
    let (w, h) = (width as f32, height as f32);
    RgbaImage::from_fn(width, height, |x, y| {
        let (x, y) = (x as f32, y as f32);
        let head = ((x - w * 0.5) / (h * 0.15)).powi(2) + ((y - h * 0.42) / (h * 0.19)).powi(2);
        let body = ((x - w * 0.5) / (h * 0.42)).powi(2) + ((y - h * 1.08) / (h * 0.42)).powi(2);
        let c = if head < 1.0 {
            [224, 172, 140]
        } else if body < 1.0 {
            [52, 72, 110]
        } else {
            let t = y / h;
            [
                (236.0 - 40.0 * t) as u8,
                (206.0 - 40.0 * t) as u8,
                (170.0 - 30.0 * t) as u8,
            ]
        };
        image::Rgba([c[0], c[1], c[2], 255])
    })
}
