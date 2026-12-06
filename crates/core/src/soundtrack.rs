//! Background music and the mix of a recording's own sound (the video editor's Audio tab).
//!
//! Music clips sit on the *exported* timeline (output seconds), so a song keeps playing across
//! cuts and speed changes instead of being chopped with the picture. Ducking lowers the music
//! wherever voice detection found speech; preview and export share [`duck_amount`], so what
//! you hear while editing is what the file gets.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Integrated loudness that YouTube (and most streaming sites) play videos back at.
pub const YOUTUBE_LUFS: f32 = -14.0;
/// Music starts dipping this long before someone speaks (seconds).
pub const DUCK_ATTACK: f64 = 0.25;
/// Music comes back over this long after the speech ends (seconds).
pub const DUCK_RELEASE: f64 = 0.6;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Soundtrack {
    /// Music laid on the exported timeline, in the order it was added.
    pub music: Vec<MusicClip>,
    /// Gain of the recording's own sound in dB (0 = as recorded).
    pub voice_gain_db: f32,
    /// Lower the music while someone speaks.
    pub ducking: bool,
    /// How far the music drops under speech, in dB.
    pub ducking_db: f32,
    /// Reduce steady background noise (fans, hum, hiss) in the recording's sound.
    pub denoise: bool,
    /// Normalize the final mix to this integrated loudness (LUFS); `None` leaves it as is.
    pub loudness: Option<f32>,
    /// The narration in another voice, played instead of the recorded sound when enabled.
    pub voice: Option<crate::voice::VoiceReplacement>,
}

impl Default for Soundtrack {
    fn default() -> Self {
        Self {
            music: Vec::new(),
            voice_gain_db: 0.0,
            ducking: true,
            ducking_db: 14.0,
            denoise: false,
            loudness: None,
            voice: None,
        }
    }
}

impl Soundtrack {
    /// True when export has to process the sound instead of copying the recording's.
    pub fn is_active(&self) -> bool {
        !self.music.is_empty()
            || self.voice_gain_db.abs() > 0.01
            || self.denoise
            || self.loudness.is_some()
            || self.new_voice().is_some()
    }

    /// The new voice when it plays instead of the recorded sound.
    pub fn new_voice(&self) -> Option<&crate::voice::VoiceReplacement> {
        self.voice.as_ref().filter(|v| v.is_playing())
    }

    /// Id for the next clip.
    pub fn next_id(&self) -> u64 {
        self.music.iter().map(|c| c.id).max().map_or(1, |m| m + 1)
    }

    pub fn clip(&self, id: u64) -> Option<&MusicClip> {
        self.music.iter().find(|c| c.id == id)
    }

    pub fn clip_mut(&mut self, id: u64) -> Option<&mut MusicClip> {
        self.music.iter_mut().find(|c| c.id == id)
    }

    /// Credit lines for the video description, one block per track that needs one.
    pub fn credits(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        for clip in &self.music {
            if let Some(line) = clip.licence.credit_line(&clip.title())
                && !lines.contains(&line)
            {
                lines.push(line);
            }
        }
        lines.join("\n\n")
    }

    /// Licence problems for a monetized video, one line per affected track.
    pub fn warnings(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .voice
            .as_ref()
            .and_then(|v| v.warning())
            .into_iter()
            .collect();
        for clip in &self.music {
            if let Some(w) = clip.licence.warning() {
                let line = format!("{}: {w}", clip.title());
                if !out.contains(&line) {
                    out.push(line);
                }
            }
        }
        out
    }

