//! The GitHub release JSON: version, release notes and downloadable files, and which file
//! belongs to this computer.

use serde::Deserialize;

pub const RELEASES_URL: &str = "https://github.com/magusoft-corp/snaptern/releases/latest";
/// Lines of release notes shown in the app.
const NOTES_LINES: usize = 6;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Release {
    /// Version without the leading `v`, e.g. `0.4.0`.
    pub version: String,
    /// The release page.
    pub url: String,
    /// The first lines of the release notes as plain text.
    pub notes: String,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Asset {
    pub name: String,
    #[serde(rename = "browser_download_url")]
    pub url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

/// Parses the GitHub "latest release" JSON; drafts and pre-releases are ignored.
pub fn parse_release(json: &[u8]) -> Result<Release, String> {
    let r: GithubRelease = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    if r.draft || r.prerelease {
        return Err(format!("{} is a draft or pre-release", r.tag_name));
    }
    let version = r.tag_name.trim().trim_start_matches(['v', 'V']).to_string();
    semver::Version::parse(&version).map_err(|e| format!("tag {}: {e}", r.tag_name))?;
    let url = if r.html_url.starts_with("https://") {
        r.html_url
    } else {
        RELEASES_URL.to_string()
    };
    Ok(Release {
        version,
        url,
        notes: plain_notes(r.body.as_deref().unwrap_or(""), NOTES_LINES),
        assets: r.assets,
    })
}

/// `true` when `latest` is a higher semantic version than `current`.
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (
        semver::Version::parse(latest.trim_start_matches('v')),
        semver::Version::parse(current.trim_start_matches('v')),
    ) {
        (Ok(l), Ok(c)) => l > c,
        _ => false,
    }
}

/// Release notes (GitHub Markdown) as at most `max` plain lines: no headings marks,
/// links, emphasis, HTML comments, "by @user in …" credits or the "Full Changelog" link.
pub fn plain_notes(markdown: &str, max: usize) -> String {
    let mut lines = Vec::new();
    let mut in_comment = false;
    for raw in markdown.lines() {
        let mut line = raw.trim().to_string();
        if in_comment {
            match line.find("-->") {
                Some(end) => {
                    line = line[end + 3..].trim().to_string();
                    in_comment = false;
                }
                None => continue,
            }
        }
        while let Some(start) = line.find("<!--") {
            match line[start..].find("-->") {
                Some(end) => line.replace_range(start..start + end + 3, ""),
                None => {
                    line.truncate(start);
                    in_comment = true;
                }
            }
        }
        let line = line.trim();
        if line.is_empty()
            || line.starts_with("**Full Changelog**")
            || line.starts_with("Full Changelog")
            || line.chars().all(|c| matches!(c, '-' | '=' | '*' | '_'))
        {
            continue;
        }
        let (bullet, text) = match line.strip_prefix("* ").or(line.strip_prefix("- ")) {
            Some(rest) => ("• ", rest),
            None => ("", line.trim_start_matches('#').trim()),
        };
        let mut text = strip_inline(text);
        // GitHub's generated notes: "feat: x by @someone in https://github.com/…/pull/1".
        if let Some(by) = text.rfind(" by @")
            && (text[by..].contains(" in http") || !text[by + 5..].contains(' '))
        {
            text.truncate(by);
        }
        if !text.is_empty() {
            lines.push(format!("{bullet}{text}"));
        }
        if lines.len() == max {
            break;
        }
    }
    lines.join("\n")
}

/// `[text](url)` → `text`, and no `**`, `__`, `` ` `` or `~~`.
fn strip_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        match (after.find("]("), after.find(']')) {
            (Some(close), Some(first)) if close == first => match after[close..].find(')') {
                Some(end) => {
                    out.push_str(&rest[..open]);
                    out.push_str(&after[..close]);
                    rest = &after[close + end + 1..];
                }
                None => break,
            },
            _ => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.replace("**", "")
        .replace("__", "")
        .replace("~~", "")
        .replace('`', "")
        .trim()
        .to_string()
}

/// What a release offers per platform: `Snaptern-<version>-<os>-<arch>.<ext>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Package {
    AppImage,
    TarGz,
    MacZip,
    Msi,
    WindowsZip,
}

impl Package {
    pub fn extension(self) -> &'static str {
        match self {
            Package::AppImage => "AppImage",
            Package::TarGz => "tar.gz",
            Package::MacZip | Package::WindowsZip => "zip",
            Package::Msi => "msi",
        }
    }

    pub fn os(self) -> &'static str {
        match self {
            Package::AppImage | Package::TarGz => "linux",
            Package::MacZip => "macos",
            Package::Msi | Package::WindowsZip => "windows",
        }
    }
}

