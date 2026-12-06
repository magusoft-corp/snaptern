//! Webcam bubble drawn over a composed video frame (picture-in-picture).

use image::{GrayImage, RgbaImage, imageops};
use snaptern_core::Rect;
use snaptern_core::video::{CameraBackground, CameraOverlay, CameraShape, Corner};

/// Where the bubble of `overlay` sits in a `width × height` output, in output pixels.
pub fn camera_rect(overlay: &CameraOverlay, width: u32, height: u32) -> Rect {
    let short = width.min(height) as f32;
    let side = (overlay.size.clamp(0.1, 0.5) * short).round().max(8.0);
    let margin = (overlay.margin.clamp(0.0, 0.2) * short).round();
    let (w, h) = (width as f32, height as f32);
    let x = match overlay.corner {
        Corner::TopLeft | Corner::BottomLeft => margin,
        Corner::TopRight | Corner::BottomRight => w - margin - side,
    };
    let y = match overlay.corner {
        Corner::TopLeft | Corner::TopRight => margin,
        Corner::BottomLeft | Corner::BottomRight => h - margin - side,
    };
    Rect::new(x, y, side, side)
}

/// Signed distance (pixels, negative inside) from `(px, py)` to the bubble outline.
fn distance(shape: CameraShape, r: Rect, px: f32, py: f32) -> f32 {
    let (cx, cy) = (r.x + r.width / 2.0, r.y + r.height / 2.0);
    let half = r.width / 2.0;
    let radius = match shape {
        CameraShape::Circle => half,
        CameraShape::Rounded => r.width * 0.18,
        CameraShape::Square => r.width * 0.04,
    };
    let (dx, dy) = (
        (px - cx).abs() - (half - radius),
        (py - cy).abs() - (half - radius),
    );
    let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
    outside + dx.max(dy).min(0.0) - radius
}

/// What is known about the person in a camera frame, from `snaptern_core::framing` and a matte.
#[derive(Debug, Clone, Copy, Default)]
pub struct CameraLook<'a> {
    /// Person matte of the camera frame (any resolution, same aspect; 255 = person).
    /// Without it the background options fall back to showing the room.
    pub matte: Option<&'a GrayImage>,
    /// The square of the camera frame to show (fractions of its width and height, see
    /// `snaptern_core::framing`); `None` = the centre square.
    pub view: Option<Rect>,
    /// The picture behind the person with [`CameraBackground::Replace`] (any size, it
    /// covers the bubble), from [`camera_scene`].
    pub scene: Option<&'a RgbaImage>,
}

/// Side of the picture [`camera_scene`] renders (the bubble rarely gets larger).
const SCENE_SIDE: u32 = 512;

/// The picture `overlay` puts behind the person, when it replaces the room. `backdrop` is the
/// video's backdrop background, `images` its pictures.
pub fn camera_scene(
    overlay: &CameraOverlay,
    backdrop: &snaptern_core::Background,
    images: &crate::Images,
) -> Option<RgbaImage> {
    (overlay.background == CameraBackground::Replace).then(|| {
        let bg = overlay.scene.background(backdrop);
        crate::render_background(&bg, 0.0, SCENE_SIDE, SCENE_SIDE, images)
    })
}

/// Draws `camera` (any size; the centre square is used) as a bubble with a soft shadow and a
/// thin light rim onto `out`, a `width × height` straight-alpha RGBA frame.
pub fn draw_camera(
    out: &mut [u8],
    width: u32,
    height: u32,
    camera: &RgbaImage,
    overlay: &CameraOverlay,
) {
    draw_camera_look(out, width, height, camera, overlay, &CameraLook::default());
}

