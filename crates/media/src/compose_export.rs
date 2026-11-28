//! Export of styled projects: decoded frames go through a caller-supplied compositor and are
//! piped to the encoder as raw RGBA.

use crate::{ComposeFn, MediaError, ProgressFn};
use snaptern_core::video::{ExportOptions, VideoProject};
use std::path::Path;

pub(crate) fn export_composed(
    project: &VideoProject,
    options: &ExportOptions,
    canvas: (u32, u32),
    compose: ComposeFn,
    output: &Path,
    progress: ProgressFn,
) -> Result<(), MediaError> {
    let _ = (project, options, canvas, compose, output, progress);
    todo!("WP4: export_composed")
}
