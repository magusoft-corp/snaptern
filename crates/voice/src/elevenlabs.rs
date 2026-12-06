//! The ElevenLabs API, only what Snaptern uses: the account's voices, its plan and credits, and
//! the voice changer. Every request goes to `https://api.elevenlabs.io` (no redirects) with the
//! key in the `xi-api-key` header; nothing is sent unless the user asked for it.

use crate::key::ApiKey;
use serde_json::Value;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const BASE: &str = "https://api.elevenlabs.io";
const USER_AGENT: &str = concat!("Snaptern/", env!("CARGO_PKG_VERSION"));
/// The voice changer model that speaks 29 languages.
pub const DEFAULT_MODEL: &str = "eleven_multilingual_sts_v2";
/// Largest answer read: a converted piece of two minutes is a few MB.
const MAX_AUDIO: u64 = 200 << 20;
const MAX_JSON: u64 = 8 << 20;
/// Attempts for a request the service turned away because it was busy (429, 5xx).
const ATTEMPTS: u32 = 4;

/// A voice on the user's account.
#[derive(Debug, Clone, PartialEq)]
pub struct Voice {
    pub id: String,
    pub name: String,
    /// `premade`, `cloned`, `generated`, `professional`…
    pub category: String,
    /// "American · young · narration": the voice's labels.
    pub detail: String,
}

/// The account's plan and credits.
#[derive(Debug, Clone, PartialEq)]
pub struct Subscription {
    /// `free`, `starter`, `creator`, `pro`, `scale_…`, `enterprise`…
    pub tier: String,
    pub used: u64,
    pub limit: u64,
}

impl Subscription {
    pub fn remaining(&self) -> u64 {
        self.limit.saturating_sub(self.used)
    }

    /// The best sound the plan may download: WAV at 44.1 kHz from Pro up, 192 kbps MP3 on
    /// Creator, else 128 kbps MP3.
    pub fn output_format(&self) -> OutputFormat {
        let tier = self.tier.to_ascii_lowercase();
        if ["pro", "scale", "business", "growing_business", "enterprise"]
            .iter()
            .any(|t| tier.starts_with(t))
        {
            OutputFormat::Wav44
        } else if tier.starts_with("creator") {
            OutputFormat::Mp3High
        } else {
            OutputFormat::Mp3
        }
    }
}

/// Format of the converted sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputFormat {
    /// 128 kbps MP3, every plan.
    #[default]
    Mp3,
    /// 192 kbps MP3, Creator and up.
    Mp3High,
    /// 16-bit WAV at 44.1 kHz, Pro and up.
    Wav44,
}

impl OutputFormat {
    pub fn id(self) -> &'static str {
        match self {
            OutputFormat::Mp3 => "mp3_44100_128",
            OutputFormat::Mp3High => "mp3_44100_192",
            OutputFormat::Wav44 => "wav_44100",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            OutputFormat::Wav44 => "wav",
            _ => "mp3",
        }
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ApiError {
    #[error("ElevenLabs didn't accept the API key. Check it in Settings › Voice.")]
    Unauthorized,
    #[error("the API key may not do this ({0}). Allow Voice Changer and Voices for the key.")]
    Forbidden(String),
    #[error("not enough ElevenLabs credits: {0}")]
    NoCredits(String),
    #[error("ElevenLabs is busy. Try again in a minute.")]
    Busy,
    #[error("ElevenLabs refused the request: {0}")]
    Rejected(String),
    #[error("ElevenLabs couldn't be reached: {0}")]
    Network(String),
    #[error("cancelled")]
    Cancelled,
}

impl ApiError {
    /// The request reached the service and may have been charged: a timeout or a dropped
    /// connection while waiting for the answer. Such a request is not sent again by itself.
    pub fn maybe_charged(&self) -> bool {
        matches!(self, ApiError::Network(m) if m.contains("timed out") || m.contains("timeout"))
    }
}

/// A voice changer request.
#[derive(Debug, Clone)]
pub struct Convert<'a> {
    pub voice_id: &'a str,
    pub model: &'a str,
    pub remove_noise: bool,
    pub format: OutputFormat,
    /// WAV of the speech.
    pub audio: &'a [u8],
}

