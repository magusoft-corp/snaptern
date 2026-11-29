//! HTTPS requests for updates: the release JSON, the checksum list and the package.
//! Only GitHub hosts are contacted (redirects are checked hop by hop); the package is
//! streamed to disk while its SHA-256 is computed, so memory use stays small.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const USER_AGENT: &str = "Snaptern-update-check";
const MAX_REDIRECTS: usize = 5;
/// Packages are ~100–140 MB; refuse anything absurd when the size is unknown.
const MAX_PACKAGE: u64 = 1 << 30;

/// Hosts a release may be downloaded from: GitHub and its download CDN, over HTTPS.
/// `extra` is the origin (`scheme://host:port`) of a test or mirror feed set with
/// `SNAPTERN_UPDATE_URL`.
pub fn allowed(url: &str, extra: Option<&str>) -> bool {
    let Ok(uri) = url.parse::<ureq::http::Uri>() else {
        return false;
    };
    let (Some(scheme), Some(host)) = (uri.scheme_str(), uri.host()) else {
        return false;
    };
    if let Some(origin) = extra
        && origin_of(url).as_deref() == Some(origin)
    {
        return true;
    }
    let host = host.to_ascii_lowercase();
    scheme == "https"
        && uri.port_u16().is_none_or(|p| p == 443)
        && (host == "github.com"
            || host == "api.github.com"
            || host.ends_with(".githubusercontent.com"))
}

/// `scheme://authority` of a URL.
pub fn origin_of(url: &str) -> Option<String> {
    let uri = url.parse::<ureq::http::Uri>().ok()?;
    Some(format!(
        "{}://{}",
        uri.scheme_str()?,
        uri.authority()?.as_str().to_ascii_lowercase()
    ))
}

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

