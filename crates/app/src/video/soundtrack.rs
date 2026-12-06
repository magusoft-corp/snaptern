//! Sound of the video editor: background music with its licence and credit, the voice
//! level, ducking under speech, YouTube loudness, the music lane, and the Free Music sheet
//! (an opt-in Openverse search limited to music that may be used in monetized videos:
//! CC0, public domain and CC BY).
//!
//! Music clips live on the output timeline (they play on across cuts and speed changes);
//! the lane shows them at the source times they line up with.

use super::Editor;
use super::style::ZoomDrag;
use crate::{VideoAudioModel, VideoMusicResult, VideoMusicRow, VideoSpan, VideoZoomRow};
use slint::{Model, ModelRc, SharedString};
use snaptern_core::motion;
use snaptern_core::soundtrack::{LicenceKind, MusicClip, TrackLicence};
use snaptern_core::subtitles;
use snaptern_core::video::VideoProject;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// Formats ffmpeg reads for music.
pub const MUSIC_EXTENSIONS: &[&str] = &["mp3", "m4a", "aac", "ogg", "oga", "opus", "wav", "flac"];
/// Openverse results per search (its anonymous page size limit).
const PAGE_SIZE: usize = 20;
/// Largest music file the Free Music sheet downloads.
const MAX_TRACK: u64 = 200 << 20;
const MIN_SECONDS: f64 = 1.0;

/// One Openverse search result.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub creator: String,
    pub licence: LicenceKind,
    pub version: String,
    pub provider: String,
    pub page: String,
    pub url: String,
    pub seconds: f64,
    pub extension: String,
    pub attribution: String,
}

impl Track {
    pub fn detail(&self) -> String {
        let mut parts = Vec::new();
        if !self.creator.is_empty() {
            parts.push(self.creator.clone());
        }
        let licence = TrackLicence {
            kind: self.licence,
            version: self.version.clone(),
            ..TrackLicence::default()
        };
        parts.push(licence.name());
        if self.seconds > 0.0 {
            parts.push(clock(self.seconds));
        }
        if !self.provider.is_empty() {
            parts.push(provider_name(&self.provider));
        }
        parts.join(" · ")
    }

    pub fn licence(&self) -> TrackLicence {
        TrackLicence {
            kind: self.licence,
            version: self.version.clone(),
            title: self.title.clone(),
            artist: self.creator.clone(),
            source_url: self.page.clone(),
            provider: format!("Openverse · {}", provider_name(&self.provider)),
            clearance: String::new(),
            attribution: self.attribution.clone(),
        }
    }
}

/// `2:31`, `1:02:03`: whole seconds.
pub(super) fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn provider_name(id: &str) -> String {
    match id {
        "jamendo" => "Jamendo".into(),
        "freesound" => "Freesound".into(),
        "wikimedia_audio" | "wikimedia" => "Wikimedia Commons".into(),
        "ccmixter" => "ccMixter".into(),
        other => {
            let mut c = other.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        }
    }
}

/// The Openverse query for music anyone may use in a monetized video, 30 s and longer (shorter
/// clips are mostly sound effects).
pub fn search_url(query: &str) -> String {
    format!(
        "https://api.openverse.org/v1/audio/?q={}&license=cc0,by,pdm\
         &length=short,medium,long&mature=false&page_size={PAGE_SIZE}",
        super::online::encode_query(query.trim())
    )
}

/// Results of an Openverse audio search; tracks under other licences are dropped even if
/// the service sends them.
pub fn parse_results(json: &serde_json::Value) -> Vec<Track> {
    let text = |v: &serde_json::Value, k: &str| {
        v.get(k)
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    json.get("results")
        .and_then(|r| r.as_array())
        .into_iter()
        .flatten()
        .filter_map(|r| {
            // Most music has no category; pronunciations, podcasts and sound effects do.
            if !matches!(text(r, "category").as_str(), "" | "music") {
                return None;
            }
            let licence = LicenceKind::from_cc_code(&text(r, "license"));
            if !matches!(
                licence,
                LicenceKind::Cc0 | LicenceKind::PublicDomain | LicenceKind::CcBy
            ) {
                return None;
            }
            let url = text(r, "url");
            if !url.starts_with("https://") {
                return None;
            }
            let extension = match text(r, "filetype").to_lowercase().as_str() {
                "mp32" | "mp3" | "mpeg" => "mp3",
                "ogg" | "oga" => "ogg",
                "wav" => "wav",
                "flac" => "flac",
                "m4a" | "aac" => "m4a",
                "opus" => "opus",
                _ => "mp3",
            }
            .to_string();
            Some(Track {
                id: text(r, "id"),
                title: Some(text(r, "title"))
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| "Untitled".into()),
                creator: text(r, "creator"),
                licence,
                version: text(r, "license_version"),
                provider: text(r, "source"),
                page: text(r, "foreign_landing_url"),
                url,
                seconds: r.get("duration").and_then(|d| d.as_f64()).unwrap_or(0.0) / 1000.0,
                extension,
                attribution: text(r, "attribution"),
            })
        })
        .collect()
}

