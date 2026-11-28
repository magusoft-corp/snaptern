//! Backdrop section of the image editor: the shared `BackdropPanel` in the inspector and the
//! canvas preview drawn by `snaptern_render::backdrop_layer`, so preview equals export.
//!
//! The preview is two images around the canvas render: the backdrop layer under it, and a
//! "cap" over the card (corners, inset ring, border) whose alpha is the inverse of the
//! content mask. Canvas × mask + layer × (1 − mask) is exactly what export composites, while
//! annotation drags only redraw the canvas image.

use super::EditorWin;
use super::view::View;
use crate::backdrop_ui::{self, PictureSource};
use crate::{BackdropTile, EdBackdropView, EdRect};
use image::RgbaImage;
use slint::{ComponentHandle, ModelRc, Timer, VecModel};
use snaptern_core::{Backdrop, Background, Color, ImageId, Rect};
use snaptern_render::{Images, backdrop_layer, frame_content};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// Largest preview layer side in physical px (zoomed-in views get a softer backdrop).
const MAX_LAYER_SIDE: f32 = 4096.0;
/// Full-resolution refresh after the last slider movement.
const REFINE_AFTER: Duration = Duration::from_millis(180);

#[derive(Default)]
pub(super) struct State {
    preview: RefCell<Option<Preview>>,
    /// Edge colour of the visible base image, keyed by (base generation, frame).
    edge: Cell<Option<(u64, [i32; 4], Color)>>,
    /// Render at half resolution while a slider is being dragged.
    draft: Cell<bool>,
    refine: Timer,
    /// Background whose tiles were last sent to the panel.
    tiles_for: RefCell<Option<Background>>,
    /// Image tab contents: desktop wallpaper and folder pictures with their thumbnails.
    pictures: RefCell<Vec<(PictureSource, Arc<RgbaImage>)>>,
    pictures_loading: Cell<bool>,
    pictures_loaded: Cell<bool>,
    /// Picture files already added to the document, so re-picking reuses the image.
    picked: RefCell<Vec<(PathBuf, ImageId)>>,
}

#[derive(PartialEq)]
struct PreviewKey {
    backdrop: Backdrop,
    size: (u32, u32),
    frame: [i32; 4],
    images: Vec<(ImageId, usize)>,
}

struct Preview {
    key: PreviewKey,
    layer: slint::Image,
    cap: slint::Image,
    /// Cap position in layer px.
    cap_bounds: [u32; 4],
}