/// The release's name for this CPU: `x64` or `arm64` (`None` elsewhere).
pub fn arch_name(arch: &str) -> Option<&'static str> {
    match arch {
        "x86_64" => Some("x64"),
        "aarch64" => Some("arm64"),
        _ => None,
    }
}

pub fn asset_name(version: &str, package: Package, arch: &str) -> String {
    format!(
        "Snaptern-{version}-{}-{arch}.{}",
        package.os(),
        package.extension()
    )
}

pub fn sums_name(version: &str) -> String {
    format!("Snaptern-{version}-SHA256SUMS.txt")
}

/// The package for `package` and the CPU `arch` (`kind::machine_arch`), with the
/// checksum list, or `None` when the release doesn't have both.
pub fn pick<'a>(
    release: &'a Release,
    package: Package,
    arch: &str,
) -> Option<(&'a Asset, &'a Asset)> {
    let name = asset_name(&release.version, package, arch_name(arch)?);
    let sums = sums_name(&release.version);
    let find = |n: &str| release.assets.iter().find(|a| a.name == n);
    Some((find(&name)?, find(&sums)?))
}

/// The minisign signature of the checksum list.
pub fn signature(release: &Release) -> Option<&Asset> {
    let name = format!("{}.minisig", sums_name(&release.version));
    release.assets.iter().find(|a| a.name == name)
}

/// Parses `sha256sum` output (`<hex>  <name>` or `<hex> *<name>`) and returns the
/// digest listed for `name`.
pub fn checksum_for(sums: &str, name: &str) -> Option<[u8; 32]> {
    sums.lines().find_map(|line| {
        let (hex, file) = line.trim().split_once(char::is_whitespace)?;
        let file = file.trim_start();
        let file = file.strip_prefix('*').unwrap_or(file);
        (file == name).then(|| parse_hex(hex)).flatten()
    })
}

fn parse_hex(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}

