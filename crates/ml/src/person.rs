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
const SEEK: f64 = 0.5;

/// Whether the model for finding the person in webcam video is installed.
pub fn person_matting_available() -> bool {
    runtime::model(RVM).is_ok()
}

/// Finds the person in consecutive webcam frames. Keep one per video being played or
/// exported; frames should come in time order (a seek just resets the state).
#[derive(Default)]
pub struct PersonMatter {
    /// RVM's recurrent state: shape and values of `r1o..r4o` from the previous frame.
    state: Option<[(Vec<i64>, Vec<f32>); 4]>,
    last_t: Option<f64>,
}

impl PersonMatter {
    pub fn new() -> Self {
        Self::default()
    }

    /// The person matte of `frame` (camera time `t`): about [`RVM_SIDE`] pixels on its long
    /// side, same aspect as `frame`, 255 = person.
    pub fn matte(&mut self, frame: &RgbaImage, t: f64) -> Result<GrayImage, MlError> {
        if frame.width() < 2 || frame.height() < 2 {
            return Err(MlError::Other("camera frame too small".into()));
        }
        let fresh = self
            .last_t
            .is_none_or(|last| !(0.0..=SEEK).contains(&(t - last)));
        self.last_t = Some(t);
        if fresh {
            self.state = None;
        }
        let path = runtime::model(RVM)?;
        let (w, h) = input_size(frame.width(), frame.height());
        let small = imageops::resize(frame, w, h, FilterType::Triangle);
        let plane = (w * h) as usize;
        let mut src = vec![0f32; plane * 3];
        for (i, p) in small.pixels().enumerate() {
            for c in 0..3 {
                src[c * plane + i] = f32::from(p[c]) / 255.0;
            }
        }
        let state = self
            .state
            .take()
            .unwrap_or_else(|| std::array::from_fn(|_| (vec![1, 1, 1, 1], vec![0.0])));
        let (matte, next) = runtime::with_models(|models| {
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
            let (shape, pha) = outputs["pha"].try_extract_tensor::<f32>()?;
            if shape[..] != [1, 1, i64::from(h), i64::from(w)] {
                return Err(MlError::Other(format!("unexpected matte shape {shape:?}")));
            }
            let bytes = pha
                .iter()
                .map(|&a| (a.clamp(0.0, 1.0) * 255.0).round() as u8)
                .collect();
            let mut next = Vec::with_capacity(4);
            for name in ["r1o", "r2o", "r3o", "r4o"] {
                let (shape, values) = outputs[name].try_extract_tensor::<f32>()?;
                next.push((shape.to_vec(), values.to_vec()));
            }
            let next: [(Vec<i64>, Vec<f32>); 4] = next.try_into().expect("four states");
            Ok((GrayImage::from_raw(w, h, bytes).expect("matte size"), next))
        })?;
        self.state = Some(next);
        Ok(matte)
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
    /// For a blurred or removed background.
    pub matte: Option<GrayImage>,
    /// For auto-centring: the view of the camera frame to show.
    pub view: Option<Rect>,
}

/// Matte and follow-the-person view for each frame of the webcam bubble. Keep one per
/// preview or export; a missing model or a failed frame just shows the plain bubble.
#[derive(Default)]
pub struct PersonStage {
    matter: PersonMatter,
    tracker: ViewTracker,
    /// Last result, reused while the same camera frame is shown again (paused preview).
    cache: Option<(f64, (u32, u32), PersonLook)>,
    failed: bool,
}

impl PersonStage {
    pub fn new() -> Self {
        Self::default()
    }

    /// What `overlay` needs of the person in `frame` (camera time `t`).
    pub fn look(&mut self, frame: &RgbaImage, t: f64, overlay: &CameraOverlay) -> PersonLook {
        if !overlay.needs_person() || self.failed {
            return PersonLook::default();
        }
        if let Some((ct, size, look)) = &self.cache
            && *ct == t
            && *size == frame.dimensions()
        {
            return look.clone();
        }
        let matte = match self.matter.matte(frame, t) {
            Ok(matte) => matte,
            Err(MlError::ModelMissing(_)) => {
                self.failed = true;
                return PersonLook::default();
            }
            Err(e) => {
                log::warn!("webcam person matte: {e}");
                return PersonLook::default();
            }
        };
        let view = overlay.auto_center.then(|| {
            let fallback = centered_view(frame.width(), frame.height());
            self.tracker.update(person_view(&matte), fallback, t)
        });
        let look = PersonLook {
            matte: (overlay.background != CameraBackground::Original).then_some(matte),
            view,
        };
        self.cache = Some((t, frame.dimensions(), look.clone()));
        look
    }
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
