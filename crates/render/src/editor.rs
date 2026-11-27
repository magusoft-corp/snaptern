use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
};

use image::{RgbaImage, imageops};
use snaptern_core::{Annotation, Document, ImageId, Point, Rect, Shape, Size};

use crate::{
    Bounds, Mapping, Patch, Scene, Viewport,
    vector::{self, Painter},
};

#[derive(Debug)]
pub(crate) struct EditorCache {
    source: Weak<RgbaImage>,
    offset: Point,
    canvas: Size,
    viewport: Viewport,
    base: RgbaImage,
    pub opaque: bool,
    composite: RgbaImage,
    annotations: Vec<Annotation>,
    images: BTreeMap<ImageId, Weak<RgbaImage>>,
}

impl EditorCache {
    pub fn matches(&self, doc: &Document, viewport: Viewport) -> bool {
        self.source.ptr_eq(&Arc::downgrade(&doc.base))
            && self.offset == doc.state.base_offset
            && self.canvas == doc.state.canvas
            && self.viewport == viewport
    }

    pub fn new(
        doc: &Document,
        viewport: Viewport,
        map: Mapping,
        scene: &Scene<'_>,
        painter: &mut Painter,
    ) -> Self {
        let mut base = RgbaImage::new(viewport.width, viewport.height);
        let opaque = scene.base(&mut base, map);
        let mut composite = base.clone();
        scene.draw(painter, &mut composite, map, scene.annotations.len());
        Self {
            source: Arc::downgrade(&doc.base),
            offset: doc.state.base_offset,
            canvas: doc.state.canvas,
            viewport,
            base,
            opaque,
            composite,
            annotations: visible(scene).cloned().collect(),
            images: doc
                .images
                .iter()
                .map(|(&id, image)| (id, Arc::downgrade(image)))
                .collect(),
        }
    }

    pub fn redraw(
        &mut self,
        doc: &Document,
        scene: &Scene<'_>,
        painter: &mut Painter,
        map: Mapping,
    ) {
        let images_changed = self.images.len() != doc.images.len()
            || doc.images.iter().any(|(id, image)| {
                self.images
                    .get(id)
                    .is_none_or(|old| !old.ptr_eq(&Arc::downgrade(image)))
            });
        if images_changed {
            self.composite.as_mut().copy_from_slice(self.base.as_raw());
            scene.draw(painter, &mut self.composite, map, scene.annotations.len());
            self.images = doc
                .images
                .iter()
                .map(|(&id, image)| (id, Arc::downgrade(image)))
                .collect();
            self.annotations = visible(scene).cloned().collect();
            return;
        }

        let current: Vec<_> = visible(scene).collect();
        let previous = &self.annotations;
        let prefix = previous
            .iter()
            .zip(&current)
            .take_while(|(a, b)| *a == **b)
            .count();
        if prefix == previous.len() && prefix == current.len() {
            return;
        }
        let suffix = previous[prefix..]
            .iter()
            .rev()
            .zip(current[prefix..].iter().rev())
            .take_while(|(a, b)| *a == **b)
            .count();
        let changed = previous[prefix..previous.len() - suffix]
            .iter()
            .chain(current[prefix..current.len() - suffix].iter().copied());
        let mut damage = changed
            .map(|a| vector::affected_bounds(a, scene.canvas))
            .reduce(|a, b| a.union(&b));
        if let Some(dirty) = &mut damage {
            for annotation in &current[current.len() - suffix..] {
                let margin = 2.0 / map.sx.min(map.sy);
                if let Some(input) = sampled_bounds(&annotation.shape, margin)
                    && dirty.intersect(&input).is_some()
                {
                    *dirty = dirty.union(&vector::affected_bounds(annotation, scene.canvas));
                }
            }
        }

        if let Some(bounds) = damage
            .and_then(|r| Bounds::of(map.rect(r).inflate(2.0)).intersect(Bounds::image(&self.base)))
        {
            self.repaint(bounds, scene, painter, map);
        }
        self.annotations = current.into_iter().cloned().collect();
    }

    fn repaint(&mut self, damage: Bounds, scene: &Scene<'_>, painter: &mut Painter, map: Mapping) {
        // Filters can need pixels beyond the repair rectangle. Keep a halo for
        // vector shadows, then copy only the affected center back to the cache.
        let halo_x = (map.sx * 20.0).ceil() as i32 + 4;
        let halo_y = (map.sy * 20.0).ceil() as i32 + 4;
        let frame = Bounds::image(&self.base);
        let area = damage
            .inflate(halo_x, halo_y)
            .intersect(frame)
            .unwrap_or(frame);
        if area == frame {
            self.composite.as_mut().copy_from_slice(self.base.as_raw());
            scene.draw(painter, &mut self.composite, map, scene.annotations.len());
        } else {
            let mut patch = Patch::copy(&self.base, area).image;
            scene.draw(
                painter,
                &mut patch,
                map.shifted(area.x, area.y),
                scene.annotations.len(),
            );
            let changed = imageops::crop_imm(
                &patch,
                (damage.x - area.x) as u32,
                (damage.y - area.y) as u32,
                damage.width(),
                damage.height(),
            );
            imageops::replace(
                &mut self.composite,
                &*changed,
                damage.x.into(),
                damage.y.into(),
            );
        }
    }

    pub fn pixels(&self) -> RgbaImage {
        self.composite.clone()
    }
}

fn visible<'a>(scene: &Scene<'a>) -> impl Iterator<Item = &'a Annotation> {
    let skip = scene.skip;
    scene.annotations.iter().filter(move |a| {
        a.is_visible_at(None)
            && Some(a.id) != skip
            && a.style.opacity > 0.0
            && a.style.opacity.is_finite()
    })
}

fn sampled_bounds(shape: &Shape, margin: f32) -> Option<Rect> {
    match *shape {
        Shape::Blur { rect, radius } => Some(rect.inflate(radius * 1.75 + margin)),
        Shape::Pixelate { rect, .. } => Some(rect.inflate(margin)),
        Shape::Magnifier {
            source,
            radius,
            zoom,
            ..
        } if zoom > 0.0 => {
            let support = radius / zoom + margin;
            Some(Rect::new(
                source.x - support,
                source.y - support,
                support * 2.0,
                support * 2.0,
            ))
        }
        _ => None,
    }
}
