//! HTTPS for the video editor's opt-in online features: the speech model download (pinned
//! Hugging Face files, checked against their SHA-256) and the free music search (Openverse).
//! Nothing here runs unless the user asks for it. Redirects are followed by hand so every
//! hop is checked against the caller's host rule; downloads stream to disk.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const USER_AGENT: &str = concat!("Snaptern/", env!("CARGO_PKG_VERSION"));
const MAX_REDIRECTS: usize = 6;

/// Which hosts a request may reach (always over HTTPS on the default port).
#[derive(Clone, Copy)]
pub enum Hosts {
    /// These hosts and their subdomains.
    Only(&'static [&'static str]),
    /// Any host: a file the user picked whose address came from a search result.
    Any,
}

impl Hosts {
    pub fn allows(self, url: &str) -> bool {
        let Ok(uri) = url.parse::<ureq::http::Uri>() else {
            return false;
        };
        let (Some("https"), Some(host)) = (uri.scheme_str(), uri.host()) else {
            return false;
        };
        if uri.port_u16().is_some_and(|p| p != 443) {
            return false;
        }
        let host = host.to_ascii_lowercase();
        match self {
            Hosts::Any => true,
            Hosts::Only(list) => list
                .iter()
                .any(|h| host == *h || host.ends_with(&format!(".{h}"))),
        }
    }
}

/// Hugging Face and its download CDNs.
pub const MODEL_HOSTS: Hosts = Hosts::Only(&["huggingface.co", "hf.co"]);
/// The Openverse API.
pub const OPENVERSE_HOSTS: Hosts = Hosts::Only(&["api.openverse.org"]);

fn agent(timeout: Option<Duration>) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(timeout)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_per_read(Some(Duration::from_secs(30)))
        .max_redirects(0)
        .user_agent(USER_AGENT)
        .build()
        .into()
}

fn resolve(base: &str, location: &str) -> String {
    if location.contains("://") {
        return location.to_string();
    }
    let Ok(uri) = base.parse::<ureq::http::Uri>() else {
        return location.to_string();
    };
    let origin = format!(
        "{}://{}",
        uri.scheme_str().unwrap_or("https"),
        uri.authority().map_or("", |a| a.as_str())
    );
    if location.starts_with('/') {
        format!("{origin}{location}")
    } else {
        format!("{}/{location}", base.rsplit_once('/').map_or(base, |b| b.0))
    }
}

fn get(
    url: &str,
    accept: &str,
    hosts: Hosts,
    timeout: Option<Duration>,
) -> Result<ureq::http::Response<ureq::Body>, String> {
    let agent = agent(timeout);
    let mut url = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        if !hosts.allows(&url) {
            return Err(format!("refusing to connect to {url}"));
        }
        let response = agent
            .get(&url)
            .header("Accept", accept)
            .call()
            .map_err(|e| e.to_string())?;
        if !response.status().is_redirection() {
            return Ok(response);
        }
        let location = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .ok_or("redirect without a location")?;
        url = resolve(&url, location);
    }
    Err("too many redirects".into())
}

/// A JSON response of at most 2 MB.
pub fn get_json(url: &str, hosts: Hosts) -> Result<serde_json::Value, String> {
    let mut response = get(
        url,
        "application/json",
        hosts,
        Some(Duration::from_secs(20)),
    )?;
    let body = response
        .body_mut()
        .with_config()
        .limit(2 << 20)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    serde_json::from_slice(&body).map_err(|e| e.to_string())
}

#[derive(Debug, PartialEq, Eq)]
pub enum DownloadError {
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DownloadError::Cancelled => f.write_str("cancelled"),
            DownloadError::Failed(e) => f.write_str(e),
        }
    }
}

impl From<std::io::Error> for DownloadError {
    fn from(e: std::io::Error) -> Self {
        DownloadError::Failed(e.to_string())
    }
}

/// What a download must be.
pub struct Expect<'a> {
    /// Exact size in bytes (0 = take the server's length, at most `limit`).
    pub size: u64,
    pub limit: u64,
    pub sha256: Option<&'a str>,
}

