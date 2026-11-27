//! Wayland screenshots through xdg-desktop-portal (one non-interactive desktop screenshot,
//! cropped per display), with xcap as a fallback for compositors without the portal.

use crate::{CaptureError, DisplayCapture, DisplayInfo, xcap_backend};
use image::RgbaImage;
use std::path::PathBuf;

pub(crate) fn portal_err(e: ashpd::Error) -> CaptureError {
    match e {
        ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => {
            CaptureError::PermissionDenied
        }
        other => CaptureError::Other(format!("xdg-desktop-portal: {other}")),
    }
}

/// One full-desktop screenshot via the Screenshot portal (may show a permission prompt once).
fn portal_screenshot() -> Result<RgbaImage, CaptureError> {
    use ashpd::desktop::screenshot::Screenshot;
    let uri = pollster::block_on(async {
        let request = Screenshot::request()
            .interactive(false)
            .modal(false)
            .send()
            .await
            .map_err(portal_err)?;
        let response = request.response().map_err(portal_err)?;
        Ok::<_, CaptureError>(response.uri().as_str().to_owned())
    })?;
    let path = file_uri_to_path(&uri)
        .ok_or_else(|| CaptureError::Other(format!("unexpected screenshot URI {uri}")))?;
    let img = image::open(&path)
        .map_err(|e| CaptureError::Other(format!("reading portal screenshot: {e}")))?
        .into_rgba8();
    let _ = std::fs::remove_file(&path);
    Ok(img)
}

pub(crate) fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = rest.find('/').map(|i| &rest[i..])?;
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?, 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    use std::os::unix::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

/// Splits a full-desktop image into per-display captures. The image may be larger than the
/// logical desktop (HiDPI); the ratio becomes each display's effective scale.
pub(crate) fn split_desktop(desktop: &RgbaImage, displays: &[DisplayInfo]) -> Vec<DisplayCapture> {
    let min_x = displays.iter().map(|d| d.x).min().unwrap_or(0);
    let min_y = displays.iter().map(|d| d.y).min().unwrap_or(0);
    let max_x = displays
        .iter()
        .map(|d| d.x + d.width as i32)
        .max()
        .unwrap_or(1);
    let max_y = displays
        .iter()
        .map(|d| d.y + d.height as i32)
        .max()
        .unwrap_or(1);
    let rx = desktop.width() as f32 / (max_x - min_x).max(1) as f32;
    let ry = desktop.height() as f32 / (max_y - min_y).max(1) as f32;
    displays
        .iter()
        .map(|d| {
            let x = (((d.x - min_x) as f32) * rx).round() as u32;
            let y = (((d.y - min_y) as f32) * ry).round() as u32;
            let w = ((d.width as f32 * rx).round() as u32).min(desktop.width().saturating_sub(x));
            let h = ((d.height as f32 * ry).round() as u32).min(desktop.height().saturating_sub(y));
            let image = image::imageops::crop_imm(desktop, x, y, w, h).to_image();
            let mut info = d.clone();
            info.scale_factor = rx;
            DisplayCapture { info, image }
        })
        .collect()
}

pub(crate) fn capture_all() -> Result<Vec<DisplayCapture>, CaptureError> {
    // Display geometry comes from XWayland/wlr-output; without it the whole desktop
    // becomes a single display.
    let displays = xcap_backend::displays().ok().filter(|d| !d.is_empty());
    match portal_screenshot() {
        Ok(desktop) => Ok(match displays {
            Some(displays) => split_desktop(&desktop, &displays),
            None => vec![DisplayCapture {
                info: DisplayInfo {
                    id: 0,
                    name: "Screen".into(),
                    x: 0,
                    y: 0,
                    width: desktop.width(),
                    height: desktop.height(),
                    scale_factor: 1.0,
                    primary: true,
                },
                image: desktop,
            }],
        }),
        Err(CaptureError::PermissionDenied) => Err(CaptureError::PermissionDenied),
        Err(e) => {
            log::warn!("portal screenshot failed ({e}); trying compositor-specific capture");
            xcap_backend::capture_all()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_file_uris() {
        assert_eq!(
            file_uri_to_path("file:///home/u/Pictures/Screenshot%20from%202024.png"),
            Some(PathBuf::from("/home/u/Pictures/Screenshot from 2024.png"))
        );
        assert_eq!(file_uri_to_path("https://x/y"), None);
    }

    #[test]
    fn splits_hidpi_desktop() {
        let desktop =
            RgbaImage::from_fn(600, 200, |x, _| image::Rgba([(x / 200) as u8, 0, 0, 255]));
        let d = |id, x| DisplayInfo {
            id,
            name: String::new(),
            x,
            y: 0,
            width: 150,
            height: 100,
            scale_factor: 1.0,
            primary: id == 1,
        };
        let parts = split_desktop(&desktop, &[d(1, 0), d(2, 150)]);
        assert_eq!(parts[0].image.dimensions(), (300, 200));
        assert_eq!(parts[1].image.get_pixel(0, 0).0[0], 1);
        assert_eq!(parts[1].info.scale_factor, 2.0);
    }
}