/// `<data_dir>/music`: tracks downloaded from the Free Music sheet, each with a licence file.
pub fn library_dir() -> PathBuf {
    snaptern_core::settings::data_dir().join("music")
}

/// Licence picker items, in [`LicenceKind::MENU`] order.
pub fn licence_items() -> Vec<SharedString> {
    LicenceKind::MENU.iter().map(|k| k.label().into()).collect()
}

fn licence_index(kind: LicenceKind) -> i32 {
    LicenceKind::MENU
        .iter()
        .position(|k| *k == kind)
        .unwrap_or(0) as i32
}

fn licence_note(kind: LicenceKind) -> String {
    match kind {
        LicenceKind::Cc0 | LicenceKind::PublicDomain => {
            "Free to use in any video, no credit needed.".into()
        }
        LicenceKind::CcBy => {
            "Free to use in monetized videos when you credit the artist: copy the credit into \
             the video description."
                .into()
        }
        LicenceKind::YouTubeAudioLibrary => {
            "Use it on YouTube only; some tracks ask for a credit in the description.".into()
        }
        LicenceKind::Library => {
            "Keep your licence certificate or clearance code to answer copyright claims.".into()
        }
        LicenceKind::Own | LicenceKind::Generated => "No credit needed.".into(),
        other => sentence(other.warning()),
    }
}

/// A licence warning as a sentence of its own ("The licence is unknown. …").
fn sentence(warning: Option<impl AsRef<str>>) -> String {
    let Some(w) = warning else {
        return String::new();
    };
    let mut c = w.as_ref().chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

fn clip_detail(clip: &MusicClip) -> String {
    let mut parts = Vec::new();
    if !clip.licence.artist.trim().is_empty() {
        parts.push(clip.licence.artist.trim().to_string());
    }
    parts.push(clip.licence.name());
    if clip.duration > 0.0 {
        parts.push(clock(clip.duration));
    }
    if clip.looped {
        parts.push("loops".into());
    }
    parts.join(" · ")
}

pub fn music_rows(project: &VideoProject, selected: Option<u64>) -> Vec<VideoMusicRow> {
    project
        .soundtrack
        .music
        .iter()
        .map(|c| VideoMusicRow {
            id: c.id as i32,
            title: c.title().into(),
            detail: clip_detail(c).into(),
            warning: sentence(c.licence.warning()).into(),
            selected: selected == Some(c.id),
        })
        .collect()
}

/// Lane rows: each clip at the source times its output span lines up with.
pub fn lane_rows(project: &VideoProject, selected: Option<u64>) -> Vec<VideoZoomRow> {
    let len = project.output_duration();
    project
        .soundtrack
        .music
        .iter()
        .filter_map(|c| {
            let (a, b) = c.span(len)?;
            Some(VideoZoomRow {
                id: c.id as i32,
                start: motion::output_to_source(project, a) as f32,
                end: motion::output_to_source(project, b) as f32,
                label: c.title().into(),
                selected: selected == Some(c.id),
                disabled: false,
                alt: false,
            })
        })
        .collect()
}

/// Where speech lowers the music (source seconds), shaded in the music lane.
pub fn speech_spans(project: &VideoProject) -> Vec<VideoSpan> {
    if project.soundtrack.music.is_empty() || !project.soundtrack.ducking {
        return Vec::new();
    }
    subtitles::speech_ranges(project)
        .into_iter()
        .map(|(a, b)| VideoSpan {
            start: a as f32,
            end: b as f32,
        })
        .collect()
}

pub struct SoundStatus<'a> {
    pub has_audio: bool,
    pub ui: &'a SoundUi,
}

