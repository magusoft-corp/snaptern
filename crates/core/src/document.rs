use crate::annotation::{Annotation, AnnotationId, Shape, Style};
use crate::color::Color;
use crate::geom::{Point, Rect, Size};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

pub type ImageId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Rotation {
    #[default]
    None,
    Cw90,
    Cw180,
    Cw270,
}

impl Rotation {
    pub fn rotate_cw(self) -> Self {
        match self {
            Rotation::None => Rotation::Cw90,
            Rotation::Cw90 => Rotation::Cw180,
            Rotation::Cw180 => Rotation::Cw270,
            Rotation::Cw270 => Rotation::None,
        }
    }

    pub fn rotate_ccw(self) -> Self {
        self.rotate_cw().rotate_cw().rotate_cw()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Background {
    Solid { color: Color },
    Gradient { from: Color, to: Color, angle: f32 },
}

impl Background {
    /// Built-in backdrop presets (macOS-wallpaper-inspired gradients).
    pub fn presets() -> Vec<Background> {
        let g = |a: &str, b: &str, angle| Background::Gradient {
            from: Color::from_hex(a).unwrap(),
            to: Color::from_hex(b).unwrap(),
            angle,
        };
        vec![
            g("#FF5F6D", "#FFC371", 135.0),
            g("#4776E6", "#8E54E9", 135.0),
            g("#00C6FB", "#005BEA", 135.0),
            g("#43E97B", "#38F9D7", 135.0),
            g("#FA709A", "#FEE140", 135.0),
            g("#30CFD0", "#330867", 135.0),
            g("#E0C3FC", "#8EC5FC", 135.0),
            g("#232526", "#414345", 135.0),
            Background::Solid {
                color: Color::WHITE,
            },
            Background::Solid {
                color: Color::from_hex("#F2F2F7").unwrap(),
            },
        ]
    }
}

/// Decorative frame around the screenshot: background, padding, rounded corners, shadow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Backdrop {
    pub enabled: bool,
    pub background: Background,
    pub padding: f32,
    pub corner_radius: f32,
    pub shadow: f32,
    /// Optional fixed output aspect ratio (width / height).
    pub aspect: Option<f32>,
}

impl Default for Backdrop {
    fn default() -> Self {
        Self {
            enabled: false,
            background: Background::presets().remove(1),
            padding: 64.0,
            corner_radius: 12.0,
            shadow: 0.5,
            aspect: None,
        }
    }
}

/// Serializable part of a document: everything except pixel data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocState {
    /// Size of the editable canvas in image pixels (grows when images are combined).
    pub canvas: Size,
    /// Where the base image sits on the canvas.
    pub base_offset: Point,
    pub annotations: Vec<Annotation>,
    pub crop: Option<Rect>,
    pub rotation: Rotation,
    pub backdrop: Backdrop,
    /// Pixels per logical point of the original capture (2.0 on Retina).
    pub scale_factor: f32,
    pub next_id: AnnotationId,
}

/// An image being edited: one full-resolution base image plus non-destructive layers.
#[derive(Debug, Clone)]
pub struct Document {
    pub base: Arc<RgbaImage>,
    /// Extra images referenced by `Shape::Image` annotations.
    pub images: BTreeMap<ImageId, Arc<RgbaImage>>,
    pub state: DocState,
}

/// Largest canvas side when combining images (Shottr allows 6,000 pt).
pub const MAX_CANVAS_SIDE: u32 = 12_000;

impl Document {
    pub fn new(base: RgbaImage) -> Self {
        let canvas = Size::new(base.width(), base.height());
        Self {
            base: Arc::new(base),
            images: BTreeMap::new(),
            state: DocState {
                canvas,
                base_offset: Point::default(),
                annotations: Vec::new(),
                crop: None,
                rotation: Rotation::None,
                backdrop: Backdrop::default(),
                scale_factor: 1.0,
                next_id: 1,
            },
        }
    }

    pub fn canvas_rect(&self) -> Rect {
        Rect::new(
            0.0,
            0.0,
            self.state.canvas.width as f32,
            self.state.canvas.height as f32,
        )
    }

    /// Visible area after cropping.
    pub fn visible_rect(&self) -> Rect {
        self.state
            .crop
            .and_then(|c| c.intersect(&self.canvas_rect()))
            .unwrap_or_else(|| self.canvas_rect())
    }

    pub fn add(&mut self, shape: Shape, style: Style) -> AnnotationId {
        let id = self.state.next_id;
        self.state.next_id += 1;
        if let Shape::Counter { .. } = shape {
            // Counters number themselves; caller-provided numbers are overwritten.
            let n = self.next_counter_number();
            let mut a = Annotation::new(id, shape, style);
            if let Shape::Counter { number, .. } = &mut a.shape {
                *number = n;
            }
            self.state.annotations.push(a);
        } else {
            self.state
                .annotations
                .push(Annotation::new(id, shape, style));
        }
        id
    }

