//! Snaptern core: the document model shared by the renderer, ML, media and UI crates.
//! No UI, GPU or OS dependencies, so everything here is unit-testable.

pub mod annotation;
pub mod color;
pub mod cursor_track;
pub mod document;
pub mod geom;
pub mod history;
pub mod project;
pub mod settings;
pub mod template;
pub mod video;

pub use annotation::{Annotation, AnnotationId, LineStyle, Shape, Style, TextAlign, TimeRange};
pub use color::Color;
pub use document::{Backdrop, Background, DocState, Document, ImageId, Rotation};
pub use geom::{Point, Rect, Size};
pub use history::History;
