//! Translation rendering: word wrap, font-size fitting and outlined drawing.

use crate::fonts::FontSet;
use crate::ocr::is_no_space_lang;
use crate::types::{rect_h, rect_w, TextBlock};
use image::RgbImage;
use imageproc::drawing::{draw_text_mut, text_size};
use unicode_bidi::{BidiInfo, Level};

pub struct RenderOptions {
    pub min_font: f32,
    pub max_font: f32,
    pub outline: bool,
    pub target_lang: String,
    pub align: Align,
}

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Left,
    Center,
    Right,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            min_font: 9.0,
            max_font: 40.0,
            outline: true,
            target_lang: "en".into(),
            align: Align::Center,
        }
    }
}

fn line_size(font: &FontSet, size: f32, text: &str) -> (i32, i32) {
    font.runs(size, text).iter().fold((0, 0), |(w, h), run| {
        let (run_w, run_h) = text_size(run.size, run.font, run.text);
        (w + run_w as i32, h.max(run_h as i32))
    })
}

fn wrap_text(font: &FontSet, size: f32, text: &str, max_w: i32, no_space: bool) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.replace("\r\n", "\n").replace('\r', "\n").split('\n') {
        if no_space {
            let mut line = String::new();
            for ch in paragraph.chars().filter(|c| *c != ' ') {
                let mut cand = line.clone();
                cand.push(ch);
                if line.is_empty() || line_size(font, size, &cand).0 <= max_w {
                    line = cand;
                } else {
                    lines.push(std::mem::take(&mut line));
                    line.push(ch);
                }
            }
            lines.push(line);
            continue;
        }
        let words: Vec<&str> = paragraph.split_whitespace().collect();
        let mut line = String::new();
        for word in words {
            let cand = if line.is_empty() {
                word.to_string()
            } else {
                format!("{line} {word}")
            };
            if line_size(font, size, &cand).0 <= max_w {
                line = cand;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            // A single word wider than the box (common in narrow webtoon
            // bubbles / agglutinative languages) must be broken by characters
            // instead of forcing the whole translation down to a tiny size.
            if line_size(font, size, word).0 > max_w {
                let mut chunk = String::new();
                for ch in word.chars() {
                    let mut c = chunk.clone();
                    c.push(ch);
                    if chunk.is_empty() || line_size(font, size, &c).0 <= max_w {
                        chunk = c;
                    } else {
                        lines.push(std::mem::take(&mut chunk));
                        chunk.push(ch);
                    }
                }
                line = chunk;
            } else {
                line = word.to_string();
            }
        }
        lines.push(line);
    }
    let keep_single = lines.len() == 1;
    lines.retain(|l| !l.is_empty() || keep_single);
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn block_size(font: &FontSet, size: f32, lines: &[String], spacing: f32) -> (i32, i32) {
    let mut w = 0i32;
    let mut h = 0i32;
    for (i, l) in lines.iter().enumerate() {
        let (lw, lh) = line_size(font, size, l);
        w = w.max(lw);
        h += lh;
        if i + 1 < lines.len() {
            h += (size * spacing * 0.15) as i32;
        }
    }
    (w, h)
}

#[derive(Clone, Copy)]
pub struct Ellipse {
    pub cx: f32,
    pub cy: f32,
    pub rx: f32,
    pub ry: f32,
}

/// Does a wrapped block fit inside an ellipse (used for speech bubbles)?
fn fits_ellipse(font: &FontSet, size: f32, lines: &[String], e: Ellipse) -> bool {
    let (_w, th) = block_size(font, size, lines, 1.0);
    if th as f32 > 2.0 * e.ry * 0.92 {
        return false;
    }
    let y0 = e.cy - th as f32 / 2.0;
    let mut cy = y0;
    for line in lines {
        let (lw, lh) = line_size(font, size, line);
        let dy = (cy + lh as f32 / 2.0) - e.cy;
        let ratio = (dy / e.ry.max(1.0)).abs().min(1.0);
        let allowed = 2.0 * e.rx * (1.0 - ratio * ratio).sqrt() * 0.92;
        if lw as f32 > allowed {
            return false;
        }
        cy += lh as f32 + size * 0.15;
    }
    true
}

/// Try to fit `text` at `size`, trying narrower wrap widths inside ellipses
/// so edge lines can stay inside the bubble instead of shrinking all text.
fn try_fit(
    font: &FontSet,
    size: f32,
    text: &str,
    box_w: i32,
    box_h: i32,
    no_space: bool,
    ellipse: Option<Ellipse>,
) -> Option<Vec<String>> {
    let scales: &[f32] = if ellipse.is_some() {
        &[1.0, 0.9, 0.8, 0.7]
    } else {
        &[1.0]
    };
    for &scale in scales {
        let wrap_w = ((box_w as f32 * scale).round() as i32).max(1);
        let lines = wrap_text(font, size, text, wrap_w, no_space);
        let (w, h) = block_size(font, size, &lines, 1.0);
        if w <= box_w
            && h <= box_h
            && ellipse
                .map(|e| fits_ellipse(font, size, &lines, e))
                .unwrap_or(true)
        {
            return Some(lines);
        }
    }
    None
}

/// Find the largest font size whose wrapped text fits the box (and ellipse).
pub fn fit_text(
    font: &FontSet,
    text: &str,
    box_w: i32,
    box_h: i32,
    opt: &RenderOptions,
    ellipse: Option<Ellipse>,
) -> (Vec<String>, f32) {
    let no_space = is_no_space_lang(&opt.target_lang);
    let min = opt.min_font.max(1.0);
    let max = opt.max_font.max(min);
    let mut best_lines = wrap_text(font, min, text, box_w, no_space);
    let mut best_size = min;
    let mut lo = min;
    let mut hi = max;
    let mut found = false;
    while lo <= hi {
        let mid = ((lo + hi) / 2.0).floor();
        if let Some(lines) = try_fit(font, mid, text, box_w, box_h, no_space, ellipse) {
            found = true;
            best_lines = lines;
            best_size = mid;
            lo = mid + 1.0;
        } else {
            hi = mid - 1.0;
        }
    }
    if !found {
        if let Some(lines) = try_fit(font, min, text, box_w, box_h, no_space, ellipse) {
            best_lines = lines;
        }
        best_size = min;
    }
    (best_lines, best_size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_words_break_instead_of_shrinking_bubble_text() {
        let Ok((font, _)) = crate::fonts::load("en") else {
            return;
        };
        let opt = RenderOptions {
            min_font: 9.0,
            max_font: 40.0,
            target_lang: "en".into(),
            ..Default::default()
        };
        let ellipse = Ellipse {
            cx: 50.0,
            cy: 180.0,
            rx: 50.0,
            ry: 180.0,
        };
        let (_lines, size) = fit_text(&font, "UNDERSTAND", 100, 360, &opt, Some(ellipse));
        assert!(size > 14.0, "font should not collapse for one long word: {size}");
        let lines = wrap_text(&font, 20.0, "UNDERSTAND", 60, false);
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|l| line_size(&font, 20.0, l).0 <= 60));
    }

    #[test]
    fn arabic_letters_join_and_run_right_to_left() {
        // Initial seen, the final lam-alef ligature, isolated meem.
        let joined = ar_reshaper::reshape_line("سلام");
        assert_eq!(joined, "\u{FEB3}\u{FEFC}\u{FEE1}");
        assert_eq!(visual_order(&joined), "\u{FEE1}\u{FEFC}\u{FEB3}");
    }

    #[test]
    fn numbers_and_latin_words_keep_their_direction_in_arabic_lines() {
        assert_eq!(visual_order("אב Tokyo 12!"), "!Tokyo 12 בא");
        assert_eq!(visual_order("א (ב)"), "(ב) א");
        assert_eq!(visual_order(""), "");
    }

    #[test]
    fn arabic_blocks_are_reordered_when_drawn() {
        // The bundled font has no Arabic, but the place of the "!" shows the order.
        let (font, _) = crate::fonts::load("en").unwrap();
        let left_edge_ink = |lang: &str| {
            let mut img = RgbImage::from_pixel(300, 80, image::Rgb([255; 3]));
            let mut blk = TextBlock::new([0, 0, 300, 80], crate::types::TextClass::TextFree, None);
            blk.translation = "777777 !".into();
            let opt = RenderOptions { target_lang: lang.into(), ..Default::default() };
            render_blocks(&mut img, &[blk], &font, &opt);
            let xs: Vec<u32> = img
                .enumerate_pixels()
                .filter(|(_, _, p)| p.0[0] < 128)
                .map(|(x, _, _)| x)
                .collect();
            // The line starts with a wide "7" or a thin "!".
            let left = *xs.iter().min().unwrap();
            xs.iter().filter(|x| **x < left + 12).count()
        };
        assert!(left_edge_ink("ar") < left_edge_ink("en"));
    }

    fn ink_after_rendering(translation: &str) -> usize {
        let (font, _) = crate::fonts::load("en").unwrap();
        let mut img = RgbImage::from_pixel(120, 80, image::Rgb([255; 3]));
        let mut blk = TextBlock::new([10, 10, 110, 70], crate::types::TextClass::TextFree, None);
        blk.translation = translation.into();
        render_blocks(&mut img, &[blk], &font, &RenderOptions::default());
        img.pixels().filter(|p| p.0[0] < 128).count()
    }

    #[test]
    fn latin_text_in_a_script_font_is_drawn_with_real_letters() {
        let fonts = crate::fonts::tests::thai_without_latin();
        let draw = |text: &str| {
            let mut img = RgbImage::from_pixel(200, 60, image::Rgb([255; 3]));
            draw_line(&mut img, image::Rgb([0; 3]), 5, 5, 30.0, &fonts, text);
            img
        };
        // Missing glyphs would all be the same box.
        assert_ne!(draw("W"), draw("l"));
        let (w, thai) = (line_size(&fonts, 30.0, "W").0, line_size(&fonts, 30.0, "ก").0);
        assert!(w > line_size(&fonts, 30.0, "l").0);
        assert_eq!(line_size(&fonts, 30.0, "กWก").0, 2 * thai + w);
        // The last letter starts after the fallback run.
        let ink_right = |text: &str| {
            draw(text).enumerate_pixels().filter(|(_, _, p)| p.0[0] < 128).map(|(x, _, _)| x).max()
        };
        assert_eq!(ink_right("กWก").unwrap() as i32, ink_right("ก").unwrap() as i32 + thai + w);
    }

    #[test]
    fn one_character_translations_are_drawn() {
        assert!(ink_after_rendering("I") > 0);
        assert_eq!(ink_after_rendering(" "), 0);
    }
}