/// [`draw_camera`] with the person found: shows `look.view` of the camera and, per
/// `overlay.background`, blurs the room or cuts the person out of it (no bubble then, just
/// the person over the frame with a soft shadow, fading out at the bottom edge).
pub fn draw_camera_look(
    out: &mut [u8],
    width: u32,
    height: u32,
    camera: &RgbaImage,
    overlay: &CameraOverlay,
    look: &CameraLook,
) {
    if camera.width() == 0 || camera.height() == 0 || width == 0 || height == 0 {
        return;
    }
    debug_assert_eq!(out.len(), (width * height * 4) as usize);
    let matte = look.matte.filter(|m| m.width() > 1 && m.height() > 1);
    let background = match (matte, overlay.background, look.scene) {
        (None, _, _) | (_, CameraBackground::Replace, None) => CameraBackground::Original,
        (Some(_), background, _) => background,
    };
    let scene = look
        .scene
        .filter(|_| background == CameraBackground::Replace);
    let r = camera_rect(overlay, width, height);
    let (cw, ch) = (camera.width() as f32, camera.height() as f32);
    let view = look
        .view
        .unwrap_or_else(|| snaptern_core::framing::centered_view(camera.width(), camera.height()));
    let crop = (view.width * cw)
        .min(view.height * ch)
        .clamp(1.0, cw.min(ch));
    let sx0 = (view.x * cw).clamp(0.0, cw - crop);
    let sy0 = (view.y * ch).clamp(0.0, ch - crop);
    let k = crop / r.width;
    // Camera pixel → matte pixel.
    let (mx, my) = matte.map_or((0.0, 0.0), |m| {
        (m.width() as f32 / cw, m.height() as f32 / ch)
    });
    let blurred = (background == CameraBackground::Blur).then(|| blurred_room(camera));
    let shadow_matte = (background == CameraBackground::Remove)
        .then(|| matte.map(|m| imageops::blur(&imageops::thumbnail(m, 64, 64), 2.0)))
        .flatten();
    let shadow = (r.width * 0.06).max(2.0);
    let x0 = (r.x - shadow * 2.0).floor().max(0.0) as u32;
    let y0 = (r.y - shadow * 1.5).floor().max(0.0) as u32;
    let x1 = ((r.right() + shadow * 2.0).ceil() as u32).min(width);
    let y1 = ((r.bottom() + shadow * 3.0).ceil() as u32).min(height);
    let cut_out = background == CameraBackground::Remove;
    // The cut-out person keeps the bubble's square, fading out over its bottom eighth.
    let shape = if cut_out {
        CameraShape::Square
    } else {
        overlay.shape
    };
    let fade = r.width / 8.0;
    // Camera position (pixels) of an output pixel.
    let source = |px: f32, py: f32| {
        let mut u = (px - r.x) * k;
        if overlay.mirror {
            u = crop - u;
        }
        (sx0 + u, sy0 + (py - r.y) * k)
    };
    for y in y0..y1 {
        for x in x0..x1 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = distance(shape, r, px, py);
            let i = ((y * width + x) * 4) as usize;
            let dst = &mut out[i..i + 4];
            if cut_out {
                // Shadow cast by the person (offset down), not by the box around them.
                if let Some(sm) = &shadow_matte
                    && d < shadow
                {
                    let (u, v) = source(px, py - shadow * 0.6);
                    let (sx, sy) = (sm.width() as f32 / cw, sm.height() as f32 / ch);
                    let s = gray(sm, u * sx - 0.5, v * sy - 0.5);
                    let edge = (0.5 - d / shadow).clamp(0.0, 1.0);
                    blend(dst, [0, 0, 0], 0.30 * s * edge * edge_fade(r, fade, px, py));
                }
            } else {
                // Shadow below the bubble (offset down a little), under everything else.
                let ds = distance(shape, r, px, py - shadow * 0.5);
                if ds > -1.0 {
                    let a = 0.32 * (-(ds.max(0.0) / shadow).powi(2)).exp();
                    blend(dst, [0, 0, 0], a);
                }
            }
            let cover = (0.5 - d).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let (u, v) = source(px, py);
            let c = crate::pixels::bilinear(camera, u - 0.5, v - 0.5, true);
            let person = matte.map_or(1.0, |m| gray(m, u * mx - 0.5, v * my - 0.5));
            match (&blurred, scene) {
                (_, Some(scene)) => {
                    let (sx, sy) = (
                        (px - r.x) / r.width * scene.width() as f32,
                        (py - r.y) / r.height * scene.height() as f32,
                    );
                    let b = crate::pixels::bilinear(scene, sx - 0.5, sy - 0.5, true);
                    let mixed: [u8; 3] = std::array::from_fn(|i| {
                        (f32::from(b[i]) + (f32::from(c[i]) - f32::from(b[i])) * person).round()
                            as u8
                    });
                    blend(dst, mixed, cover);
                }
                (Some(room), None) => {
                    let (bx, by) = (room.width() as f32 / cw, room.height() as f32 / ch);
                    let b = crate::pixels::bilinear(room, u * bx - 0.5, v * by - 0.5, true);
                    let mixed: [u8; 3] = std::array::from_fn(|i| {
                        (f32::from(b[i]) + (f32::from(c[i]) - f32::from(b[i])) * person).round()
                            as u8
                    });
                    blend(dst, mixed, cover);
                }
                (None, None) if cut_out => {
                    let a = cover * person * edge_fade(r, fade, px, py);
                    blend(dst, [c[0], c[1], c[2]], a * f32::from(c[3]) / 255.0);
                }
                (None, None) => blend(dst, [c[0], c[1], c[2]], cover * f32::from(c[3]) / 255.0),
            }
            if !cut_out {
                // Thin light rim just inside the outline.
                let rim = (1.5 - (d + 1.5).abs()).clamp(0.0, 1.0) * 0.35;
                if rim > 0.0 {
                    blend(dst, [255, 255, 255], rim * cover);
                }
            }
        }
    }
}