pub struct Client {
    key: ApiKey,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(key: ApiKey) -> Client {
        let agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(20)))
            // Converting two minutes of speech takes a while before the first byte.
            .timeout_recv_response(Some(Duration::from_secs(240)))
            .timeout_per_read(Some(Duration::from_secs(60)))
            .max_redirects(0)
            .http_status_as_error(false)
            .user_agent(USER_AGENT)
            .build()
            .into();
        Client { key, agent }
    }

    fn get_json(&self, path: &str) -> Result<Value, ApiError> {
        self.retrying(&AtomicBool::new(false), || {
            self.agent
                .get(format!("{BASE}{path}"))
                .header("xi-api-key", self.key.expose())
                .header("Accept", "application/json")
                .call()
        })
        .and_then(|mut r| {
            let body = r
                .body_mut()
                .with_config()
                .limit(MAX_JSON)
                .read_to_vec()
                .map_err(|e| ApiError::Network(e.to_string()))?;
            serde_json::from_slice(&body).map_err(|e| ApiError::Network(e.to_string()))
        })
    }

    /// The plan and credits of the account (needs the key's "User: read" permission).
    pub fn subscription(&self) -> Result<Subscription, ApiError> {
        parse_subscription(&self.get_json("/v1/user/subscription")?)
            .ok_or_else(|| ApiError::Network("unexpected answer".into()))
    }

    /// Every voice on the account, by name.
    pub fn voices(&self) -> Result<Vec<Voice>, ApiError> {
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        for _ in 0..50 {
            let mut path = "/v2/voices?page_size=100&include_total_count=false".to_string();
            if let Some(t) = &token {
                path.push_str("&next_page_token=");
                path.push_str(&encode(t));
            }
            let page = self.get_json(&path)?;
            out.extend(parse_voices(&page));
            token = page["next_page_token"]
                .as_str()
                .filter(|t| !t.is_empty() && page["has_more"].as_bool() != Some(false))
                .map(str::to_string);
            if token.is_none() {
                break;
            }
        }
        out.sort_by_key(|v| v.name.to_lowercase());
        Ok(out)
    }

    /// The speech in `req.audio` spoken by another voice, in `req.format`. A request the
    /// service may have charged for is never repeated here.
    pub fn convert(&self, req: &Convert, cancel: &AtomicBool) -> Result<Vec<u8>, ApiError> {
        let boundary = format!("snaptern-{}", unique());
        let mut fields = vec![("model_id", req.model.to_string())];
        if req.remove_noise {
            fields.push(("remove_background_noise", "true".into()));
        }
        let body = multipart(&boundary, &fields, ("audio", "speech.wav", req.audio));
        let url = format!(
            "{BASE}/v1/voice-changer/{}?output_format={}",
            encode(req.voice_id),
            req.format.id()
        );
        let mut response = self.retrying(cancel, || {
            self.agent
                .post(&url)
                .header("xi-api-key", self.key.expose())
                .header(
                    "Content-Type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .header("Accept", "audio/*")
                .send(&body[..])
        })?;
        let mut audio = Vec::new();
        let mut reader = response.body_mut().with_config().limit(MAX_AUDIO).reader();
        let mut buf = [0u8; 64 << 10];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(ApiError::Cancelled);
            }
            let n = reader
                .read(&mut buf)
                .map_err(|e| ApiError::Network(e.to_string()))?;
            if n == 0 {
                break;
            }
            audio.extend_from_slice(&buf[..n]);
        }
        if audio.len() < 64 {
            return Err(ApiError::Network("the answer had no sound".into()));
        }
        Ok(audio)
    }

    /// Sends `request`, again after a pause when the service is busy (429, 5xx, honouring
    /// `Retry-After`); a 2xx answer is returned, anything else becomes an [`ApiError`].
    fn retrying(
        &self,
        cancel: &AtomicBool,
        request: impl Fn() -> Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<ureq::http::Response<ureq::Body>, ApiError> {
        let mut wait = Duration::from_secs(2);
        for attempt in 1..=ATTEMPTS {
            if cancel.load(Ordering::Relaxed) {
                return Err(ApiError::Cancelled);
            }
            let mut response = request().map_err(|e| ApiError::Network(e.to_string()))?;
            let status = response.status().as_u16();
            if (200..300).contains(&status) {
                return Ok(response);
            }
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(Duration::from_secs);
            let body = response
                .body_mut()
                .with_config()
                .limit(1 << 20)
                .read_to_vec()
                .unwrap_or_default();
            let busy = status == 429 || status >= 500;
            if busy && attempt < ATTEMPTS && !is_quota(&body) {
                let pause = retry_after.unwrap_or(wait).min(Duration::from_secs(60));
                log::info!("ElevenLabs answered {status}; trying again in {pause:?}");
                sleep_unless(cancel, pause)?;
                wait *= 2;
                continue;
            }
            return Err(api_error(status, &body));
        }
        Err(ApiError::Busy)
    }
}

fn sleep_unless(cancel: &AtomicBool, pause: Duration) -> Result<(), ApiError> {
    let end = std::time::Instant::now() + pause;
    while std::time::Instant::now() < end {
        if cancel.load(Ordering::Relaxed) {
            return Err(ApiError::Cancelled);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

fn unique() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{nanos:x}{:x}", std::process::id())
}

/// Percent-encodes everything but unreserved characters.
fn encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A `multipart/form-data` body with text `fields` and one file part.
fn multipart(boundary: &str, fields: &[(&str, String)], file: (&str, &str, &[u8])) -> Vec<u8> {
    let mut body = Vec::with_capacity(file.2.len() + 512);
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    let (name, filename, data) = file;
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; \
             filename=\"{filename}\"\r\nContent-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

/// `detail.status` of an ElevenLabs error says the credits ran out.
fn is_quota(body: &[u8]) -> bool {
    let text = String::from_utf8_lossy(body).to_ascii_lowercase();
    text.contains("quota_exceeded") || text.contains("insufficient")
}

/// The message in an ElevenLabs error body: `{"detail": {"status", "message"}}` or a list of
/// validation errors `{"detail": [{"msg"}]}`.
fn error_message(body: &[u8]) -> String {
    let Ok(json) = serde_json::from_slice::<Value>(body) else {
        return String::from_utf8_lossy(body).chars().take(200).collect();
    };
    let detail = &json["detail"];
    let text = detail["message"]
        .as_str()
        .or_else(|| detail.as_str())
        .or_else(|| detail[0]["msg"].as_str())
        .or_else(|| detail["status"].as_str())
        .unwrap_or_default();
    text.chars().take(300).collect()
}

fn api_error(status: u16, body: &[u8]) -> ApiError {
    let message = error_message(body);
    match status {
        401 => ApiError::Unauthorized,
        _ if is_quota(body) => ApiError::NoCredits(message),
        402 => ApiError::NoCredits(message),
        403 => ApiError::Forbidden(message),
        429 => ApiError::Busy,
        s if s >= 500 => ApiError::Busy,
        _ if message.is_empty() => ApiError::Rejected(format!("HTTP {status}")),
        _ => ApiError::Rejected(message),
    }
}

fn parse_subscription(json: &Value) -> Option<Subscription> {
    Some(Subscription {
        tier: json["tier"].as_str()?.to_string(),
        used: json["character_count"].as_u64().unwrap_or(0),
        limit: json["character_limit"].as_u64().unwrap_or(0),
    })
}

fn parse_voices(json: &Value) -> Vec<Voice> {
    json["voices"]
        .as_array()
        .map(|voices| {
            voices
                .iter()
                .filter_map(|v| {
                    let id = v["voice_id"].as_str()?.to_string();
                    let name = v["name"].as_str().unwrap_or(&id).trim().to_string();
                    let labels = v["labels"].as_object();
                    let detail = ["accent", "gender", "age", "use_case", "use case"]
                        .iter()
                        .filter_map(|k| labels?.get(*k)?.as_str())
                        .filter(|s| !s.is_empty())
                        .map(|s| s.replace('_', " "))
                        .collect::<Vec<_>>()
                        .join(" · ");
                    Some(Voice {
                        id,
                        name,
                        category: v["category"].as_str().unwrap_or_default().to_string(),
                        detail,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn voices_and_plans_are_read() {
        let page = json!({
            "voices": [
                {"voice_id": "abc", "name": "Rachel", "category": "premade",
                 "labels": {"accent": "american", "gender": "female", "use_case": "narration"}},
                {"voice_id": "def", "category": "cloned"},
                {"name": "no id"}
            ],
            "has_more": false,
            "next_page_token": null
        });
        let v = parse_voices(&page);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].detail, "american · female · narration");
        assert_eq!(v[1].name, "def");

        let sub = parse_subscription(&json!({
            "tier": "creator", "character_count": 1200, "character_limit": 100000
        }))
        .unwrap();
        assert_eq!(sub.remaining(), 98_800);
        assert_eq!(sub.output_format(), OutputFormat::Mp3High);
        let pro = Subscription {
            tier: "scale_2024_08_10".into(),
            used: 0,
            limit: 0,
        };
        assert_eq!(pro.output_format(), OutputFormat::Wav44);
        let free = Subscription {
            tier: "free".into(),
            ..pro
        };
        assert_eq!(free.output_format(), OutputFormat::Mp3);
    }

    #[test]
    fn errors_say_what_to_do() {
        assert_eq!(api_error(401, b"{}"), ApiError::Unauthorized);
        let quota =
            br#"{"detail":{"status":"quota_exceeded","message":"You have 10 credits left"}}"#;
        assert_eq!(
            api_error(400, quota),
            ApiError::NoCredits("You have 10 credits left".into())
        );
        assert!(is_quota(quota));
        assert_eq!(
            api_error(
                422,
                br#"{"detail":[{"loc":["body"],"msg":"field required"}]}"#
            ),
            ApiError::Rejected("field required".into())
        );
        assert_eq!(api_error(503, b""), ApiError::Busy);
        assert!(matches!(api_error(403, b"{}"), ApiError::Forbidden(_)));
        assert!(ApiError::Network("timed out reading response".into()).maybe_charged());
        assert!(!ApiError::Network("dns error".into()).maybe_charged());
    }

    #[test]
    fn uploads_are_multipart_and_ids_encoded() {
        let body = multipart(
            "B",
            &[("model_id", "m".into())],
            ("audio", "a.wav", b"RIFF"),
        );
        let text = String::from_utf8(body).unwrap();
        assert!(
            text.starts_with(
                "--B\r\nContent-Disposition: form-data; name=\"model_id\"\r\n\r\nm\r\n"
            )
        );
        assert!(text.contains(
            "name=\"audio\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFF\r\n--B--\r\n"
        ));
        assert_eq!(encode("a b/c"), "a%20b%2Fc");
    }
}
