//! Mapping between `snaptern_core::Backdrop` and the shared `BackdropPanel`
//! (`ui/backdrop-panel.slint`), used by the image editor and the video inspector.
//!
//! Also owns the panel's thumbnail cache, the picture sources of the Image tab
//! (`<data_dir>/backdrops` and the desktop wallpaper) and the view-scale copy of a backdrop
//! that previews draw with `snaptern_render::backdrop_layer`.

use crate::{BackdropModel, BackdropTile};
use image::RgbaImage;
use slint::{Rgba8Pixel, SharedPixelBuffer};
use snaptern_core::{Backdrop, BackdropLayout, Background, Color, Rect, ShadowStyle, Size};
use snaptern_render::{Images, background_thumbnail, wallpaper_names};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// Aspect ratios offered by the panel, index-aligned with its ComboBox (0 = Auto/None).
pub const ASPECTS: [Option<f32>; 8] = [
    None,
    Some(16.0 / 9.0),
    Some(9.0 / 16.0),
    Some(1.0),
    Some(4.0 / 3.0),
    Some(3.0 / 4.0),
    Some(4.0 / 5.0),
    Some(3.0 / 2.0),
];

/// Thumbnail size in physical pixels (tiles are about 54 × 40 logical px; rendered at 2x).
const THUMB: (u32, u32) = (112, 80);
/// Largest side kept for a backdrop picture; bigger files are downscaled when loaded.
const MAX_PICTURE_SIDE: u32 = 3840;

/// Derived shadow (no `shadow_style`) expressed explicitly, as the renderer computes it.
const DERIVED_OPACITY: f32 = 0.68;

thread_local! {
    static THUMBS: RefCell<HashMap<String, slint::Image>> = RefCell::new(HashMap::new());
}

/// Thumbnails for the panel's tabs.
#[derive(Default)]
pub struct Tiles {
    pub wallpapers: Vec<BackdropTile>,
    pub gradients: Vec<BackdropTile>,
}

/// Backgrounds of the Gradient tab: the classic two-colour presets, then mesh gradients.
pub fn gradient_backgrounds() -> Vec<Background> {
    let hex = |v: &str| Color::from_hex(v).unwrap_or(Color::WHITE);
    let mesh = |colors: &[&str], seed| Background::Mesh {
        colors: colors.iter().map(|c| hex(c)).collect(),
        seed,
    };
    let mut list: Vec<Background> = Background::presets()
        .into_iter()
        .filter(|b| matches!(b, Background::Gradient { .. }))
        .collect();
    list.extend([
        mesh(&["#FF9A8B", "#FF6A88", "#FF99AC", "#FCD5A5"], 3),
        mesh(&["#43CBFF", "#9708CC", "#5B8CFF", "#7DE2FC"], 8),
        mesh(&["#A1FFCE", "#43E97B", "#38F9D7", "#2BC0E4"], 5),
        mesh(&["#0F0C29", "#302B63", "#6A3093", "#24243E"], 12),
    ]);
    list
}

/// Panel values for `backdrop`. With `short_side` (video), padding is shown as a percentage
/// of the shorter side of the (cropped) source; without it, in pixels.
pub fn model(backdrop: &Backdrop, short_side: Option<f32>) -> BackdropModel {
    let short = short_side.filter(|s| *s > 0.0);
    let style = backdrop.shadow_style.unwrap_or_default();
    BackdropModel {
        enabled: backdrop.enabled,
        tab: tab_of(&backdrop.background),
        padding: match short {
            Some(s) => backdrop.padding / s * 100.0,
            None => backdrop.padding,
        },
        radius: backdrop.corner_radius,
        inset: backdrop.inset,
        shadow: match backdrop.shadow_style {
            Some(s) => (s.opacity / DERIVED_OPACITY).clamp(0.0, 1.0),
            None => backdrop.shadow.clamp(0.0, 1.0),
        },
        shadow_blur: style.blur,
        shadow_distance: style.distance,
        blur: backdrop.background_blur,
        aspect: aspect_index(backdrop.aspect),
        can_blur: matches!(
            backdrop.background,
            Background::Image { .. } | Background::Wallpaper { .. } | Background::Mesh { .. }
        ),
        padding_percent: short.is_some(),
        color: match backdrop.background {
            Background::Solid { color } => slint_color(color),
            _ => slint::Color::from_argb_u8(0, 0, 0, 0),
        },
    }
}

fn tab_of(background: &Background) -> i32 {
    match background {
        Background::Wallpaper { .. } => 0,
        Background::Gradient { .. } | Background::Mesh { .. } => 1,
        Background::Solid { .. } => 2,
        Background::Image { .. } => 3,
    }
}

