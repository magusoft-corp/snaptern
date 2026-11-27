//! Recording HUD (timer, pause, stop). Owner: capture-ux agent.

/// Demo states for `--screenshots` (see shots.rs).
pub fn shots(app: &std::rc::Rc<crate::app::App>, shot: crate::shots::Shot) {
    use slint::ComponentHandle;
    let _ = app;
    let w = crate::RecordingHud::new().unwrap();
    shot("recording", w.window(), 900, 600);
}
