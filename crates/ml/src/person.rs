//! The person in webcam video: a matte per frame (for blurring or removing the room) and
//! the view that keeps them centred in the bubble.
//!
//! Robust Video Matting (`rvm.onnx`, MobileNetV3) is made for exactly this: it carries
//! recurrent state from frame to frame, so the matte is stable (no flicker at hair and
//! shoulders), and refines edges at the input size while its backbone sees a quarter of it.
//! Still-image models (U²-Netp, BiRefNet) are 10–500× too slow for video and flicker, so
//! there is no fallback: without RVM the bubble shows the plain camera.

use crate::{MlError, runtime};
use image::{
    GrayImage, RgbaImage,
    imageops::{self, FilterType},
};
use ort::value::Tensor;
use snaptern_core::Rect;
use snaptern_core::framing::{ViewTracker, centered_view, person_view};
use snaptern_core::video::{CameraBackground, CameraOverlay};

const RVM: &str = "rvm.onnx";
/// Long side of the frame fed to RVM (and of the matte it returns).
const RVM_SIDE: u32 = 512;
/// RVM's backbone looks at the frame at this share of [`RVM_SIDE`] (192 px); its guided
/// filter refines the edges at the full input size.
const RVM_DOWNSAMPLE: f32 = 0.375;
/// A camera-time jump larger than this (or backwards) is a seek: start afresh.
const SEEK: f64 = 0.25;

/// Whether the model for finding the person in webcam video and ONNX Runtime are installed.
pub fn person_matting_available() -> bool {
    runtime::model(RVM).is_ok() && runtime::runtime_path().is_some()
}

/// Finds the person in consecutive webcam frames. Keep one per video being played or
/// exported; frames should come in time order (a seek or a new frame size resets it).
#[derive(Default)]
pub struct PersonMatter {
    /// RVM's recurrent state: shape and values of `r1o..r4o` from the previous frame.
    state: Option<[(Vec<i64>, Vec<f32>); 4]>,
    last_t: Option<f64>,
    last_size: (u32, u32),
}

impl PersonMatter {
    pub fn new() -> Self {
        Self::default()
    }

    /// The person matte of `frame` (camera time `t`): about [`RVM_SIDE`] pixels on its long
    /// side, same aspect as `frame`, 255 = person.
    pub fn matte(&mut self, frame: &RgbaImage, t: f64) -> Result<GrayImage, MlError> {
        self.run(frame, t, true)
            .map(|m| m.expect("waits for the model"))
    }

    /// [`Self::matte`]; with `wait` false, `None` when another inference holds the models.
    fn run(&mut self, frame: &RgbaImage, t: f64, wait: bool) -> Result<Option<GrayImage>, MlError> {
        if frame.width() < 2 || frame.height() < 2 {
            return Err(MlError::Other("camera frame too small".into()));
        }
        let path = runtime::model(RVM)?;
        let (w, h) = input_size(frame.width(), frame.height());
        let fresh = self.last_size != (w, h)
            || self
                .last_t
                .is_none_or(|last| !(0.0..=SEEK).contains(&(t - last)));
        if fresh {
            self.state = None;
        }
        let small = imageops::resize(frame, w, h, FilterType::Triangle);
        let plane = (w * h) as usize;
        let mut src = vec![0f32; plane * 3];
        for (i, p) in small.pixels().enumerate() {
            for c in 0..3 {
                src[c * plane + i] = f32::from(p[c]) / 255.0;
            }
        }
        let state = self.state.clone();
        let infer = |models: &mut runtime::Models| {
            let state =
                state.unwrap_or_else(|| std::array::from_fn(|_| (vec![1, 1, 1, 1], vec![0.0])));
            let session = models.session(&path)?;
            let src = Tensor::from_array(([1, 3, h as usize, w as usize], src))?;
            let ratio = Tensor::from_array(([1usize], vec![RVM_DOWNSAMPLE]))?;
            let [r1, r2, r3, r4] = state.map(|(shape, values)| Tensor::from_array((shape, values)));
            let outputs = session.run(ort::inputs![
                "src" => src,
                "r1i" => r1?,
                "r2i" => r2?,
                "r3i" => r3?,
                "r4i" => r4?,
                "downsample_ratio" => ratio,
            ])?;
            let output = |name: &str| {
                outputs
                    .get(name)
                    .ok_or_else(|| MlError::Other(format!("{RVM} has no output {name}")))
            };
            let (shape, pha) = output("pha")?.try_extract_tensor::<f32>()?;
            if shape[..] != [1, 1, i64::from(h), i64::from(w)] {
                return Err(MlError::Other(format!("unexpected matte shape {shape:?}")));
            }
            let bytes = pha
                .iter()
                .map(|&a| (a.clamp(0.0, 1.0) * 255.0).round() as u8)
                .collect();
            let mut next = Vec::with_capacity(4);
            for name in ["r1o", "r2o", "r3o", "r4o"] {
                let (shape, values) = output(name)?.try_extract_tensor::<f32>()?;
                next.push((shape.to_vec(), values.to_vec()));
            }
            let next: [(Vec<i64>, Vec<f32>); 4] = next.try_into().expect("four states");
            Ok((GrayImage::from_raw(w, h, bytes).expect("matte size"), next))
        };
        let result = if wait {
            runtime::with_models(infer)
        } else {
            match runtime::try_with_models(infer) {
                Some(result) => result,
                None => return Ok(None),
            }
        };
        match result {
            Ok((matte, next)) => {
                self.state = Some(next);
                self.last_t = Some(t);
                self.last_size = (w, h);
                Ok(Some(matte))
            }
            Err(e) => {
                self.state = None;
                self.last_t = None;
                Err(e)
            }
        }
    }
}