fn aspect_index(aspect: Option<f32>) -> i32 {
    let Some(aspect) = aspect else { return 0 };
    ASPECTS
        .iter()
        .position(|a| a.is_some_and(|a| (a - aspect).abs() < 0.01))
        .unwrap_or(0) as i32
}

/// Colours of a mesh background (for the panel's chips), empty for other kinds.
pub fn mesh_colors(backdrop: &Backdrop) -> Vec<slint::Color> {
    match &backdrop.background {
        Background::Mesh { colors, .. } => colors.iter().copied().map(slint_color).collect(),
        _ => Vec::new(),
    }
}

fn slint_color(c: Color) -> slint::Color {
    slint::Color::from_argb_u8(c.a, c.r, c.g, c.b)
}

/// Wallpaper and gradient tiles (rendered once by `background_thumbnail` at 2x and cached),
/// with `selected` marked.
pub fn tiles(selected: &Background) -> Tiles {
    let wallpapers = wallpaper_names()
        .iter()
        .map(|name| {
            let bg = Background::Wallpaper {
                name: (*name).to_string(),
            };
            tile(&bg, title_case(name), selected)
        })
        .collect();
    let gradients = gradient_backgrounds()
        .iter()
        .enumerate()
        .map(|(i, bg)| {
            let label = match bg {
                Background::Mesh { .. } => format!("Mesh {}", i + 1),
                _ => format!("Gradient {}", i + 1),
            };
            // A reshuffled mesh still belongs to its preset tile.
            let selected = match (bg, selected) {
                (Background::Mesh { colors: a, .. }, Background::Mesh { colors: b, .. }) => a == b,
                _ => bg == selected,
            };
            BackdropTile {
                image: thumbnail(bg),
                label: label.into(),
                selected,
            }
        })
        .collect();
    Tiles {
        wallpapers,
        gradients,
    }
}

fn tile(bg: &Background, label: String, selected: &Background) -> BackdropTile {
    BackdropTile {
        image: thumbnail(bg),
        label: label.into(),
        selected: bg == selected,
    }
}

fn title_case(name: &str) -> String {
    let mut chars = name.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn thumbnail(bg: &Background) -> slint::Image {
    let key = format!("{bg:?}");
    THUMBS.with(|cache| {
        cache
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                to_slint(&background_thumbnail(bg, THUMB.0, THUMB.1, &Images::new()))
            })
            .clone()
    })
}

fn to_slint(image: &RgbaImage) -> slint::Image {
    slint::Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        image.as_raw(),
        image.width(),
        image.height(),
    ))
}

/// Applies one `BackdropPanel::edit(key, value)` (keys as documented in the panel); returns
/// whether `backdrop` changed. `short_side` as in [`model`].
pub fn apply(backdrop: &mut Backdrop, key: &str, value: f32, short_side: Option<f32>) -> bool {
    if !value.is_finite() {
        return false;
    }
    let before = backdrop.clone();
    let px = |v: f32| v.max(0.0).round();
    match key {
        "enabled" => backdrop.enabled = value > 0.5,
        "padding" => {
            backdrop.padding = match short_side.filter(|s| *s > 0.0) {
                Some(s) => (value.clamp(0.0, 100.0) / 100.0 * s).round(),
                None => px(value),
            }
        }
        "radius" => backdrop.corner_radius = px(value),
        "inset" => backdrop.inset = px(value),
        "shadow" => {
            let v = value.clamp(0.0, 1.0);
            match &mut backdrop.shadow_style {
                Some(style) => style.opacity = v * DERIVED_OPACITY,
                None => backdrop.shadow = v,
            }
        }
        "shadow-blur" => explicit_shadow(backdrop).blur = value.max(0.0),
        "shadow-distance" => explicit_shadow(backdrop).distance = value.max(0.0),
        "blur" => backdrop.background_blur = value.max(0.0),
        "aspect" => {
            backdrop.aspect = ASPECTS
                .get(value.round().max(0.0) as usize)
                .copied()
                .flatten()
        }
        // "tab" only changes what the panel shows.
        _ => {}
    }
    *backdrop != before
}

/// The explicit shadow, created from the strength slider on first use.
fn explicit_shadow(backdrop: &mut Backdrop) -> &mut ShadowStyle {
    let strength = backdrop.shadow.clamp(0.0, 1.0);
    backdrop.shadow_style.get_or_insert_with(|| ShadowStyle {
        opacity: strength * DERIVED_OPACITY,
        ..ShadowStyle::default()
    })
}