fn images_key(images: &Images, bg: &Background) -> Vec<(ImageId, usize)> {
    match bg {
        Background::Image { image } => images
            .get(image)
            .map(|i| vec![(*image, Arc::as_ptr(i) as usize)])
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn er(r: Rect) -> EdRect {
    EdRect {
        x: r.x,
        y: r.y,
        w: r.width,
        h: r.height,
    }
}

/// Average colour of the 1 px ring of `rect` in `image` (the export inset default).
fn ring_color(image: &RgbaImage, rect: [i32; 4]) -> Color {
    let [x0, y0, x1, y1] = rect;
    let (w, h) = (image.width() as i32, image.height() as i32);
    let (x0, y0, x1, y1) = (
        x0.clamp(0, w),
        y0.clamp(0, h),
        x1.clamp(0, w),
        y1.clamp(0, h),
    );
    if x1 <= x0 || y1 <= y0 {
        return Color::WHITE;
    }
    let mut sum = [0u64; 4];
    let mut add = |x: i32, y: i32| {
        let p = image.get_pixel(x as u32, y as u32).0;
        let a = u64::from(p[3]);
        for c in 0..3 {
            sum[c] += u64::from(p[c]) * a;
        }
        sum[3] += a;
    };
    for x in x0..x1 {
        add(x, y0);
        if y1 - 1 > y0 {
            add(x, y1 - 1);
        }
    }
    for y in y0 + 1..y1 - 1 {
        add(x0, y);
        if x1 - 1 > x0 {
            add(x1 - 1, y);
        }
    }
    if sum[3] == 0 {
        return Color::WHITE;
    }
    let c = |i: usize| ((sum[i] + sum[3] / 2) / sum[3]).min(255) as u8;
    Color::rgba(c(0), c(1), c(2), 255)
}

impl EditorWin {
    pub(super) fn backdrop_install(self: &Rc<Self>) {
        let w = &self.window;
        let weak = || Rc::downgrade(self);
        w.on_backdrop_pick({
            let weak = weak();
            move |tab, index| {
                if let Some(this) = weak.upgrade() {
                    this.backdrop_pick(tab, index.max(0) as usize);
                }
            }
        });
        w.on_backdrop_pick_color({
            let weak = weak();
            move |c| {
                if let Some(this) = weak.upgrade() {
                    let color = backdrop_ui::color_from_slint(c);
                    this.backdrop_change(|b| backdrop_ui::pick_color(b, color));
                }
            }
        });
        w.on_backdrop_make_default({
            let weak = weak();
            move || {
                if let Some(this) = weak.upgrade() {
                    this.backdrop_make_default();
                }
            }
        });
        w.on_backdrop_shuffle({
            let weak = weak();
            move || {
                if let Some(this) = weak.upgrade() {
                    this.backdrop_change(backdrop_ui::shuffle);
                }
            }
        });
        w.on_backdrop_choose_image({
            let weak = weak();
            move || {
                if let Some(this) = weak.upgrade() {
                    this.backdrop_choose_image();
                }
            }
        });
        w.on_backdrop_desktop({
            let weak = weak();
            move || {
                if let Some(this) = weak.upgrade() {
                    match crate::desktop_wallpaper::current() {
                        Some(path) => this.backdrop_use_picture(path),
                        None => this.toast("Couldn't find the desktop wallpaper"),
                    }
                }
            }
        });
    }

    /// `BackdropPanel::edit`; slider keys merge into one undo step per drag.
    pub(super) fn backdrop_edit(self: &Rc<Self>, key: &str, v: f32) {
        if key == "tab" {
            if v as i32 == 3 {
                self.backdrop_load_pictures();
            }
            return;
        }
        let changed = {
            let mut ed = self.ed.borrow_mut();
            let mut changed = false;
            ed.mutate_coalesced(&format!("backdrop-{key}"), |doc| {
                changed = backdrop_ui::apply(&mut doc.state.backdrop, key, v, None);
            });
            changed
        };
        if !changed {
            return;
        }
        if matches!(
            key,
            "padding" | "radius" | "inset" | "shadow" | "shadow-blur" | "shadow-distance" | "blur"
        ) {
            self.backdrop.draft.set(true);
            let weak = Rc::downgrade(self);
            self.backdrop
                .refine
                .start(slint::TimerMode::SingleShot, REFINE_AFTER, move || {
                    if let Some(this) = weak.upgrade() {
                        this.backdrop.draft.set(false);
                        this.schedule();
                    }
                });
        }
        self.schedule();
    }

    /// "Use for New Screenshots": new captures open with this backdrop.
    fn backdrop_make_default(self: &Rc<Self>) {
        let backdrop = self.ed.borrow().doc.state.backdrop.clone();
        if matches!(backdrop.background, snaptern_core::Background::Image { .. }) {
            self.toast(
                "A picture background can't be the default yet; pick a wallpaper or gradient",
            );
            return;
        }
        self.app.settings.borrow_mut().capture_backdrop = Some(backdrop);
        self.app.save_settings();
        self.toast("New screenshots will open with this backdrop");
    }

    fn backdrop_change(self: &Rc<Self>, f: impl FnOnce(&mut Backdrop) -> bool) {
        self.ed
            .borrow_mut()
            .mutate(|doc| f(&mut doc.state.backdrop));
        self.schedule();
    }

    fn backdrop_pick(self: &Rc<Self>, tab: i32, index: usize) {
        if tab != 3 {
            self.backdrop_change(|b| backdrop_ui::pick(b, tab, index));
            return;
        }
        // Image tab: the current picture (if any) comes first, then the sources.
        let current = matches!(
            self.ed.borrow().doc.state.backdrop.background,
            Background::Image { .. }
        );
        let index = if current {
            match index.checked_sub(1) {
                Some(i) => i,
                None => return,
            }
        } else {
            index
        };
        let path = self
            .backdrop
            .pictures
            .borrow()
            .get(index)
            .map(|(s, _)| s.path.clone());
        if let Some(path) = path {
            self.backdrop_use_picture(path);
        }
    }

    fn backdrop_choose_image(self: &Rc<Self>) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Choose Backdrop Picture")
            .add_filter(
                "Images",
                &["png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff"],
            )
            .pick_file()
        else {
            return;
        };
        let path = backdrop_ui::import_picture(&path);
        self.backdrop.pictures_loaded.set(false);
        self.backdrop_use_picture(path);
    }

    /// Decodes `path` off the UI thread and makes it the backdrop picture.
    fn backdrop_use_picture(self: &Rc<Self>, path: PathBuf) {
        let reuse = self
            .backdrop
            .picked
            .borrow()
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, id)| *id)
            .filter(|id| self.ed.borrow().doc.images.contains_key(id));
        if let Some(id) = reuse {
            self.backdrop_set_picture(&path, id, None);
            return;
        }
        let id = self.id;
        std::thread::spawn(move || {
            let picture = backdrop_ui::load_picture(&path);
            let _ = slint::invoke_from_event_loop(move || {
                let Some(this) = EditorWin::find(id) else {
                    return;
                };
                match picture {
                    Some(picture) => {
                        let image_id = this
                            .ed
                            .borrow()
                            .doc
                            .images
                            .keys()
                            .next_back()
                            .copied()
                            .unwrap_or(0)
                            + 1;
                        this.backdrop_set_picture(&path, image_id, Some(picture));
                    }
                    None => this.toast("Couldn't open that picture"),
                }
            });
        });
    }

    fn backdrop_set_picture(
        self: &Rc<Self>,
        path: &Path,
        image_id: ImageId,
        picture: Option<RgbaImage>,
    ) {
        {
            let mut ed = self.ed.borrow_mut();
            if let Some(picture) = picture {
                ed.doc.images.insert(image_id, Arc::new(picture));
            }
            ed.mutate(|doc| {
                let b = &mut doc.state.backdrop;
                b.enabled = true;
                b.background = Background::Image { image: image_id };
            });
        }
        let mut picked = self.backdrop.picked.borrow_mut();
        picked.retain(|(p, _)| p != path);
        picked.push((path.to_path_buf(), image_id));
        drop(picked);
        self.backdrop.pictures_loaded.set(false);
        self.backdrop_load_pictures();
        self.schedule();
    }

    /// Lists the Image tab's pictures and renders their thumbnails on a worker thread.
    fn backdrop_load_pictures(self: &Rc<Self>) {
        if self.backdrop.pictures_loaded.get() || self.backdrop.pictures_loading.replace(true) {
            return;
        }
        let id = self.id;
        std::thread::spawn(move || {
            let pictures = picture_list();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(this) = EditorWin::find(id) {
                    this.backdrop.pictures_loading.set(false);
                    this.backdrop.pictures_loaded.set(true);
                    *this.backdrop.pictures.borrow_mut() = pictures;
                    this.backdrop_sync_images();
                }
            });
        });
    }

    /// Fixed Image tab contents for `--screenshots`.
    pub(super) fn backdrop_demo_pictures(&self, pictures: Vec<(PictureSource, Arc<RgbaImage>)>) {
        *self.backdrop.pictures.borrow_mut() = pictures;
        self.backdrop.pictures_loaded.set(true);
        self.backdrop_sync_images();
    }

    fn backdrop_sync_images(&self) {
        let ed = self.ed.borrow();
        let mut tiles: Vec<BackdropTile> = Vec::new();
        if let Background::Image { image } = &ed.doc.state.backdrop.background
            && let Some(picture) = ed.doc.images.get(image)
        {
            tiles.push(backdrop_ui::picture_tile(
                &backdrop_ui::picture_thumbnail(picture),
                "Current",
                true,
            ));
        }
        for (source, thumb) in self.backdrop.pictures.borrow().iter() {
            tiles.push(backdrop_ui::picture_tile(thumb, &source.label, false));
        }
        self.window
            .set_backdrop_images(ModelRc::new(VecModel::from(tiles)));
    }

    /// Inspector panel values; tiles only when the selected background changed.
    pub(super) fn backdrop_sync_panel(&self) {
        let ed = self.ed.borrow();
        let bd = &ed.doc.state.backdrop;
        let w = &self.window;
        w.set_backdrop_model(backdrop_ui::model(bd, None));
        let stale = self.backdrop.tiles_for.borrow().as_ref() != Some(&bd.background);
        if stale {
            *self.backdrop.tiles_for.borrow_mut() = Some(bd.background.clone());
            let tiles = backdrop_ui::tiles(&bd.background);
            w.set_backdrop_wallpapers(ModelRc::new(VecModel::from(tiles.wallpapers)));
            w.set_backdrop_gradients(ModelRc::new(VecModel::from(tiles.gradients)));
            w.set_backdrop_mesh_colors(ModelRc::new(VecModel::from(backdrop_ui::mesh_colors(bd))));
            let is_image = matches!(bd.background, Background::Image { .. });
            drop(ed);
            if is_image || self.backdrop.pictures_loaded.get() {
                self.backdrop_sync_images();
            }
        }
    }

    /// Canvas preview around `frame` (screen rect of the shown frame).
    pub(super) fn backdrop_sync_preview(&self, view: &View, frame: Rect, cropping: bool) {
        let ed = self.ed.borrow();
        let bd = &ed.doc.state.backdrop;
        let w = &self.window;
        if !bd.enabled || cropping || frame.is_empty() {
            w.set_backdrop_view(EdBackdropView {
                enabled: false,
                ..EdBackdropView::default()
            });
            return;
        }
        let (fw, fh) = view.display_size();
        let (iw, ih) = (fw.round().max(1.0) as u32, fh.round().max(1.0) as u32);
        let layout = backdrop_ui::layout(bd, iw, ih);
        let z = view.zoom;
        let outer = Rect::new(
            frame.x - layout.content.x * z,
            frame.y - layout.content.y * z,
            layout.canvas.width as f32 * z,
            layout.canvas.height as f32 * z,
        );

        let scale = w.window().scale_factor();
        let mut r = z * scale;
        let side = layout.canvas.width.max(layout.canvas.height) as f32;
        if side * r > MAX_LAYER_SIDE {
            r = MAX_LAYER_SIDE / side;
        }
        if self.backdrop.draft.get() {
            r *= 0.5;
        }
        let size = (
            ((layout.canvas.width as f32 * r).round() as u32).max(1),
            ((layout.canvas.height as f32 * r).round() as u32).max(1),
        );
        let sx = size.0 as f32 / layout.canvas.width as f32;
        let sy = size.1 as f32 / layout.canvas.height as f32;
        let to_layer = |q: Rect| Rect::new(q.x * sx, q.y * sy, q.width * sx, q.height * sy);
        let card = to_layer(layout.frame);
        let content = to_layer(layout.content);

        let mut scaled = backdrop_ui::scaled(bd, sx, (fw, fh));
        if bd.inset > 0.0 && bd.inset_color.is_none() {
            let visible = ed.frame();
            let rect = [
                visible.x.floor() as i32,
                visible.y.floor() as i32,
                visible.right().ceil() as i32,
                visible.bottom().ceil() as i32,
            ];
            let generation = ed.base_generation;
            let color = match self.backdrop.edge.get() {
                Some((g, r, c)) if g == generation && r == rect => c,
                _ => {
                    let c = ring_color(&ed.doc.base, rect);
                    self.backdrop.edge.set(Some((generation, rect, c)));
                    c
                }
            };
            scaled.inset_color = Some(color);
        }
        let key = PreviewKey {
            backdrop: scaled,
            size,
            frame: [
                card.x.round() as i32,
                card.y.round() as i32,
                (card.width * 4.0).round() as i32,
                (card.height * 4.0).round() as i32,
            ],
            images: images_key(&ed.doc.images, &bd.background),
        };
        let mut preview = self.backdrop.preview.borrow_mut();
        if preview.as_ref().is_none_or(|p| p.key != key) {
            *preview = None;
            *preview = Some(render_preview(key, card, content, &ed.doc.images));
        }
        let p = preview.as_ref().expect("preview rendered");
        let [cx, cy, cw, ch] = p.cap_bounds;
        let cap_rect = Rect::new(
            outer.x + cx as f32 / sx * z,
            outer.y + cy as f32 / sy * z,
            cw as f32 / sx * z,
            ch as f32 / sy * z,
        );
        w.set_backdrop_view(EdBackdropView {
            enabled: true,
            rect: er(outer),
            image: p.layer.clone(),
            cap: p.cap.clone(),
            cap_rect: er(cap_rect),
        });
    }

    /// Fit padding: backdrop padding plus inset (canvas units).
    pub(super) fn backdrop_fit_padding(&self) -> f32 {
        let ed = self.ed.borrow();
        let bd = &ed.doc.state.backdrop;
        if bd.enabled && ed.tool != super::Tool::Crop {
            bd.padding.max(0.0) + bd.inset.max(0.0).ceil()
        } else {
            0.0
        }
    }
}

