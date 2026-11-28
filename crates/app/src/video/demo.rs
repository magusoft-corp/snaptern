//! Demo states of the video editor for `--screenshots` (see shots.rs).

use super::{Editor, decoder, model};
use image::RgbaImage;
use slint::ComponentHandle;
use snaptern_core::cursor_track::Click;
use snaptern_core::video::VideoProject;
use snaptern_core::{Annotation, Color, Point, Rect, Shape, Style, TimeRange};
use snaptern_media::{MediaError, MediaInfo};
use std::path::{Path, PathBuf};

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
        st.project.show_clicks = true;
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
