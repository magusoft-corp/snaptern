//! Settings window. Owner: home-settings-video agent.
use crate::app::App;
use std::rc::Rc;

pub fn open(app: &Rc<App>) {
    let _ = app;
}

/// Demo states for `--screenshots` (see shots.rs).
pub fn shots(app: &std::rc::Rc<crate::app::App>, shot: crate::shots::Shot) {
    use slint::ComponentHandle;
    let _ = app;
    let w = crate::SettingsWindow::new().unwrap();
    shot("settings", w.window(), 900, 600);
}
