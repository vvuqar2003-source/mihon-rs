mod detect;
pub(crate) mod models;
use eframe::egui::{self, Color32, ColorImage, Pos2, Rect, Rounding, Stroke, TextureId, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::{mpsc, Arc};

// Motion-language spec (Pop-out Comic Card — inspired by guided in-place speech bubbles):
// - Speech Bubble pop-out: stays anchored over its own spot on the page, framed in a rounded
//   dark border with soft drop shadow, NO dark veil hiding the comic art.
//   Enter: 240 ms ease-out-back (c1=1.35, crisp ~6% lift overshoot).
// - Panel pop-out: anchored toward its region (centers smoothly if large), subtle backdrop dim,
//   rounded dark frame + lifted drop shadow.
//   Enter: 320 ms ease-out-expo (0% overshoot, heavier physical weight).
// - Step (left/right click): smooth glide + quick cross-dissolve of previous card, 260 ms.
// - Exit / close: snappy 160 ms ease-in-cubic shrink straight back into the page origin.
const BUBBLE_ENTER_SECS: f64 = 0.24;
const PANEL_ENTER_SECS: f64 = 0.32;
const STEP_SECS: f64 = 0.26;
const EXIT_SECS: f64 = 0.16;
const PANEL_BACKDROP_ALPHA: f32 = 96.0;
const BUBBLE_BACKDROP_ALPHA: f32 = 0.0;

#[inline]
fn ease_out_expo(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t >= 1.0 {
        1.0
    } else {
        1.0 - 2.0_f32.powf(-10.0 * t)
    }
}

#[inline]
fn ease_out_back(t: f32, overshoot: f32) -> f32 {
    let t = t.clamp(0.0, 1.0) - 1.0;
    1.0 + (overshoot + 1.0) * t * t * t + overshoot * t * t
}

#[inline]
fn ease_in_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t
}

#[inline]
fn ease_in_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

#[inline]
fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    let c = Pos2::new(
        lerp_f32(a.center().x, b.center().x, t),
        lerp_f32(a.center().y, b.center().y, t),
    );
    let s = Vec2::new(
        lerp_f32(a.width(), b.width(), t).max(1.0),
        lerp_f32(a.height(), b.height(), t).max(1.0),
    );
    Rect::from_center_size(c, s)
}

fn page_to_screen(region: Rect, page_rect: Rect, page_size: [usize; 2]) -> Rect {
    let pw = (page_size[0] as f32).max(1.0);
    let ph = (page_size[1] as f32).max(1.0);
    let sx = page_rect.width() / pw;
    let sy = page_rect.height() / ph;
    Rect::from_min_max(
        Pos2::new(page_rect.left() + region.left() * sx, page_rect.top() + region.top() * sy),
        Pos2::new(page_rect.left() + region.right() * sx, page_rect.top() + region.bottom() * sy),
    )
}

fn clamp_rect_into(rect: Rect, bounds: Rect, margin: f32) -> Rect {
    let inner = bounds.shrink(margin);
    let mut r = rect;
    if r.width() > inner.width() || r.height() > inner.height() {
        let fit = (inner.width() / r.width().max(1.0)).min(inner.height() / r.height().max(1.0));
        r = Rect::from_center_size(r.center(), r.size() * fit);
    }
    let dx = if r.left() < inner.left() {
        inner.left() - r.left()
    } else if r.right() > inner.right() {
        inner.right() - r.right()
    } else {
        0.0
    };
    let dy = if r.top() < inner.top() {
        inner.top() - r.top()
    } else if r.bottom() > inner.bottom() {
        inner.bottom() - r.bottom()
    } else {
        0.0
    };
    r.translate(Vec2::new(dx, dy))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) enum Mode {
    #[default]
    Bubble,
    Panel,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) enum Trigger {
    #[default]
    Hover,
    Click,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) enum BubbleStyle {
    #[default]
    Bubble, // Transparent cutout following the bubble's exact outline & tail
    Card,   // Rounded rectangular framed card with surrounding comic background
}
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub mode: Mode,
    pub trigger: Trigger,
    pub bubble_style: BubbleStyle,
    /// Optional custom GitHub Releases base URL override for downloading zoom ONNX models.
    pub model_base_url: String,
}

pub(super) struct SegMask {
    pub logits: Vec<f32>,
    pub grid: usize,
    pub stride: f32,
    pub scale: f32,
    pub offset: Vec2,
}

struct Region {
    rect: Rect,
    mask: Option<SegMask>,
}
impl Region {
    fn sample_logit(m: &SegMask, mx: f32, my: f32) -> f32 {
        let max_i = (m.grid.saturating_sub(1)) as f32;
        let fx = (mx - 0.5).clamp(0.0, max_i);
        let fy = (my - 0.5).clamp(0.0, max_i);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(m.grid - 1);
        let y1 = (y0 + 1).min(m.grid - 1);
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let v00 = m.logits[y0 * m.grid + x0];
        let v10 = m.logits[y0 * m.grid + x1];
        let v01 = m.logits[y1 * m.grid + x0];
        let v11 = m.logits[y1 * m.grid + x1];
        let top = v00 + (v10 - v00) * tx;
        let bot = v01 + (v11 - v01) * tx;
        top + (bot - top) * ty
    }

    fn alpha_at(&self, p: Pos2) -> f32 {
        if !self.rect.expand(2.0).contains(p) {
            return 0.0;
        }
        let Some(m) = self.mask.as_ref() else {
            return 1.0;
        };
        let xy = (p.to_vec2() * m.scale + m.offset) / m.stride;
        let logit = Self::sample_logit(m, xy.x, xy.y);
        // Sigmoid probability + crisp anti-aliased edge ramp (smooth curves + intact speech tail)
        let prob = 1.0 / (1.0 + (-logit).exp());
        let edge_lo = 0.50_f32;
        let edge_hi = 0.64_f32;
        let t = ((prob - edge_lo) / (edge_hi - edge_lo)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    fn contains(&self, p: Pos2) -> bool {
        self.alpha_at(p) >= 0.5
    }

    // Transparent cutout following bilinearly-upsampled logit mask with smooth anti-aliased edges
    fn crop_masked(&self, page: &ColorImage) -> (ColorImage, Rect) {
        let padded = self.rect.expand(2.0);
        let start = padded.min.floor();
        let end = padded.max.ceil();
        let pw = page.size[0];
        let ph = page.size[1];
        let x0 = (start.x as usize).min(pw.saturating_sub(1));
        let y0 = (start.y as usize).min(ph.saturating_sub(1));
        let x1 = (end.x as usize).min(pw).max(x0 + 1);
        let y1 = (end.y as usize).min(ph).max(y0 + 1);
        let w = x1 - x0;
        let h = y1 - y0;
        let mut image = ColorImage::new([w, h], Color32::TRANSPARENT);
        for y in 0..h {
            for x in 0..w {
                let p = Pos2::new((x0 + x) as f32 + 0.5, (y0 + y) as f32 + 0.5);
                let a = self.alpha_at(p);
                if a > 0.004 {
                    let src = page[(x0 + x, y0 + y)];
                    image[(x, y)] = Color32::from_rgba_unmultiplied(
                        src.r(),
                        src.g(),
                        src.b(),
                        (src.a() as f32 * a).round().clamp(0.0, 255.0) as u8,
                    );
                }
            }
        }
        (image, Rect::from_min_max(Pos2::new(x0 as f32, y0 as f32), Pos2::new(x1 as f32, y1 as f32)))
    }

    // Note: use a 32x32 smooth anti-aliased edge on crop_masked — also ensure alpha premultiply friendly!
    fn crop_card(&self, page: &ColorImage, pad_px: f32) -> (ColorImage, Rect) {
        let pw = page.size[0] as f32;
        let ph = page.size[1] as f32;
        let x0 = (self.rect.left() - pad_px).floor().max(0.0);
        let y0 = (self.rect.top() - pad_px).floor().max(0.0);
        let x1 = (self.rect.right() + pad_px).ceil().min(pw);
        let y1 = (self.rect.bottom() + pad_px).ceil().min(ph);
        let w = (x1 - x0).max(1.0) as usize;
        let h = (y1 - y0).max(1.0) as usize;
        let mut image = ColorImage::new([w, h], Color32::WHITE);
        let ox = x0 as usize;
        let oy = y0 as usize;
        for y in 0..h {
            for x in 0..w {
                image[(x, y)] = page[(ox + x, oy + y)];
            }
        }
        (image, Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1)))
    }
}

