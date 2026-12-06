//! Captions of the video editor: offline speech recognition (Parakeet, or Whisper as the
//! English fallback), subtitle layout rules, step notes for the parts nobody narrates, the
//! captions lane under the timeline, subtitle files and YouTube chapters.
//!
//! Speech captions are laid out from the project's transcript with the chosen rules
//! (`snaptern_core::subtitles`), so changing the rules or fixing a misheard name re-lays
//! them out without transcribing again. Notes and sound captions are kept as they are.

use super::Editor;
use super::style::ZoomDrag;
use crate::{VideoCaptionRow, VideoCaptionsModel, VideoSpan, VideoZoomRow};
use slint::ModelRc;
use snaptern_core::subtitles::{self, StepEvent, SubtitlePreset};
use snaptern_core::video::{Caption, CaptionKind, NotePlacement, VideoProject};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Quiet stretches at least this long are shaded in the lane and get suggested notes.
pub const MIN_GAP: f64 = 2.0;
/// Length of a note added by hand.
const NOTE_SECONDS: f64 = 3.0;
const MIN_SECONDS: f64 = 0.4;
/// Find & replace pairs kept for future transcripts.
const GLOSSARY_LIMIT: usize = 50;

/// Caption state of one editor window that isn't part of the project.
#[derive(Default)]
pub struct CaptionUi {
    /// Progress text while transcribing.
    busy: Option<String>,
    cancel: Option<Arc<AtomicBool>>,
    /// Progress text while the speech model downloads.
    download: Option<String>,
    download_cancel: Option<Arc<AtomicBool>>,
    /// Progress text while step notes are suggested.
    suggest: Option<String>,
    selected: Option<usize>,
    /// The captions the list was last built from (it is rebuilt only when they change, so
    /// typing in a line isn't interrupted).
    shown: Option<(Vec<Caption>, Option<usize>)>,
}

/// English name of an ISO 639-1 language code.
pub fn language_name(code: &str) -> &'static str {
    match code.get(..2).unwrap_or(code) {
        "en" => "English",
        "sk" => "Slovak",
        "cs" => "Czech",
        "de" => "German",
        "fr" => "French",
        "es" => "Spanish",
        "it" => "Italian",
        "pl" => "Polish",
        "pt" => "Portuguese",
        "nl" => "Dutch",
        "hu" => "Hungarian",
        "ro" => "Romanian",
        "hr" => "Croatian",
        "uk" => "Ukrainian",
        "ru" => "Russian",
        "bg" => "Bulgarian",
        "sl" => "Slovenian",
        "da" => "Danish",
        "sv" => "Swedish",
        "fi" => "Finnish",
        "et" => "Estonian",
        "lv" => "Latvian",
        "lt" => "Lithuanian",
        "el" => "Greek",
        "mt" => "Maltese",
        _ => "",
    }
}

/// Lane rows; ids are index + 1, step notes use the lane's accent colour.
pub fn caption_rows(project: &VideoProject, selected: Option<usize>) -> Vec<VideoZoomRow> {
    project
        .captions
        .iter()
        .enumerate()
        .map(|(i, c)| VideoZoomRow {
            id: i as i32 + 1,
            start: c.start as f32,
            end: c.end as f32,
            label: c.text.lines().next().unwrap_or_default().into(),
            selected: selected == Some(i),
            disabled: false,
            alt: c.kind == CaptionKind::Note,
        })
        .collect()
}

/// Quiet stretches of the kept video (source seconds), once it is known where speech is.
pub fn silent_spans(project: &VideoProject) -> Vec<VideoSpan> {
    if !subtitles::knows_speech(project) {
        return Vec::new();
    }
    subtitles::silent_gaps(project, MIN_GAP)
        .into_iter()
        .map(|(start, end)| VideoSpan {
            start: start as f32,
            end: end as f32,
        })
        .collect()
}

fn list_rows(project: &VideoProject, selected: Option<usize>) -> Vec<VideoCaptionRow> {
    project
        .captions
        .iter()
        .enumerate()
        .map(|(i, c)| VideoCaptionRow {
            time: format!(
                "{} – {}",
                super::model::format_time(c.start),
                super::model::format_time(c.end)
            )
            .into(),
            text: c.text.replace('\n', " / ").into(),
            kind: match c.kind {
                CaptionKind::Speech => 0,
                CaptionKind::Note => 1,
                CaptionKind::Sound => 2,
            },
            selected: selected == Some(i),
        })
        .collect()
}

