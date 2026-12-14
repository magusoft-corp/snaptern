//! Video editor window: preview player, trim / cut timeline, timed markups and export.
//! Owner: home-settings-video agent.

mod audio;
mod bubble;
mod captions;
mod decoder;
mod demo;
mod model;
mod online;
#[cfg(test)]
mod perf;
mod preview;
mod soundtrack;
mod speed;
mod style;
mod tips;
mod voice;

pub use demo::shots;

use crate::app::App;
use crate::settings_window::{
    display_path, existing_ancestor, reveal_in_folder, reveal_label, track_appearance,
};
use crate::tooltip::Tooltips;
use crate::{VideoCut, VideoHandle, VideoLine, VideoMarkup, VideoTick, VideoWindow, VideoZoomRow};
use decoder::{Decoder, Event, Job};
use image::RgbaImage;
use slint::platform::Key;
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use snaptern_core::cursor::{self, Click, CursorTrack};
use snaptern_core::snap::{Axis, Guide, Snapper, grid_lines, grid_spacing};
use snaptern_core::video::{ClickEffect, ExportOptions, VideoFormat, VideoProject};
use snaptern_core::{Annotation, AnnotationId, Color, Point, Rect, Shape, Style, TimeRange};
use snaptern_media::{ExportMethod, MediaError, MediaInfo};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Swatches in the toolbar.
const COLORS: [Color; 6] = [
    Color::RED,
    Color::ORANGE,
    Color::YELLOW,
    Color::GREEN,
    Color::BLUE,
    Color::WHITE,
];
/// How long a new markup stays on screen, in seconds.
const MARKUP_SECONDS: f64 = 3.0;
/// Markup lanes always shown; more appear when markups overlap further.
const MIN_LANES: i32 = 3;
const UNDO_LIMIT: usize = 100;
/// Playback rates offered by the rate button (J/L still go up to 4×).
const RATES: [f64; 4] = [1.0, 1.5, 2.0, 0.5];
/// Head start for playback with sound, so ffmpeg has the first samples ready on time.
const AUDIO_LEAD: Duration = Duration::from_millis(120);
/// Two presses on a markup within this time edit it (text).
const DOUBLE_CLICK: Duration = Duration::from_millis(450);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Select,
    Arrow,
    Rect,
    Text,
    Highlight,
    Blur,
    Counter,
}

impl Tool {
    fn from_index(index: i32) -> Self {
        match index {
            1 => Tool::Arrow,
            2 => Tool::Rect,
            3 => Tool::Text,
            4 => Tool::Highlight,
            5 => Tool::Blur,
            6 => Tool::Counter,
            _ => Tool::Select,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Drag {
    Create {
        id: AnnotationId,
        origin: Point,
    },
    /// `moved` is how far the markup has moved since the press at `start`, after snapping.
    Move {
        id: AnnotationId,
        start: Point,
        moved: Point,
    },
    Handle {
        id: AnnotationId,
        index: usize,
    },
}

struct ExportJob {
    cancel: Arc<AtomicBool>,
    output: PathBuf,
    /// The edits being exported; they count as saved once the export succeeds.
    project: VideoProject,
}

struct State {
    project: VideoProject,
    info: MediaInfo,
    loaded: bool,
    undo: Vec<VideoProject>,
    redo: Vec<VideoProject>,
    /// The project as it was before the drag in progress; becomes one undo step.
    gesture: Option<VideoProject>,
    position: f64,
    playing: bool,
    /// 1, 2 or 4; negative while playing backwards.
    speed: f64,
    /// Playback rate chosen with the rate button.
    rate: f64,
    /// Preview sound off (M).
    muted: bool,
    /// Serial of the decoder request whose frames are wanted.
    serial: u64,
    frame: Option<RgbaImage>,
    tool: Tool,
    color: Color,
    selected: Option<AnnotationId>,
    drag: Option<Drag>,
    /// Smart guides the markup being dragged lines up with (project pixels).
    guides: Vec<Guide>,
    /// Show the grid and snap markups to it.
    grid: bool,
    /// The webcam bubble being selected or dragged on the preview.
    bubble: bubble::Bubble,
    lanes: HashMap<AnnotationId, i32>,
    mark_in: Option<f64>,
    mark_out: Option<f64>,
    /// Where the text being typed will be placed (project pixels).
    text_at: Option<Point>,
    /// The text markup being edited, when the field was reopened on an existing one.
    editing: Option<AnnotationId>,
    /// Last press on a markup, for double-clicks.
    last_press: Option<(AnnotationId, Instant)>,
    next_id: AnnotationId,
    export: Option<ExportJob>,
    exported: Option<PathBuf>,
    /// The project as loaded or last exported (None until the video is loaded).
    saved: Option<VideoProject>,
}

/// What a dragged markup snaps to: the frame, the other markups showing now and the grid.
fn snapper(st: &State, exclude: Option<AnnotationId>) -> Snapper {
    let canvas = Rect::new(
        0.0,
        0.0,
        st.project.width.max(1) as f32,
        st.project.height.max(1) as f32,
    );
    let others = st
        .project
        .markups
        .iter()
        .filter(|m| Some(m.id) != exclude && m.is_visible_at(Some(st.position)))
        .map(model::snap_bounds);
    Snapper::new(canvas, others, st.grid.then(|| grid_spacing(canvas)))
}

impl State {
    fn new(source: PathBuf) -> Self {
        Self {
            project: VideoProject::new(source, 0.0, 16, 9),
            info: MediaInfo::default(),
            loaded: false,
            undo: Vec::new(),
            redo: Vec::new(),
            gesture: None,
            position: 0.0,
            playing: false,
            speed: 1.0,
            rate: 1.0,
            muted: false,
            serial: 0,
            frame: None,
            tool: Tool::Select,
            color: COLORS[0],
            selected: None,
            drag: None,
            guides: Vec::new(),
            grid: false,
            bubble: bubble::Bubble::default(),
            lanes: HashMap::new(),
            mark_in: None,
            mark_out: None,
            text_at: None,
            editing: None,
            last_press: None,
            next_id: 1,
            export: None,
            exported: None,
            saved: None,
        }
    }

    /// Edits (trim, cuts, markups…) not yet exported since the video was opened.
    fn is_modified(&self) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|saved| *saved != self.project)
    }
}

struct Editor {
    id: u64,
    app: Rc<App>,
    window: VideoWindow,
    markups: Rc<VecModel<VideoMarkup>>,
    cuts: Rc<VecModel<VideoCut>>,
    state: RefCell<State>,
    /// Backdrop, zoom and cursor styling (video/style.rs).
    style: RefCell<style::Styling>,
    zoom_rows: Rc<VecModel<VideoZoomRow>>,
    speed_rows: Rc<VecModel<VideoZoomRow>>,
    selected_speed: Cell<Option<usize>>,
    /// Captions, step notes and subtitle files (video/captions.rs).
    captions: RefCell<captions::CaptionUi>,
    caption_rows: Rc<VecModel<VideoZoomRow>>,
    /// Music, voice and loudness (video/soundtrack.rs).
    sound: RefCell<soundtrack::SoundUi>,
    /// Replace Voice sheet (video/voice.rs).
    voice: RefCell<voice::VoiceUi>,
    music_rows: Rc<VecModel<VideoZoomRow>>,
    /// What the preview plays besides the recording's sound, shared with the feeder thread.
    mix: audio::SharedMix,
    /// The click effect the toolbar's Show Clicks button turns back on.
    last_click_effect: Cell<ClickEffect>,
    /// Draws preview frames on its own thread when decoding (inline for screenshots/tests).
    preview: Preview,
    /// The scene the preview thread draws, to skip handing over unchanged ones.
    scene: RefCell<Option<Arc<preview::Scene>>>,
    decoder: Option<Decoder>,
    /// Opened on the first play with sound.
    audio: RefCell<Option<audio::Output>>,
    reverse_timer: slint::Timer,
    toast_timer: slint::Timer,
    /// What to do once closing with unsaved edits is settled: called with true when the
    /// window may close (exported or discarded), false when the user kept it. Stays set
    /// while the export started by "Save…" runs.
    close_pending: RefCell<Option<crate::app::CloseDecision>>,
    tips: Rc<Tooltips<VideoWindow>>,
}

enum Preview {
    /// Rendered on the UI thread from `State::frame` (screenshots, tests).
    Inline(Box<RefCell<preview::Renderer>>),
    Thread(preview::Worker),
}

thread_local! {
    static EDITORS: RefCell<Vec<Rc<Editor>>> = const { RefCell::new(Vec::new()) };
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn editor(id: u64) -> Option<Rc<Editor>> {
    EDITORS.with(|e| e.borrow().iter().find(|e| e.id == id).cloned())
}

/// Runs `f` on the UI thread with the editor `id`, if its window is still open.
fn post(id: u64, f: impl FnOnce(&Rc<Editor>) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(editor) = editor(id) {
            f(&editor);
        }
    });
}

/// Opens a recording or any other video in a new editor window.
pub fn open(app: &Rc<App>, path: &Path) {
    let editor = Editor::new(app, path, true);
    connect(&editor);
    EDITORS.with(|e| e.borrow_mut().push(editor.clone()));
    let _ = editor.window.show();

    if snaptern_media::ffmpeg_path().is_none() {
        editor.fail(&MediaError::FfmpegMissing);
        return;
    }
    let id = editor.id;
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let info = snaptern_media::probe(&path);
        let clicks = info
            .as_ref()
            .map(|info| recorded_clicks(&path, info.width, info.height))
            .unwrap_or_default();
        post(id, move |editor| match info {
            Ok(info) => editor.loaded(info, clicks),
            Err(e) => editor.fail(&e),
        });
    });
}

/// Asks every video window with unsaved edits, one after another, whether to export
/// them (closing each one that was settled). `done(false)` when the user cancelled.
pub fn confirm_close_all(done: crate::app::CloseDecision) {
    let windows: Vec<Rc<Editor>> = EDITORS.with(|e| {
        e.borrow()
            .iter()
            .filter(|e| e.is_modified())
            .cloned()
            .collect()
    });
    confirm_in_turn(windows, done);
}

fn confirm_in_turn(mut windows: Vec<Rc<Editor>>, done: crate::app::CloseDecision) {
    if windows.is_empty() {
        done(true);
        return;
    }
    let editor = windows.remove(0);
    let weak = Rc::downgrade(&editor);
    editor.confirm_close(Box::new(move |close| {
        if !close {
            done(false);
            return;
        }
        if let Some(editor) = weak.upgrade() {
            editor.close_now();
        }
        confirm_in_turn(windows, done);
    }));
}

/// Clicks from the cursor track recorded next to `video`, in video pixels.
fn recorded_clicks(video: &Path, width: u32, height: u32) -> Vec<Click> {
    CursorTrack::load(&cursor::cursor_track_path(video))
        .map(|t| t.clicks_in(width, height))
        .unwrap_or_default()
}

fn friendly_error(error: &MediaError) -> (String, String) {
    match error {
        MediaError::FfmpegMissing => (
            "FFmpeg is missing".into(),
            "Snaptern uses FFmpeg to open and export videos, and couldn't find it. \
             Reinstall Snaptern, or install FFmpeg and make sure it is on your PATH."
                .into(),
        ),
        MediaError::Io(e) => ("This video can't be opened".into(), e.to_string()),
        other => (
            "This video can't be opened".into(),
            format!("The file may be damaged or in a format FFmpeg can't read.\n{other}"),
        ),
    }
}

