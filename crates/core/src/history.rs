use crate::document::DocState;

/// Snapshot-based undo/redo over the document state (pixel data is immutable and shared,
/// so snapshots stay small).
#[derive(Debug, Clone, Default)]
pub struct History {
    undo: Vec<DocState>,
    redo: Vec<DocState>,
    limit: usize,
}

impl History {
    pub fn new(limit: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            limit: limit.max(1),
        }
    }

    /// Records `before` as an undo point. Call before mutating the document.
    pub fn record(&mut self, before: &DocState) {
        self.undo.push(before.clone());
        if self.undo.len() > self.limit {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn undo(&mut self, current: &mut DocState) -> bool {
        match self.undo.pop() {
            Some(prev) => {
                self.redo.push(std::mem::replace(current, prev));
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self, current: &mut DocState) -> bool {
        match self.redo.pop() {
            Some(next) => {
                self.undo.push(std::mem::replace(current, next));
                true
            }
            None => false,
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation::{Shape, Style};
    use crate::document::Document;
    use crate::geom::{Point, Rect};
    use image::RgbaImage;
    use proptest::prelude::*;

    #[derive(Debug, Clone)]
    enum Op {
        AddRect(f32, f32),
        AddArrow(f32, f32),
        Move(usize, f32, f32),
        Delete(usize),
        Crop(f32),
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            (0f32..500.0, 0f32..500.0).prop_map(|(x, y)| Op::AddRect(x, y)),
            (0f32..500.0, 0f32..500.0).prop_map(|(x, y)| Op::AddArrow(x, y)),
            (0usize..8, -50f32..50.0, -50f32..50.0).prop_map(|(i, x, y)| Op::Move(i, x, y)),
            (0usize..8).prop_map(Op::Delete),
            (1f32..200.0).prop_map(Op::Crop),
        ]
    }

    fn apply(doc: &mut Document, op: &Op) {
        match *op {
            Op::AddRect(x, y) => {
                doc.add(
                    Shape::Rect {
                        rect: Rect::new(x, y, 20.0, 20.0),
                        corner_radius: 0.0,
                    },
                    Style::default(),
                );
            }
            Op::AddArrow(x, y) => {
                doc.add(
                    Shape::Arrow {
                        from: Point::new(x, y),
                        to: Point::new(0.0, 0.0),
                        control: None,
                        double_headed: false,
                    },
                    Style::default(),
                );
            }
            Op::Move(i, dx, dy) => {
                if let Some(a) = doc.state.annotations.get_mut(i) {
                    a.translate(dx, dy);
                }
            }
            Op::Delete(i) => {
                if i < doc.state.annotations.len() {
                    doc.state.annotations.remove(i);
                }
            }
            Op::Crop(s) => doc.state.crop = Some(Rect::new(0.0, 0.0, s, s)),
        }
    }

    proptest! {
        #[test]
        fn undo_then_redo_restores(ops in proptest::collection::vec(op(), 1..30), undos in 1usize..30) {
            let mut doc = Document::new(RgbaImage::new(64, 64));
            let mut history = History::new(1000);
            let mut states = vec![doc.state.clone()];
            for op in &ops {
                history.record(&doc.state);
                apply(&mut doc, op);
                states.push(doc.state.clone());
            }
            let final_state = doc.state.clone();
            let n = undos.min(ops.len());
            for i in 0..n {
                prop_assert!(history.undo(&mut doc.state));
                prop_assert_eq!(&doc.state, &states[states.len() - 2 - i]);
            }
            for _ in 0..n {
                prop_assert!(history.redo(&mut doc.state));
            }
            prop_assert_eq!(doc.state, final_state);
        }
    }

    #[test]
    fn new_edit_clears_redo() {
        let mut doc = Document::new(RgbaImage::new(8, 8));
        let mut h = History::new(10);
        h.record(&doc.state);
        doc.state.crop = Some(Rect::new(0.0, 0.0, 4.0, 4.0));
        assert!(h.undo(&mut doc.state));
        assert!(h.can_redo());
        h.record(&doc.state);
        assert!(!h.can_redo());
    }
}