pub fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub const RELEASE: &str = r###"{
        "tag_name": "v1.4.2",
        "name": "Snaptern 1.4.2",
        "html_url": "https://github.com/magusoft-corp/snaptern/releases/tag/v1.4.2",
        "draft": false,
        "prerelease": false,
        "body": "## What's Changed\r\n* feat: in-app updates by @michal in https://github.com/magusoft-corp/snaptern/pull/42\r\n\r\n**Full Changelog**: https://github.com/magusoft-corp/snaptern/compare/v1.4.1...v1.4.2",
        "assets": [
            {"name": "Snaptern-1.4.2-linux-x64.AppImage", "size": 10, "browser_download_url": "https://github.com/magusoft-corp/snaptern/releases/download/v1.4.2/Snaptern-1.4.2-linux-x64.AppImage", "uploader": {"login": "x"}},
            {"name": "Snaptern-1.4.2-linux-x64.tar.gz", "size": 11, "browser_download_url": "https://github.com/a/b/releases/download/v1.4.2/Snaptern-1.4.2-linux-x64.tar.gz"},
            {"name": "Snaptern-1.4.2-linux-arm64.tar.gz", "size": 12, "browser_download_url": "https://github.com/a/b/c"},
            {"name": "Snaptern-1.4.2-macos-arm64.zip", "size": 13, "browser_download_url": "https://github.com/a/b/d"},
            {"name": "Snaptern-1.4.2-windows-x64.msi", "size": 15, "browser_download_url": "https://github.com/a/b/f"},
            {"name": "Snaptern-1.4.2-windows-arm64.zip", "size": 16, "browser_download_url": "https://github.com/a/b/g"},
            {"name": "Snaptern-1.4.2-SHA256SUMS.txt", "size": 17, "browser_download_url": "https://github.com/a/b/sums"}
        ]
    }"###;

    #[test]
    fn compares_versions() {
        assert!(is_newer("0.4.0", "0.3.0"));
        assert!(is_newer("v1.0.0", "0.9.9"));
        assert!(is_newer("0.3.1", "0.3.0"));
        assert!(is_newer("0.4.0", "0.4.0-dev"));
        assert!(!is_newer("0.3.0", "0.3.0"));
        assert!(!is_newer("0.2.9", "0.3.0"));
        assert!(!is_newer("0.10.0", "0.10.1"));
        assert!(is_newer("0.10.0", "0.9.0"));
        assert!(!is_newer("nonsense", "0.3.0"));
    }

    #[test]
    fn parses_github_json() {
        let r = parse_release(RELEASE.as_bytes()).unwrap();
        assert_eq!(r.version, "1.4.2");
        assert!(r.url.ends_with("/releases/tag/v1.4.2"));
        assert_eq!(r.notes, "What's Changed\n• feat: in-app updates");
        assert_eq!(r.assets.len(), 7);
        assert_eq!(r.assets[0].size, 10);
        let draft = RELEASE.replace(r#""draft": false"#, r#""draft": true"#);
        assert!(parse_release(draft.as_bytes()).is_err());
        let pre = RELEASE.replace(r#""prerelease": false"#, r#""prerelease": true"#);
        assert!(parse_release(pre.as_bytes()).is_err());
        let bare = parse_release(br#"{"tag_name": "2.0.0", "body": null}"#).unwrap();
        assert_eq!(bare.version, "2.0.0");
        assert_eq!(bare.url, RELEASES_URL);
        assert!(bare.assets.is_empty() && bare.notes.is_empty());
        let odd_url = parse_release(br#"{"tag_name": "2.0.0", "html_url": "file:///etc"}"#);
        assert_eq!(odd_url.unwrap().url, RELEASES_URL);
        assert!(parse_release(br#"{"tag_name": "nightly"}"#).is_err());
        assert!(parse_release(b"<html>rate limited</html>").is_err());
    }

    #[test]
    fn release_notes_become_plain_text() {
        let md = "<!-- Release notes generated -->\n# Highlights\n\nUpdates install **from inside** the app.\n\
                  ---\n- Fixed [a crash](https://x/1) when saving `PNG` files\n* New: ~~old~~ shiny\n\
                  * Item 4\n* Item 5\n* Item 6\n* Item 7";
        assert_eq!(
            plain_notes(md, 6),
            "Highlights\nUpdates install from inside the app.\n• Fixed a crash when saving PNG files\n• New: old shiny\n• Item 4\n• Item 5"
        );
        assert_eq!(
            plain_notes("<!--\nhidden\n-->\nShown [x] text", 6),
            "Shown [x] text"
        );
        assert_eq!(plain_notes("", 6), "");
    }

    #[test]
    fn picks_the_package_for_every_platform() {
        let r = parse_release(RELEASE.as_bytes()).unwrap();
        let name = |p, arch| pick(&r, p, arch).map(|(a, s)| (a.name.clone(), s.name.clone()));
        let sums = "Snaptern-1.4.2-SHA256SUMS.txt".to_string();
        assert_eq!(
            name(Package::AppImage, "x86_64"),
            Some(("Snaptern-1.4.2-linux-x64.AppImage".into(), sums.clone()))
        );
        assert_eq!(
            name(Package::TarGz, "x86_64").unwrap().0,
            "Snaptern-1.4.2-linux-x64.tar.gz"
        );
        assert_eq!(
            name(Package::TarGz, "aarch64").unwrap().0,
            "Snaptern-1.4.2-linux-arm64.tar.gz"
        );
        assert_eq!(
            name(Package::MacZip, "aarch64").unwrap().0,
            "Snaptern-1.4.2-macos-arm64.zip"
        );
        assert_eq!(
            name(Package::Msi, "x86_64").unwrap().0,
            "Snaptern-1.4.2-windows-x64.msi"
        );
        assert_eq!(
            name(Package::WindowsZip, "aarch64").unwrap().0,
            "Snaptern-1.4.2-windows-arm64.zip"
        );
        // Missing from this release: no AppImage for ARM, no macOS package for Intel,
        // no Windows x64 zip, no MSI for ARM.
        assert_eq!(name(Package::AppImage, "aarch64"), None);
        assert_eq!(name(Package::MacZip, "x86_64"), None);
        assert_eq!(name(Package::WindowsZip, "x86_64"), None);
        assert_eq!(name(Package::Msi, "aarch64"), None);
        assert_eq!(name(Package::TarGz, "riscv64"), None);
        // No checksums, no update.
        let mut unsigned = r.clone();
        unsigned
            .assets
            .retain(|a| !a.name.ends_with("SHA256SUMS.txt"));
        assert!(pick(&unsigned, Package::TarGz, "x86_64").is_none());
    }

    #[test]
    fn reads_sha256sums() {
        let a = "a".repeat(64);
        let b = "0123456789abcdef".repeat(4);
        let sums = format!(
            "{a}  Snaptern-1.0.0-linux-x64.tar.gz\n{b} *Snaptern-1.0.0-windows-x64.msi\nzz  broken\n"
        );
        assert_eq!(
            checksum_for(&sums, "Snaptern-1.0.0-linux-x64.tar.gz"),
            Some([0xaa; 32])
        );
        let msi = checksum_for(&sums, "Snaptern-1.0.0-windows-x64.msi").unwrap();
        assert_eq!(hex(&msi), b);
        assert_eq!(checksum_for(&sums, "Snaptern-1.0.0-linux-x64"), None);
        assert_eq!(checksum_for(&sums, "broken"), None);
        assert_eq!(checksum_for("", "x"), None);
    }
}