fn draw_line(
    img: &mut RgbImage,
    color: image::Rgb<u8>,
    mut x: i32,
    y: i32,
    size: f32,
    font: &FontSet,
    text: &str,
) {
    for run in font.runs(size, text) {
        draw_text_mut(img, color, x, y + run.dy, run.size, run.font, run.text);
        x += text_size(run.size, run.font, run.text).0 as i32;
    }
}

fn draw_multiline(
    img: &mut RgbImage,
    lines: &[String],
    font: &FontSet,
    size: f32,
    x: i32,
    y: i32,
    color: image::Rgb<u8>,
    align: Align,
    box_w: i32,
    spacing: f32,
    outline: bool,
) {
    let mut cy = y;
    let offsets: [(i32, i32); 8] = [
        (-1, -1),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
    ];
    for line in lines {
        let (lw, lh) = line_size(font, size, line);
        let lx = match align {
            Align::Left => x,
            Align::Center => x + (box_w - lw) / 2,
            Align::Right => x + box_w - lw,
        };
        if outline {
            for (dx, dy) in offsets {
                draw_line(img, image::Rgb([255, 255, 255]), lx + dx, cy + dy, size, font, line);
            }
        }
        draw_line(img, color, lx, cy, size, font, line);
        // Advance by the same line height + gap that `block_size` measures.
        cy += lh + (size * spacing * 0.15) as i32;
    }
}

