use crate::{
    MlError, TextLine,
    detection::{self, Crop},
    layout::reading_order,
    runtime,
};
use image::RgbaImage;
use ort::{session::Session, value::Tensor};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct OcrOptions {
    /// Language tags or model names, e.g. latin, en, sk, zh, ja or ko.
    pub languages: Vec<String>,
}

impl Default for OcrOptions {
    fn default() -> Self {
        Self {
            languages: vec!["latin".into()],
        }
    }
}

fn recognizers(options: &OcrOptions) -> Result<Vec<(PathBuf, PathBuf)>, MlError> {
    let mut wanted = Vec::new();
    for lang in &options.languages {
        let lower = lang.to_lowercase();
        let model = match lower.split(['-', '_']).next().unwrap_or("") {
            "zh" | "ja" | "ch" | "chinese" | "japan" | "japanese" | "cjk" => "chinese",
            "ko" | "kr" | "korean" => "korean",
            "en" | "english" => "english",
            _ => "latin",
        };
        if !wanted.contains(&model) {
            wanted.push(model);
        }
    }
    if wanted.is_empty() {
        wanted.push("latin");
    }
    // Latin already includes English. Avoid a second pass for the standard app settings.
    if wanted.contains(&"latin") && runtime::recognizer("latin").is_some() {
        wanted.retain(|&name| name != "english");
    }
    let mut paths: Vec<_> = wanted
        .iter()
        .filter_map(|name| runtime::recognizer(name))
        .collect();
    if paths.is_empty() && wanted.contains(&"latin") {
        paths.extend(runtime::recognizer("english"));
    }
    if paths.is_empty() {
        return Err(MlError::ModelMissing(wanted.join(", ")));
    }
    Ok(paths)
}

pub fn recognize_text_with(
    image: &RgbaImage,
    options: &OcrOptions,
) -> Result<Vec<TextLine>, MlError> {
    if image.is_empty() {
        return Ok(Vec::new());
    }
    let detector = runtime::model("det.onnx")?;
    let recognizers = recognizers(options)?;
    runtime::with_models(|models| {
        let mut crops = detection::detect(models.session(&detector)?, image)?;
        if crops.is_empty() {
            return Ok(Vec::new());
        }
        // Similar aspect ratios in each batch reduce padding and convolution work.
        crops.sort_by_key(|crop| crop.width_at(48));
        let mut lines: Vec<_> = crops
            .iter()
            .map(|crop| TextLine {
                text: String::new(),
                bbox: crop.bbox,
                confidence: 0.,
            })
            .collect();
        for (model, dict) in &recognizers {
            let dictionary = models.dictionary(dict)?;
            let session = models.session(model)?;
            recognize_crops(session, &dictionary, image, &crops, &mut lines)?;
        }
        lines.retain(|line| line.confidence >= 0.5 && !line.text.trim().is_empty());
        reading_order(&mut lines);
        Ok(lines)
    })
}

fn recognize_crops(
    session: &mut Session,
    dict: &[String],
    image: &RgbaImage,
    crops: &[Crop],
    lines: &mut [TextLine],
) -> Result<(), MlError> {
    const HEIGHT: usize = 48;
    // CJK has 18K classes per timestep. Limit batch width as well as count.
    let mut start = 0;
    while start < crops.len() {
        let mut end = start + 1;
        while end < crops.len()
            && end - start < 6
            && (end - start + 1) * crops[end].width_at(HEIGHT) <= 4096
        {
            end += 1;
        }
        let batch = &crops[start..end];
        let width = batch
            .last()
            .unwrap()
            .width_at(HEIGHT)
            .max(32)
            .next_multiple_of(8);
        let sample = 3 * HEIGHT * width;
        let mut data = vec![0.; sample * batch.len()];
        for (crop, dest) in batch.iter().zip(data.chunks_exact_mut(sample)) {
            crop.write(image, dest, width, HEIGHT);
        }
        let input = Tensor::from_array(([batch.len(), 3, HEIGHT, width], data))?;
        let outputs = session.run(ort::inputs![input])?;
        let (shape, scores) = outputs[0].try_extract_tensor::<f32>()?;
        let &[n, steps, classes] = &shape[..] else {
            return Err(MlError::Other(format!("unexpected CTC output {shape:?}")));
        };
        if n != batch.len() as i64 || steps <= 0 || classes != dict.len() as i64 {
            return Err(MlError::Other(format!(
                "CTC output {shape:?} incompatible with batch {} and dictionary {}",
                batch.len(),
                dict.len()
            )));
        }
        for (line, probs) in lines[start..end]
            .iter_mut()
            .zip(scores.chunks_exact(steps as usize * dict.len()))
        {
            let (text, confidence) = decode(probs, dict);
            if confidence > line.confidence && !text.trim().is_empty() {
                line.text = text;
                line.confidence = confidence;
            }
        }
        start = end;
    }
    Ok(())
}

fn decode(scores: &[f32], dict: &[String]) -> (String, f32) {
    let (mut text, mut prev, mut sum, mut count) = (String::new(), 0, 0., 0u32);
    for row in scores.chunks_exact(dict.len()) {
        let (index, &score) = row
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .unwrap();
        if index != 0 && index != prev {
            text.push_str(&dict[index]);
            sum += score;
            count += 1;
        }
        prev = index;
    }
    (text, sum / count.max(1) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ctc_blank_and_repeats() {
        let dict = ["", "á", "č", " "].map(String::from);
        let scores = [1, 1, 0, 1, 3, 2]
            .map(|i| {
                let mut p = [0.03; 4];
                p[i] = 0.91;
                p
            })
            .concat();
        let (text, score) = decode(&scores, &dict);
        assert_eq!(text, "áá č");
        assert!((score - 0.91).abs() < 0.001);
        assert_eq!(decode(&[1., 0., 0., 0.], &dict), (String::new(), 0.));
    }
}
