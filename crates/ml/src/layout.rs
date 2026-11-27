use crate::TextLine;

pub(crate) fn reading_order(lines: &mut [TextLine]) {
    lines.sort_by(|a, b| a.bbox.y.total_cmp(&b.bbox.y));
    let mut remaining = lines;
    while let Some(first) = remaining.first() {
        let anchor = first.bbox;
        let count = remaining
            .iter()
            .take_while(|line| line.bbox.y <= anchor.y + 0.5 * anchor.height.min(line.bbox.height))
            .count()
            .max(1);
        let (row, rest) = remaining.split_at_mut(count);
        row.sort_by(|a, b| a.bbox.x.total_cmp(&b.bbox.x));
        remaining = rest;
    }
}

/// A vertical gap of at least one line height starts a new paragraph.
pub fn lines_to_text(lines: &[TextLine], join_lines: bool) -> String {
    let mut text = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            let prev = lines[i - 1].bbox;
            let gap = line.bbox.y - prev.bottom();
            text.push_str(if !join_lines {
                "\n"
            } else if gap >= prev.height.min(line.bbox.height).max(1.) {
                "\n\n"
            } else {
                " "
            });
        }
        text.push_str(&line.text);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use snaptern_core::Rect;
    #[test]
    fn row_order_and_paragraph_breaks() {
        let mut lines = [
            ("third", 0., 16.),
            ("second", 40., 1.),
            ("fourth", 0., 45.),
            ("first", 0., 3.),
        ]
        .map(|(s, x, y)| TextLine {
            text: s.into(),
            bbox: Rect::new(x, y, 20., 10.),
            confidence: 1.,
        });
        reading_order(&mut lines);
        assert_eq!(lines_to_text(&lines, true), "first second third\n\nfourth");
        assert_eq!(lines_to_text(&lines, false), "first\nsecond\nthird\nfourth");
    }
}