/// GET following redirects by hand, each hop checked with [`allowed`].
fn get(
    url: &str,
    accept: &str,
    timeout: Option<Duration>,
    extra: Option<&str>,
) -> Result<ureq::http::Response<ureq::Body>, String> {
    let agent = agent(timeout);
    let mut url = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        if !allowed(&url, extra) {
            return Err(format!("refusing to download from {url}"));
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

/// A redirect target relative to the URL it came from.
fn resolve(base: &str, location: &str) -> String {
    if location.contains("://") {
        return location.to_string();
    }
    match origin_of(base) {
        Some(origin) if location.starts_with('/') => format!("{origin}{location}"),
        Some(_) => format!("{}/{location}", base.rsplit_once('/').map_or(base, |b| b.0)),
        None => location.to_string(),
    }
}

/// A small response body (release JSON, checksum list) of at most `limit` bytes.
pub fn fetch_small(
    url: &str,
    accept: &str,
    limit: u64,
    extra: Option<&str>,
) -> Result<Vec<u8>, String> {
    let mut response = get(url, accept, Some(Duration::from_secs(20)), extra)?;
    response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

#[derive(Debug, PartialEq, Eq)]
pub enum DownloadError {
    Cancelled,
    Failed(String),
}

impl From<std::io::Error> for DownloadError {
    fn from(e: std::io::Error) -> Self {
        DownloadError::Failed(e.to_string())
    }
}

/// Streams `url` into `dest` (via `dest.part`) and checks it against `sha256`. `size` is
/// the size the release lists (0 = unknown); `progress(done, total)` is called often.
/// On any failure or cancel the partial file is removed and `dest` doesn't exist.
pub fn download(
    url: &str,
    dest: &Path,
    size: u64,
    sha256: &[u8; 32],
    extra: Option<&str>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), DownloadError> {
    let part = dest.with_extension("part");
    let result = download_to(url, &part, size, sha256, extra, cancel, progress);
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
    size: u64,
    sha256: &[u8; 32],
    extra: Option<&str>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), DownloadError> {
    let response =
        get(url, "application/octet-stream", None, extra).map_err(DownloadError::Failed)?;
    let total = match size {
        0 => response
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok()?.parse().ok())
            .unwrap_or(0),
        n => n,
    };
    let limit = if total > 0 { total } else { MAX_PACKAGE };
    let mut reader = response
        .into_body()
        .into_with_config()
        .limit(limit)
        .reader();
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
    if hash.finish().as_ref() != sha256 {
        return Err(DownloadError::Failed(
            "the download doesn't match its published checksum".into(),
        ));
    }
    file.sync_all()?;
    Ok(())
}

/// SHA-256 of a file on disk (to reuse a package downloaded earlier).
pub fn sha256_file(path: &Path) -> std::io::Result<[u8; 32]> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(hash.finish().as_ref());
    Ok(out)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::Arc;

    /// A tiny HTTP server: `routes` maps a path to (status line, extra headers, body).
    pub fn serve(routes: Vec<(&'static str, &'static str, String, Vec<u8>)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let routes = Arc::new(routes);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let routes = routes.clone();
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    let mut request = Vec::new();
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut buf) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => request.extend_from_slice(&buf[..n]),
                        }
                    }
                    let text = String::from_utf8_lossy(&request);
                    let path = text.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let (status, headers, body) = routes
                        .iter()
                        .find(|r| r.0 == path)
                        .map(|r| (r.1, r.2.clone(), r.3.clone()))
                        .unwrap_or(("404 Not Found", String::new(), Vec::new()));
                    let head = format!(
                        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                });
            }
        });
        base
    }

    fn digest(data: &[u8]) -> [u8; 32] {
        let mut out = [0u8; 32];
        out.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, data).as_ref());
        out
    }

    #[test]
    fn only_github_over_https() {
        assert!(allowed(
            "https://github.com/magusoft-corp/snaptern/releases/download/v1/x.zip",
            None
        ));
        assert!(allowed(
            "https://api.github.com/repos/a/b/releases/latest",
            None
        ));
        assert!(allowed(
            "https://objects.githubusercontent.com/github-production-release-asset/1",
            None
        ));
        assert!(allowed(
            "https://release-assets.githubusercontent.com/x",
            None
        ));
        assert!(allowed("https://GitHub.com/x", None));
        assert!(!allowed("http://github.com/x", None));
        assert!(!allowed("https://github.com:8443/x", None));
        assert!(!allowed("https://github.com.evil.example/x", None));
        assert!(!allowed("https://evilgithubusercontent.com/x", None));
        assert!(!allowed("https://githubusercontent.com.evil/x", None));
        assert!(!allowed("https://example.com/github.com", None));
        assert!(!allowed("file:///etc/passwd", None));
        assert!(!allowed("not a url", None));
        // A test feed set with SNAPTERN_UPDATE_URL: that exact origin only.
        let extra = origin_of("http://127.0.0.1:8080/latest").unwrap();
        assert_eq!(extra, "http://127.0.0.1:8080");
        assert!(allowed("http://127.0.0.1:8080/pkg.tar.gz", Some(&extra)));
        assert!(!allowed("http://127.0.0.1:8081/pkg.tar.gz", Some(&extra)));
        assert!(!allowed("http://localhost:8080/pkg.tar.gz", Some(&extra)));
    }

    #[test]
    fn resolves_redirects() {
        assert_eq!(
            resolve(
                "https://github.com/a/b",
                "https://x.githubusercontent.com/c"
            ),
            "https://x.githubusercontent.com/c"
        );
        assert_eq!(
            resolve("https://github.com/a/b", "/c/d"),
            "https://github.com/c/d"
        );
        assert_eq!(
            resolve("https://github.com/a/b", "c"),
            "https://github.com/a/c"
        );
    }

    #[test]
    fn downloads_and_verifies() {
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let base = serve(vec![
            ("/pkg", "200 OK", String::new(), data.clone()),
            (
                "/moved",
                "302 Found",
                "Location: /pkg\r\n".into(),
                Vec::new(),
            ),
            (
                "/away",
                "302 Found",
                "Location: http://10.0.0.1/pkg\r\n".into(),
                Vec::new(),
            ),
        ]);
        let extra = origin_of(&base);
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("pkg.tar.gz");
        let cancel = AtomicBool::new(false);
        let mut seen = (0, 0);
        let sum = digest(&data);
        download(
            &format!("{base}/moved"),
            &dest,
            data.len() as u64,
            &sum,
            extra.as_deref(),
            &cancel,
            &mut |d, t| seen = (d, t),
        )
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), data);
        assert_eq!(seen, (data.len() as u64, data.len() as u64));
        assert_eq!(sha256_file(&dest).unwrap(), sum);
        assert!(!dest.with_extension("part").exists());

        // Wrong checksum: refused, nothing left behind.
        let bad = tmp.path().join("bad.tar.gz");
        let err = download(
            &format!("{base}/pkg"),
            &bad,
            0,
            &[0u8; 32],
            extra.as_deref(),
            &cancel,
            &mut |_, _| {},
        );
        assert!(matches!(err, Err(DownloadError::Failed(m)) if m.contains("checksum")));
        assert!(!bad.exists() && !bad.with_extension("part").exists());

        // A redirect to a host that isn't allowed.
        let err = download(
            &format!("{base}/away"),
            &bad,
            0,
            &sum,
            extra.as_deref(),
            &cancel,
            &mut |_, _| {},
        );
        assert!(matches!(err, Err(DownloadError::Failed(m)) if m.contains("refusing")));
        // Not on the allow list at all.
        let err = download(
            &format!("{base}/pkg"),
            &bad,
            0,
            &sum,
            None,
            &cancel,
            &mut |_, _| {},
        );
        assert!(matches!(err, Err(DownloadError::Failed(m)) if m.contains("refusing")));

        // The release lists a different size than the server sends.
        let err = download(
            &format!("{base}/pkg"),
            &bad,
            data.len() as u64 + 10,
            &sum,
            extra.as_deref(),
            &cancel,
            &mut |_, _| {},
        );
        assert!(matches!(err, Err(DownloadError::Failed(_))));

        // Cancelled.
        let cancel = AtomicBool::new(true);
        let err = download(
            &format!("{base}/pkg"),
            &bad,
            0,
            &sum,
            extra.as_deref(),
            &cancel,
            &mut |_, _| {},
        );
        assert_eq!(err, Err(DownloadError::Cancelled));
        assert!(!bad.with_extension("part").exists());
    }
}
