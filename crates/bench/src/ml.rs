use std::hint::black_box;

use image::{GrayImage, Rgba, RgbaImage, imageops};
use snaptern_core::{Color, Document, Point};
use snaptern_ml::{
    BackgroundPreference, TextLine, captions_available, decode_qr, find_sensitive, model_dirs,
    recognize_text, release_models, remove_background_with,
};

use crate::input::{K4, P1080, digest, hash, ink, label, screenshot, text};
use crate::resources::ml_missing;
use crate::runner::{BenchDef, Runner};

const GROUP: &str = "ml";

pub const BENCHES: &[BenchDef] = &[
    BenchDef {
        name: "ml/ocr/1080p",
        group: GROUP,
        about: "recognize_text of the six-line en/sk fixture page of crates/ml/tests/pipeline.rs at 1920x1080; cold run follows release_models()",
        run: |r| ocr(r, 1, 8),
    },
    BenchDef {
        name: "ml/ocr/4k",
        group: GROUP,
        about: "recognize_text of the same fixture page upscaled 2x to 3840x2160; cold run follows release_models()",
        run: |r| ocr(r, 2, 4),
    },
    BenchDef {
        name: "ml/ocr-cold/1080p",
        group: GROUP,
        about: "release_models() then recognize_text of the 1080p fixture page, every iteration (session load plus inference; the ORT environment stays)",
        run: ocr_cold,
    },
    BenchDef {
        name: "ml/sensitive",
        group: GROUP,
        about: "find_sensitive over the lines of one OCR pass of a 1080p page with an email, a phone number, an IP and a URL",
        run: sensitive,
    },
    BenchDef {
        name: "ml/qr/1080p",
        group: GROUP,
        about: "decode_qr of a 1920x1080 screenshot with one QR code pasted in",
        run: |r| qr(r, P1080, true, 40),
    },
    BenchDef {
        name: "ml/qr/4k",
        group: GROUP,
        about: "decode_qr of a 3840x2160 screenshot with one QR code pasted in",
        run: |r| qr(r, K4, true, 15),
    },
    BenchDef {
        name: "ml/qr/none/1080p",
        group: GROUP,
        about: "decode_qr of a 1920x1080 screenshot with no QR code (the common miss)",
        run: |r| qr(r, P1080, false, 40),
    },
    BenchDef {
        name: "ml/background/fast/1080p",
        group: GROUP,
        about: "remove_background_with(Fast) (U2-Netp at 320 px) of the subject image of crates/ml/tests/pipeline.rs at 1920x1080",
        run: |r| background(r, BackgroundPreference::Fast, 1, 8),
    },
    BenchDef {
        name: "ml/background/fast/4k",
        group: GROUP,
        about: "remove_background_with(Fast) of the same subject at 3840x2160",
        run: |r| background(r, BackgroundPreference::Fast, 2, 4),
    },
    BenchDef {
        name: "ml/background/quality/1080p",
        group: GROUP,
        about: "remove_background_with(Quality) (BiRefNet-lite) of the subject at 1920x1080",
        run: |r| background(r, BackgroundPreference::Quality, 1, 4),
    },
    BenchDef {
        name: "ml/background/quality/4k",
        group: GROUP,
        about: "remove_background_with(Quality) (BiRefNet-lite) of the subject at 3840x2160",
        run: |r| background(r, BackgroundPreference::Quality, 2, 2),
    },
    BenchDef {
        name: "ml/captions",
        group: GROUP,
        about: "transcribe of 30 s of audio with the installed Whisper model",
        run: captions,
    },
    BenchDef {
        name: "ml/captions-mel-replica",
        group: GROUP,
        about: "Replica of crates/ml/src/captions.rs:358-443 mel_filters plus log_mel (naive DFT) of one 30 s window, the per-window front end of transcribe",
        run: mel,
    },
];

pub const EN: &str = "Project notes and meeting schedule";
pub const SK: &str = "Príliš žltý kôň preskočil širokú rieku.";

fn fixture(bytes: &[u8]) -> RgbaImage {
    image::load_from_memory(bytes)
        .expect("fixture decodes")
        .to_rgba8()
}

