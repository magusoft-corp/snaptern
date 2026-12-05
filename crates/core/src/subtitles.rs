//! Subtitles: standards-based line breaking and timing for recognised speech, sound cues,
//! step notes for the silent parts of a tutorial, YouTube chapters, and SRT / WebVTT files.
//!
//! The presets follow the Netflix Timed Text Style Guide (42 characters, two lines, 20
//! characters per second in English and 17 in other languages, 5/6 to 7 seconds, two frames
//! between subtitles, gaps under half a second closed) and the BBC Subtitle Guidelines
//! (37 characters, about 160–180 words per minute, gaps under a second closed). Lines break
//! after punctuation and never right after an article, preposition, conjunction or
//! auxiliary when another break fits.

use crate::motion;
use crate::soundtrack::{duck_regions, merge_ranges};
use crate::video::{Caption, CaptionKind, VideoProject};
use serde::{Deserialize, Serialize};

/// One recognised word in source seconds; `text` carries its punctuation and no spaces.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

impl Word {
    pub fn new(start: f64, end: f64, text: impl Into<String>) -> Self {
        Self {
            start,
            end,
            text: text.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SubtitlePreset {
    /// Netflix style: 42 characters, two lines, 20 cps in English (17 in other languages).
    #[default]
    Standard,
    /// BBC style: 37 characters, two lines, about 170 words per minute.
    Bbc,
    /// One short line at a time, for vertical and social videos.
    Short,
}

impl SubtitlePreset {
    pub const ALL: [SubtitlePreset; 3] = [
        SubtitlePreset::Standard,
        SubtitlePreset::Bbc,
        SubtitlePreset::Short,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SubtitlePreset::Standard => "Standard",
            SubtitlePreset::Bbc => "BBC",
            SubtitlePreset::Short => "Short lines",
        }
    }

    /// Rules for speech in `language` (ISO 639-1; `None` counts as English).
    pub fn rules(self, language: Option<&str>) -> SubtitleRules {
        let english = language.is_none_or(|l| l.starts_with("en"));
        match self {
            SubtitlePreset::Standard => SubtitleRules {
                max_chars: 42,
                max_lines: 2,
                max_cps: if english { 20.0 } else { 17.0 },
                min_duration: 5.0 / 6.0,
                max_duration: 7.0,
                min_gap: 2.0 / 24.0,
                close_gap: 0.5,
                linger: 0.5,
            },
            SubtitlePreset::Bbc => SubtitleRules {
                max_chars: 37,
                max_lines: 2,
                max_cps: 16.0,
                min_duration: 1.0,
                max_duration: 7.0,
                min_gap: 2.0 / 25.0,
                close_gap: 1.0,
                linger: 0.5,
            },
            SubtitlePreset::Short => SubtitleRules {
                max_chars: 32,
                max_lines: 1,
                max_cps: 20.0,
                min_duration: 0.6,
                max_duration: 3.5,
                min_gap: 1.0 / 30.0,
                close_gap: 0.3,
                linger: 0.3,
            },
        }
    }
}

/// Limits a subtitle has to respect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubtitleRules {
    pub max_chars: usize,
    pub max_lines: usize,
    /// Highest reading speed in characters per second (spaces count, line breaks don't).
    pub max_cps: f64,
    pub min_duration: f64,
    pub max_duration: f64,
    /// Smallest gap between two subtitles (two frames).
    pub min_gap: f64,
    /// Shorter gaps are closed: the earlier subtitle stays until `min_gap` before the next.
    pub close_gap: f64,
    /// How long a subtitle may stay on screen after its last word.
    pub linger: f64,
}

/// A pause this long always ends a subtitle.
const BLOCK_PAUSE: f64 = 1.2;

/// Words a line or subtitle should not end on (English, Slovak, Czech, German and a few
/// Romance-language function words): articles, prepositions, conjunctions, auxiliaries,
/// possessives and subject pronouns.
const BAD_END: &[&str] = &[
    // English
    "a", "an", "the", "of", "to", "in", "on", "at", "for", "with", "from", "by", "into", "onto",
    "about", "as", "and", "or", "but", "nor", "so", "if", "that", "than", "my", "your", "his",
    "her", "its", "our", "their", "this", "these", "those", "is", "are", "was", "were", "be",
    "been", "am", "will", "would", "shall", "should", "can", "could", "may", "might", "must", "do",
    "does", "did", "have", "has", "had", "i", "you", "we", "they", "he", "she", "who", "which",
    "whose", "mr", "mrs", "ms", "dr", // Slovak
    "i", "aj", "ani", "alebo", "ale", "že", "v", "vo", "na", "s", "so", "z", "zo", "k", "ku", "do",
    "od", "pre", "pri", "po", "o", "za", "cez", "bez", "nad", "pod", "pred", "medzi", "sa", "si",
    "je", "sú", "bol", "bola", "bolo", "boli", "by", "aby", "keď", "ako", "ten", "tá", "tento",
    "táto", "toto", "môj", "moja", "moje", "tvoj", "náš", "váš", "svoj", // Czech
    "nebo", "ve", "se", "ze", "ke", "pro", "při", "přes", "před", "mezi", "jsou", "byl", "byla",
    "bylo", "byli", "když", "jak", "ta", "tato", "můj", "tvůj", "svůj", // German
    "der", "die", "das", "den", "dem", "des", "ein", "eine", "einen", "einem", "einer", "und",
    "oder", "aber", "mit", "von", "zu", "zum", "zur", "im", "auf", "für", "an", "am", "bei",
    "nach", "aus", "ist", "sind", "war", "hat", // French, Spanish, Italian
    "le", "la", "les", "un", "une", "de", "du", "et", "ou", "à", "au", "en", "el", "los", "las",
    "y", "del", "al", "con", "por", "para", "il", "lo", "gli", "e", "di", "da", "per",
];

/// Lowercase word without surrounding punctuation.
fn bare(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

fn last_char(word: &str) -> Option<char> {
    word.trim_end_matches(['"', '\'', ')', ']', '”', '’', '»', '“', '«'])
        .chars()
        .last()
}

fn ends_sentence(word: &str) -> bool {
    matches!(last_char(word), Some('.' | '?' | '!' | '…'))
}

fn ends_clause(word: &str) -> bool {
    matches!(last_char(word), Some(',' | ';' | ':' | '–' | '—'))
}

fn is_bad_end(word: &str) -> bool {
    !ends_clause(word) && !ends_sentence(word) && BAD_END.contains(&bare(word).as_str())
}

fn capitalized(word: &str) -> bool {
    word.chars()
        .find(|c| c.is_alphabetic())
        .is_some_and(char::is_uppercase)
}

/// Two capitalized words with no punctuation between them: probably a name ("Ann Lee").
fn is_name_pair(a: &str, b: &str) -> bool {
    capitalized(a) && capitalized(b) && !ends_clause(a) && !ends_sentence(a) && a.len() > 1
}

/// Cost of breaking between `last` and `next` (negative: a good place to break).
fn boundary_cost(last: &str, next: &str) -> f64 {
    if ends_sentence(last) {
        -1.5
    } else if ends_clause(last) {
        -0.8
    } else if is_bad_end(last) {
        1.2
    } else if is_name_pair(last, next) {
        0.8
    } else {
        0.0
    }
}

fn text_len(words: &[&str]) -> usize {
    words.iter().map(|w| w.chars().count()).sum::<usize>() + words.len().saturating_sub(1)
}

/// Lays `words` out in at most `rules.max_lines` lines: one line when it fits, else the best
/// two-line break (good break point, lines of similar length, the lower one longer).
fn layout(words: &[&str], rules: &SubtitleRules) -> Option<(Vec<String>, f64)> {
    let total = text_len(words);
    if total <= rules.max_chars {
        return Some((vec![words.join(" ")], 0.0));
    }
    if rules.max_lines < 2 || words.len() < 2 {
        return None;
    }
    let mut best: Option<(usize, f64)> = None;
    for k in 1..words.len() {
        let (a, b) = (text_len(&words[..k]), text_len(&words[k..]));
        if a > rules.max_chars || b > rules.max_chars {
            continue;
        }
        let width = rules.max_chars as f64;
        let mut cost = 0.3 + (a as f64 - b as f64).abs() / width;
        if a > b {
            cost += 0.2 * (a - b) as f64 / width;
        }
        cost += 0.8 * boundary_cost(words[k - 1], words[k]);
        if best.is_none_or(|(_, c)| cost < c) {
            best = Some((k, cost));
        }
    }
    let (k, cost) = best?;
    Some((vec![words[..k].join(" "), words[k..].join(" ")], cost))
}

/// Cost of one subtitle made of `ws[i..j]` and its lines, or `None` when it can't respect the
/// rules (a single word is always allowed).
fn cue_cost(ws: &[Word], i: usize, j: usize, rules: &SubtitleRules) -> Option<(f64, Vec<String>)> {
    let words: Vec<&str> = ws[i..j].iter().map(|w| w.text.as_str()).collect();
    let single = j - i == 1;
    let (lines, layout_cost) = match layout(&words, rules) {
        Some(l) => l,
        None if single => (vec![words[0].to_string()], 5.0),
        None => return None,
    };
    let chars = text_len(&words) as f64;
    let duration = (ws[j - 1].end - ws[i].start).max(0.0);
    if duration > rules.max_duration && !single {
        return None;
    }
    let mut cost = 1.0 + layout_cost;
    // The subtitle can stay up until just before the next one (or a while into the pause
    // that ends the block), so it needs that long to be read at the allowed speed.
    let room = match ws.get(j) {
        Some(next) => next.start - rules.min_gap - ws[i].start,
        None => duration + BLOCK_PAUSE - rules.min_gap,
    };
    let have = room.min(rules.max_duration).max(duration);
    let need = (chars / rules.max_cps).max(rules.min_duration);
    if need > have {
        cost += (need - have) * 3.0;
    }
    // One sentence per subtitle where possible.
    cost += 0.6
        * ws[i..j - 1]
            .iter()
            .filter(|w| ends_sentence(&w.text))
            .count() as f64;
    let capacity = (rules.max_chars * rules.max_lines) as f64;
    cost += (1.0 - (chars / capacity).min(1.0)) * 0.3;
    if j < ws.len() {
        let pause = (ws[j].start - ws[j - 1].end).max(0.0);
        cost += boundary_cost(&ws[j - 1].text, &ws[j].text) - pause.min(1.0) * 1.5;
    }
    Some((cost, lines))
}

/// Lays recognised words out as subtitles following `rules`: each block between long pauses
/// is split where the total cost is lowest (dynamic programming over word boundaries), then
/// timed to the speech with the minimum duration, reading speed, gap and linger rules.
pub fn segment(words: &[Word], rules: &SubtitleRules) -> Vec<Caption> {
    let words: Vec<Word> = words
        .iter()
        .filter(|w| !w.text.trim().is_empty())
        .cloned()
        .collect();
    let mut pieces: Vec<(usize, usize, Vec<String>)> = Vec::new();
    let mut block_start = 0;
    for k in 1..=words.len() {
        let ends = k == words.len() || words[k].start - words[k - 1].end >= BLOCK_PAUSE;
        if !ends {
            continue;
        }
        let block = &words[block_start..k];
        // Longest subtitle in words worth trying: the character limit caps it anyway.
        let window = (rules.max_chars * rules.max_lines / 2).max(4);
        let n = block.len();
        let mut best: Vec<Option<(f64, usize, Vec<String>)>> = vec![None; n + 1];
        best[0] = Some((0.0, 0, Vec::new()));
        for j in 1..=n {
            for i in j.saturating_sub(window)..j {
                let Some((base, _, _)) = best[i].as_ref() else {
                    continue;
                };
                let base = *base;
                let Some((cost, lines)) = cue_cost(block, i, j, rules) else {
                    continue;
                };
                let total = base + cost;
                if best[j].as_ref().is_none_or(|(c, _, _)| total < *c) {
                    best[j] = Some((total, i, lines));
                }
            }
        }
        let mut cut = n;
        let mut found = Vec::new();
        while cut > 0 {
            let (_, i, lines) = best[cut].clone().expect("every prefix is reachable");
            found.push((block_start + i, block_start + cut, lines));
            cut = i;
        }
        found.reverse();
        pieces.extend(found);
        block_start = k;
    }
    time_cues(&words, &pieces, rules)
}

fn time_cues(
    words: &[Word],
    pieces: &[(usize, usize, Vec<String>)],
    rules: &SubtitleRules,
) -> Vec<Caption> {
    let mut out: Vec<Caption> = Vec::with_capacity(pieces.len());
    for (k, (i, j, lines)) in pieces.iter().enumerate() {
        let start = words[*i].start;
        let spoken_end = words[j - 1].end.max(start);
        let chars = lines.iter().map(|l| l.chars().count()).sum::<usize>() as f64;
        let mut end = (spoken_end + rules.linger)
            .max(start + rules.min_duration)
            .max(start + chars / rules.max_cps);
        end = end.min((start + rules.max_duration).max(spoken_end));
        if let Some((ni, _, _)) = pieces.get(k + 1) {
            let next = words[*ni].start;
            let latest = next - rules.min_gap;
            end = end.min(latest);
            if latest - end < rules.close_gap - rules.min_gap {
                end = latest;
            }
            end = end.max(spoken_end.min(latest));
        }
        out.push(Caption {
            start,
            end: end.max(start + 0.05),
            text: lines.join("\n"),
            kind: CaptionKind::Speech,
        });
    }
    out
}

/// Re-wraps edited caption text into at most `rules.max_lines` lines with the same
/// line-break rules as [`segment`] (a text too long for them is wrapped greedily).
pub fn wrap_text(text: &str, rules: &SubtitleRules) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return String::new();
    }
    if let Some((lines, _)) = layout(&words, rules) {
        return lines.join("\n");
    }
    let mut lines: Vec<String> = Vec::new();
    for w in words {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + w.chars().count() <= rules.max_chars => {
                line.push(' ');
                line.push_str(w);
            }
            _ => lines.push(w.to_string()),
        }
    }
    lines.join("\n")
}