pub fn audio_model(project: &VideoProject, status: &SoundStatus) -> VideoAudioModel {
    let s = &project.soundtrack;
    let clip = status.ui.selected.and_then(|id| s.clip(id));
    let speech_note = if status.ui.speech_busy {
        "Listening for speech…".to_string()
    } else {
        match &project.speech {
            None if status.has_audio => {
                "Snaptern finds the speech when you add music, without any download.".into()
            }
            None => String::new(),
            Some(r) if r.is_empty() => "No speech was found in this recording.".into(),
            Some(r) => {
                let total: f64 = r.iter().map(|(a, b)| b - a).sum();
                format!(
                    "Speech in {} {} ({} in total), shaded in the music lane.",
                    r.len(),
                    if r.len() == 1 { "place" } else { "places" },
                    clock(total)
                )
            }
        }
    };
    VideoAudioModel {
        has_voice: status.has_audio,
        music_count: s.music.len() as i32,
        has_selection: clip.is_some(),
        volume: clip.map_or(-10.0, |c| c.gain_db),
        fade_in: clip.map_or(1.0, |c| c.fade_in as f32),
        fade_out: clip.map_or(2.5, |c| c.fade_out as f32),
        looped: clip.is_some_and(|c| c.looped),
        licence: clip.map_or(0, |c| licence_index(c.licence.kind)),
        licence_note: clip
            .map(|c| licence_note(c.licence.kind))
            .unwrap_or_default()
            .into(),
        credit: clip
            .and_then(|c| c.licence.credit_line(&c.title()))
            .unwrap_or_default()
            .into(),
        voice_gain: s.voice_gain_db,
        denoise: s.denoise,
        voice_replaced: s.voice.is_some(),
        voice_enabled: s.new_voice().is_some(),
        voice_detail: s
            .voice
            .as_ref()
            .map(super::voice::detail)
            .unwrap_or_default()
            .into(),
        ducking: s.ducking,
        ducking_amount: s.ducking_db,
        speech_note: speech_note.into(),
        speech_busy: status.ui.speech_busy,
        can_detect: status.has_audio,
        loudness: s.loudness.is_some(),
        credits: s.credits().into(),
        warnings: s.warnings().join("\n").into(),
    }
}

/// Moves (`Move`, by the lane's source times mapped to output time) or trims a clip.
pub fn set_music_time(
    project: &mut VideoProject,
    id: u64,
    drag: ZoomDrag,
    start: f64,
    end: f64,
) -> bool {
    let len = project.output_duration();
    let out_start = motion::source_to_output(project, start.clamp(0.0, project.duration))
        .unwrap_or_else(|| motion::source_to_output(project, project.trim_start).unwrap_or(0.0));
    let out_end =
        motion::source_to_output(project, end.clamp(0.0, project.duration)).unwrap_or(len);
    let Some(clip) = project.soundtrack.clip_mut(id) else {
        return false;
    };
    let Some((a, b)) = clip.span(len) else {
        return false;
    };
    let before = clip.clone();
    match drag {
        ZoomDrag::Move => {
            let length = b - a;
            clip.start = out_start.clamp(0.0, (len - MIN_SECONDS).max(0.0));
            if clip.length.is_some() {
                clip.length = Some(length.min(len - clip.start));
            }
        }
        ZoomDrag::Start => {
            let new = out_start.clamp(0.0, b - MIN_SECONDS);
            // Trimming the front skips into the file; extending it plays earlier.
            clip.offset = (clip.offset + (new - a)).max(0.0);
            clip.start = new;
            clip.length = Some(b - new);
        }
        ZoomDrag::End => {
            clip.length = Some((out_end.min(len) - a).max(MIN_SECONDS));
        }
    }
    *clip != before
}

/// Sound state of one editor window that isn't part of the project.
#[derive(Default)]
pub struct SoundUi {
    selected: Option<u64>,
    speech_busy: bool,
    results: Vec<Track>,
    /// Per result: "Downloading… 40%", "Added".
    result_busy: Vec<String>,
    searching: bool,
    status: String,
    cancel: Option<Arc<AtomicBool>>,
}

impl Editor {
    /// Pushes the Audio tab, music lane and preview mix to the window.
    pub(super) fn sync_sound(&self) {
        if self.window.get_licence_items().row_count() == 0 {
            self.window
                .set_licence_items(ModelRc::from(licence_items().as_slice()));
        }
        let st = self.state.borrow();
        let mut ui = self.sound.borrow_mut();
        if ui
            .selected
            .is_some_and(|id| st.project.soundtrack.clip(id).is_none())
        {
            ui.selected = None;
        }
        let w = &self.window;
        w.set_music(ModelRc::from(
            music_rows(&st.project, ui.selected).as_slice(),
        ));
        super::update_model(
            &self.music_rows,
            lane_rows(&st.project, ui.selected),
            |a, b| a.id == b.id,
        );
        w.set_speech_spans(ModelRc::from(speech_spans(&st.project).as_slice()));
        w.set_audio(audio_model(
            &st.project,
            &SoundStatus {
                has_audio: st.info.has_audio,
                ui: &ui,
            },
        ));
        let audio_tab = w.get_inspector_open() && w.get_inspector_tab() == 4;
        w.set_music_lane(st.loaded && (audio_tab || !st.project.soundtrack.music.is_empty()));
        w.set_export_has_sound(st.info.has_audio || !st.project.soundtrack.music.is_empty());
        let results: Vec<VideoMusicResult> = ui
            .results
            .iter()
            .enumerate()
            .map(|(i, t)| VideoMusicResult {
                title: t.title.clone().into(),
                detail: t.detail().into(),
                busy: ui.result_busy.get(i).cloned().unwrap_or_default().into(),
            })
            .collect();
        w.set_music_results(ModelRc::from(results.as_slice()));
        w.set_music_searching(ui.searching);
        w.set_music_status(ui.status.clone().into());
        w.set_music_online(self.app.settings.borrow().video_prefs.online_music);
        *self.mix.lock().unwrap_or_else(|e| e.into_inner()) = super::audio::Mix {
            soundtrack: st.project.soundtrack.clone(),
            video_len: st.project.output_duration(),
            duck: subtitles::output_speech(&st.project),
        };
    }

