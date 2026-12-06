//! Audio › New Voice: the narration spoken in another voice with the user's ElevenLabs
//! account. Nothing is sent before the user picks a voice, confirms the rights and presses
//! Play Sample or Convert; the converted voice is a track of its own beside the recording, so
//! the original is one switch away and every other edit still applies.

use super::Editor;
use super::soundtrack::clock;
use crate::VideoVoiceRow;
use crate::voice_key::thousands;
use slint::ModelRc;
use snaptern_core::voice::{CREDITS_PER_MINUTE, SAMPLE_SECONDS, VoiceReplacement};
use snaptern_voice::{
    Client, DEFAULT_MODEL, Progress, Request, Subscription, Tracks, Voice, VoiceError, key,
};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// `voice-state` in video.slint.
const LOADING: i32 = 0;
const NO_KEY: i32 = 1;
const READY: i32 = 2;
const WORKING: i32 = 3;
const FAILED: i32 = 4;

/// State of the Replace Voice sheet in one editor window.
#[derive(Default)]
pub struct VoiceUi {
    state: i32,
    voices: Vec<Voice>,
    current: Option<usize>,
    remove_noise: bool,
    client: Option<Arc<Client>>,
    subscription: Option<Subscription>,
    status: String,
    status_error: bool,
    progress: Option<f32>,
    sample_busy: bool,
    cancel: Option<Arc<AtomicBool>>,
    /// Bumped on every open: answers that arrive for an earlier open are dropped.
    serial: u64,
}

impl VoiceUi {
    fn request(&self) -> Option<Request> {
        let voice = self.voices.get(self.current?)?;
        Some(Request {
            voice_id: voice.id.clone(),
            voice_name: voice.name.clone(),
            model: DEFAULT_MODEL.into(),
            remove_noise: self.remove_noise,
        })
    }
}

/// The inspector's line under "Play the new voice".
pub fn detail(v: &VoiceReplacement) -> String {
    if !v.track.is_file() {
        return format!(
            "{}: the converted sound is missing. Convert again; pieces already converted are \
             reused without cost.",
            v.voice_name
        );
    }
    let n = v.chunks.len();
    format!(
        "{} · {} of speech in {n} {}.",
        v.voice_name,
        clock(v.seconds()),
        if n == 1 { "piece" } else { "pieces" }
    )
}

fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let mut out: String = chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default();
    if !out.is_empty() && !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

/// The free plan's terms, shown before anything is converted.
const FREE_PLAN: &str = "Your ElevenLabs account is on the free plan: it doesn't allow \
                         commercial use and asks you to credit elevenlabs.io in the video. \
                         Snaptern doesn't add that credit for you.";

/// What converting would upload and cost, and whether it can start.
fn estimate(plan: &snaptern_voice::Plan, sub: Option<&Subscription>) -> String {
    let pieces = plan.chunks.len();
    let mut text = if plan.upload_seconds <= 0.0 {
        format!(
            "All {pieces} {} of speech are converted already: nothing is uploaded or paid for \
             again.",
            if pieces == 1 { "piece" } else { "pieces" }
        )
    } else {
        let mut t = format!(
            "Uploads {} of speech in {} {}, about {} credits",
            clock(plan.upload_seconds),
            pieces - plan.cached,
            if pieces - plan.cached == 1 {
                "piece"
            } else {
                "pieces"
            },
            thousands(plan.credits)
        );
        if plan.cached > 0 {
            t.push_str(&format!(" ({} converted before)", plan.cached));
        }
        t.push('.');
        t
    };
    if let Some(sub) = sub {
        text.push_str(&format!(
            " {} credits left on your account.",
            thousands(sub.remaining())
        ));
        if plan.credits > sub.remaining() {
            text.push_str(" That may not be enough.");
        }
    }
    text
}

