//! End-to-end page pipeline: detect -> OCR -> translate -> inpaint -> render.

use crate::accel::Device;
use crate::detect::{build_blocks, sort_blocks, Detector};
use crate::fonts::{self, FontSet};
use crate::imageutil;
use crate::inpaint::Inpainter;
use crate::lines::split_lines;
use crate::ocr::{is_no_space_lang, Recognizer};
use crate::render::{render_blocks, RenderOptions};
use crate::translate::{check_cancel, lang_code, translate_openai, GoogleTranslator};
use crate::types::*;
use image::RgbImage;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

#[derive(Clone)]
pub struct Config {
    pub detector_model: String,
    pub inpainting_model: String,
    pub ocr_model: String,
    pub ocr_dict: String,
    pub source_lang: String,
    pub target_lang: String,
    pub endpoint: Option<String>,
    pub api_key: String,
    pub model: String,
    pub min_font: f32,
    pub max_font: f32,
    pub outline: bool,
    pub inpaint: bool,
    /// Hardware for the ONNX models (CPU / GPU with automatic fallback).
    pub device: Device,
    /// Webtoon mode: always slice detection and treat the page as a long strip.
    pub webtoon: bool,
    pub verbose: bool,
    /// Optional progress sink (used by the GUI); receives (fraction, status).
    pub progress: Option<std::sync::mpsc::Sender<(f32, String)>>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            detector_model: "models/detection/detector-v4-s_int8.onnx".into(),
            inpainting_model: "models/inpainting/aot.onnx".into(),
            ocr_model: "models/ocr/ppocr-v5-onnx/en_PP-OCRv5_rec_mobile_infer.onnx".into(),
            ocr_dict: "models/ocr/ppocr-v5-onnx/ppocrv5_en_dict.txt".into(),
            source_lang: "Japanese".into(),
            target_lang: "English".into(),
            endpoint: None,
            api_key: String::new(),
            model: "google-translate".into(),
            min_font: 9.0,
            max_font: 40.0,
            outline: true,
            inpaint: true,
            device: Device::Auto,
            webtoon: false,
            verbose: false,
            progress: None,
        }
    }
}

/// Result of analysing (detect + OCR + translate + inpaint) a single page.
/// The original text has already been erased from `background`, so the page can
/// be re-rendered after the user edits a translation.
pub struct PageOutput {
    pub background: RgbImage,
    pub blocks: Vec<TextBlock>,
}

/// Standalone text renderer used to redraw a page after an edit (the GUI owns
/// one so it does not need the whole ONNX pipeline).
pub struct Renderer {
    pub font: FontSet,
    pub opt: RenderOptions,
}

impl Renderer {
    pub fn new(target_lang: &str, min_font: f32, max_font: f32, outline: bool) -> Result<Self, String> {
        let code = lang_code(target_lang);
        let (font, _) = fonts::load(&code)?;
        Ok(Self {
            font,
            opt: RenderOptions {
                min_font,
                max_font,
                outline,
                target_lang: code,
                align: crate::render::Align::Center,
            },
        })
    }

    pub fn render(&self, background: &RgbImage, blocks: &[TextBlock]) -> RgbImage {
        let mut img = background.clone();
        render_blocks(&mut img, blocks, &self.font, &self.opt);
        img
    }
}

pub struct Pipeline {
    detector: Detector,
    recognizer: Recognizer,
    inpainter: Option<Inpainter>,
    font: FontSet,
    opt: RenderOptions,
    cfg: Config,
}

impl Pipeline {
    pub fn new(cfg: Config) -> Result<Self, String> {
        let detector = Detector::new(&cfg.detector_model, cfg.device)
            .map_err(|e| format!("detector: {e}"))?;
        let recognizer = Recognizer::new(&cfg.ocr_model, &cfg.ocr_dict, cfg.device)
            .map_err(|e| format!("ocr: {e}"))?;
        let inpainter = if cfg.inpaint {
            Some(Inpainter::new(&cfg.inpainting_model, cfg.device).map_err(|e| format!("inpaint: {e}"))?)
        } else {
            None
        };
        let (font, _path) = fonts::load(&lang_code(&cfg.target_lang))?;
        let opt = RenderOptions {
            min_font: cfg.min_font,
            max_font: cfg.max_font,
            outline: cfg.outline,
            target_lang: lang_code(&cfg.target_lang),
            align: crate::render::Align::Center,
        };
        Ok(Self {
            detector,
            recognizer,
            inpainter,
            font,
            opt,
            cfg,
        })
    }

