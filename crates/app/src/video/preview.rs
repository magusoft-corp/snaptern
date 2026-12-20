//! Preview frames of the video editor: markups, backdrop, zoom, cursor, webcam and captions
//! composed over the decoded frame.
//!
//! In the window this runs on its own thread, so the UI thread only hands over the project
//! after an edit and puts finished pixel buffers on screen. The renderer keeps the latest
//! frame and project and draws the newest combination only: while it is busy, newer frames
//! and edits replace older ones instead of queueing up, so dragging and playback stay smooth
//! however long a frame takes to compose.

use super::model;
use super::style::{Styler, ViewMap};
use image::RgbaImage;
use slint::{Rgba8Pixel, SharedPixelBuffer};
use snaptern_core::Annotation;
use snaptern_core::cursor::CursorTrack;
use snaptern_core::video::VideoProject;
use std::sync::{Arc, Condvar, Mutex};

/// What the preview shows besides the video frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub project: VideoProject,
    pub track: Option<Arc<CursorTrack>>,
    /// Keeps the zoom camera at rest (while a zoom focus is edited).
    pub overview: bool,
}

/// A finished preview image; `view` is set when it is styled (backdrop, zoom…).
pub struct Rendered {
    pub buffer: SharedPixelBuffer<Rgba8Pixel>,
    pub view: Option<ViewMap>,
}

/// Draws preview frames; keeps the compositor, timelines and webcam caches between frames.
#[derive(Default)]
pub struct Renderer {
    pub(super) styler: Styler,
}

impl Renderer {
    /// `frame` with `scene` drawn over it, at source time `position`.
    pub fn render(&mut self, scene: &Scene, frame: &RgbaImage, position: f64) -> Rendered {
        let project = &scene.project;
        if let Some((buffer, view)) = self.styler.preview(
            project,
            scene.track.as_deref(),
            frame,
            position,
            scene.overview,
        ) {
            return Rendered {
                buffer,
                view: Some(view),
            };
        }
        let scale = frame.width() as f32 / project.width.max(1) as f32;
        let visible: Vec<Annotation> = project
            .markups
            .iter()
            .filter(|m| m.is_visible_at(Some(position)))
            .map(|m| model::scaled(m, scale))
            .collect();
        let buffer = if visible.is_empty() {
            SharedPixelBuffer::clone_from_slice(frame.as_raw(), frame.width(), frame.height())
        } else {
            let mut composed = frame.clone();
            snaptern_render::apply_markups(&mut composed, &visible, position);
            SharedPixelBuffer::clone_from_slice(composed.as_raw(), frame.width(), frame.height())
        };
        Rendered { buffer, view: None }
    }
}

/// A preview frame and what it was rendered from.
pub struct Shown {
    /// The serial the window accepted frames from when this was rendered.
    pub generation: u64,
    /// Decoder serial and source time of the video frame.
    pub serial: u64,
    pub time: f64,
    pub rendered: Rendered,
    /// The video frame it was drawn from, kept by [`Worker::presented`].
    frame: Arc<RgbaImage>,
}

#[derive(Clone)]
struct Frame {
    serial: u64,
    time: f64,
    image: Arc<RgbaImage>,
}

#[derive(Default)]
struct Slot {
    scene: Option<Arc<Scene>>,
    frame: Option<Frame>,
    /// Frames of older decoder serials are stale (playback that was stopped, an old seek).
    accept_from: u64,
    dirty: bool,
    quit: bool,
    /// The newest finished frame, until the window takes it.
    outbox: Option<Shown>,
    /// The video frame on screen: what edits redraw once newer frames turn stale (a paused
    /// playback may have decoded frames past the one shown).
    presented: Option<Frame>,
}

struct Shared {
    slot: Mutex<Slot>,
    wake: Condvar,
}

/// The renderer thread of one editor window; stops when dropped.
pub struct Worker {
    shared: Arc<Shared>,
}

/// Hands decoded frames to a [`Worker`] from the decoder thread.
#[derive(Clone)]
pub struct FrameSink {
    shared: Arc<Shared>,
}

impl FrameSink {
    pub fn submit(&self, serial: u64, time: f64, image: RgbaImage) {
        let mut slot = self.shared.slot.lock().unwrap();
        if serial < slot.accept_from {
            return;
        }
        slot.frame = Some(Frame {
            serial,
            time,
            image: Arc::new(image),
        });
        slot.dirty = true;
        self.shared.wake.notify_all();
    }
}

impl Worker {
    /// Starts the thread; `ready` is called (on that thread) when a frame waits in the
    /// outbox that was empty, and should make the window call [`Worker::take`].
    pub fn spawn(ready: impl Fn() + Send + 'static) -> Self {
        let shared = Arc::new(Shared {
            slot: Mutex::new(Slot::default()),
            wake: Condvar::new(),
        });
        let worker = shared.clone();
        std::thread::Builder::new()
            .name("video-preview".into())
            .spawn(move || run(&worker, &ready))
            .expect("preview thread");
        Self { shared }
    }

