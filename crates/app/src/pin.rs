//! Floating always-on-top pinned screenshots. Owner: capture-ux agent.
use crate::app::App;
use std::rc::Rc;

pub fn pin_image(app: &Rc<App>, image: image::RgbaImage) {
    let _ = (app, image);
}
