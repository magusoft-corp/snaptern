use crate::MlError;
use image::{RgbaImage, imageops};
use imageproc::{geometry::min_area_rect, point::Point};
use nalgebra::Vector2;
use ort::{session::Session, value::Tensor};
use snaptern_core::Rect;

type V = Vector2<f32>;

/// Source coordinates of the top-left corner and both edges of a rectified crop.
pub(crate) struct Crop {
    origin: V,
    across: V,
    down: V,
    pub bbox: Rect,
}

impl Crop {
    pub fn width_at(&self, height: usize) -> usize {
        ((height as f32 * self.across.norm() / self.down.norm()).ceil() as usize).clamp(1, 4096)
    }

    /// Sample the rotated crop directly into its padded BGR recognition tensor.
    pub fn write(&self, image: &RgbaImage, tensor: &mut [f32], stride: usize, height: usize) {
        let width = self.width_at(height);
        let step = self.across / width as f32;
        for y in 0..height {
            let mut pos = self.origin + step * 0.5 + self.down * ((y as f32 + 0.5) / height as f32);
            for x in 0..width {
                let color = imageops::interpolate_bilinear(
                    image,
                    pos.x.clamp(0., (image.width() - 1) as f32),
                    pos.y.clamp(0., (image.height() - 1) as f32),
                )
                .unwrap();
                for c in 0..3 {
                    tensor[(c * height + y) * stride + x] = f32::from(color[2 - c]) / 127.5 - 1.;
                }
                pos += step;
            }
        }
    }
}

pub(crate) const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
pub(crate) const STD: [f32; 3] = [0.229, 0.224, 0.225];

pub(crate) fn normalized(image: &RgbaImage, divisor: f32, bgr: bool) -> Vec<f32> {
    let mut data = Vec::with_capacity(image.as_raw().len() / 4 * 3);
    for c in 0..3 {
        let channel = if bgr { 2 - c } else { c };
        let scale = 1. / (divisor * STD[c]);
        let bias = MEAN[c] / STD[c];
        data.extend(image.pixels().map(|p| f32::from(p[channel]) * scale - bias));
    }
    data
}

pub(crate) fn detect(session: &mut Session, image: &RgbaImage) -> Result<Vec<Crop>, MlError> {
    let (iw, ih) = image.dimensions();
    let scale = (960. / iw.max(ih) as f32).min(1.);
    let side = |n| (((n as f32 * scale / 32.).round() as u32).max(1)) * 32;
    let (w, h) = (side(iw), side(ih));
    let resized = imageops::resize(image, w, h, imageops::FilterType::Triangle);
    let input = Tensor::from_array((
        [1, 3, h as usize, w as usize],
        normalized(&resized, 255., true),
    ))?;
    let outputs = session.run(ort::inputs![input])?;
    let (shape, map) = outputs[0].try_extract_tensor::<f32>()?;
    let &[1, 1, mh, mw] = &shape[..] else {
        return Err(MlError::Other(format!("unexpected DB output {shape:?}")));
    };
    if mw <= 0 || mh <= 0 || mw > 4096 || mh > 4096 {
        return Err(MlError::Other(format!("invalid DB map {shape:?}")));
    }
    Ok(boxes(map, mw as u32, mh as u32, iw, ih))
}

fn boxes(map: &[f32], w: u32, h: u32, iw: u32, ih: u32) -> Vec<Crop> {
    // A one-pixel border keeps neighbor traversal uniform for text on image edges.
    let stride = (w + 2) as usize;
    let mut binary = vec![0u8; stride * (h + 2) as usize];
    for (row, probs) in binary
        .chunks_exact_mut(stride)
        .skip(1)
        .zip(map.chunks_exact(w as usize))
    {
        for (pixel, &p) in row[1..].iter_mut().zip(probs) {
            *pixel = u8::from(p > 0.3);
        }
    }
    let scale = V::new(iw as f32 / w as f32, ih as f32 / h as f32);
    let mut found = Vec::new();
    let mut stack = Vec::new();
    let mut boundary = Vec::new();
    for start in 0..binary.len() {
        if binary[start] != 1 {
            continue;
        }
        binary[start] = 2;
        stack.push(start);
        boundary.clear();
        let mut total = 0.;
        let mut count = 0usize;
        while let Some(i) = stack.pop() {
            let (x, y) = (i % stride - 1, i / stride - 1);
            total += map[y * w as usize + x];
            count += 1;
            if [i - 1, i + 1, i - stride, i + stride]
                .iter()
                .any(|&j| binary[j] == 0)
            {
                boundary.push(Point::new(x as i32, y as i32));
            }
            for j in [
                i - stride - 1,
                i - stride,
                i - stride + 1,
                i - 1,
                i + 1,
                i + stride - 1,
                i + stride,
                i + stride + 1,
            ] {
                if binary[j] == 1 {
                    binary[j] = 2;
                    stack.push(j);
                }
            }
        }
        // Score the connected foreground before unclip. An empty corner of a
        // long, rotated enclosing rectangle must not dilute the text score.
        if boundary.len() < 4 || total < 0.6 * count as f32 {
            continue;
        }
        let corners = min_area_rect(&boundary).map(|p| V::new(p.x as f32, p.y as f32));
        let [tl, tr, _, bl] = corners;
        let (across, down) = (tr - tl, bl - tl);
        let (width, height) = (across.norm(), down.norm());
        if width.min(height) < 3. {
            continue;
        }
        let (u, v) = (across / width, down / height);
        // DB unclip distance = area * ratio / perimeter on the minimum-area box.
        let pad = width * height * 1.5 / (2. * (width + height));
        let mut origin = (tl - (u + v) * pad).component_mul(&scale);
        let mut across = (across + u * (2. * pad)).component_mul(&scale);
        let mut down = (down + v * (2. * pad)).component_mul(&scale);
        let bbox = extent(
            &[
                origin,
                origin + across,
                origin + down,
                origin + across + down,
            ],
            iw as f32,
            ih as f32,
        );
        if down.norm() > across.norm() * 1.5 {
            origin += across;
            (across, down) = (down, -across);
        }
        found.push(Crop {
            origin,
            across,
            down,
            bbox,
        });
    }
    found
}

fn extent(points: &[V; 4], w: f32, h: f32) -> Rect {
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0f32, 0f32);
    for p in points {
        let (x, y) = (p.x.clamp(0., w), p.y.clamp(0., h));
        left = left.min(x);
        right = right.max(x);
        top = top.min(y);
        bottom = bottom.max(y);
    }
    Rect::new(left, top, right - left, bottom - top)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotated_and_border_components_are_unclipped_and_scored() {
        let (w, h) = (100, 80);
        let mut map = vec![0.; w * h];
        for y in 0..h {
            for x in 0..w {
                let diagonal = x as isize / 3 + 10;
                map[y * w + x] = if x < 45 && (diagonal..diagonal + 9).contains(&(y as isize)) {
                    0.96
                } else if (65..85).contains(&x) && (12..22).contains(&y) {
                    0.45
                } else {
                    0.
                };
            }
        }
        let crops = boxes(&map, w as u32, h as u32, 200, 160);
        assert_eq!(crops.len(), 1);
        let c = &crops[0];
        assert_eq!(c.bbox.x, 0.);
        assert!(c.bbox.width > 88. && c.across.y > 10.);
        assert!(c.across.norm() > c.down.norm());
    }
}
