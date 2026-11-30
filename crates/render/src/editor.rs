//! Incremental editor composition.
//!
//! The cache keeps three viewport-sized buffers:
//! * `base`: the scaled base image (premultiplied), rebuilt only on zoom or base changes
//!   (a whole-pixel pan shifts it and fills in the exposed edges);
//! * `composite`: base plus all visible annotations (premultiplied);
//! * `display`: `composite` with the transparency checkerboard and selection adornments.
//!
//! Each frame diffs the visible annotation list against the previous frame. Only the
//! damaged region (old and new bounds of what changed, grown by effects above it that
//! sample the damaged pixels) is recomposed, then copied into `display`.

use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
};

use image::RgbaImage;
use snaptern_core::{Annotation, Document, ImageId, Point, Rect, Shape, Size};

use crate::{
    Bounds, Mapping, Patch, Scene, Viewport, pixels,
    vector::{self, Painter},
};

#[derive(Debug)]
pub(crate) struct EditorCache {
    source: Weak<RgbaImage>,
    offset: Point,
    canvas: Size,
    viewport: Viewport,
    map: Mapping,
    base: RgbaImage,
    opaque: bool,
    composite: RgbaImage,
    display: RgbaImage,
    /// Selected annotation as drawn on `display`, with the device area it covers.
    selection: Option<(Annotation, Bounds)>,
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
        let mut display = composite.clone();
        if !opaque {
            pixels::checkerboard(&mut display);
        }
        Self {
            source: Arc::downgrade(&doc.base),
            offset: doc.state.base_offset,
            canvas: doc.state.canvas,
            viewport,
            map,
            base,
            opaque,
            composite,
            display,
            selection: None,
            annotations: visible(scene).cloned().collect(),
            images: image_refs(doc),
        }
    }

    /// Moves the cache to `viewport` when it is the cached one shifted by whole device
    /// pixels at the same scale (a pan): pixels still on screen are kept and only the
    /// newly exposed edges are composed. Returns false when the cache can't be reused.
    pub fn scroll(
        &mut self,
        doc: &Document,
        viewport: Viewport,
        map: Mapping,
        scene: &Scene<'_>,
        painter: &mut Painter,
    ) -> bool {
        let same_content = self.source.ptr_eq(&Arc::downgrade(&doc.base))
            && self.offset == doc.state.base_offset
            && self.canvas == doc.state.canvas;
        let old = Bounds::image(&self.base);
        let Some((dx, dy)) = self
            .map
            .translation(map, old.width(), old.height())
            .filter(|_| same_content)
        else {
            return false;
        };
        let frame = Bounds {
            x: 0,
            y: 0,
            right: viewport.width as i32,
            bottom: viewport.height as i32,
        };
        let moved = Bounds {
            x: old.x + dx,
            y: old.y + dy,
            right: old.right + dx,
            bottom: old.bottom + dy,
        };
        let Some(kept) = moved.intersect(frame) else {
            return false;
        };
        let exposed: Vec<Bounds> = [
            (0, 0, frame.right, kept.y),
            (0, kept.bottom, frame.right, frame.bottom),
            (0, kept.y, kept.x, kept.bottom),
            (kept.right, kept.y, frame.right, kept.bottom),
        ]
        .into_iter()
        .filter_map(|(x, y, right, bottom)| {
            Bounds {
                x,
                y,
                right,
                bottom,
            }
            .intersect(frame)
        })
        .collect();

        let mut base = RgbaImage::new(viewport.width, viewport.height);
        let mut composite = RgbaImage::new(viewport.width, viewport.height);
        pixels::blit(&mut base, &self.base, moved, kept);
        pixels::blit(&mut composite, &self.composite, moved, kept);
        for &strip in &exposed {
            let mut patch = RgbaImage::new(strip.width(), strip.height());
            self.opaque &= scene.base(&mut patch, map.shifted(strip.x, strip.y));
            pixels::blit(&mut base, &patch, strip, strip);
        }
        self.base = base;
        self.composite = composite;
        self.viewport = viewport;
        self.map = map;

        // Kept pixels next to an old edge were drawn without their outer neighbours
        // (shadows, antialiasing), and effects reading the exposed area change too.
        let halo_x = (map.sx * 20.0).ceil() as i32 + 4;
        let halo_y = (map.sy * 20.0).ceil() as i32 + 4;
        let margin = 2.0 / map.sx.min(map.sy);
        for strip in exposed {
            let strip = strip
                .inflate(halo_x, halo_y)
                .intersect(frame)
                .unwrap_or(frame);
            let mut damage = strip;
            let area = map.canvas_rect(Rect::new(
                strip.x as f32,
                strip.y as f32,
                strip.width() as f32,
                strip.height() as f32,
            ));
            for annotation in visible(scene) {
                if let Some(input) = sampled_bounds(&annotation.shape, margin)
                    && input.intersect(&area).is_some()
                    && let Some(effect) = Bounds::of(
                        map.rect(vector::affected_bounds(annotation, scene.canvas))
                            .inflate(2.0),
                    )
                    .intersect(frame)
                {
                    damage = damage.union(effect);
                }
            }
            self.repaint(damage, scene, painter);
        }

        self.display = self.composite.clone();
        if !self.opaque {
            pixels::checkerboard(&mut self.display);
        }
        self.selection = None;
        true
    }

    /// Brings the cached frame up to date and returns it.
    pub fn frame(
        &mut self,
        doc: &Document,
        scene: &Scene<'_>,
        painter: &mut Painter,
        selected: Option<&Annotation>,
    ) -> &RgbaImage {
        let frame = Bounds::image(&self.display);
        let damage = self.recompose(doc, scene, painter);
        let wanted = selected.and_then(|annotation| {
            Bounds::of(vector::selection_bounds(annotation, self.map))
                .intersect(frame)
                .map(|bounds| (annotation, bounds))
        });
        let same_selection = match (&self.selection, wanted) {
            (None, None) => true,
            (Some((old, old_bounds)), Some((new, new_bounds))) => {
                old == new && *old_bounds == new_bounds
            }
            _ => false,
        };
        if damage.is_none() && same_selection {
            return &self.display;
        }

        let regions = [damage, self.selection.as_ref().map(|s| s.1)];
        let regions = regions.into_iter().chain([wanted.map(|w| w.1)]).flatten();
        for region in regions {
            pixels::copy_region(&mut self.display, &self.composite, region);
            if !self.opaque {
                pixels::checkerboard_in(&mut self.display, region);
            }
        }
        if let Some((annotation, bounds)) = wanted {
            let mut patch = Patch::copy(&self.display, bounds).image;
            painter.begin(&patch, Mapping::IDENTITY, None);
            painter.selection(annotation, self.map.shifted(bounds.x, bounds.y));
            painter.finish(&mut patch);
            pixels::blit(&mut self.display, &patch, bounds, bounds);
        }
        self.selection = wanted.map(|(annotation, bounds)| (annotation.clone(), bounds));
        &self.display
    }

    fn recompose(
        &mut self,
        doc: &Document,
        scene: &Scene<'_>,
        painter: &mut Painter,
    ) -> Option<Bounds> {
        let frame = Bounds::image(&self.base);
        let images_changed = self.images.len() != doc.images.len()
            || doc.images.iter().any(|(id, image)| {
                self.images
                    .get(id)
                    .is_none_or(|old| !old.ptr_eq(&Arc::downgrade(image)))
            });
        if images_changed {
            self.composite.as_mut().copy_from_slice(self.base.as_raw());
            scene.draw(
                painter,
                &mut self.composite,
                self.map,
                scene.annotations.len(),
            );
            self.images = image_refs(doc);
            self.annotations = visible(scene).cloned().collect();
            return Some(frame);
        }

        let current: Vec<_> = visible(scene).collect();
        let previous = &self.annotations;
        let prefix = previous
            .iter()
            .zip(&current)
            .take_while(|(a, b)| *a == **b)
            .count();
        if prefix == previous.len() && prefix == current.len() {
            return None;
        }
        let suffix = previous[prefix..]
            .iter()
            .rev()
            .zip(current[prefix..].iter().rev())
            .take_while(|(a, b)| *a == **b)
            .count();
        let removed = &previous[prefix..previous.len() - suffix];
        let added = &current[prefix..current.len() - suffix];
        let mut damage = moved_spotlight(removed, added).or_else(|| {
            removed
                .iter()
                .chain(added.iter().copied())
                .map(|a| vector::affected_bounds(a, scene.canvas))
                .reduce(|a, b| a.union(&b))
        });
        // Effects above the change that read damaged pixels must be recomputed
        // over their whole output. Later effects see the grown region.
        if let Some(dirty) = &mut damage {
            let margin = 2.0 / self.map.sx.min(self.map.sy);
            for annotation in &current[current.len() - suffix..] {
                if let Some(input) = sampled_bounds(&annotation.shape, margin)
                    && dirty.intersect(&input).is_some()
                {
                    *dirty = dirty.union(&vector::affected_bounds(annotation, scene.canvas));
                }
            }
        }

        let damage =
            damage.and_then(|r| Bounds::of(self.map.rect(r).inflate(2.0)).intersect(frame));
        if let Some(bounds) = damage {
            self.repaint(bounds, scene, painter);
        }
        self.annotations = current.into_iter().cloned().collect();
        damage
    }

    fn repaint(&mut self, damage: Bounds, scene: &Scene<'_>, painter: &mut Painter) {
        let map = self.map;
        // Recompose a slightly larger patch so filters and antialiasing at the
        // repair edge see the same neighbourhood as a full redraw, then copy
        // back only the damaged centre.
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
            pixels::blit(&mut self.composite, &patch, area, damage);
        }
    }
}

/// Canvas area that changes when the only difference is one spotlight's cutout: around
/// the old and the new cutout the dimming stays as it was.
fn moved_spotlight(removed: &[Annotation], added: &[&Annotation]) -> Option<Rect> {
    let ([old], [new]) = (removed, added) else {
        return None;
    };
    let (Shape::Spotlight { rect: from, .. }, Shape::Spotlight { rect: to, .. }) =
        (&old.shape, &new.shape)
    else {
        return None;
    };
    let sized = |rect: &Rect| rect.width >= 0.0 && rect.height >= 0.0;
    let mut moved = old.clone();
    if let Shape::Spotlight { rect, .. } = &mut moved.shape {
        *rect = *to;
    }
    (sized(from) && sized(to) && moved == **new).then(|| from.union(to))
}

fn image_refs(doc: &Document) -> BTreeMap<ImageId, Weak<RgbaImage>> {
    doc.images
        .iter()
        .map(|(&id, image)| (id, Arc::downgrade(image)))
        .collect()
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

/// Canvas area an effect reads from, if it reads neighbouring pixels.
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