/// The page of `recognize_fixtures_and_1080p`, scaled by `scale`.
pub fn page(scale: u32) -> RgbaImage {
    let en = fixture(include_bytes!("../../ml/tests/fixtures/english.png"));
    let sk = fixture(include_bytes!("../../ml/tests/fixtures/slovak.png"));
    let mut page = RgbaImage::from_pixel(1920, 1080, Rgba([255; 4]));
    for (row, f) in [&en, &sk, &en, &sk, &en, &sk].into_iter().enumerate() {
        imageops::overlay(&mut page, f, 110, 80 + row as i64 * 85);
    }
    if scale == 1 {
        page
    } else {
        imageops::resize(
            &page,
            1920 * scale,
            1080 * scale,
            imageops::FilterType::Triangle,
        )
    }
}

fn norm(s: &str) -> String {
    s.to_lowercase().split_whitespace().collect()
}

/// The 0.88 normalized-Levenshtein bar of `assert_read` in crates/ml/tests/pipeline.rs.
pub fn assert_read(text: &str, expected: &str) {
    let (a, b) = (norm(text), norm(expected));
    let longest = a.chars().count().max(b.chars().count()).max(1);
    let score = strsim::levenshtein(&a, &b) as f64 / longest as f64;
    assert!(1.0 - score >= 0.88, "{text:?} vs {expected:?}");
}

fn assert_page(lines: &[TextLine], scale: u32) -> u64 {
    assert_eq!(lines.len(), 6, "{lines:?}");
    let s = scale as f32;
    let mut sum = 1;
    for (i, line) in lines.iter().enumerate() {
        assert_read(&line.text, if i % 2 == 0 { EN } else { SK });
        assert!(
            (95.0 * s..155.0 * s).contains(&line.bbox.x) && line.bbox.height > 20.0 * s,
            "line {i} bounds {:?}",
            line.bbox
        );
        sum = hash(sum ^ line.text.len() as u64);
    }
    sum | 1
}

fn ocr(r: &mut Runner, scale: u32, iters: usize) {
    if let Some(reason) = ml_missing() {
        return r.skip(reason);
    }
    let page = page(scale);
    r.work(format!(
        "{} page, 6 lines read",
        label((page.width(), page.height()))
    ));
    release_models();
    r.measure(1, iters, |_| {
        let lines = recognize_text(black_box(&page)).expect("ocr");
        assert_page(&lines, scale)
    });
}

fn ocr_cold(r: &mut Runner) {
    if let Some(reason) = ml_missing() {
        return r.skip(reason);
    }
    let page = page(1);
    r.work("1920x1080 page, models loaded then 6 lines read");
    r.measure(0, 5, |_| {
        release_models();
        let lines = recognize_text(black_box(&page)).expect("ocr");
        assert_page(&lines, 1)
    });
}

fn sensitive(r: &mut Runner) {
    if let Some(reason) = ml_missing() {
        return r.skip(reason);
    }
    let mut doc = Document::new(RgbaImage::from_pixel(1920, 1080, Rgba([255; 4])));
    let values = [
        "Contact jane.doe@example.com today",
        "Call +1 415 555 0134 after lunch",
        "Server at 192.168.40.12 is down",
        "Docs at https://snaptern.example/help",
    ];
    for (i, v) in values.iter().enumerate() {
        doc.add(
            text(Point::new(120.0, 120.0 + i as f32 * 110.0), v, 44.0, None),
            ink(Color::from_hex("#111111").expect("valid hex"), 4.0),
        );
    }
    let flat = snaptern_render::export(&doc);
    let lines = recognize_text(&flat).expect("ocr");
    let found = find_sensitive(&lines);
    assert!(
        found.len() >= 3,
        "expected at least 3 of 4 sensitive values in {lines:?}, found {found:?}"
    );
    r.work(format!(
        "{} OCR lines scanned, {} matches",
        lines.len(),
        found.len()
    ));
    r.measure(10, 5000, |_| {
        let m = find_sensitive(black_box(&lines));
        assert_eq!(m.len(), found.len());
        hash(m.len() as u64)
    });
}

pub const QR_TEXT: &str = "https://snaptern.example/qr";

/// A screenshot of `size` with a QR code of [`QR_TEXT`] near the bottom right.
pub fn qr_image(size: (u32, u32)) -> RgbaImage {
    let mut img = screenshot(size);
    let code: GrayImage = qrcode::QrCode::new(QR_TEXT)
        .expect("qr encodes")
        .render::<image::Luma<u8>>()
        .min_dimensions(180, 180)
        .build();
    let code = image::DynamicImage::ImageLuma8(code).to_rgba8();
    let (x, y) = (size.0 - code.width() - 200, size.1 - code.height() - 200);
    imageops::overlay(&mut img, &code, i64::from(x), i64::from(y));
    img
}