fn to_slint_color(c: Color) -> slint::Color {
    slint::Color::from_argb_u8(c.a, c.r, c.g, c.b)
}

impl Editor {
    fn new(app: &Rc<App>, path: &Path, decode: bool) -> Rc<Self> {
        let window = VideoWindow::new().expect("video window");
        crate::chrome::install(&window);
        track_appearance(app, &window);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let markups = Rc::new(VecModel::<VideoMarkup>::default());
        let cuts = Rc::new(VecModel::<VideoCut>::default());
        window.set_markups(ModelRc::from(markups.clone()));
        let zoom_rows = Rc::new(VecModel::<VideoZoomRow>::default());
        window.set_zooms(ModelRc::from(zoom_rows.clone()));
        let speed_rows = Rc::new(VecModel::<VideoZoomRow>::default());
        window.set_speeds(ModelRc::from(speed_rows.clone()));
        let caption_rows = Rc::new(VecModel::<VideoZoomRow>::default());
        window.set_caption_rows(ModelRc::from(caption_rows.clone()));
        let music_rows = Rc::new(VecModel::<VideoZoomRow>::default());
        window.set_music_rows(ModelRc::from(music_rows.clone()));
        window.set_cuts(ModelRc::from(cuts.clone()));
        window.set_file_name(
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
                .into(),
        );
        let colors: Vec<slint::Color> = COLORS.iter().copied().map(to_slint_color).collect();
        window.set_colors(ModelRc::from(colors.as_slice()));
        window.set_hatch(crate::imaging::to_slint(&model::hatch_tile()));
        window.set_reveal_label(reveal_label().into());
        window.set_mac(cfg!(target_os = "macos"));
        window.set_rate_text(model::format_rate(1.0).into());
        window.set_loading(true);
        let grid = app.settings.borrow().show_grid;
        window.set_show_grid(grid);
        let tips = Tooltips::new(&window);
        window.on_tip_hover({
            let weak = Rc::downgrade(&tips);
            move |key, on, x, y, w, h| {
                if let Some(tooltips) = weak.upgrade() {
                    tooltips.hover(&key, on, crate::tooltip::anchor(x, y, w, h), || {
                        tips::content(&key)
                    });
                }
            }
        });

        let (preview, decoder) = if decode {
            let worker = preview::Worker::spawn(move || post(id, |editor| editor.frame_ready()));
            let sink = worker.sink();
            // Frames go straight to the preview thread; the window hears about the rest.
            let decoder = Decoder::spawn(path.to_path_buf(), move |event| match event {
                Event::Frame {
                    serial,
                    time,
                    image,
                } => sink.submit(serial, time, image),
                other => post(id, move |editor| editor.decoded(other)),
            });
            (Preview::Thread(worker), Some(decoder))
        } else {
            (Preview::Inline(Box::default()), None)
        };
        Rc::new(Self {
            id,
            app: app.clone(),
            window,
            markups,
            cuts,
            state: RefCell::new(State {
                grid,
                ..State::new(path.to_path_buf())
            }),
            style: RefCell::new(style::Styling::new(decode)),
            zoom_rows,
            speed_rows,
            selected_speed: Cell::new(None),
            captions: RefCell::new(captions::CaptionUi::default()),
            caption_rows,
            sound: RefCell::new(soundtrack::SoundUi::default()),
            voice: RefCell::new(voice::VoiceUi::default()),
            music_rows,
            mix: audio::SharedMix::default(),
            last_click_effect: Cell::new(ClickEffect::Ripple),
            preview,
            scene: RefCell::new(None),
            decoder,
            audio: RefCell::new(None),
            reverse_timer: slint::Timer::default(),
            toast_timer: slint::Timer::default(),
            close_pending: RefCell::new(None),
            tips,
        })
    }

    // ----- loading -----------------------------------------------------------------------

    fn fail(&self, error: &MediaError) {
        let (title, message) = friendly_error(error);
        self.window.set_loading(false);
        self.window.set_error_title(title.into());
        self.window.set_error_message(message.into());
    }

    fn loaded(self: &Rc<Self>, info: MediaInfo, clicks: Vec<Click>) {
        let show_clicks = self.app.settings.borrow().record_show_clicks;
        let source = {
            let mut st = self.state.borrow_mut();
            let source = st.project.source.clone();
            st.project = VideoProject::new(source.clone(), info.duration, info.width, info.height);
            if show_clicks && !clicks.is_empty() {
                st.project.cursor.click_effect = ClickEffect::Ripple;
            }
            st.project.clicks = clicks;
            st.project.keys =
                snaptern_core::keys::KeyTrack::load(&snaptern_core::keys::keys_path(&source))
                    .map(|t| t.strokes)
                    .unwrap_or_default();
            st.info = info.clone();
            st.loaded = true;
            st.saved = Some(st.project.clone());
            source
        };
        self.style_loaded(&info);
        self.show_project_info();
        self.window.set_loading(false);
        self.sync_all();
        self.render_preview();
        self.request_still();

        self.app.add_recent(source.clone());
        crate::home::refresh(&self.app);

        // The filmstrip is decoded once, in the background.
        let id = self.id;
        let (width, height) = {
            let st = self.state.borrow();
            (st.project.width, st.project.height)
        };
        std::thread::spawn(move || {
            let count = model::filmstrip_count(width, height);
            match snaptern_media::thumbnails(&source, count, 112) {
                Ok(thumbs) => {
                    if let Some(strip) = model::filmstrip(&thumbs) {
                        post(id, move |editor| {
                            editor
                                .window
                                .set_filmstrip(crate::imaging::to_slint(&strip));
                        });
                    }
                }
                Err(e) => log::warn!("filmstrip: {e}"),
            }
        });
    }

    /// Static facts about the source: size, frame rate, ruler.
    fn show_project_info(&self) {
        let st = self.state.borrow();
        let w = &self.window;
        w.set_frame_width(st.project.width.max(1) as i32);
        w.set_frame_height(st.project.height.max(1) as i32);
        w.set_duration(st.project.duration as f32);
        w.set_duration_text(model::format_time(st.project.duration).into());
        w.set_has_audio(st.info.has_audio);
        let fps = st.info.fps;
        let fps_text = if fps > 0.0 {
            format!(" · {} fps", (fps * 100.0).round() / 100.0)
        } else {
            String::new()
        };
        w.set_subtitle(format!("{} × {}{fps_text}", st.project.width, st.project.height).into());
        let ticks: Vec<VideoTick> = model::ticks(st.project.duration)
            .into_iter()
            .map(|(time, label)| VideoTick {
                time: time as f32,
                label: label.into(),
            })
            .collect();
        w.set_ticks(ModelRc::from(ticks.as_slice()));
    }

    // ----- decoding and playback ---------------------------------------------------------

    fn fps(&self) -> f64 {
        let fps = self.state.borrow().info.fps;
        if fps > 1.0 { fps } else { 30.0 }
    }

    /// Decodes the frame at the playhead; `exact: false` (scrubbing) shows the nearest
    /// keyframe first and the exact frame once the playhead rests.
    fn request_still(&self) {
        self.request_still_with(true);
    }

    fn request_still_with(&self, exact: bool) {
        let Some(decoder) = &self.decoder else { return };
        // The frame is drawn with the project as it is now.
        self.render_preview();
        let mut st = self.state.borrow_mut();
        if !st.loaded {
            return;
        }
        // The last frame starts one frame before the end.
        let last = (st.project.duration - 0.5 / st.info.fps.max(1.0)).max(0.0);
        st.serial = decoder.request(Job::Still {
            time: st.position.min(last),
            exact,
        });
        self.accept_frames_from(st.serial);
    }

    /// The preview thread drops frames of older decoder requests from now on.
    fn accept_frames_from(&self, serial: u64) {
        if let Preview::Thread(worker) = &self.preview {
            worker.accept_from(serial);
        }
    }

    fn decoded(self: &Rc<Self>, event: Event) {
        match event {
            // Frames go to the preview thread (see `new`).
            Event::Frame { .. } => {}
            Event::Ended { serial } => {
                {
                    let mut st = self.state.borrow_mut();
                    if serial != st.serial || !st.playing {
                        return;
                    }
                    st.playing = false;
                    st.speed = 1.0;
                    if let Some((_, end)) = st.project.segments().last() {
                        st.position = *end;
                    }
                }
                self.stop_audio();
                self.sync_position();
            }
            Event::Failed { serial, message } => {
                log::warn!("decoding failed: {message}");
                let mut st = self.state.borrow_mut();
                if serial == st.serial {
                    st.playing = false;
                    drop(st);
                    self.stop_audio();
                    self.sync_position();
                }
            }
        }
    }

    fn pause(&self) {
        self.reverse_timer.stop();
        self.stop_audio();
        let mut st = self.state.borrow_mut();
        if !st.playing {
            return;
        }
        // Reverse playback only seeks; its last frame request must stay valid.
        if st.speed > 0.0
            && let Some(decoder) = &self.decoder
        {
            st.serial = decoder.stop();
            self.accept_frames_from(st.serial);
        }
        st.playing = false;
        st.speed = 1.0;
        drop(st);
        self.sync_position();
    }

    /// Plays forward at `speed` from the playhead (from the start when at the end).
    fn play(&self, speed: f64) {
        self.reverse_timer.stop();
        if self.decoder.is_some() {
            self.render_preview();
        }
        let fps = self.fps();
        let segments = {
            let st = self.state.borrow();
            if !st.loaded {
                return;
            }
            model::segments_from(&st.project, st.position)
        };
        let Some(&(start, _, _)) = segments.first() else {
            return;
        };
        let start_at = self.start_audio(&segments, speed);
        {
            let mut st = self.state.borrow_mut();
            st.position = start;
            st.playing = true;
            st.speed = speed;
            if let Some(decoder) = &self.decoder {
                st.serial = decoder.request(Job::Play {
                    segments,
                    fps,
                    speed,
                    start_at,
                });
                self.accept_frames_from(st.serial);
            }
        }
        self.sync_position();
    }

    /// Starts the sound for a forward play of `segments`; returns when the first frame is due.
    fn start_audio(&self, segments: &[(f64, f64, f64)], speed: f64) -> Instant {
        let (wanted, voice, music) = {
            let st = self.state.borrow();
            let has_music = !st.project.soundtrack.music.is_empty();
            // The new voice (Audio › New Voice) plays in place of the recorded sound.
            let voice = st
                .info
                .has_audio
                .then(|| st.project.sound_path().to_path_buf());
            // Music clips are placed on the output timeline.
            let music = segments
                .first()
                .filter(|_| has_music)
                .map(|&(start, _, _)| audio::MusicFeed {
                    mix: Arc::clone(&self.mix),
                    out_start: snaptern_core::motion::source_to_output(&st.project, start)
                        .unwrap_or(0.0),
                });
            (
                (voice.is_some() || music.is_some()) && !st.muted && self.decoder.is_some(),
                voice,
                music,
            )
        };
        if !wanted {
            self.stop_audio();
            return Instant::now();
        }
        let mut audio = self.audio.borrow_mut();
        if audio.is_none() {
            *audio = audio::Output::open();
        }
        let Some(out) = audio.as_ref() else {
            return Instant::now();
        };
        let start_at = Instant::now() + AUDIO_LEAD;
        let generation = out.ring.start(start_at);
        out.ring.set_muted(false);
        out.resume();
        audio::feed_mixed(
            Arc::clone(&out.ring),
            generation,
            voice,
            segments.to_vec(),
            speed,
            music,
        );
        start_at
    }