/// What the installed speech recognition is, for the Captions section.
fn engine_text() -> String {
    match snaptern_ml::speech_engine() {
        Some(snaptern_ml::SpeechEngine::Parakeet) => {
            "Offline speech recognition: Parakeet, 25 European languages".into()
        }
        Some(snaptern_ml::SpeechEngine::Whisper) => {
            "Offline speech recognition: Whisper, English only".into()
        }
        None => String::new(),
    }
}

fn model_size() -> u64 {
    snaptern_ml::PARAKEET_FILES.iter().map(|f| f.size).sum()
}

fn megabytes(bytes: u64) -> String {
    format!("{} MB", (bytes as f64 / 1e6).round())
}

pub struct CaptionStatus<'a> {
    pub has_audio: bool,
    pub ui: &'a CaptionUi,
}

pub fn captions_model(project: &VideoProject, status: &CaptionStatus) -> VideoCaptionsModel {
    let engine = snaptern_ml::speech_engine();
    let parakeet = engine == Some(snaptern_ml::SpeechEngine::Parakeet);
    let ui = status.ui;
    let note = if !status.has_audio {
        "This video has no sound to turn into captions. Step notes still work.".to_string()
    } else if engine.is_none() {
        format!(
            "Captions are made on this computer by a speech model that understands 25 European \
             languages, including English, Slovak, Czech and German: NVIDIA's Parakeet \
             (CC BY 4.0), downloaded once ({}) from Hugging Face.",
            megabytes(model_size())
        )
    } else if !parakeet {
        "For languages other than English, download the multilingual speech model.".to_string()
    } else {
        String::new()
    };
    let count = |kind: CaptionKind| project.captions.iter().filter(|c| c.kind == kind).count();
    VideoCaptionsModel {
        engine: engine_text().into(),
        can_generate: status.has_audio && engine.is_some(),
        note: note.into(),
        can_download: status.has_audio && !parakeet,
        download_size: megabytes(model_size()).into(),
        download_busy: ui.download.clone().unwrap_or_default().into(),
        busy: ui.busy.clone().unwrap_or_default().into(),
        count: project.captions.len() as i32,
        speech_count: count(CaptionKind::Speech) as i32,
        note_count: count(CaptionKind::Note) as i32,
        on: project.caption_style.enabled,
        size: project.caption_style.size,
        preset: match project.caption_style.preset {
            SubtitlePreset::Standard => 0,
            SubtitlePreset::Bbc => 1,
            SubtitlePreset::Short => 2,
        },
        notes_top: project.caption_style.notes == NotePlacement::Top,
        music_cues: project.caption_style.music_cues,
        has_music: !project.soundtrack.music.is_empty(),
        has_transcript: !project.transcript.is_empty(),
        language: project
            .language
            .as_deref()
            .map(language_name)
            .unwrap_or_default()
            .into(),
        can_suggest: !project.clicks.is_empty() || !project.keys.is_empty(),
        suggest_busy: ui.suggest.clone().unwrap_or_default().into(),
        chapters: subtitles::chapters(project, "Intro").is_some(),
    }
}

fn lane_hint(project: &VideoProject) -> String {
    if subtitles::knows_speech(project) {
        "Click a shaded quiet stretch to add a step note there".into()
    } else {
        "Click here to add a step note at that moment".into()
    }
}

/// Adds a step note at `at` (shortened before the next note or the end); returns its index.
pub fn add_note(project: &mut VideoProject, at: f64, text: &str) -> Option<usize> {
    let at = at.clamp(0.0, project.duration);
    let notes = project
        .captions
        .iter()
        .filter(|c| c.kind == CaptionKind::Note);
    if notes.clone().any(|c| at >= c.start && at < c.end) {
        return None;
    }
    let next = notes
        .filter(|c| c.start > at)
        .map(|c| c.start)
        .fold(project.duration, f64::min);
    let end = (at + NOTE_SECONDS).min(next);
    if end - at < MIN_SECONDS {
        return None;
    }
    project.captions.push(Caption::note(at, end, text));
    subtitles::sort_captions(&mut project.captions);
    project
        .captions
        .iter()
        .position(|c| c.kind == CaptionKind::Note && c.start == at)
}