    /// Replace the progress sink (used by the GUI worker between jobs).
    pub fn set_progress(&mut self, progress: Option<std::sync::mpsc::Sender<(f32, String)>>) {
        self.cfg.progress = progress;
    }

    fn notify(&self, frac: f32, msg: &str) {
        if let Some(p) = &self.cfg.progress {
            let _ = p.send((frac, msg.to_string()));
        }
        if self.cfg.verbose {
            eprintln!("{msg}");
        }
    }

    /// Full page: analyse, then draw the translation on top of the inpainted
    /// background. Used by the CLI.
    pub fn process(&mut self, img: RgbImage) -> Result<RgbImage, String> {
        let out = self.analyze(img, &AtomicBool::new(false))?;
        let result = self.render(&out.background, &out.blocks);
        self.notify(1.0, "Tamamlandı.");
        Ok(result)
    }

    /// Draw `blocks` onto a copy of `background`.
    pub fn render(&self, background: &RgbImage, blocks: &[TextBlock]) -> RgbImage {
        let mut img = background.clone();
        render_blocks(&mut img, blocks, &self.font, &self.opt);
        img
    }

    /// Detect text regions and run OCR on one page. Translation is left to the
    /// caller so a whole chapter can be sent to DeepL in one batch.
    pub fn ocr_page(&mut self, img: &RgbImage, cancel: &AtomicBool) -> Result<Vec<TextBlock>, String> {
        self.notify(0.05, "Metin bölgeleri aranıyor…");
        let (bubbles, texts) = self
            .detector
            .detect(img, self.cfg.webtoon)
            .map_err(|e| format!("detector: {e}"))?;
        let mut blocks = build_blocks(img, &texts, &bubbles);
        if self.cfg.verbose {
            eprintln!("[detect] {} block(s)", blocks.len());
        }
        if blocks.is_empty() {
            return Ok(blocks);
        }
        check_cancel(cancel)?;
        self.notify(0.15, &format!("{} bölge bulundu, metin okunuyor…", blocks.len()));

        let src_code = lang_code(&self.cfg.source_lang);
        let no_space_src = is_no_space_lang(&src_code);
        let mut all_crops: Vec<RgbImage> = Vec::new();
        let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(blocks.len());
        for blk in blocks.iter_mut() {
            let (lines, direction) = split_lines(img, blk, &src_code);
            blk.lines = lines;
            blk.direction = direction;
            let start = all_crops.len();
            all_crops.extend(blk.lines.iter().map(|r| crop_line(img, *r, blk.direction)));
            ranges.push((start, all_crops.len()));
        }
        check_cancel(cancel)?;
        let all_texts = self
            .recognizer
            .recognize(&all_crops)
            .map_err(|e| format!("ocr: {e}"))?;
        for (blk, (start, end)) in blocks.iter_mut().zip(ranges) {
            blk.texts = all_texts[start..end]
                .iter()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect();
            blk.text = if no_space_src {
                blk.texts.concat()
            } else {
                blk.texts.join(" ")
            };
            if self.cfg.verbose {
                eprintln!("[ocr] {:?} {:?} {:?}", blk.direction, blk.rect, blk.text);
            }
        }
        sort_blocks(&mut blocks);
        Ok(blocks)
    }

