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

/// In joined text, follow adjacent row fragments and vertically aligned lines.
/// Keep distant columns and paragraphs separated by a blank line.
pub fn lines_to_text(lines: &[TextLine], join_lines: bool) -> String {
    if !join_lines {
        return lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
    }
    let mut blocks: Vec<(snaptern_core::Rect, String)> = Vec::new();
    for line in lines {
        let next = line.bbox;
        let block = blocks.iter_mut().rev().find(|(last, _)| {
            let height = last.height.min(next.height).max(1.);
            let horizontal_gap = (last.x - next.right()).max(next.x - last.right());
            let vertical_gap = next.y - last.bottom();
            next.bottom() >= last.y && vertical_gap < height && horizontal_gap <= 2. * height
        });
        if let Some((last, text)) = block {
            text.push(' ');
            text.push_str(&line.text);
            // Retain the whole row extent for matching the next line of this block.
            *last = if (next.y - last.y).abs() <= last.height.min(next.height) * 0.5 {
                last.union(&next)
            } else {
                next
            };
        } else {
            blocks.push((next, line.text.clone()));
        }
    }
    blocks
        .into_iter()
        .map(|(_, text)| text)
        .collect::<Vec<_>>()
        .join("\n\n")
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
    #[test]
    fn joined_text_keeps_columns_separate() {
        let lines = [
            ("A", 0., 0.),
            ("C", 200., 0.),
            ("B", 0., 14.),
            ("D", 200., 14.),
        ]
        .map(|(s, x, y)| TextLine {
            text: s.into(),
            bbox: Rect::new(x, y, 30., 10.),
            confidence: 1.,
        });
        assert_eq!(lines_to_text(&lines, true), "A B\n\nC D");
    }
}