/// Moves or resizes caption `index`, keeping it inside the video, at least `MIN_SECONDS`
/// long and clear of its neighbours of the same kind. Returns whether it changed.
pub fn set_caption_time(
    project: &mut VideoProject,
    index: usize,
    drag: ZoomDrag,
    start: f64,
    end: f64,
) -> bool {
    let Some(c) = project.captions.get(index).cloned() else {
        return false;
    };
    let same = |o: &&Caption| o.kind == c.kind && !std::ptr::eq(*o, &project.captions[index]);
    let lo = project
        .captions
        .iter()
        .filter(same)
        .filter(|o| o.end <= c.start + 1e-9)
        .map(|o| o.end)
        .fold(0.0, f64::max);
    let hi = project
        .captions
        .iter()
        .filter(same)
        .filter(|o| o.start >= c.end - 1e-9)
        .map(|o| o.start)
        .fold(project.duration, f64::min);
    let (a, b) = match drag {
        ZoomDrag::Move => {
            let length = (c.end - c.start).min(hi - lo);
            let a = start.min(hi - length).max(lo);
            (a, a + length)
        }
        ZoomDrag::Start => (start.min(c.end - MIN_SECONDS).max(lo), c.end),
        ZoomDrag::End => (c.start, end.max(c.start + MIN_SECONDS).min(hi)),
    };
    if (a - c.start).abs() < 1e-9 && (b - c.end).abs() < 1e-9 {
        return false;
    }
    project.captions[index].start = a;
    project.captions[index].end = b;
    true
}

/// The text line nearest to a click (inside the line, or within `reach` pixels of it).
fn label_near(lines: &[snaptern_ml::TextLine], x: f32, y: f32, reach: f32) -> Option<String> {
    lines
        .iter()
        .filter(|l| l.confidence >= 0.5)
        .map(|l| {
            let b = l.bbox;
            let dx = (b.x - x).max(x - (b.x + b.width)).max(0.0);
            let dy = (b.y - y).max(y - (b.y + b.height)).max(0.0);
            (dx.hypot(dy), l)
        })
        .filter(|(d, _)| *d <= reach)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .and_then(|(_, l)| subtitles::clean_label(&l.text))
}

/// What the screen says next to a click at source time `t`, read with OCR from the frame.
fn click_label(
    source: &std::path::Path,
    t: f64,
    x: f32,
    y: f32,
    size: (u32, u32),
) -> Option<String> {
    let frame = snaptern_media::extract_frame(source, t, size.0).ok()?;
    let scale = frame.width() as f32 / size.0.max(1) as f32;
    let (cx, cy) = (x * scale, y * scale);
    let (w, h) = (
        (480.0 * scale).min(frame.width() as f32),
        (160.0 * scale).min(frame.height() as f32),
    );
    let left = (cx - w / 2.0).clamp(0.0, frame.width() as f32 - w);
    let top = (cy - h / 2.0).clamp(0.0, frame.height() as f32 - h);
    let crop =
        image::imageops::crop_imm(&frame, left as u32, top as u32, w as u32, h as u32).to_image();
    let lines = snaptern_ml::recognize_text(&crop).ok()?;
    label_near(&lines, cx - left, cy - top, 60.0 * scale)
}

impl Editor {
    /// Pushes the captions lane, list and Captions section to the window.
    pub(super) fn sync_captions(&self) {
        let st = self.state.borrow();
        let mut ui = self.captions.borrow_mut();
        let selected = ui.selected.filter(|&i| i < st.project.captions.len());
        ui.selected = selected;
        let w = &self.window;
        let rows = caption_rows(&st.project, selected);
        super::update_model(&self.caption_rows, rows, |a, b| a.id == b.id);
        w.set_silent_gaps(ModelRc::from(silent_spans(&st.project).as_slice()));
        w.set_caption_lane_hint(lane_hint(&st.project).into());
        let shown = Some((st.project.captions.clone(), selected));
        if ui.shown != shown {
            w.set_captions(ModelRc::from(list_rows(&st.project, selected).as_slice()));
            ui.shown = shown;
        }
        w.set_captions_model(captions_model(
            &st.project,
            &CaptionStatus {
                has_audio: st.info.has_audio,
                ui: &ui,
            },
        ));
        let overlays = w.get_inspector_open() && w.get_inspector_tab() == 3;
        w.set_captions_lane(st.loaded && (overlays || !st.project.captions.is_empty()));
        w.set_export_has_captions(!st.project.captions.is_empty());
    }

