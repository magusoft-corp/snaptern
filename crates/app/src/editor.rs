//! Image editor window. Owner: editor agent.
use crate::app::App;
use std::rc::Rc;

pub fn open_file(app: &Rc<App>, path: &std::path::Path) {
    let _ = (app, path);
}

/// Opens a fresh capture in the editor.
pub fn open_image(app: &Rc<App>, image: image::RgbaImage, scale_factor: f32) {
    let _ = (app, image, scale_factor);
}

/// Demo states for `--screenshots` (see shots.rs).
pub fn shots(app: &std::rc::Rc<crate::app::App>, shot: crate::shots::Shot) {
    use slint::ComponentHandle;
    let _ = app;
    let w = crate::EditorWindow::new().unwrap();
    shot("editor", w.window(), 900, 600);
}