impl Editor {
    /// Pushes the Replace Voice sheet to the window.
    pub(super) fn sync_voice(&self) {
        let st = self.state.borrow();
        let ui = self.voice.borrow();
        let w = &self.window;
        let rows: Vec<VideoVoiceRow> = ui
            .voices
            .iter()
            .map(|v| VideoVoiceRow {
                name: v.name.clone().into(),
                detail: v.detail.clone().into(),
            })
            .collect();
        w.set_voice_voices(ModelRc::from(rows.as_slice()));
        w.set_voice_state(ui.state);
        w.set_voice_current(ui.current.map_or(-1, |i| i as i32));
        w.set_voice_remove_noise(ui.remove_noise);
        let (estimate_text, can_convert) = match ui.request() {
            Some(request) if ui.state >= READY => {
                match snaptern_voice::replace::plan(&st.project, Tracks::of(&st.info), &request) {
                    Ok(plan) => (estimate(&plan, ui.subscription.as_ref()), true),
                    Err(VoiceError::NoSpeech) if st.project.speech.is_none() => {
                        ("Finding the speech in the recording…".into(), false)
                    }
                    Err(e) => (sentence(&e.to_string()), false),
                }
            }
            _ => (String::new(), false),
        };
        w.set_voice_estimate(estimate_text.into());
        w.set_voice_can_convert(can_convert);
        let free = ui
            .subscription
            .as_ref()
            .is_some_and(|s| s.tier.eq_ignore_ascii_case("free"));
        w.set_voice_warning(if free { FREE_PLAN } else { "" }.into());
        w.set_voice_status(ui.status.clone().into());
        w.set_voice_status_error(ui.status_error);
        w.set_voice_progress(ui.progress.unwrap_or(-1.0));
        w.set_voice_sample_busy(ui.sample_busy);
    }

    fn voice_status(&self, text: impl Into<String>, error: bool) {
        {
            let mut ui = self.voice.borrow_mut();
            ui.status = text.into();
            ui.status_error = error;
        }
        self.sync_voice();
    }

    /// Opens the sheet and loads the account's voices (the key from the credential store).
    pub(super) fn voice_open(self: &Rc<Self>) {
        let (ok, needs_speech, previous) = {
            let st = self.state.borrow();
            (
                st.loaded && st.info.has_audio,
                st.project.speech.is_none(),
                st.project.soundtrack.voice.clone(),
            )
        };
        if !ok {
            return;
        }
        self.pause();
        let serial = {
            let mut ui = self.voice.borrow_mut();
            ui.serial += 1;
            ui.state = LOADING;
            ui.status.clear();
            ui.status_error = false;
            ui.progress = None;
            ui.remove_noise = previous.as_ref().is_some_and(|v| v.remove_noise);
            ui.serial
        };
        self.window.set_voice_rights(false);
        self.window.set_voice_sheet_open(true);
        self.sync_voice();
        if needs_speech {
            self.detect_speech();
        }
        let id = self.id;
        let wanted = previous.map(|v| v.voice_id);
        std::thread::spawn(move || {
            let loaded = key::load().map(|(k, _)| {
                let client = Client::new(k);
                let voices = client.voices();
                let sub = voices.is_ok().then(|| client.subscription().ok()).flatten();
                (client, voices, sub)
            });
            super::post(id, move |e| {
                {
                    let mut ui = e.voice.borrow_mut();
                    if ui.serial != serial {
                        return;
                    }
                    match loaded {
                        None => ui.state = NO_KEY,
                        Some((_, Err(err), _)) => {
                            ui.state = FAILED;
                            ui.status = sentence(&err.to_string());
                            ui.status_error = true;
                        }
                        Some((client, Ok(voices), sub)) => {
                            ui.state = READY;
                            ui.current = wanted
                                .and_then(|w| voices.iter().position(|v| v.id == w))
                                .or((!voices.is_empty()).then_some(0));
                            if voices.is_empty() {
                                ui.status = "There are no voices on your account. Add one in \
                                             ElevenLabs' Voice Library."
                                    .into();
                                ui.status_error = true;
                            }
                            ui.voices = voices;
                            ui.subscription = sub;
                            ui.client = Some(Arc::new(client));
                        }
                    }
                }
                e.sync_voice();
            });
        });
    }

    fn voice_select(&self, index: i32) {
        if self.voice.borrow().state != READY {
            return;
        }
        {
            let mut ui = self.voice.borrow_mut();
            ui.current = usize::try_from(index).ok().filter(|&i| i < ui.voices.len());
            ui.status.clear();
        }
        self.sync_voice();
    }

    fn voice_noise(&self, on: bool) {
        self.voice.borrow_mut().remove_noise = on;
        self.sync_voice();
    }

    /// What a run needs: the project, its tracks, the request and the account.
    fn voice_job(&self) -> Option<VoiceJob> {
        if !self.window.get_voice_rights() {
            return None;
        }
        let st = self.state.borrow();
        let ui = self.voice.borrow();
        Some(VoiceJob {
            project: st.project.clone(),
            tracks: Tracks::of(&st.info),
            request: ui.request()?,
            client: Arc::clone(ui.client.as_ref()?),
            subscription: ui.subscription.clone(),
        })
    }