/// `BackdropPanel::pick(tab, index)` for the Wallpaper (0) and Gradient (1) tabs; the Image tab
/// is handled by the caller, which owns the image store. Returns whether `backdrop` changed.
pub fn pick(backdrop: &mut Backdrop, tab: i32, index: usize) -> bool {
    let background = match tab {
        0 => wallpaper_names()
            .get(index)
            .map(|name| Background::Wallpaper {
                name: (*name).to_string(),
            }),
        1 => gradient_backgrounds().into_iter().nth(index),
        _ => None,
    };
    match background {
        Some(bg) if bg != backdrop.background => {
            backdrop.background = bg;
            backdrop.enabled = true;
            true
        }
        _ => false,
    }
}

/// `BackdropPanel::pick-color`: a solid background of `color`.
pub fn pick_color(backdrop: &mut Backdrop, color: Color) -> bool {
    let bg = Background::Solid {
        color: color.with_alpha(255),
    };
    if backdrop.background == bg {
        return false;
    }
    backdrop.background = bg;
    true
}

/// `BackdropPanel::shuffle`: a new seed for a `Background::Mesh`; no-op for other kinds.
pub fn shuffle(backdrop: &mut Backdrop) -> bool {
    match &mut backdrop.background {
        Background::Mesh { seed, .. } => {
            *seed = seed.wrapping_mul(0x9e37_79b9).wrapping_add(0x7f4a_7c15) >> 1;
            true
        }
        _ => false,
    }
}

/// Converts a Slint colour from the panel.
pub fn color_from_slint(c: slint::Color) -> Color {
    Color::rgba(c.red(), c.green(), c.blue(), c.alpha())
}

// ----- geometry ---------------------------------------------------------------------------

/// Backdrop layout for an image of `width × height` (same contract as `Backdrop::layout`).
// TODO(lead): call `Backdrop::layout` once WP1 replaces its stub; this mirrors it.
pub fn layout(backdrop: &Backdrop, width: u32, height: u32) -> BackdropLayout {
    let full = Rect::new(0.0, 0.0, width as f32, height as f32);
    if !backdrop.enabled {
        return BackdropLayout {
            canvas: Size::new(width, height),
            frame: full,
            content: full,
        };
    }
    let inset = backdrop.inset.max(0.0).ceil() as u32;
    let fw = width.saturating_add(inset.saturating_mul(2));
    let fh = height.saturating_add(inset.saturating_mul(2));
    let padding = backdrop.padding.max(0.0).ceil() as u32;
    let (mut cw, mut ch) = (
        fw.saturating_add(padding.saturating_mul(2)),
        fh.saturating_add(padding.saturating_mul(2)),
    );
    if let Some(aspect) = backdrop.aspect.filter(|a| a.is_finite() && *a > 0.0) {
        let (wf, hf, aspect) = (f64::from(cw), f64::from(ch), f64::from(aspect));
        if wf / hf < aspect {
            cw = (hf * aspect).round().max(wf) as u32;
        } else {
            ch = (wf / aspect).round().max(hf) as u32;
        }
    }
    let (x, y) = ((cw - fw) / 2, (ch - fh) / 2);
    BackdropLayout {
        canvas: Size::new(cw, ch),
        frame: Rect::new(x as f32, y as f32, fw as f32, fh as f32),
        content: Rect::new(
            (x + inset) as f32,
            (y + inset) as f32,
            width as f32,
            height as f32,
        ),
    }
}

/// Copy of `backdrop` with every length multiplied by `k` (output px per image px), for
/// drawing a preview at view scale. The derived shadow becomes an explicit one computed for
/// an image of `content` size, and the inset is rounded like the export layout, so the
/// preview matches the exported image scaled by `k`.
pub fn scaled(backdrop: &Backdrop, k: f32, content: (f32, f32)) -> Backdrop {
    let mut b = backdrop.clone();
    let shadow = match backdrop.shadow_style {
        Some(style) => style,
        None => {
            let strength = backdrop.shadow.clamp(0.0, 1.0);
            let sigma =
                (content.0.min(content.1) * 0.04).clamp(5.0, 32.0) * (0.7 + strength * 0.55);
            ShadowStyle {
                opacity: strength * DERIVED_OPACITY,
                blur: sigma,
                distance: sigma * 0.67,
                angle: 90.0,
            }
        }
    };
    b.shadow_style = Some(ShadowStyle {
        blur: shadow.blur * k,
        distance: shadow.distance * k,
        ..shadow
    });
    b.padding = backdrop.padding.max(0.0).ceil() * k;
    b.inset = backdrop.inset.max(0.0).ceil() * k;
    b.corner_radius = backdrop.corner_radius * k;
    b.background_blur = backdrop.background_blur * k;
    if let Some(border) = &mut b.border {
        border.width *= k;
    }
    b
}

