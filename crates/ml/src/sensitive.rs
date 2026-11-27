use crate::{SensitiveKind, SensitiveMatch, TextLine};
use regex::Regex;
use snaptern_core::Rect;
use std::{net::IpAddr, ops::Range, sync::LazyLock};

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid sensitive-text regex")
}
static URL: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"(?i)\b(?:https?://|ftp://|www\.)[^\s<>"']+"#));
static EMAIL: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)\b[A-Z0-9._%+\-]+@[A-Z0-9\-]+(?:\.[A-Z0-9\-]+)*\.[A-Z]{2,}\b"));
static CARD: LazyLock<Regex> = LazyLock::new(|| regex(r"\b[0-9](?:[ -]?[0-9]){12,}\b"));
static IBAN: LazyLock<Regex> =
    LazyLock::new(|| regex(r"\b[A-Za-z]{2}[0-9]{2}(?:[ ]?[A-Za-z0-9]){11,30}"));
static IPV4: LazyLock<Regex> = LazyLock::new(|| regex(r"\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}\b"));
static IPV6: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)[a-f0-9:]*:[a-f0-9:]+(?:\.[0-9]+){0,3}"));
static PHONE: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?:\+[0-9]{1,3}[ .-]?)?(?:\([0-9]{1,5}\)[ .-]?)?[0-9](?:[ .-]?[0-9]){5,}[0-9]\b")
});

fn luhn(value: &str) -> bool {
    let digits: Vec<_> = value
        .bytes()
        .filter(u8::is_ascii_digit)
        .map(|c| c - b'0')
        .collect();
    (13..=19).contains(&digits.len())
        && !digits.iter().all(|d| *d == digits[0])
        && digits
            .iter()
            .rev()
            .enumerate()
            .map(|(i, &d)| {
                u32::from(if i % 2 == 1 {
                    let n = d * 2;
                    if n > 9 { n - 9 } else { n }
                } else {
                    d
                })
            })
            .sum::<u32>()
            % 10
            == 0
}

fn iban(value: &str) -> bool {
    let bytes: Vec<_> = value
        .bytes()
        .filter(|b| *b != b' ')
        .map(|b| b.to_ascii_uppercase())
        .collect();
    if !(15..=34).contains(&bytes.len()) {
        return false;
    }
    let mut remainder = 0u32;
    for &b in bytes[4..].iter().chain(&bytes[..4]) {
        remainder = if b.is_ascii_digit() {
            remainder * 10 + u32::from(b - b'0')
        } else {
            remainder * 100 + u32::from(b - b'A' + 10)
        } % 97;
    }
    remainder == 1
}

fn sub_box(line: &TextLine, range: Range<usize>) -> Rect {
    let step = line.bbox.width / line.text.chars().count() as f32;
    Rect::new(
        line.bbox.x + step * line.text[..range.start].chars().count() as f32,
        line.bbox.y,
        step * line.text[range].chars().count() as f32,
        line.bbox.height,
    )
}

