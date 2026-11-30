use image::RgbaImage;
use snaptern_core::settings::{ImageFormat, Settings};
use snaptern_media::image_codec::{decode_image, encode_image};

use crate::input::{K4, K5, P1080, digest, hash, label, screenshot};
use crate::runner::{BenchDef, Runner};

const GROUP: &str = "codec";

pub const BENCHES: &[BenchDef] = &[
    BenchDef {
        name: "codec/png-encode/1080p",
        group: GROUP,
        about: "image_codec::encode_image PNG (Fast compression, adaptive filter, as the app saves) into memory",
        run: |r| encode(r, P1080, ImageFormat::Png, 500),
    },
    BenchDef {
        name: "codec/png-encode/4k",
        group: GROUP,
        about: "image_codec::encode_image PNG (Fast compression, adaptive filter, as the app saves) into memory",
        run: |r| encode(r, K4, ImageFormat::Png, 150),
    },
    BenchDef {
        name: "codec/png-encode/5k",
        group: GROUP,
        about: "image_codec::encode_image PNG (Fast compression, adaptive filter, as the app saves) into memory",
        run: |r| encode(r, K5, ImageFormat::Png, 80),
    },
    BenchDef {
        name: "codec/png-decode/1080p",
        group: GROUP,
        about: "image_codec::decode_image of the app's PNG encoding",
        run: |r| decode(r, P1080, 400),
    },
    BenchDef {
        name: "codec/png-decode/4k",
        group: GROUP,
        about: "image_codec::decode_image of the app's PNG encoding",
        run: |r| decode(r, K4, 120),
    },
    BenchDef {
        name: "codec/png-decode/5k",
        group: GROUP,
        about: "image_codec::decode_image of the app's PNG encoding",
        run: |r| decode(r, K5, 70),
    },
    BenchDef {
        name: "codec/jpeg-encode/1080p",
        group: GROUP,
        about: "image_codec::encode_image JPEG at the default settings quality (flattened onto white) into memory",
        run: |r| encode(r, P1080, ImageFormat::Jpeg, 150),
    },
    BenchDef {
        name: "codec/jpeg-encode/4k",
        group: GROUP,
        about: "image_codec::encode_image JPEG at the default settings quality (flattened onto white) into memory",
        run: |r| encode(r, K4, ImageFormat::Jpeg, 40),
    },
    BenchDef {
        name: "codec/jpeg-encode/5k",
        group: GROUP,
        about: "image_codec::encode_image JPEG at the default settings quality (flattened onto white) into memory",
        run: |r| encode(r, K5, ImageFormat::Jpeg, 25),
    },
    BenchDef {
        name: "codec/webp-encode/1080p",
        group: GROUP,
        about: "image_codec::encode_image WebP (lossless) into memory",
        run: |r| encode(r, P1080, ImageFormat::Webp, 500),
    },
    BenchDef {
        name: "codec/webp-encode/4k",
        group: GROUP,
        about: "image_codec::encode_image WebP (lossless) into memory",
        run: |r| encode(r, K4, ImageFormat::Webp, 150),
    },
    BenchDef {
        name: "codec/webp-encode/5k",
        group: GROUP,
        about: "image_codec::encode_image WebP (lossless) into memory",
        run: |r| encode(r, K5, ImageFormat::Webp, 80),
    },
];

fn bytes_sum(bytes: &[u8]) -> u64 {
    let mid = bytes.len() / 2;
    hash(bytes.len() as u64 ^ u64::from(bytes[mid]) << 32) | 1
}

fn encode(r: &mut Runner, size: (u32, u32), format: ImageFormat, iters: usize) {
    let img = screenshot(size);
    let quality = Settings::default().quality_for(format);
    let sample = encode_image(&img, format, quality).expect("encode");
    r.work(format!(
        "{} {format:?} at quality {quality}, {:.2} MB output",
        label(size),
        sample.len() as f64 / 1e6
    ));
    r.measure(2, iters, |_| {
        let out = encode_image(&img, format, quality).expect("encode");
        assert!(out.len() > 1000, "encoded output is not empty");
        bytes_sum(&out)
    });
}

fn decode(r: &mut Runner, size: (u32, u32), iters: usize) {
    let img = screenshot(size);
    let png = encode_image(&img, ImageFormat::Png, 100).expect("encode");
    let expected = digest(&img);
    r.work(format!(
        "{} PNG of {:.2} MB to RGBA",
        label(size),
        png.len() as f64 / 1e6
    ));
    r.measure(2, iters, |_| {
        let out: RgbaImage = decode_image(&png).expect("decode");
        let sum = digest(&out);
        assert_eq!(sum, expected, "lossless round trip");
        sum
    });
}