    fn stop_audio(&self) {
        if let Some(out) = self.audio.borrow().as_ref() {
            out.pause();
        }
    }

    fn toggle_mute(&self) {
        let (muted, playing, speed) = {
            let mut st = self.state.borrow_mut();
            st.muted = !st.muted;
            (st.muted, st.playing, st.speed)
        };
        self.window.set_muted(muted);
        let running = self
            .audio
            .borrow()
            .as_ref()
            .is_some_and(|out| out.ring.is_running());
        if let Some(out) = self.audio.borrow().as_ref() {
            out.ring.set_muted(muted);
        }
        // Unmuted mid-play without a sound run: restart from here so it starts in sync.
        if !muted && playing && speed > 0.0 && !running {
            self.play(speed);
        }
        self.toast(if muted { "Sound off" } else { "Sound on" });
    }

    /// Next playback rate (1×, 1.5×, 2×, 0.5×); applies at once while playing.
    fn cycle_rate(&self) {
        let (rate, playing, speed) = {
            let mut st = self.state.borrow_mut();
            let i = RATES.iter().position(|r| *r == st.rate).unwrap_or(0);
            st.rate = RATES[(i + 1) % RATES.len()];
            (st.rate, st.playing, st.speed)
        };
        self.window.set_rate_text(model::format_rate(rate).into());
        if playing && speed > 0.0 {
            self.play(rate);
        } else {
            self.sync_position();
        }
    }