// ----- pictures ---------------------------------------------------------------------------

/// Folder of user backdrop pictures; pictures chosen in the panel are copied here.
pub fn backdrops_dir() -> PathBuf {
    snaptern_core::settings::data_dir().join("backdrops")
}

/// A picture offered on the Image tab.
#[derive(Debug, Clone, PartialEq)]
pub struct PictureSource {
    pub path: PathBuf,
    pub label: String,
}

fn is_picture(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "tif" | "tiff"
        )
    })
}

/// Pictures in the backdrops folder, newest first (at most 15).
pub fn picture_sources() -> Vec<PictureSource> {
    let Ok(entries) = std::fs::read_dir(backdrops_dir()) else {
        return Vec::new();
    };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_picture(p))
        .map(|p| {
            let time = std::fs::metadata(&p)
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            (time, p)
        })
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    files
        .into_iter()
        .take(15)
        .map(|(_, path)| PictureSource {
            label: path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path,
        })
        .collect()
}

/// Copies `path` into the backdrops folder (keeping its name, adding a number on clashes)
/// and returns the copy; returns `path` itself if it is already there or copying fails.
pub fn import_picture(path: &Path) -> PathBuf {
    let dir = backdrops_dir();
    if path.parent() == Some(dir.as_path()) || std::fs::create_dir_all(&dir).is_err() {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "backdrop".into());
    let ext = path
        .extension()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "png".into());
    for n in 0..1000 {
        let name = if n == 0 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem} {n}.{ext}")
        };
        let target = dir.join(name);
        if target.exists() {
            if same_file(path, &target) {
                return target;
            }
            continue;
        }
        return match std::fs::copy(path, &target) {
            Ok(_) => target,
            Err(e) => {
                log::warn!("copying backdrop picture: {e}");
                path.to_path_buf()
            }
        };
    }
    path.to_path_buf()
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.len() == y.len() && std::fs::read(a).ok() == std::fs::read(b).ok(),
        _ => false,
    }
}

/// Decodes a backdrop picture, downscaled so its longer side is at most 3840 px.
pub fn load_picture(path: &Path) -> Option<RgbaImage> {
    // Windows keeps the wallpaper as an extensionless `TranscodedWallpaper`.
    let image = image::ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(image::ImageError::IoError)
        .and_then(|r| r.decode())
        .map_err(|e| log::warn!("opening backdrop picture {}: {e}", path.display()))
        .ok()?
        .into_rgba8();
    let (w, h) = image.dimensions();
    if w.max(h) <= MAX_PICTURE_SIDE {
        return Some(image);
    }
    let k = MAX_PICTURE_SIDE as f32 / w.max(h) as f32;
    Some(image::imageops::thumbnail(
        &image,
        ((w as f32 * k).round() as u32).max(1),
        ((h as f32 * k).round() as u32).max(1),
    ))
}

/// Thumbnail of a picture file, cached by path and modification time. Blocking (decodes the
/// file the first time) and thread-safe: call it off the UI thread.
pub fn picture_file_thumbnail(path: &Path) -> Option<Arc<RgbaImage>> {
    type Entry = (PathBuf, Option<SystemTime>, Arc<RgbaImage>);
    static CACHE: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    if let Some(hit) = CACHE
        .lock()
        .ok()?
        .iter()
        .find(|(p, m, _)| p == path && *m == modified)
    {
        return Some(hit.2.clone());
    }
    let thumb = Arc::new(picture_thumbnail(&load_picture(path)?));
    let mut cache = CACHE.lock().ok()?;
    cache.retain(|(p, _, _)| p != path);
    if cache.len() >= 64 {
        cache.remove(0);
    }
    cache.push((path.to_path_buf(), modified, thumb.clone()));
    Some(thumb)
}

/// Thumbnail of an in-memory picture, cover-cropped to the tile shape.
pub fn picture_thumbnail(picture: &RgbaImage) -> RgbaImage {
    let images: Images = [(1, Arc::new(picture.clone()))].into_iter().collect();
    background_thumbnail(&Background::Image { image: 1 }, THUMB.0, THUMB.1, &images)
}

