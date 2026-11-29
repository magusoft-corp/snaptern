//! Size and speed of every save format for some images (the table in
//! docs/research/image-formats.md). Writes the encoded files to `<out-dir>` so they can be
//! checked with other decoders.
//!
//! cargo run -p snaptern-media --example image_formats -- <out-dir> <image>...

use snaptern_core::settings::ImageFormat;
use snaptern_media::image_codec::{can_encode, decode_image, encode_image, open_image};
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let out = std::path::PathBuf::from(args.next().expect("usage: <out-dir> <image>..."));
    std::fs::create_dir_all(&out).unwrap();
    println!("| Image | Format | Quality | Size (KB) | vs PNG | Encode (ms) | Decode (ms) |");
    println!("|---|---|---|---:|---:|---:|---:|");
    for input in args {
        let path = std::path::Path::new(&input);
        let img = open_image(path).unwrap();
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        let mut png_size = 0;
        for format in ImageFormat::ALL {
            if !can_encode(format) {
                println!("| {stem} | {} | – | no encoder | | | |", format.label());
                continue;
            }
            let qualities: &[u8] = match format {
                ImageFormat::Jxl => &[100, 90],
                ImageFormat::Jpeg => &[90],
                ImageFormat::Avif | ImageFormat::Heic => &[50, 75],
                _ => &[100],
            };
            for &q in qualities {
                let t = Instant::now();
                let bytes = encode_image(&img, format, q).unwrap();
                let enc = t.elapsed().as_millis();
                let t = Instant::now();
                let back = decode_image(&bytes).unwrap();
                let dec = t.elapsed().as_millis();
                if back.dimensions() != img.dimensions() {
                    eprintln!("{stem} {format:?}: decoded {:?}", back.dimensions());
                }
                if format == ImageFormat::Png {
                    png_size = bytes.len();
                }
                let name = format!("{stem}.q{q}.{}", format.extension());
                std::fs::write(out.join(&name), &bytes).unwrap();
                let q = if format.has_quality() {
                    q.to_string()
                } else {
                    "lossless".into()
                };
                println!(
                    "| {stem} | {} | {q} | {} | {:.0}% | {enc} | {dec} |",
                    format.label(),
                    bytes.len() / 1000,
                    bytes.len() as f64 * 100.0 / png_size.max(1) as f64,
                );
            }
        }
    }
}