    /// One undoable sound edit; continuous keys (sliders) coalesce into one step.
    pub(super) fn sound_edit(&self, key: &str, edit: impl FnOnce(&mut VideoProject) -> bool) {
        {
            let mut st = self.state.borrow_mut();
            if !st.loaded {
                return;
            }
            let before = st.project.clone();
            if !edit(&mut st.project) {
                return;
            }
            let new_step = self.style_coalesce(key);
            if new_step || st.undo.is_empty() {
                Editor::push_undo(&mut st, before);
            }
        }
        self.sync_history();
        self.sync_sound();
    }

    pub(super) fn audio_edit(&self, key: &str, value: f32) {
        let selected = self.sound.borrow().selected;
        let mut licence_changed = None;
        self.sound_edit(key, |p| {
            let s = &mut p.soundtrack;
            match key {
                "voice-gain" => s.voice_gain_db = value.clamp(-12.0, 12.0),
                "denoise" => s.denoise = value > 0.5,
                "voice-enabled" => match s.voice.as_mut() {
                    Some(v) if v.enabled != (value > 0.5) => v.enabled = value > 0.5,
                    _ => return false,
                },
                "ducking" => s.ducking = value > 0.5,
                "ducking-amount" => s.ducking_db = value.clamp(3.0, 30.0),
                "loudness" => {
                    s.loudness = (value > 0.5).then_some(snaptern_core::soundtrack::YOUTUBE_LUFS)
                }
                _ => {
                    let Some(clip) = selected.and_then(|id| s.clip_mut(id)) else {
                        return false;
                    };
                    match key {
                        "volume" => clip.gain_db = value.clamp(-40.0, 6.0),
                        "fade-in" => clip.fade_in = f64::from(value.clamp(0.0, 10.0)),
                        "fade-out" => clip.fade_out = f64::from(value.clamp(0.0, 10.0)),
                        "loop" => clip.looped = value > 0.5,
                        "licence" => {
                            let kind = LicenceKind::MENU
                                .get(value.max(0.0) as usize)
                                .copied()
                                .unwrap_or_default();
                            if clip.licence.kind == kind {
                                return false;
                            }
                            clip.licence.kind = kind;
                            licence_changed = Some((clip.path.clone(), clip.licence.clone()));
                        }
                        _ => return false,
                    }
                }
            }
            true
        });
        // Tracks in the music library keep their licence for the next video.
        if let Some((path, licence)) = licence_changed
            && path.starts_with(library_dir())
            && let Err(e) = licence.save_beside(&path)
        {
            log::warn!("saving the licence of {}: {e}", path.display());
        }
        if key == "loop" || key == "licence" {
            self.refresh_music_captions();
        }
    }

    fn refresh_music_captions(&self) {
        if self.state.borrow().project.caption_style.music_cues {
            {
                let mut st = self.state.borrow_mut();
                subtitles::refresh_music_cues(&mut st.project);
            }
            self.sync_captions();
            self.render_preview();
        }
    }

    pub(super) fn music_add_file(self: &Rc<Self>, at: Option<f64>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Add music")
            .add_filter("Music", MUSIC_EXTENSIONS);
        let weak = Rc::downgrade(self);
        let _ = slint::spawn_local(async move {
            let Some(file) = dialog.pick_file().await else {
                return;
            };
            if let Some(editor) = weak.upgrade() {
                let path = file.path().to_path_buf();
                let licence = TrackLicence::load_beside(&path).unwrap_or_default();
                editor.add_music(path, licence, at);
            }
        });
    }

