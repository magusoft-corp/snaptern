//! Speech recognition with Parakeet TDT 0.6B v3 (25 European languages, punctuation and
//! capitals), in the int8 ONNX export used by onnx-asr: `encoder-model.int8.onnx`,
//! `decoder_joint-model.int8.onnx` and `vocab.txt` in a `parakeet-tdt-0.6b-v3` folder.
//!
//! NeMo's log-mel features are computed here (as onnx-asr's NumPy preprocessor does), the
//! Conformer encoder turns them into one frame per 80 ms, and greedy token-and-duration
//! (TDT) decoding walks those frames with the decoder/joint network.

use crate::{MlError, PARAKEET_DIR, PARAKEET_FILES, runtime};
use ort::{
    session::Session,
    value::{Tensor, TensorRef},
};
use snaptern_core::subtitles::Word;
use std::path::{Path, PathBuf};

const ENCODER: &str = "encoder-model.int8.onnx";
const JOINT: &str = "decoder_joint-model.int8.onnx";
const VOCAB: &str = "vocab.txt";

/// Seconds per encoder frame: 10 ms feature hop × 8 subsampling.
const FRAME_SECONDS: f64 = 0.08;
/// Tokens the decoder may emit on one encoder frame before it has to move on.
const MAX_SYMBOLS: usize = 10;

// NeMo's AudioToMelSpectrogramPreprocessor settings for this model.
const N_FFT: usize = 512;
const WINDOW: usize = 400;
const HOP: usize = 160;
const N_MELS: usize = 128;
const PREEMPHASIS: f32 = 0.97;
/// Added before the logarithm (2⁻²⁴).
const LOG_GUARD: f32 = 5.960_464_5e-8;

/// The first models folder holding every file at its full size (a partial download
/// doesn't count).
pub(crate) fn find() -> Option<PathBuf> {
    runtime::model_dirs()
        .into_iter()
        .map(|dir| dir.join(PARAKEET_DIR))
        .find(|dir| installed(dir))
}

fn installed(dir: &Path) -> bool {
    PARAKEET_FILES.iter().all(|file| {
        std::fs::metadata(dir.join(file.name)).is_ok_and(|m| m.is_file() && m.len() == file.size)
    })
}

/// An installed model: file paths, vocabulary and feature tables. Its sessions come from the
/// shared cache, so they load on first use and are released when idle.
pub(crate) struct Parakeet {
    encoder: PathBuf,
    joint: PathBuf,
    vocab: Vec<String>,
    features: Features,
}

impl Parakeet {
    pub(crate) fn load() -> Result<Self, MlError> {
        let dir = find().ok_or_else(|| MlError::ModelMissing(PARAKEET_DIR.into()))?;
        let text = std::fs::read_to_string(dir.join(VOCAB))
            .map_err(|e| MlError::Other(format!("{}: {e}", dir.join(VOCAB).display())))?;
        let vocab = parse_vocab(&text)
            .ok_or_else(|| MlError::Other(format!("{VOCAB}: not a vocabulary")))?;
        Ok(Self {
            encoder: dir.join(ENCODER),
            joint: dir.join(JOINT),
            vocab,
            features: Features::new(),
        })
    }

    /// Words in 16 kHz mono `samples`, in seconds from their start.
    pub(crate) fn transcribe(&self, samples: &[f32]) -> Result<Vec<Word>, MlError> {
        let (features, frames, valid) = self.features.compute(samples);
        if valid < 2 {
            return Ok(Vec::new());
        }
        let vocab = self.vocab.len();
        let tokens = runtime::with_models(|models| {
            let (encoded, dim, steps) = {
                let session = models.session(&self.encoder)?;
                let input = Tensor::from_array(([1usize, N_MELS, frames], features))?;
                let length = Tensor::from_array(([1usize], vec![valid as i64]))?;
                let outputs =
                    session.run(ort::inputs!["audio_signal" => input, "length" => length])?;
                let (shape, values) = outputs["outputs"].try_extract_tensor::<f32>()?;
                let (_, lengths) = outputs["encoded_lengths"].try_extract_tensor::<i64>()?;
                let (dim, len) = match shape[..] {
                    [1, dim, len] => (dim as usize, len as usize),
                    _ => return Err(MlError::Other(format!("encoder output {shape:?}"))),
                };
                let steps = (lengths.first().copied().unwrap_or(0).max(0) as usize).min(len);
                // [1, dim, len] → one row of `dim` values per frame.
                let mut rows = vec![0f32; steps * dim];
                for (d, channel) in values.chunks_exact(len).enumerate() {
                    for (t, &v) in channel[..steps].iter().enumerate() {
                        rows[t * dim + d] = v;
                    }
                }
                (rows, dim, steps)
            };
            decode(models.session(&self.joint)?, &encoded, dim, steps, vocab)
        })?;
        Ok(words(&tokens, &self.vocab))
    }
}

