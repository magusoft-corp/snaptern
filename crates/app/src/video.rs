//! Video editor window. Owner: home-settings-video agent.
use crate::app::App;
use std::rc::Rc;

pub fn open(app: &Rc<App>, path: &std::path::Path) {
    let _ = (app, path);
}