/// Words of `text` spread over `start..end` in proportion to their length (for text typed
/// by hand, which has no recognised timing).
pub fn retime_words(start: f64, end: f64, text: &str) -> Vec<Word> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let total: usize = words
        .iter()
        .map(|w| w.chars().count() + 1)
        .sum::<usize>()
        .max(1);
    let span = (end - start).max(0.0);
    let mut t = start;
    words
        .into_iter()
        .map(|w| {
            let len = span * (w.chars().count() + 1) as f64 / total as f64;
            let word = Word::new(t, t + len * 0.9, w);
            t += len;
            word
        })
        .collect()
}

/// The rules for the project's speech: its preset in its language.
pub fn project_rules(project: &VideoProject) -> SubtitleRules {
    project
        .caption_style
        .preset
        .rules(project.language.as_deref())
}

/// Lays the transcript out again with the project's rules: speech captions are replaced,
/// notes and sound captions kept. Does nothing without a transcript.
pub fn relayout_speech(project: &mut VideoProject) -> bool {
    if project.transcript.is_empty() {
        return false;
    }
    let speech = segment(&project.transcript, &project_rules(project));
    project.captions.retain(|c| c.kind != CaptionKind::Speech);
    project.captions.extend(speech);
    sort_captions(&mut project.captions);
    true
}