fn shrink_for_cut(r: Rect, frac: f32) -> Rect {
    let dx = r.width() * frac;
    let dy = r.height() * frac;
    Rect::from_min_max(
        Pos2::new(r.left() + dx, r.top() + dy),
        Pos2::new(r.right() - dx, r.bottom() - dy),
    )
}

fn split_by_gutter(items: &[(usize, Rect)], axis_y: bool) -> Vec<Vec<(usize, Rect)>> {
    let mut sorted = items.to_vec();
    sorted.sort_by(|a, b| {
        let ka = if axis_y { a.1.top() } else { a.1.left() };
        let kb = if axis_y { b.1.top() } else { b.1.left() };
        ka.total_cmp(&kb)
    });
    let mut groups: Vec<Vec<(usize, Rect)>> = Vec::new();
    let mut max_end = f32::NEG_INFINITY;
    for item in sorted {
        let (start, end) = if axis_y {
            (item.1.top(), item.1.bottom())
        } else {
            (item.1.left(), item.1.right())
        };
        if groups.is_empty() || start >= max_end {
            groups.push(vec![item]);
            max_end = end;
        } else {
            groups.last_mut().unwrap().push(item);
            max_end = max_end.max(end);
        }
    }
    groups
}

fn soft_split(
    items: &[(usize, Rect)],
    axis_y: bool,
) -> Option<(Vec<(usize, Rect)>, Vec<(usize, Rect)>)> {
    let mut cuts: Vec<f32> = Vec::with_capacity(items.len() * 2);
    for &(_, r) in items {
        if axis_y {
            cuts.push(r.top());
            cuts.push(r.bottom());
        } else {
            cuts.push(r.left());
            cuts.push(r.right());
        }
    }
    let mut best: Option<(f32, Vec<(usize, Rect)>, Vec<(usize, Rect)>)> = None;
    for cut in cuts {
        let mut a = Vec::new();
        let mut b = Vec::new();
        let mut total_overlap = 0.0_f32;
        let mut valid = true;
        for &item in items {
            let r = item.1;
            let (lo, hi, mid) = if axis_y {
                (r.top(), r.bottom(), r.center().y)
            } else {
                (r.left(), r.right(), r.center().x)
            };
            let span = (hi - lo).max(1.0);
            if cut > lo && cut < hi {
                let ov = (hi - cut).min(cut - lo);
                if ov / span >= 0.20 {
                    valid = false;
                    break;
                }
                total_overlap += ov;
            }
            if mid < cut {
                a.push(item);
            } else {
                b.push(item);
            }
        }
        if !valid || a.is_empty() || b.is_empty() {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|(best_ov, _, _)| total_overlap < *best_ov)
        {
            best = Some((total_overlap, a, b));
        }
    }
    best.map(|(_, a, b)| (a, b))
}

fn corner_sort(items: &[(usize, Rect)], rtl: bool) -> Vec<usize> {
    let max_right = items
        .iter()
        .map(|(_, r)| r.right())
        .fold(0.0_f32, f32::max);
    let mut sorted = items.to_vec();
    sorted.sort_by(|a, b| {
        let score = |r: Rect| {
            let dx = if rtl { max_right - r.right() } else { r.left() };
            r.top() * 1.5 + dx
        };
        score(a.1).total_cmp(&score(b.1))
    });
    sorted.into_iter().map(|(idx, _)| idx).collect()
}

fn xy_cut(items: &[(usize, Rect)], rtl: bool) -> Vec<usize> {
    if items.len() <= 1 {
        return items.iter().map(|(i, _)| *i).collect();
    }
    // 1. Clean horizontal gutter (top -> bottom)
    let h = split_by_gutter(items, true);
    if h.len() > 1 {
        return h.into_iter().flat_map(|g| xy_cut(&g, rtl)).collect();
    }
    // 2. Clean vertical gutter (LTR or RTL)
    let mut v = split_by_gutter(items, false);
    if v.len() > 1 {
        if rtl {
            v.reverse();
        }
        return v.into_iter().flat_map(|g| xy_cut(&g, rtl)).collect();
    }
    // 3. Soft-cut XY (slanted / slightly overlapping boxes < 20%)
    if let Some((top, bot)) = soft_split(items, true) {
        return [xy_cut(&top, rtl), xy_cut(&bot, rtl)].concat();
    }
    if let Some((left, right)) = soft_split(items, false) {
        let (first, second) = if rtl { (right, left) } else { (left, right) };
        return [xy_cut(&first, rtl), xy_cut(&second, rtl)].concat();
    }
    // 4. Indivisible pinwheel fallback
    corner_sort(items, rtl)
}

