//! Clipboard access (images and text). Owner: capture-ux agent.
//! CONTRACT used by other windows:

pub fn copy_image(image: &image::RgbaImage) -> anyhow::Result<()> {
    let _ = image;
    Ok(())
}

pub fn copy_text(text: &str) -> anyhow::Result<()> {
    let _ = text;
    Ok(())
}

/// Image currently on the clipboard, if any (for "paste to combine").
pub fn paste_image() -> Option<image::RgbaImage> {
    None
}