fn qr(r: &mut Runner, size: (u32, u32), with_code: bool, iters: usize) {
    let img = if with_code {
        qr_image(size)
    } else {
        screenshot(size)
    };
    let expected = usize::from(with_code);
    r.work(format!(
        "{} image, {expected} code{}",
        label(size),
        if with_code { "" } else { "s" }
    ));
    r.measure(2, iters, |_| {
        let hits = decode_qr(black_box(&img));
        assert_eq!(hits.len(), expected, "{hits:?}");
        if with_code {
            assert_eq!(hits[0].text, QR_TEXT);
        }
        hash(hits.len() as u64 + 7)
    });
}

/// The subject of `segment_1080p` in crates/ml/tests/pipeline.rs, scaled by `scale`.
fn subject(scale: u32) -> RgbaImage {
    let s = scale as f32;
    let mut image = RgbaImage::from_pixel(1920 * scale, 1080 * scale, Rgba([240, 245, 250, 255]));
    for (x, y, p) in image.enumerate_pixels_mut() {
        let r = ((x as f32 - 960. * s) / (330. * s)).powi(2)
            + ((y as f32 - 530. * s) / (375. * s)).powi(2);
        if r < 1. {
            *p = Rgba([(200. - 45. * r) as u8, 40, 50, 180]);
        }
    }
    image
}

fn background(r: &mut Runner, pref: BackgroundPreference, scale: u32, iters: usize) {
    if let Some(reason) = ml_missing() {
        return r.skip(reason);
    }
    let model = match pref {
        BackgroundPreference::Quality => "birefnet-lite.onnx",
        BackgroundPreference::Fast => "u2netp.onnx",
    };
    if !model_dirs().iter().any(|d| d.join(model).is_file()) {
        return r.skip(match pref {
            BackgroundPreference::Quality => {
                "birefnet-lite.onnx not installed; Quality would fall back to u2netp, which is the Fast benchmark"
                    .to_owned()
            }
            BackgroundPreference::Fast => "u2netp.onnx not installed".to_owned(),
        });
    }
    let image = subject(scale);
    let (cx, cy) = (960 * scale, 530 * scale);
    r.work(format!("{} cutout with {model}", label(image.dimensions())));
    release_models();
    r.measure(1, iters, |_| {
        let out = remove_background_with(black_box(&image), pref).expect("cutout");
        assert_eq!(out.dimensions(), image.dimensions());
        assert!(out.get_pixel(0, 0)[3] < 40, "corner is background");
        let center = out.get_pixel(cx, cy);
        assert_eq!(center.0[..3], image.get_pixel(cx, cy).0[..3]);
        assert!((145..=180).contains(&center[3]), "center alpha {center:?}");
        digest(&out)
    });
}

fn captions(r: &mut Runner) {
    if let Some(reason) = ml_missing() {
        return r.skip(reason);
    }
    if !captions_available() {
        return r.skip("no Whisper model installed (captions_available() is false)");
    }
    r.skip("a Whisper model is installed but no speech fixture exists to assert the transcript against");
}

const SAMPLE_RATE: u32 = 16_000;
const N_FFT: usize = 400;
const HOP: usize = 160;
const N_MELS: usize = 80;
const WINDOW_SAMPLES: usize = 30 * SAMPLE_RATE as usize;
const FRAMES: usize = 3000;