    /// Probes `path` on a background thread and adds it at output time `at` (the playhead
    /// when `None`).
    pub(super) fn add_music(&self, path: PathBuf, licence: TrackLicence, at: Option<f64>) {
        let id = self.id;
        std::thread::spawn(move || {
            let probed = snaptern_media::audio_duration(&path);
            super::post(id, move |e| match probed {
                Ok(seconds) if seconds > 0.5 => e.music_probed(path, seconds, licence, at),
                Ok(_) | Err(snaptern_media::MediaError::Ffmpeg(_)) => {
                    e.toast("This file has no music Snaptern can play")
                }
                Err(err) => e.toast(&format!("The music couldn't be read: {err}")),
            });
        });
    }

    fn music_probed(&self, path: PathBuf, duration: f64, licence: TrackLicence, at: Option<f64>) {
        let (start, first) = {
            let st = self.state.borrow();
            let t = at.unwrap_or(st.position);
            let start = motion::source_to_output(&st.project, t).unwrap_or(0.0);
            // Near the start counts as the start: intros begin with the first frame.
            (
                if start < 1.0 { 0.0 } else { start },
                st.project.soundtrack.music.is_empty(),
            )
        };
        let mut new_id = 0;
        self.sound_edit("music-add", |p| {
            new_id = p.soundtrack.next_id();
            let mut clip = MusicClip::new(new_id, path, duration);
            clip.start = start;
            clip.licence = licence;
            p.soundtrack.music.push(clip);
            true
        });
        self.sound.borrow_mut().selected = Some(new_id);
        self.window.set_inspector_open(true);
        self.window.set_inspector_tab(4);
        self.sync_style();
        self.sync_sound();
        self.sync_captions();
        let (needs_speech, warning) = {
            let st = self.state.borrow();
            let warning = st
                .project
                .soundtrack
                .clip(new_id)
                .and_then(|c| c.licence.warning());
            (
                first && st.project.speech.is_none() && st.info.has_audio,
                warning,
            )
        };
        if needs_speech {
            self.detect_speech();
        }
        self.toast(&match warning {
            Some(_) => "Music added: check its licence in the Audio tab".into(),
            None => "Music added".to_string(),
        });
    }

    pub(super) fn music_select(&self, id: i32) {
        self.sound.borrow_mut().selected = u64::try_from(id).ok();
        if !self.window.get_inspector_open() || self.window.get_inspector_tab() != 4 {
            self.window.set_inspector_open(true);
            self.window.set_inspector_tab(4);
            self.sync_style();
        }
        self.sync_sound();
    }

    pub(super) fn music_remove(&self) {
        let Some(id) = self.sound.borrow().selected else {
            return;
        };
        self.sound_edit("music-remove", |p| {
            let before = p.soundtrack.music.len();
            p.soundtrack.music.retain(|c| c.id != id);
            p.soundtrack.music.len() != before
        });
        self.sound.borrow_mut().selected = None;
        self.sync_sound();
        self.refresh_music_captions();
        self.sync_captions();
    }

    pub(super) fn music_time(&self, id: i32, start: f64, end: f64, mode: i32, done: bool) {
        let Ok(id) = u64::try_from(id) else { return };
        self.pause();
        self.begin_gesture();
        {
            let mut st = self.state.borrow_mut();
            set_music_time(&mut st.project, id, ZoomDrag::from_index(mode), start, end);
        }
        self.sound.borrow_mut().selected = Some(id);
        if done {
            self.end_gesture();
            self.sync_history();
            self.refresh_music_captions();
        }
        self.sync_sound();
    }

    /// Delete / Backspace on the selected music; `None` when no music is selected.
    pub(super) fn music_key(&self, text: &str) -> Option<bool> {
        use slint::platform::Key;
        let is = |key: Key| text == slint::SharedString::from(key).as_str();
        self.sound.borrow().selected?;
        if self.state.borrow().selected.is_some() || self.captions_selected() {
            return None;
        }
        if is(Key::Delete) || is(Key::Backspace) {
            self.music_remove();
            Some(true)
        } else if is(Key::Escape) {
            self.sound.borrow_mut().selected = None;
            self.sync_sound();
            None
        } else {
            None
        }
    }

    pub(super) fn copy_credits(&self) {
        let credits = self.state.borrow().project.soundtrack.credits();
        if credits.is_empty() {
            return;
        }
        match crate::clipboard::copy_text(&credits) {
            Ok(()) => self.toast("Credits copied: paste them into the video description"),
            Err(e) => self.toast(&format!("Copying failed: {e}")),
        }
    }