    /// Plays backwards by seeking; coarse, but good enough to find a spot (J key).
    fn play_reverse(self: &Rc<Self>, speed: f64) {
        {
            let mut st = self.state.borrow_mut();
            if !st.loaded {
                return;
            }
            if st.playing
                && st.speed > 0.0
                && let Some(decoder) = &self.decoder
            {
                st.serial = decoder.stop();
                self.accept_frames_from(st.serial);
            }
            st.playing = true;
            st.speed = -speed;
        }
        self.stop_audio();
        let weak = Rc::downgrade(self);
        const TICK: f64 = 0.1;
        self.reverse_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_secs_f64(TICK),
            move || {
                let Some(editor) = weak.upgrade() else { return };
                let stop = {
                    let mut st = editor.state.borrow_mut();
                    let floor = st.project.trim_start.min(st.position);
                    st.position = (st.position - TICK * speed).max(floor);
                    st.position <= floor
                };
                editor.request_still();
                if stop {
                    editor.pause();
                } else {
                    editor.sync_position();
                }
            },
        );
        self.sync_position();
    }

    fn toggle_play(&self) {
        let (playing, rate) = {
            let st = self.state.borrow();
            (st.playing, st.rate)
        };
        if playing {
            self.pause();
        } else {
            self.play(rate);
        }
    }

    /// Moves the playhead; `exact: false` while scrubbing (see `request_still_with`).
    fn seek(&self, time: f64) {
        self.seek_with(time, true);
    }

    fn seek_with(&self, time: f64, exact: bool) {
        self.pause();
        {
            let mut st = self.state.borrow_mut();
            st.position = time.clamp(0.0, st.project.duration);
        }
        self.request_still_with(exact);
        self.sync_position();
        // With a decoder, the new frame is drawn when it arrives.
        if self.decoder.is_none() {
            self.render_preview();
        }
    }

    fn step(&self, frames: i32, seconds: bool) {
        let delta = if seconds {
            f64::from(frames)
        } else {
            f64::from(frames) / self.fps()
        };
        let position = self.state.borrow().position;
        self.seek(position + delta);
    }

    // ----- preview -----------------------------------------------------------------------

    /// Redraws the preview after an edit: the frame with the markups, styling and captions
    /// at the playhead. Drawn on the preview thread when decoding.
    fn render_preview(&self) {
        let scene = {
            let st = self.state.borrow();
            let sty = self.style.borrow();
            preview::Scene {
                project: st.project.clone(),
                track: sty.track.clone(),
                overview: self.window.get_zoom_dot_visible(),
            }
        };
        match &self.preview {
            Preview::Thread(worker) => {
                let mut last = self.scene.borrow_mut();
                if last.as_deref() == Some(&scene) {
                    return;
                }
                let scene = Arc::new(scene);
                *last = Some(scene.clone());
                worker.set_scene(scene);
            }
            Preview::Inline(renderer) => {
                let rendered = {
                    let st = self.state.borrow();
                    let Some(frame) = &st.frame else { return };
                    renderer.borrow_mut().render(&scene, frame, st.position)
                };
                self.show_rendered(rendered);
                self.sync_selection();
            }
        }
    }

    /// A frame finished on the preview thread: put it on screen (playback moves the
    /// playhead with it).
    fn frame_ready(&self) {
        let Preview::Thread(worker) = &self.preview else {
            return;
        };
        let Some(shown) = worker.take() else { return };
        let playing = {
            let mut st = self.state.borrow_mut();
            // Current: drawn after the latest request, or from that request's own frame
            // (which may reach the renderer before it hears about the request).
            if shown.generation != st.serial && shown.serial != st.serial {
                return;
            }
            let playing = st.playing && st.speed > 0.0;
            if playing && shown.serial == st.serial {
                st.position = shown.time;
            }
            playing
        };
        worker.presented(&shown);
        self.show_rendered(shown.rendered);
        if playing {
            self.sync_position();
        } else {
            self.sync_selection();
        }
    }

    // ----- window state ------------------------------------------------------------------

    fn sync_all(&self) {
        self.sync_position();
        self.sync_timeline();
        self.sync_markups();
        self.sync_history();
        self.sync_style();
        self.sync_speeds();
        self.sync_captions();
        self.sync_sound();
    }

    fn sync_position(&self) {
        let st = self.state.borrow();
        let w = &self.window;
        w.set_position(st.position as f32);
        w.set_time_text(model::format_time(st.position).into());
        w.set_playing(st.playing);
        w.set_speed_text(
            if st.playing && st.speed != st.rate {
                model::format_rate(st.speed)
            } else {
                String::new()
            }
            .into(),
        );
        drop(st);
        self.sync_selection();
    }

    fn sync_timeline(&self) {
        let st = self.state.borrow();
        let w = &self.window;
        w.set_trim_start(st.project.trim_start as f32);
        w.set_trim_end(st.project.trim_end as f32);
        w.set_mark_in(st.mark_in.map_or(-1.0, |t| t as f32));
        w.set_mark_out(st.mark_out.map_or(-1.0, |t| t as f32));
        let cuts: Vec<VideoCut> = st
            .project
            .cuts
            .iter()
            .map(|&(start, end)| VideoCut {
                start: start as f32,
                end: end as f32,
            })
            .collect();
        update_model(&self.cuts, cuts, |a, b| a == b);
        w.set_has_clicks(!st.project.clicks.is_empty());
        w.set_show_clicks(st.project.cursor.click_effect != ClickEffect::None);
        let output = st.project.output_duration();
        w.set_output_text(
            if st.loaded && (output - st.project.duration).abs() > 0.05 {
                format!("Edited length {}", model::format_time(output))
            } else {
                String::new()
            }
            .into(),
        );
        drop(st);
        // Trim and cuts change the camera and cursor timelines the preview draws.
        self.render_preview();
    }

    fn sync_markups(&self) {
        {
            let mut st = self.state.borrow_mut();
            // Lanes stay put during a drag, so bars don't jump under the pointer.
            if st.gesture.is_none() {
                st.lanes = model::assign_lanes(&st.project.markups);
            }
        }
        let st = self.state.borrow();
        let lanes = st.lanes.values().max().map_or(0, |l| l + 1);
        self.window.set_lane_count(lanes.max(MIN_LANES));
        let rows: Vec<VideoMarkup> = st
            .project
            .markups
            .iter()
            .map(|m| {
                let (label, kind) = model::markup_label(&m.shape);
                let tint = model::markup_tint(m);
                let time = m.time.unwrap_or(TimeRange {
                    start: 0.0,
                    end: st.project.duration,
                });
                VideoMarkup {
                    id: m.id as i32,
                    label: label.into(),
                    kind,
                    start: time.start as f32,
                    end: time.end as f32,
                    tint: to_slint_color(tint),
                    dark_text: model::ink_on(tint) == Color::BLACK,
                    selected: st.selected == Some(m.id),
                    lane: st.lanes.get(&m.id).copied().unwrap_or(0),
                }
            })
            .collect();
        update_model(&self.markups, rows, |a, b| a.id == b.id);
        drop(st);
        self.sync_selection();
        self.markup_selection_changed();
    }

    /// Selection frame and handles over the player (hidden while the markup isn't on screen).
    fn sync_selection(&self) {
        self.sync_guides();
        let st = self.state.borrow();
        let w = &self.window;
        let (pw, ph) = (
            st.project.width.max(1) as f32,
            st.project.height.max(1) as f32,
        );
        // Hidden during playback: nothing to update on every frame.
        if st.playing && !w.get_selection_visible() {
            return;
        }
        if st.bubble.selected && st.project.camera.enabled && !st.playing {
            let (ow, oh) = style::canvas_size(&st.project, None);
            let r = snaptern_render::camera_rect(&st.project.camera, ow, oh);
            let (fw, fh) = (ow as f32, oh as f32);
            w.set_selection_x(r.x / fw);
            w.set_selection_y(r.y / fh);
            w.set_selection_width(r.width / fw);
            w.set_selection_height(r.height / fh);
            w.set_selection_visible(true);
            let handles = bubble::handles(r).map(|p| VideoHandle {
                x: p.x / fw,
                y: p.y / fh,
            });
            w.set_handles(ModelRc::from(handles.as_slice()));
            return;
        }
        let selected = st
            .selected
            .and_then(|id| st.project.markups.iter().find(|m| m.id == id))
            .filter(|m| m.is_visible_at(Some(st.position)) && !st.playing);
        match selected {
            Some(markup) => {
                let b = model::selection_bounds(markup);
                // Through backdrop, crop and zoom when the preview is styled.
                let (x, y, width, height) =
                    self.rect_to_view(b.x / pw, b.y / ph, b.width / pw, b.height / ph);
                w.set_selection_x(x);
                w.set_selection_y(y);
                w.set_selection_width(width);
                w.set_selection_height(height);
                w.set_selection_visible(true);
                let handles: Vec<VideoHandle> = markup
                    .handles()
                    .iter()
                    .map(|p| {
                        let (x, y) = self.source_to_view(p.x / pw, p.y / ph);
                        VideoHandle { x, y }
                    })
                    .collect();
                w.set_handles(ModelRc::from(handles.as_slice()));
            }
            None => {
                w.set_selection_visible(false);
                w.set_handles(ModelRc::default());
            }
        }
    }

    fn sync_history(&self) {
        let st = self.state.borrow();
        self.window.set_can_undo(!st.undo.is_empty());
        self.window.set_can_redo(!st.redo.is_empty());
        drop(st);
        self.autosave();
    }

    fn toast(&self, text: &str) {
        self.window.set_toast_text(text.into());
        self.window.set_toast_shown(true);
        let weak = self.window.as_weak();
        self.toast_timer.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(1800),
            move || {
                if let Some(window) = weak.upgrade() {
                    window.set_toast_shown(false);
                }
            },
        );
    }

    // ----- undo --------------------------------------------------------------------------

    fn push_undo(st: &mut State, before: VideoProject) {
        st.undo.push(before);
        if st.undo.len() > UNDO_LIMIT {
            st.undo.remove(0);
        }
        st.redo.clear();
    }

    /// Starts a drag whose intermediate states must not flood the undo stack.
    fn begin_gesture(&self) {
        let mut st = self.state.borrow_mut();
        if st.gesture.is_none() {
            st.gesture = Some(st.project.clone());
        }
    }

    fn end_gesture(&self) {
        let mut st = self.state.borrow_mut();
        if let Some(before) = st.gesture.take()
            && before != st.project
        {
            Self::push_undo(&mut st, before);
        }
    }

    fn undo(&self, redo: bool) {
        self.pause();
        {
            let mut st = self.state.borrow_mut();
            st.gesture = None;
            st.drag = None;
            st.bubble.drag = None;
            let Some(other) = (if redo { st.redo.pop() } else { st.undo.pop() }) else {
                return;
            };
            let current = std::mem::replace(&mut st.project, other);
            if redo {
                st.undo.push(current);
            } else {
                st.redo.push(current);
            }
            if let Some(id) = st.selected
                && !st.project.markups.iter().any(|m| m.id == id)
            {
                st.selected = None;
            }
        }
        self.sync_all();
        self.render_preview();
    }

    // ----- trim, marks and cuts ----------------------------------------------------------

    fn trim(&self, start: f64, end: f64, done: bool) {
        self.pause();
        self.begin_gesture();
        let moved = {
            let mut st = self.state.borrow_mut();
            let (old_start, old_end) = (st.project.trim_start, st.project.trim_end);
            st.project.set_trim(start, end);
            // Show the frame under the handle being dragged, like QuickTime.
            let edge = if (st.project.trim_start - old_start).abs() > 1e-6 {
                Some(st.project.trim_start)
            } else if (st.project.trim_end - old_end).abs() > 1e-6 {
                Some(st.project.trim_end)
            } else {
                None
            };
            if let Some(edge) = edge {
                st.position = edge;
            }
            edge.is_some()
        };
        if done {
            self.end_gesture();
            self.sync_history();
        }
        if moved {
            // Keyframes while dragging; the exact frame follows once the handle rests.
            self.request_still_with(done);
        }
        self.sync_timeline();
        self.sync_position();
    }

    fn mark(&self, out: bool) {
        {
            let mut st = self.state.borrow_mut();
            let position = st.position;
            if out {
                let start = st.mark_in.unwrap_or(st.project.trim_start);
                if position > start {
                    st.mark_in = Some(start);
                    st.mark_out = Some(position);
                } else {
                    // An end before the start: treat it as the new start.
                    st.mark_in = Some(position);
                    st.mark_out = None;
                }
            } else {
                st.mark_in = Some(position);
                if st.mark_out.is_some_and(|end| end <= position) {
                    st.mark_out = None;
                }
            }
        }
        self.sync_timeline();
    }

    fn cut_selection(&self) {
        self.pause();
        let result = {
            let mut st = self.state.borrow_mut();
            let (Some(start), Some(end)) = (st.mark_in, st.mark_out) else {
                return self.toast("Mark a range with I and O first");
            };
            let before = st.project.clone();
            st.project.add_cut(start, end);
            if st.project.output_duration() < 0.1 {
                st.project = before;
                Err("Something has to stay in the video")
            } else {
                Self::push_undo(&mut st, before);
                st.mark_in = None;
                st.mark_out = None;
                if st.position > start && st.position < end {
                    st.position = end;
                }
                Ok(())
            }
        };
        match result {
            Ok(()) => {
                self.request_still();
                self.sync_all();
            }
            Err(message) => self.toast(message),
        }
    }

    /// Moves the ends of the removed range `index` (dragging its edges on the filmstrip).
    fn cut_time(&self, index: usize, start: f64, end: f64, done: bool) {
        self.pause();
        self.begin_gesture();
        {
            let mut st = self.state.borrow_mut();
            let duration = st.project.duration;
            let Some(&(old_start, _)) = st.project.cuts.get(index) else {
                return;
            };
            let start = start.clamp(0.0, duration);
            let end = end.clamp(start + 0.05, duration.max(start + 0.05));
            st.project.cuts[index] = (start, end);
            if done {
                // Ranges dragged over each other merge.
                let cuts = std::mem::take(&mut st.project.cuts);
                for (s, e) in cuts {
                    st.project.add_cut(s, e);
                }
            }
            // Show the frame under the edge being dragged.
            st.position = if (start - old_start).abs() > 1e-9 {
                start
            } else {
                end
            };
        }
        if done {
            self.end_gesture();
            self.sync_history();
        }
        self.request_still();
        self.sync_timeline();
        self.sync_position();
    }

    /// Click ripples on or off (undoable, like any other edit).
    fn toggle_grid(&self) {
        let on = {
            let mut st = self.state.borrow_mut();
            st.grid = !st.grid;
            st.grid
        };
        self.app.settings.borrow_mut().show_grid = on;
        self.app.save_settings();
        self.window.set_show_grid(on);
        self.sync_selection();
    }

    /// Pushes the grid and the smart guides of the markup being dragged to the preview.
    fn sync_guides(&self) {
        let st = self.state.borrow();
        let w = &self.window;
        let (pw, ph) = (
            st.project.width.max(1) as f32,
            st.project.height.max(1) as f32,
        );
        let line = |a: Point, b: Point| {
            let (x1, y1) = self.source_to_view(a.x / pw, a.y / ph);
            let (x2, y2) = self.source_to_view(b.x / pw, b.y / ph);
            let (x1, x2) = (x1.min(x2).max(0.0), x1.max(x2).min(1.0));
            let (y1, y2) = (y1.min(y2).max(0.0), y1.max(y2).min(1.0));
            (x1 <= x2 && y1 <= y2).then_some(VideoLine { x1, y1, x2, y2 })
        };
        let mut grid = Vec::new();
        if st.grid && st.loaded && !st.playing {
            let canvas = Rect::new(0.0, 0.0, pw, ph);
            let spacing = grid_spacing(canvas);
            for x in grid_lines(0.0, pw, spacing) {
                grid.extend(line(Point::new(x, 0.0), Point::new(x, ph)));
            }
            for y in grid_lines(0.0, ph, spacing) {
                grid.extend(line(Point::new(0.0, y), Point::new(pw, y)));
            }
        }
        let guides: Vec<VideoLine> = st
            .guides
            .iter()
            .filter_map(|g| match g.axis {
                Axis::Vertical => line(Point::new(g.at, g.from), Point::new(g.at, g.to)),
                Axis::Horizontal => line(Point::new(g.from, g.at), Point::new(g.to, g.at)),
            })
            .collect();
        // The bubble's guides are in output pixels: the preview shows the whole output.
        let (ow, oh) = style::canvas_size(&st.project, None);
        let (ow, oh) = (ow.max(1) as f32, oh.max(1) as f32);
        let guides: Vec<VideoLine> = guides
            .into_iter()
            .chain(st.bubble.guides.iter().map(|g| match g.axis {
                Axis::Vertical => VideoLine {
                    x1: g.at / ow,
                    y1: g.from / oh,
                    x2: g.at / ow,
                    y2: g.to / oh,
                },
                Axis::Horizontal => VideoLine {
                    x1: g.from / ow,
                    y1: g.at / oh,
                    x2: g.to / ow,
                    y2: g.at / oh,
                },
            }))
            .collect();
        w.set_grid_lines(ModelRc::from(grid.as_slice()));
        w.set_guide_lines(ModelRc::from(guides.as_slice()));
    }

    fn toggle_clicks(&self) {
        {
            let mut st = self.state.borrow_mut();
            if st.project.clicks.is_empty() {
                return;
            }
            let before = st.project.clone();
            // Off, or back to the effect chosen in the Cursor tab before.
            st.project.cursor.click_effect = match st.project.cursor.click_effect {
                ClickEffect::None => self.last_click_effect.get(),
                effect => {
                    self.last_click_effect.set(effect);
                    ClickEffect::None
                }
            };
            Self::push_undo(&mut st, before);
        }
        self.sync_timeline();
        self.sync_history();
        self.sync_style();
        self.render_preview();
    }

    fn remove_cut(&self, index: usize) {
        // The restore button goes away under the pointer, so its tooltip can't see it leave.
        self.tips.hide();
        {
            let mut st = self.state.borrow_mut();
            if index >= st.project.cuts.len() {
                return;
            }
            let before = st.project.clone();
            st.project.cuts.remove(index);
            Self::push_undo(&mut st, before);
        }
        self.sync_all();
    }

    // ----- markups -----------------------------------------------------------------------

    fn style(st: &State, width_divisor: f32) -> Style {
        Style {
            stroke: st.color,
            width: (st.project.height as f32 / width_divisor).max(2.0),
            ..Style::default()
        }
    }

    /// Adds a markup that shows for a few seconds from the playhead; returns its id.
    fn add_markup(st: &mut State, shape: Shape, style: Style) -> AnnotationId {
        let id = st.next_id;
        st.next_id += 1;
        let duration = st.project.duration;
        let end = (st.position + MARKUP_SECONDS).min(duration);
        let start = st.position.min((end - 0.5).max(0.0));
        let mut markup = Annotation::new(id, shape, style);
        markup.time = Some(TimeRange { start, end });
        st.project.markups.push(markup);
        st.selected = Some(id);
        id
    }

    fn canvas_pointer(&self, kind: i32, x: f32, y: f32, display_width: f32, free: bool) {
        if self.bubble_pointer(kind, x, y, display_width, free) {
            return;
        }
        let (x, y) = self.view_to_source(x, y);
        let (point, tolerance) = {
            let st = self.state.borrow();
            if !st.loaded {
                return;
            }
            let (w, h) = (st.project.width as f32, st.project.height as f32);
            (
                Point::new(x.clamp(0.0, 1.0) * w, y.clamp(0.0, 1.0) * h),
                // Eight points on screen, in project pixels.
                8.0 * w / display_width.max(1.0),
            )
        };
        // Six points on screen, unless Alt places it freely.
        let snap = (!free).then_some(tolerance * 0.75);
        match kind {
            0 => self.canvas_press(point, tolerance, snap),
            1 => self.canvas_drag(point, snap),
            _ => self.canvas_release(point, tolerance),
        }
    }

    /// Presses, drags and releases that move or resize the webcam bubble; `x` and `y` are
    /// 0..1 of the preview, which shows the whole output. Returns whether it took them.
    fn bubble_pointer(&self, kind: i32, x: f32, y: f32, display_width: f32, free: bool) -> bool {
        let (camera, out, drag) = {
            let st = self.state.borrow();
            if !st.loaded {
                return false;
            }
            let out = style::canvas_size(&st.project, None);
            (st.project.camera, out, st.bubble.drag)
        };
        let p = Point::new(x * out.0 as f32, y * out.1 as f32);
        // Eight points on screen, in output pixels.
        let tolerance = 8.0 * out.0 as f32 / display_width.max(1.0);
        match (kind, drag) {
            (0, _) => {
                let hit = {
                    let st = self.state.borrow();
                    let shown = camera.enabled
                        && st.tool == Tool::Select
                        && st.text_at.is_none()
                        && snaptern_core::video::camera_path(&st.project.source).is_file();
                    shown
                        .then(|| {
                            bubble::press(&camera, out, p, st.bubble.selected, tolerance * 1.4)
                        })
                        .flatten()
                };
                let Some(hit) = hit else {
                    self.state.borrow_mut().bubble.selected = false;
                    return false;
                };
                self.pause();
                self.begin_gesture();
                {
                    let mut st = self.state.borrow_mut();
                    st.selected = None;
                    st.bubble.selected = true;
                    st.bubble.drag = Some(hit);
                }
                self.sync_markups();
            }
            (1, Some(drag)) => {
                let snap = (!free).then_some(tolerance * 0.75);
                let (moved, guides) = bubble::drag(&camera, out, drag, p, snap);
                {
                    let mut st = self.state.borrow_mut();
                    st.project.camera = moved;
                    st.bubble.guides = guides;
                }
                self.window
                    .set_camera(style::camera_model(&self.state.borrow().project));
                self.sync_selection();
                self.render_preview();
            }
            (_, Some(_)) => {
                {
                    let mut st = self.state.borrow_mut();
                    st.bubble.drag = None;
                    st.bubble.guides.clear();
                }
                self.end_gesture();
                self.sync_history();
                self.sync_selection();
            }
            _ => return false,
        }
        true
    }

    fn canvas_press(&self, p: Point, tolerance: f32, snap: Option<f32>) {
        self.pause();
        if self.state.borrow().text_at.is_some() {
            self.cancel_text();
        }
        let tool = self.state.borrow().tool;
        match tool {
            Tool::Select => {
                let hit = {
                    let st = self.state.borrow();
                    let on_handle = st
                        .selected
                        .and_then(|id| st.project.markups.iter().find(|m| m.id == id))
                        .filter(|m| m.is_visible_at(Some(st.position)))
                        .and_then(|m| {
                            m.handles()
                                .iter()
                                .position(|h| h.distance(p) <= tolerance * 1.4)
                                .map(|index| Drag::Handle { id: m.id, index })
                        });
                    on_handle.or_else(|| {
                        st.project
                            .markups
                            .iter()
                            .rev()
                            .find(|m| {
                                m.is_visible_at(Some(st.position)) && m.hit_test(p, tolerance)
                            })
                            .map(|m| Drag::Move {
                                id: m.id,
                                start: p,
                                moved: Point::default(),
                            })
                    })
                };
                // A second press on the same text markup reopens it for editing.
                let now = Instant::now();
                let pressed = match hit {
                    Some(Drag::Move { id, .. }) => Some(id),
                    _ => None,
                };
                let double = {
                    let mut st = self.state.borrow_mut();
                    let double = pressed.is_some_and(|id| {
                        st.last_press
                            .is_some_and(|(last, at)| last == id && now - at <= DOUBLE_CLICK)
                    });
                    st.last_press = if double {
                        None
                    } else {
                        pressed.map(|id| (id, now))
                    };
                    double
                };
                if double && let Some(id) = pressed {
                    self.edit_text(id);
                    return;
                }
                if hit.is_some() {
                    self.begin_gesture();
                }
                let mut st = self.state.borrow_mut();
                st.selected = match hit {
                    Some(Drag::Handle { id, .. } | Drag::Move { id, .. }) => Some(id),
                    _ => None,
                };
                st.drag = hit;
            }
            Tool::Text => {
                // Clicking elsewhere commits what was typed (like the image editor).
                if self.window.get_text_edit_visible() {
                    let typed = self.window.get_text_edit_current();
                    self.commit_text(&typed);
                }
                let (w, h) = {
                    let mut st = self.state.borrow_mut();
                    st.text_at = Some(p);
                    st.editing = None;
                    st.selected = None;
                    (st.project.width as f32, st.project.height as f32)
                };
                self.window.set_text_edit_text("".into());
                self.window
                    .set_text_edit_serial(self.window.get_text_edit_serial() + 1);
                let (x, y) = self.source_to_view(p.x / w, p.y / h);
                self.window.set_text_edit_x(x);
                self.window.set_text_edit_y(y);
                self.window.set_text_edit_visible(true);
            }
            Tool::Counter => {
                {
                    let mut st = self.state.borrow_mut();
                    let before = st.project.clone();
                    let number = model::next_counter(&st.project.markups);
                    let radius = (st.project.height as f32 / 34.0).max(10.0);
                    let style = Self::style(&st, 220.0);
                    Self::add_markup(
                        &mut st,
                        Shape::Counter {
                            center: p,
                            number,
                            radius,
                        },
                        style,
                    );
                    Self::push_undo(&mut st, before);
                }
                self.sync_history();
            }
            Tool::Arrow | Tool::Rect | Tool::Highlight | Tool::Blur => {
                self.begin_gesture();
                let mut st = self.state.borrow_mut();
                let p = match snap.filter(|_| tool != Tool::Highlight) {
                    Some(tol) => {
                        let s = snapper(&st, None).snap_point(p, tol);
                        st.guides = s.guides;
                        p.offset(s.dx, s.dy)
                    }
                    None => p,
                };
                let (shape, style) = match tool {
                    Tool::Arrow => (
                        Shape::Arrow {
                            from: p,
                            to: p,
                            control: None,
                            double_headed: false,
                        },
                        Self::style(&st, 150.0),
                    ),
                    Tool::Rect => (
                        Shape::Rect {
                            rect: Rect::new(p.x, p.y, 0.0, 0.0),
                            corner_radius: st.project.height as f32 / 180.0,
                        },
                        Self::style(&st, 180.0),
                    ),
                    Tool::Highlight => (
                        Shape::Highlighter { points: vec![p] },
                        Self::style(&st, 28.0),
                    ),
                    _ => (
                        Shape::Blur {
                            rect: Rect::new(p.x, p.y, 0.0, 0.0),
                            radius: (st.project.height as f32 / 60.0).max(6.0),
                        },
                        Style::default(),
                    ),
                };
                let id = Self::add_markup(&mut st, shape, style);
                st.drag = Some(Drag::Create { id, origin: p });
            }
        }
        self.sync_markups();
        self.render_preview();
    }

    fn canvas_drag(&self, p: Point, snap: Option<f32>) {
        {
            let mut st = self.state.borrow_mut();
            let Some(drag) = st.drag else { return };
            let (Drag::Create { id, .. } | Drag::Move { id, .. } | Drag::Handle { id, .. }) = drag;
            let Some(markup) = st.project.markups.iter().find(|m| m.id == id) else {
                return;
            };
            let freehand = matches!(markup.shape, Shape::Highlighter { .. });
            let bounds = model::snap_bounds(markup);
            let (p, delta) = match (snap, drag) {
                (Some(tol), Drag::Move { start, moved, .. }) => {
                    let want = Point::new(p.x - start.x, p.y - start.y);
                    let r = bounds.translate(want.x - moved.x, want.y - moved.y);
                    let s = snapper(&st, Some(id)).snap_rect(r, tol);
                    st.guides = s.guides;
                    (p, Some(want.offset(s.dx, s.dy)))
                }
                (None, Drag::Move { start, .. }) => {
                    st.guides.clear();
                    (p, Some(Point::new(p.x - start.x, p.y - start.y)))
                }
                (Some(tol), _) if !freehand => {
                    let s = snapper(&st, Some(id)).snap_point(p, tol);
                    st.guides = s.guides;
                    (p.offset(s.dx, s.dy), None)
                }
                _ => {
                    st.guides.clear();
                    (p, None)
                }
            };
            let Some(markup) = st.project.markups.iter_mut().find(|m| m.id == id) else {
                return;
            };
            match drag {
                Drag::Create { origin, .. } => match &mut markup.shape {
                    Shape::Arrow { to, .. } => *to = p,
                    Shape::Rect { rect, .. } | Shape::Blur { rect, .. } => {
                        *rect = Rect::from_points(origin, p)
                    }
                    Shape::Highlighter { points }
                        if points.last().is_none_or(|last| last.distance(p) >= 2.0) =>
                    {
                        points.push(p)
                    }
                    _ => {}
                },
                Drag::Move { start, moved, .. } => {
                    let total = delta.unwrap_or(moved);
                    markup.translate(total.x - moved.x, total.y - moved.y);
                    st.drag = Some(Drag::Move {
                        id,
                        start,
                        moved: total,
                    });
                }
                Drag::Handle { index, .. } => {
                    let index = markup.move_handle(index, p);
                    st.drag = Some(Drag::Handle { id, index });
                }
            }
        }
        self.sync_selection();
        self.render_preview();
    }

    fn canvas_release(&self, p: Point, tolerance: f32) {
        let created = {
            let mut st = self.state.borrow_mut();
            st.guides.clear();
            let Some(drag) = st.drag.take() else { return };
            match drag {
                // A click without a drag draws nothing.
                Drag::Create { id, origin } if origin.distance(p) < tolerance / 2.0 => {
                    st.project.markups.retain(|m| m.id != id);
                    st.selected = None;
                    st.gesture = None;
                    false
                }
                Drag::Create { .. } => true,
                _ => false,
            }
        };
        self.end_gesture();
        if created {
            self.set_tool(Tool::Select);
        }
        self.sync_markups();
        self.sync_history();
        self.render_preview();
    }

    /// Reopens the text field on an existing text markup.
    fn edit_text(&self, id: AnnotationId) {
        let (origin, text, w, h) = {
            let st = self.state.borrow();
            let Some(Shape::Text { origin, text, .. }) = st
                .project
                .markups
                .iter()
                .find(|m| m.id == id)
                .map(|m| &m.shape)
            else {
                return;
            };
            (
                *origin,
                text.clone(),
                st.project.width as f32,
                st.project.height as f32,
            )
        };
        {
            let mut st = self.state.borrow_mut();
            st.text_at = Some(origin);
            st.editing = Some(id);
            st.selected = Some(id);
            st.drag = None;
        }
        self.window.set_text_edit_text(text.into());
        self.window
            .set_text_edit_serial(self.window.get_text_edit_serial() + 1);
        self.window.set_text_edit_x(origin.x / w);
        self.window.set_text_edit_y(origin.y / h);
        self.window.set_text_edit_visible(true);
        self.sync_markups();
    }

    fn commit_text(&self, text: &str) {
        self.window.set_text_edit_visible(false);
        let text = text.trim();
        {
            let mut st = self.state.borrow_mut();
            let Some(origin) = st.text_at.take() else {
                return;
            };
            if let Some(id) = st.editing.take() {
                let before = st.project.clone();
                if text.is_empty() {
                    st.project.markups.retain(|m| m.id != id);
                    st.selected = None;
                } else if let Some(Shape::Text { text: old, .. }) = st
                    .project
                    .markups
                    .iter_mut()
                    .find(|m| m.id == id)
                    .map(|m| &mut m.shape)
                {
                    *old = text.to_string();
                }
                if before != st.project {
                    Self::push_undo(&mut st, before);
                }
                drop(st);
                self.sync_markups();
                self.sync_history();
                self.render_preview();
                return;
            }
            if text.is_empty() {
                return;
            }
            let before = st.project.clone();
            let background = st.color;
            let style = Style {
                stroke: model::ink_on(background),
                shadow: false,
                ..Style::default()
            };
            let font_size = (st.project.height as f32 / 22.0).max(14.0);
            Self::add_markup(
                &mut st,
                Shape::Text {
                    origin,
                    text: text.to_string(),
                    font_size,
                    bold: true,
                    align: snaptern_core::TextAlign::Left,
                    background: Some(background),
                },
                style,
            );
            Self::push_undo(&mut st, before);
        }
        self.set_tool(Tool::Select);
        self.sync_markups();
        self.sync_history();
        self.render_preview();
    }

    fn cancel_text(&self) {
        let mut st = self.state.borrow_mut();
        st.text_at = None;
        st.editing = None;
        drop(st);
        self.window.set_text_edit_visible(false);
    }

    fn set_tool(&self, tool: Tool) {
        self.state.borrow_mut().tool = tool;
        self.window.set_tool(tool as i32);
    }

    fn select_color(&self, index: usize) {
        let color = COLORS[index.min(COLORS.len() - 1)];
        let changed = {
            let mut st = self.state.borrow_mut();
            st.color = color;
            // Recolor the selected markup, if any.
            let Some(id) = st.selected else { return };
            let before = st.project.clone();
            let Some(markup) = st.project.markups.iter_mut().find(|m| m.id == id) else {
                return;
            };
            match &mut markup.shape {
                Shape::Text { background, .. } => {
                    *background = Some(color);
                    markup.style.stroke = model::ink_on(color);
                }
                Shape::Blur { .. } => {}
                _ => markup.style.stroke = color,
            }
            let changed = before != st.project;
            if changed {
                Self::push_undo(&mut st, before);
            }
            changed
        };
        if changed {
            self.sync_markups();
            self.sync_history();
            self.render_preview();
        }
    }

    fn select_markup(&self, id: AnnotationId) {
        {
            let mut st = self.state.borrow_mut();
            st.selected = Some(id);
            st.bubble.selected = false;
        }
        self.sync_markups();
    }

    fn markup_time(&self, id: AnnotationId, start: f64, end: f64, done: bool) {
        self.begin_gesture();
        {
            let mut st = self.state.borrow_mut();
            let duration = st.project.duration;
            if let Some(markup) = st.project.markups.iter_mut().find(|m| m.id == id) {
                let start = start.clamp(0.0, duration);
                markup.time = Some(TimeRange {
                    start,
                    end: end.clamp(start, duration),
                });
            }
        }
        if done {
            self.end_gesture();
            self.sync_history();
        }
        self.sync_markups();
        self.render_preview();
    }

    fn delete_selected(&self) {
        {
            let mut st = self.state.borrow_mut();
            let Some(id) = st.selected.take() else { return };
            let before = st.project.clone();
            st.project.markups.retain(|m| m.id != id);
            Self::push_undo(&mut st, before);
        }
        self.sync_markups();
        self.sync_history();
        self.render_preview();
    }

    // ----- keyboard ----------------------------------------------------------------------

    fn key(self: &Rc<Self>, text: &str, command: bool, shift: bool) -> bool {
        if self.window.get_shortcuts_open() {
            if text == SharedString::from(Key::Escape).as_str() || text == "?" {
                self.window.set_shortcuts_open(false);
            }
            return true;
        }
        if self.window.get_export_open() {
            if text == SharedString::from(Key::Escape).as_str()
                && self.window.get_export_state() != 1
                && !self.window.get_export_busy()
            {
                self.window.set_export_open(false);
                self.abandon_close();
            }
            return true;
        }
        if self.window.get_music_sheet_open() {
            if text == SharedString::from(Key::Escape).as_str() {
                self.window.set_music_sheet_open(false);
                self.music_sheet_closed();
            }
            return true;
        }
        if let Some(handled) = self
            .caption_key(text)
            .or_else(|| self.music_key(text))
            .or_else(|| self.speed_key(text))
            .or_else(|| self.style_key(text))
        {
            return handled;
        }
        let is = |key: Key| text == SharedString::from(key).as_str();
        let lower = text.to_lowercase();
        if command {
            match lower.as_str() {
                "z" if shift => self.undo(true),
                "z" => self.undo(false),
                "y" => self.undo(true),
                "e" => self.open_export(),
                "'" => self.toggle_grid(),
                "w" => self.close(),
                "q" => self.app.quit(),
                _ => return false,
            }
            return true;
        }
        if is(Key::LeftArrow) || is(Key::RightArrow) {
            let direction = if is(Key::LeftArrow) { -1 } else { 1 };
            self.step(direction, shift);
        } else if is(Key::Delete) || is(Key::Backspace) {
            self.delete_selected();
        } else if is(Key::Escape) {
            // First Escape leaves the tool and selection, the next one clears the I/O marks.
            let idle = {
                let st = self.state.borrow();
                st.selected.is_none()
                    && !st.bubble.selected
                    && st.tool == Tool::Select
                    && st.text_at.is_none()
            };
            if idle {
                let mut st = self.state.borrow_mut();
                st.mark_in = None;
                st.mark_out = None;
                drop(st);
                self.sync_timeline();
            }
            self.cancel_text();
            self.set_tool(Tool::Select);
            {
                let mut st = self.state.borrow_mut();
                st.selected = None;
                st.bubble.selected = false;
            }
            self.sync_markups();
        } else if is(Key::Home) {
            self.jump(false);
        } else if is(Key::End) {
            self.jump(true);
        } else {
            let (playing, speed, rate) = {
                let st = self.state.borrow();
                (st.playing, st.speed, st.rate)
            };
            match lower.as_str() {
                " " => self.toggle_play(),
                "?" => {
                    self.tips.hide();
                    self.window.set_shortcuts_open(true);
                }
                "k" => self.pause(),
                // Pressing L or J again doubles the speed, up to 4×.
                "l" if playing && speed > 0.0 => self.play((speed * 2.0).min(4.0)),
                "l" => self.play(rate),
                "m" => self.toggle_mute(),
                "j" if playing && speed < 0.0 => self.play_reverse((-speed * 2.0).min(4.0)),
                "j" => self.play_reverse(1.0),
                "i" => self.mark(false),
                "o" => self.mark(true),
                "x" => self.cut_selection(),
                "v" => self.set_tool(Tool::Select),
                "a" => self.set_tool(Tool::Arrow),
                "r" => self.set_tool(Tool::Rect),
                "t" => self.set_tool(Tool::Text),
                "h" => self.set_tool(Tool::Highlight),
                "b" => self.set_tool(Tool::Blur),
                "n" => self.set_tool(Tool::Counter),
                _ => return false,
            }
        }
        true
    }

    fn jump(&self, to_end: bool) {
        let target = {
            let st = self.state.borrow();
            if to_end {
                st.project.trim_end
            } else {
                st.project.trim_start
            }
        };
        self.seek(target);
    }

    // ----- export ------------------------------------------------------------------------

    /// Output heights and frame rates worth offering: never larger than the source.
    fn export_choices(&self) -> (Vec<Option<u32>>, Vec<Option<u32>>) {
        let st = self.state.borrow();
        // A styled export is as tall as its canvas (backdrop, aspect), not the recording.
        let tallest = if st.project.is_styled() {
            style::canvas_size(&st.project, None).1
        } else {
            st.project.height
        };
        let heights = std::iter::once(None)
            .chain(
                [2160, 1080, 720]
                    .into_iter()
                    .filter(|h| *h < tallest)
                    .map(Some),
            )
            .collect();
        let rates = std::iter::once(None)
            .chain(
                [60, 30, 15]
                    .into_iter()
                    .filter(|fps| st.info.fps <= 0.0 || f64::from(*fps) < st.info.fps - 0.5)
                    .map(Some),
            )
            .collect();
        (heights, rates)
    }

    fn sync_export_choices(&self) {
        let (heights, rates) = self.export_choices();
        let gif = self.window.get_export_format() == 2;
        let label = |v: &Option<u32>, unit: &str| match v {
            // GIFs default to 15 fps, not the recording's rate.
            None if gif && unit == "fps" => SharedString::from("15 fps"),
            None => SharedString::from("Original"),
            Some(2160) if unit == "p" => "4K".into(),
            Some(n) if unit == "p" => format!("{n}p").into(),
            Some(n) => format!("{n} fps").into(),
        };
        let w = &self.window;
        let items: Vec<SharedString> = heights.iter().map(|h| label(h, "p")).collect();
        w.set_export_resolution_items(ModelRc::from(items.as_slice()));
        let items: Vec<SharedString> = rates.iter().map(|r| label(r, "fps")).collect();
        w.set_export_fps_items(ModelRc::from(items.as_slice()));
        if w.get_export_resolution() as usize >= heights.len() {
            w.set_export_resolution(0);
        }
        if w.get_export_fps() as usize >= rates.len() {
            w.set_export_fps(0);
        }
    }

    fn export_options(&self) -> ExportOptions {
        let (heights, rates) = self.export_choices();
        let st = self.state.borrow();
        let w = &self.window;
        let format = match w.get_export_format() {
            1 => VideoFormat::Webm,
            2 => VideoFormat::Gif,
            _ => VideoFormat::Mp4,
        };
        let pick =
            |choices: &[Option<u32>], i: i32| choices.get(i.max(0) as usize).copied().flatten();
        let height = pick(&heights, w.get_export_resolution());
        let fps = pick(&rates, w.get_export_fps());
        ExportOptions {
            format,
            height,
            fps,
            gif_high_quality: w.get_export_gif_quality() == 0,
            mute: w.get_export_mute() || !(st.info.has_audio || st.project.soundtrack.is_active()),
            subtitles: w.get_export_subtitles() && !st.project.captions.is_empty(),
        }
    }

    fn open_export(&self) {
        if !self.state.borrow().loaded {
            return;
        }
        self.tips.hide();
        self.pause();
        self.sync_export_choices();
        self.window.set_export_notice("".into());
        self.window.set_export_state(0);
        self.window.set_export_open(true);
        self.refresh_export_note();
    }

    /// Rough output size: the source's bitrate scaled to the kept length, pixels and frame rate.
    fn estimated_size(&self, options: &ExportOptions, method: ExportMethod) -> Option<f64> {
        let st = self.state.borrow();
        if options.format == VideoFormat::Gif || st.project.duration <= 0.0 {
            return None;
        }
        let bytes = std::fs::metadata(&st.project.source).ok()?.len() as f64;
        let mut estimate = bytes * st.project.output_duration() / st.project.duration;
        if let ExportMethod::Reencode { .. } = method {
            if let Some(h) = options.height {
                let k = f64::from(h) / f64::from(st.project.height.max(1));
                estimate *= k * k;
            }
            if let Some(fps) = options.fps
                && st.info.fps > 0.0
            {
                estimate *= f64::from(fps) / st.info.fps;
            }
        }
        Some(estimate)
    }

    /// Summary and hint under the export options.
    fn refresh_export_note(&self) {
        let options = self.export_options();
        let st = self.state.borrow();
        let (w, h) = match options.height {
            Some(height) => {
                let width = (f64::from(st.project.width) * f64::from(height)
                    / f64::from(st.project.height.max(1)))
                .round() as u32;
                (width + width % 2, height)
            }
            None => (st.project.width, st.project.height),
        };
        let styled = self.styled_export_summary(&options);
        let (w, h) = styled.as_ref().map_or((w, h), |(size, _)| *size);
        let size = if options.format == VideoFormat::Gif && options.height.is_none() {
            format!("up to {} px wide", snaptern_media::GIF_DEFAULT_MAX_WIDTH)
        } else {
            format!("{w} × {h}")
        };
        let method = snaptern_media::export_method(&st.project, &options, &st.info, None);
        let length = model::format_time(st.project.output_duration());
        drop(st);
        let estimate = self
            .estimated_size(&options, method)
            .map(|bytes| format!(" · about {}", model::format_size(bytes)))
            .unwrap_or_default();
        self.window
            .set_export_summary(format!("{length} · {size}{estimate}").into());
        let note = match (method, options.format) {
            (ExportMethod::StreamCopy, _) => {
                "Lossless and instant: the video is trimmed without re-encoding.".to_string()
            }
            (_, VideoFormat::Gif) => format!(
                "There is no 30-second limit, but long GIFs become large files. \
                 Without a frame rate, GIFs use {} fps.",
                snaptern_media::GIF_DEFAULT_FPS
            ),
            _ => "The video is re-encoded to apply cuts, markups and size changes.".to_string(),
        };
        let note = styled.map_or(note, |(_, note)| note);
        self.window.set_export_note(note.into());
    }

    fn start_export(self: &Rc<Self>) {
        let options = self.export_options();
        let (project, default_dir) = {
            let st = self.state.borrow();
            (
                st.project.clone(),
                self.app.settings.borrow().video_dir.clone(),
            )
        };
        let _ = std::fs::create_dir_all(&default_dir);
        let extension = options.format.extension();
        let stem = project
            .source
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Recording".into());
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Export video")
            .set_directory(existing_ancestor(&default_dir))
            .set_file_name(format!("{stem} edited.{extension}"))
            .add_filter(extension.to_uppercase(), &[extension]);
        // One save dialog at a time: the sheet's buttons wait for this one.
        self.window.set_export_busy(true);
        let weak = Rc::downgrade(self);
        let _ = slint::spawn_local(async move {
            let file = dialog.save_file().await;
            if let Some(editor) = weak.upgrade() {
                editor.window.set_export_busy(false);
            }
            let Some(file) = file else {
                return;
            };
            let mut output = file.path().to_path_buf();
            let has_extension = output
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(extension));
            if !has_extension {
                output.set_extension(extension);
            }
            if let Some(editor) = weak.upgrade() {
                editor.run_export(project, options, output);
            }
        });
    }

    fn run_export(&self, project: VideoProject, options: ExportOptions, output: PathBuf) {
        if output == project.source {
            self.window.set_export_state(3);
            self.window.set_export_message(
                "Choose a different name: the export can't replace the video being edited.".into(),
            );
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.state.borrow_mut().export = Some(ExportJob {
            cancel: cancel.clone(),
            output: output.clone(),
            project: project.clone(),
        });
        self.window.set_export_progress(0.0);
        self.window.set_export_message(display_path(&output).into());
        self.window.set_export_state(1);

        let id = self.id;
        std::thread::spawn(move || {
            let mut last = Instant::now();
            let result = export_blocking(&project, &options, &output, &cancel, |fraction| {
                if last.elapsed() >= Duration::from_millis(60) {
                    last = Instant::now();
                    post(id, move |editor| {
                        editor.window.set_export_progress(fraction);
                    });
                }
            });
            post(id, move |editor| editor.export_finished(result));
        });
    }

    fn export_finished(&self, result: Result<(), MediaError>) {
        let Some(job) = self.state.borrow_mut().export.take() else {
            return;
        };
        let w = &self.window;
        match result {
            Ok(()) => {
                w.set_export_progress(1.0);
                let name = job
                    .output
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                w.set_export_message(name.into());
                w.set_export_detail(
                    job.output
                        .parent()
                        .map(|dir| format!("in {}", display_path(dir)))
                        .unwrap_or_default()
                        .into(),
                );
                w.set_export_state(2);
                self.app.add_recent(job.output.clone());
                crate::home::refresh(&self.app);
                {
                    let mut st = self.state.borrow_mut();
                    st.exported = Some(job.output);
                    st.saved = Some(job.project);
                }
                // "Save…" when closing: exported, so the window may close now.
                if let Some(done) = self.close_pending.take() {
                    done(true);
                }
            }
            Err(error) => {
                let _ = std::fs::remove_file(&job.output);
                if matches!(error, MediaError::Cancelled) || job.cancel.load(Ordering::Relaxed) {
                    // Back to the options, ready to try again.
                    w.set_export_notice("Export cancelled. Nothing was saved.".into());
                    w.set_export_state(0);
                } else {
                    let message = match &error {
                        MediaError::FfmpegMissing => friendly_error(&error).1,
                        other => format!("The video couldn't be exported.\n{other}"),
                    };
                    w.set_export_message(message.into());
                    w.set_export_state(3);
                }
                if let Some(done) = self.close_pending.take() {
                    done(false);
                }
            }
        }
    }

    fn cancel_export(&self) {
        if let Some(job) = &self.state.borrow().export {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    // ----- closing -----------------------------------------------------------------------

    /// Closes the window, asking first when there are unsaved edits.
    fn close(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.confirm_close(Box::new(move |close| {
            if close && let Some(editor) = weak.upgrade() {
                editor.close_now();
            }
        }));
    }

    fn close_now(&self) {
        let _ = self.window.hide();
        self.closed();
    }

    fn is_modified(&self) -> bool {
        self.state.borrow().is_modified()
    }

    /// Asks whether to export unsaved edits (Save… / Don't Save / Cancel) and calls `done`
    /// with true when the window may close. Without unsaved edits it closes right away.
    fn confirm_close(&self, done: crate::app::CloseDecision) {
        if !self.is_modified() {
            done(true);
            return;
        }
        // A newer request (e.g. Quit while the sheet is up) takes over.
        if let Some(previous) = self.close_pending.replace(Some(done)) {
            previous(false);
        }
        self.pause();
        self.tips.hide();
        self.window.set_shortcuts_open(false);
        let name = self.window.get_file_name();
        self.window.set_save_prompt_title(
            format!("Do you want to save the changes you made to \u{201c}{name}\u{201d}?").into(),
        );
        self.window.set_save_prompt_open(true);
        let _ = self.window.show();
        self.window.window().with_winit_window(|w| {
            w.set_minimized(false);
            w.focus_window();
        });
    }

    /// 0 = Save… (export, then close), 1 = Don't Save, 2 = Cancel.
    fn save_prompt_answered(&self, choice: i32) {
        self.window.set_save_prompt_open(false);
        match choice {
            0 => {
                // `close_pending` stays set until the export finishes or is abandoned.
                if self.state.borrow().export.is_some() {
                    self.window.set_export_open(true);
                } else {
                    self.open_export();
                }
            }
            1 => {
                self.discard_edits();
                if let Some(done) = self.close_pending.take() {
                    done(true);
                }
            }
            _ => self.abandon_close(),
        }
    }

    /// The user kept the window (Cancel, or left the export sheet without exporting).
    fn abandon_close(&self) {
        self.window.invoke_focus_keys();
        if let Some(done) = self.close_pending.take() {
            done(false);
        }
    }

    /// Stops background work and frees the window after the current event.
    fn closed(&self) {
        self.tips.hide();
        self.reverse_timer.stop();
        self.stop_audio();
        self.audio.borrow_mut().take();
        self.cancel_export();
        if let Some(decoder) = &self.decoder {
            decoder.stop();
        }
        let id = self.id;
        slint::Timer::single_shot(Duration::ZERO, move || {
            EDITORS.with(|e| e.borrow_mut().retain(|e| e.id != id));
        });
    }
}

/// Exports on the calling (background) thread. Markups are rendered at the source size
/// for whatever time ffmpeg asks for; `cancel` stops the export at the next progress step.
fn export_blocking(
    project: &VideoProject,
    options: &ExportOptions,
    output: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(f32),
) -> Result<(), MediaError> {
    let (width, height) = (project.width, project.height);
    let overlay =
        |t: f64| snaptern_render::render_overlay(&project.markups, width, height, Some(t));
    let mut progress = |fraction: f32| {
        on_progress(fraction);
        !cancel.load(Ordering::Relaxed)
    };
    if project.is_styled() {
        return style::export_styled(project, options, output, &mut progress);
    }
    snaptern_media::export(project, options, &overlay, output, &mut progress)
}

/// Updates rows in place when the model keeps its shape (so a drag in the UI survives),
/// and replaces the model otherwise.
fn update_model<T: Clone + PartialEq + 'static>(
    model: &VecModel<T>,
    rows: Vec<T>,
    same_row: impl Fn(&T, &T) -> bool,
) {
    let unchanged_shape = model.row_count() == rows.len()
        && model
            .iter()
            .zip(&rows)
            .all(|(old, new)| same_row(&old, new));
    if unchanged_shape {
        for (i, row) in rows.into_iter().enumerate() {
            if model.row_data(i).as_ref() != Some(&row) {
                model.set_row_data(i, row);
            }
        }
    } else {
        model.set_vec(rows);
    }
}

fn connect(editor: &Rc<Editor>) {
    let w = &editor.window;
    // Every callback holds a weak reference: the registry owns the editor.
    macro_rules! on {
        ($setter:ident, |$editor:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = Rc::downgrade(editor);
            w.$setter(move |$($arg),*| {
                if let Some($editor) = weak.upgrade() {
                    $body
                }
            });
        }};
    }

    on!(on_tool_selected, |e, tool| {
        e.cancel_text();
        e.set_tool(Tool::from_index(tool))
    });
    on!(on_color_selected, |e, index| e
        .select_color(index.max(0) as usize));
    on!(on_undo, |e| e.undo(false));
    on!(on_redo, |e| e.undo(true));
    on!(on_toggle_play, |e| e.toggle_play());
    on!(on_step, |e, frames| e.step(frames, false));
    on!(on_jump, |e, to_end| e.jump(to_end));
    on!(on_seek, |e, time, done| e.seek_with(f64::from(time), done));
    on!(on_trim, |e, start, end, done| e.trim(
        f64::from(start),
        f64::from(end),
        done
    ));
    on!(on_markup_time, |e, id, start, end, done| e.markup_time(
        id as AnnotationId,
        f64::from(start),
        f64::from(end),
        done
    ));
    on!(on_markup_selected, |e, id| e
        .select_markup(id as AnnotationId));
    on!(on_remove_cut, |e, index| e
        .remove_cut(index.max(0) as usize));
    on!(on_mark, |e, out| e.mark(out));
    on!(on_cut_time, |e, index, start, end, done| e.cut_time(
        index.max(0) as usize,
        f64::from(start),
        f64::from(end),
        done
    ));
    on!(on_cut_selection, |e| e.cut_selection());
    on!(on_canvas_pointer, |e, kind, x, y, display_width, free| e
        .canvas_pointer(kind, x, y, display_width, free));
    on!(on_toggle_grid, |e| e.toggle_grid());
    on!(on_text_committed, |e, text| e.commit_text(&text));
    on!(on_text_cancelled, |e| e.cancel_text());
    on!(on_export_options_changed, |e| e.open_export());
    on!(on_export_start, |e| e.start_export());
    on!(on_export_retry, |e| {
        e.window.set_export_notice("".into());
        e.window.set_export_state(0);
        e.refresh_export_note();
    });
    on!(on_export_copy_error, |e| {
        let message = e.window.get_export_message();
        match crate::clipboard::copy_text(&message) {
            Ok(()) => e.toast("Error copied"),
            Err(error) => log::warn!("copying the error failed: {error}"),
        }
    });
    on!(on_toggle_mute, |e| e.toggle_mute());
    on!(on_cycle_rate, |e| e.cycle_rate());
    on!(on_toggle_clicks, |e| e.toggle_clicks());
    on!(on_deselect, |e| {
        {
            let mut st = e.state.borrow_mut();
            st.selected = None;
            st.bubble.selected = false;
        }
        e.sync_markups();
    });
    on!(on_export_cancel, |e| e.cancel_export());
    on!(on_export_reveal, |e| {
        if let Some(path) = &e.state.borrow().exported {
            reveal_in_folder(path);
        }
    });
    on!(on_export_share, |e| {
        let path = e.state.borrow().exported.clone();
        if let Some(path) = path {
            crate::nearby::share_files(&e.app, vec![path]);
        }
    });
    on!(on_export_copy_path, |e| {
        let path = e.state.borrow().exported.clone();
        if let Some(path) = path {
            match crate::clipboard::copy_text(&path.to_string_lossy()) {
                Ok(()) => e.toast("Path copied"),
                Err(error) => log::warn!("copying the path failed: {error}"),
            }
        }
    });
    on!(on_export_copy_file, |e| {
        let path = e.state.borrow().exported.clone();
        if let Some(path) = path {
            match crate::clipboard::copy_files(&[path]) {
                Ok(()) => e.toast("Video copied: paste it into a chat, mail or folder"),
                Err(error) => log::warn!("copying the video failed: {error}"),
            }
        }
    });
    on!(on_close_requested, |e| e.close());
    on!(on_export_dismissed, |e| e.abandon_close());
    on!(on_save_prompt_answered, |e, choice| e
        .save_prompt_answered(choice));
    style::connect(editor);
    captions::connect(editor);
    soundtrack::connect(editor);
    voice::connect(editor);

    let weak = Rc::downgrade(editor);
    w.on_key(move |text, command, shift| {
        weak.upgrade().is_some_and(|e| e.key(&text, command, shift))
    });

    let weak = Rc::downgrade(editor);
    w.window().on_close_requested(move || {
        let Some(e) = weak.upgrade() else {
            return slint::CloseRequestResponse::HideWindow;
        };
        if e.is_modified() {
            e.close();
            slint::CloseRequestResponse::KeepWindowShown
        } else {
            e.closed();
            slint::CloseRequestResponse::HideWindow
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_are_unsaved_until_exported() {
        let mut st = State::new(PathBuf::from("clip.mp4"));
        st.project.add_cut(1.0, 2.0);
        assert!(
            !st.is_modified(),
            "nothing to lose before the video is loaded"
        );

        st.project = VideoProject::new(PathBuf::from("clip.mp4"), 10.0, 640, 360);
        st.saved = Some(st.project.clone());
        assert!(!st.is_modified());
        st.project.set_trim(1.0, 9.0);
        assert!(st.is_modified());
        // Undoing back to the loaded project leaves nothing to save.
        st.project.set_trim(0.0, 10.0);
        assert!(!st.is_modified());
        st.project.add_cut(3.0, 4.0);
        assert!(st.is_modified());
        st.saved = Some(st.project.clone());
        st.project.markups.push(Annotation::new(
            1,
            Shape::Counter {
                center: Point::new(20.0, 20.0),
                number: 1,
                radius: 12.0,
            },
            Style::default(),
        ));
        assert!(st.is_modified());
        // A finished export counts as saved.
        st.saved = Some(st.project.clone());
        assert!(!st.is_modified());
    }

    #[test]
    fn hovering_a_toolbar_button_reports_it_for_the_shared_tooltip() {
        let _ = crate::shots::install_platform();
        let w = VideoWindow::new().unwrap();
        w.set_loading(false);
        let colors: Vec<slint::Color> = COLORS.iter().copied().map(to_slint_color).collect();
        w.set_colors(ModelRc::from(colors.as_slice()));
        // Same toolbar as the demo (with the clicks button), so the demo coordinates match.
        w.set_has_clicks(true);
        // Lay the window out at its demo size, then hover it like a user would.
        assert!(crate::shots::render_window(w.window(), 1200, 760).is_some());
        w.show().unwrap();
        let events = Rc::new(RefCell::new(Vec::new()));
        w.on_tip_hover({
            let events = events.clone();
            move |key, on, x, y, width, height| {
                events
                    .borrow_mut()
                    .push((key.to_string(), on, x, y, width, height));
            }
        });
        let (px, py) = demo::TOOL_ARROW;
        w.window()
            .dispatch_event(slint::platform::WindowEvent::PointerMoved {
                position: slint::LogicalPosition::new(px, py),
            });
        // `changed` handlers run on the next update.
        slint::platform::update_timers_and_animations();
        w.window()
            .dispatch_event(slint::platform::WindowEvent::PointerMoved {
                position: slint::LogicalPosition::new(600.0, 300.0),
            });
        slint::platform::update_timers_and_animations();
        let events = events.borrow();
        assert_eq!(events.len(), 2, "{events:?}");
        let (key, on, x, y, width, height) = events[0].clone();
        assert_eq!((key.as_str(), on), ("tool:1", true));
        assert!(x <= px && px <= x + width && y <= py && py <= y + height);
        assert_eq!((events[1].0.as_str(), events[1].1), ("tool:1", false));
    }

    #[test]
    fn markups_snap_to_the_frame_and_to_markups_showing_now() {
        let mut st = State::new(PathBuf::from("clip.mp4"));
        st.project.width = 1920;
        st.project.height = 1080;
        let rect = |x, y| Shape::Rect {
            rect: Rect::new(x, y, 200.0, 100.0),
            corner_radius: 0.0,
        };
        let mut showing = Annotation::new(1, rect(100.0, 100.0), Style::default());
        showing.time = Some(TimeRange {
            start: 0.0,
            end: 5.0,
        });
        let mut later = Annotation::new(2, rect(600.0, 600.0), Style::default());
        later.time = Some(TimeRange {
            start: 8.0,
            end: 9.0,
        });
        st.project.markups = vec![showing, later];
        st.position = 2.0;
        let snapper = snapper(&st, None);
        // Onto the frame's centre line.
        assert_eq!(
            snapper
                .snap_rect(Rect::new(855.0, 400.0, 200.0, 50.0), 8.0)
                .dx,
            5.0
        );
        // Onto the left edge of the markup showing now, not the one shown later.
        assert_eq!(snapper.snap_point(Point::new(104.0, 900.0), 8.0).dx, -4.0);
        assert_eq!(snapper.snap_point(Point::new(604.0, 900.0), 8.0).dx, 0.0);
    }

    #[test]
    fn models_are_updated_in_place_when_rows_match() {
        let model = VecModel::from(vec![1, 2, 3]);
        update_model(&model, vec![1, 5, 3], |_, _| true);
        assert_eq!(model.iter().collect::<Vec<_>>(), [1, 5, 3]);
        update_model(&model, vec![7], |a, b| a == b);
        assert_eq!(model.iter().collect::<Vec<_>>(), [7]);
    }

    /// Trim + cut + a timed markup, exported for real and probed again.
    #[test]
    fn export_applies_trim_cut_and_markups() {
        let dir = tempfile::tempdir().unwrap();
        let Some(clip) = decoder::tests::sample_clip(dir.path()) else {
            eprintln!("skipped: ffmpeg not found");
            return;
        };
        let info = snaptern_media::probe(&clip).unwrap();
        let mut project = VideoProject::new(clip, info.duration, info.width, info.height);
        project.set_trim(0.2, 1.8);
        project.add_cut(0.8, 1.2);
        let mut markup = Annotation::new(
            1,
            Shape::Rect {
                rect: Rect::new(20.0, 20.0, 120.0, 60.0),
                corner_radius: 4.0,
            },
            Style {
                width: 12.0,
                shadow: false,
                ..Style::default()
            },
        );
        markup.time = Some(TimeRange {
            start: 0.3,
            end: 0.7,
        });
        project.markups.push(markup);

        let output = dir.path().join("out.mp4");
        let mut steps = 0;
        export_blocking(
            &project,
            &ExportOptions::default(),
            &output,
            &AtomicBool::new(false),
            |fraction| {
                assert!((0.0..=1.0).contains(&fraction));
                steps += 1;
            },
        )
        .unwrap();
        assert!(steps > 0);
        let exported = snaptern_media::probe(&output).unwrap();
        assert!(
            (exported.duration - 1.2).abs() < 0.15,
            "{}",
            exported.duration
        );
        assert_eq!((exported.width, exported.height), (info.width, info.height));

        // The markup is burned in while it is visible, and gone afterwards.
        let during = snaptern_media::extract_frame(&output, 0.3, 320).unwrap();
        let after = snaptern_media::extract_frame(&output, 1.0, 320).unwrap();
        // (20, 50) is in the middle of the rectangle's left edge.
        let reddish = |img: &RgbaImage| {
            let p = img.get_pixel(20, 50).0;
            i32::from(p[0]) > i32::from(p[1]) + 80 && i32::from(p[0]) > i32::from(p[2]) + 80
        };
        assert!(reddish(&during), "{:?}", during.get_pixel(20, 50));
        assert!(!reddish(&after), "{:?}", after.get_pixel(20, 50));
    }

    #[test]
    fn cancelled_exports_stop() {
        let dir = tempfile::tempdir().unwrap();
        let Some(clip) = decoder::tests::sample_clip(dir.path()) else {
            eprintln!("skipped: ffmpeg not found");
            return;
        };
        let info = snaptern_media::probe(&clip).unwrap();
        let mut project = VideoProject::new(clip, info.duration, info.width, info.height);
        project.add_cut(0.5, 1.0);
        let result = export_blocking(
            &project,
            &ExportOptions::default(),
            &dir.path().join("out.mp4"),
            &AtomicBool::new(true),
            |_| {},
        );
        assert!(matches!(result, Err(MediaError::Cancelled)), "{result:?}");
    }

    #[test]
    fn missing_ffmpeg_is_explained() {
        let (title, message) = friendly_error(&MediaError::FfmpegMissing);
        assert_eq!(title, "FFmpeg is missing");
        assert!(message.contains("PATH"));
    }
}