    pub fn sink(&self) -> FrameSink {
        FrameSink {
            shared: self.shared.clone(),
        }
    }

    /// Redraws the current frame with `scene`.
    pub fn set_scene(&self, scene: Arc<Scene>) {
        let mut slot = self.shared.slot.lock().unwrap();
        slot.scene = Some(scene);
        slot.dirty = true;
        self.shared.wake.notify_all();
    }

    /// Ignores frames of decoder serials before `serial` from now on (the frame on screen
    /// stays, for redrawing it after edits).
    pub fn accept_from(&self, serial: u64) {
        let mut slot = self.shared.slot.lock().unwrap();
        slot.accept_from = serial;
        if slot.frame.as_ref().is_some_and(|f| f.serial < serial)
            && let Some(presented) = slot.presented.clone()
        {
            slot.frame = Some(presented);
        }
    }

    /// The window put `shown` on screen.
    pub fn presented(&self, shown: &Shown) {
        self.shared.slot.lock().unwrap().presented = Some(Frame {
            serial: shown.serial,
            time: shown.time,
            image: shown.frame.clone(),
        });
    }

    /// The newest finished frame, if one is waiting.
    pub fn take(&self) -> Option<Shown> {
        self.shared.slot.lock().unwrap().outbox.take()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let mut slot = self.shared.slot.lock().unwrap();
        slot.quit = true;
        self.shared.wake.notify_all();
    }
}

fn run(shared: &Shared, ready: &dyn Fn()) {
    let mut renderer = Renderer::default();
    // Warms the text shaper on this thread before the first caption appears.
    snaptern_render::warm_up();
    loop {
        let (scene, serial, time, image, generation) = {
            let mut slot = shared.slot.lock().unwrap();
            loop {
                if slot.quit {
                    return;
                }
                if slot.dirty
                    && let (Some(scene), Some(frame)) = (&slot.scene, &slot.frame)
                {
                    let job = (
                        scene.clone(),
                        frame.serial,
                        frame.time,
                        frame.image.clone(),
                        slot.accept_from,
                    );
                    slot.dirty = false;
                    break job;
                }
                slot = shared.wake.wait(slot).unwrap();
            }
        };
        let rendered = renderer.render(&scene, &image, time);
        let mut slot = shared.slot.lock().unwrap();
        if slot.quit {
            return;
        }
        let was_empty = slot.outbox.is_none();
        slot.outbox = Some(Shown {
            generation,
            serial,
            time,
            rendered,
            frame: image,
        });
        drop(slot);
        if was_empty {
            ready();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn scene(width: u32) -> Arc<Scene> {
        Arc::new(Scene {
            project: VideoProject::new("clip.mp4".into(), 10.0, width, width / 2),
            track: None,
            overview: false,
        })
    }

    #[test]
    fn renders_the_newest_frame_and_drops_stale_ones() {
        let (tx, rx) = mpsc::channel();
        let worker = Worker::spawn(move || {
            let _ = tx.send(());
        });
        let sink = worker.sink();
        let wait = Duration::from_secs(10);
        worker.set_scene(scene(64));
        sink.submit(1, 0.5, RgbaImage::new(64, 32));
        rx.recv_timeout(wait).unwrap();
        let shown = worker.take().unwrap();
        assert_eq!((shown.serial, shown.time, shown.generation), (1, 0.5, 0));
        assert_eq!(shown.rendered.buffer.width(), 64);
        assert!(shown.rendered.view.is_none(), "plain project");

        // After a newer request, frames of the old serial are ignored.
        worker.accept_from(2);
        sink.submit(1, 0.6, RgbaImage::new(64, 32));
        sink.submit(2, 0.7, RgbaImage::new(64, 32));
        rx.recv_timeout(wait).unwrap();
        let shown = worker.take().unwrap();
        assert_eq!((shown.serial, shown.time, shown.generation), (2, 0.7, 2));

        // An edit redraws the frame on screen.
        worker.set_scene(scene(64));
        rx.recv_timeout(wait).unwrap();
        let shown = worker.take().unwrap();
        assert_eq!((shown.serial, shown.time), (2, 0.7));
        worker.presented(&shown);

        // Playback decoded a frame the window never showed, then paused: edits redraw the
        // frame on screen, not the newer one.
        sink.submit(2, 0.8, RgbaImage::new(64, 32));
        rx.recv_timeout(wait).unwrap();
        let _unshown = worker.take().unwrap();
        worker.accept_from(3);
        worker.set_scene(scene(64));
        rx.recv_timeout(wait).unwrap();
        let shown = worker.take().unwrap();
        assert_eq!((shown.serial, shown.time, shown.generation), (2, 0.7, 3));
    }
}