    /// Voice detection over the recording (no model needed), on a background thread.
    pub(super) fn detect_speech(&self) {
        if self.sound.borrow().speech_busy {
            return;
        }
        let (source, track, duration, has_audio) = {
            let st = self.state.borrow();
            (
                st.project.source.clone(),
                st.info.voice_track(),
                st.project.duration,
                st.info.has_audio,
            )
        };
        if !has_audio {
            return;
        }
        self.sound.borrow_mut().speech_busy = true;
        self.sync_sound();
        let id = self.id;
        std::thread::spawn(move || {
            let rate = snaptern_ml::SPEECH_SAMPLE_RATE;
            let speech =
                snaptern_media::AudioReader::open_track(&source, track, 0.0, None, rate, 1)
                    .map(|mut reader| {
                        snaptern_ml::detect_speech(
                            |buf| reader.read(buf).unwrap_or(0),
                            duration,
                            |_| true,
                        )
                    })
                    .map_err(|e| e.to_string());
            super::post(id, move |e| {
                e.sound.borrow_mut().speech_busy = false;
                match speech {
                    Ok(speech) => {
                        e.caption_edit(|p| {
                            p.speech = Some(speech);
                            subtitles::refresh_music_cues(p);
                            true
                        });
                    }
                    Err(err) => e.toast(&format!("Speech couldn't be found: {err}")),
                }
                e.sync_sound();
                e.sync_voice();
            });
        });
    }

    pub(super) fn music_find(&self) {
        self.sound.borrow_mut().status.clear();
        self.sync_sound();
        self.window.set_music_sheet_open(true);
    }

    pub(super) fn music_allow_online(&self) {
        self.app.settings.borrow_mut().video_prefs.online_music = true;
        self.app.save_settings();
        self.sync_sound();
    }

    pub(super) fn music_search(&self, query: &str) {
        let query = query.trim().to_string();
        if query.is_empty() || self.sound.borrow().searching {
            return;
        }
        {
            let mut ui = self.sound.borrow_mut();
            ui.searching = true;
            ui.status = format!("Searching for “{query}”…");
        }
        self.sync_sound();
        let id = self.id;
        std::thread::spawn(move || {
            let result =
                super::online::get_json(&search_url(&query), super::online::OPENVERSE_HOSTS)
                    .map(|json| parse_results(&json));
            super::post(id, move |e| {
                {
                    let mut ui = e.sound.borrow_mut();
                    ui.searching = false;
                    match result {
                        Ok(tracks) => {
                            ui.status = match tracks.len() {
                                0 => format!("Nothing found for “{query}”. Try other words."),
                                n => format!(
                                    "{n} tracks you may use in monetized videos. Listen first, \
                                     then add one."
                                ),
                            };
                            ui.result_busy = vec![String::new(); tracks.len()];
                            ui.results = tracks;
                        }
                        Err(err) => {
                            ui.status = format!("The search didn't work: {err}");
                        }
                    }
                }
                e.sync_sound();
            });
        });
    }

    pub(super) fn music_listen(&self, index: usize) {
        let page = self
            .sound
            .borrow()
            .results
            .get(index)
            .map(|t| t.page.clone());
        if let Some(page) = page.filter(|p| p.starts_with("https://"))
            && let Err(e) = open::that_detached(&page)
        {
            self.toast(&format!("The page couldn't be opened: {e}"));
        }
    }

    /// Downloads result `index` into the music library with its licence, then adds it.
    pub(super) fn music_use(&self, index: usize) {
        let Some(track) = self.sound.borrow().results.get(index).cloned() else {
            return;
        };
        let dir = library_dir().join("openverse");
        let safe: String = track
            .id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        let dest = dir.join(format!("{safe}.{}", track.extension));
        let licence = track.licence();
        if dest.is_file() {
            self.window.set_music_sheet_open(false);
            self.add_music(dest, licence, None);
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut ui = self.sound.borrow_mut();
            if let Some(b) = ui.result_busy.get_mut(index) {
                *b = "Downloading…".into();
            }
            ui.cancel = Some(Arc::clone(&cancel));
        }
        self.sync_sound();
        let id = self.id;
        std::thread::spawn(move || {
            let mut last = std::time::Instant::now();
            let expect = super::online::Expect {
                size: 0,
                limit: MAX_TRACK,
                sha256: None,
            };
            let result = std::fs::create_dir_all(&dir)
                .map_err(|e| e.to_string())
                .and_then(|()| {
                    super::online::download(
                        &track.url,
                        &dest,
                        super::online::Hosts::Any,
                        &expect,
                        &cancel,
                        &mut |done, total| {
                            if total > 0 && last.elapsed().as_millis() >= 200 {
                                last = std::time::Instant::now();
                                let text = format!("{}%", done * 100 / total);
                                super::post(id, move |e| {
                                    if let Some(b) = e.sound.borrow_mut().result_busy.get_mut(index)
                                    {
                                        *b = text;
                                    }
                                    e.sync_sound();
                                });
                            }
                        },
                    )
                    .map_err(|e| e.to_string())
                })
                .and_then(|()| licence.save_beside(&dest).map_err(|e| e.to_string()));
            super::post(id, move |e| {
                {
                    let mut ui = e.sound.borrow_mut();
                    ui.cancel = None;
                    if let Some(b) = ui.result_busy.get_mut(index) {
                        *b = if result.is_ok() {
                            "Added".into()
                        } else {
                            String::new()
                        };
                    }
                }
                match result {
                    Ok(()) => {
                        e.window.set_music_sheet_open(false);
                        e.add_music(dest, track.licence(), None);
                    }
                    Err(err) => {
                        e.sound.borrow_mut().status = format!("The download failed: {err}");
                        e.sync_sound();
                    }
                }
            });
        });
    }