    /// Converts about ten seconds of the narration and plays it.
    fn voice_sample(&self) {
        let Some(job) = self.voice_job() else { return };
        if self.voice.borrow().sample_busy {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut ui = self.voice.borrow_mut();
            ui.sample_busy = true;
            ui.cancel = Some(Arc::clone(&cancel));
            ui.status = format!(
                "Converting {SAMPLE_SECONDS:.0} seconds of your narration (about {} credits)…",
                (SAMPLE_SECONDS / 60.0 * CREDITS_PER_MINUTE).ceil()
            );
            ui.status_error = false;
        }
        self.sync_voice();
        let id = self.id;
        std::thread::spawn(move || {
            let result = snaptern_voice::replace::sample(
                &job.project,
                job.tracks,
                &job.request,
                &job.client,
                job.subscription.as_ref(),
                &cancel,
            );
            super::post(id, move |e| {
                {
                    let mut ui = e.voice.borrow_mut();
                    ui.sample_busy = false;
                    ui.cancel = None;
                }
                match result {
                    Ok(path) => {
                        e.voice_status(
                            format!("Playing a sample of {}.", job.request.voice_name),
                            false,
                        );
                        e.play_sample(path);
                    }
                    Err(VoiceError::Cancelled) => e.voice_status("", false),
                    Err(err) => e.voice_status(sentence(&err.to_string()), true),
                }
            });
        });
    }

    /// Plays a converted sample through the preview's sound output.
    fn play_sample(&self, path: PathBuf) {
        self.pause();
        let mut audio = self.audio.borrow_mut();
        if audio.is_none() {
            *audio = super::audio::Output::open();
        }
        let Some(out) = audio.as_ref() else {
            drop(audio);
            self.voice_status("No sound output is available to play the sample.", true);
            return;
        };
        let generation = out.ring.start(Instant::now() + super::AUDIO_LEAD);
        out.ring.set_muted(false);
        out.resume();
        super::audio::feed_mixed(
            Arc::clone(&out.ring),
            generation,
            Some(path),
            vec![(0.0, SAMPLE_SECONDS * 3.0, 1.0)],
            1.0,
            None,
        );
    }

    /// Converts the speech and puts the new voice in the project (one undoable step).
    fn voice_replace(&self) {
        let Some(job) = self.voice_job() else { return };
        if self.voice.borrow().state != READY {
            return;
        }
        self.pause();
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut ui = self.voice.borrow_mut();
            ui.state = WORKING;
            ui.progress = Some(0.0);
            ui.cancel = Some(Arc::clone(&cancel));
            ui.status = "Uploading the speech…".into();
            ui.status_error = false;
        }
        self.sync_voice();
        let id = self.id;
        std::thread::spawn(move || {
            let mut last = Instant::now() - Duration::from_secs(1);
            let result = snaptern_voice::replace::replace(
                &job.project,
                job.tracks,
                &job.request,
                &job.client,
                job.subscription.as_ref(),
                &cancel,
                &mut |p| {
                    let (fraction, text) = match p {
                        Progress::Converting { done, total } => (
                            0.9 * done as f32 / total.max(1) as f32,
                            format!("Converting the speech: {done} of {total} pieces done…"),
                        ),
                        Progress::Assembling(f) => (
                            0.9 + 0.1 * f.clamp(0.0, 1.0),
                            "Putting the new voice in place…".to_string(),
                        ),
                    };
                    if last.elapsed() >= Duration::from_millis(150) {
                        last = Instant::now();
                        super::post(id, move |e| {
                            {
                                let mut ui = e.voice.borrow_mut();
                                if ui.state != WORKING {
                                    return;
                                }
                                ui.progress = Some(fraction);
                                ui.status = text;
                            }
                            e.sync_voice();
                        });
                    }
                },
            );
            super::post(id, move |e| e.voice_converted(result));
        });
    }

    fn voice_converted(&self, result: Result<VoiceReplacement, VoiceError>) {
        {
            let mut ui = self.voice.borrow_mut();
            ui.state = READY;
            ui.progress = None;
            ui.cancel = None;
        }
        match result {
            Ok(replacement) => {
                let name = replacement.voice_name.clone();
                self.sound_edit("voice", |p| {
                    p.soundtrack.voice = Some(replacement);
                    true
                });
                self.voice_status("", false);
                self.window.set_voice_sheet_open(false);
                self.toast(&format!(
                    "The narration now speaks as {name}: switch back in the Audio tab"
                ));
            }
            Err(VoiceError::Cancelled) => self.voice_status(
                "Stopped. Pieces converted so far are kept and aren't paid for again.",
                false,
            ),
            Err(err) => {
                let mut text = sentence(&err.to_string());
                if let VoiceError::Api(api) = &err
                    && api.maybe_charged()
                {
                    text.push_str(
                        " ElevenLabs may have charged for the piece that timed out; it isn't \
                         sent again until you press Convert.",
                    );
                }
                text.push_str(
                    " Pieces converted so far are kept, so trying again converts only the rest.",
                );
                self.voice_status(text, true);
            }
        }
    }

    fn voice_cancel(&self) {
        if let Some(cancel) = self.voice.borrow_mut().cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    fn voice_remove(&self) {
        self.sound_edit("voice-remove", |p| p.soundtrack.voice.take().is_some());
        self.toast("Back to your own voice (Undo brings the new one back)");
    }

    fn voice_settings(&self) {
        self.window.set_voice_sheet_open(false);
        crate::settings_window::open_page(&self.app, crate::settings_window::VOICE_PAGE);
    }
}

