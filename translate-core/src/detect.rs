//! RT-DETR-v2 comic text/bubble detector (ONNX).

use crate::imageutil;
use crate::types::*;
use image::imageops::FilterType;
use image::RgbImage;
use ndarray::{Array2, Array4};
use ort::session::Session;
use ort::value::{Tensor, TensorValueType};

pub const CONFIDENCE_THRESHOLD: f32 = 0.3;

pub struct Detector {
    session: Session,
}

impl Detector {
    pub fn new(path: &str, device: crate::accel::Device) -> ort::Result<Self> {
        let session = crate::accel::build_session(path, device)?;
        Ok(Self { session })
    }

    /// Detect on a single (possibly sliced) image.
    fn detect_single(&mut self, img: &RgbImage) -> ort::Result<(Vec<Rect>, Vec<Rect>)> {
        let (w, h) = img.dimensions();
        let resized = image::imageops::resize(img, 640, 640, FilterType::CatmullRom);

        let mut data = vec![0f32; 3 * 640 * 640];
        for (x, y, p) in resized.enumerate_pixels() {
            let idx = y as usize * 640 + x as usize;
            data[idx] = p.0[0] as f32 / 255.0;
            data[640 * 640 + idx] = p.0[1] as f32 / 255.0;
            data[2 * 640 * 640 + idx] = p.0[2] as f32 / 255.0;
        }
        let images = Array4::from_shape_vec((1, 3, 640, 640), data).unwrap();
        let sizes = Array2::from_shape_vec((1, 2), vec![w as i64, h as i64]).unwrap();

        let images_t = Tensor::from_array(images)?;
        let sizes_t = Tensor::from_array(sizes)?;
        let outputs = self
            .session
            .run(ort::inputs!["images" => images_t, "orig_target_sizes" => sizes_t])?;
        let labels_ref = outputs["labels"].downcast_ref::<TensorValueType<i64>>()?;
        let boxes_ref = outputs["boxes"].downcast_ref::<TensorValueType<f32>>()?;
        let scores_ref = outputs["scores"].downcast_ref::<TensorValueType<f32>>()?;
        let labels = labels_ref.try_extract_array::<i64>()?;
        let boxes = boxes_ref.try_extract_array::<f32>()?;
        let scores = scores_ref.try_extract_array::<f32>()?;

        let n = labels.shape()[1].min(boxes.shape()[1]).min(scores.shape()[1]);
        let mut bubbles = Vec::new();
        let mut texts = Vec::new();
        for i in 0..n {
            let score = scores[[0, i]];
            if score < CONFIDENCE_THRESHOLD {
                continue;
            }
            let r = [
                boxes[[0, i, 0]] as i32,
                boxes[[0, i, 1]] as i32,
                boxes[[0, i, 2]] as i32,
                boxes[[0, i, 3]] as i32,
            ];
            match labels[[0, i]] {
                0 => bubbles.push(r),
                1 | 2 => texts.push(r),
                _ => {}
            }
        }
        Ok((bubbles, texts))
    }

    /// Detect with webtoon-aware slicing for very tall images.
    pub fn detect(&mut self, img: &RgbImage, webtoon: bool) -> ort::Result<(Vec<Rect>, Vec<Rect>)> {
        let (w, h) = img.dimensions();
        let ratio = h as f32 / w.max(1) as f32;
        if !webtoon && ratio <= 3.5 {
            return self.detect_single(img);
        }
        let (w, h) = (w as i32, h.max(1) as i32);
        let slices = slice_spans(w, h);
        if slices.len() == 1 {
            return self.detect_single(img);
        }
        let mut bubbles: Vec<Rect> = Vec::new();
        let mut texts: Vec<Rect> = Vec::new();
        for (start, end) in slices {
            let slice = image::imageops::crop_imm(img, 0, start as u32, w as u32, (end - start) as u32).to_image();
            let (mut sb, mut st) = self.detect_single(&slice)?;
            for r in sb.iter_mut() {
                r[1] += start;
                r[3] += start;
            }
            for r in st.iter_mut() {
                r[1] += start;
                r[3] += start;
            }
            bubbles.extend(sb);
            texts.extend(st);
        }
        bubbles = merge_boxes_across_slices(&bubbles, h);
        texts = merge_boxes_across_slices(&texts, h);
        Ok((bubbles, texts))
    }
}

