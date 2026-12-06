//! Shows how the webcam bubble finds and follows the person: writes one PNG per frame with
//! the camera (room dimmed by the person matte, the found head-and-shoulders view in white,
//! the followed view in yellow), the plain bubble, and the auto-centred bubble with the
//! chosen background.
//!
//! `cargo run --release -p snaptern-tools --example person_tracking -- <camera.mp4> <out dir> [original|blur|remove]`
//! (needs `rvm.onnx`; `ffmpeg -i <out dir>/%05d.png out.gif` makes an animation).

use image::{GrayImage, Rgba, RgbaImage, imageops};
use snaptern_core::Rect;
use snaptern_core::framing::{ViewTracker, centered_view, person_view};
use snaptern_core::video::{CameraBackground, CameraOverlay, CameraShape, Corner};
use snaptern_media::{FrameReader, FrameReaderOptions};
use snaptern_ml::PersonMatter;
use snaptern_render::{CameraLook, draw_camera_look};

const PANEL: (u32, u32) = (640, 360);
const TILE: u32 = 360;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, out, rest @ ..] = args.as_slice() else {
        anyhow::bail!("usage: person_tracking <camera.mp4> <out dir> [original|blur|remove]");
    };
    let background = match rest.first().map(String::as_str) {
        Some("blur") => CameraBackground::Blur,
        Some("remove") => CameraBackground::Remove,
        _ => CameraBackground::Original,
    };
    std::fs::create_dir_all(out)?;
    let options = FrameReaderOptions {
        start: 0.0,
        end: None,
        fps: 15.0,
        max_width: 720,
        max_height: 720,
        preview: false,
    };
    let mut matter = PersonMatter::new();
    let mut tracker = ViewTracker::new();
    let plain = CameraOverlay {
        enabled: true,
        shape: CameraShape::Circle,
        size: 0.5,
        corner: Corner::TopLeft,
        margin: 0.03,
        mirror: false,
        ..Default::default()
    };
    let styled = CameraOverlay {
        background,
        auto_center: true,
        ..plain
    };
    for (i, (t, frame)) in FrameReader::open(std::path::Path::new(input), &options)?.enumerate() {
        let matte = matter.matte(&frame, t)?;
        let found = person_view(&matte);
        let fallback = centered_view(frame.width(), frame.height());
        let view = tracker.update(found, fallback, t);
        let mut sheet = RgbaImage::from_pixel(PANEL.0 + 2 * TILE, TILE, Rgba([28, 28, 32, 255]));
        let panel = debug_panel(&frame, &matte, found, view);
        imageops::overlay(&mut sheet, &panel, 0, i64::from((TILE - PANEL.1) / 2));
        let before = bubble(&frame, &plain, &CameraLook::default());
        imageops::overlay(&mut sheet, &before, i64::from(PANEL.0), 0);
        let look = CameraLook {
            matte: (background != CameraBackground::Original).then_some(&matte),
            view: Some(view),
            scene: None,
        };
        let after = bubble(&frame, &styled, &look);
        imageops::overlay(&mut sheet, &after, i64::from(PANEL.0 + TILE), 0);
        sheet.save(std::path::Path::new(out).join(format!("{i:05}.png")))?;
    }
    Ok(())
}

/// The camera frame with the room dimmed by the matte and the views outlined.
fn debug_panel(frame: &RgbaImage, matte: &GrayImage, found: Option<Rect>, view: Rect) -> RgbaImage {
    let mut panel = imageops::resize(frame, PANEL.0, PANEL.1, imageops::FilterType::Triangle);
    let matte = imageops::resize(matte, PANEL.0, PANEL.1, imageops::FilterType::Triangle);
    for (p, m) in panel.pixels_mut().zip(matte.pixels()) {
        let a = f32::from(m[0]) / 255.0;
        let gray = (u16::from(p[0]) + u16::from(p[1]) + u16::from(p[2])) as f32 / 3.0 * 0.35;
        for c in 0..3 {
            p[c] = (gray + (f32::from(p[c]) - gray) * a).round() as u8;
        }
    }
    if let Some(found) = found {
        outline(&mut panel, found, 1, [255, 255, 255]);
    }
    outline(&mut panel, view, 3, [255, 204, 0]);
    panel
}

fn outline(image: &mut RgbaImage, view: Rect, width: u32, rgb: [u8; 3]) {
    let (w, h) = (image.width() as f32, image.height() as f32);
    let x0 = (view.x * w).round() as i64;
    let y0 = (view.y * h).round() as i64;
    let x1 = (view.right() * w).round() as i64 - 1;
    let y1 = (view.bottom() * h).round() as i64 - 1;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let edge = x - x0 < i64::from(width)
                || x1 - x < i64::from(width)
                || y - y0 < i64::from(width)
                || y1 - y < i64::from(width);
            if edge && x >= 0 && y >= 0 && (x as f32) < w && (y as f32) < h {
                image.put_pixel(x as u32, y as u32, Rgba([rgb[0], rgb[1], rgb[2], 255]));
            }
        }
    }
}

/// The bubble drawn on a soft backdrop, cropped to a `TILE` square around it.
fn bubble(frame: &RgbaImage, overlay: &CameraOverlay, look: &CameraLook) -> RgbaImage {
    let side = 640u32;
    let mut canvas = RgbaImage::from_fn(side, side, |x, y| {
        let k = (x + y) as f32 / (2 * side) as f32;
        Rgba([
            (88.0 + 60.0 * k) as u8,
            (96.0 - 10.0 * k) as u8,
            (226.0 - 20.0 * k) as u8,
            255,
        ])
    });
    draw_camera_look(&mut canvas, side, side, frame, overlay, look);
    imageops::crop_imm(&canvas, 0, 0, TILE, TILE).to_image()
}
