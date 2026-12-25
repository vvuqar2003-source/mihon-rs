use super::{models, BubbleStyle, Mode, Region};
use eframe::egui::{pos2, vec2, ColorImage, Rect};
use ort::{session::Session, value::Tensor};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub const MANGA109_SIDE: usize = 1600;

#[derive(Default)]
pub struct Models {
    panel: Option<Session>,
    boxes: Option<Session>,
    masks: Option<Session>,
}

fn session<'a>(slot: &'a mut Option<Session>, file: &str) -> Result<&'a mut Session> {
    if slot.is_none() {
        let path = models::find_model(file).ok_or_else(|| models::missing_message(file))?;
        *slot = Some(
            Session::builder()?
                .with_intra_threads(4)?
                .commit_from_file(path)?,
        );
    }
    Ok(slot.as_mut().unwrap())
}

struct Input {
    tensor: Tensor<f32>,
    scale: f32,
    offset: eframe::egui::Vec2,
    bounds: Rect,
}

impl Input {
    fn new(page: &ColorImage, side: usize) -> Result<Self> {
        let [w, h] = page.size;
        let scale = side as f32 / w.max(h) as f32;
        let (rw, rh) = (
            (w as f32 * scale).round().max(1.) as u32,
            (h as f32 * scale).round().max(1.) as u32,
        );
        let (dx, dy) = ((side - rw as usize) / 2, (side - rh as usize) / 2);
        let rgb = image::RgbImage::from_raw(
            w as u32,
            h as u32,
            page.pixels
                .iter()
                .flat_map(|c| [c.r(), c.g(), c.b()])
                .collect(),
        )
        .ok_or("invalid page")?;
        let resized = image::imageops::resize(&rgb, rw, rh, image::imageops::FilterType::Triangle);
        let mut data = vec![114. / 255.; 3 * side * side];
        for (x, y, p) in resized.enumerate_pixels() {
            let index = (y as usize + dy) * side + x as usize + dx;
            for c in 0..3 {
                data[c * side * side + index] = p[c] as f32 / 255.;
            }
        }
        Ok(Self {
            tensor: Tensor::from_array(([1, 3, side, side], data))?,
            scale,
            offset: vec2(dx as f32, dy as f32),
            bounds: Rect::from_min_size(pos2(0., 0.), vec2(w as f32, h as f32)),
        })
    }
}

fn boxes(data: &[f32], channels: usize, input: &Input, threshold: f32) -> Vec<(Rect, usize)> {
    let n = data.len() / channels;
    let mut candidates = Vec::new();
    for i in 0..n {
        let score = data[4 * n + i];
        if score < threshold || (channels == 6 && data[5 * n + i] > score) {
            continue;
        }
        let center = pos2(data[i], data[n + i]) - input.offset;
        let size = vec2(data[2 * n + i], data[3 * n + i]);
        let rect = Rect::from_center_size(center / input.scale, size / input.scale)
            .intersect(input.bounds);
        if rect.is_positive() {
            candidates.push((score, rect, i));
        }
    }
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut selected: Vec<(Rect, usize)> = Vec::new();
    for (_, r, i) in candidates {
        if selected.iter().any(|(b, _)| {
            let overlap = b.intersect(r);
            overlap.is_positive() && overlap.area() > 0.7 * (b.area() + r.area() - overlap.area())
        }) {
            continue;
        }
        selected.push((r, i));
        if selected.len() >= 100 {
            break;
        }
    }
    selected
}

impl Models {
    fn run_panels(&mut self, page: &ColorImage) -> Result<Vec<Rect>> {
        let input = Input::new(page, 640)?;
        let output = session(&mut self.panel, "chika.onnx")?.run(ort::inputs![&input.tensor])?;
        let (shape, data) = output[0].try_extract_tensor::<f32>()?;
        if shape.len() != 3 || shape[1] != 6 {
            return Err("Unexpected panel detector output".into());
        }
        Ok(boxes(data, 6, &input, 0.25)
            .into_iter()
            .map(|(rect, _)| rect)
            .collect())
    }