/// Vertical spans (start, end) a tall page is cut into for detection.
fn slice_spans(w: i32, h: i32) -> Vec<(i32, i32)> {
    // The model works at 640px, so cutting a narrow strip any shorter gains
    // nothing and could mean hundreds of slices.
    let slice_h = ((w as f32 * 3.0) as i32).max(640);
    if h <= slice_h {
        return vec![(0, h)];
    }
    // Keep every slice at the same, bounded height. The last slice is
    // shifted up (more overlap with the previous one) instead of merging
    // with it, which used to create an oversized final slice that squashed
    // small bottom text when resized to 640x640.
    let overlap = (slice_h as f32 * 0.2) as i32;
    let effective = slice_h - overlap;
    let num = (((h - overlap) as f32) / effective as f32).ceil() as i32;
    let span = h - slice_h;
    (0..num)
        .map(|s| {
            let start = (s as f32 * span as f32 / (num - 1) as f32).round() as i32;
            (start, if s == num - 1 { h } else { start + slice_h })
        })
        .collect()
}

/// Merge boxes detecting the same object across overlapping slices and drop
/// duplicates (simplified port of `ImageSlicer.merge_overlapping_boxes`).
fn merge_boxes_across_slices(boxes: &[Rect], image_h: i32) -> Vec<Rect> {
    let mut list: Vec<Rect> = boxes.to_vec();
    let y_thresh = 0.1 * image_h as f32;
    let mut i = 0;
    while i < list.len() {
        let mut j = i + 1;
        while j < list.len() {
            let b1 = list[i];
            let b2 = list[j];
            let a1 = rect_area(b1);
            let a2 = rect_area(b2);
            let inter = {
                let x1 = b1[0].max(b2[0]);
                let y1 = b1[1].max(b2[1]);
                let x2 = b1[2].min(b2[2]);
                let y2 = b1[3].min(b2[3]);
                (x2 - x1).max(0) as f32 * (y2 - y1).max(0) as f32
            };
            let containment = if a1.min(a2) > 0.0 { inter / a1.min(a2) } else { 0.0 };
            if containment >= 0.85 {
                if a1 >= a2 {
                    list.remove(j);
                } else {
                    list[i] = b2;
                    list.remove(j);
                }
                continue;
            }
            if iou(b1, b2) >= 0.5 {
                if a1 < a2 {
                    list[i] = b2;
                }
                list.remove(j);
                continue;
            }
            let w1 = (b1[2] - b1[0]) as f32;
            let w2 = (b2[2] - b2[0]) as f32;
            let h1 = (b1[3] - b1[1]) as f32;
            let h2 = (b2[3] - b2[1]) as f32;
            let y_dist = (b1[1].max(b2[1]) - b1[3].min(b2[3])).max(0) as f32;
            let x_overlap = (b1[2].min(b2[2]) - b1[0].max(b2[0])).max(0) as f32;
            let x_ratio = if w1.min(w2) > 0.0 { x_overlap / w1.min(w2) } else { 0.0 };
            let size_ratio = if a1.max(a2) > 0.0 { a1.min(a2) / a1.max(a2) } else { 0.0 };
            let local = y_thresh.min(h1.max(h2) * 0.1);
            if y_dist < local
                && x_ratio > 0.2
                && size_ratio > 0.3
                && ((b1[0] - b2[0]).abs() as f32) < 0.5 * w1.max(w2)
                && ((b1[2] - b2[2]).abs() as f32) < 0.5 * w1.max(w2)
            {
                let merged = merge_boxes(b1, b2);
                if rect_area(merged) <= 3.0 * a1.max(a2) {
                    list[i] = merged;
                    list.remove(j);
                    continue;
                }
            }
            j += 1;
        }
        i += 1;
    }
    list
}

fn filter_and_fix(bboxes: &[Rect], img_w: i32, img_h: i32) -> Vec<Rect> {
    let mut out = Vec::new();
    for b in bboxes {
        let r = clamp_rect(*b, img_w, img_h);
        let w = r[2] - r[0];
        let h = r[3] - r[1];
        if w <= 5 || h <= 5 || w <= 0 || h <= 0 {
            continue;
        }
        out.push(r);
    }
    out
}

fn merge_overlapping(boxes: &[Rect]) -> Vec<Rect> {
    let mut accepted: Vec<Rect> = Vec::new();
    for (i, box_) in boxes.iter().enumerate() {
        let mut merged = *box_;
        for (j, other) in boxes.iter().enumerate() {
            if i == j {
                continue;
            }
            if mostly_contained(merged, *other, 0.3) || mostly_contained(*other, merged, 0.3) {
                merged = merge_boxes(merged, *other);
            }
        }
        let conflict = accepted
            .iter()
            .any(|a| *a == merged || overlap(merged, *a, 0.5));
        if conflict {
            continue;
        }
        accepted.retain(|a| !(*a == merged || overlap(merged, *a, 0.5)));
        accepted.push(merged);
    }
    accepted
}

