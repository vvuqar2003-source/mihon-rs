//! PP-OCRv5 text recognition (ONNX) with a greedy CTC decoder.

use image::imageops::FilterType;
use image::RgbImage;
use ndarray::Array4;
use ort::session::Session;
use ort::value::{Tensor, TensorValueType};

pub struct Recognizer {
    session: Session,
    charset: Vec<String>,
}

impl Recognizer {
    pub fn new(model: &str, dict: &str, device: crate::accel::Device) -> ort::Result<Self> {
        let session = crate::accel::build_session(model, device)?;
        let text = std::fs::read_to_string(dict)
            .map_err(|e| ort::Error::new(format!("{dict}: {e}")))?;
        let charset: Vec<String> = text.lines().map(|l| l.to_string()).collect();
        Ok(Self { session, charset })
    }

    /// Recognise a batch of line crops, returning one string per crop.
    pub fn recognize(&mut self, crops: &[RgbImage]) -> ort::Result<Vec<String>> {
        let mut results = vec![String::new(); crops.len()];
        if crops.is_empty() {
            return Ok(results);
        }

        // Bucket crops by padded recognition width to minimise padding waste.
        let mut buckets: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
        for (i, c) in crops.iter().enumerate() {
            buckets.entry(target_width(c)).or_default().push(i);
        }

        let mut all_inputs: Vec<(usize, Array4<f32>, Vec<usize>)> = Vec::new();
        for (target_w, idxs) in &buckets {
            let tw = *target_w;
            let n = idxs.len();
            let mut data = vec![0f32; n * 3 * 48 * tw];
            for (bi, &ci) in idxs.iter().enumerate() {
                let norm = preprocess(&crops[ci], tw);
                let base = bi * 3 * 48 * tw;
                data[base..base + 3 * 48 * tw].copy_from_slice(&norm);
            }
            let arr = Array4::from_shape_vec((n, 3, 48, tw), data).unwrap();
            all_inputs.push((tw, arr, idxs.clone()));
        }

        for (_tw, arr, idxs) in all_inputs {
            let tensor = Tensor::from_array(arr)?;
            let outputs = self.session.run(ort::inputs!["x" => tensor])?;
            let logits_ref = outputs[0].downcast_ref::<TensorValueType<f32>>()?;
            let logits = logits_ref.try_extract_array::<f32>()?;
            // Expected (N, T, C); some models return (N, C, T). The class count is
            // known from the dictionary, so pick the axis by that instead of guessing
            // from dimensions (long text lines make T > C, which broke the old guess).
            let shape = logits.shape();
            let dict_len = self.charset.len();
            let unexpected =
                || ort::Error::new(format!("unexpected logits shape {shape:?} (dict {dict_len})"));
            if shape.len() != 3 {
                return Err(unexpected());
            }
            let is_class_axis = |n: usize| n == dict_len + 1 || n == dict_len + 2;
            let (t_len, c_len, transposed) = if is_class_axis(shape[2]) {
                (shape[1], shape[2], false)
            } else if is_class_axis(shape[1]) {
                (shape[2], shape[1], true)
            } else {
                return Err(unexpected());
            };
            for (bi, &ci) in idxs.iter().enumerate() {
                let mut row = vec![0f32; t_len * c_len];
                for t in 0..t_len {
                    for c in 0..c_len {
                        row[t * c_len + c] = if transposed {
                            logits[[bi, c, t]]
                        } else {
                            logits[[bi, t, c]]
                        };
                    }
                }
                results[ci] = ctc_decode(&self.charset, &row, t_len, c_len);
            }
        }
        Ok(results)
    }
}

fn ctc_decode(charset: &[String], logits: &[f32], t_len: usize, c_len: usize) -> String {
        let dict_len = charset.len();
        // vocabulary: blank(0) + dict + optional space
        let vocab = |i: usize| -> Option<&str> {
            if i == 0 {
                None
            } else if i <= dict_len {
                Some(charset[i - 1].as_str())
            } else if c_len == dict_len + 2 && i == dict_len + 1 {
                Some(" ")
            } else {
                None
            }
        };
        let mut out = String::new();
        let mut last = usize::MAX;
        for t in 0..t_len {
            let base = t * c_len;
            let mut best = 0usize;
            let mut best_v = f32::MIN;
            for c in 0..c_len {
                let v = logits[base + c];
                if v > best_v {
                    best_v = v;
                    best = c;
                }
            }
            if best != 0 && best != last {
                if let Some(s) = vocab(best) {
                    if !s.is_empty() && !s.chars().any(|ch| (ch as u32) < 32) {
                        out.push_str(s);
                    }
                }
            }
            last = best;
        }
        out
}

fn target_width(img: &RgbImage) -> usize {
    let (w, h) = img.dimensions();
    let ratio = w as f32 / h.max(1) as f32;
    let target = (48.0 * ratio).ceil() as usize;
    320.max(target)
}

fn preprocess(img: &RgbImage, target_w: usize) -> Vec<f32> {
    let (w, h) = img.dimensions();
    let ratio = w as f32 / h.max(1) as f32;
    let resized_w = ((48.0 * ratio).ceil() as usize).min(target_w).max(1);
    let resized = image::imageops::resize(img, resized_w as u32, 48, FilterType::Triangle);
    let mut out = vec![0f32; 3 * 48 * target_w];
    for y in 0..48usize {
        for x in 0..resized_w {
            let p = resized.get_pixel(x as u32, y as u32).0;
            // RGB -> BGR to match the PaddleOCR models.
            let idx = y * target_w + x;
            out[idx] = (p[2] as f32 / 255.0 - 0.5) / 0.5;
            out[48 * target_w + idx] = (p[1] as f32 / 255.0 - 0.5) / 0.5;
            out[2 * 48 * target_w + idx] = (p[0] as f32 / 255.0 - 0.5) / 0.5;
        }
    }
    out
}

pub fn is_no_space_lang(code: &str) -> bool {
    let c = code.to_ascii_lowercase();
    c.starts_with("ja") || c.starts_with("zh") || c.starts_with("ch")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_recognition_is_an_error_not_empty_text() {
        let model = crate::accel::unusable_model("ocr");
        let dict = format!("{model}.txt");
        std::fs::write(&dict, "a\nb\n").unwrap();
        let mut ocr = Recognizer::new(&model, &dict, crate::Device::Cpu).unwrap();
        assert!(ocr.recognize(&[]).unwrap().is_empty());
        assert!(ocr.recognize(&[RgbImage::new(60, 20)]).is_err());
        assert!(Recognizer::new(&model, "missing.txt", crate::Device::Cpu).is_err());
        for file in [&model, &dict] {
            let _ = std::fs::remove_file(file);
        }
    }
}
