//! Capture flows: delay, area/screen/window/scroll, after-capture actions. Owner: capture-ux agent.
use crate::app::App;
use crate::cli::CaptureMode;
use std::rc::Rc;

pub fn start(app: &Rc<App>, mode: CaptureMode, delay: u32) {
    let _ = (app, mode, delay);
}

pub fn start_recording(app: &Rc<App>) {
    let _ = app;
}