/// Build TextBlocks from raw detection results, matching text to bubbles and
/// estimating the foreground colour (port of `DetectionEngine.create_text_blocks`).
pub fn build_blocks(img: &RgbImage, texts: &[Rect], bubbles: &[Rect]) -> Vec<TextBlock> {
    let (w, h) = img.dimensions();
    let (w, h) = (w as i32, h as i32);
    let texts = merge_overlapping(&filter_and_fix(texts, w, h));
    let bubbles = filter_and_fix(bubbles, w, h);
    let mut blocks = Vec::new();
    for t in &texts {
        let mut bubble = None;
        let mut class = TextClass::TextFree;
        for b in &bubbles {
            // A real speech bubble is noticeably larger than its text; when the
            // text box nearly fills the bubble the detection is probably a false
            // bubble around free-standing text.
            let ratio = if rect_area(*b) > 0.0 {
                rect_area(*t) / rect_area(*b)
            } else {
                1.0
            };
            if (fits(*b, *t) || overlap(*b, *t, 0.2)) && ratio <= 0.9 {
                bubble = Some(*b);
                class = TextClass::TextBubble;
                break;
            }
        }
        let color = imageutil::extract_foreground_color(&imageutil::crop(img, *t));
        let mut blk = TextBlock::new(*t, class, bubble);
        blk.font_color = color;
        blocks.push(blk);
    }
    sort_blocks(&mut blocks);
    blocks
}

/// Reading order: top-to-bottom, then left-to-right (RTL for vertical Japanese).
pub fn sort_blocks(blocks: &mut [TextBlock]) {
    let mut items = blocks.to_vec();
    // Scan top-down by vertical centre; the sort is a total order.
    items.sort_by(|a, b| {
        let ay = a.center().1;
        let by = b.center().1;
        ay.total_cmp(&by).then_with(|| a.center().0.total_cmp(&b.center().0))
    });

    // Group blocks that overlap vertically into reading rows, then order each
    // row horizontally. This avoids the non-transitive pairwise comparator.
    let mut rows: Vec<Vec<TextBlock>> = Vec::new();
    let mut row_spans: Vec<(f32, f32)> = Vec::new();
    for blk in items {
        let bh = (blk.rect[3] - blk.rect[1]).max(1) as f32;
        let top = blk.rect[1] as f32;
        let bottom = blk.rect[3] as f32;
        let mut placed = false;
        for (ri, span) in row_spans.iter_mut().enumerate() {
            let overlap = span.1.min(bottom) - span.0.max(top);
            let min_h = (span.1 - span.0).min(bh).max(1.0);
            if overlap > 0.5 * min_h {
                rows[ri].push(blk.clone());
                span.0 = span.0.min(top);
                span.1 = span.1.max(bottom);
                placed = true;
                break;
            }
        }
        if !placed {
            rows.push(vec![blk]);
            row_spans.push((top, bottom));
        }
    }

    let mut out: Vec<TextBlock> = Vec::with_capacity(blocks.len());
    for mut row in rows {
        let vertical_row = row.iter().filter(|b| b.direction == Direction::Vertical).count() * 2 > row.len();
        row.sort_by(|a, b| {
            let ax = a.center().0;
            let bx = b.center().0;
            if vertical_row {
                bx.total_cmp(&ax)
            } else {
                ax.total_cmp(&bx)
            }
        });
        out.extend(row);
    }
    for (dst, src) in blocks.iter_mut().zip(out.into_iter()) {
        *dst = src;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_strips_are_not_cut_into_hundreds_of_slices() {
        assert_eq!(slice_spans(1, 900).len(), 2);
        assert_eq!(slice_spans(800, 2400), [(0, 2400)]);
        let page = slice_spans(800, 10_000);
        assert!(page.iter().all(|(start, end)| end - start == 2400));
        assert!(page.windows(2).all(|pair| pair[1].0 < pair[0].1));
        assert_eq!((page[0].0, page[page.len() - 1].1), (0, 10_000));
    }

    #[test]
    fn failed_inference_is_an_error_not_an_empty_page() {
        let model = crate::accel::unusable_model("detect");
        let mut detector = Detector::new(&model, crate::Device::Cpu).unwrap();
        let _ = std::fs::remove_file(&model);
        assert!(detector.detect(&RgbImage::new(64, 64), false).is_err());
        assert!(detector.detect(&RgbImage::new(64, 1000), false).is_err());
    }
}