/// Panel tile for a rendered thumbnail.
pub fn picture_tile(thumbnail: &RgbaImage, label: &str, selected: bool) -> BackdropTile {
    BackdropTile {
        image: to_slint(thumbnail),
        label: label.into(),
        selected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enabled() -> Backdrop {
        Backdrop {
            enabled: true,
            ..Backdrop::default()
        }
    }

    #[test]
    fn apply_every_key() {
        let mut b = Backdrop::default();
        assert!(apply(&mut b, "enabled", 1.0, None));
        assert!(b.enabled);
        assert!(!apply(&mut b, "enabled", 1.0, None));
        assert!(apply(&mut b, "padding", 40.4, None));
        assert_eq!(b.padding, 40.0);
        assert!(apply(&mut b, "padding", 10.0, Some(1080.0)));
        assert_eq!(b.padding, 108.0);
        assert!(apply(&mut b, "radius", 20.0, None));
        assert_eq!(b.corner_radius, 20.0);
        assert!(apply(&mut b, "inset", 8.0, None));
        assert_eq!(b.inset, 8.0);
        assert!(apply(&mut b, "shadow", 0.25, None));
        assert_eq!(b.shadow, 0.25);
        assert!(b.shadow_style.is_none());
        assert!(apply(&mut b, "shadow-blur", 30.0, None));
        let style = b.shadow_style.unwrap();
        assert_eq!(style.blur, 30.0);
        assert!((style.opacity - 0.25 * DERIVED_OPACITY).abs() < 1e-6);
        assert!(apply(&mut b, "shadow-distance", 12.0, None));
        assert_eq!(b.shadow_style.unwrap().distance, 12.0);
        assert!(apply(&mut b, "shadow", 1.0, None));
        assert!((b.shadow_style.unwrap().opacity - DERIVED_OPACITY).abs() < 1e-6);
        assert!(apply(&mut b, "blur", 6.0, None));
        assert_eq!(b.background_blur, 6.0);
        assert!(apply(&mut b, "aspect", 2.0, None));
        assert_eq!(b.aspect, Some(9.0 / 16.0));
        assert!(apply(&mut b, "aspect", 0.0, None));
        assert_eq!(b.aspect, None);
        assert!(!apply(&mut b, "tab", 3.0, None));
        assert!(!apply(&mut b, "nonsense", 3.0, None));
        assert!(!apply(&mut b, "padding", f32::NAN, None));
    }

    #[test]
    fn model_round_trips_through_apply() {
        let mut b = enabled();
        apply(&mut b, "aspect", 5.0, None);
        apply(&mut b, "padding", 12.0, Some(500.0));
        let m = model(&b, Some(500.0));
        assert_eq!(m.aspect, 5);
        assert!(m.padding_percent);
        assert!((m.padding - 12.0).abs() < 0.01);
        assert_eq!(m.tab, 1);
        assert!(!m.can_blur);
        pick(&mut b, 0, 3);
        let m = model(&b, None);
        assert_eq!(m.tab, 0);
        assert!(m.can_blur);
    }

    #[test]
    fn pick_shuffle_and_color() {
        let mut b = enabled();
        assert!(pick(&mut b, 0, 0));
        assert_eq!(
            b.background,
            Background::Wallpaper {
                name: wallpaper_names()[0].into()
            }
        );
        assert!(!pick(&mut b, 0, 0));
        assert!(!pick(&mut b, 0, 999));
        let meshes = gradient_backgrounds().len() - 1;
        assert!(pick(&mut b, 1, meshes));
        let before = b.background.clone();
        assert!(shuffle(&mut b));
        assert_ne!(before, b.background);
        assert!(pick_color(&mut b, Color::BLACK));
        assert!(!shuffle(&mut b));
        assert_eq!(model(&b, None).tab, 2);
    }

    #[test]
    fn scaled_keeps_proportions() {
        let mut b = enabled();
        b.inset = 3.2;
        let s = scaled(&b, 0.5, (400.0, 300.0));
        assert_eq!(s.inset, 2.0);
        assert_eq!(s.padding, 32.0);
        let style = s.shadow_style.unwrap();
        let sigma = 12.0 * (0.7 + 0.5 * 0.55);
        assert!((style.blur - sigma * 0.5).abs() < 1e-4);
    }

    #[test]
    fn layout_matches_render_contract() {
        let mut b = enabled();
        b.padding = 35.0;
        b.aspect = Some(16.0 / 10.0);
        let l = layout(&b, 318, 150);
        assert_eq!((l.canvas.width, l.canvas.height), (388, 242));
        b.inset = 10.0;
        let l = layout(&b, 240, 150);
        assert_eq!(l.content.x - l.frame.x, 10.0);
    }
}
