//! Snaptern core: the document model shared by the renderer, ML, media and UI crates.
//! No UI, GPU or OS dependencies, so everything here is unit-testable.
//!
//! CONTRACT (keep these stable; add fields with `#[serde(default)]` only):
//!
//! * [`Document`] / [`DocState`] with [`Backdrop`] (v2: inset, shadow style, border,
//!   corner style, background blur) and [`Background`] (`Solid`, `Gradient`, `Mesh`,
//!   `Wallpaper`, `Image`); [`Backdrop::layout`] is the one layout function for backdrops.
//! * [`video::VideoProject`] with crop, backdrop, zooms, cursor and motion style, speeds;
//!   [`video::VideoProject::is_styled`] decides whether export composes frames.
//! * [`cursor::CursorTrack`] (`<stem>.cursor.json`, v1 and v2) and [`cursor::RecordCursor`].
//! * [`motion`]: [`motion::Spring`], time mapping, [`motion::CameraTrack`],
//!   [`motion::auto_zooms`], [`motion::CursorPath`].
//! * [`soundtrack::Soundtrack`]: background music clips with licences and credits, voice
//!   level, ducking under speech and the loudness target of the exported sound.
//! * [`subtitles`]: standards-based layout of recognised words ([`subtitles::segment`]),
//!   captions on the output timeline, SRT / WebVTT, music cues, step notes and chapters.
//! * [`voice`]: the narration in another voice ([`voice::VoiceReplacement`] in the
//!   soundtrack), the pieces of speech to convert ([`voice::plan_chunks`]) and the cost.
//! * [`framing`]: where the person is in a webcam matte ([`framing::person_view`]) and a
//!   calm follow of it ([`framing::ViewTracker`]) for the auto-centred camera bubble.
//! * [`snap::Snapper`]: smart guides and grid snapping for shapes being placed.
//! * Old `.snaptern` documents, video sidecars and cursor tracks always deserialize.

pub mod annotation;
pub mod color;
pub mod cursor;
pub mod document;
pub mod framing;
pub mod geom;
pub mod history;
pub mod keys;
pub mod motion;
pub mod project;
pub mod settings;
pub mod sharing;
pub mod snap;
pub mod soundtrack;
pub mod subtitles;
pub mod template;
pub mod video;
pub mod voice;

pub use annotation::{Annotation, AnnotationId, LineStyle, Shape, Style, TextAlign, TimeRange};
pub use color::Color;
pub use document::{
    Backdrop, BackdropLayout, Background, Border, CornerStyle, DocState, Document, ImageId,
    Rotation, Scene, ShadowStyle,
};
pub use geom::{Point, Rect, Size};
pub use history::History;