    /// Erase the original text from `img`. The blocks keep their translations.
    fn inpaint_page(
        &mut self,
        img: &mut RgbImage,
        blocks: &[TextBlock],
        only_translated: bool,
    ) -> Result<(), String> {
        self.notify(0.6, "Orijinal yazı temizleniyor…");
        let Some(inpainter) = self.inpainter.as_mut() else { return Ok(()) };
        let (w, h) = img.dimensions();
        let mut mask = vec![0u8; (w * h) as usize];
        // Union of the mask rectangles belonging to each block, so the
        // bubble clip below can confine the erase to exactly those pixels.
        let mut mask_regions: Vec<Option<Rect>> = vec![None; blocks.len()];
        // Toplu çeviride çevirisi olmayan bloğun orijinal yazısını silme;
        // balon boş kalmasın. OCR'ı boş kalan bloklar da (tanınmayan yazı)
        // silinmemeli, aksi hâlde orijinal yazı kaybolur.
        let should_erase = |blk: &TextBlock| -> bool {
            if only_translated {
                !blk.translation.trim().is_empty()
            } else {
                !blk.text.trim().is_empty()
            }
        };
        for (bi, blk) in blocks.iter().enumerate() {
            if !should_erase(blk) {
                continue;
            }
            if blk.lines.is_empty() {
                let r = adjust_coords(blk.rect, 12, 12, w as i32, h as i32);
                fill_rect(&mut mask, w, h, r);
                mask_regions[bi] = Some(r);
                continue;
            }
            for line in &blk.lines {
                let r = adjust_coords(*line, 15, 18, w as i32, h as i32);
                fill_rect(&mut mask, w, h, r);
                mask_regions[bi] = Some(match mask_regions[bi] {
                    Some(prev) => merge_boxes(prev, r),
                    None => r,
                });
            }
        }
        imageutil::dilate(&mut mask, w as usize, h as usize, 2);
        clip_mask_to_bubbles(&mut mask, blocks, &mask_regions, w, h);
        if self.cfg.verbose {
            eprintln!("[mask] {} px before fills, {} blocks", mask.iter().filter(|v| **v > 0).count(), blocks.len());
        }

        // Uniform speech bubbles are faster and cleaner to flood-fill.
        let mut fill_color: HashMap<usize, [u8; 3]> = HashMap::new();
        for (i, blk) in blocks.iter().enumerate() {
            if !should_erase(blk) {
                continue;
            }
            if blk.class != TextClass::TextBubble {
                continue;
            }
            if let Some(b) = blk.bubble {
                if let Some(color) = uniform_bubble_color(img, b, &mask, w, h) {
                    fill_color.insert(i, color);
                }
            }
        }
        for (i, color) in &fill_color {
            let blk = &blocks[*i];
            if let Some(b) = blk.bubble {
                for y in b[1].max(0)..b[3].min(h as i32) {
                    for x in b[0].max(0)..b[2].min(w as i32) {
                        let idx = y as usize * w as usize + x as usize;
                        if mask[idx] > 0 {
                            img.put_pixel(x as u32, y as u32, image::Rgb(*color));
                            mask[idx] = 0;
                        }
                    }
                }
            }
        }

        if self.cfg.verbose {
            eprintln!("[mask] {} px after fills, {} colour-filled bubbles", mask.iter().filter(|v| **v > 0).count(), fill_color.len());
        }
        if mask.iter().any(|v| *v > 0) {
            if self.cfg.verbose {
                eprintln!("[inpaint] running AOT");
            }
            let clean = inpainter
                .inpaint(img, &mask)
                .map_err(|e| format!("inpaint: {e}"))?;
            if std::env::var("CT_DEBUG_IMAGES").is_ok() {
                let _ = clean.save("debug_aot_rust.png");
                let mut mv = image::GrayImage::new(w, h);
                for y in 0..h {
                    for x in 0..w {
                        mv.put_pixel(x, y, image::Luma([if mask[y as usize * w as usize + x as usize] > 0 { 255 } else { 0 }]));
                    }
                }
                let _ = mv.save("debug_mask.png");
            }
            for y in 0..h as usize {
                for x in 0..w as usize {
                    if mask[y * w as usize + x] > 0 {
                        img.put_pixel(x as u32, y as u32, *clean.get_pixel(x as u32, y as u32));
                    }
                }
            }
        }
        Ok(())
    }

    /// Çeviri beklerken arka planı hazırla: orijinal yazıyı tüm bloklardan siler.
    /// `analyze` ile aynı maskeyi kullanır; yeni metin sonradan yazılır.
    pub fn erase_text(&mut self, img: &mut RgbImage, blocks: &[TextBlock]) -> Result<(), String> {
        self.inpaint_page(img, blocks, false)
    }

    /// Inpaint one page whose blocks already carry translations.
    pub fn finish_page(&mut self, mut img: RgbImage, blocks: Vec<TextBlock>) -> Result<PageOutput, String> {
        self.inpaint_page(&mut img, &blocks, true)?;
        self.notify(0.85, "Yeni metin hazırlanıyor…");
        Ok(PageOutput {
            background: img,
            blocks,
        })
    }

