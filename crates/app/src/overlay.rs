//! Region-selection overlay (frozen screen, loupe, quick markup). Owner: capture-ux agent.

/// Demo states for `--screenshots` (see shots.rs).
pub fn shots(app: &std::rc::Rc<crate::app::App>, shot: crate::shots::Shot) {
    use slint::ComponentHandle;
    let _ = app;
    let w = crate::OverlayWindow::new().unwrap();
    shot("overlay", w.window(), 900, 600);
}