fn render_preview(key: PreviewKey, card: Rect, content: Rect, images: &Images) -> Preview {
    let (w, h) = key.size;
    let layer = backdrop_layer(&key.backdrop, w, h, card, images);
    // Cap: layer pixels over the card with alpha = 1 − content mask.
    let x0 = (card.x.floor().max(0.0) as u32).min(w);
    let y0 = (card.y.floor().max(0.0) as u32).min(h);
    let x1 = (card.right().ceil().max(0.0) as u32).clamp(x0, w);
    let y1 = (card.bottom().ceil().max(0.0) as u32).clamp(y0, h);
    let (cw, ch) = (x1 - x0, y1 - y0);
    let mut mask = RgbaImage::new(cw, ch);
    let shift = |r: Rect| Rect::new(r.x - x0 as f32, r.y - y0 as f32, r.width, r.height);
    frame_content(
        &mut mask,
        &key.backdrop,
        shift(card),
        shift(content),
        &RgbaImage::from_pixel(1, 1, image::Rgba([255; 4])),
    );
    let mut cap = image::imageops::crop_imm(&layer, x0, y0, cw, ch).to_image();
    for (pixel, m) in cap.pixels_mut().zip(mask.pixels()) {
        pixel[3] = 255 - m[3];
    }
    Preview {
        key,
        layer: crate::imaging::to_slint(&layer),
        cap: crate::imaging::to_slint(&cap),
        cap_bounds: [x0, y0, cw, ch],
    }
}