    /// One undoable caption edit; refreshes the lane, list and preview.
    pub(super) fn caption_edit(&self, edit: impl FnOnce(&mut VideoProject) -> bool) {
        {
            let mut st = self.state.borrow_mut();
            if !st.loaded {
                return;
            }
            let before = st.project.clone();
            if !edit(&mut st.project) {
                return;
            }
            Editor::push_undo(&mut st, before);
        }
        self.sync_history();
        self.sync_captions();
        self.sync_style();
        self.render_preview();
    }

    pub(super) fn captions_edit(&self, key: &str, value: f32) {
        self.caption_edit(|p| {
            let style = &mut p.caption_style;
            match key {
                "on" => style.enabled = value > 0.5,
                "size" => style.size = value.clamp(0.5, 2.0),
                "preset" => {
                    style.preset = SubtitlePreset::ALL
                        .get(value.max(0.0) as usize)
                        .copied()
                        .unwrap_or_default();
                    subtitles::relayout_speech(p);
                }
                "notes-top" => {
                    style.notes = if value > 0.5 {
                        NotePlacement::Top
                    } else {
                        NotePlacement::Bottom
                    }
                }
                "music-cues" => {
                    style.music_cues = value > 0.5;
                    subtitles::refresh_music_cues(p);
                }
                _ => return false,
            }
            true
        });
    }

    pub(super) fn caption_text(&self, index: usize, text: &str) {
        let text = text.replace(" / ", "\n");
        self.caption_edit(|p| {
            let rules = subtitles::project_rules(p);
            let Some(c) = p.captions.get(index).cloned() else {
                return false;
            };
            let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if flat.is_empty() {
                p.captions.remove(index);
                return true;
            }
            let new = match c.kind {
                CaptionKind::Speech => {
                    subtitles::edit_transcript(p, c.start, c.end, &flat);
                    subtitles::wrap_text(&flat, &rules)
                }
                _ => text
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .take(2)
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
            if new == c.text {
                return false;
            }
            p.captions[index].text = new;
            true
        });
    }

    pub(super) fn caption_select(&self, index: usize) {
        let start = {
            let st = self.state.borrow();
            st.project.captions.get(index).map(|c| c.start)
        };
        let Some(start) = start else { return };
        self.captions.borrow_mut().selected = Some(index);
        self.pause();
        self.seek(start);
        self.sync_captions();
    }

    pub(super) fn caption_lane_selected(&self, id: i32) {
        let Ok(index) = usize::try_from(id - 1) else {
            return;
        };
        self.captions.borrow_mut().selected = Some(index);
        if self.window.get_inspector_tab() != 3 {
            self.window.set_inspector_tab(3);
            self.sync_style();
        }
        self.sync_captions();
    }

    pub(super) fn caption_delete(&self, index: usize) {
        self.caption_edit(|p| {
            if index >= p.captions.len() {
                return false;
            }
            p.captions.remove(index);
            true
        });
        self.captions.borrow_mut().selected = None;
        self.sync_captions();
    }

    /// Lane click: a note there, ready to be typed in the Overlays tab.
    pub(super) fn caption_add(&self, time: f64) {
        self.pause();
        let mut added = None;
        self.caption_edit(|p| {
            added = add_note(p, time, "New step");
            added.is_some()
        });
        match added {
            Some(i) => {
                self.captions.borrow_mut().selected = Some(i);
                self.window.set_inspector_open(true);
                self.window.set_inspector_tab(3);
                self.sync_style();
                self.sync_captions();
                self.toast("Type the note in the Overlays tab");
            }
            None => self.toast("There is already a note here"),
        }
    }

    /// "Add Note": a note at the playhead.
    pub(super) fn add_note_here(&self) {
        let position = self.state.borrow().position;
        self.caption_add(position);
    }

    pub(super) fn caption_time(&self, id: i32, start: f64, end: f64, mode: i32, done: bool) {
        let Ok(index) = usize::try_from(id - 1) else {
            return;
        };
        self.pause();
        self.begin_gesture();
        {
            let mut st = self.state.borrow_mut();
            set_caption_time(
                &mut st.project,
                index,
                ZoomDrag::from_index(mode),
                start,
                end,
            );
        }
        self.captions.borrow_mut().selected = Some(index);
        if done {
            self.end_gesture();
            self.sync_history();
            self.render_preview();
        }
        self.sync_captions();
    }

    pub(super) fn captions_selected(&self) -> bool {
        self.captions.borrow().selected.is_some()
    }

    /// Delete / Backspace on a selected caption; `None` when none is selected.
    pub(super) fn caption_key(&self, text: &str) -> Option<bool> {
        use slint::platform::Key;
        let is = |key: Key| text == slint::SharedString::from(key).as_str();
        let index = self.captions.borrow().selected?;
        if self.state.borrow().selected.is_some() {
            return None;
        }
        if is(Key::Delete) || is(Key::Backspace) {
            self.caption_delete(index);
            Some(true)
        } else if is(Key::Escape) {
            self.captions.borrow_mut().selected = None;
            self.sync_captions();
            None
        } else {
            None
        }
    }

    /// Transcribes the video's sound on a background thread: voice detection, then speech
    /// recognition of the speech it found; lays the words out as captions with the
    /// project's rules, after the remembered find & replace pairs.
    pub(super) fn generate_captions(self: &Rc<Self>) {
        if self.captions.borrow().busy.is_some() {
            return;
        }
        let (source, track, duration) = {
            let st = self.state.borrow();
            (
                st.project.source.clone(),
                st.info.voice_track(),
                st.project.duration,
            )
        };
        let glossary = self.app.settings.borrow().video_prefs.glossary.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut ui = self.captions.borrow_mut();
            ui.busy = Some("Reading the sound…".into());
            ui.cancel = Some(Arc::clone(&cancel));
        }
        self.sync_captions();
        let id = self.id;
        std::thread::spawn(move || {
            let result = (|| -> Result<snaptern_ml::Transcript, String> {
                let rate = snaptern_ml::SPEECH_SAMPLE_RATE;
                let mut reader =
                    snaptern_media::AudioReader::open_track(&source, track, 0.0, None, rate, 1)
                        .map_err(|e| e.to_string())?;
                let mut failed = None;
                let mut last = Instant::now();
                let mut transcript = snaptern_ml::transcribe_speech(
                    |buf| match reader.read(buf) {
                        Ok(n) => n,
                        Err(e) => {
                            failed = Some(e.to_string());
                            0
                        }
                    },
                    duration,
                    |done| {
                        if last.elapsed() >= Duration::from_millis(150) {
                            last = Instant::now();
                            let text = format!("Listening… {}%", (done * 100.0).round());
                            super::post(id, move |e| {
                                if e.captions.borrow().busy.is_some() {
                                    e.captions.borrow_mut().busy = Some(text);
                                    e.sync_captions();
                                }
                            });
                        }
                        !cancel.load(Ordering::Relaxed)
                    },
                )
                .map_err(|e| e.to_string())?;
                if let Some(e) = failed {
                    return Err(e);
                }
                snaptern_ml::release_models();
                subtitles::apply_glossary(&mut transcript.words, &glossary);
                Ok(transcript)
            })();
            let cancelled = cancel.load(Ordering::Relaxed);
            super::post(id, move |e| e.captions_transcribed(result, cancelled));
        });
    }