    /// Detect -> OCR -> translate -> inpaint. Returns the clean background plus
    /// the (editable) blocks; no translated text is drawn yet. Setting `cancel`
    /// makes it return an error at the next step.
    pub fn analyze(&mut self, mut img: RgbImage, cancel: &AtomicBool) -> Result<PageOutput, String> {
        let mut blocks = self.ocr_page(&img, cancel)?;
        if blocks.is_empty() {
            self.notify(0.9, "Metin bulunamadı.");
            return Ok(PageOutput {
                background: img,
                blocks,
            });
        }

        // ---- Translate ----
        // The network translation runs on its own thread while the GPU (or
        // CPU) inpaints the original text, so the two overlap instead of
        // running one after the other.
        self.notify(0.45, "Çeviri yapılıyor…");
        let texts: Vec<String> = blocks.iter().map(|b| b.text.clone()).collect();
        let tx_cfg = self.cfg.clone();

        check_cancel(cancel)?;
        let translations = std::thread::scope(|scope| {
            let translation = scope.spawn(|| translate_texts(&tx_cfg, &texts, cancel));

            // ---- Inpaint ----
            self.inpaint_page(&mut img, &blocks, false)?;
            translation
                .join()
                .unwrap_or_else(|_| Err("translation thread stopped".into()))
        })?;
        apply_translations(&mut blocks, translations);

        self.notify(0.85, "Yeni metin hazırlanıyor…");
        Ok(PageOutput {
            background: img,
            blocks,
        })
    }
}

/// Hand each block its translation. Text without letters or digits ("…!?")
/// needs none, so it is drawn back as it was if the service returned nothing.
fn apply_translations(blocks: &mut [TextBlock], translations: Vec<String>) {
    for (blk, t) in blocks.iter_mut().zip(translations) {
        if blk.text.trim().is_empty() {
            continue;
        }
        if !t.trim().is_empty() {
            blk.translation = t;
        } else if !blk.text.chars().any(char::is_alphanumeric) {
            blk.translation = blk.text.clone();
        }
    }
}

/// Number of blocks whose text was erased but has no translation to draw.
pub fn untranslated(blocks: &[TextBlock]) -> usize {
    blocks
        .iter()
        .filter(|blk| !blk.text.trim().is_empty() && blk.translation.trim().is_empty())
        .count()
}

/// Translate a list of source strings, returning one translation per input
/// (empty strings stay empty, as do texts the service gave no answer for).
/// Safe to run on a background thread while the inpainter uses the GPU.
pub(crate) fn translate_texts(
    cfg: &Config,
    texts: &[String],
    cancel: &AtomicBool,
) -> Result<Vec<String>, String> {
    let mut out = vec![String::new(); texts.len()];
    let idx: Vec<usize> = texts
        .iter()
        .enumerate()
        .filter(|(_, t)| !t.trim().is_empty())
        .map(|(i, _)| i)
        .collect();
    if idx.is_empty() {
        return Ok(out);
    }
    let srcs: Vec<String> = idx.iter().map(|&i| texts[i].clone()).collect();

    let results = match cfg.endpoint.as_deref() {
        // --endpoint deepl-browser:// : metinleri Brave/DeepL uzantısına çevirtir.
        Some(endpoint) if crate::bridge::is_bridge_endpoint(endpoint) => {
            let port = crate::bridge::parse_port(endpoint);
            let sl = lang_code(&cfg.source_lang);
            let tl = lang_code(&cfg.target_lang);
            crate::bridge::translate(&srcs, &sl, &tl, port, cancel)?
        }
        Some(endpoint) => {
            let items: Vec<(String, String)> = srcs
                .iter()
                .enumerate()
                .map(|(k, t)| (k.to_string(), t.clone()))
                .collect();
            let mut map = translate_openai(
                endpoint,
                &cfg.api_key,
                &cfg.model,
                &items,
                &cfg.source_lang,
                &cfg.target_lang,
                cancel,
            )?;
            (0..srcs.len())
                .map(|k| map.remove(&k.to_string()).unwrap_or_default())
                .collect()
        }
        None => GoogleTranslator::new(&cfg.source_lang, &cfg.target_lang)
            .translate_batch(&srcs, cancel)?,
    };
    for (i, t) in idx.into_iter().zip(results) {
        out[i] = t;
    }
    Ok(out)
}

fn crop_line(img: &RgbImage, r: Rect, direction: Direction) -> RgbImage {
    let c = imageutil::crop(img, r);
    if direction == Direction::Vertical {
        // rotate vertical text 90° so the recogniser sees horizontal text
        image::imageops::rotate270(&c)
    } else {
        c
    }
}

