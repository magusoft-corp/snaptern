//! Capture flows: delay, area/screen/window/scroll, after-capture actions. Owner: capture-ux agent.
use crate::app::App;
use crate::cli::CaptureMode;
use std::rc::Rc;

pub fn start(app: &Rc<App>, mode: CaptureMode, delay: u32) {
    let _ = (app, mode, delay);
}

/// Saves an image to the configured folder using the filename template, format and
/// counter from settings; adds it to recents. Returns the written path.
pub fn save_image(app: &Rc<App>, image: &image::RgbaImage) -> anyhow::Result<std::path::PathBuf> {
    let _ = (app, image);
    anyhow::bail!("not implemented")
}

/// Applies the after-capture settings (auto copy, auto save, open editor / quick markup).
pub fn after_capture(app: &Rc<App>, image: image::RgbaImage, scale_factor: f32) {
    let _ = (app, image, scale_factor);
}

pub fn start_recording(app: &Rc<App>) {
    let _ = app;
}