fn order(regions: &mut [Region], rtl: bool) {
    let n = regions.len();
    if n <= 1 {
        return;
    }
    // Shrink boxes solely for cut math (keep original unshrunk rects for hit-test & rendering).
    let shrunk: Vec<Rect> = regions
        .iter()
        .map(|r| shrink_for_cut(r.rect, 0.05))
        .collect();

    // Pull out inset/nested panels (>75% inside a larger enclosing panel).
    let mut parent: Vec<Option<usize>> = vec![None; n];
    for child in 0..n {
        let ca = regions[child].rect.area();
        if ca <= 0.0 {
            continue;
        }
        let mut best: Option<(f32, usize)> = None;
        for cand in 0..n {
            if cand == child {
                continue;
            }
            let pa = regions[cand].rect.area();
            if pa <= ca {
                continue;
            }
            let ov = regions[cand].rect.intersect(regions[child].rect);
            if ov.is_positive() && ov.area() / ca > 0.75 {
                if best.is_none_or(|(best_area, _)| pa < best_area) {
                    best = Some((pa, cand));
                }
            }
        }
        parent[child] = best.map(|(_, p)| p);
    }

    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut roots: Vec<(usize, Rect)> = Vec::new();
    for i in 0..n {
        if let Some(p) = parent[i] {
            children[p].push(i);
        } else {
            roots.push((i, shrunk[i]));
        }
    }

    fn emit(
        idx: usize,
        children: &[Vec<usize>],
        shrunk: &[Rect],
        rtl: bool,
        out: &mut Vec<usize>,
    ) {
        out.push(idx);
        if !children[idx].is_empty() {
            let sub: Vec<(usize, Rect)> =
                children[idx].iter().map(|&c| (c, shrunk[c])).collect();
            for c in xy_cut(&sub, rtl) {
                emit(c, children, shrunk, rtl, out);
            }
        }
    }

    let mut perm = Vec::with_capacity(n);
    for root in xy_cut(&roots, rtl) {
        emit(root, &children, &shrunk, rtl, &mut perm);
    }

    // In-place cycle permutation (zero cloning of 400x400 float masks!)
    apply_perm(regions, &perm);
}

fn apply_perm(regions: &mut [Region], perm: &[usize]) {
    let n = regions.len();
    let mut pos: Vec<usize> = (0..n).collect();
    let mut inv: Vec<usize> = (0..n).collect();
    for i in 0..n {
        let want = perm[i];
        let j = inv[want];
        if i != j {
            regions.swap(i, j);
            let moved = pos[i];
            pos.swap(i, j);
            inv[want] = i;
            inv[moved] = j;
        }
    }
}

// --- Seeneva 3-level hierarchical speech-bubble ordering (panels -> groups -> bubbles) ---
// Baseline constants scaled proportionally by page area against 1988x3056 (clamped >= 0.25 so
// lower-res manga pages keep sensible clustering tolerances).
const SEENEVA_BASE_AREA: f32 = 1988.0 * 3056.0;
const GROUP_MIN_DIFF: f32 = 80.0;
const OBJECT_NEIGHBOUR_MIN_DIFF: f32 = 20.0;
const OBJECT_MIN_DIFF: f32 = 15.0;
const OBJECT_BENEATH: f32 = 0.15;

fn seeneva_scale(page_size: [usize; 2], diff: f32) -> f32 {
    let area = (page_size[0] as f32 * page_size[1] as f32).max(1.0);
    let factor = (area / SEENEVA_BASE_AREA).clamp(0.25, 2.5);
    diff * factor
}

fn rect_distance(a: Rect, b: Rect) -> f32 {
    let dx = (a.left() - b.right()).max(b.left() - a.right()).max(0.0);
    let dy = (a.top() - b.bottom()).max(b.top() - a.bottom()).max(0.0);
    (dx * dx + dy * dy).sqrt()
}

fn fuzzy_cmp_f32(a: f32, b: f32, diff: f32) -> std::cmp::Ordering {
    if (a - b).abs() < diff {
        std::cmp::Ordering::Equal
    } else {
        a.total_cmp(&b)
    }
}

fn default_seeneva_cmp(a: Rect, b: Rect, diff: f32, rtl: bool) -> std::cmp::Ordering {
    match fuzzy_cmp_f32(a.top(), b.top(), diff) {
        std::cmp::Ordering::Equal => {
            if rtl {
                fuzzy_cmp_f32(b.right(), a.right(), diff)
            } else {
                fuzzy_cmp_f32(a.left(), b.left(), diff)
            }
        }
        other => other,
    }
}

/// Seeneva's `GroupObjectComparator` with the RTL `OBJECT_BENEATH` bug FIXED:
/// uses symmetric horizontal overlap `min(r1, r2) - max(l1, l2) >= b_low.width() * 0.15`.
fn group_object_cmp(a_raw: Rect, b_raw: Rect, obj_min_diff: f32, rtl: bool) -> std::cmp::Ordering {
    let snap = |u: f32, v: f32| if (u - v).abs() < obj_min_diff { u.min(v) } else { u };
    let a = Rect::from_min_max(
        Pos2::new(snap(a_raw.left(), b_raw.left()), snap(a_raw.top(), b_raw.top())),
        Pos2::new(snap(a_raw.right(), b_raw.right()), snap(a_raw.bottom(), b_raw.bottom())),
    );
    let b = Rect::from_min_max(
        Pos2::new(snap(b_raw.left(), a_raw.left()), snap(b_raw.top(), a_raw.top())),
        Pos2::new(snap(b_raw.right(), a_raw.right()), snap(b_raw.bottom(), a_raw.bottom())),
    );

    let cmp_x = |r1: Rect, r2: Rect| {
        if rtl {
            r2.right().total_cmp(&r1.right())
        } else {
            r1.left().total_cmp(&r2.left())
        }
    };

    if a.top() == b.top() {
        return cmp_x(a, b);
    }

    let (a_is_top, b_top, b_low) = if a.top() < b.top() {
        (true, a, b)
    } else {
        (false, b, a)
    };
    let top_first = if cmp_x(b_top, b_low) != std::cmp::Ordering::Greater {
        true
    } else {
        // Symmetric horizontal overlap fix (works identically in both LTR and RTL!)
        let x_overlap = b_top.right().min(b_low.right()) - b_top.left().max(b_low.left());
        x_overlap >= b_low.width() * OBJECT_BENEATH
    };
    match (a_is_top, top_first) {
        (true, true) | (false, false) => std::cmp::Ordering::Less,
        _ => std::cmp::Ordering::Greater,
    }
}