    fn captions_transcribed(
        &self,
        result: Result<snaptern_ml::Transcript, String>,
        cancelled: bool,
    ) {
        {
            let mut ui = self.captions.borrow_mut();
            ui.busy = None;
            ui.cancel = None;
        }
        if cancelled {
            self.toast("Captions cancelled");
            self.sync_captions();
            return;
        }
        match result {
            Ok(t) if t.words.is_empty() => {
                self.caption_edit(|p| {
                    p.speech = Some(t.speech.clone());
                    true
                });
                self.toast("No speech was found");
            }
            Ok(t) => {
                let language = t.language.clone();
                let mut count = 0;
                self.caption_edit(|p| {
                    p.transcript = t.words;
                    p.speech = Some(t.speech);
                    p.language = t.language;
                    p.caption_style.enabled = true;
                    subtitles::relayout_speech(p);
                    subtitles::refresh_music_cues(p);
                    count = p
                        .captions
                        .iter()
                        .filter(|c| c.kind == CaptionKind::Speech)
                        .count();
                    true
                });
                self.sync_sound();
                let name = language.as_deref().map(language_name).unwrap_or_default();
                self.toast(&match name {
                    "" => format!("{count} captions"),
                    name => format!("{count} captions in {name}"),
                });
            }
            Err(e) => self.toast(&format!("Captions failed: {e}")),
        }
        self.sync_captions();
    }