pub fn find_sensitive(lines: &[TextLine]) -> Vec<SensitiveMatch> {
    let mut result = Vec::new();
    for line in lines {
        let text = line.text.as_str();
        let mut found: Vec<(Range<usize>, SensitiveKind)> = Vec::new();
        // Prefer whole URLs, emails and validated identifiers over numerical substrings.
        for (kind, pattern) in [
            (SensitiveKind::Url, &*URL),
            (SensitiveKind::Email, &*EMAIL),
            (SensitiveKind::Iban, &*IBAN),
            (SensitiveKind::IpAddress, &*IPV6),
            (SensitiveKind::IpAddress, &*IPV4),
            (SensitiveKind::CardNumber, &*CARD),
            (SensitiveKind::Phone, &*PHONE),
        ] {
            let mut cursor = 0;
            while let Some(m) = pattern.find_at(text, cursor) {
                cursor = m.end();
                // Resume at the end of a higher-priority match when a numeric
                // candidate spans that match and the next identifier.
                if let Some((range, _)) = found.iter().find(|(r, _)| r.contains(&m.start())) {
                    cursor = range.end;
                    continue;
                }
                let mut value = m.as_str();
                match kind {
                    SensitiveKind::Url => {
                        value = value.trim_end_matches(['.', ',', ';', ':', '!', '?']);
                        while value.ends_with(')')
                            && value.bytes().filter(|b| *b == b')').count()
                                > value.bytes().filter(|b| *b == b'(').count()
                        {
                            value = &value[..value.len() - 1];
                        }
                    }
                    SensitiveKind::Iban => {
                        // The next word can look like another IBAN group. Only stop at a word boundary.
                        let end = (1..=value.len()).rev().find(|&end| {
                            text.as_bytes()
                                .get(m.start() + end)
                                .is_none_or(|b| !b.is_ascii_alphanumeric())
                                && value.as_bytes()[end - 1] != b' '
                                && iban(&value[..end])
                        });
                        let Some(end) = end else { continue };
                        value = &value[..end];
                    }
                    SensitiveKind::CardNumber if !luhn(value) => continue,
                    SensitiveKind::IpAddress if value.parse::<IpAddr>().is_err() => continue,
                    SensitiveKind::Phone => {
                        let digits = value.bytes().filter(u8::is_ascii_digit).count();
                        if !(7..=15).contains(&digits)
                            || (digits > 12 && !value.starts_with('+') && !value.starts_with("00"))
                            || text[..m.start()]
                                .chars()
                                .next_back()
                                .is_some_and(char::is_alphanumeric)
                        {
                            continue;
                        }
                    }
                    _ => {}
                }
                let range = m.start()..m.start() + value.len();
                if !found
                    .iter()
                    .any(|(r, _)| r.start < range.end && range.start < r.end)
                {
                    cursor = range.end;
                    found.push((range, kind));
                }
            }
        }
        found.sort_by_key(|(r, _)| r.start);
        result.extend(found.into_iter().map(|(range, kind)| SensitiveMatch {
            kind,
            bbox: sub_box(line, range.clone()),
            text: text[range].into(),
        }));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checksums_and_unicode_offsets() {
        assert!(luhn("4111 1111 1111 1111"));
        assert!(!luhn("4111 1111 1111 1112"));
        assert!(iban("SK31 1200 0000 1987 4263 7541"));
        assert!(!iban("SK31 1200 0000 1987 4263 7542"));
        let line = TextLine {
            text: "Ľú a@example.sk".into(),
            bbox: Rect::new(4., 5., 150., 10.),
            confidence: 1.,
        };
        let matches = find_sensitive(&[line]);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].bbox, Rect::new(34., 5., 120., 10.));
    }
    #[test]
    fn detects_whole_identifiers_without_nested_hits() {
        let line = TextLine {
            text: concat!(
                "https://site.eu/a, a@site.eu +421 905 123 456, (415) 555-0123, ",
                "4111 1111 1111 1111, SK31 1200 0000 1987 4263 7541 paid, ",
                "192.168.1.1 and [2001:db8::1] or ::1"
            )
            .into(),
            bbox: Rect::default(),
            confidence: 1.,
        };
        let hits = find_sensitive(&[line]);
        assert_eq!(
            hits.iter().map(|m| m.kind).collect::<Vec<_>>(),
            [
                SensitiveKind::Url,
                SensitiveKind::Email,
                SensitiveKind::Phone,
                SensitiveKind::Phone,
                SensitiveKind::CardNumber,
                SensitiveKind::Iban,
                SensitiveKind::IpAddress,
                SensitiveKind::IpAddress,
                SensitiveKind::IpAddress
            ]
        );
        assert_eq!(hits[5].text, "SK31 1200 0000 1987 4263 7541");
    }
    #[test]
    fn rejects_invalid_checksums_and_recovers_adjacent_matches() {
        let line = TextLine {
            text: concat!(
                "4111 1111 1111 1112, SK31 1200 0000 1987 4263 7542; ",
                "SK31 1200 0000 1987 4263 7541 DE89 3704 0044 0532 0130 00; ",
                "10.0.0.1 555-1234"
            )
            .into(),
            bbox: Rect::default(),
            confidence: 1.,
        };
        let hits = find_sensitive(&[line]);
        assert_eq!(
            hits.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
            [
                "SK31 1200 0000 1987 4263 7541",
                "DE89 3704 0044 0532 0130 00",
                "10.0.0.1",
                "555-1234"
            ]
        );
    }
}