/// Orders speech bubbles using Seeneva's 3-level hierarchy:
/// 1. Panels sorted with our Recursive XY-Cut (handles tall-right / L / T manga layouts).
/// 2. Nearby bubbles sharing the same parent panel clustered into `PanelGroup`s (`OBJECT_NEIGHBOUR_MIN_DIFF`).
/// 3. Groups sorted by MBR (`GROUP_MIN_DIFF`), bubbles inside each group sorted by bug-fixed `GroupObjectComparator`.
fn order_bubbles(bubbles: &mut [Region], panels: &[Rect], page_size: [usize; 2], rtl: bool) {
    let nb = bubbles.len();
    if nb <= 1 {
        return;
    }
    if panels.is_empty() {
        // No panel detections — fall back to Recursive XY-Cut directly on bubbles.
        order(bubbles, rtl);
        return;
    }

    let neighbour_dist = seeneva_scale(page_size, OBJECT_NEIGHBOUR_MIN_DIFF);
    let group_diff = seeneva_scale(page_size, GROUP_MIN_DIFF);
    let obj_diff = seeneva_scale(page_size, OBJECT_MIN_DIFF);

    // Step 1: assign each bubble to the intersecting panel with the largest intersection area.
    let mut parent: Vec<Option<usize>> = Vec::with_capacity(nb);
    for b in bubbles.iter() {
        let best = panels
            .iter()
            .enumerate()
            .filter_map(|(pi, pr)| {
                let ov = pr.intersect(b.rect);
                ov.is_positive().then_some((ov.area(), pi))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, pi)| pi);
        parent.push(best);
    }

    // Step 2: flood-fill neighboring bubbles within `neighbour_dist` sharing the same parent panel.
    let mut visited = vec![false; nb];
    struct Group {
        parent_rect: Rect,
        mbr: Rect,
        members: Vec<usize>,
    }
    let mut groups: Vec<Group> = Vec::new();
    for start in 0..nb {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        let my_parent = parent[start];
        let mut stack = vec![start];
        let mut members = Vec::new();
        let mut mbr = bubbles[start].rect;
        while let Some(cur) = stack.pop() {
            members.push(cur);
            mbr = mbr.union(bubbles[cur].rect);
            for cand in 0..nb {
                if visited[cand] || parent[cand] != my_parent {
                    continue;
                }
                if rect_distance(bubbles[cur].rect, bubbles[cand].rect) <= neighbour_dist {
                    visited[cand] = true;
                    stack.push(cand);
                }
            }
        }
        let parent_rect = my_parent.map(|pi| panels[pi]).unwrap_or(mbr);
        groups.push(Group {
            parent_rect,
            mbr,
            members,
        });
    }

    // Step 3: group into panel buckets (synthetic panel per orphan cluster), order panels via
    // Recursive XY-Cut, order groups within each panel via `GROUP_MIN_DIFF`, and order bubbles
    // within each group via bug-fixed `GroupObjectComparator`.
    let mut panel_buckets: Vec<(Option<usize>, Rect, Vec<usize>)> = Vec::new();
    for (gi, g) in groups.iter().enumerate() {
        let p_id = parent[g.members[0]];
        if let Some(pid) = p_id {
            if let Some(b) = panel_buckets.iter_mut().find(|(id, _, _)| *id == Some(pid)) {
                b.2.push(gi);
                continue;
            }
        }
        panel_buckets.push((p_id, g.parent_rect, vec![gi]));
    }

    let shrunk_panels: Vec<(usize, Rect)> = panel_buckets
        .iter()
        .enumerate()
        .map(|(i, (_, r, _))| (i, shrink_for_cut(*r, 0.05)))
        .collect();
    let panel_order = xy_cut(&shrunk_panels, rtl);

    let mut perm = Vec::with_capacity(nb);
    for bi in panel_order {
        let mut g_indices = std::mem::take(&mut panel_buckets[bi].2);
        g_indices.sort_by(|&ga, &gb| {
            default_seeneva_cmp(groups[ga].mbr, groups[gb].mbr, group_diff, rtl)
        });
        for gi in g_indices {
            let mut members = std::mem::take(&mut groups[gi].members);
            members.sort_by(|&ia, &ib| {
                group_object_cmp(bubbles[ia].rect, bubbles[ib].rect, obj_diff, rtl)
            });
            perm.extend(members);
        }
    }
    apply_perm(bubbles, &perm);
}

struct ActiveZoom {
    key: Key,
    index: usize,
    texture: egui::TextureHandle,
    card_rect: Rect,
    from_rect: Rect,
    last_drawn: Rect,
    started_at: f64,
    is_step: bool,
    backdrop_was_open: bool,
    is_cutout: bool,
}

struct ClosingZoom {
    texture: egui::TextureHandle,
    from_rect: Rect,
    to_rect: Rect,
    started_at: f64,
    mode: Mode,
    is_cutout: bool,
}

struct CrossFadePrev {
    texture: egui::TextureHandle,
    rect: Rect,
    started_at: f64,
    mode: Mode,
    is_cutout: bool,
}

type Key = (TextureId, Mode, BubbleStyle, bool);
type Analysis = Result<Vec<Region>, String>;

#[derive(Default)]
pub(crate) struct Zoom {
    cache: VecDeque<(Key, Analysis)>,
    pending: Option<mpsc::Receiver<(Key, Analysis)>>,
    models: Arc<std::sync::Mutex<detect::Models>>,
    downloader: models::Downloader,
    active: Option<ActiveZoom>,
    closing: Option<ClosingZoom>,
    prev_fade: Option<CrossFadePrev>,
    target: Option<(usize, i32)>,
    suppress_hover: bool,
}

fn paint_region(
    painter: &egui::Painter,
    texture_id: TextureId,
    rect: Rect,
    mode: Mode,
    is_cutout: bool,
    alpha_p: f32,
    shadow_p: f32,
) {
    if is_cutout {
        // Pure floating speech bubble cutout (matches Deadpool/Headpool reference):
        // soft silhouette shadow tinted from the bubble's own alpha mask, zero box/border!
        let a = (255.0 * alpha_p.clamp(0.0, 1.0)) as u8;
        let sp = shadow_p.clamp(0.0, 1.0);
        let full_uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        if sp > 0.01 {
            let shadow_col = Color32::from_rgba_unmultiplied(0, 0, 0, (105.0 * sp) as u8);
            painter.image(
                texture_id,
                rect.translate(egui::vec2(0.0, 6.0 * sp)),
                full_uv,
                shadow_col,
            );
            let soft_col = Color32::from_rgba_unmultiplied(0, 0, 0, (48.0 * sp) as u8);
            painter.image(
                texture_id,
                rect.expand(2.5 * sp).translate(egui::vec2(0.0, 9.0 * sp)),
                full_uv,
                soft_col,
            );
        }
        painter.image(texture_id, rect, full_uv, Color32::from_white_alpha(a));
        return;
    }
    paint_card(painter, texture_id, rect, mode, alpha_p, shadow_p);
}

