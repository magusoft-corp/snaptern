//! Slint's software renderer is generic over the pixel type, so its pixel loops compile in
//! the crate that calls it. Calling it here lets the dev profile optimize them without
//! optimizing the app.

use slint::platform::software_renderer::SoftwareRenderer;
use slint::{Rgb8Pixel, SharedPixelBuffer};

pub fn render(
    renderer: &SoftwareRenderer,
    width: u32,
    height: u32,
) -> SharedPixelBuffer<Rgb8Pixel> {
    let mut buffer = SharedPixelBuffer::new(width, height);
    renderer.render(buffer.make_mut_slice(), width as usize);
    buffer
}