    /// Runs the appropriate single bubble model (+ `chika.onnx` panel boxes for Seeneva-style
    /// hierarchical bubble reading order):
    /// - Panel: `chika.onnx` (640px boxes)
    /// - Bubble + Card: `ogkalu.onnx` (1024px boxes) + `chika.onnx` panels
    /// - Bubble + Cutout: `manga109.onnx` (1600px -> 400x400 float logit masks) + `chika.onnx` panels
    pub fn run(
        &mut self,
        page: &ColorImage,
        mode: Mode,
        bubble_style: BubbleStyle,
    ) -> Result<(Vec<Region>, Vec<Rect>)> {
        if mode == Mode::Panel {
            let panels = self.run_panels(page)?;
            let regions = panels.iter().map(|&rect| Region { rect, mask: None }).collect();
            return Ok((regions, Vec::new()));
        }

        // Gather panel context for Seeneva 3-level hierarchical bubble ordering (non-fatal if missing).
        let panels = self.run_panels(page).unwrap_or_default();

        if bubble_style == BubbleStyle::Bubble {
            let input = Input::new(page, MANGA109_SIDE)?;
            let output =
                session(&mut self.masks, "manga109.onnx")?.run(ort::inputs![&input.tensor])?;
            let (shape, data) = output[0].try_extract_tensor::<f32>()?;
            let (proto_shape, proto) = output[1].try_extract_tensor::<f32>()?;
            let expected_anchors = shape.get(2).copied().unwrap_or(0) as usize;
            let expected_grid = proto_shape.get(2).copied().unwrap_or(0) as usize;
            if shape.len() != 3
                || shape[1] != 37
                || proto_shape.len() != 4
                || proto_shape[1] != 32
                || expected_grid == 0
                || proto_shape[3] as usize != expected_grid
            {
                return Err("Unexpected manga109 mask output".into());
            }
            let candidates = boxes(data, 37, &input, 0.35);
            let plane = expected_grid * expected_grid;
            let stride = MANGA109_SIDE as f32 / expected_grid as f32;
            let mut regions = Vec::with_capacity(candidates.len());
            for (rect, index) in candidates {
                let mut mask = vec![-12.0_f32; plane];
                let mut inside_count = 0usize;
                let expanded = rect.expand(4.0 / input.scale);
                // Restrict computation to the bounding box in prototype grid space for speed!
                let gx0 = (((expanded.left() * input.scale + input.offset.x) / stride) - 1.0)
                    .floor()
                    .clamp(0.0, (expected_grid - 1) as f32) as usize;
                let gy0 = (((expanded.top() * input.scale + input.offset.y) / stride) - 1.0)
                    .floor()
                    .clamp(0.0, (expected_grid - 1) as f32) as usize;
                let gx1 = (((expanded.right() * input.scale + input.offset.x) / stride) + 1.0)
                    .ceil()
                    .clamp(0.0, (expected_grid - 1) as f32) as usize;
                let gy1 = (((expanded.bottom() * input.scale + input.offset.y) / stride) + 1.0)
                    .ceil()
                    .clamp(0.0, (expected_grid - 1) as f32) as usize;
                for gy in gy0..=gy1 {
                    let py = gy as f32 * stride + stride * 0.5;
                    for gx in gx0..=gx1 {
                        let px = gx as f32 * stride + stride * 0.5;
                        let source = (pos2(px, py) - input.offset) / input.scale;
                        if expanded.contains(source) {
                            let pixel = gy * expected_grid + gx;
                            let mut logit = 0.0_f32;
                            for c in 0..32 {
                                logit += data[(5 + c) * expected_anchors + index]
                                    * proto[c * plane + pixel];
                            }
                            mask[pixel] = logit;
                            if logit > 0.0 && rect.contains(source) {
                                inside_count += 1;
                            }
                        }
                    }
                }
                let cell_area = stride * stride;
                let mask = if inside_count as f32 * cell_area
                    > rect.area() * input.scale.powi(2) * 0.25
                {
                    Some(super::SegMask {
                        logits: mask,
                        grid: expected_grid,
                        stride,
                        scale: input.scale,
                        offset: input.offset,
                    })
                } else {
                    None
                };
                regions.push(Region { rect, mask });
            }
            return Ok((regions, panels));
        }

        let input = Input::new(page, 1024)?;
        let output = session(&mut self.boxes, "ogkalu.onnx")?.run(ort::inputs![&input.tensor])?;
        let (shape, data) = output[0].try_extract_tensor::<f32>()?;
        if shape.len() != 3 || shape[1] != 6 {
            return Err("Unexpected detector output".into());
        }
        let regions = boxes(data, 6, &input, 0.5)
            .into_iter()
            .map(|(rect, _)| Region { rect, mask: None })
            .collect();
        Ok((regions, panels))
    }
}