fn paint_card(
    painter: &egui::Painter,
    texture_id: TextureId,
    rect: Rect,
    mode: Mode,
    alpha_p: f32,
    shadow_p: f32,
) {
    let rounding_val = if mode == Mode::Bubble { 9.0_f32 } else { 8.0_f32 };
    let rounding = Rounding::same(rounding_val);

    // Soft grounded drop shadow
    let sp = shadow_p.clamp(0.0, 1.0);
    if sp > 0.01 {
        let y_shift = if mode == Mode::Bubble { 5.0 * sp } else { 10.0 * sp };
        let layers: &[(f32, f32)] = if mode == Mode::Bubble {
            &[(10.0, 28.0), (4.0, 52.0)]
        } else {
            &[(18.0, 32.0), (9.0, 50.0), (3.0, 68.0)]
        };
        for &(spread, alpha) in layers {
            painter.rect_filled(
                rect.expand(spread * (0.35 + 0.65 * sp))
                    .translate(egui::vec2(0.0, y_shift)),
                Rounding::same(rounding_val + spread * 0.45),
                Color32::from_black_alpha((alpha * sp) as u8),
            );
        }
    }

    // Rounded-corner textured mesh (zero square corner poke-through!)
    let a = (255.0 * alpha_p.clamp(0.0, 1.0)) as u8;
    let tint = Color32::from_white_alpha(a);
    let r = rounding_val.min(rect.width() * 0.5).min(rect.height() * 0.5);
    let mut mesh = egui::epaint::Mesh::with_texture(texture_id);
    let c = rect.center();
    let uv_of = |p: Pos2| {
        Pos2::new(
            ((p.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0),
            ((p.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0),
        )
    };
    let center_idx = mesh.vertices.len() as u32;
    mesh.vertices.push(egui::epaint::Vertex {
        pos: c,
        uv: uv_of(c),
        color: tint,
    });
    let corners = [
        (Pos2::new(rect.right() - r, rect.top() + r), -std::f32::consts::FRAC_PI_2, 0.0),
        (Pos2::new(rect.right() - r, rect.bottom() - r), 0.0, std::f32::consts::FRAC_PI_2),
        (Pos2::new(rect.left() + r, rect.bottom() - r), std::f32::consts::FRAC_PI_2, std::f32::consts::PI),
        (Pos2::new(rect.left() + r, rect.top() + r), std::f32::consts::PI, 3.0 * std::f32::consts::FRAC_PI_2),
    ];
    let segs = 6;
    let first_ring = mesh.vertices.len() as u32;
    for (cc, a0, a1) in corners {
        for s in 0..=segs {
            let ang = a0 + (a1 - a0) * (s as f32 / segs as f32);
            let p = Pos2::new(cc.x + ang.cos() * r, cc.y + ang.sin() * r);
            mesh.vertices.push(egui::epaint::Vertex {
                pos: p,
                uv: uv_of(p),
                color: tint,
            });
        }
    }
    let ring_count = (mesh.vertices.len() as u32) - first_ring;
    for i in 0..ring_count {
        let i0 = first_ring + i;
        let i1 = first_ring + ((i + 1) % ring_count);
        mesh.indices.extend_from_slice(&[center_idx, i0, i1]);
    }
    painter.add(egui::Shape::mesh(mesh));

    // Signature dark comic-panel card border (matches guided pop-out reference image!)
    let border_col = Color32::from_rgba_unmultiplied(32, 36, 40, a);
    let inner_hi = Color32::from_rgba_unmultiplied(255, 255, 255, (40.0 * alpha_p) as u8);
    painter.rect_stroke(
        rect.expand(0.5),
        rounding,
        Stroke::new(2.2, border_col),
    );
    painter.rect_stroke(
        rect.shrink(0.8),
        Rounding::same((rounding_val - 1.0).max(2.0)),
        Stroke::new(0.8, inner_hi),
    );
}

impl Zoom {
    pub fn close(&mut self) {
        self.active = None;
        self.closing = None;
        self.prev_fade = None;
        self.target = None;
    }

    pub fn poll_downloads(&mut self) {
        if self.downloader.poll() {
            // Drop cached missing-model errors and reload sessions when models change on disk.
            self.cache.retain(|(_, res)| res.is_ok());
            if let Ok(mut m) = self.models.lock() {
                *m = detect::Models::default();
            }
        }
    }

    pub fn models_ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        p: &crate::ui_theme::Palette,
        settings: &mut Settings,
    ) {
        self.poll_downloads();
        let en = crate::i18n::is_english();
        let progress = self.downloader.current_progress();
        if progress.is_some() {
            ctx.request_repaint();
        }
        let downloading = self.downloader.is_downloading();

        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(if en { "Model release URL" } else { "Model sürüm URL'si" })
                    .font(crate::ui_theme::font_regular(13.5))
                    .color(p.on_surface_variant),
            );
            let edit = egui::TextEdit::singleline(&mut settings.model_base_url)
                .hint_text(models::DEFAULT_BASE_URL)
                .desired_width((ui.available_width() - 80.0).max(160.0));
            ui.add_enabled(!downloading, edit);
            if !settings.model_base_url.trim().is_empty()
                && ui
                    .add_enabled(!downloading, egui::Button::new(if en { "Reset" } else { "Sıfırla" }))
                    .clicked()
            {
                settings.model_base_url.clear();
            }
        });
        ui.add_space(6.0);

        let missing: Vec<&'static models::ModelSpec> = models::MODELS
            .iter()
            .filter(|spec| models::find_model(spec.file).is_none())
            .collect();
        if !missing.is_empty() && !downloading {
            let label = if en {
                "Download all missing models"
            } else {
                "Eksik tüm modelleri indir"
            };
            if ui.button(label).clicked() {
                self.downloader.start(ctx, &settings.model_base_url, missing);
            }
            ui.add_space(6.0);
        } else if downloading {
            if ui.button(if en { "Cancel download" } else { "İndirmeyi iptal et" }).clicked() {
                self.downloader.cancel();
            }
            ui.add_space(6.0);
        }

        for spec in models::MODELS {
            let installed_path = models::find_model(spec.file);
            let downloaded_here = models::is_downloaded(spec.file);
            let is_this = progress.as_ref().is_some_and(|(f, _, _)| f == spec.file);

            egui::Frame::none()
                .fill(p.surface_high)
                .rounding(egui::Rounding::same(10.0))
                .inner_margin(egui::Margin::symmetric(12.0, 10.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(
                                egui::RichText::new(if en { spec.label_en } else { spec.label_tr })
                                    .font(crate::ui_theme::font_medium(14.0))
                                    .color(p.on_surface),
                            );
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} · {}",
                                    if en { spec.role_en } else { spec.role_tr },
                                    models::format_mb(spec.size_bytes)
                                ))
                                .font(crate::ui_theme::font_regular(12.0))
                                .color(p.on_surface_variant),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if is_this {
                                let (_, done, total) = progress.as_ref().unwrap();
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} / {}",
                                        models::format_mb(*done),
                                        models::format_mb(*total)
                                    ))
                                    .font(crate::ui_theme::font_regular(12.0))
                                    .color(p.primary),
                                );
                            } else if installed_path.is_some() {
                                if downloaded_here
                                    && ui
                                        .add_enabled(
                                            !downloading,
                                            egui::Button::new(if en { "Delete" } else { "Sil" }),
                                        )
                                        .clicked()
                                {
                                    if self.downloader.delete(spec) {
                                        self.cache.clear();
                                        if let Ok(mut m) = self.models.lock() {
                                            *m = detect::Models::default();
                                        }
                                    }
                                }
                                ui.label(
                                    egui::RichText::new(if en { "Installed" } else { "Yüklü" })
                                        .font(crate::ui_theme::font_medium(12.5))
                                        .color(p.primary),
                                );
                            } else if ui
                                .add_enabled(
                                    !downloading,
                                    egui::Button::new(if en { "Download" } else { "İndir" }),
                                )
                                .clicked()
                            {
                                self.downloader
                                    .start(ctx, &settings.model_base_url, vec![spec]);
                            }
                        });
                    });
                    if is_this {
                        let (_, done, total) = progress.as_ref().unwrap();
                        let frac = if *total > 0 {
                            (*done as f32 / *total as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        ui.add_space(6.0);
                        ui.add(egui::ProgressBar::new(frac).animate(true));
                    }
                });
            ui.add_space(6.0);
        }

        if let Some(status) = &self.downloader.status {
            ui.label(
                egui::RichText::new(status)
                    .font(crate::ui_theme::font_regular(12.5))
                    .color(if self.downloader.is_error {
                        p.error
                    } else {
                        p.primary
                    }),
            );
            ui.add_space(4.0);
        }
        if let Some(dir) = models::storage_dir() {
            ui.label(
                egui::RichText::new(if en {
                    format!("Downloaded models folder: {}", dir.display())
                } else {
                    format!("İndirilen modeller klasörü: {}", dir.display())
                })
                .font(crate::ui_theme::font_regular(12.0))
                .color(p.on_surface_variant),
            );
        }
    }

    fn begin_close(&mut self, now: f64, page_rect: Rect, page_size: [usize; 2], reduce_motion: bool) {
        if let Some(a) = self.active.take() {
            if !reduce_motion {
                let to_rect = page_to_screen(a.card_rect, page_rect, page_size);
                self.closing = Some(ClosingZoom {
                    texture: a.texture,
                    from_rect: a.last_drawn,
                    to_rect,
                    started_at: now,
                    mode: a.key.1,
                    is_cutout: a.is_cutout,
                });
            }
        }
        self.prev_fade = None;
    }

    pub fn space(&mut self) -> bool {
        if self.active.is_none() && self.target.is_none() {
            return false;
        }
        if let Some(a) = self.active.take() {
            self.closing = Some(ClosingZoom {
                texture: a.texture,
                from_rect: a.last_drawn,
                to_rect: a.from_rect,
                started_at: -1.0,
                mode: a.key.1,
                is_cutout: a.is_cutout,
            });
        }
        self.prev_fade = None;
        self.target = None;
        self.suppress_hover = true;
        true
    }

    pub fn follow(&mut self, page: usize, dir: i32) {
        self.active = None;
        self.closing = None;
        self.prev_fade = None;
        self.target = Some((page, dir));
    }
    pub fn target(&self) -> Option<usize> {
        self.target.map(|t| t.0)
    }
    pub fn active(&self, id: TextureId) -> bool {
        self.active.as_ref().is_some_and(|a| a.key.0 == id)
    }

    fn analyze(&mut self, ctx: &egui::Context, key: Key, page: &Arc<ColorImage>) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(entry) => {
                    self.cache.push_front(entry);
                    self.cache.truncate(8);
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
            }
        }
        if self.cache.iter().any(|e| e.0 == key) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        let models = self.models.clone();
        let page = page.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let page_size = page.size;
            let result = models
                .lock()
                .unwrap()
                .run(&page, key.1, key.2)
                .map(|(mut regions, panels)| {
                    if key.1 == Mode::Bubble {
                        order_bubbles(&mut regions, &panels, page_size, key.3);
                    } else {
                        order(&mut regions, key.3);
                    }
                    regions
                })
                .map_err(|e| e.to_string());
            let _ = tx.send((key, result));
            ctx.request_repaint();
        });
    }

    fn render_closing(&mut self, ui: &egui::Ui, viewport: Rect, now: f64, reduce_motion: bool) {
        let Some(mut closing) = self.closing.take() else {
            return;
        };
        if reduce_motion {
            return;
        }
        if closing.started_at < 0.0 {
            closing.started_at = now;
        }
        let raw_t = ((now - closing.started_at) / EXIT_SECS) as f32;
        if raw_t >= 1.0 {
            return;
        }
        let e = ease_in_cubic(raw_t);
        let inv = (1.0 - e).clamp(0.0, 1.0);
        let draw_rect = lerp_rect(closing.from_rect, closing.to_rect, e);
        let painter = ui
            .ctx()
            .layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                ui.id().with("reader_zoom"),
            ))
            .with_clip_rect(viewport);
        let max_dim = if closing.mode == Mode::Panel {
            PANEL_BACKDROP_ALPHA
        } else {
            BUBBLE_BACKDROP_ALPHA
        };
        if max_dim > 0.0 {
            painter.rect_filled(viewport, 0., Color32::from_black_alpha((max_dim * inv) as u8));
        }
        paint_region(
            &painter,
            closing.texture.id(),
            draw_rect,
            closing.mode,
            closing.is_cutout,
            inv,
            inv,
        );
        ui.ctx().request_repaint();
        self.closing = Some(closing);
    }

    // A nonzero return requests navigation through the reader's normal page loader.
    pub fn show(
        &mut self,
        ui: &egui::Ui,
        viewport: Rect,
        rect: Rect,
        id: TextureId,
        page: &Arc<ColorImage>,
        settings: &Settings,
        rtl: bool,
        page_number: usize,
        reduce_motion: bool,
    ) -> Option<i32> {
        let now = ui.input(|i| i.time);
        let style_key = if settings.mode == Mode::Bubble {
            settings.bubble_style
        } else {
            BubbleStyle::Card
        };
        let key = (id, settings.mode, style_key, rtl);
        if self.active.as_ref().is_some_and(|a| a.key != key) {
            self.active = None;
            self.prev_fade = None;
        }
        if self.target.is_some_and(|t| t.0 != page_number) {
            return Some(0);
        }
        self.analyze(ui.ctx(), key, page);
        let Some((_, result)) = self.cache.iter().find(|e| e.0 == key) else {
            self.render_closing(ui, viewport, now, reduce_motion);
            return self.target.map(|_| 0);
        };
        let regions = match result {
            Ok(r) => r,
            Err(error) => {
                self.target = None;
                ui.painter().text(
                    viewport.center_bottom() - egui::vec2(0., 12.),
                    egui::Align2::CENTER_BOTTOM,
                    error,
                    egui::FontId::proportional(14.),
                    Color32::LIGHT_RED,
                );
                return None;
            }
        };
        if regions.is_empty() {
            // Land cleanly on bubbleless/panelless pages (splash spreads, wordless art) instead of skipping them.
            self.target = None;
            return None;
        }
        let (pointer, left, right) = ui.input(|i| {
            (
                i.pointer.hover_pos(),
                i.pointer.primary_clicked(),
                i.pointer.secondary_clicked(),
            )
        });
        let point = pointer
            .filter(|p| viewport.contains(*p) && rect.contains(*p))
            .map(|p| {
                ((p - rect.min) / rect.size()
                    * egui::vec2(page.size[0] as f32, page.size[1] as f32))
                .to_pos2()
            });
        let hit = point.and_then(|p| {
            regions
                .iter()
                .enumerate()
                .filter(|(_, r)| r.contains(p))
                .min_by(|a, b| a.1.rect.area().total_cmp(&b.1.rect.area()))
                .map(|(i, _)| i)
        });
        let use_cutout = settings.mode == Mode::Bubble && settings.bubble_style == BubbleStyle::Bubble;
        if let Some(a) = &self.active {
            if a.is_cutout != use_cutout {
                self.active = None;
                self.prev_fade = None;
            }
        }
        let current = self.active.as_ref().map(|a| a.index);
        let next = if let Some((_, dir)) = self.target.take() {
            Some(if dir > 0 { 0 } else { regions.len() - 1 })
        } else if settings.trigger == Trigger::Hover {
            if hit.is_none() {
                self.suppress_hover = false;
            }
            if self.suppress_hover {
                None
            } else {
                hit
            }
        } else if let Some(index) = current {
            if pointer.is_some_and(|p| viewport.contains(p)) && (left || right) {
                let dir = if right { -1 } else { 1 };
                let next = index as i32 + dir;
                if next < 0 || next >= regions.len() as i32 {
                    return Some(dir);
                }
                Some(next as usize)
            } else {
                current
            }
        } else if left {
            hit
        } else {
            None
        };
        let Some(index) = next else {
            self.begin_close(now, rect, page.size, reduce_motion);
            self.render_closing(ui, viewport, now, reduce_motion);
            return None;
        };

        if current != Some(index) {
            let (crop, card_rect) = if use_cutout {
                regions[index].crop_masked(page)
            } else {
                let pad_px = if settings.mode == Mode::Bubble {
                    (regions[index].rect.width().min(regions[index].rect.height()) * 0.06)
                        .clamp(4.0, 14.0)
                } else {
                    2.0
                };
                regions[index].crop_card(page, pad_px)
            };
            let texture = ui
                .ctx()
                .load_texture(format!("reader_zoom_{index}"), crop, egui::TextureOptions::LINEAR);
            let origin_rect = page_to_screen(card_rect, rect, page.size);
            // Only glide-morph + cross-fade in Click-mode Panel stepping!
            // In Bubble / Hover mode, morphing two adjacent speech bubbles causes double-exposed
            // ghost text & mismatched box shapes. Pop each bubble cleanly from its own origin instead.
            let should_step = settings.mode == Mode::Panel && settings.trigger == Trigger::Click;
            let (from_rect, is_step, backdrop_was_open) = if let Some(prev) = self.active.take() {
                if should_step && !reduce_motion {
                    self.prev_fade = Some(CrossFadePrev {
                        texture: prev.texture,
                        rect: prev.last_drawn,
                        started_at: now,
                        mode: prev.key.1,
                        is_cutout: prev.is_cutout,
                    });
                    (prev.last_drawn, true, true)
                } else {
                    self.prev_fade = None;
                    (origin_rect, false, true)
                }
            } else {
                self.closing = None;
                self.prev_fade = None;
                (origin_rect, false, false)
            };
            self.active = Some(ActiveZoom {
                key,
                index,
                texture,
                card_rect,
                from_rect,
                last_drawn: from_rect,
                started_at: now,
                is_step,
                backdrop_was_open,
                is_cutout: use_cutout,
            });
        }

        let active = self.active.as_mut().unwrap();
        let origin_rect = page_to_screen(active.card_rect, rect, page.size);
        let size = active.texture.size_vec2();
        let target_rect = if settings.mode == Mode::Bubble {
            // In-place pop-out anchored right over the speech bubble itself (clamped cleanly into viewport)
            let desired_scale = (2.15 * rect.width() / page.size[0] as f32)
                .min((viewport.width() * 0.72) / size.x.max(1.0))
                .min((viewport.height() * 0.55) / size.y.max(1.0));
            let pop_size = (size * desired_scale).max(origin_rect.size() * 1.15);
            clamp_rect_into(
                Rect::from_center_size(origin_rect.center(), pop_size),
                viewport,
                16.0,
            )
        } else {
            // Panel mode: moderate comfortable lift (reduced from 88% -> 72% viewport & max 1.85x)
            let fit = (viewport.width() / size.x.max(1.0))
                .min(viewport.height() / size.y.max(1.0))
                * 0.72;
            let scale = fit.min(1.85 * rect.width() / page.size[0] as f32);
            let raw_center = Pos2::new(
                lerp_f32(origin_rect.center().x, viewport.center().x, 0.72),
                lerp_f32(origin_rect.center().y, viewport.center().y, 0.72),
            );
            clamp_rect_into(Rect::from_center_size(raw_center, size * scale), viewport, 18.0)
        };

        let duration = if active.is_step {
            STEP_SECS
        } else if settings.mode == Mode::Panel {
            PANEL_ENTER_SECS
        } else {
            BUBBLE_ENTER_SECS
        };
        let raw_t = if reduce_motion {
            1.0
        } else {
            ((now - active.started_at) / duration).clamp(0.0, 1.0) as f32
        };

        let pos_ease = if active.is_step {
            ease_in_out_cubic(raw_t)
        } else if settings.mode == Mode::Panel {
            ease_out_expo(raw_t)
        } else {
            ease_out_back(raw_t, 1.35)
        };
        let backdrop_p = if active.backdrop_was_open || reduce_motion {
            1.0
        } else {
            ease_out_expo((raw_t * 1.25).clamp(0.0, 1.0))
        };
        let alpha_p = if active.is_step || reduce_motion || active.is_cutout {
            1.0
        } else {
            ease_out_expo((raw_t * 1.9).clamp(0.0, 1.0))
        };

        let draw_rect = lerp_rect(active.from_rect, target_rect, pos_ease);
        active.last_drawn = draw_rect;

        let painter = ui
            .ctx()
            .layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                ui.id().with("reader_zoom"),
            ))
            .with_clip_rect(viewport);

        // Ambient backdrop: Panel gets a mild dim so art stays readable; Bubble keeps page bright!
        let max_dim = if settings.mode == Mode::Panel {
            PANEL_BACKDROP_ALPHA
        } else {
            BUBBLE_BACKDROP_ALPHA
        };
        if max_dim > 0.0 {
            painter.rect_filled(
                viewport,
                0.,
                Color32::from_black_alpha((max_dim * backdrop_p) as u8),
            );
        }

        // Cross-fade outgoing card when stepping left/right-click
        if let Some(prev) = self.prev_fade.take() {
            let ft = ((now - prev.started_at) / 0.16) as f32;
            if ft < 1.0 && !reduce_motion {
                let fa = (1.0 - ease_in_cubic(ft)).clamp(0.0, 1.0);
                let prev_rect = lerp_rect(prev.rect, prev.rect.shrink(prev.rect.width() * 0.04), ft);
                paint_region(
                    &painter,
                    prev.texture.id(),
                    prev_rect,
                    prev.mode,
                    prev.is_cutout,
                    fa * 0.85,
                    fa * 0.6,
                );
                self.prev_fade = Some(prev);
            }
        }

        // Hero popped-out bubble cutout or rounded card
        let shadow_p = backdrop_p * (0.35 + 0.65 * pos_ease.min(1.0));
        paint_region(
            &painter,
            active.texture.id(),
            draw_rect,
            settings.mode,
            active.is_cutout,
            alpha_p,
            shadow_p,
        );

        if raw_t < 1.0 || self.prev_fade.is_some() {
            ui.ctx().request_repaint();
        }
        Some(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direction_and_rows() {
        let mut regions = [(0., 0.), (100., 5.), (0., 120.)].map(|(x, y)| Region {
            rect: Rect::from_min_size(egui::pos2(x, y), egui::vec2(80., 80.)),
            mask: None,
        });
        order(&mut regions, true);
        assert_eq!(regions[0].rect.left(), 100.);
        assert_eq!(regions[2].rect.top(), 120.);
        order(&mut regions, false);
        assert_eq!(regions[0].rect.left(), 0.);
    }

    #[test]
    fn xy_cut_tall_right_and_nested_inset_and_bleed() {
        // Tall right panel + two stacked left panels (RTL -> right, top-left, bottom-left)
        let mut manga = [
            (0., 0., 100., 100.),
            (0., 110., 100., 100.),
            (110., 0., 100., 210.),
        ]
        .map(|(x, y, w, h)| Region {
            rect: Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h)),
            mask: None,
        });
        order(&mut manga, true);
        assert_eq!(manga[0].rect.left(), 110.);
        assert_eq!(manga[1].rect.top(), 0.);
        assert_eq!(manga[2].rect.top(), 110.);

        // Nested inset (>75% inside parent) splices immediately after its parent
        let mut nested = [
            (0., 0., 300., 200.),  // parent
            (10., 10., 60., 50.),  // inset inside parent
            (0., 220., 300., 150.), // bottom panel
        ]
        .map(|(x, y, w, h)| Region {
            rect: Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h)),
            mask: None,
        });
        order(&mut nested, false);
        assert_eq!(nested[0].rect.width(), 300.);
        assert_eq!(nested[0].rect.top(), 0.);
        assert_eq!(nested[1].rect.width(), 60.);
        assert_eq!(nested[2].rect.top(), 220.);

        // Slight YOLO box bleed (6px overlap) still splits cleanly via 5% shrink
        let mut bleed = [
            (106., 0., 100., 200.),
            (0., 0., 112., 98.),
            (0., 94., 112., 106.),
        ]
        .map(|(x, y, w, h)| Region {
            rect: Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h)),
            mask: None,
        });
        order(&mut bleed, true);
        assert_eq!(bleed[0].rect.left(), 106.);
        assert_eq!(bleed[1].rect.top(), 0.);
        assert_eq!(bleed[2].rect.top(), 94.);

        // Soft-cut XY handles slight vertical overlap (<20%)
        let mut soft = [
            (0., 0., 150., 100.),
            (160., 0., 150., 100.),
            (0., 86., 310., 100.), // 14px vertical overlap (<20% of 100px)
        ]
        .map(|(x, y, w, h)| Region {
            rect: Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h)),
            mask: None,
        });
        order(&mut soft, false);
        assert_eq!(soft[0].rect.left(), 0.);
        assert_eq!(soft[0].rect.top(), 0.);
        assert_eq!(soft[1].rect.left(), 160.);
        assert_eq!(soft[2].rect.top(), 86.);
    }

    #[test]
    fn seeneva_hierarchical_bubble_ordering_and_rtl_fix() {
        let page_size = [1041, 1600];
        let panels = vec![
            Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(500., 600.)),   // left panel
            Rect::from_min_size(egui::pos2(520., 0.), egui::vec2(500., 600.)), // right panel
        ];
        // Panel 0's bottom bubble sits LOWER than Panel 1's top bubble — in LTR, Panel 0 MUST finish first!
        let mut bubbles = [
            (550., 40., 120., 80.),  // panel 1 top
            (40., 450., 120., 80.),  // panel 0 bottom
            (40., 40., 120., 80.),   // panel 0 top
        ]
        .map(|(x, y, w, h)| Region {
            rect: Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h)),
            mask: None,
        });
        order_bubbles(&mut bubbles, &panels, page_size, false);
        assert_eq!(bubbles[0].rect.left(), 40.);
        assert_eq!(bubbles[0].rect.top(), 40.);
        assert_eq!(bubbles[1].rect.left(), 40.);
        assert_eq!(bubbles[1].rect.top(), 450.);
        assert_eq!(bubbles[2].rect.left(), 550.);

        // RTL OBJECT_BENEATH bug fix:
        // Two separated diagonal bubbles: right-upper vs left-lower (no horizontal overlap).
        // In RTL, right-upper must come BEFORE left-lower!
        let p_single = vec![Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(1000., 600.))];
        let mut rtl_pair = [
            (100., 120., 150., 100.), // left-lower (separated horizontally)
            (600., 80., 150., 100.),  // right-upper
        ]
        .map(|(x, y, w, h)| Region {
            rect: Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h)),
            mask: None,
        });
        order_bubbles(&mut rtl_pair, &p_single, page_size, true);
        assert_eq!(rtl_pair[0].rect.left(), 600.);
        assert_eq!(rtl_pair[1].rect.left(), 100.);

        // Stacked RTL bubbles where lower bubble overlaps upper bubble horizontally (>15%):
        // upper bubble MUST come BEFORE lower bubble even if shifted slightly left.
        let mut rtl_stack = [
            (360., 180., 160., 100.), // lower, shifted slightly left, >15% overlap
            (400., 60., 160., 100.),  // upper
        ]
        .map(|(x, y, w, h)| Region {
            rect: Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h)),
            mask: None,
        });
        order_bubbles(&mut rtl_stack, &p_single, page_size, true);
        assert_eq!(rtl_stack[0].rect.top(), 60.);
        assert_eq!(rtl_stack[1].rect.top(), 180.);
    }

    #[test]
    #[ignore = "requires the three ONNX models and MIKEYOMI_ZOOM_TEST_PAGE"]
    fn real_page() {
        let image = image::open(std::env::var("MIKEYOMI_ZOOM_TEST_PAGE").unwrap())
            .unwrap()
            .to_rgba8();
        let page = ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        );
        let mut models = detect::Models::default();
        for mode in [Mode::Bubble, Mode::Panel] {
            let (regions, _) = models.run(&page, mode, BubbleStyle::Bubble).unwrap();
            println!(
                "{mode:?}: {} regions, {} masks",
                regions.len(),
                regions.iter().filter(|r| r.mask.is_some()).count()
            );
            assert!(!regions.is_empty());
            for region in regions {
                assert!(region.crop_card(&page, 4.0).0.pixels.iter().any(|p| p.a() > 0));
            }
        }
    }
}