/// How much of the cut-out person shows at `(px, py)`: fades out over the bottom `fade`
/// pixels of `r` and softly over a quarter of that at its sides.
fn edge_fade(r: Rect, fade: f32, px: f32, py: f32) -> f32 {
    let side = fade / 4.0;
    let bottom = ((r.bottom() - py) / fade).clamp(0.0, 1.0);
    let sides = ((px - r.x) / side)
        .min((r.right() - px) / side)
        .clamp(0.0, 1.0);
    bottom * sides
}

/// The camera frame shrunk and blurred: the soft room behind the person.
fn blurred_room(camera: &RgbaImage) -> RgbaImage {
    let small = imageops::thumbnail(camera, 96, 96);
    imageops::blur(&small, 2.5)
}

/// What [`put_behind`] puts behind the subject of a still image.
#[derive(Debug, Clone, Copy)]
pub enum Behind<'a> {
    /// The image itself, strongly blurred (portrait look).
    Blur,
    /// A picture scaled to cover the image.
    Picture(&'a RgbaImage),
}

/// `image` with everything outside its subject (`matte`, any resolution, 255 = subject)
/// swapped for `behind`. The result is opaque where the image was.
pub fn put_behind(image: &RgbaImage, matte: &GrayImage, behind: Behind) -> RgbaImage {
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 || matte.width() == 0 || matte.height() == 0 {
        return image.clone();
    }
    let back = match behind {
        Behind::Blur => {
            // Blur a reduced copy (same look, a fraction of the cost) and scale it back up.
            let k = (480.0 / w.max(h) as f32).min(1.0);
            let small = imageops::resize(
                image,
                ((w as f32 * k).round() as u32).max(1),
                ((h as f32 * k).round() as u32).max(1),
                imageops::FilterType::Triangle,
            );
            let sigma = (w.min(h) as f32 * k / 40.0).max(1.5);
            imageops::resize(
                &imageops::blur(&small, sigma),
                w,
                h,
                imageops::FilterType::Triangle,
            )
        }
        Behind::Picture(picture) => cover(picture, w, h),
    };
    let (mx, my) = (
        matte.width() as f32 / w as f32,
        matte.height() as f32 / h as f32,
    );
    let mut out = image.clone();
    for (x, y, p) in out.enumerate_pixels_mut() {
        // The subject over the new background (source-over, straight alpha); transparent
        // pixels of the image stay transparent however strong the matte is there.
        let m = gray(
            matte,
            (x as f32 + 0.5) * mx - 0.5,
            (y as f32 + 0.5) * my - 0.5,
        );
        let a = m * f32::from(p[3]) / 255.0;
        let b = back.get_pixel(x, y).0;
        let ba = f32::from(b[3]) / 255.0 * (1.0 - a);
        let alpha = a + ba;
        for c in 0..3 {
            let v = if alpha > 0.0 {
                (f32::from(p[c]) * a + f32::from(b[c]) * ba) / alpha
            } else {
                0.0
            };
            p[c] = v.round() as u8;
        }
        p[3] = (alpha * 255.0).round() as u8;
    }
    out
}