/// Replaces the music captions with fresh ones (when `caption_style.music_cues` is on and
/// music plays) in the speech language.
pub fn refresh_music_cues(project: &mut VideoProject) {
    project.captions.retain(|c| c.kind != CaptionKind::Sound);
    if project.caption_style.music_cues {
        let label = music_label(project.language.as_deref());
        let cues = music_cues(project, label);
        project.captions.extend(cues);
    }
    sort_captions(&mut project.captions);
}

pub fn sort_captions(captions: &mut [Caption]) {
    captions.sort_by(|a, b| a.start.total_cmp(&b.start));
}

/// A speech caption's text was edited: its words in the transcript are replaced by the new
/// text (timed across the caption), so laying out again keeps the edit.
pub fn edit_transcript(project: &mut VideoProject, start: f64, end: f64, text: &str) {
    if project.transcript.is_empty() {
        return;
    }
    let inside = |w: &Word| {
        let mid = (w.start + w.end) / 2.0;
        mid >= start && mid < end
    };
    let at = project
        .transcript
        .iter()
        .position(inside)
        .unwrap_or_else(|| project.transcript.partition_point(|w| w.start < start));
    project.transcript.retain(|w| !inside(w));
    let words = retime_words(start, end, text);
    let at = at.min(project.transcript.len());
    project.transcript.splice(at..at, words);
}

/// Find & replace over the transcript and every caption (whole words, any case). With a
/// transcript the speech is laid out again from it, so a phrase split across two
/// subtitles is found too. Returns how many replacements were made.
pub fn replace_everywhere(project: &mut VideoProject, from: &str, to: &str) -> usize {
    let in_words = apply_glossary(
        &mut project.transcript,
        &[(from.to_string(), to.to_string())],
    );
    let from_transcript = !project.transcript.is_empty();
    if in_words > 0 {
        relayout_speech(project);
    }
    let rules = project_rules(project);
    let mut count = in_words;
    for c in &mut project.captions {
        if from_transcript && c.kind == CaptionKind::Speech {
            continue;
        }
        let (text, n) = replace_words(&c.text.replace('\n', " "), from, to);
        if n > 0 {
            c.text = if c.kind == CaptionKind::Speech {
                wrap_text(&text, &rules)
            } else {
                text
            };
            count += n;
        }
    }
    count
}

/// A subtitle on the exported timeline (output seconds).
#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub kind: CaptionKind,
}