/// `"piece id"` per line, ids in order.
fn parse_vocab(text: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let (piece, id) = line.rsplit_once(' ')?;
        if id.parse::<usize>().ok()? != n {
            return None;
        }
        out.push(piece.to_owned());
    }
    (!out.is_empty()).then_some(out)
}

/// One decoded token: its vocabulary id and the encoder frames it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Token {
    id: usize,
    start: usize,
    end: usize,
}

/// Runs the decoder/joint network over `steps` encoder frames of `dim` values each.
fn decode(
    session: &mut Session,
    encoded: &[f32],
    dim: usize,
    steps: usize,
    vocab: usize,
) -> Result<Vec<Token>, MlError> {
    // `<blk>` is the last vocabulary entry; durations follow the token logits.
    let blank = vocab - 1;
    let state_shape = |name: &str| -> Result<Vec<usize>, MlError> {
        let input = session
            .inputs()
            .iter()
            .find(|i| i.name() == name)
            .ok_or_else(|| MlError::Other(format!("decoder has no {name}")))?;
        let shape = input
            .dtype()
            .tensor_shape()
            .ok_or_else(|| MlError::Other(format!("{name} is not a tensor")))?;
        // [layers, batch (dynamic), size]
        Ok(shape.iter().map(|&d| d.max(1) as usize).collect())
    };
    let shapes = [
        state_shape("input_states_1")?,
        state_shape("input_states_2")?,
    ];
    let zeros = shapes
        .clone()
        .map(|shape| vec![0f32; shape.iter().product()]);
    tdt_greedy(steps, blank, zeros, |t, last, [h, c]| {
        let frame = &encoded[t * dim..(t + 1) * dim];
        let outputs = session.run(ort::inputs![
            "encoder_outputs" => TensorRef::from_array_view(([1usize, dim, 1], frame))?,
            "targets" => Tensor::from_array(([1usize, 1], vec![last.unwrap_or(blank) as i32]))?,
            "target_length" => Tensor::from_array(([1usize], vec![1i32]))?,
            "input_states_1" => TensorRef::from_array_view((shapes[0].clone(), h.as_slice()))?,
            "input_states_2" => TensorRef::from_array_view((shapes[1].clone(), c.as_slice()))?,
        ])?;
        let (_, logits) = outputs["outputs"].try_extract_tensor::<f32>()?;
        if logits.len() <= vocab {
            return Err(MlError::Other("decoder output has no durations".into()));
        }
        let token = argmax(&logits[..vocab]);
        let duration = argmax(&logits[vocab..]);
        let state = ["output_states_1", "output_states_2"].map(|name| {
            outputs[name]
                .try_extract_tensor::<f32>()
                .map(|(_, v)| v.to_vec())
        });
        let [h, c] = state;
        Ok((token, duration, [h?, c?]))
    })
}

fn argmax(values: &[f32]) -> usize {
    let mut best = 0;
    for (i, &v) in values.iter().enumerate() {
        if v > values[best] {
            best = i;
        }
    }
    best
}

/// Greedy TDT decoding over `frames` encoder frames, as onnx-asr does it. `joint(t, last,
/// state)` scores frame `t` after the last emitted token and returns the best token, the
/// best duration (frames to advance) and the decoder state after that token, which is
/// kept only when the token isn't `blank`.
fn tdt_greedy<S>(
    frames: usize,
    blank: usize,
    mut state: S,
    mut joint: impl FnMut(usize, Option<usize>, &S) -> Result<(usize, usize, S), MlError>,
) -> Result<Vec<Token>, MlError> {
    let mut out: Vec<Token> = Vec::new();
    let (mut t, mut emitted) = (0, 0);
    while t < frames {
        let (token, duration, next) = joint(t, out.last().map(|tok| tok.id), &state)?;
        if token != blank {
            state = next;
            out.push(Token {
                id: token,
                start: t,
                end: (t + duration.max(1)).min(frames),
            });
            emitted += 1;
        }
        if duration > 0 {
            t += duration;
            emitted = 0;
        } else if token == blank || emitted == MAX_SYMBOLS {
            t += 1;
            emitted = 0;
        }
    }
    Ok(out)
}