struct VoiceJob {
    project: snaptern_core::video::VideoProject,
    tracks: Tracks,
    request: Request,
    client: Arc<Client>,
    subscription: Option<Subscription>,
}

/// Demo states for `--screenshots`: a converted voice in the inspector and the sheet with
/// voices of a Creator account (no network).
pub(super) fn demo(editor: &Editor, track: PathBuf) {
    {
        let mut st = editor.state.borrow_mut();
        let p = &mut st.project;
        p.soundtrack.voice = Some(VoiceReplacement {
            voice_id: "demo-aria".into(),
            voice_name: "Aria".into(),
            model: DEFAULT_MODEL.into(),
            chunks: vec![
                snaptern_core::voice::VoiceChunk {
                    start: 0.6,
                    end: 4.1,
                    file: PathBuf::new(),
                },
                snaptern_core::voice::VoiceChunk {
                    start: 5.0,
                    end: 9.4,
                    file: PathBuf::new(),
                },
            ],
            track,
            plan: "creator".into(),
            ..VoiceReplacement::default()
        });
    }
    let voice = |id: &str, name: &str, detail: &str| Voice {
        id: id.into(),
        name: name.into(),
        category: "premade".into(),
        detail: detail.into(),
    };
    let mut ui = editor.voice.borrow_mut();
    ui.state = READY;
    ui.voices = vec![
        voice(
            "demo-aria",
            "Aria",
            "American · female · middle-aged · narration",
        ),
        voice(
            "demo-roger",
            "Roger",
            "American · male · middle-aged · conversational",
        ),
        voice(
            "demo-alice",
            "Alice",
            "British · female · middle-aged · news",
        ),
        voice("demo-my-voice", "My Studio Voice", "Cloned"),
    ];
    ui.current = Some(1);
    ui.subscription = Some(Subscription {
        tier: "creator".into(),
        used: 18_800,
        limit: 100_000,
    });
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
    on!(on_voice_open, |e| e.voice_open());
    on!(on_voice_remove, |e| e.voice_remove());
    on!(on_voice_select, |e, index| e.voice_select(index));
    on!(on_voice_noise, |e, on| e.voice_noise(on));
    on!(on_voice_sample, |e| e.voice_sample());
    on!(on_voice_replace, |e| e.voice_replace());
    on!(on_voice_cancel, |e| e.voice_cancel());
    on!(on_voice_settings, |e| e.voice_settings());
    on!(on_voice_sheet_closed, |e| e.voice_cancel());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_say_what_is_uploaded_and_paid() {
        let plan = snaptern_voice::Plan {
            chunks: vec![(0.0, 30.0), (40.0, 100.0)],
            cached: 1,
            upload_seconds: 60.0,
            credits: 1000,
        };
        let sub = Subscription {
            tier: "starter".into(),
            used: 29_500,
            limit: 30_000,
        };
        assert_eq!(
            estimate(&plan, Some(&sub)),
            "Uploads 1:00 of speech in 1 piece, about 1,000 credits (1 converted before). \
             500 credits left on your account. That may not be enough."
        );
        let done = snaptern_voice::Plan {
            cached: 2,
            upload_seconds: 0.0,
            credits: 0,
            ..plan
        };
        assert!(estimate(&done, None).starts_with("All 2 pieces"));
        assert_eq!(sentence("the key was refused"), "The key was refused.");
    }
}
