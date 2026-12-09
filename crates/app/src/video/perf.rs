//! Timings of the video editor's interactive paths on a long, fully styled project.
//! `cargo test -p snaptern --release video::perf -- --ignored --nocapture`

use super::*;
use snaptern_core::cursor::{CURSOR_TRACK_VERSION, CursorSample};
use snaptern_core::keys::KeyStroke;
use snaptern_core::subtitles::Word;
use snaptern_core::video::{
    Caption, ClickEffect, CursorMode, SpeedSegment, ZoomSegment, ZoomTarget,
};

const MINUTES: f64 = 30.0;

pub(super) fn long_project(editor: &Editor) {
    let duration = MINUTES * 60.0;
    let mut st = editor.state.borrow_mut();
    let source = st.project.source.clone();
    st.project = VideoProject::new(source, duration, 1920, 1080);
    st.info = MediaInfo {
        duration,
        width: 1920,
        height: 1080,
        fps: 60.0,
        has_audio: true,
        ..MediaInfo::default()
    };
    st.loaded = true;
    st.saved = Some(st.project.clone());
    st.frame = Some(crate::shots::demo_image(1280, 720));
    st.position = duration / 2.0;
    let p = &mut st.project;
    p.backdrop.enabled = true;
    p.backdrop.padding = 96.0;
    p.backdrop.corner_radius = 18.0;
    p.cursor.mode = CursorMode::Styled;
    p.cursor.click_effect = ClickEffect::Ripple;
    p.caption_style.enabled = true;
    let mut t = 2.0;
    let mut id = 1;
    while t + 6.0 < duration {
        p.zooms.push(ZoomSegment {
            id,
            start: t,
            end: t + 4.0,
            scale: 2.0,
            target: ZoomTarget::Cursor,
            instant: false,
            disabled: false,
        });
        id += 1;
        t += 20.0;
    }
    let mut t = 10.0;
    while t + 5.0 < duration {
        p.speeds.push(SpeedSegment {
            start: t,
            end: t + 3.0,
            rate: 2.0,
        });
        t += 60.0;
    }
    for i in 0..(duration as usize / 3) {
        let s = i as f64 * 3.0;
        p.captions.push(Caption::speech(
            s,
            s + 2.8,
            format!("caption number {i} says hi"),
        ));
        for w in 0..6 {
            let ws = s + w as f64 * 0.45;
            p.transcript
                .push(Word::new(ws, ws + 0.4, format!("w{i}_{w}")));
        }
    }
    for i in 0..(duration as usize / 4) {
        let ts = i as f64 * 4.0;
        p.clicks.push(Click {
            t: ts,
            x: 100.0 + (i % 17) as f32 * 100.0,
            y: 100.0 + (i % 9) as f32 * 100.0,
        });
        p.keys.push(KeyStroke {
            t: ts + 1.0,
            keys: "Ctrl+S".into(),
        });
    }
    for i in 0..400u64 {
        let s = i as f64 * duration / 400.0;
        let mut m = Annotation::new(
            i + 1,
            Shape::Rect {
                rect: Rect::new(200.0 + (i % 10) as f32 * 50.0, 200.0, 300.0, 150.0),
                corner_radius: 8.0,
            },
            Style::default(),
        );
        m.time = Some(TimeRange {
            start: s,
            end: s + 5.0,
        });
        p.markups.push(m);
    }
    st.next_id = 1000;
    let samples: Vec<CursorSample> = (0..(duration * 60.0) as usize)
        .map(|i| {
            let t = i as f64 / 60.0;
            CursorSample {
                t,
                x: 960.0 + 600.0 * (t * 0.7).sin() as f32,
                y: 540.0 + 300.0 * (t * 1.3).cos() as f32,
                buttons: u8::from(i % 240 < 6),
                shape: 0,
            }
        })
        .collect();
    drop(st);
    editor.style.borrow_mut().track = Some(Arc::new(CursorTrack {
        version: CURSOR_TRACK_VERSION,
        width: 1920,
        height: 1080,
        samples,
        cursor_in_video: false,
    }));
}

fn time(label: &str, n: usize, mut f: impl FnMut(usize)) {
    f(0);
    let start = Instant::now();
    for i in 0..n {
        f(i);
    }
    let per = start.elapsed().as_secs_f64() * 1000.0 / n as f64;
    eprintln!("{label:<40} {per:>9.3} ms");
}