/// Joins sentencepiece tokens into words (`▁` starts one). Punctuation stays on its word:
/// a closing mark the model put after a space joins the word before, an opening one the
/// word after. A word is timed by its spoken part, so a comma or full stop decoded during
/// the following pause doesn't stretch it over the pause.
fn words(tokens: &[Token], vocab: &[String]) -> Vec<Word> {
    struct Piece {
        text: String,
        start: usize,
        end: usize,
        spoken: Option<(usize, usize)>,
    }
    let mut pieces: Vec<Piece> = Vec::new();
    for token in tokens {
        let piece = vocab[token.id].as_str();
        if piece.starts_with('<') && piece.ends_with('>') {
            continue;
        }
        let (starts_word, text) = match piece.strip_prefix('▁') {
            Some(rest) => (true, rest),
            None => (false, piece),
        };
        if starts_word || pieces.is_empty() {
            pieces.push(Piece {
                text: String::new(),
                start: token.start,
                end: token.end,
                spoken: None,
            });
        }
        let word = pieces.last_mut().expect("pushed above");
        word.text.push_str(text);
        word.end = token.end;
        if text.chars().any(char::is_alphanumeric) {
            let from = word.spoken.map_or(token.start, |(s, _)| s);
            word.spoken = Some((from, token.end));
        }
    }
    let opening = |c: char| "¿¡([{«„“‘\"'".contains(c);
    let closing = |c: char| ".,;:!?…%)]}»”’\"'".contains(c);
    let mut out: Vec<Piece> = Vec::new();
    let mut prefix = String::new();
    for mut piece in pieces {
        if piece.text.is_empty() {
            continue;
        }
        if piece.spoken.is_none() {
            if let Some(last) = out.last_mut()
                && prefix.is_empty()
                && piece.text.chars().all(closing)
            {
                last.text.push_str(&piece.text);
                continue;
            }
            if piece.text.chars().all(opening) {
                prefix.push_str(&piece.text);
                continue;
            }
        }
        piece.text.insert_str(0, &std::mem::take(&mut prefix));
        out.push(piece);
    }
    if let Some(last) = out.last_mut() {
        last.text.push_str(&prefix);
    }
    out.into_iter()
        .map(|p| {
            let (start, end) = p.spoken.unwrap_or((p.start, p.end));
            Word::new(
                start as f64 * FRAME_SECONDS,
                end as f64 * FRAME_SECONDS,
                p.text,
            )
        })
        .collect()
}

/// NeMo's feature extraction: pre-emphasis, a centred 512-point FFT of 25 ms Hann windows
/// every 10 ms, 128 Slaney mel bands, a guarded logarithm, then each band normalized to zero
/// mean and unit variance over the audio. The float32 steps round as onnx-asr's NumPy code
/// does, so both give the same transcript.
struct Features {
    window: Vec<f64>,
    twiddles: Vec<(f64, f64)>,
    /// Non-zero span of each mel filter: first FFT bin and its weights.
    filters: Vec<(usize, &'static [f32])>,
}

impl Features {
    fn new() -> Self {
        // numpy.hanning (symmetric), centred in the FFT frame.
        let pad = (N_FFT - WINDOW) / 2;
        let mut window = vec![0f64; N_FFT];
        for n in 0..WINDOW {
            let phase = 2.0 * std::f64::consts::PI * n as f64 / (WINDOW - 1) as f64;
            window[pad + n] = 0.5 - 0.5 * phase.cos();
        }
        let twiddles = (0..N_FFT / 2)
            .map(|k| {
                let a = -2.0 * std::f64::consts::PI * k as f64 / N_FFT as f64;
                (a.cos(), a.sin())
            })
            .collect();
        let mut weights = FILTER_WEIGHTS.as_slice();
        let filters = FILTER_BANDS
            .iter()
            .map(|&(first, width)| {
                let (band, rest) = weights.split_at(usize::from(width));
                weights = rest;
                (usize::from(first), band)
            })
            .collect();
        Self {
            window,
            twiddles,
            filters,
        }
    }

