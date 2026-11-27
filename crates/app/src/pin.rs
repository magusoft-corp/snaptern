//! Floating always-on-top pinned screenshots. Owner: capture-ux agent.
use crate::app::App;
use std::rc::Rc;

pub fn pin_image(app: &Rc<App>, image: image::RgbaImage) {
    let _ = (app, image);
}

/// Demo states for `--screenshots` (see shots.rs).
pub fn shots(app: &std::rc::Rc<crate::app::App>, shot: crate::shots::Shot) {
    use slint::ComponentHandle;
    let _ = app;
    let w = crate::PinWindow::new().unwrap();
    shot("pin", w.window(), 900, 600);
}