#[test]
#[ignore = "timing report, run on demand"]
fn video_perf() {
    let _ = crate::shots::install_platform();
    let app = App::for_tests();
    let editor = Editor::new(&app, Path::new("perf.mp4"), false);
    long_project(&editor);
    editor.show_project_info();
    editor.window.set_loading(false);
    assert!(crate::shots::render_window(editor.window.window(), 1200, 760).is_some());
    let duration = MINUTES * 60.0;

    time("sync_all", 10, |_| editor.sync_all());
    time("render_preview (styled)", 30, |i| {
        editor.state.borrow_mut().position = 100.0 + i as f64 * 0.016;
        editor.render_preview();
    });
    let scene = {
        let st = editor.state.borrow();
        preview::Scene {
            project: st.project.clone(),
            track: editor.style.borrow().track.clone(),
            overview: false,
        }
    };
    let mut renderer = preview::Renderer::default();
    let image = crate::shots::demo_image(1280, 720);
    time("preview thread frame (styled)", 30, |i| {
        renderer.render(&scene, &image, 200.0 + i as f64 * 0.016);
    });
    let mut plain = scene.clone();
    plain.project.backdrop.enabled = false;
    plain.project.zooms.clear();
    plain.project.speeds.clear();
    plain.project.caption_style.enabled = false;
    plain.project.cursor.mode = CursorMode::Recorded;
    plain.project.cursor.click_effect = ClickEffect::None;
    plain.project.keystrokes.enabled = false;
    time("preview thread frame (plain, markups)", 30, |i| {
        renderer.render(&plain, &image, 200.0 + i as f64 * 0.016);
    });
    editor.state.borrow_mut().playing = false;
    time("seek", 20, |i| editor.seek(duration * i as f64 / 20.0));
    time("zoom drag step", 30, |i| {
        let s = 2.0 + i as f64 * 0.05;
        editor.zoom_time(1, s, s + 4.0, 0, false);
    });
    editor.zoom_time(1, 2.0, 6.0, 0, true);
    time("trim drag step", 30, |i| {
        editor.trim(i as f64 * 0.1, duration, false);
    });
    editor.trim(0.0, duration, true);
    editor.seek(100.0);
    editor.select_markup(34);
    time("markup time drag step", 30, |i| {
        let s = 99.0 + i as f64 * 0.02;
        editor.markup_time(34, s, s + 5.0, false);
    });
    editor.markup_time(34, 99.0, 104.0, true);
    time("markup move drag step", 30, |i| {
        editor.canvas_pointer(0, 0.3, 0.3, 800.0, false);
        editor.canvas_pointer(1, 0.3 + i as f32 * 0.001, 0.3, 800.0, false);
        editor.canvas_pointer(2, 0.3 + i as f32 * 0.001, 0.3, 800.0, false);
    });
    time("undo", 10, |_| editor.undo(false));
    time("window render", 10, |_| {
        crate::shots::render_window(editor.window.window(), 1200, 760);
    });
}

#[test]
#[ignore = "timing report, run on demand"]
fn video_perf_parts() {
    let _ = crate::shots::install_platform();
    let app = App::for_tests();
    let editor = Editor::new(&app, Path::new("perf.mp4"), false);
    long_project(&editor);
    let st = editor.state.borrow();
    let sty = editor.style.borrow();
    let track = sty.track.as_deref();
    time("CameraTrack::build", 5, |_| {
        snaptern_core::motion::CameraTrack::build(&st.project, track);
    });
    time("CursorPath::for_project", 5, |_| {
        snaptern_core::motion::CursorPath::for_project(&st.project, track);
    });
    time("project clone", 20, |_| {
        let _ = st.project.clone();
    });
    time("project eq", 20, |_| {
        assert!(st.saved.as_ref() != Some(&st.project));
    });
    time("serialize", 5, |_| {
        let _ = serde_json::to_vec_pretty(&st.project).unwrap();
    });
    let mut img = RgbaImage::new(1280, 720);
    time("text overlays (cold, new caption)", 10, |i| {
        snaptern_render::draw_text_overlays(
            &mut img,
            1280,
            720,
            &st.project,
            3.0 * (i + 20) as f64 + 0.1,
        );
    });
    time("text overlays (warm)", 10, |_| {
        snaptern_render::draw_text_overlays(&mut img, 1280, 720, &st.project, 60.1);
    });
}