/// Every caption mapped onto the exported timeline: trimmed and cut parts dropped, speed
/// changes applied (a caption across a cut runs on over it). Sorted by start.
pub fn output_cues(project: &VideoProject) -> Vec<Cue> {
    let mut out = Vec::new();
    for c in &project.captions {
        if c.text.trim().is_empty() {
            continue;
        }
        for (a, b) in motion::source_range_to_output(project, c.start, c.end) {
            if b - a >= 0.2 {
                out.push(Cue {
                    start: a,
                    end: b,
                    text: c.text.trim().to_string(),
                    kind: c.kind,
                });
            }
        }
    }
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    out
}

fn clock(t: f64, sep: char) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02}{sep}{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

fn clean(text: &str) -> String {
    text.replace("-->", "→")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// SubRip (.srt): numbered cues with `HH:MM:SS,mmm` times.
pub fn to_srt(cues: &[Cue]) -> String {
    let mut out = String::new();
    for (i, c) in cues.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            clock(c.start, ','),
            clock(c.end, ','),
            clean(&c.text)
        ));
    }
    out
}

/// WebVTT (.vtt). Step notes sit at the top of the picture (`line:0`).
pub fn to_vtt(cues: &[Cue]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for c in cues {
        let text = clean(&c.text)
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let settings = if c.kind == CaptionKind::Note {
            " line:0"
        } else {
            ""
        };
        out.push_str(&format!(
            "{} --> {}{settings}\n{text}\n\n",
            clock(c.start, '.'),
            clock(c.end, '.')
        ));
    }
    out
}

/// Where someone speaks (source seconds, sorted, merged): voice detection when it ran, else
/// the speech captions.
pub fn speech_ranges(project: &VideoProject) -> Vec<(f64, f64)> {
    let mut ranges: Vec<(f64, f64)> = match &project.speech {
        Some(s) => s.clone(),
        None => project
            .captions
            .iter()
            .filter(|c| c.kind == CaptionKind::Speech)
            .map(|c| (c.start, c.end))
            .collect(),
    };
    ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
    merge_ranges(ranges, 0.0)
}

/// Whether the project knows where speech is (voice detection ran or captions exist).
pub fn knows_speech(project: &VideoProject) -> bool {
    project.speech.is_some()
        || project
            .captions
            .iter()
            .any(|c| c.kind == CaptionKind::Speech)
}

/// Stretches of the kept timeline (source seconds) at least `min_len` long where nobody
/// speaks: the places a silent tutorial needs step notes.
pub fn silent_gaps(project: &VideoProject, min_len: f64) -> Vec<(f64, f64)> {
    let speech = speech_ranges(project);
    let mut gaps = Vec::new();
    for (s, e) in project.segments() {
        let mut t = s;
        for &(a, b) in speech.iter().filter(|r| r.1 > s && r.0 < e) {
            if a - t >= min_len {
                gaps.push((t, a));
            }
            t = t.max(b);
        }
        if e - t >= min_len {
            gaps.push((t, e));
        }
    }
    gaps
}

/// Speech ranges on the exported timeline, for ducking.
pub fn output_speech(project: &VideoProject) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for (a, b) in speech_ranges(project) {
        out.extend(motion::source_range_to_output(project, a, b));
    }
    duck_regions(&out)
}

/// The SDH label for instrumental music in `language`.
pub fn music_label(language: Option<&str>) -> &'static str {
    match language.map(|l| l.get(..2).unwrap_or(l)) {
        Some("sk") => "[hrá hudba]",
        Some("cs") => "[hraje hudba]",
        Some("de") => "[Musik]",
        Some("fr") => "[musique]",
        Some("es") => "[música]",
        Some("it") => "[musica]",
        Some("pl") => "[muzyka]",
        Some("pt") => "[música]",
        Some("nl") => "[muziek]",
        _ => "[music playing]",
    }
}

/// Sound captions for the music: one at the start of every stretch of at least 5 s where
/// music plays and nobody speaks (DCMP: shorter background music isn't captioned), shown for
/// up to 3.5 s. Source seconds.
pub fn music_cues(project: &VideoProject, label: &str) -> Vec<Caption> {
    let len = project.output_duration();
    let music = project.soundtrack.music_spans(len);
    let speech: Vec<(f64, f64)> = output_speech(project);
    let mut out = Vec::new();
    for (ms, me) in music {
        let mut quiet = Vec::new();
        let mut t = ms;
        for &(a, b) in speech.iter().filter(|r| r.1 > ms && r.0 < me) {
            if a > t {
                quiet.push((t, a));
            }
            t = t.max(b);
        }
        if me > t {
            quiet.push((t, me));
        }
        for (a, b) in quiet {
            if b - a < 5.0 {
                continue;
            }
            let start = motion::output_to_source(project, a);
            let end = motion::output_to_source(project, (a + 3.5).min(b));
            if end - start >= 0.5 {
                out.push(Caption {
                    start,
                    end,
                    text: label.to_string(),
                    kind: CaptionKind::Sound,
                });
            }
        }
    }
    out
}