/// Streams `url` into `dest` (through `dest.part`); on any failure or cancel the partial
/// file is removed and `dest` is untouched. `progress(done, total)` is called often.
pub fn download(
    url: &str,
    dest: &Path,
    hosts: Hosts,
    expect: &Expect,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), DownloadError> {
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let part = std::path::PathBuf::from(part);
    let result = download_to(url, &part, hosts, expect, cancel, progress);
    match result {
        Ok(()) => std::fs::rename(&part, dest).map_err(DownloadError::from),
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

fn download_to(
    url: &str,
    part: &Path,
    hosts: Hosts,
    expect: &Expect,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), DownloadError> {
    let response = get(url, "*/*", hosts, None).map_err(DownloadError::Failed)?;
    if !response.status().is_success() {
        return Err(DownloadError::Failed(format!(
            "the server answered {}",
            response.status()
        )));
    }
    let total = match expect.size {
        0 => response
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok()?.parse().ok())
            .unwrap_or(0),
        n => n,
    };
    if total > expect.limit {
        return Err(DownloadError::Failed("the file is too large".into()));
    }
    let limit = if total > 0 { total } else { expect.limit };
    let mut reader = response
        .into_body()
        .into_with_config()
        .limit(limit)
        .reader();
    if let Some(dir) = part.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = std::fs::File::create(part)?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(DownloadError::Cancelled);
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        file.write_all(&buf[..n])?;
        done += n as u64;
        progress(done, total);
    }
    if total > 0 && done != total {
        return Err(DownloadError::Failed(format!(
            "the download stopped after {done} of {total} bytes"
        )));
    }
    if let Some(want) = expect.sha256 {
        let got: String = hash
            .finish()
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if !got.eq_ignore_ascii_case(want) {
            return Err(DownloadError::Failed(
                "the download doesn't match its published checksum".into(),
            ));
        }
    }
    file.sync_all()?;
    Ok(())
}

/// `q` with everything but unreserved characters percent-encoded.
pub fn encode_query(q: &str) -> String {
    q.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_rules() {
        assert!(MODEL_HOSTS.allows("https://huggingface.co/a/resolve/x/f.onnx"));
        assert!(MODEL_HOSTS.allows("https://cas-bridge.xethub.hf.co/x"));
        assert!(MODEL_HOSTS.allows("https://cdn-lfs-us-1.hf.co/x"));
        assert!(!MODEL_HOSTS.allows("http://huggingface.co/x"), "https only");
        assert!(!MODEL_HOSTS.allows("https://huggingface.co.evil.example/x"));
        assert!(!MODEL_HOSTS.allows("https://huggingface.co:8443/x"));
        assert!(OPENVERSE_HOSTS.allows("https://api.openverse.org/v1/audio/?q=x"));
        assert!(!OPENVERSE_HOSTS.allows("https://openverse.org.example/"));
        assert!(Hosts::Any.allows("https://prod-1.storage.jamendo.com/?trackid=1"));
        assert!(!Hosts::Any.allows("http://prod-1.storage.jamendo.com/"));
        assert!(!Hosts::Any.allows("file:///etc/passwd"));
    }

    #[test]
    fn redirects_and_queries() {
        assert_eq!(
            resolve("https://huggingface.co/a/b", "/c/d"),
            "https://huggingface.co/c/d"
        );
        assert_eq!(
            resolve("https://huggingface.co/a/b", "https://cdn.hf.co/x"),
            "https://cdn.hf.co/x"
        );
        assert_eq!(
            encode_query("calm piano & café"),
            "calm+piano+%26+caf%C3%A9"
        );
    }

    /// `cargo test -p snaptern -- --ignored online::tests`
    #[test]
    #[ignore = "downloads from Hugging Face"]
    fn downloads_a_pinned_model_file() {
        let file = snaptern_ml::PARAKEET_FILES
            .iter()
            .min_by_key(|f| f.size)
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join(file.name);
        let expect = Expect {
            size: file.size,
            limit: file.size,
            sha256: Some(file.sha256),
        };
        let mut calls = 0;
        let cancel = AtomicBool::new(false);
        download(
            file.url,
            &dest,
            MODEL_HOSTS,
            &expect,
            &cancel,
            &mut |_, _| calls += 1,
        )
        .unwrap();
        assert_eq!(std::fs::metadata(&dest).unwrap().len(), file.size);
        assert!(calls > 0);

        let bad = dir.path().join("bad");
        let wrong = Expect {
            sha256: Some("00"),
            ..expect
        };
        let result = download(file.url, &bad, MODEL_HOSTS, &wrong, &cancel, &mut |_, _| {});
        assert!(
            matches!(result, Err(DownloadError::Failed(_))),
            "{result:?}"
        );
        assert!(!bad.exists() && !dir.path().join("bad.part").exists());
    }
}