/// RVM input size: [`RVM_SIDE`] on the long side, both sides multiples of 16.
fn input_size(w: u32, h: u32) -> (u32, u32) {
    let round16 = |v: f32| ((v / 16.0).round() as u32).max(1) * 16;
    if w >= h {
        (RVM_SIDE, round16(RVM_SIDE as f32 * h as f32 / w as f32))
    } else {
        (round16(RVM_SIDE as f32 * w as f32 / h as f32), RVM_SIDE)
    }
}

/// The person in a camera frame, as the bubble needs it.
#[derive(Debug, Clone, Default)]
pub struct PersonLook {
    /// For a blurred, removed or replaced background.
    pub matte: Option<GrayImage>,
    /// For auto-centring: the view of the camera frame to show.
    pub view: Option<Rect>,
}

/// The last analysed camera frame.
struct Analysed {
    frame: u64,
    t: f64,
    matte: GrayImage,
    view: Rect,
}

/// How long a matte may stand in for frames that couldn't be analysed (model busy or a
/// failed frame), so the room doesn't flash into view.
const STAND_IN: f64 = 0.5;

/// Matte and follow-the-person view for each frame of the webcam bubble. Keep one per
/// preview or export; a missing model or failing frames show the plain bubble.
#[derive(Default)]
pub struct PersonStage {
    matter: PersonMatter,
    tracker: ViewTracker,
    /// Skip frames instead of waiting while another inference holds the models.
    preview: bool,
    last: Option<Analysed>,
    failed: bool,
    failures: usize,
}

impl PersonStage {
    /// For export: every frame is analysed, waiting for the models when they are busy.
    pub fn new() -> Self {
        Self::default()
    }

    /// For an interactive preview: never blocks on another window's inference (the last
    /// matte stands in meanwhile).
    pub fn for_preview() -> Self {
        Self {
            preview: true,
            ..Self::default()
        }
    }

    /// Frames that could not be analysed (shown with a stand-in matte or plain).
    pub fn failures(&self) -> usize {
        self.failures
    }

    /// What `overlay` needs of the person in `frame` (camera time `t`).
    pub fn look(&mut self, frame: &RgbaImage, t: f64, overlay: &CameraOverlay) -> PersonLook {
        if !overlay.needs_person() || self.failed {
            return PersonLook::default();
        }
        let id = fingerprint(frame);
        if self.last.as_ref().is_none_or(|a| a.frame != id) {
            match self.matter.run(frame, t, !self.preview) {
                Ok(Some(matte)) => {
                    let fallback = centered_view(frame.width(), frame.height());
                    let view = self.tracker.update(person_view(&matte), fallback, t);
                    self.last = Some(Analysed {
                        frame: id,
                        t,
                        matte,
                        view,
                    });
                }
                Ok(None) => {}
                Err(MlError::ModelMissing(_)) => {
                    self.failed = true;
                    return PersonLook::default();
                }
                Err(e) => {
                    self.failures += 1;
                    log::warn!("webcam person matte: {e}");
                }
            }
        }
        let Some(a) = self
            .last
            .as_ref()
            .filter(|a| a.frame == id || (t - a.t).abs() <= STAND_IN)
        else {
            return PersonLook::default();
        };
        PersonLook {
            matte: (overlay.background != CameraBackground::Original).then(|| a.matte.clone()),
            view: overlay.auto_center.then_some(a.view),
        }
    }
}

/// Identifies a decoded frame cheaply (its size and a sparse sample of its pixels), so a
/// frame shown again (paused, or a 60 fps preview of 30 fps video) isn't analysed twice.
fn fingerprint(frame: &RgbaImage) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    frame.dimensions().hash(&mut hasher);
    let pixels = frame.as_raw().as_chunks::<4>().0;
    let step = (pixels.len() / 509).max(1);
    for px in pixels.iter().step_by(step).take(509) {
        px.hash(&mut hasher);
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_keeps_the_aspect_in_multiples_of_16() {
        assert_eq!(input_size(1280, 720), (512, 288));
        assert_eq!(input_size(640, 480), (512, 384));
        assert_eq!(input_size(720, 1280), (288, 512));
    }

    #[test]
    fn plain_bubble_needs_no_model() {
        let mut stage = PersonStage::new();
        let frame = RgbaImage::new(64, 36);
        let overlay = CameraOverlay {
            enabled: true,
            ..Default::default()
        };
        let look = stage.look(&frame, 0.0, &overlay);
        assert!(look.matte.is_none() && look.view.is_none());
    }
}