fn chapter_clock(t: f64, hours: bool) -> String {
    let s = t.max(0.0).round() as u64;
    if hours {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// A YouTube chapter list from the step notes ("0:00 Intro", one per line), following
/// YouTube's rules: the first chapter at 0:00, at least three, each at least 10 s long.
/// `None` when the notes don't make three such chapters.
pub fn chapters(project: &VideoProject, intro: &str) -> Option<String> {
    let len = project.output_duration();
    let mut notes: Vec<(f64, String)> = output_cues(project)
        .into_iter()
        .filter(|c| c.kind == CaptionKind::Note)
        .map(|c| {
            let title = c.text.lines().next().unwrap_or_default().trim().to_string();
            (c.start, title)
        })
        .filter(|(_, title)| !title.is_empty())
        .collect();
    notes.dedup_by(|b, a| a.1 == b.1);
    let mut list: Vec<(f64, String)> = Vec::new();
    if notes.first().is_none_or(|n| n.0 >= 10.0) {
        list.push((0.0, intro.to_string()));
    } else if let Some(first) = notes.first_mut() {
        first.0 = 0.0;
    }
    for (t, title) in notes {
        if list.last().is_some_and(|last| t - last.0 < 10.0) || len - t < 10.0 {
            continue;
        }
        list.push((t, title));
    }
    if list.len() < 3 {
        return None;
    }
    let hours = len >= 3600.0;
    Some(
        list.iter()
            .map(|(t, title)| format!("{} {title}", chapter_clock(*t, hours)))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// What happened at a step: a click at a point of the video, or a keyboard shortcut.
#[derive(Debug, Clone, PartialEq)]
pub enum StepEvent {
    Click { x: f32, y: f32 },
    Keys(String),
}

/// Where a step note fits (source seconds) and the event it describes.
#[derive(Debug, Clone, PartialEq)]
pub struct StepSlot {
    pub start: f64,
    pub end: f64,
    /// Source time of the click or shortcut.
    pub at: f64,
    pub event: StepEvent,
}

/// Slots for step notes: every click and shortcut inside a silent gap of at least
/// `min_gap` seconds, at least 2.5 s after the previous slot, each lasting until just before
/// the next one (1.5–5 s) and never past the end of its gap.
pub fn step_slots(project: &VideoProject, min_gap: f64) -> Vec<StepSlot> {
    const SPACING: f64 = 2.5;
    let gaps = silent_gaps(project, min_gap);
    let mut events: Vec<(f64, StepEvent)> = project
        .clicks
        .iter()
        .map(|c| (c.t, StepEvent::Click { x: c.x, y: c.y }))
        .chain(
            project
                .keys
                .iter()
                .map(|k| (k.t, StepEvent::Keys(k.keys.clone()))),
        )
        .collect();
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut slots: Vec<StepSlot> = Vec::new();
    for (gs, ge) in gaps {
        let inside: Vec<&(f64, StepEvent)> =
            events.iter().filter(|(t, _)| *t >= gs && *t < ge).collect();
        let mut chosen: Vec<&(f64, StepEvent)> = Vec::new();
        for e in inside {
            if chosen.last().is_none_or(|last| e.0 - last.0 >= SPACING) {
                chosen.push(e);
            }
        }
        for (k, (t, event)) in chosen.iter().map(|e| (e.0, &e.1)).enumerate() {
            let start = (t - 0.3).max(gs);
            let next = chosen.get(k + 1).map_or(ge, |n| (n.0 - 0.3).max(start));
            let end = (next - 0.1).min(start + 5.0).min(ge);
            if end - start < 1.5 {
                continue;
            }
            slots.push(StepSlot {
                start,
                end,
                at: t,
                event: event.clone(),
            });
        }
    }
    slots
}

/// The note for a step in `language`: "Click “Save”" or "Press Ctrl+S". `None` for a click
/// whose target has no readable label.
pub fn step_text(event: &StepEvent, label: Option<&str>, language: Option<&str>) -> Option<String> {
    let lang = language.map(|l| l.get(..2).unwrap_or(l));
    match event {
        StepEvent::Click { .. } => {
            let label = label.map(str::trim).filter(|l| !l.is_empty())?;
            Some(match lang {
                Some("sk") => format!("Kliknite na „{label}“"),
                Some("cs") => format!("Klikněte na „{label}“"),
                Some("de") => format!("Klicken Sie auf „{label}“"),
                _ => format!("Click “{label}”"),
            })
        }
        StepEvent::Keys(keys) => {
            let keys = keys.trim();
            if keys.is_empty() {
                return None;
            }
            Some(match lang {
                Some("sk") => format!("Stlačte {keys}"),
                Some("cs") => format!("Stiskněte {keys}"),
                Some("de") => format!("Drücken Sie {keys}"),
                _ => format!("Press {keys}"),
            })
        }
    }
}

/// Tidies a label read from the screen for a step note: one line, no trailing colon or
/// ellipsis, at most 40 characters.
pub fn clean_label(raw: &str) -> Option<String> {
    let one = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let one = one.trim_end_matches([':', '…', '.', '>', '›']).trim();
    if one.chars().filter(|c| c.is_alphanumeric()).count() < 2 {
        return None;
    }
    let mut out: String = one.chars().take(40).collect();
    if one.chars().count() > 40 {
        out.push('…');
    }
    Some(out)
}

fn split_words(text: &str) -> Vec<String> {
    text.split_whitespace().map(bare).collect()
}

fn leading_punct(word: &str) -> &str {
    &word[..word.find(char::is_alphanumeric).unwrap_or(word.len())]
}

fn trailing_punct(word: &str) -> &str {
    let end = word
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_alphanumeric())
        .map_or(0, |(i, c)| i + c.len_utf8());
    &word[end..]
}

/// The glossary phrase as bare words, or `None` when it can't match anything.
fn needle(from: &str, to: &str) -> Option<Vec<String>> {
    let words = split_words(from);
    (!words.is_empty() && !words.iter().any(String::is_empty) && !to.trim().is_empty())
        .then_some(words)
}

fn matches_at(words: &[&str], needle: &[String]) -> bool {
    words.len() >= needle.len() && needle.iter().zip(words).all(|(n, w)| bare(w) == *n)
}

/// Replaces phrases in recognised words (case-insensitive, whole words), e.g. a product name
/// the model splits or misspells. A replacement keeps the first word's start, the last
/// word's end and the punctuation around the matched words. Returns how many matched.
pub fn apply_glossary(words: &mut Vec<Word>, glossary: &[(String, String)]) -> usize {
    let mut count = 0;
    for (from, to) in glossary {
        let Some(needle) = needle(from, to) else {
            continue;
        };
        let mut i = 0;
        while i < words.len() {
            let texts: Vec<&str> = words[i..].iter().map(|w| w.text.as_str()).collect();
            if !matches_at(&texts, &needle) {
                i += 1;
                continue;
            }
            let last = i + needle.len() - 1;
            let text = format!(
                "{}{}{}",
                leading_punct(&words[i].text),
                to.trim(),
                trailing_punct(&words[last].text)
            );
            let replacement = Word::new(words[i].start, words[last].end, text);
            words.splice(i..=last, [replacement]);
            count += 1;
            i += 1;
        }
    }
    count
}

/// Replaces whole-word, case-insensitive occurrences of `from` in caption text, keeping its
/// line breaks and punctuation. Returns the new text and how many were replaced.
pub fn replace_words(text: &str, from: &str, to: &str) -> (String, usize) {
    let Some(needle) = needle(from, to) else {
        return (text.to_string(), 0);
    };
    // Each word with the whitespace that follows it.
    let lead = &text[..text.len() - text.trim_start().len()];
    let mut tokens: Vec<(&str, &str)> = Vec::new();
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        let w = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let after = &rest[w..];
        let s = after.len() - after.trim_start().len();
        tokens.push((&rest[..w], &after[..s]));
        rest = &after[s..];
    }
    let words: Vec<&str> = tokens.iter().map(|t| t.0).collect();
    let mut out = String::from(lead);
    let mut count = 0;
    let mut i = 0;
    while i < tokens.len() {
        if matches_at(&words[i..], &needle) {
            let last = i + needle.len() - 1;
            out.push_str(leading_punct(words[i]));
            out.push_str(to.trim());
            out.push_str(trailing_punct(words[last]));
            out.push_str(tokens[last].1);
            count += 1;
            i = last + 1;
        } else {
            out.push_str(tokens[i].0);
            out.push_str(tokens[i].1);
            i += 1;
        }
    }
    (out, count)
}

/// Guesses the language of recognised text from letters only some languages use. `None`
/// when nothing gives it away (callers treat that as English).
pub fn guess_language(text: &str) -> Option<&'static str> {
    let lower: String = text.to_lowercase();
    let has_l = |set: &str| lower.chars().any(|c| set.contains(c));
    if has_l("іїєґ") {
        return Some("uk");
    }
    if lower.chars().any(|c| ('а'..='я').contains(&c)) {
        return Some(if has_l("ъ") && !has_l("ы") {
            "bg"
        } else {
            "ru"
        });
    }
    if has_l("ěřů") {
        return Some("cs");
    }
    if has_l("ľĺŕô") || (has_l("ä") && has_l("čšžýťň")) {
        return Some("sk");
    }
    if has_l("ßöü") || (has_l("ä") && !has_l("čšž")) {
        return Some("de");
    }
    if has_l("ąęłśźż") {
        return Some("pl");
    }
    if has_l("őű") {
        return Some("hu");
    }
    if has_l("ñ¿¡") {
        return Some("es");
    }
    if has_l("ãõ") {
        return Some("pt");
    }
    if has_l("ășț") {
        return Some("ro");
    }
    if has_l("đ") {
        return Some("hr");
    }
    if has_l("àèêçœâîûù") {
        return Some(if has_l("ì") { "it" } else { "fr" });
    }
    if has_l("čšž") {
        return Some(if has_l("ć") { "hr" } else { "sk" });
    }
    if text.chars().any(|c| c.is_alphabetic()) {
        Some("en")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::soundtrack::MusicClip;

    /// Words spoken one after another at `rate` words per second from `start`.
    fn speak(start: f64, text: &str, rate: f64) -> Vec<Word> {
        text.split_whitespace()
            .enumerate()
            .map(|(i, w)| {
                let s = start + i as f64 / rate;
                Word::new(s, s + 0.8 / rate, w)
            })
            .collect()
    }

    fn rules() -> SubtitleRules {
        SubtitlePreset::Standard.rules(Some("en"))
    }

    #[test]
    fn short_speech_stays_on_one_line() {
        let words = speak(1.0, "Open the settings page.", 3.0);
        let cues = segment(&words, &rules());
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, "Open the settings page.");
        assert_eq!(cues[0].start, 1.0);
        assert!(cues[0].end - cues[0].start >= 5.0 / 6.0);
    }

    #[test]
    fn long_speech_respects_every_limit() {
        let text = "In this video we export the monthly report as a PDF file, so the whole \
                    team can read it without opening the app again. First open the Reports \
                    page, choose the month at the top and press Export, then pick a folder \
                    for the file and give it a name everyone recognises.";
        let words = speak(0.5, text, 2.8);
        let r = rules();
        let cues = segment(&words, &r);
        assert!(cues.len() >= 4, "{cues:#?}");
        for c in &cues {
            let lines: Vec<&str> = c.text.lines().collect();
            assert!(lines.len() <= r.max_lines, "{c:?}");
            assert!(
                lines.iter().all(|l| l.chars().count() <= r.max_chars),
                "{c:?}"
            );
            assert!(c.end - c.start <= r.max_duration + 1e-9, "{c:?}");
            assert!(c.end - c.start >= r.min_duration - 1e-9, "{c:?}");
            for line in &lines {
                let last = line.split_whitespace().last().unwrap();
                assert!(
                    !is_bad_end(last) || lines.len() == 1,
                    "line ends on {last:?}: {c:?}"
                );
            }
        }
        for w in cues.windows(2) {
            assert!(w[1].start - w[0].end >= r.min_gap - 1e-9, "{w:?}");
        }
        // Every word appears exactly once, in order.
        let joined: Vec<String> = cues
            .iter()
            .flat_map(|c| c.text.split_whitespace().map(str::to_string))
            .collect();
        let original: Vec<String> = text.split_whitespace().map(str::to_string).collect();
        assert_eq!(joined, original);
    }

    #[test]
    fn sentences_and_pauses_end_subtitles() {
        let mut words = speak(0.0, "That is all for today.", 3.0);
        words.extend(speak(1.8, "Next time we look at refunds.", 3.0));
        let cues = segment(&words, &rules());
        assert_eq!(cues.len(), 2, "{cues:#?}");
        assert!(cues[0].text.ends_with("today."));
        let mut paused = speak(0.0, "Copy the token", 3.0);
        paused.extend(speak(3.0, "and paste it here", 3.0));
        let cues = segment(&paused, &rules());
        assert_eq!(cues.len(), 2, "a 2 s pause splits: {cues:#?}");
        assert!(cues[0].end <= cues[1].start);
    }

    #[test]
    fn small_gaps_are_closed_and_reading_speed_extends_time() {
        let mut words = speak(0.0, "Click Save.", 4.0);
        words.extend(speak(1.0, "Done.", 4.0));
        let cues = segment(&words, &rules());
        assert_eq!(cues.len(), 2);
        assert!((cues[1].start - cues[0].end - rules().min_gap).abs() < 1e-9);
        let fast = speak(
            0.0,
            "Supercalifragilistic expialidocious extraordinarily",
            20.0,
        );
        let cues = segment(&fast, &rules());
        let chars = cues[0].text.chars().filter(|c| *c != '\n').count() as f64;
        assert!(cues[0].end - cues[0].start >= chars / rules().max_cps - 1e-9);
    }

    #[test]
    fn short_preset_uses_single_lines() {
        let words = speak(
            0.0,
            "Choose the month at the top and press the Export button.",
            3.0,
        );
        let r = SubtitlePreset::Short.rules(Some("en"));
        let cues = segment(&words, &r);
        assert!(cues.len() >= 2);
        assert!(
            cues.iter()
                .all(|c| !c.text.contains('\n') && c.text.chars().count() <= 32)
        );
    }

    #[test]
    fn line_breaks_avoid_function_words() {
        let words: Vec<&str> =
            "We open the reports page of the desktop app and go to the export settings"
                .split(' ')
                .collect();
        let (lines, _) = layout(&words, &rules()).unwrap();
        assert_eq!(lines.len(), 2);
        let end = lines[0].split(' ').next_back().unwrap();
        assert!(!is_bad_end(end), "{lines:?}");
    }

    #[test]
    fn srt_and_vtt_output() {
        let cues = vec![
            Cue {
                start: 1.0,
                end: 3.5,
                text: "Hello <world> & you".into(),
                kind: CaptionKind::Speech,
            },
            Cue {
                start: 3661.25,
                end: 3663.0,
                text: "Click “Save”\n".into(),
                kind: CaptionKind::Note,
            },
        ];
        assert_eq!(
            to_srt(&cues),
            "1\n00:00:01,000 --> 00:00:03,500\nHello <world> & you\n\n\
             2\n01:01:01,250 --> 01:01:03,000\nClick “Save”\n\n"
        );
        assert_eq!(
            to_vtt(&cues),
            "WEBVTT\n\n00:00:01.000 --> 00:00:03.500\nHello &lt;world&gt; &amp; you\n\n\
             01:01:01.250 --> 01:01:03.000 line:0\nClick “Save”\n\n"
        );
    }

    #[test]
    fn output_cues_follow_cuts_and_speed() {
        let mut p = VideoProject::new("a.mp4".into(), 60.0, 1920, 1080);
        p.set_trim(5.0, 50.0);
        p.add_cut(10.0, 20.0);
        p.captions = vec![
            Caption::speech(6.0, 8.0, "before the cut"),
            Caption::speech(9.0, 22.0, "across the cut"),
            Caption::speech(12.0, 14.0, "inside the cut"),
        ];
        let cues = output_cues(&p);
        assert_eq!(cues.len(), 2, "{cues:#?}");
        assert_eq!((cues[0].start, cues[0].end), (1.0, 3.0));
        assert_eq!((cues[1].start, cues[1].end), (4.0, 7.0));
        p.speeds.push(crate::video::SpeedSegment {
            start: 20.0,
            end: 30.0,
            rate: 2.0,
        });
        let cues = output_cues(&p);
        assert!((cues[1].end - 6.0).abs() < 1e-9, "{cues:#?}");
    }

    #[test]
    fn silent_gaps_skip_speech_and_cuts() {
        let mut p = VideoProject::new("a.mp4".into(), 60.0, 1920, 1080);
        assert!(!knows_speech(&p));
        p.speech = Some(vec![(2.0, 6.0), (20.0, 25.0)]);
        p.add_cut(30.0, 40.0);
        assert!(knows_speech(&p));
        assert_eq!(
            silent_gaps(&p, 3.0),
            vec![(6.0, 20.0), (25.0, 30.0), (40.0, 60.0)]
        );
        p.speech = Some(Vec::new());
        assert_eq!(silent_gaps(&p, 3.0), vec![(0.0, 30.0), (40.0, 60.0)]);
    }

    #[test]
    fn music_cues_only_for_long_music_without_speech() {
        let mut p = VideoProject::new("a.mp4".into(), 60.0, 1920, 1080);
        p.speech = Some(vec![(0.0, 10.0), (20.0, 23.0)]);
        p.soundtrack
            .music
            .push(MusicClip::new(1, "m.mp3".into(), 120.0));
        let cues = music_cues(&p, music_label(Some("en")));
        assert_eq!(cues.len(), 2, "{cues:#?}");
        assert_eq!(cues[0].text, "[music playing]");
        assert!((cues[0].start - 10.0).abs() < 1e-9 && (cues[0].end - 13.5).abs() < 1e-9);
        assert!((cues[1].start - 23.0).abs() < 1e-9);
        assert!(cues.iter().all(|c| c.kind == CaptionKind::Sound));
    }

    #[test]
    fn chapters_need_three_ten_second_sections() {
        let mut p = VideoProject::new("a.mp4".into(), 120.0, 1920, 1080);
        p.captions = vec![
            Caption::note(15.0, 18.0, "Open the report"),
            Caption::note(20.0, 22.0, "Too close"),
            Caption::note(40.0, 43.0, "Pick a format"),
            Caption::note(115.0, 118.0, "Too late"),
        ];
        assert_eq!(
            chapters(&p, "Intro").unwrap(),
            "0:00 Intro\n0:15 Open the report\n0:40 Pick a format"
        );
        p.captions.truncate(1);
        assert_eq!(chapters(&p, "Intro"), None);
    }

    #[test]
    fn step_slots_sit_in_silence() {
        let mut p = VideoProject::new("a.mp4".into(), 40.0, 1920, 1080);
        p.speech = Some(vec![(0.0, 5.0)]);
        p.clicks = vec![
            crate::cursor::Click {
                t: 3.0,
                x: 1.0,
                y: 1.0,
            },
            crate::cursor::Click {
                t: 8.0,
                x: 100.0,
                y: 200.0,
            },
            crate::cursor::Click {
                t: 9.0,
                x: 5.0,
                y: 5.0,
            },
            crate::cursor::Click {
                t: 14.0,
                x: 300.0,
                y: 400.0,
            },
        ];
        p.keys = vec![crate::keys::KeyStroke {
            t: 20.0,
            keys: "Ctrl+V".into(),
        }];
        let slots = step_slots(&p, 2.0);
        assert_eq!(slots.len(), 3, "{slots:#?}");
        assert_eq!(slots[0].event, StepEvent::Click { x: 100.0, y: 200.0 });
        assert!((slots[0].start - 7.7).abs() < 1e-9 && slots[0].end <= 13.7);
        assert_eq!(slots[2].event, StepEvent::Keys("Ctrl+V".into()));
        assert!(slots[2].end <= 25.0 + 1e-9);
        assert_eq!(
            step_text(&slots[0].event, Some("Export"), None).unwrap(),
            "Click “Export”"
        );
        assert_eq!(
            step_text(&slots[2].event, None, Some("sk")).unwrap(),
            "Stlačte Ctrl+V"
        );
        assert_eq!(step_text(&slots[0].event, None, None), None);
    }

    #[test]
    fn glossary_fixes_split_and_misspelt_names() {
        let mut words = speak(0.0, "Open snap tern, then paste the web hook URL.", 3.0);
        let n = apply_glossary(
            &mut words,
            &[
                ("snap tern".into(), "Snaptern".into()),
                ("WEB HOOK".into(), "webhook".into()),
            ],
        );
        assert_eq!(n, 2);
        let text: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(
            text,
            [
                "Open",
                "Snaptern,",
                "then",
                "paste",
                "the",
                "webhook",
                "URL."
            ]
        );
        assert_eq!(words[1].start, 1.0 / 3.0);
        assert!((words[1].end - (2.0 / 3.0 + 0.8 / 3.0)).abs() < 1e-9);
        let (fixed, count) = replace_words(
            "Paste the web hook URL\ninto (web hook).",
            "web hook",
            "webhook",
        );
        assert_eq!(count, 2);
        assert_eq!(fixed, "Paste the webhook URL\ninto (webhook).");
        assert_eq!(
            replace_words("nothing here", "web hook", "x"),
            ("nothing here".into(), 0)
        );
    }

    #[test]
    fn edits_survive_a_new_layout() {
        let mut p = VideoProject::new("a.mp4".into(), 30.0, 1920, 1080);
        p.transcript = speak(1.0, "We open the reports page and press export.", 3.0);
        assert!(relayout_speech(&mut p));
        p.captions.push(Caption::note(10.0, 12.0, "Click “Export”"));
        assert_eq!(p.captions.len(), 2);
        let c = p.captions[0].clone();
        edit_transcript(
            &mut p,
            c.start,
            c.end,
            "We open the Reports page and press Export.",
        );
        p.caption_style.preset = SubtitlePreset::Short;
        assert!(relayout_speech(&mut p));
        let speech: Vec<String> = p
            .captions
            .iter()
            .filter(|c| c.kind == CaptionKind::Speech)
            .map(|c| c.text.clone())
            .collect();
        assert!(speech.len() >= 2, "{speech:?}");
        assert!(speech.join(" ").contains("Reports"));
        assert!(p.captions.iter().any(|c| c.kind == CaptionKind::Note));
        assert_eq!(
            replace_everywhere(&mut p, "reports page", "Reports screen"),
            1,
            "{:?}",
            p.captions
        );
        assert!(p.transcript.iter().any(|w| w.text == "Reports screen"));
        assert_eq!(wrap_text(" short   text ", &rules()), "short text");
        assert_eq!(
            wrap_text(
                "one two three four five six seven eight nine ten eleven",
                &rules()
            ),
            "one two three four five six\nseven eight nine ten eleven"
        );
        assert_eq!(
            wrap_text(
                "We open the reports page of the desktop app and go to the export settings",
                &rules()
            )
            .lines()
            .count(),
            2
        );
    }

    #[test]
    fn music_cues_follow_the_toggle() {
        let mut p = VideoProject::new("a.mp4".into(), 60.0, 1920, 1080);
        p.speech = Some(vec![(0.0, 10.0)]);
        p.soundtrack
            .music
            .push(MusicClip::new(1, "m.mp3".into(), 120.0));
        p.language = Some("sk".into());
        p.caption_style.music_cues = true;
        refresh_music_cues(&mut p);
        assert_eq!(p.captions.len(), 1);
        assert_eq!(p.captions[0].text, "[hrá hudba]");
        p.caption_style.music_cues = false;
        refresh_music_cues(&mut p);
        assert!(p.captions.is_empty());
    }

    #[test]
    fn labels_and_languages() {
        assert_eq!(clean_label("  Develop\napps: ").unwrap(), "Develop apps");
        assert_eq!(clean_label("|"), None);
        assert_eq!(
            guess_language("Kliknite na nastavenia a vyberte ľubovoľnú položku"),
            Some("sk")
        );
        assert_eq!(
            guess_language("Klikněte na nastavení a vyberte aplikaci, řádek"),
            Some("cs")
        );
        assert_eq!(
            guess_language("Öffnen Sie die Einstellungen für den Bericht"),
            Some("de")
        );
        assert_eq!(guess_language("Open the settings"), Some("en"));
        assert_eq!(guess_language("123"), None);
    }
}
