#[cfg(not(windows))]
use std::hash::{Hash, Hasher};
use std::hint::black_box;

#[cfg(not(windows))]
use image::RgbaImage;
#[cfg(windows)]
use snaptern_capture::clipboard_fingerprint as image_hash;
use snaptern_core::settings::{ImageFormat, Settings};
use snaptern_media::image_codec::write_image;

use crate::input::{K5, digest, hash, screenshot};
use crate::runner::{BenchDef, Runner};

const GROUP: &str = "postcapture";

pub const BENCHES: &[BenchDef] = &[
    BenchDef {
        name: "postcapture/image-hash/5k",
        group: GROUP,
        about: "Clipboard fingerprint over dimensions and every byte of a 5K capture",
        run: image_hash_bench,
    },
    BenchDef {
        name: "postcapture/clone/5k",
        group: GROUP,
        about: "Full-buffer image.clone() for a mutable copy of a 5K capture",
        run: clone,
    },
    BenchDef {
        name: "postcapture/crop/5k",
        group: GROUP,
        about: "Replica of crates/app/src/capture_flow.rs:137 crop_imm(..).to_image() of a 90% region of a 5K capture",
        run: crop,
    },
    BenchDef {
        name: "postcapture/autosave-png/5k",
        group: GROUP,
        about: "Replica of the auto-save at crates/app/src/capture_flow.rs:402 and :464 (write_image, default format PNG) of a 5K capture to a temp file",
        run: autosave,
    },
];

/// Exactly `crates/app/src/clipboard.rs` `image_hash`, which the app crate cannot export.
#[cfg(not(windows))]
fn image_hash(img: &RgbaImage) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    img.dimensions().hash(&mut hasher);
    img.as_raw().hash(&mut hasher);
    hasher.finish()
}

fn image_hash_bench(r: &mut Runner) {
    let img = screenshot(K5);
    let expected = image_hash(&img);
    r.work("59 MB hashed");
    r.measure(3, 200, |_| {
        let h = image_hash(black_box(&img));
        assert_eq!(h, expected, "hash is deterministic");
        h | 1
    });
}

fn clone(r: &mut Runner) {
    let img = screenshot(K5);
    r.work("59 MB copied");
    r.measure(3, 1500, |_| {
        let copy = black_box(img.clone());
        assert_eq!(copy.dimensions(), img.dimensions());
        digest(&copy)
    });
}

fn crop(r: &mut Runner) {
    let img = screenshot(K5);
    let (w, h) = img.dimensions();
    let (pw, ph) = (w * 9 / 10, h * 9 / 10);
    let (px, py) = (w / 20, h / 20);
    r.work(format!("{pw}x{ph} region copied"));
    r.measure(3, 300, |_| {
        let out = image::imageops::crop_imm(black_box(&img), px, py, pw, ph).to_image();
        assert_eq!(out.dimensions(), (pw, ph));
        assert_eq!(out.get_pixel(0, 0), img.get_pixel(px, py));
        digest(&out)
    });
}

fn autosave(r: &mut Runner) {
    let img = screenshot(K5);
    let settings = Settings::default();
    let format = settings.image_format;
    assert_eq!(format, ImageFormat::Png, "the app saves PNG by default");
    let quality = settings.quality_for(format);
    let path = std::env::temp_dir().join(format!(
        "snaptern-bench-{}-autosave.png",
        std::process::id()
    ));
    r.work(format!("5120x2880 {format:?} written"));
    r.measure(1, 80, |_| {
        write_image(&img, format, quality, &path).expect("written");
        let len = std::fs::metadata(&path).expect("file exists").len();
        assert!(len > 1000, "file is not empty");
        hash(len) | 1
    });
    let _ = std::fs::remove_file(&path);
}
