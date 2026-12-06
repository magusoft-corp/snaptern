//! The narration of a recording in another voice, with the user's ElevenLabs account. The key
//! comes from `SNAPTERN_ELEVENLABS_API_KEY` / `ELEVENLABS_API_KEY`, else from the key saved in
//! Snaptern's settings (the system credential store); it is never a parameter, so it can't
//! end up in an agent's transcript or the process list.

use anyhow::{Context, anyhow, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use snaptern_core::video::VideoProject;
use snaptern_voice::{Client, DEFAULT_MODEL, Request, Subscription, Tracks, key};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

fn client() -> anyhow::Result<Client> {
    let (key, _) = key::load().ok_or_else(|| {
        anyhow!(
            "no ElevenLabs API key: set SNAPTERN_ELEVENLABS_API_KEY (or ELEVENLABS_API_KEY), or \
             add the key in Snaptern's Settings › Voice"
        )
    })?;
    Ok(Client::new(key))
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VoiceEntry {
    pub id: String,
    pub name: String,
    /// `premade`, `cloned`, `generated`, `professional`…
    pub category: String,
    /// Accent, gender, age and use from the voice's labels.
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VoicesResult {
    pub voices: Vec<VoiceEntry>,
    /// The account's plan (`free`, `creator`…), when the key may read it.
    pub plan: Option<String>,
    pub credits_left: Option<u64>,
}

/// The voices on the ElevenLabs account (sends the key to api.elevenlabs.io).
pub fn list_voices() -> anyhow::Result<VoicesResult> {
    let client = client()?;
    let voices = client.voices()?;
    let sub = client.subscription().ok();
    Ok(VoicesResult {
        voices: voices
            .into_iter()
            .map(|v| VoiceEntry {
                id: v.id,
                name: v.name,
                category: v.category,
                detail: v.detail,
            })
            .collect(),
        plan: sub.as_ref().map(|s| s.tier.clone()),
        credits_left: sub.as_ref().map(Subscription::remaining),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReplaceVoiceParams {
    /// The recording.
    pub input: PathBuf,
    /// Voice id or name on the ElevenLabs account (see list_voices).
    pub voice: String,
    /// Remove background noise from the speech before converting it.
    #[serde(default)]
    pub remove_noise: bool,
    /// Upload the speech to ElevenLabs and spend credits. Without it nothing is sent: the
    /// result says how much speech would be uploaded and what it costs. Ask the user first.
    #[serde(default)]
    pub confirm_upload: bool,
    /// The video with the new voice (.mp4); default: next to the agent outputs.
    #[serde(default)]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReplaceVoiceResult {
    /// The video with the new voice; `None` when nothing was uploaded.
    pub output: Option<PathBuf>,
    pub voice: String,
    /// Pieces of speech (each one request).
    pub pieces: usize,
    /// Pieces converted before, which cost nothing.
    pub cached_pieces: usize,
    /// Seconds of speech uploaded (or that would be).
    pub upload_seconds: f64,
    /// Credits that costs (estimate: 1,000 per minute).
    pub estimated_credits: u64,
    pub plan: Option<String>,
    pub credits_left: Option<u64>,
    /// Licence problem with the new voice (the free plan allows no commercial use).
    pub warning: Option<String>,
    pub uploaded: bool,
}

/// Converts the speech of `input` into another voice and writes the video with it. The
/// computer's sound, clicks and pauses keep the recorded sound; only speech is uploaded.
pub fn replace_voice(params: &ReplaceVoiceParams) -> anyhow::Result<ReplaceVoiceResult> {
    if !params.input.is_file() {
        bail!("{} does not exist", params.input.display());
    }
    let info = snaptern_media::probe(&params.input)
        .with_context(|| format!("could not read {}", params.input.display()))?;
    if !info.has_audio {
        bail!("{} has no sound", params.input.display());
    }
    let client = client()?;
    let voices = client.voices()?;
    let wanted = params.voice.trim();
    let voice = voices
        .iter()
        .find(|v| v.id == wanted)
        .or_else(|| voices.iter().find(|v| v.name.eq_ignore_ascii_case(wanted)))
        .ok_or_else(|| anyhow!("no voice {wanted:?} on the account: see list_voices"))?;
    let sub = client.subscription().ok();
    let mut project =
        VideoProject::new(params.input.clone(), info.duration, info.width, info.height);
    project.speech = Some(crate::video_ops::detect_speech(
        &params.input,
        info.duration,
    )?);
    let tracks = Tracks::of(&info);
    let request = Request {
        voice_id: voice.id.clone(),
        voice_name: voice.name.clone(),
        model: DEFAULT_MODEL.into(),
        remove_noise: params.remove_noise,
    };
    let plan = snaptern_voice::replace::plan(&project, tracks, &request)?;
    let mut result = ReplaceVoiceResult {
        output: None,
        voice: voice.name.clone(),
        pieces: plan.chunks.len(),
        cached_pieces: plan.cached,
        upload_seconds: plan.upload_seconds,
        estimated_credits: plan.credits,
        plan: sub.as_ref().map(|s| s.tier.clone()),
        credits_left: sub.as_ref().map(Subscription::remaining),
        warning: None,
        uploaded: false,
    };
    if !params.confirm_upload {
        return Ok(result);
    }
    let cancel = AtomicBool::new(false);
    let replacement = snaptern_voice::replace::replace(
        &project,
        tracks,
        &request,
        &client,
        sub.as_ref(),
        &cancel,
        &mut |_| {},
    )?;
    let stem = params
        .input
        .file_stem()
        .map_or("video".into(), |s| s.to_string_lossy().into_owned());
    let output = crate::output_path(params.output.as_deref(), &format!("{stem}-voice"), "mp4")?;
    snaptern_media::voice_track::mux_sound(
        &params.input,
        &replacement.track,
        info.duration,
        &output,
        &mut |_| true,
    )?;
    result.warning = replacement.warning();
    result.output = Some(output);
    result.uploaded = true;
    Ok(result)
}