/// Verbatim copy of crates/ml/src/captions.rs `mel_filters`.
fn mel_filters() -> Vec<f32> {
    let hz_to_mel = |f: f64| {
        if f < 1000.0 {
            f / (200.0 / 3.0)
        } else {
            15.0 + (f / 1000.0).ln() / (6.4f64.ln() / 27.0)
        }
    };
    let mel_to_hz = |m: f64| {
        if m < 15.0 {
            m * (200.0 / 3.0)
        } else {
            1000.0 * ((m - 15.0) * (6.4f64.ln() / 27.0)).exp()
        }
    };
    let bins = N_FFT / 2 + 1;
    let fft_freqs: Vec<f64> = (0..bins)
        .map(|k| k as f64 * f64::from(SAMPLE_RATE) / N_FFT as f64)
        .collect();
    let (lo, hi) = (hz_to_mel(0.0), hz_to_mel(f64::from(SAMPLE_RATE) / 2.0));
    let points: Vec<f64> = (0..N_MELS + 2)
        .map(|i| mel_to_hz(lo + (hi - lo) * i as f64 / (N_MELS + 1) as f64))
        .collect();
    let mut out = vec![0f32; N_MELS * bins];
    for m in 0..N_MELS {
        let (f0, f1, f2) = (points[m], points[m + 1], points[m + 2]);
        let norm = 2.0 / (f2 - f0);
        for (k, &f) in fft_freqs.iter().enumerate() {
            let w = ((f - f0) / (f1 - f0)).min((f2 - f) / (f2 - f1)).max(0.0);
            out[m * bins + k] = (w * norm) as f32;
        }
    }
    out
}

/// Verbatim copy of crates/ml/src/captions.rs `log_mel`.
#[allow(clippy::needless_range_loop, reason = "verbatim copy")]
fn log_mel(samples: &[f32], filters: &[f32]) -> Vec<f32> {
    let mut audio = vec![0f32; WINDOW_SAMPLES];
    audio[..samples.len().min(WINDOW_SAMPLES)]
        .copy_from_slice(&samples[..samples.len().min(WINDOW_SAMPLES)]);
    let pad = N_FFT / 2;
    let mut padded = Vec::with_capacity(audio.len() + 2 * pad);
    padded.extend((1..=pad).rev().map(|i| audio[i]));
    padded.extend_from_slice(&audio);
    padded.extend((0..pad).map(|i| audio[audio.len() - 2 - i]));
    let window: Vec<f32> = (0..N_FFT)
        .map(|n| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * n as f32 / N_FFT as f32).cos())
        .collect();
    let bins = N_FFT / 2 + 1;
    let (cos, sin): (Vec<f32>, Vec<f32>) = (0..bins * N_FFT)
        .map(|i| {
            let (k, n) = (i / N_FFT, i % N_FFT);
            let a = -2.0 * std::f64::consts::PI * (k * n) as f64 / N_FFT as f64;
            (a.cos() as f32, a.sin() as f32)
        })
        .unzip();
    let mut mel = vec![0f32; N_MELS * FRAMES];
    let mut frame = vec![0f32; N_FFT];
    let mut power = vec![0f32; bins];
    for t in 0..FRAMES {
        let at = t * HOP;
        for n in 0..N_FFT {
            frame[n] = padded[at + n] * window[n];
        }
        for k in 0..bins {
            let (c, s) = (&cos[k * N_FFT..][..N_FFT], &sin[k * N_FFT..][..N_FFT]);
            let (mut re, mut im) = (0f32, 0f32);
            for n in 0..N_FFT {
                re += frame[n] * c[n];
                im += frame[n] * s[n];
            }
            power[k] = re * re + im * im;
        }
        for m in 0..N_MELS {
            let f = &filters[m * bins..][..bins];
            let e: f32 = f.iter().zip(&power).map(|(a, b)| a * b).sum();
            mel[m * FRAMES + t] = e.max(1e-10).log10();
        }
    }
    let max = mel.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    for v in &mut mel {
        *v = (v.max(max - 8.0) + 4.0) / 4.0;
    }
    mel
}

fn mel(r: &mut Runner) {
    // A 440 Hz tone with a little deterministic noise, so every mel band is finite and varied.
    let samples: Vec<f32> = (0..WINDOW_SAMPLES)
        .map(|i| {
            let t = i as f32 / SAMPLE_RATE as f32;
            0.3 * (2.0 * std::f32::consts::PI * 440.0 * t).sin()
                + ((hash(i as u64) % 1000) as f32 / 1000.0 - 0.5) * 0.02
        })
        .collect();
    r.work("30 s at 16 kHz to 80x3000 log-mel");
    r.measure(1, 4, |_| {
        let filters = mel_filters();
        let m = log_mel(black_box(&samples), &filters);
        assert_eq!(m.len(), N_MELS * FRAMES);
        assert!(m.iter().all(|v| v.is_finite()), "finite mel");
        hash(m[N_MELS / 2 * FRAMES + FRAMES / 2].to_bits() as u64) | 1
    });
}