/// Keep the mask inside the inscribed ellipse of each speech bubble so the
/// original bubble outline is never erased and the erase cannot leak past the
/// bubble. Rectangular captions are detected as bubbles too and their lines run
/// into the corners, so there the lines themselves stay masked, up to the inset
/// bubble rectangle. `regions[i]` is the union of block `i`'s mask rectangles.
fn clip_mask_to_bubbles(
    mask: &mut [u8],
    blocks: &[TextBlock],
    regions: &[Option<Rect>],
    w: u32,
    h: u32,
) {
    for (i, blk) in blocks.iter().enumerate() {
        if blk.class != TextClass::TextBubble {
            continue;
        }
        let Some(b) = blk.bubble else { continue };
        let Some(r0) = regions.get(i).copied().flatten() else { continue };
        let bw = (b[2] - b[0]).max(1) as f32;
        let bh = (b[3] - b[1]).max(1) as f32;
        // Keep a small absolute margin for the bubble outline instead of the
        // old 14% shrink: shrinking by 14% leaves a large ring where text
        // close to the outline was never erased and stayed visible under the
        // translated text.
        let inset = (bw.min(bh) * 0.02).clamp(2.0, 8.0);
        let cx = (b[0] + b[2]) as f32 / 2.0;
        let cy = (b[1] + b[3]) as f32 / 2.0;
        let rx = (bw / 2.0 - inset).max(1.0);
        let ry = (bh / 2.0 - inset).max(1.0);
        let margin = inset.ceil() as i32;
        let inner = [b[0] + margin, b[1] + margin, b[2] - margin, b[3] - margin];
        let in_ellipse = |x: i32, y: i32| {
            let dx = (x as f32 - cx) / rx;
            let dy = (y as f32 - cy) / ry;
            dx * dx + dy * dy <= 1.0
        };
        // Lines cannot reach past the ellipse of a round bubble. If they do,
        // the generous line padding would run into the straight border.
        let rectangular = blk.lines.iter().any(|l| {
            [(l[0], l[1]), (l[2], l[1]), (l[0], l[3]), (l[2], l[3])]
                .iter()
                .any(|&(x, y)| !in_ellipse(x, y))
        });
        let near_line = |x: i32, y: i32, pad: i32| {
            blk.lines
                .iter()
                .any(|l| contains([l[0] - pad, l[1] - pad, l[2] + pad, l[3] + pad], x, y))
        };
        let keep = |x: i32, y: i32| {
            if in_ellipse(x, y) {
                !rectangular || contains(blk.rect, x, y) || near_line(x, y, 4)
            } else {
                contains(inner, x, y) && near_line(x, y, 0)
            }
        };
        // Cover every masked pixel of this block (line boxes can stick out past
        // the bubble) plus the 2px dilation, then clear everything outside the
        // ellipse and the lines. Nothing masked can survive past the bubble
        // after this.
        let u = merge_boxes(b, r0);
        let region = [
            (u[0] - 6).max(0),
            (u[1] - 6).max(0),
            (u[2] + 6).min(w as i32),
            (u[3] + 6).min(h as i32),
        ];
        for y in region[1]..region[3] {
            for x in region[0]..region[2] {
                if !keep(x, y) {
                    mask[y as usize * w as usize + x as usize] = 0;
                }
            }
        }
    }
}

fn contains(r: Rect, x: i32, y: i32) -> bool {
    x >= r[0] && x < r[2] && y >= r[1] && y < r[3]
}

fn fill_rect(mask: &mut [u8], w: u32, h: u32, r: Rect) {
    let x1 = r[0].clamp(0, w as i32);
    let y1 = r[1].clamp(0, h as i32);
    let x2 = r[2].clamp(0, w as i32);
    let y2 = r[3].clamp(0, h as i32);
    for y in y1..y2 {
        for x in x1..x2 {
            mask[y as usize * w as usize + x as usize] = 255;
        }
    }
}