    pub(super) fn cancel_captions(&self) {
        if let Some(cancel) = &self.captions.borrow().cancel {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Downloads the multilingual speech model into the data folder (pinned files, each
    /// checked against its SHA-256), on a background thread.
    pub(super) fn download_speech_model(&self) {
        if self.captions.borrow().download.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut ui = self.captions.borrow_mut();
            ui.download = Some("Connecting to Hugging Face…".into());
            ui.download_cancel = Some(Arc::clone(&cancel));
        }
        self.sync_captions();
        let id = self.id;
        std::thread::spawn(move || {
            let dir = snaptern_ml::parakeet_install_dir();
            let total = model_size();
            let mut before = 0u64;
            let mut last = Instant::now();
            let mut result = std::fs::create_dir_all(&dir).map_err(|e| e.to_string());
            for file in snaptern_ml::PARAKEET_FILES.iter() {
                if result.is_err() {
                    break;
                }
                let dest = dir.join(file.name);
                let have = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
                if have != file.size {
                    let expect = super::online::Expect {
                        size: file.size,
                        limit: file.size,
                        sha256: Some(file.sha256),
                    };
                    result = super::online::download(
                        file.url,
                        &dest,
                        super::online::MODEL_HOSTS,
                        &expect,
                        &cancel,
                        &mut |done, _| {
                            if last.elapsed() >= Duration::from_millis(200) {
                                last = Instant::now();
                                let text = format!(
                                    "Downloading the speech model… {}%",
                                    ((before + done) as f64 / total.max(1) as f64 * 100.0).floor()
                                );
                                super::post(id, move |e| {
                                    if e.captions.borrow().download.is_some() {
                                        e.captions.borrow_mut().download = Some(text);
                                        e.sync_captions();
                                    }
                                });
                            }
                        },
                    )
                    .map_err(|e| e.to_string());
                }
                before += file.size;
            }
            let cancelled = cancel.load(Ordering::Relaxed);
            super::post(id, move |e| {
                {
                    let mut ui = e.captions.borrow_mut();
                    ui.download = None;
                    ui.download_cancel = None;
                }
                match result {
                    _ if cancelled => e.toast("Download cancelled"),
                    Ok(()) => e.toast("The speech model is ready"),
                    Err(err) => e.toast(&format!("The download failed: {err}")),
                }
                e.sync_captions();
            });
        });
    }

    pub(super) fn cancel_download(&self) {
        if let Some(cancel) = &self.captions.borrow().download_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Step notes for the quiet stretches: "Click “Label”" for each click (the label read
    /// from the screen next to it) and "Press Ctrl+S" for each shortcut.
    pub(super) fn suggest_notes(&self) {
        if self.captions.borrow().suggest.is_some() {
            return;
        }
        let (project, size) = {
            let st = self.state.borrow();
            (st.project.clone(), (st.project.width, st.project.height))
        };
        let slots = subtitles::step_slots(&project, MIN_GAP);
        if slots.is_empty() {
            self.toast(if subtitles::knows_speech(&project) {
                "No clicks or shortcuts happen where nobody speaks"
            } else {
                "No clicks or shortcuts were recorded"
            });
            return;
        }
        self.captions.borrow_mut().suggest = Some("Reading the screen…".into());
        self.sync_captions();
        let id = self.id;
        let ocr = snaptern_ml::ocr_available();
        std::thread::spawn(move || {
            let language = project.language.clone();
            let total = slots.len();
            let mut notes = Vec::new();
            for (k, slot) in slots.into_iter().enumerate() {
                let label = match slot.event {
                    StepEvent::Click { x, y } if ocr => {
                        click_label(&project.source, slot.at, x, y, size)
                    }
                    _ => None,
                };
                if let Some(text) =
                    subtitles::step_text(&slot.event, label.as_deref(), language.as_deref())
                {
                    notes.push(Caption::note(slot.start, slot.end, text));
                }
                let text = format!("Reading the screen… {}/{total}", k + 1);
                super::post(id, move |e| {
                    e.captions.borrow_mut().suggest = Some(text);
                    e.sync_captions();
                });
            }
            snaptern_ml::release_models();
            super::post(id, move |e| {
                e.captions.borrow_mut().suggest = None;
                let mut added = 0;
                e.caption_edit(|p| {
                    for note in notes {
                        let taken = p.captions.iter().any(|c| {
                            c.kind == CaptionKind::Note && c.start < note.end && note.start < c.end
                        });
                        if !taken {
                            p.captions.push(note);
                            added += 1;
                        }
                    }
                    subtitles::sort_captions(&mut p.captions);
                    added > 0
                });
                e.toast(&match added {
                    0 if !ocr => "Step notes need the text recognition model".into(),
                    0 => "No new notes: the clicks had no readable label".into(),
                    1 => "Added 1 step note".into(),
                    n => format!("Added {n} step notes"),
                });
                e.sync_captions();
            });
        });
    }

    /// Find & replace in every caption and the transcript; the pair is remembered for new
    /// transcripts.
    pub(super) fn replace_text(&self, from: &str, to: &str) {
        let (from, to) = (from.trim(), to.trim());
        if from.is_empty() || to.is_empty() {
            return;
        }
        let mut count = 0;
        self.caption_edit(|p| {
            count = subtitles::replace_everywhere(p, from, to);
            count > 0
        });
        {
            let mut settings = self.app.settings.borrow_mut();
            let glossary = &mut settings.video_prefs.glossary;
            glossary.retain(|(f, _)| !f.eq_ignore_ascii_case(from));
            glossary.insert(0, (from.to_string(), to.to_string()));
            glossary.truncate(GLOSSARY_LIMIT);
        }
        self.app.save_settings();
        self.toast(&match count {
            0 => format!("“{from}” wasn't found (remembered for new transcripts)"),
            1 => "Replaced 1 time".into(),
            n => format!("Replaced {n} times"),
        });
    }

    /// Saves the captions of the exported timeline as `.srt` and `.vtt`.
    pub(super) fn save_subtitles(self: &Rc<Self>) {
        let (cues, stem, dir) = {
            let st = self.state.borrow();
            let stem = st
                .project
                .source
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Captions".into());
            (
                subtitles::output_cues(&st.project),
                stem,
                self.app.settings.borrow().video_dir.clone(),
            )
        };
        if cues.is_empty() {
            self.toast("No captions in the kept part of the video");
            return;
        }
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Save subtitles")
            .set_directory(&dir)
            .set_file_name(format!("{stem}.srt"))
            .add_filter("SubRip and WebVTT", &["srt"]);
        let weak = Rc::downgrade(self);
        let _ = slint::spawn_local(async move {
            let Some(file) = dialog.save_file().await else {
                return;
            };
            let srt = file.path().with_extension("srt");
            let vtt = file.path().with_extension("vtt");
            let written = std::fs::write(&srt, subtitles::to_srt(&cues))
                .and_then(|()| std::fs::write(&vtt, subtitles::to_vtt(&cues)));
            if let Some(e) = weak.upgrade() {
                match written {
                    Ok(()) => e.toast("Saved the .srt and .vtt files"),
                    Err(err) => e.toast(&format!("Saving failed: {err}")),
                }
            }
        });
    }

    /// Copies a YouTube chapter list made from the step notes.
    pub(super) fn copy_chapters(&self) {
        let chapters = subtitles::chapters(&self.state.borrow().project, "Intro");
        match chapters {
            Some(text) => match crate::clipboard::copy_text(&text) {
                Ok(()) => self.toast("Chapters copied: paste them into the video description"),
                Err(e) => self.toast(&format!("Copying failed: {e}")),
            },
            None => self.toast("Chapters need three notes at least 10 seconds apart"),
        }
    }
}

/// Demo captions for `--screenshots`: a narrated walkthrough whose quiet stretches have
/// step notes.
pub(super) fn demo(editor: &Editor) {
    let narration: [(f64, f64, &str); 3] = [
        (
            1.8,
            5.6,
            "In this video we export a monthly report and share it with the team.",
        ),
        (
            11.6,
            15.0,
            "Pick the month and choose the columns you need.",
        ),
        (
            18.0,
            21.6,
            "Then choose PDF and copy the link into the team chat.",
        ),
    ];
    let mut st = editor.state.borrow_mut();
    let p = &mut st.project;
    p.transcript = narration
        .iter()
        .flat_map(|&(a, b, text)| demo_words(a, b, text))
        .collect();
    p.speech = Some(
        narration
            .iter()
            .map(|&(a, b, _)| (a - 0.1, b + 0.1))
            .collect(),
    );
    p.language = Some("en".into());
    p.caption_style.enabled = true;
    subtitles::relayout_speech(p);
    p.captions.push(Caption::note(6.0, 8.8, "Click “Reports”"));
    p.captions
        .push(Caption::note(15.4, 17.8, "Press Ctrl+E to export"));
    subtitles::sort_captions(&mut p.captions);
}

/// Words spread over `start..end` in proportion to their length, the way a recogniser
/// times them.
fn demo_words(start: f64, end: f64, text: &str) -> Vec<subtitles::Word> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let total: usize = words.iter().map(|w| w.chars().count() + 1).sum();
    let mut t = start;
    words
        .iter()
        .map(|w| {
            let d = (end - start) * (w.chars().count() + 1) as f64 / total.max(1) as f64;
            let word = subtitles::Word::new(t, t + d * 0.85, *w);
            t += d;
            word
        })
        .collect()
}

pub(super) fn connect(editor: &Rc<Editor>) {
    let w = &editor.window;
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
    on!(on_generate_captions, |e| e.generate_captions());
    on!(on_cancel_captions, |e| e.cancel_captions());
    on!(on_caption_text, |e, index, text| e
        .caption_text(index.max(0) as usize, &text));
    on!(on_caption_select, |e, index| e
        .caption_select(index.max(0) as usize));
    on!(on_caption_delete, |e, index| e
        .caption_delete(index.max(0) as usize));
    on!(on_captions_edit, |e, key, value| e
        .captions_edit(&key, value));
    on!(on_download_speech_model, |e| e.download_speech_model());
    on!(on_cancel_download, |e| e.cancel_download());
    on!(on_suggest_notes, |e| e.suggest_notes());
    on!(on_add_note, |e| e.add_note_here());
    on!(on_replace_text, |e, from, to| e.replace_text(&from, &to));
    on!(on_save_subtitles, |e| e.save_subtitles());
    on!(on_copy_chapters, |e| e.copy_chapters());
    on!(on_caption_add, |e, time| e.caption_add(f64::from(time)));
    on!(on_caption_lane_selected, |e, id| e
        .caption_lane_selected(id));
    on!(on_caption_time, |e, id, start, end, mode, done| e
        .caption_time(
            id,
            f64::from(start),
            f64::from(end),
            mode,
            done
        ));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> VideoProject {
        VideoProject::new("a.mp4".into(), 30.0, 1920, 1080)
    }

    #[test]
    fn notes_fit_between_notes() {
        let mut p = project();
        p.captions
            .push(Caption::speech(0.0, 10.0, "speech under a note is fine"));
        assert_eq!(add_note(&mut p, 2.0, "First"), Some(1));
        assert_eq!(add_note(&mut p, 3.0, "Inside"), None);
        assert_eq!(add_note(&mut p, 0.5, "Before"), Some(1));
        let before = &p.captions[1];
        assert_eq!(
            (before.start, before.end),
            (0.5, 2.0),
            "shortened before the next"
        );
        assert_eq!(add_note(&mut p, 29.9, "Too late"), None);
    }

    #[test]
    fn dragging_keeps_notes_apart() {
        let mut p = project();
        p.captions = vec![Caption::note(1.0, 3.0, "a"), Caption::note(5.0, 7.0, "b")];
        assert!(set_caption_time(&mut p, 1, ZoomDrag::Move, 0.0, 0.0));
        assert_eq!((p.captions[1].start, p.captions[1].end), (3.0, 5.0));
        assert!(
            !set_caption_time(&mut p, 0, ZoomDrag::End, 0.0, 10.0),
            "the next note blocks it"
        );
        assert_eq!(p.captions[0].end, 3.0);
        assert!(set_caption_time(&mut p, 1, ZoomDrag::End, 0.0, 99.0));
        assert_eq!(p.captions[1].end, 30.0);
    }

    #[test]
    fn rows_mark_notes_and_list_keeps_line_breaks() {
        let mut p = project();
        p.captions = vec![
            Caption::speech(0.0, 2.0, "first line\nsecond line"),
            Caption::note(3.0, 5.0, "Click “Export”"),
        ];
        let rows = caption_rows(&p, Some(1));
        assert!(!rows[0].alt && rows[1].alt && rows[1].selected);
        assert_eq!(rows[0].label.as_str(), "first line");
        let list = list_rows(&p, None);
        assert_eq!(list[0].text.as_str(), "first line / second line");
        assert_eq!(list[1].kind, 1);
    }

    #[test]
    fn labels_come_from_the_line_at_the_click() {
        use snaptern_core::Rect;
        let line = |text: &str, x: f32| snaptern_ml::TextLine {
            text: text.into(),
            bbox: Rect::new(x, 50.0, 80.0, 20.0),
            confidence: 0.9,
        };
        let lines = [line("Cancel", 10.0), line("Export…", 200.0)];
        assert_eq!(
            label_near(&lines, 230.0, 60.0, 60.0).as_deref(),
            Some("Export")
        );
        assert_eq!(label_near(&lines, 140.0, 60.0, 20.0), None);
        assert_eq!(language_name("sk"), "Slovak");
    }
}