/// Desktop wallpaper first, then the backdrops folder, each with a thumbnail.
fn picture_list() -> Vec<(PictureSource, Arc<RgbaImage>)> {
    let mut sources = Vec::new();
    if let Some(path) = crate::desktop_wallpaper::current() {
        sources.push(PictureSource {
            path,
            label: "Desktop".into(),
        });
    }
    sources.extend(backdrop_ui::picture_sources());
    sources
        .into_iter()
        .filter_map(|s| {
            let thumb = backdrop_ui::picture_file_thumbnail(&s.path)?;
            Some((s, thumb))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use snaptern_core::{Border, CornerStyle, Document};

    /// Composes the preview the way the canvas shows it at 100 % (layer, canvas, cap).
    fn preview_at_100(doc: &Document) -> RgbaImage {
        let bd = &doc.state.backdrop;
        let mut plain = doc.clone();
        plain.state.backdrop.enabled = false;
        let canvas = snaptern_render::export(&plain);
        let (w, h) = canvas.dimensions();
        let layout = backdrop_ui::layout(bd, w, h);
        let mut scaled = backdrop_ui::scaled(bd, 1.0, (w as f32, h as f32));
        if bd.inset > 0.0 && bd.inset_color.is_none() {
            scaled.inset_color = Some(ring_color(&doc.base, [0, 0, w as i32, h as i32]));
        }
        let key = PreviewKey {
            backdrop: scaled.clone(),
            size: (layout.canvas.width, layout.canvas.height),
            frame: [0; 4],
            images: Vec::new(),
        };
        let layer = backdrop_layer(&scaled, key.size.0, key.size.1, layout.frame, &doc.images);
        let p = render_preview(key, layout.frame, layout.content, &doc.images);
        let mut out = layer;
        image::imageops::overlay(
            &mut out,
            &canvas,
            i64::from(layout.content.x as i32),
            i64::from(layout.content.y as i32),
        );
        let [cx, cy, cw, ch] = p.cap_bounds;
        let cap = p.cap.to_rgba8().expect("rgba cap");
        let cap = RgbaImage::from_raw(cw, ch, cap.as_bytes().to_vec()).expect("cap size");
        image::imageops::overlay(&mut out, &cap, i64::from(cx), i64::from(cy));
        out
    }

    #[test]
    fn preview_matches_export() {
        let base = RgbaImage::from_fn(300, 180, |x, y| {
            image::Rgba([(x % 256) as u8, (y * 255 / 180) as u8, 140, 255])
        });
        for (background, inset, style) in [
            (
                Background::Wallpaper {
                    name: "silk".into(),
                },
                0.0,
                CornerStyle::Round,
            ),
            (
                Background::Wallpaper {
                    name: "canyon".into(),
                },
                12.0,
                CornerStyle::Continuous,
            ),
        ] {
            let mut doc = Document::new(base.clone());
            doc.state.backdrop = Backdrop {
                enabled: true,
                background,
                padding: 40.0,
                corner_radius: 20.0,
                inset,
                corner_style: style,
                border: Some(Border {
                    width: 2.0,
                    color: Color::rgba(255, 255, 255, 200),
                }),
                ..Backdrop::default()
            };
            let export = snaptern_render::export(&doc);
            let preview = preview_at_100(&doc);
            assert_eq!(export.dimensions(), preview.dimensions());
            let worst = export
                .pixels()
                .zip(preview.pixels())
                .flat_map(|(a, b)| (0..4).map(move |i| a[i].abs_diff(b[i])))
                .max()
                .unwrap();
            assert!(worst <= 1, "preview differs from export by {worst}");
        }
    }
}