    pub fn next_counter_number(&self) -> u32 {
        self.state
            .annotations
            .iter()
            .filter_map(|a| match a.shape {
                Shape::Counter { number, .. } => Some(number),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            + 1
    }

    pub fn get(&self, id: AnnotationId) -> Option<&Annotation> {
        self.state.annotations.iter().find(|a| a.id == id)
    }

    pub fn get_mut(&mut self, id: AnnotationId) -> Option<&mut Annotation> {
        self.state.annotations.iter_mut().find(|a| a.id == id)
    }

    pub fn remove(&mut self, id: AnnotationId) -> Option<Annotation> {
        let idx = self.state.annotations.iter().position(|a| a.id == id)?;
        Some(self.state.annotations.remove(idx))
    }

    /// Topmost annotation under `p`.
    pub fn hit_test(&self, p: Point, tolerance: f32) -> Option<AnnotationId> {
        self.state
            .annotations
            .iter()
            .rev()
            .find(|a| !a.hidden && a.hit_test(p, tolerance))
            .map(|a| a.id)
    }

    pub fn bring_to_front(&mut self, id: AnnotationId) {
        if let Some(a) = self.remove(id) {
            self.state.annotations.push(a);
        }
    }

    pub fn send_to_back(&mut self, id: AnnotationId) {
        if let Some(a) = self.remove(id) {
            self.state.annotations.insert(0, a);
        }
    }

    pub fn duplicate(&mut self, id: AnnotationId) -> Option<AnnotationId> {
        let mut a = self.get(id)?.clone();
        a.id = self.state.next_id;
        self.state.next_id += 1;
        a.translate(16.0, 16.0);
        let new_id = a.id;
        self.state.annotations.push(a);
        Some(new_id)
    }

    /// Adds another image to the canvas (combine screenshots). The canvas grows to the
    /// right of the current content, up to [`MAX_CANVAS_SIDE`].
    pub fn insert_image(&mut self, image: RgbaImage, at: Option<Point>) -> AnnotationId {
        let image_id = self.images.keys().next_back().copied().unwrap_or(0) + 1;
        let (w, h) = (image.width() as f32, image.height() as f32);
        let origin = at.unwrap_or(Point::new(self.state.canvas.width as f32 + 16.0, 0.0));
        let rect = Rect::new(origin.x, origin.y, w, h);
        self.images.insert(image_id, Arc::new(image));
        self.expand_canvas_to(rect);
        let style = Style {
            shadow: false,
            ..Style::default()
        };
        self.add(Shape::Image { image_id, rect }, style)
    }

    /// Grows the canvas so `rect` fits (never shrinks; capped at [`MAX_CANVAS_SIDE`]).
    pub fn expand_canvas_to(&mut self, rect: Rect) {
        let w = (rect.right().ceil() as u32)
            .max(self.state.canvas.width)
            .min(MAX_CANVAS_SIDE);
        let h = (rect.bottom().ceil() as u32)
            .max(self.state.canvas.height)
            .min(MAX_CANVAS_SIDE);
        self.state.canvas = Size::new(w, h);
    }

    /// Converts a physical-pixel distance into logical points (Retina-aware rulers).
    pub fn to_logical(&self, px: f32) -> f32 {
        px / self.state.scale_factor.max(0.01)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Document {
        Document::new(RgbaImage::new(200, 100))
    }

    #[test]
    fn counters_auto_increment() {
        let mut d = doc();
        for _ in 0..3 {
            d.add(
                Shape::Counter {
                    center: Point::new(10.0, 10.0),
                    number: 0,
                    radius: 14.0,
                },
                Style::default(),
            );
        }
        let numbers: Vec<u32> = d
            .state
            .annotations
            .iter()
            .filter_map(|a| match a.shape {
                Shape::Counter { number, .. } => Some(number),
                _ => None,
            })
            .collect();
        assert_eq!(numbers, vec![1, 2, 3]);
    }

    #[test]
    fn hit_test_returns_topmost() {
        let mut d = doc();
        let style = Style {
            fill: Some(Color::RED),
            ..Style::default()
        };
        let a = d.add(
            Shape::Rect {
                rect: Rect::new(0.0, 0.0, 50.0, 50.0),
                corner_radius: 0.0,
            },
            style.clone(),
        );
        let b = d.add(
            Shape::Rect {
                rect: Rect::new(10.0, 10.0, 50.0, 50.0),
                corner_radius: 0.0,
            },
            style,
        );
        assert_eq!(d.hit_test(Point::new(20.0, 20.0), 1.0), Some(b));
        d.bring_to_front(a);
        assert_eq!(d.hit_test(Point::new(20.0, 20.0), 1.0), Some(a));
    }

    #[test]
    fn insert_image_expands_canvas() {
        let mut d = doc();
        d.insert_image(RgbaImage::new(300, 150), None);
        assert_eq!(d.state.canvas, Size::new(516, 150));
    }
}