/// `picture` scaled to cover `w × h` and cropped to the centre.
fn cover(picture: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let (pw, ph) = (
        picture.width().max(1) as f32,
        picture.height().max(1) as f32,
    );
    let k = (w as f32 / pw).max(h as f32 / ph);
    let (sw, sh) = (
        ((pw * k).ceil() as u32).max(w),
        ((ph * k).ceil() as u32).max(h),
    );
    let scaled = imageops::resize(picture, sw, sh, imageops::FilterType::Triangle);
    imageops::crop_imm(&scaled, (sw - w) / 2, (sh - h) / 2, w, h).to_image()
}

/// Bilinear sample of a matte, 0..1.
fn gray(m: &GrayImage, x: f32, y: f32) -> f32 {
    let taps = |at: f32, len: u32| {
        let at = at.clamp(0.0, (len - 1) as f32);
        let first = at as u32;
        (first, (first + 1).min(len - 1), at - first as f32)
    };
    let (l, rr, fx) = taps(x, m.width());
    let (t, b, fy) = taps(y, m.height());
    let p = |x, y| f32::from(m.get_pixel(x, y).0[0]);
    let top = p(l, t) + (p(rr, t) - p(l, t)) * fx;
    let bottom = p(l, b) + (p(rr, b) - p(l, b)) * fx;
    (top + (bottom - top) * fy) / 255.0
}

