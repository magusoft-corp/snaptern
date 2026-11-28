//! OCR sheet state: recognition results, search and sensitive-info matches.

use snaptern_core::{Point, Rect};
use snaptern_ml::{MlError, QrCode, SensitiveMatch, TextLine};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Running,
    Results,
    ModelsMissing,
    Failed,
}

impl Phase {
    pub fn index(self) -> i32 {
        match self {
            Phase::Running => 0,
            Phase::Results => 1,
            Phase::ModelsMissing => 2,
            Phase::Failed => 3,
        }
    }
}

#[derive(Debug, Default)]
pub struct Ocr {
    pub visible: bool,
    pub phase: Phase,
    pub message: String,
    pub lines: Vec<TextLine>,
    pub qr: Vec<QrCode>,
    pub sensitive: Vec<SensitiveMatch>,
    pub join_lines: bool,
    pub query: String,
    /// Index of the search match the canvas is showing.
    pub current: usize,
    /// Offset of the base image on the canvas when OCR ran (boxes are in image pixels).
    pub origin: Point,
}

/// Everything computed off the UI thread.
pub struct OcrResult {
    pub lines: Result<Vec<TextLine>, MlError>,
    pub qr: Vec<QrCode>,
    pub sensitive: Vec<SensitiveMatch>,
}

/// A successful recognition, kept by the editor for Live Text and the Copy Text sheet.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recognized {
    pub lines: Vec<TextLine>,
    pub qr: Vec<QrCode>,
    pub sensitive: Vec<SensitiveMatch>,
}

impl OcrResult {
    pub fn recognized(&self) -> Option<Recognized> {
        let lines = self.lines.as_ref().ok()?;
        Some(Recognized {
            lines: lines.clone(),
            qr: self.qr.clone(),
            sensitive: self.sensitive.clone(),
        })
    }
}

impl From<Recognized> for OcrResult {
    fn from(r: Recognized) -> Self {
        OcrResult {
            lines: Ok(r.lines),
            qr: r.qr,
            sensitive: r.sensitive,
        }
    }
}

pub fn run(image: &image::RgbaImage) -> OcrResult {
    let lines = snaptern_ml::recognize_text(image);
    let qr = snaptern_ml::decode_qr(image);
    let sensitive = lines
        .as_ref()
        .map(|l| snaptern_ml::find_sensitive(l))
        .unwrap_or_default();
    OcrResult {
        lines,
        qr,
        sensitive,
    }
}

pub const MISSING_MESSAGE: &str = "Snaptern reads text fully offline with PaddleOCR models. Place the PP-OCRv5 detection and recognition .onnx files in the models folder below, then try again.";

impl Ocr {
    pub fn start(&mut self, origin: Point, join_lines: bool) {
        *self = Ocr {
            visible: true,
            join_lines,
            origin,
            ..Ocr::default()
        };
    }

    pub fn finish(&mut self, result: OcrResult) {
        self.qr = result.qr;
        self.sensitive = result.sensitive;
        match result.lines {
            Ok(lines) => {
                self.lines = lines;
                self.phase = Phase::Results;
            }
            Err(MlError::ModelMissing(_)) if !self.qr.is_empty() => {
                self.phase = Phase::Results;
                self.message = "Text recognition isn't installed".into();
            }
            Err(MlError::ModelMissing(_)) => {
                self.phase = Phase::ModelsMissing;
                self.message = MISSING_MESSAGE.into();
            }
            Err(MlError::Other(e)) => {
                self.phase = Phase::Failed;
                self.message = e;
            }
        }
    }

    pub fn text(&self) -> String {
        snaptern_ml::lines_to_text(&self.lines, self.join_lines)
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.message.is_empty() {
            parts.push(self.message.clone());
        } else {
            let n = self.lines.len();
            parts.push(match n {
                0 => "No text found".to_string(),
                1 => "1 line".to_string(),
                n => format!("{n} lines"),
            });
        }
        if !self.sensitive.is_empty() {
            parts.push(format!("{} sensitive", self.sensitive.len()));
        }
        parts.join(" · ")
    }