/// If the bubble interior (excluding the text mask) is close to one colour,
/// return that colour so we can skip inpainting there.
fn uniform_bubble_color(
    img: &RgbImage,
    bubble: Rect,
    mask: &[u8],
    w: u32,
    h: u32,
) -> Option<[u8; 3]> {
    // Sample the interior of the inscribed ellipse: this avoids the dark
    // outline ring that a rectangular bounding box would include.
    let bubble = shrink_bbox(bubble, 0.15);
    let cx = (bubble[0] + bubble[2]) as f32 / 2.0;
    let cy = (bubble[1] + bubble[3]) as f32 / 2.0;
    let rx = ((bubble[2] - bubble[0]) as f32 / 2.0).max(1.0);
    let ry = ((bubble[3] - bubble[1]) as f32 / 2.0).max(1.0);
    let mut colors: Vec<[u8; 3]> = Vec::new();
    for y in bubble[1].max(0)..bubble[3].min(h as i32) {
        for x in bubble[0].max(0)..bubble[2].min(w as i32) {
            let dx = (x as f32 - cx) / rx;
            let dy = (y as f32 - cy) / ry;
            if dx * dx + dy * dy > 1.0 {
                continue;
            }
            let idx = y as usize * w as usize + x as usize;
            if mask[idx] > 0 {
                continue;
            }
            colors.push(img.get_pixel(x as u32, y as u32).0);
        }
    }
    if colors.len() < 50 {
        return None;
    }
    let n = colors.len() as f32;
    let mut mean = [0f32; 3];
    for c in &colors {
        for k in 0..3 {
            mean[k] += c[k] as f32;
        }
    }
    for k in 0..3 {
        mean[k] /= n;
    }
    let mut var = 0f32;
    for c in &colors {
        for k in 0..3 {
            let d = c[k] as f32 - mean[k];
            var += d * d;
        }
    }
    var /= n * 3.0;
    // A gradient/shaded bubble must go through AOT: filling it with a single
    // median colour leaves a visible flat patch where the text used to be.
    if var.sqrt() > 8.0 {
        return None;
    }
    colors.sort_by_key(|c| c[0] as u16 + c[1] as u16 + c[2] as u16);
    Some(colors[colors.len() / 2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_text_without_a_translation_counts_as_untranslated() {
        let page = |replies: [&str; 4]| {
            let mut blocks: Vec<TextBlock> = ["行こう", "…!?", "", "不"]
                .iter()
                .map(|text| {
                    let mut blk = TextBlock::new([0, 0, 9, 9], TextClass::TextFree, None);
                    blk.text = text.to_string();
                    blk
                })
                .collect();
            apply_translations(&mut blocks, replies.map(String::from).to_vec());
            blocks
        };
        let done = page(["Let's go", "", "", "No"]);
        assert_eq!(untranslated(&done), 0);
        assert_eq!(done[1].translation, "…!?", "erased punctuation is drawn back");
        assert_eq!(untranslated(&page(["Let's go", "…!?", "", ""])), 1);
        assert_eq!(untranslated(&page([" ", "", "", ""])), 2);
    }

    const W: u32 = 400;
    const H: u32 = 240;

    /// Clips a mask that covers the whole page around one bubble block.
    fn clipped_mask(bubble: Rect, lines: &[Rect]) -> impl Fn(i32, i32) -> bool {
        let rect = lines.iter().copied().reduce(merge_boxes).unwrap();
        let mut blk = TextBlock::new(rect, TextClass::TextBubble, Some(bubble));
        blk.lines = lines.to_vec();
        let mut mask = vec![255u8; (W * H) as usize];
        clip_mask_to_bubbles(&mut mask, &[blk], &[Some([0, 0, W as i32, H as i32])], W, H);
        move |x, y| mask[y as usize * W as usize + x as usize] > 0
    }

    #[test]
    fn caption_lines_are_erased_into_the_corners_but_not_the_border() {
        let masked = clipped_mask([20, 20, 380, 220], &[[30, 28, 370, 70], [30, 170, 370, 212]]);
        for (x, y) in [(31, 29), (369, 29), (31, 211), (369, 211)] {
            assert!(masked(x, y), "letter at {x},{y} must be erased");
        }
        for (x, y) in [(20, 120), (21, 50), (379, 50), (200, 20), (200, 219), (25, 25)] {
            assert!(!masked(x, y), "border at {x},{y} must stay");
        }
        // The detected box is often a little larger than the caption, so the
        // padding of the middle line must not reach its real border.
        let masked = clipped_mask([20, 20, 380, 220], &[[40, 28, 360, 70], [40, 100, 360, 140]]);
        assert!(masked(37, 120) && !masked(28, 120) && !masked(372, 120));
        // A line box reaching past the caption still stops at its border.
        let masked = clipped_mask([20, 20, 380, 220], &[[10, 28, 390, 70]]);
        assert!(!masked(21, 50) && !masked(379, 50) && masked(30, 50));
    }

    #[test]
    fn round_bubbles_keep_their_outline() {
        let masked = clipped_mask([20, 20, 380, 220], &[[90, 70, 310, 110], [90, 130, 310, 170]]);
        assert!(masked(200, 120));
        for step in 0..360 {
            let a = (step as f32).to_radians();
            let (x, y) = (200.0 + 179.0 * a.cos(), 120.0 + 99.0 * a.sin());
            assert!(!masked(x as i32, y as i32), "outline erased at {x},{y}");
        }
    }
}