fn is_rtl_lang(code: &str) -> bool {
    let c = code.to_ascii_lowercase();
    c.starts_with("ar") || c.starts_with("fa") || c.starts_with("he")
}

/// Turn one wrapped right-to-left line into left-to-right drawing order.
/// Numbers and Latin words inside it keep their own direction.
fn visual_order(line: &str) -> String {
    let info = BidiInfo::new(line, Some(Level::rtl()));
    let Some(para) = info.paragraphs.first() else { return line.to_string() };
    let (levels, runs) = info.visual_runs(para, para.range.clone());
    let mut out = String::with_capacity(line.len());
    for run in runs {
        if levels[run.start].is_rtl() {
            out.extend(line[run].chars().rev().map(mirrored));
        } else {
            out.push_str(&line[run]);
        }
    }
    out
}

/// Brackets open towards the reading direction.
fn mirrored(ch: char) -> char {
    const PAIRS: [(char, char); 6] =
        [('(', ')'), ('[', ']'), ('{', '}'), ('<', '>'), ('«', '»'), ('‹', '›')];
    PAIRS
        .iter()
        .find_map(|&(a, b)| if ch == a { Some(b) } else if ch == b { Some(a) } else { None })
        .unwrap_or(ch)
}

/// Draw every translated block onto `img`.
pub fn render_blocks(
    img: &mut RgbImage,
    blocks: &[TextBlock],
    font: &FontSet,
    opt: &RenderOptions,
) {
    let rtl = is_rtl_lang(&opt.target_lang);
    for blk in blocks {
        if blk.translation.trim().is_empty() {
            continue;
        }
        let mut rect = blk.rect;
        let mut ellipse = None;
        // For bubble text, stay inside the inscribed ellipse.
        if blk.class == crate::types::TextClass::TextBubble {
            if let Some(b) = blk.bubble {
                rect = crate::types::shrink_bbox(b, 0.1);
                ellipse = Some(Ellipse {
                    cx: (rect[0] + rect[2]) as f32 / 2.0,
                    cy: (rect[1] + rect[3]) as f32 / 2.0,
                    rx: (rect[2] - rect[0]) as f32 / 2.0,
                    ry: (rect[3] - rect[1]) as f32 / 2.0,
                });
            }
        }
        let bw = rect_w(rect).max(4);
        let bh = rect_h(rect).max(4);
        // Join Arabic letters first so wrapping measures the shapes drawn; the
        // lines can only be reordered once they are known.
        let text = if rtl {
            ar_reshaper::reshape_line(&blk.translation)
        } else {
            blk.translation.clone()
        };
        let (mut lines, size) = match blk.font_size {
            Some(s) => (wrap_text(font, s, &text, bw, is_no_space_lang(&opt.target_lang)), s),
            None => fit_text(font, &text, bw, bh, opt, ellipse),
        };
        if rtl {
            for line in &mut lines {
                *line = visual_order(line);
            }
        }
        let color = blk
            .font_color
            .map(|c| image::Rgb(c))
            .unwrap_or(image::Rgb([0, 0, 0]));
        // Vertically centre the rendered block inside the box.
        let (_tw, th) = block_size(font, size, &lines, 1.0);
        let y0 = if th < bh { rect[1] + (bh - th) / 2 } else { rect[1] };
        draw_multiline(
            img,
            &lines,
            font,
            size,
            rect[0],
            y0,
            color,
            blk.align.unwrap_or(opt.align),
            bw,
            1.0,
            opt.outline,
        );
    }
}
