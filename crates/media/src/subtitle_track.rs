//! Subtitles of an export: `.srt` and `.vtt` files next to the video and, in MP4 and WebM, a
//! soft subtitle track that players can switch on.

use crate::MediaError;
use snaptern_core::subtitles::{Cue, output_cues, to_srt, to_vtt};
use snaptern_core::video::{ExportOptions, VideoFormat, VideoProject};
use std::path::{Path, PathBuf};

fn s(v: impl ToString) -> String {
    v.to_string()
}

/// The captions on the exported timeline, and a temporary `.srt` ffmpeg reads them from.
pub(crate) struct SubtitleTrack {
    cues: Vec<Cue>,
    srt: PathBuf,
    language: String,
    _dir: tempfile::TempDir,
}

impl SubtitleTrack {
    /// `None` unless `options.subtitles` is set and some caption survives the edit.
    pub(crate) fn prepare(
        project: &VideoProject,
        options: &ExportOptions,
    ) -> Result<Option<SubtitleTrack>, MediaError> {
        if !options.subtitles {
            return Ok(None);
        }
        let cues = output_cues(project);
        if cues.is_empty() {
            return Ok(None);
        }
        let dir = tempfile::Builder::new()
            .prefix("snaptern-subtitles-")
            .tempdir()?;
        let srt = dir.path().join("subtitles.srt");
        std::fs::write(&srt, to_srt(&cues))?;
        Ok(Some(SubtitleTrack {
            cues,
            srt,
            language: iso639_2(project.language.as_deref()),
            _dir: dir,
        }))
    }

    /// The `.srt` as an ffmpeg input; its times are output times. Don't combine it with an
    /// output seek (`-ss` after the inputs): ffmpeg drops the cues before the seek point but
    /// doesn't move the others.
    pub(crate) fn input_args(&self) -> Vec<String> {
        vec![
            s("-f"),
            s("srt"),
            s("-i"),
            self.srt.to_string_lossy().into_owned(),
        ]
    }

    /// Maps input `input` as the output's only subtitle track: MP4 `mov_text`, WebM `webvtt`,
    /// tagged with the speech language and not shown by default (the captions may be burned
    /// in already). GIF has no subtitle track.
    pub(crate) fn output_args(&self, input: usize, format: VideoFormat) -> Vec<String> {
        let codec = match format {
            VideoFormat::Mp4 => "mov_text",
            VideoFormat::Webm => "webvtt",
            VideoFormat::Gif => return Vec::new(),
        };
        vec![
            s("-map"),
            format!("{input}:s:0"),
            s("-c:s"),
            s(codec),
            s("-metadata:s:s:0"),
            format!("language={}", self.language),
            s("-disposition:s:0"),
            s("0"),
        ]
    }

    /// Writes `<stem>.srt` and `<stem>.vtt` next to `output`.
    pub(crate) fn write_sidecars(&self, output: &Path) -> Result<(), MediaError> {
        std::fs::write(output.with_extension("srt"), to_srt(&self.cues))?;
        std::fs::write(output.with_extension("vtt"), to_vtt(&self.cues))?;
        Ok(())
    }
}

/// ISO 639-2 code (terminology form, as MP4 stores it) for an ISO 639-1 language such as `sk`
/// or `pt-BR`; `und` when unknown.
pub(crate) fn iso639_2(language: Option<&str>) -> String {
    let Some(tag) = language else {
        return s("und");
    };
    let primary = tag
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let code = match primary.as_str() {
        "ar" => "ara",
        "bg" => "bul",
        "ca" => "cat",
        "cs" => "ces",
        "da" => "dan",
        "de" => "deu",
        "el" => "ell",
        "en" => "eng",
        "es" => "spa",
        "et" => "est",
        "fa" => "fas",
        "fi" => "fin",
        "fr" => "fra",
        "ga" => "gle",
        "he" => "heb",
        "hi" => "hin",
        "hr" => "hrv",
        "hu" => "hun",
        "id" => "ind",
        "is" => "isl",
        "it" => "ita",
        "ja" => "jpn",
        "ko" => "kor",
        "lt" => "lit",
        "lv" => "lav",
        "ms" => "msa",
        "nb" => "nob",
        "nl" => "nld",
        "nn" => "nno",
        "no" => "nor",
        "pl" => "pol",
        "pt" => "por",
        "ro" => "ron",
        "ru" => "rus",
        "sk" => "slk",
        "sl" => "slv",
        "sr" => "srp",
        "sv" => "swe",
        "th" => "tha",
        "tr" => "tur",
        "uk" => "ukr",
        "vi" => "vie",
        "zh" => "zho",
        three if three.len() == 3 && three.bytes().all(|b| b.is_ascii_lowercase()) => {
            return three.to_string();
        }
        _ => "und",
    };
    s(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use snaptern_core::video::Caption;

    #[test]
    fn languages_map_to_iso_639_2() {
        assert_eq!(iso639_2(Some("en")), "eng");
        assert_eq!(iso639_2(Some("sk")), "slk");
        assert_eq!(iso639_2(Some("cs")), "ces");
        assert_eq!(iso639_2(Some("pt-BR")), "por");
        assert_eq!(iso639_2(Some("DE_at")), "deu");
        assert_eq!(iso639_2(Some("fil")), "fil");
        assert_eq!(iso639_2(Some("xx")), "und");
        assert_eq!(iso639_2(None), "und");
    }

    #[test]
    fn only_when_asked_and_when_captions_remain() {
        let mut p = VideoProject::new("a.mp4".into(), 10.0, 640, 360);
        let mut o = ExportOptions::default();
        p.captions.push(Caption::speech(2.0, 3.0, "Hello there"));
        assert!(SubtitleTrack::prepare(&p, &o).unwrap().is_none());
        o.subtitles = true;
        p.add_cut(1.5, 3.5);
        assert!(
            SubtitleTrack::prepare(&p, &o).unwrap().is_none(),
            "cut away"
        );
        p.cuts.clear();
        p.set_trim(1.0, 10.0);
        p.language = Some("sk".into());
        let track = SubtitleTrack::prepare(&p, &o).unwrap().unwrap();
        assert_eq!(
            std::fs::read_to_string(&track.srt).unwrap(),
            "1\n00:00:01,000 --> 00:00:02,000\nHello there\n\n"
        );
        let args = track.output_args(3, VideoFormat::Webm).join(" ");
        assert_eq!(
            args,
            "-map 3:s:0 -c:s webvtt -metadata:s:s:0 language=slk -disposition:s:0 0"
        );
        assert!(track.output_args(3, VideoFormat::Gif).is_empty());
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("clip.final.mp4");
        track.write_sidecars(&out).unwrap();
        assert!(dir.path().join("clip.final.srt").is_file());
        let vtt = std::fs::read_to_string(dir.path().join("clip.final.vtt")).unwrap();
        assert!(vtt.starts_with("WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nHello there"));
    }
}