    /// Output ranges where some music plays, merged, in a video `video_len` seconds long.
    pub fn music_spans(&self, video_len: f64) -> Vec<(f64, f64)> {
        let mut spans: Vec<(f64, f64)> = self
            .music
            .iter()
            .filter_map(|c| c.span(video_len))
            .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        merge_ranges(spans, 0.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MusicClip {
    pub id: u64,
    pub path: PathBuf,
    /// Output seconds where the clip starts.
    #[serde(default)]
    pub start: f64,
    /// Seconds into the file where playback starts.
    #[serde(default)]
    pub offset: f64,
    /// Output seconds the clip covers; `None` plays until the video ends.
    #[serde(default)]
    pub length: Option<f64>,
    /// Length of the file in seconds (0 when unknown).
    #[serde(default)]
    pub duration: f64,
    /// Volume in dB relative to the file. Music under speech usually sits 10–15 dB down.
    #[serde(default = "default_gain")]
    pub gain_db: f32,
    #[serde(default = "default_fade_in")]
    pub fade_in: f64,
    #[serde(default = "default_fade_out")]
    pub fade_out: f64,
    /// Start the file again when it ends before the clip does.
    #[serde(default = "yes")]
    pub looped: bool,
    #[serde(default)]
    pub licence: TrackLicence,
}

fn default_gain() -> f32 {
    -10.0
}

fn default_fade_in() -> f64 {
    1.0
}

fn default_fade_out() -> f64 {
    2.5
}

fn yes() -> bool {
    true
}

impl MusicClip {
    pub fn new(id: u64, path: PathBuf, duration: f64) -> Self {
        Self {
            id,
            path,
            start: 0.0,
            offset: 0.0,
            length: None,
            duration,
            gain_db: default_gain(),
            fade_in: default_fade_in(),
            fade_out: default_fade_out(),
            looped: true,
            licence: TrackLicence::default(),
        }
    }

    /// Name to show: the licence's title, else the file name without its extension.
    pub fn title(&self) -> String {
        if !self.licence.title.trim().is_empty() {
            return self.licence.title.trim().to_string();
        }
        self.path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Music".into())
    }

    /// Output range `(start, end)` the clip plays in a video `video_len` seconds long.
    pub fn span(&self, video_len: f64) -> Option<(f64, f64)> {
        let start = self.start.max(0.0);
        if start >= video_len {
            return None;
        }
        let mut end = self
            .length
            .map_or(video_len, |l| start + l.max(0.0))
            .min(video_len);
        if !self.looped && self.duration > 0.0 {
            end = end.min(start + (self.duration - self.offset).max(0.0));
        }
        (end - start > 1e-3).then_some((start, end))
    }

    /// Second of the file heard at output time `t`, or `None` outside the clip.
    pub fn file_time(&self, t: f64, video_len: f64) -> Option<f64> {
        let (start, end) = self.span(video_len)?;
        if t < start || t >= end {
            return None;
        }
        let at = self.offset + (t - start);
        if self.looped && self.duration > 0.0 && at >= self.duration {
            Some(at % self.duration)
        } else {
            Some(at)
        }
    }

    /// Linear gain at output time `t`: volume and fades, without ducking.
    pub fn gain_at(&self, t: f64, video_len: f64) -> f32 {
        let Some((start, end)) = self.span(video_len) else {
            return 0.0;
        };
        if t < start || t >= end {
            return 0.0;
        }
        let mut g = db_to_gain(self.gain_db);
        if self.fade_in > 0.0 {
            g *= ((t - start) / self.fade_in).clamp(0.0, 1.0) as f32;
        }
        if self.fade_out > 0.0 {
            g *= ((end - t) / self.fade_out).clamp(0.0, 1.0) as f32;
        }
        g
    }
}

pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Merges sorted ranges that overlap or are less than `gap` apart.
pub fn merge_ranges(sorted: Vec<(f64, f64)>, gap: f64) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(sorted.len());
    for (a, b) in sorted {
        match out.last_mut() {
            Some(last) if a <= last.1 + gap => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// Speech ranges (output seconds, sorted) merged so the music doesn't come back up between
/// words: gaps shorter than the attack plus release stay ducked.
pub fn duck_regions(speech: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut sorted = speech.to_vec();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    merge_ranges(sorted, DUCK_ATTACK + DUCK_RELEASE)
}

/// How far the music is ducked at output time `t`, 0 (not at all) to 1 (fully), for regions
/// from [`duck_regions`]: a ramp of [`DUCK_ATTACK`] before each region and [`DUCK_RELEASE`]
/// after it. The ffmpeg export evaluates the same shape.
pub fn duck_amount(regions: &[(f64, f64)], t: f64) -> f64 {
    let i = regions.partition_point(|r| r.1 + DUCK_RELEASE <= t);
    let mut sum = 0.0;
    for &(a, b) in &regions[i..] {
        if a - DUCK_ATTACK >= t {
            break;
        }
        let rise = ((t - (a - DUCK_ATTACK)) / DUCK_ATTACK).clamp(0.0, 1.0);
        let fall = (((b + DUCK_RELEASE) - t) / DUCK_RELEASE).clamp(0.0, 1.0);
        sum += rise * fall;
    }
    sum.min(1.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LicenceKind {
    #[default]
    Unknown,
    /// CC0: no rights reserved.
    Cc0,
    /// Public Domain Mark.
    PublicDomain,
    CcBy,
    CcBySa,
    CcByNc,
    CcByNd,
    CcByNcSa,
    CcByNcNd,
    /// Creative Commons Sampling+ (retired).
    Sampling,
    /// Bought or subscribed from a music library (Epidemic Sound, Artlist, Pixabay…).
    Library,
    /// YouTube Audio Library (standard licence; CC BY tracks use `CcBy`).
    YouTubeAudioLibrary,
    /// Your own or commissioned music.
    Own,
    /// Made by Snaptern's music generator: no rights reserved.
    Generated,
}

impl LicenceKind {
    /// Choices offered in the editor, in menu order.
    pub const MENU: [LicenceKind; 14] = [
        LicenceKind::Unknown,
        LicenceKind::Cc0,
        LicenceKind::PublicDomain,
        LicenceKind::CcBy,
        LicenceKind::CcBySa,
        LicenceKind::CcByNc,
        LicenceKind::CcByNd,
        LicenceKind::CcByNcSa,
        LicenceKind::CcByNcNd,
        LicenceKind::Sampling,
        LicenceKind::Library,
        LicenceKind::YouTubeAudioLibrary,
        LicenceKind::Own,
        LicenceKind::Generated,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LicenceKind::Unknown => "Unknown licence",
            LicenceKind::Cc0 => "CC0",
            LicenceKind::PublicDomain => "Public domain",
            LicenceKind::CcBy => "CC BY",
            LicenceKind::CcBySa => "CC BY-SA",
            LicenceKind::CcByNc => "CC BY-NC",
            LicenceKind::CcByNd => "CC BY-ND",
            LicenceKind::CcByNcSa => "CC BY-NC-SA",
            LicenceKind::CcByNcNd => "CC BY-NC-ND",
            LicenceKind::Sampling => "CC Sampling+",
            LicenceKind::Library => "Music library licence",
            LicenceKind::YouTubeAudioLibrary => "YouTube Audio Library",
            LicenceKind::Own => "Own music",
            LicenceKind::Generated => "Generated (CC0)",
        }
    }

    /// From a Creative Commons code as Openverse and ccMixter send it: `by-nc-sa`, `cc0`,
    /// `pdm`, `sampling+`.
    pub fn from_cc_code(code: &str) -> LicenceKind {
        match code.trim().to_ascii_lowercase().as_str() {
            "cc0" | "zero" => LicenceKind::Cc0,
            "pdm" | "publicdomain" | "public-domain" | "mark" => LicenceKind::PublicDomain,
            "by" => LicenceKind::CcBy,
            "by-sa" => LicenceKind::CcBySa,
            "by-nc" => LicenceKind::CcByNc,
            "by-nd" => LicenceKind::CcByNd,
            "by-nc-sa" => LicenceKind::CcByNcSa,
            "by-nc-nd" => LicenceKind::CcByNcNd,
            "sampling+" | "sampling" | "nc-sampling+" => LicenceKind::Sampling,
            _ => LicenceKind::Unknown,
        }
    }

    fn cc_path(self) -> Option<&'static str> {
        Some(match self {
            LicenceKind::Cc0 => "publicdomain/zero",
            LicenceKind::PublicDomain => "publicdomain/mark",
            LicenceKind::CcBy => "licenses/by",
            LicenceKind::CcBySa => "licenses/by-sa",
            LicenceKind::CcByNc => "licenses/by-nc",
            LicenceKind::CcByNd => "licenses/by-nd",
            LicenceKind::CcByNcSa => "licenses/by-nc-sa",
            LicenceKind::CcByNcNd => "licenses/by-nc-nd",
            LicenceKind::Sampling => "licenses/sampling+",
            _ => return None,
        })
    }

    /// The Creative Commons deed, e.g. `https://creativecommons.org/licenses/by/4.0/`.
    pub fn deed_url(self, version: &str) -> Option<String> {
        let path = self.cc_path()?;
        let version = match (self, version.trim()) {
            (LicenceKind::Cc0 | LicenceKind::PublicDomain, "") => "1.0",
            (_, "") => "4.0",
            (_, v) => v,
        };
        Some(format!("https://creativecommons.org/{path}/{version}/"))
    }

    /// Whether the licence asks for a credit line.
    pub fn needs_credit(self) -> bool {
        matches!(
            self,
            LicenceKind::CcBy
                | LicenceKind::CcBySa
                | LicenceKind::CcByNc
                | LicenceKind::CcByNd
                | LicenceKind::CcByNcSa
                | LicenceKind::CcByNcNd
                | LicenceKind::Sampling
        )
    }

    /// Why the licence is a problem in a monetized video, if it is. Putting music under a
    /// video always counts as an adaptation under Creative Commons 4.0 (section 1(a)).
    pub fn warning(self) -> Option<&'static str> {
        match self {
            LicenceKind::Unknown => {
                Some("the licence is unknown. Make sure you may use the track in your videos.")
            }
            LicenceKind::CcByNc => Some("non-commercial licence: not allowed in monetized videos."),
            LicenceKind::CcByNd | LicenceKind::CcByNcNd => Some(
                "no-derivatives licence: music under a video counts as an adaptation, which \
                 this licence doesn't allow.",
            ),
            LicenceKind::CcByNcSa => Some(
                "non-commercial ShareAlike licence: not allowed in monetized videos, and the \
                 video would have to be shared under the same licence.",
            ),
            LicenceKind::CcBySa => {
                Some("ShareAlike licence: the whole video must then be shared under CC BY-SA.")
            }
            LicenceKind::Sampling => {
                Some("Sampling+ licence: only parts of the track may be reused, and not in ads.")
            }
            _ => None,
        }
    }
}

/// Where a track came from and the terms it may be used under. Kept with the project so the
/// credit line and proof of licence travel with the video.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackLicence {
    pub kind: LicenceKind,
    /// Creative Commons version ("4.0"); empty when unknown.
    pub version: String,
    pub title: String,
    pub artist: String,
    /// Page the track was found on.
    pub source_url: String,
    /// Library, site or tool it came from ("Openverse · Jamendo", "Epidemic Sound").
    pub provider: String,
    /// Licence certificate, clearance code or AdKey from a music library.
    pub clearance: String,
    /// Credit exactly as the provider asks for it (Openverse sends one); built from the
    /// other fields when empty.
    pub attribution: String,
}

impl TrackLicence {
    /// `<track>.licence.json`: where the licence of a downloaded track is kept.
    pub fn file_beside(track: &Path) -> PathBuf {
        let mut name = track.as_os_str().to_owned();
        name.push(".licence.json");
        PathBuf::from(name)
    }

    /// The licence saved next to `track`, if any.
    pub fn load_beside(track: &Path) -> Option<TrackLicence> {
        let data = std::fs::read(Self::file_beside(track)).ok()?;
        serde_json::from_slice(&data).ok()
    }

    pub fn save_beside(&self, track: &Path) -> std::io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(Self::file_beside(track), json)
    }

    /// Licence name with its version: "CC BY 4.0".
    pub fn name(&self) -> String {
        if self.kind.cc_path().is_some() && !self.version.trim().is_empty() {
            format!("{} {}", self.kind.label(), self.version.trim())
        } else {
            self.kind.label().to_string()
        }
    }

    pub fn warning(&self) -> Option<String> {
        if let Some(w) = self.kind.warning() {
            return Some(w.to_string());
        }
        if self.kind == LicenceKind::Library && self.clearance.trim().is_empty() {
            return Some(
                "add the library's licence certificate or clearance code so you can answer \
                 copyright claims."
                    .into(),
            );
        }
        if self.kind.needs_credit() && self.artist.trim().is_empty() {
            return Some("the credit names no artist: add who made the track.".into());
        }
        None
    }

    /// The credit for a video description, or `None` when the licence asks for none.
    /// Kevin MacLeod's tracks get his exact three lines: his Content ID claims are released
    /// automatically when they are in the description.
    pub fn credit_line(&self, fallback_title: &str) -> Option<String> {
        let title = if self.title.trim().is_empty() {
            fallback_title.trim()
        } else {
            self.title.trim()
        };
        let artist = self.artist.trim();
        if self.kind == LicenceKind::Library {
            let mut line = format!("Music: \"{title}\"");
            if !artist.is_empty() {
                line.push_str(&format!(" by {artist}"));
            }
            if !self.provider.trim().is_empty() {
                line.push_str(&format!(", licensed from {}", self.provider.trim()));
            }
            if !self.clearance.trim().is_empty() {
                line.push_str(&format!(" ({})", self.clearance.trim()));
            }
            return Some(line);
        }
        if !self.kind.needs_credit() {
            return None;
        }
        if !self.attribution.trim().is_empty() {
            return Some(self.attribution.trim().to_string());
        }
        let version = if self.version.trim().is_empty() {
            "4.0"
        } else {
            self.version.trim()
        };
        let deed = self.kind.deed_url(version).unwrap_or_default();
        if self.kind == LicenceKind::CcBy && artist.to_lowercase().contains("kevin macleod") {
            return Some(format!(
                "{title} Kevin MacLeod (incompetech.com)\nLicensed under Creative Commons: By \
                 Attribution {version} License\n{deed}"
            ));
        }
        let mut line = format!("Music: \"{title}\"");
        if !artist.is_empty() {
            line.push_str(&format!(" by {artist}"));
        }
        if !self.source_url.trim().is_empty() {
            line.push_str(&format!(" ({})", self.source_url.trim()));
        }
        line.push_str(&format!(
            ", licensed under {} {version} ({deed})",
            self.kind.label()
        ));
        Some(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn licences_are_kept_next_to_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let track = dir.path().join("Morning.mp3");
        assert_eq!(
            TrackLicence::file_beside(&track),
            dir.path().join("Morning.mp3.licence.json")
        );
        assert_eq!(TrackLicence::load_beside(&track), None);
        let licence = TrackLicence {
            kind: LicenceKind::CcBy,
            version: "4.0".into(),
            title: "Morning".into(),
            ..TrackLicence::default()
        };
        licence.save_beside(&track).unwrap();
        assert_eq!(TrackLicence::load_beside(&track), Some(licence));
    }

    fn clip(start: f64, length: Option<f64>) -> MusicClip {
        let mut c = MusicClip::new(1, "song.mp3".into(), 30.0);
        c.start = start;
        c.length = length;
        c
    }

    #[test]
    fn spans_stop_at_the_video_end_and_the_file_end() {
        assert_eq!(clip(2.0, None).span(60.0), Some((2.0, 60.0)));
        assert_eq!(clip(2.0, Some(10.0)).span(60.0), Some((2.0, 12.0)));
        assert_eq!(clip(70.0, None).span(60.0), None);
        let mut once = clip(0.0, None);
        once.looped = false;
        once.offset = 5.0;
        assert_eq!(once.span(60.0), Some((0.0, 25.0)));
    }

    #[test]
    fn looped_clips_wrap_around_the_file() {
        let c = clip(10.0, None);
        assert_eq!(c.file_time(5.0, 120.0), None);
        assert_eq!(c.file_time(15.0, 120.0), Some(5.0));
        assert!((c.file_time(45.0, 120.0).unwrap() - 5.0).abs() < 1e-9);
    }

    #[test]
    fn fades_shape_the_gain() {
        let c = clip(0.0, Some(20.0));
        let full = db_to_gain(c.gain_db);
        assert_eq!(c.gain_at(0.0, 60.0), 0.0);
        assert!((c.gain_at(0.5, 60.0) - full * 0.5).abs() < 1e-6);
        assert!((c.gain_at(10.0, 60.0) - full).abs() < 1e-6);
        assert!(c.gain_at(19.9, 60.0) < full * 0.1);
        assert_eq!(c.gain_at(25.0, 60.0), 0.0);
    }

    #[test]
    fn ducking_ramps_around_speech_and_bridges_short_pauses() {
        let regions = duck_regions(&[(10.0, 12.0), (12.5, 14.0), (30.0, 31.0)]);
        assert_eq!(regions, vec![(10.0, 14.0), (30.0, 31.0)]);
        assert_eq!(duck_amount(&regions, 5.0), 0.0);
        assert!((duck_amount(&regions, 10.0 - DUCK_ATTACK / 2.0) - 0.5).abs() < 1e-9);
        assert_eq!(duck_amount(&regions, 11.0), 1.0);
        assert_eq!(
            duck_amount(&regions, 12.2),
            1.0,
            "no dip between close sentences"
        );
        assert!((duck_amount(&regions, 14.0 + DUCK_RELEASE / 2.0) - 0.5).abs() < 1e-9);
        assert_eq!(duck_amount(&regions, 20.0), 0.0);
        assert_eq!(duck_amount(&regions, 30.5), 1.0);
    }

    #[test]
    fn inactive_by_default_and_active_with_music_or_processing() {
        let mut s = Soundtrack::default();
        assert!(!s.is_active());
        s.loudness = Some(YOUTUBE_LUFS);
        assert!(s.is_active());
        s.loudness = None;
        s.music.push(clip(0.0, None));
        assert!(s.is_active());
        assert_eq!(s.next_id(), 2);
    }

    #[test]
    fn credits_follow_each_licence() {
        let mut by = TrackLicence {
            kind: LicenceKind::CcBy,
            version: "4.0".into(),
            title: "Morning Run".into(),
            artist: "Ann Example".into(),
            source_url: "https://example.org/track/1".into(),
            ..TrackLicence::default()
        };
        assert_eq!(
            by.credit_line("x").unwrap(),
            "Music: \"Morning Run\" by Ann Example (https://example.org/track/1), licensed \
             under CC BY 4.0 (https://creativecommons.org/licenses/by/4.0/)"
        );
        by.attribution = "\"Morning Run\" by Ann Example is licensed under CC BY 4.0.".into();
        assert_eq!(by.credit_line("x").unwrap(), by.attribution);

        let kevin = TrackLicence {
            kind: LicenceKind::CcBy,
            title: "Carefree".into(),
            artist: "Kevin MacLeod".into(),
            ..TrackLicence::default()
        };
        assert_eq!(
            kevin.credit_line("x").unwrap(),
            "Carefree Kevin MacLeod (incompetech.com)\nLicensed under Creative Commons: By \
             Attribution 4.0 License\nhttps://creativecommons.org/licenses/by/4.0/"
        );

        let cc0 = TrackLicence {
            kind: LicenceKind::Cc0,
            ..TrackLicence::default()
        };
        assert_eq!(cc0.credit_line("x"), None);

        let library = TrackLicence {
            kind: LicenceKind::Library,
            title: "Glow".into(),
            provider: "Example Music".into(),
            clearance: "LIC-123".into(),
            ..TrackLicence::default()
        };
        assert_eq!(
            library.credit_line("x").unwrap(),
            "Music: \"Glow\", licensed from Example Music (LIC-123)"
        );
    }

    #[test]
    fn warnings_cover_licences_that_break_monetized_videos() {
        for kind in [
            LicenceKind::Unknown,
            LicenceKind::CcByNc,
            LicenceKind::CcByNd,
            LicenceKind::CcBySa,
            LicenceKind::CcByNcSa,
            LicenceKind::CcByNcNd,
            LicenceKind::Sampling,
        ] {
            assert!(kind.warning().is_some(), "{kind:?}");
        }
        for kind in [
            LicenceKind::Cc0,
            LicenceKind::PublicDomain,
            LicenceKind::CcBy,
            LicenceKind::Own,
            LicenceKind::Generated,
            LicenceKind::YouTubeAudioLibrary,
        ] {
            assert!(kind.warning().is_none(), "{kind:?}");
        }
        let mut s = Soundtrack::default();
        let mut c = clip(0.0, None);
        c.licence.kind = LicenceKind::Library;
        s.music.push(c);
        assert_eq!(
            s.warnings().len(),
            1,
            "library track without a clearance code"
        );
        s.music[0].licence.clearance = "CERT-1".into();
        assert!(s.warnings().is_empty());
        s.music[0].licence.kind = LicenceKind::CcBy;
        assert!(
            s.warnings()[0].contains("no artist"),
            "a CC BY credit names the artist"
        );
        s.music[0].licence.artist = "Ann".into();
        assert!(s.warnings().is_empty());
    }

    #[test]
    fn cc_codes_and_deeds() {
        assert_eq!(LicenceKind::from_cc_code("BY-NC-SA"), LicenceKind::CcByNcSa);
        assert_eq!(LicenceKind::from_cc_code("pdm"), LicenceKind::PublicDomain);
        assert_eq!(LicenceKind::from_cc_code("weird"), LicenceKind::Unknown);
        assert_eq!(
            LicenceKind::Cc0.deed_url("").unwrap(),
            "https://creativecommons.org/publicdomain/zero/1.0/"
        );
        assert_eq!(
            LicenceKind::CcBySa.deed_url("3.0").unwrap(),
            "https://creativecommons.org/licenses/by-sa/3.0/"
        );
        assert_eq!(LicenceKind::Library.deed_url("4.0"), None);
    }

    #[test]
    fn old_projects_without_music_fields_load() {
        let c: MusicClip = serde_json::from_str(r#"{"id":3,"path":"a.mp3"}"#).unwrap();
        assert!(c.looped);
        assert_eq!(c.gain_db, default_gain());
        let s: Soundtrack = serde_json::from_str("{}").unwrap();
        assert_eq!(s, Soundtrack::default());
    }
}