    /// The Free Music sheet was closed: stop a download that is running.
    pub(super) fn music_sheet_closed(&self) {
        if let Some(cancel) = self.sound.borrow_mut().cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// Demo soundtrack for `--screenshots`: a CC BY track under the narration, an outro of
/// unknown licence, YouTube loudness, and Free Music results (no network).
pub(super) fn demo(editor: &Editor) {
    {
        let mut st = editor.state.borrow_mut();
        let p = &mut st.project;
        let mut walk = MusicClip::new(1, "Morning Walk.mp3".into(), 151.0);
        walk.length = Some(11.0);
        walk.licence = TrackLicence {
            kind: LicenceKind::CcBy,
            version: "4.0".into(),
            title: "Morning Walk".into(),
            artist: "Demo Artist".into(),
            source_url: "https://example.org/morning-walk".into(),
            provider: "Openverse".into(),
            ..TrackLicence::default()
        };
        let mut outro = MusicClip::new(2, "outro sting.wav".into(), 6.0);
        outro.start = 11.5;
        outro.looped = false;
        outro.fade_in = 0.3;
        p.soundtrack.music = vec![walk, outro];
        p.soundtrack.loudness = Some(snaptern_core::soundtrack::YOUTUBE_LUFS);
    }
    let track = |title: &str, creator: &str, licence, seconds, provider: &str| Track {
        id: title.to_lowercase().replace(' ', "-"),
        title: title.into(),
        creator: creator.into(),
        licence,
        version: if licence == LicenceKind::CcBy {
            "4.0".into()
        } else {
            String::new()
        },
        provider: provider.into(),
        page: "https://example.org/".into(),
        url: "https://example.org/track.mp3".into(),
        seconds,
        extension: "mp3".into(),
        attribution: String::new(),
    };
    let mut ui = editor.sound.borrow_mut();
    ui.selected = Some(1);
    ui.results = vec![
        track(
            "Morning Walk",
            "Demo Artist",
            LicenceKind::CcBy,
            151.0,
            "jamendo",
        ),
        track(
            "Quiet Focus",
            "Sample Ensemble",
            LicenceKind::Cc0,
            204.0,
            "freesound",
        ),
        track(
            "Soft Steps",
            "Demo Artist",
            LicenceKind::CcBy,
            132.0,
            "jamendo",
        ),
        track(
            "Light Piano Loop",
            "Studio Example",
            LicenceKind::PublicDomain,
            63.0,
            "wikimedia_audio",
        ),
        track(
            "Warm Pads",
            "Sample Ensemble",
            LicenceKind::Cc0,
            95.0,
            "freesound",
        ),
    ];
    ui.result_busy = vec![
        String::new(),
        "48%".into(),
        String::new(),
        String::new(),
        String::new(),
    ];
    ui.status = "5 tracks you may use in monetized videos. Listen first, then add one.".into();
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
    on!(on_audio_edit, |e, key, value| e.audio_edit(&key, value));
    on!(on_music_add_file, |e| e.music_add_file(None));
    on!(on_music_find, |e| e.music_find());
    on!(on_music_select, |e, id| e.music_select(id));
    on!(on_music_remove, |e| e.music_remove());
    on!(on_copy_credits, |e| e.copy_credits());
    on!(on_detect_speech, |e| e.detect_speech());
    on!(on_music_lane_add, |e, time| e
        .music_add_file(Some(f64::from(time))));
    on!(on_music_time, |e, id, start, end, mode, done| e.music_time(
        id,
        f64::from(start),
        f64::from(end),
        mode,
        done
    ));
    on!(on_music_allow_online, |e| e.music_allow_online());
    on!(on_music_sheet_closed, |e| e.music_sheet_closed());
    on!(on_music_search, |e, query| e.music_search(&query));
    on!(on_music_use, |e, index| e.music_use(index.max(0) as usize));
    on!(on_music_listen, |e, index| e
        .music_listen(index.max(0) as usize));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> VideoProject {
        VideoProject::new("a.mp4".into(), 60.0, 1920, 1080)
    }

    /// `cargo test -p snaptern -- --ignored soundtrack::tests`
    #[test]
    #[ignore = "searches Openverse"]
    fn openverse_search_finds_music_for_monetized_videos() {
        let online = super::super::online::get_json(
            // The search field's own example; `category=music` found nothing for it.
            &search_url("upbeat electronic"),
            super::super::online::OPENVERSE_HOSTS,
        )
        .unwrap();
        let tracks = parse_results(&online);
        assert!(tracks.len() >= 5, "{} tracks", tracks.len());
        for t in &tracks {
            assert!(t.url.starts_with("https://"), "{}", t.url);
            assert!(matches!(
                t.licence,
                LicenceKind::Cc0 | LicenceKind::PublicDomain | LicenceKind::CcBy
            ));
            eprintln!("{} — {} — {:?}", t.title, t.detail(), t.licence().warning());
        }
    }

    #[test]
    fn openverse_results_keep_only_usable_licences() {
        let json = serde_json::json!({"results": [
            {"id": "a-1", "title": "Morning", "creator": "Ann", "license": "by",
             "license_version": "4.0", "source": "jamendo", "duration": 151000,
             "filetype": "mp32", "url": "https://prod-1.storage.jamendo.com/?trackid=1",
             "foreign_landing_url": "https://www.jamendo.com/track/1",
             "attribution": "\"Morning\" by Ann is licensed under CC BY 4.0."},
            {"id": "b", "title": "", "creator": "", "license": "cc0", "source": "freesound",
             "filetype": "wav", "url": "https://cdn.freesound.org/b.wav"},
            {"id": "c", "title": "NC", "license": "by-nc", "url": "https://x.example/c.mp3"},
            {"id": "d", "title": "Plain http", "license": "by", "url": "http://x.example/d.mp3"},
            {"id": "e", "title": "Word", "license": "cc0", "category": "pronunciation",
             "url": "https://upload.wikimedia.org/e.ogg"}
        ]});
        let tracks = parse_results(&json);
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].extension, "mp3");
        assert_eq!(tracks[0].detail(), "Ann · CC BY 4.0 · 2:31 · Jamendo");
        let licence = tracks[0].licence();
        assert_eq!(licence.provider, "Openverse · Jamendo");
        assert_eq!(
            licence.credit_line("x").unwrap(),
            "\"Morning\" by Ann is licensed under CC BY 4.0."
        );
        assert_eq!(tracks[1].title, "Untitled");
        assert_eq!(tracks[1].licence, LicenceKind::Cc0);
        let url = search_url("calm piano");
        assert!(url.contains("q=calm+piano&license=cc0,by,pdm"), "{url}");
        // Not `category=music`: most music on Openverse has no category.
        assert!(url.contains("&length=short,medium,long") && !url.contains("category"));
    }