    fn to_canvas(&self, r: Rect) -> Rect {
        r.translate(self.origin.x, self.origin.y)
    }

    /// Canvas rects of lines matching the search query.
    pub fn matches(&self) -> Vec<Rect> {
        let q = self.query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        self.lines
            .iter()
            .filter(|l| l.text.to_lowercase().contains(&q))
            .map(|l| self.to_canvas(l.bbox))
            .collect()
    }

    /// Sets the search query and goes back to the first match.
    pub fn set_query(&mut self, q: &str) {
        self.query = q.to_string();
        self.current = 0;
    }

    /// Canvas rect of the current search match.
    pub fn current_match(&self) -> Option<Rect> {
        let m = self.matches();
        m.get(self.current.min(m.len().saturating_sub(1))).copied()
    }

    /// Moves to the next (`delta` > 0) or previous match, wrapping around.
    pub fn step_match(&mut self, delta: i32) -> Option<Rect> {
        let n = self.matches().len();
        if n == 0 {
            return None;
        }
        self.current = (self.current as i64 + delta as i64).rem_euclid(n as i64) as usize;
        self.current_match()
    }

    /// "2 of 5 matches", "No matches", or empty without a query.
    pub fn match_text(&self) -> String {
        if self.query.trim().is_empty() {
            return String::new();
        }
        match self.matches().len() {
            0 => "No matches".into(),
            1 => "1 match".into(),
            n => format!("{} of {n} matches", self.current.min(n - 1) + 1),
        }
    }

    /// Whether there is any text to copy.
    pub fn has_text(&self) -> bool {
        self.lines.iter().any(|l| !l.text.trim().is_empty())
    }

    pub fn sensitive_rects(&self) -> Vec<Rect> {
        self.sensitive
            .iter()
            .map(|m| self.to_canvas(m.bbox))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, y: f32) -> TextLine {
        TextLine {
            text: text.into(),
            bbox: Rect::new(10.0, y, 100.0, 12.0),
            confidence: 0.9,
        }
    }

    #[test]
    fn search_is_case_insensitive_and_offset() {
        let mut ocr = Ocr::default();
        ocr.start(Point::new(5.0, 0.0), false);
        ocr.finish(OcrResult {
            lines: Ok(vec![line("Hello World", 0.0), line("other", 20.0)]),
            qr: vec![],
            sensitive: vec![],
        });
        ocr.query = "world".into();
        assert_eq!(ocr.matches(), vec![Rect::new(15.0, 0.0, 100.0, 12.0)]);
        assert_eq!(ocr.text(), "Hello World\nother");
        assert_eq!(ocr.summary(), "2 lines");
    }

    #[test]
    fn missing_models_without_qr() {
        let mut ocr = Ocr::default();
        ocr.start(Point::default(), false);
        ocr.finish(OcrResult {
            lines: Err(MlError::ModelMissing("ocr".into())),
            qr: vec![],
            sensitive: vec![],
        });
        assert_eq!(ocr.phase, Phase::ModelsMissing);
    }

    #[test]
    fn match_navigation_wraps() {
        let mut ocr = Ocr::default();
        ocr.start(Point::default(), false);
        ocr.finish(OcrResult {
            lines: Ok(vec![
                line("a cat", 0.0),
                line("dog", 20.0),
                line("cats", 40.0),
            ]),
            qr: vec![],
            sensitive: vec![],
        });
        assert_eq!(ocr.match_text(), "");
        ocr.set_query("cat");
        assert_eq!(ocr.match_text(), "1 of 2 matches");
        assert_eq!(ocr.step_match(1).unwrap().y, 40.0);
        assert_eq!(ocr.match_text(), "2 of 2 matches");
        assert_eq!(ocr.step_match(1).unwrap().y, 0.0);
        assert_eq!(ocr.step_match(-1).unwrap().y, 40.0);
        ocr.set_query("zebra");
        assert_eq!(ocr.match_text(), "No matches");
        assert!(ocr.current_match().is_none());
        assert!(ocr.has_text());
    }
}
