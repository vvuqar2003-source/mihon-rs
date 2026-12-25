//! AOT-GAN inpainting (ONNX) used to erase the original text.

use image::imageops::FilterType;
use image::RgbImage;
use ndarray::Array4;
use ort::session::Session;
use ort::value::{Tensor, TensorValueType};

pub struct Inpainter {
    session: Session,
}

impl Inpainter {
    pub fn new(path: &str, device: crate::accel::Device) -> ort::Result<Self> {
        let session = crate::accel::build_session(path, device)?;
        Ok(Self { session })
    }

    /// Inpaint `img` where `mask` (0/255, same dimensions) is set.
    ///
    /// Large images (e.g. webtoon strips) are processed tile by tile at native
    /// resolution so AOT never has to downscale the whole page to 1024px.
    pub fn inpaint(&mut self, img: &RgbImage, mask: &[u8]) -> ort::Result<RgbImage> {
        const MAX: u32 = 1024;
        const OVERLAP: u32 = 64;
        let (w, h) = img.dimensions();
        if w <= MAX && h <= MAX {
            return self.inpaint_region(img, mask);
        }
        let core = MAX - 2 * OVERLAP;
        let mut out = img.clone();
        let mut y0 = 0u32;
        while y0 < h {
            let y1 = (y0 + core).min(h);
            let mut x0 = 0u32;
            while x0 < w {
                let x1 = (x0 + core).min(w);
                let core_has_mask = (y0..y1).any(|y| {
                    let row = y as usize * w as usize;
                    (x0..x1).any(|x| mask[row + x as usize] > 0)
                });
                if !core_has_mask {
                    x0 = x1;
                    continue;
                }
                let px0 = x0.saturating_sub(OVERLAP);
                let py0 = y0.saturating_sub(OVERLAP);
                let px1 = (x1 + OVERLAP).min(w);
                let py1 = (y1 + OVERLAP).min(h);
                let (rw, rh) = (px1 - px0, py1 - py0);
                let mut sub = RgbImage::new(rw, rh);
                let mut sub_mask = vec![0u8; (rw * rh) as usize];
                for y in 0..rh {
                    for x in 0..rw {
                        sub.put_pixel(x, y, *img.get_pixel(px0 + x, py0 + y));
                        sub_mask[(y * rw + x) as usize] = mask[((py0 + y) * w + (px0 + x)) as usize];
                    }
                }
                let clean = self.inpaint_region(&sub, &sub_mask)?;
                for y in y0..y1 {
                    for x in x0..x1 {
                        if mask[(y * w + x) as usize] > 0 {
                            out.put_pixel(x, y, *clean.get_pixel(x - px0, y - py0));
                        }
                    }
                }
                x0 = x1;
            }
            y0 = y1;
        }
        Ok(out)
    }

    /// Inpaint a single region that fits within the model's working size.
    fn inpaint_region(&mut self, img: &RgbImage, mask: &[u8]) -> ort::Result<RgbImage> {
        let (w, h) = img.dimensions();
        let max_size = 1024u32;
        let (rw, rh) = if w.max(h) > max_size {
            let scale = max_size as f32 / w.max(h) as f32;
            (((w as f32 * scale).round() as u32).max(1), ((h as f32 * scale).round() as u32).max(1))
        } else {
            (w, h)
        };

        let img_r = if (rw, rh) != (w, h) {
            image::imageops::resize(img, rw, rh, FilterType::Triangle)
        } else {
            img.clone()
        };
        let mask_u8 = image::GrayImage::from_raw(w, h, mask.to_vec()).unwrap();
        let mask_r = if (rw, rh) != (w, h) {
            image::imageops::resize(&mask_u8, rw, rh, FilterType::Triangle)
        } else {
            mask_u8
        };

        // AOT is a convolutional network with several /2 stages: it needs a
        // multiple-of-8 input (and at least 128px so reflection padding inside
        // the graph stays valid). Pad symmetrically like the upstream pipeline
        // and crop the result back instead of feeding an odd size and resizing
        // the smaller output (which shifts/blurs the whole inpainted area).
        let pad_w = (((rw + 7) / 8) * 8).max(128) as usize;
        let pad_h = (((rh + 7) / 8) * 8).max(128) as usize;
        let mirror = |i: usize, n: usize| -> usize {
            if n <= 1 {
                return 0;
            }
            let m = i % (2 * n);
            if m < n {
                m
            } else {
                2 * n - 1 - m
            }
        };

        let hw = pad_h * pad_w;
        let mut img_data = vec![0f32; 3 * hw];
        let mut mask_data = vec![0f32; hw];
        for y in 0..pad_h {
            let sy = mirror(y, rh as usize) as u32;
            for x in 0..pad_w {
                let sx = mirror(x, rw as usize) as u32;
                let idx = y * pad_w + x;
                let p = img_r.get_pixel(sx, sy).0;
                img_data[idx] = p[0] as f32 / 127.5 - 1.0;
                img_data[hw + idx] = p[1] as f32 / 127.5 - 1.0;
                img_data[2 * hw + idx] = p[2] as f32 / 127.5 - 1.0;
                let m = if mask_r.get_pixel(sx, sy).0[0] > 0 { 1.0 } else { 0.0 };
                mask_data[idx] = m;
                img_data[idx] *= 1.0 - m;
                img_data[hw + idx] *= 1.0 - m;
                img_data[2 * hw + idx] *= 1.0 - m;
            }
        }

        let image_t = Array4::from_shape_vec((1, 3, pad_h, pad_w), img_data).unwrap();
        let mask_t = Array4::from_shape_vec((1, 1, pad_h, pad_w), mask_data).unwrap();
        let image_t = Tensor::from_array(image_t)?;
        let mask_t = Tensor::from_array(mask_t)?;
        let outputs = self.session.run(ort::inputs!["image" => image_t, "mask" => mask_t])?;
        let out_ref = outputs[0].downcast_ref::<TensorValueType<f32>>()?;
        let out = out_ref.try_extract_array::<f32>()?;

        let out_shape = out.shape();
        let out_h = out_shape[2];
        let out_w = out_shape[3];
        let mut full = RgbImage::new(out_w as u32, out_h as u32);
        for y in 0..out_h {
            for x in 0..out_w {
                let r = ((out[[0, 0, y, x]] + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
                let g = ((out[[0, 1, y, x]] + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
                let b = ((out[[0, 2, y, x]] + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8;
                full.put_pixel(x as u32, y as u32, image::Rgb([r, g, b]));
            }
        }
        let crop_w = (rw as usize).min(out_w) as u32;
        let crop_h = (rh as usize).min(out_h) as u32;
        let mut result = image::imageops::crop_imm(&full, 0, 0, crop_w.max(1), crop_h.max(1)).to_image();
        if (crop_w, crop_h) != (rw, rh) {
            result = image::imageops::resize(&result, rw, rh, FilterType::Triangle);
        }
        if (rw, rh) != (w, h) {
            result = image::imageops::resize(&result, w, h, FilterType::Triangle);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_inpainting_is_an_error_not_the_original_page() {
        let model = crate::accel::unusable_model("inpaint");
        let mut inpainter = Inpainter::new(&model, crate::Device::Cpu).unwrap();
        let _ = std::fs::remove_file(&model);
        for (w, h) in [(64, 64), (64, 1100)] {
            let mask = vec![255; (w * h) as usize];
            assert!(inpainter.inpaint(&RgbImage::new(w, h), &mask).is_err());
        }
    }
}