    #[test]
    fn lane_follows_cuts_and_drags_trim_the_clip() {
        let mut p = project();
        p.add_cut(10.0, 20.0);
        let mut clip = MusicClip::new(1, "m.mp3".into(), 120.0);
        clip.start = 5.0;
        p.soundtrack.music.push(clip);
        let rows = lane_rows(&p, Some(1));
        assert_eq!((rows[0].start, rows[0].end), (5.0, 60.0));
        assert!(rows[0].selected);
        // Drag the front edge to source 25 s (output 15 s): skips 10 s into the file.
        assert!(set_music_time(&mut p, 1, ZoomDrag::Start, 25.0, 0.0));
        let c = p.soundtrack.clip(1).unwrap();
        assert_eq!((c.start, c.offset, c.length), (15.0, 10.0, Some(35.0)));
        assert!(set_music_time(&mut p, 1, ZoomDrag::End, 0.0, 40.0));
        assert_eq!(p.soundtrack.clip(1).unwrap().length, Some(15.0));
        assert!(set_music_time(&mut p, 1, ZoomDrag::Move, 0.0, 0.0));
        assert_eq!(p.soundtrack.clip(1).unwrap().start, 0.0);
    }

    #[test]
    fn licence_menu_and_notes() {
        assert_eq!(licence_items().len(), LicenceKind::MENU.len());
        assert_eq!(licence_index(LicenceKind::CcBy), 3);
        assert!(licence_note(LicenceKind::CcByNd).starts_with("No-derivatives"));
        assert!(licence_note(LicenceKind::CcBy).contains("credit"));
        let mut p = project();
        p.soundtrack
            .music
            .push(MusicClip::new(1, "m.mp3".into(), 60.0));
        let rows = music_rows(&p, None);
        assert!(rows[0].warning.starts_with("The licence is unknown."));
    }
}