    /// Features of `samples`, band-major (`N_MELS × frames`), the frame count, and how many
    /// of the frames hold audio (the encoder's input length).
    fn compute(&self, samples: &[f32]) -> (Vec<f32>, usize, usize) {
        let frames = samples.len() / HOP + 1;
        let valid = samples.len() / HOP;
        let pad = N_FFT / 2;
        let mut audio = vec![0f32; samples.len() + 2 * pad];
        let mut previous = 0.0;
        for (out, &s) in audio[pad..].iter_mut().zip(samples) {
            *out = s - PREEMPHASIS * previous;
            previous = s;
        }
        let mut mel = vec![0f32; N_MELS * frames];
        let (mut re, mut im) = ([0f64; N_FFT], [0f64; N_FFT]);
        let mut power = [0f32; N_FFT / 2 + 1];
        for f in 0..frames {
            let frame = &audio[f * HOP..f * HOP + N_FFT];
            for ((r, i), (&x, &w)) in re
                .iter_mut()
                .zip(im.iter_mut())
                .zip(frame.iter().zip(&self.window))
            {
                *r = f64::from(x) * w;
                *i = 0.0;
            }
            fft(&mut re, &mut im, &self.twiddles);
            for (k, p) in power.iter_mut().enumerate() {
                let magnitude = re[k].hypot(im[k]) as f32;
                *p = magnitude * magnitude;
            }
            for (m, (first, weights)) in self.filters.iter().enumerate() {
                // Fused multiply-adds in bin order, rounded the way onnx-asr's BLAS matmul
                // rounds them.
                let energy = weights
                    .iter()
                    .zip(&power[*first..])
                    .fold(0f32, |sum, (&w, &p)| p.mul_add(w, sum));
                mel[m * frames + f] = (energy + LOG_GUARD).ln();
            }
        }
        // In float32, summed frame by frame, as onnx-asr does.
        for band in mel.chunks_exact_mut(frames) {
            let (used, rest) = band.split_at_mut(valid);
            let n = valid as f32;
            let mean = used.iter().fold(0f32, |sum, &v| sum + v) / n;
            let var = used
                .iter()
                .fold(0f32, |sum, &v| sum + (v - mean) * (v - mean))
                / (n - 1.0);
            let scale = var.sqrt() + 1e-5;
            for v in used {
                *v = (*v - mean) / scale;
            }
            rest.fill(0.0);
        }
        (mel, frames, valid)
    }
}

// NeMo's 128-band Slaney mel filter bank for a 512-point FFT at 16 kHz, as onnx-asr ships it
// (`preprocessors/data/fbanks.npz`, array `nemo128`; https://github.com/istupakov/onnx-asr,
// MIT licence). Computing the bank here gives the same filters but different float32
// rounding, and the int8 encoder is sensitive enough to that to change punctuation.
// Each band lists its first FFT bin and width; FILTER_WEIGHTS holds the bands in order.
#[rustfmt::skip]
const FILTER_BANDS: [(u8, u8); 128] = [
    (1, 1), (1, 2), (2, 1), (3, 1), (3, 2), (4, 2), (5, 1), (6, 1),
    (6, 2), (7, 2), (8, 1), (9, 1), (9, 2), (10, 2), (11, 1), (12, 1),
    (12, 2), (13, 2), (14, 1), (15, 1), (15, 2), (16, 2), (17, 1), (18, 1),
    (18, 2), (19, 2), (20, 1), (21, 1), (21, 2), (22, 2), (23, 1), (24, 1),
    (24, 2), (25, 2), (26, 1), (27, 1), (27, 2), (28, 2), (29, 1), (30, 1),
    (30, 2), (31, 2), (32, 1), (33, 1), (33, 2), (34, 2), (35, 2), (36, 2),
    (37, 2), (38, 2), (39, 1), (40, 1), (40, 2), (41, 2), (42, 3), (43, 3),
    (45, 2), (46, 2), (47, 2), (48, 2), (49, 2), (50, 3), (51, 3), (53, 2),
    (54, 3), (55, 3), (57, 2), (58, 3), (59, 3), (61, 3), (62, 3), (64, 3),
    (65, 3), (67, 3), (68, 4), (70, 4), (72, 3), (74, 3), (75, 4), (77, 4),
    (79, 4), (81, 4), (83, 4), (85, 4), (87, 4), (89, 4), (91, 5), (93, 5),
    (96, 4), (98, 5), (100, 5), (103, 5), (105, 6), (108, 5), (111, 5), (113, 6),
    (116, 6), (119, 6), (122, 6), (125, 6), (128, 6), (131, 6), (134, 7), (137, 7),
    (141, 7), (144, 7), (148, 7), (151, 8), (155, 7), (159, 7), (162, 8), (166, 9),
    (170, 9), (175, 8), (179, 9), (183, 9), (188, 9), (192, 10), (197, 10), (202, 10),
    (207, 10), (212, 10), (217, 10), (222, 11), (227, 12), (233, 11), (239, 11), (244, 12),
];
#[rustfmt::skip]
const FILTER_WEIGHTS: [f32; 504] = [
    0.028377542,  0.014389009,  0.013988533,  0.028778018,  0.042366076,  4.004761e-4,
    0.027977066,  0.014789485,  0.013588057,  0.029178495,  0.0419656,    8.009522e-4,
    0.02757659,   0.0151899615, 0.013187581,  0.02957897,   0.041565124,  0.0012014282,
    0.027176114,  0.015590438,  0.012787105,  0.029979447,  0.041164648,  0.0016019044,
    0.026775638,  0.015990913,  0.012386628,  0.030379923,  0.04076417,   0.0020023806,
    0.026375161,  0.01639139,   0.011986152,  0.0307804,    0.040363695,  0.0024028565,
    0.025974685,  0.016791865,  0.011585677,  0.031180875,  0.03996322,   0.0028033326,
    0.02557421,   0.017192341,  0.011185201,  0.03158135,   0.039562743,  0.0032038088,
    0.025173733,  0.017592818,  0.010784725,  0.031981826,  0.039162267,  0.003604285,
    0.024773257,  0.017993294,  0.010384249,  0.032382302,  0.03876179,   0.004004761,
    0.02437278,   0.018320667,  0.01020261,   0.031611487,  0.038553886,  0.0016560329,
    0.028360637,  0.010670277,  0.01995563,   0.017961191,  0.013171294,  0.02369182,
    0.007852394,  0.028013183,  0.003855225,  0.031065052,  0.0010468618, 0.032976694,
    0.03252577,   6.4701104e-4, 0.030982306,  0.0013818006, 0.03026559,   0.0013279315,
    0.030283239,  8.534769e-4,  5.7514827e-4, 0.029303726,  0.00290606,   0.026582016,
    0.0054643885, 0.023383716,  0.008459588,  0.019775657,  0.011828544,  0.015819047,
    0.015513509,  0.011569872,  0.01946172,   0.007079255,  0.023625057,  0.0026274365,
    0.0023938038, 0.022891141,  0.00795073,   0.017088173,  0.013358973,  0.01121673,
    0.01881826,   6.4911996e-4, 0.005309565,  0.023045814,  0.0069843545, 0.01629734,
    0.013272314,  0.009608458,  0.019490287,  0.0037686168, 0.003001018,  0.018348109,
    0.010636676,  0.011118879,  0.017361937,  0.0030858822, 0.0040415493, 0.017977467,
    0.010326529,  0.010409237,  0.017366683,  0.0044033183, 0.0030486379, 0.015703142,
    0.011844541,  0.007962661,  0.019040477,  0.0072691003, 4.7297642e-4, 0.011963892,
    0.014769509,  0.0035523723, 0.0041880733, 0.015137954,  0.01130181,   6.12817e-4,
    0.007129859,  0.01756418,   0.0085606435, 0.009372984,  0.016181106,  0.0064749722,
    0.0015116623, 0.010986541,  0.014228215,  0.004979082,  0.0030056674, 0.012034435,
    0.012825884,  0.0040122336, 0.0039720554, 0.012575715,  0.011917005,  0.0035183341,
    0.004466338,  0.012664906,  0.01144886,   0.0034456288, 0.0045397505, 0.012352299,
    0.01137282,   0.0037464104, 0.004239538,  0.011684244,  0.011644078,  0.0043767486,
    0.0036092235, 0.010703404,  0.012221392,  0.0052962345, 0.0026888547, 0.009449015,
    0.013066837,  0.0064677414, 0.0015152441, 0.007957112,  0.014145586,  0.0078572,
    0.0015688139, 1.2218716e-4, 0.006260748,  0.012399308,  0.009433388,  0.003441082,
    0.0043902043, 0.010239739,  0.011167733,  0.0054575675, 0.0023731797, 0.007947297,
    0.013034129,  0.0075928187, 0.0021515088, 2.3497004e-4, 0.0055466373, 0.010858304,
    0.009823646,  0.0046385336, 0.003060214,  0.0081217885, 0.012128961,  0.0071879826,
    0.0022470036, 5.084349e-4,  0.005331692,  0.010154949,  0.009781282,  0.0050729434,
    3.6460397e-4, 0.0025059693, 0.0071021295, 0.01169829,   0.00791499,   0.0034283365,
    0.0040405965, 0.008420353,  0.010758519,  0.0064831143, 0.0022077088, 9.844595e-4,
    0.0051580006, 0.009331541,  0.009516308,  0.005442205,  0.0013681013, 0.001923397,
    0.0059004324, 0.0098774675, 0.008634379,  0.0047520995, 8.6981995e-4, 0.0025171568,
    0.0063069384, 0.01009672,   0.008075194,  0.0043757064, 6.762189e-4,  0.0028022276,
    0.0064135725, 0.010024917,  0.0078041027, 0.0042788005, 7.5349835e-4, 0.0028122822,
    0.0062535917, 0.009694901,  0.00778915,   0.0044298316, 0.001070514,  0.0025783663,
    0.0058576465, 0.009136926,  0.008000895,  0.004799747,  0.001598598,  0.002129074,
    0.0052539534, 0.008378833,  0.008412247,  0.005361819,  0.0023113922, 0.0014907127,
    0.0044684615, 0.00744621,   0.008998293,  0.0060914913, 0.0031846897, 2.778881e-4,
    6.874594e-4,  0.0035250045, 0.00636255,   0.009200095,  0.0069662277, 0.004196289,
    0.00142635,   0.0024454482, 0.005149391,  0.007853334,  0.007965373,  0.0053258534,
    0.0026863334, 4.6813497e-5, 0.0012498229, 0.0038264545, 0.006403086,  0.008979717,
    0.0065547833, 0.004039542,  0.0015243003, 0.0024117676, 0.004867082,  0.007322396,
    0.007866095,  0.0054692803, 0.0030724655, 6.756509e-4,  9.217858e-4,  0.0032614947,
    0.0056012035, 0.007940913,  0.006960341,  0.004676377,  0.002392413,  1.0844924e-4,
    0.0016010479, 0.0038305947, 0.0060601416, 0.008289688,  0.0063224705, 0.004146044,
    0.0019696178, 0.0020236908, 0.004148262,  0.006272834,  0.0079984525, 0.0059245005,
    0.0038505483, 0.0017765962, 1.9237598e-4, 0.002216915,  0.004241454,  0.0062659928,
    0.007716905,  0.005740602,  0.003764299,  0.001787996,  2.7660435e-4, 0.0022058205,
    0.004135037,  0.006064253,  0.007630208,  0.005746957,  0.0038637053, 0.0019804542,
    9.720283e-5,  1.7516538e-4, 0.0020135469, 0.0038519285, 0.00569031,   0.0075286916,
    0.0059216237, 0.004127043,  0.002332462,  5.3788116e-4, 0.0016614045, 0.0034132283,
    0.005165052,  0.006916876,  0.006244412,  0.0045343265, 0.002824241,  0.0011141557,
    0.0011689977, 0.0028383392, 0.004507681,  0.006177022,  0.006696761,  0.005067193,
    0.0034376248, 0.0018080564, 1.7848812e-4, 5.543412e-4,  0.0021450839, 0.0037358266,
    0.0053265695, 0.0069173123, 0.0057087895, 0.0041559474, 0.0026031053, 0.0010502631,
    0.0013498128, 0.0028656577, 0.004381502,  0.005897347,  0.006443671,  0.0049639423,
    0.0034842135, 0.0020044846, 5.247561e-4,  4.6750545e-4, 0.0019119786, 0.0033564519,
    0.004800925,  0.006245398,  0.0058476427, 0.004437585,  0.0030275274, 0.0016174696,
    2.0741203e-4, 8.883274e-4,  0.0022647895, 0.0036412515, 0.0050177136, 0.006394176,
    0.0054506254, 0.0041069584, 0.0027632914, 0.0014196245, 7.5957636e-5, 0.0011187159,
    0.0024303691, 0.0037420222, 0.0050536753, 0.0063653286, 0.0052314554, 0.0039510536,
    0.0026706513, 0.0013902491, 1.0984701e-4, 0.0011792389, 0.0024291347, 0.0036790303,
    0.004928926,  0.006178822,  0.0051706103, 0.0039504943, 0.0027303782, 0.0015102623,
    2.9014613e-4, 0.001088865,  0.002279911,  0.0034709568, 0.004662003,  0.005853049,
    0.0052500986, 0.00408743,   0.0029247615, 0.001762093,  5.994245e-4,  8.650696e-4,
    0.0020000369, 0.0031350038, 0.004269971,  0.0054049385, 0.0054533565, 0.004345431,
    0.003237505,  0.0021295792, 0.0010216534, 5.239366e-4,  0.0016054653, 0.0026869942,
    0.0037685228, 0.0048500514, 0.005765153,  0.0047093923, 0.0036536318, 0.0025978712,
    0.0015421107, 4.8635007e-4, 8.0251666e-5, 0.001110858,  0.0021414645, 0.0031720707,
    0.004202677,  0.0052332836, 0.0051654456, 0.0041593937, 0.0031533425, 0.002147291,
    0.0011412395, 1.35188e-4,   5.296727e-4,  0.0015117544, 0.002493836,  0.0034759177,
    0.0044579995, 0.005440081,  0.004742188,  0.0037835052, 0.0028248222, 0.0018661394,
    9.0745644e-4, 8.1008807e-4, 0.0017459297, 0.0026817713, 0.0036176129, 0.0045534545,
    0.0053904755, 0.004476931,  0.0035633866, 0.002649842,  0.0017362974, 8.227529e-4,
    4.765147e-5,  9.394302e-4,  0.0018312089, 0.0027229877, 0.0036147665, 0.004506545,
    0.005223179,  0.004352647,  0.0034821155, 0.002611584,  0.0017410525, 8.70521e-4,
];

/// In-place iterative radix-2 FFT of `N_FFT` points.
fn fft(re: &mut [f64; N_FFT], im: &mut [f64; N_FFT], twiddles: &[(f64, f64)]) {
    let bits = N_FFT.trailing_zeros();
    for i in 0..N_FFT {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if j > i {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= N_FFT {
        let half = len / 2;
        let stride = N_FFT / len;
        for start in (0..N_FFT).step_by(len) {
            for k in 0..half {
                let (wr, wi) = twiddles[k * stride];
                let (a, b) = (start + k, start + k + half);
                let xr = re[b] * wr - im[b] * wi;
                let xi = re[b] * wi + im[b] * wr;
                re[b] = re[a] - xr;
                im[b] = im[a] - xi;
                re[a] += xr;
                im[a] += xi;
            }
        }
        len *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vocab(pieces: &[&str]) -> Vec<String> {
        pieces.iter().map(|p| p.to_string()).collect()
    }

    fn tok(id: usize, start: usize, end: usize) -> Token {
        Token { id, start, end }
    }

    #[test]
    fn fft_matches_a_direct_transform() {
        let signal: Vec<f64> = (0..N_FFT)
            .map(|n| ((n * 7919) % 101) as f64 / 50.0 - 1.0)
            .collect();
        let (mut re, mut im) = ([0f64; N_FFT], [0f64; N_FFT]);
        re.copy_from_slice(&signal);
        fft(&mut re, &mut im, &Features::new().twiddles);
        for k in [0, 1, 17, 128, 255, 256] {
            let (mut dr, mut di) = (0.0, 0.0);
            for (n, &x) in signal.iter().enumerate() {
                let a = -2.0 * std::f64::consts::PI * (k * n) as f64 / N_FFT as f64;
                dr += x * a.cos();
                di += x * a.sin();
            }
            assert!(
                (re[k] - dr).abs() < 1e-9 && (im[k] - di).abs() < 1e-9,
                "bin {k}"
            );
        }
    }

    #[test]
    fn features_are_normalized_per_band() {
        // Two seconds of noise fading in, so every band varies.
        let mut seed = 12345u32;
        let samples: Vec<f32> = (0..32_000)
            .map(|n| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (seed >> 8) as f32 / (1 << 23) as f32 - 1.0;
                noise * (0.01 + n as f32 / 32_000.0)
            })
            .collect();
        let (mel, frames, valid) = Features::new().compute(&samples);
        assert_eq!((frames, valid), (201, 200));
        assert_eq!(mel.len(), N_MELS * frames);
        for band in mel.chunks_exact(frames) {
            let n = valid as f64;
            let mean = band[..valid].iter().map(|&v| f64::from(v)).sum::<f64>() / n;
            let var = band[..valid]
                .iter()
                .map(|&v| (f64::from(v) - mean).powi(2))
                .sum::<f64>()
                / (n - 1.0);
            assert!(
                mean.abs() < 1e-4 && (var - 1.0).abs() < 1e-3,
                "{mean} {var}"
            );
            assert_eq!(band[valid], 0.0, "the frame past the audio is empty");
        }
    }

    #[test]
    fn filters_are_the_slaney_mel_bank() {
        let bins = N_FFT / 2 + 1;
        let bank = crate::captions::mel_filters(N_FFT, N_MELS);
        let filters = Features::new().filters;
        assert_eq!(filters.len(), N_MELS);
        for (m, (row, (first, weights))) in bank.chunks_exact(bins).zip(filters).enumerate() {
            for (bin, &expected) in row.iter().enumerate() {
                let i = bin.checked_sub(first);
                let weight = i.and_then(|i| weights.get(i)).copied().unwrap_or(0.0);
                assert!((weight - expected).abs() < 1e-7, "band {m} bin {bin}");
                assert_eq!(weight == 0.0, expected == 0.0, "band {m} bin {bin}");
            }
        }
    }

    #[test]
    fn features_put_tones_in_their_mel_bands() {
        // One second at 500 Hz, then one at 3 kHz.
        let samples: Vec<f32> = (0..32_000)
            .map(|n| {
                let hz = if n < 16_000 { 500.0 } else { 3000.0 };
                0.5 * (2.0 * std::f32::consts::PI * hz * n as f32 / 16_000.0).sin()
            })
            .collect();
        let features = Features::new();
        let (mel, frames, _) = features.compute(&samples);
        let band = |hz: usize| {
            let bin = hz * N_FFT / 16_000;
            let weight = |m: usize| {
                let (first, weights) = features.filters[m];
                let i = bin.checked_sub(first);
                i.and_then(|i| weights.get(i)).copied().unwrap_or(0.0)
            };
            (0..N_MELS)
                .max_by(|&a, &b| weight(a).total_cmp(&weight(b)))
                .unwrap()
        };
        let at = |m: usize, f: usize| mel[m * frames + f];
        let (low, high) = (band(500), band(3000));
        assert!(low < high);
        assert!(at(low, 50) > 0.5 && at(low, 150) < -0.5);
        assert!(at(high, 50) < -0.5 && at(high, 150) > 0.5);
    }

    #[test]
    fn tdt_follows_durations_and_keeps_state_for_tokens_only() {
        const BLANK: usize = 9;
        // Per frame: what the fake joint answers after the last token.
        let script = |t: usize, last: Option<usize>| match (t, last) {
            (0, None) => (1, 0),    // token on frame 0, stay
            (0, Some(1)) => (2, 2), // second token, jump two frames
            (2, _) => (BLANK, 0),   // nothing: blank moves one frame
            (3, Some(2)) => (3, 4), // token with a long duration past the end
            _ => (BLANK, 1),
        };
        let mut seen = Vec::new();
        let tokens = tdt_greedy(5, BLANK, 0usize, |t, last, &state| {
            seen.push((t, state));
            let (token, duration) = script(t, last);
            Ok((token, duration, state + 1))
        })
        .unwrap();
        assert_eq!(tokens, vec![tok(1, 0, 1), tok(2, 0, 2), tok(3, 3, 5)]);
        // The state advances only after emitted tokens (blank's state is dropped).
        assert_eq!(seen, vec![(0, 0), (0, 1), (2, 2), (3, 2)]);
    }

    #[test]
    fn tdt_moves_on_after_too_many_tokens_on_one_frame() {
        let tokens = tdt_greedy(2, 0, (), |_, _, _| Ok((5, 0, ()))).unwrap();
        assert_eq!(tokens.len(), 2 * MAX_SYMBOLS);
        assert!(
            tokens[..MAX_SYMBOLS]
                .iter()
                .all(|t| t.start == 0 && t.end == 1)
        );
        assert!(tokens[MAX_SYMBOLS..].iter().all(|t| t.start == 1));
    }

    #[test]
    fn tokens_join_into_words_with_punctuation() {
        let v = vocab(&[
            "<unk>", "▁And", "▁so", ",", "▁Amer", "ic", "ans", ".", "▁", "▁¿", "▁Qué", "?", "▁-",
            "▁20", "<blk>",
        ]);
        let tokens = [
            tok(1, 3, 7),
            tok(2, 7, 11),
            tok(3, 14, 15), // comma decoded in the pause
            tok(0, 15, 16), // <unk> is dropped
            tok(4, 21, 25),
            tok(5, 25, 29),
            tok(6, 29, 33),
            tok(8, 35, 36), // lone word start …
            tok(7, 36, 37), // … with a full stop joins the word before
            tok(9, 40, 41), // opening mark on its own joins the word after
            tok(10, 42, 45),
            tok(11, 45, 46),
            tok(12, 50, 51),
            tok(13, 52, 55),
        ];
        let words = words(&tokens, &v);
        let text: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(text, ["And", "so,", "Americans.", "¿Qué?", "-", "20"]);
        let at = |i: usize| (words[i].start / FRAME_SECONDS, words[i].end / FRAME_SECONDS);
        let near =
            |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9;
        // Timed by the spoken tokens only.
        assert!(near(at(1), (7.0, 11.0)), "{:?}", at(1));
        assert!(near(at(2), (21.0, 33.0)), "{:?}", at(2));
        assert!(near(at(3), (42.0, 45.0)), "{:?}", at(3));
        assert!(near(at(4), (50.0, 51.0)), "{:?}", at(4));
    }

    /// The JFK sample (11 s) read whole gives the words and frames of onnx-asr 0.12 with the
    /// same export (`load_model("nemo-parakeet-tdt-0.6b-v3", dir, quantization="int8")`),
    /// grouped into words as above. onnx-asr ran on ONNX Runtime 1.32, so point
    /// `ORT_DYLIB_PATH` at that release: the int8 kernels round differently between releases,
    /// and with 1.23 the output has a comma after "so" and the second "what" two frames later.
    #[test]
    #[ignore = "needs the Parakeet model, ONNX Runtime 1.32 and SNAPTERN_SPEECH_WAV=jfk.wav"]
    fn matches_the_reference_decoder() {
        let Some(path) = std::env::var_os("SNAPTERN_SPEECH_WAV") else {
            return;
        };
        let data = std::fs::read(path).unwrap();
        // 16-bit PCM after the "data" chunk header.
        let at = data.windows(4).position(|w| w == b"data").unwrap() + 8;
        let samples: Vec<f32> = data[at..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
            .collect();
        let started = std::time::Instant::now();
        let words = Parakeet::load().unwrap().transcribe(&samples).unwrap();
        eprintln!("{words:?} in {:?}", started.elapsed());
        let expected = [
            ("And", 3, 7),
            ("so", 7, 11),
            ("my", 12, 15),
            ("fellow", 15, 21),
            ("Americans,", 21, 33),
            ("ask", 41, 49),
            ("not", 49, 52),
            ("what", 64, 67),
            ("your", 70, 74),
            ("country", 74, 81),
            ("can", 81, 84),
            ("do", 84, 88),
            ("for", 88, 92),
            ("you.", 92, 96),
            ("Ask", 101, 108),
            ("what", 108, 111),
            ("you", 111, 115),
            ("can", 115, 118),
            ("do", 118, 121),
            ("for", 121, 123),
            ("your", 123, 126),
            ("country.", 126, 132),
        ];
        let found: Vec<(&str, f64, f64)> = words
            .iter()
            .map(|w| {
                (
                    w.text.as_str(),
                    w.start / FRAME_SECONDS,
                    w.end / FRAME_SECONDS,
                )
            })
            .collect();
        assert_eq!(found.len(), expected.len(), "{found:?}");
        for (got, want) in found.iter().zip(expected) {
            assert_eq!(got.0, want.0, "{found:?}");
            assert!((got.1 - want.1 as f64).abs() < 1e-6, "{got:?} vs {want:?}");
            assert!((got.2 - want.2 as f64).abs() < 1e-6, "{got:?} vs {want:?}");
        }
    }

    #[test]
    fn parses_the_vocabulary_in_id_order() {
        let v = parse_vocab("<unk> 0\n▁the 1\n, 2\n<blk> 3\n").unwrap();
        assert_eq!(v, ["<unk>", "▁the", ",", "<blk>"]);
        assert!(parse_vocab("a 0\nb 2\n").is_none());
        assert!(parse_vocab("").is_none());
    }
}