fn blend(dst: &mut [u8], rgb: [u8; 3], a: f32) {
    if a <= 0.0 {
        return;
    }
    let a = a.min(1.0);
    for c in 0..3 {
        dst[c] = (f32::from(dst[c]) * (1.0 - a) + f32::from(rgb[c]) * a).round() as u8;
    }
    dst[3] = (f32::from(dst[3]) + (255.0 - f32::from(dst[3])) * a).round() as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bubble_sits_in_its_corner() {
        let o = CameraOverlay {
            size: 0.25,
            margin: 0.05,
            ..Default::default()
        };
        let r = camera_rect(&o, 1920, 1080);
        assert_eq!((r.width, r.height), (270.0, 270.0));
        assert_eq!((r.right(), r.bottom()), (1920.0 - 54.0, 1080.0 - 54.0));
        let r = camera_rect(
            &CameraOverlay {
                corner: Corner::TopLeft,
                ..o
            },
            1920,
            1080,
        );
        assert_eq!((r.x, r.y), (54.0, 54.0));
    }

    #[test]
    fn draws_the_camera_inside_a_circle_only() {
        let (w, h) = (400u32, 300u32);
        let mut out = vec![0u8; (w * h * 4) as usize];
        for px in out.chunks_mut(4) {
            px.copy_from_slice(&[10, 20, 30, 255]);
        }
        let camera = RgbaImage::from_pixel(64, 48, image::Rgba([200, 40, 40, 255]));
        let o = CameraOverlay::default();
        draw_camera(&mut out, w, h, &camera, &o);
        let r = camera_rect(&o, w, h);
        let at = |x: f32, y: f32| {
            let i = ((y as u32 * w + x as u32) * 4) as usize;
            [out[i], out[i + 1], out[i + 2]]
        };
        let c = at(r.x + r.width / 2.0, r.y + r.height / 2.0);
        assert!(c[0] > 180 && c[1] < 70, "centre shows the camera: {c:?}");
        // The bubble's bounding-box corner is outside the circle: background (maybe shadowed).
        let corner = at(r.x + 1.0, r.y + 1.0);
        assert!(corner[0] < 40, "corner stays background: {corner:?}");
        // Far away is untouched.
        assert_eq!(at(5.0, 5.0), [10, 20, 30]);
    }

    /// A camera frame with a red person (left half) in a green room, and its matte.
    fn person_left() -> (RgbaImage, GrayImage) {
        let frame = RgbaImage::from_fn(64, 48, |x, _| {
            image::Rgba(if x < 32 {
                [220, 30, 30, 255]
            } else {
                [30, 200, 30, 255]
            })
        });
        let matte = GrayImage::from_fn(32, 24, |x, _| image::Luma([if x < 16 { 255 } else { 0 }]));
        (frame, matte)
    }

    fn render(overlay: &CameraOverlay, look: &CameraLook) -> (Vec<u8>, Rect, u32) {
        let (w, h) = (400u32, 300u32);
        let mut out = vec![0u8; (w * h * 4) as usize];
        for px in out.chunks_mut(4) {
            px.copy_from_slice(&[10, 20, 200, 255]);
        }
        let (frame, _) = person_left();
        draw_camera_look(&mut out, w, h, &frame, overlay, look);
        (out, camera_rect(overlay, w, h), w)
    }

    fn pixel(out: &[u8], w: u32, x: f32, y: f32) -> [u8; 3] {
        let i = ((y as u32 * w + x as u32) * 4) as usize;
        [out[i], out[i + 1], out[i + 2]]
    }

    #[test]
    fn removed_background_shows_the_video_behind_the_person() {
        let (_, matte) = person_left();
        let overlay = CameraOverlay {
            background: CameraBackground::Remove,
            mirror: false,
            shape: CameraShape::Square,
            ..Default::default()
        };
        let look = CameraLook {
            matte: Some(&matte),
            view: Some(Rect::new(0.0, 0.0, 1.0, 1.0)),
            scene: None,
        };
        let (out, r, w) = render(&overlay, &look);
        let mid = r.y + r.height / 2.0;
        let person = pixel(&out, w, r.x + r.width * 0.2, mid);
        assert!(
            person[0] > 180 && person[2] < 80,
            "person drawn: {person:?}"
        );
        let room = pixel(&out, w, r.x + r.width * 0.8, mid);
        assert!(
            room[2] > 150 && room[1] < 60,
            "video shows through the room: {room:?}"
        );
    }

    #[test]
    fn blurred_background_keeps_the_person_sharp() {
        let (_, matte) = person_left();
        let overlay = CameraOverlay {
            background: CameraBackground::Blur,
            mirror: false,
            shape: CameraShape::Square,
            ..Default::default()
        };
        let look = CameraLook {
            matte: Some(&matte),
            view: Some(Rect::new(0.0, 0.0, 1.0, 1.0)),
            scene: None,
        };
        let (out, r, w) = render(&overlay, &look);
        let mid = r.y + r.height / 2.0;
        // The view is the left 48 of 64 columns, so the person's edge sits at 2/3. Right
        // next to it the person stays red and the blurred room mixes both.
        let person = pixel(&out, w, r.x + r.width * 0.6, mid);
        assert!(person[0] > 180 && person[1] < 70, "{person:?}");
        let sharp = render(
            &CameraOverlay {
                background: CameraBackground::Original,
                ..overlay
            },
            &look,
        )
        .0;
        let near = r.x + r.width * 0.71;
        let (room, plain) = (pixel(&out, w, near, mid), pixel(&sharp, w, near, mid));
        assert!(plain[0] < 40, "sharp room is green: {plain:?}");
        assert!(
            room[0] > plain[0] + 8,
            "blurred room mixes in red: {room:?}"
        );
        let far = pixel(&out, w, r.x + r.width * 0.97, mid);
        assert!(
            far[1] > 150,
            "room far from the person stays green: {far:?}"
        );
    }

    #[test]
    fn view_picks_the_part_of_the_camera_shown() {
        let overlay = CameraOverlay {
            mirror: false,
            shape: CameraShape::Square,
            ..Default::default()
        };
        // The right square of the frame: only the green room.
        let look = CameraLook {
            matte: None,
            view: Some(Rect::new(0.25, 0.0, 0.75, 1.0)),
            scene: None,
        };
        let (out, r, w) = render(&overlay, &look);
        let c = pixel(&out, w, r.x + r.width * 0.75, r.y + r.height / 2.0);
        assert!(c[1] > 150 && c[0] < 80, "{c:?}");
        let left = pixel(&out, w, r.x + 4.0, r.y + r.height / 2.0);
        assert!(
            left[0] > 150,
            "left edge of the view is the person: {left:?}"
        );
    }

    #[test]
    fn replaced_background_shows_the_scene_behind_the_person() {
        let (_, matte) = person_left();
        let scene = RgbaImage::from_pixel(8, 8, image::Rgba([250, 250, 250, 255]));
        let overlay = CameraOverlay {
            background: CameraBackground::Replace,
            mirror: false,
            shape: CameraShape::Square,
            ..Default::default()
        };
        let look = CameraLook {
            matte: Some(&matte),
            view: Some(Rect::new(0.0, 0.0, 1.0, 1.0)),
            scene: Some(&scene),
        };
        let (out, r, w) = render(&overlay, &look);
        let mid = r.y + r.height / 2.0;
        let person = pixel(&out, w, r.x + r.width * 0.3, mid);
        assert!(person[0] > 180 && person[1] < 70, "{person:?}");
        let room = pixel(&out, w, r.x + r.width * 0.9, mid);
        assert!(
            room.iter().all(|&c| c > 230),
            "scene replaces the room: {room:?}"
        );
        // Without a scene there is nothing to put there: the room stays.
        let look = CameraLook {
            scene: None,
            ..look
        };
        let (out, _, _) = render(&overlay, &look);
        let room = pixel(&out, w, r.x + r.width * 0.9, mid);
        assert!(room[1] > 150 && room[0] < 80, "{room:?}");
    }

    #[test]
    fn put_behind_swaps_everything_but_the_subject() {
        let (frame, matte) = person_left();
        let white = RgbaImage::from_pixel(3, 5, image::Rgba([255, 255, 255, 255]));
        let out = put_behind(&frame, &matte, Behind::Picture(&white));
        assert_eq!(out.dimensions(), frame.dimensions());
        assert_eq!(out.get_pixel(5, 20).0, [220, 30, 30, 255]);
        assert_eq!(out.get_pixel(60, 20).0, [255, 255, 255, 255]);
        // A transparent pixel of the image stays hidden behind the new background.
        let mut hidden = frame.clone();
        hidden.put_pixel(5, 20, image::Rgba([220, 30, 30, 0]));
        let out = put_behind(&hidden, &matte, Behind::Picture(&white));
        assert_eq!(out.get_pixel(5, 20).0, [255, 255, 255, 255]);
        let blurred = put_behind(&frame, &matte, Behind::Blur);
        assert_eq!(blurred.get_pixel(5, 20).0, [220, 30, 30, 255]);
        let near = blurred.get_pixel(34, 20).0;
        assert!(
            near[0] > 34,
            "the blur mixes the subject's red into the room: {near:?}"
        );
    }
}
