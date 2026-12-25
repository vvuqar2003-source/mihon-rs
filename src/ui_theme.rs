//! Mikeyomi (Material 3 / Material You) look & feel for the egui desktop UI.
//!
//! Colors are taken from Mikeyomi's default `TachiyomiColorScheme`
//! (`eu.kanade.presentation.theme.colorscheme.TachiyomiColorScheme`), dark and light variants.
//! Also provides Roboto-like typography (Segoe UI on Windows), hand-drawn Material-style vector
//! icons and a few Material 3 widgets (buttons, chips, switches, search field, navigation items).

use crate::settings::AccentColor;
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontFamily, FontId, Pos2, Rect, Response, Rounding, Sense,
    Stroke, Ui, Vec2,
};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Multiplier applied to cover corner radii (0 = square, 1 = standard, 1.8 = very round).
static COVER_CORNER_SCALE_BITS: AtomicU32 = AtomicU32::new(0x3F80_0000);

pub fn set_cover_corner_scale(scale: f32) {
    COVER_CORNER_SCALE_BITS.store(scale.max(0.0).to_bits(), Ordering::Relaxed);
}

pub fn cover_corner_scale() -> f32 {
    f32::from_bits(COVER_CORNER_SCALE_BITS.load(Ordering::Relaxed))
}

// ---------------------------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct Palette {
    pub primary: Color32,
    pub on_primary: Color32,
    pub primary_container: Color32,
    pub on_primary_container: Color32,
    pub secondary: Color32,
    pub on_secondary: Color32,
    pub secondary_container: Color32,
    pub on_secondary_container: Color32,
    pub tertiary: Color32,
    pub on_tertiary: Color32,
    pub tertiary_container: Color32,
    pub on_tertiary_container: Color32,
    pub background: Color32,
    pub on_background: Color32,
    pub surface: Color32,
    pub on_surface: Color32,
    pub surface_variant: Color32,
    pub on_surface_variant: Color32,
    pub error: Color32,
    pub on_error: Color32,
    pub error_container: Color32,
    pub on_error_container: Color32,
    pub outline: Color32,
    pub outline_variant: Color32,
    pub surface_lowest: Color32,
    pub surface_low: Color32,
    pub surface_container: Color32,
    pub surface_high: Color32,
    pub surface_highest: Color32,
    pub is_dark: bool,
    pub desktop: bool,
}

fn c(hex: u32) -> Color32 {
    Color32::from_rgb(
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    )
}

impl Palette {
    /// Mikeyomi default dark theme (`TachiyomiColorScheme.darkScheme`).
    pub fn mikeyomi_dark() -> Self {
        Self {
            primary: c(0xB0C6FF),
            on_primary: c(0x002D6E),
            primary_container: c(0x00429B),
            on_primary_container: c(0xD9E2FF),
            secondary: c(0xB0C6FF),
            on_secondary: c(0x002D6E),
            secondary_container: c(0x00429B),
            on_secondary_container: c(0xD9E2FF),
            tertiary: c(0x7ADC77),
            on_tertiary: c(0x003909),
            tertiary_container: c(0x005312),
            on_tertiary_container: c(0x95F990),
            background: c(0x1B1B1F),
            on_background: c(0xE3E2E6),
            surface: c(0x1B1B1F),
            on_surface: c(0xE3E2E6),
            surface_variant: c(0x211F26),
            on_surface_variant: c(0xC5C6D0),
            error: c(0xFFB4AB),
            on_error: c(0x690005),
            error_container: c(0x93000A),
            on_error_container: c(0xFFDAD6),
            outline: c(0x8F9099),
            outline_variant: c(0x44464F),
            surface_lowest: c(0x1A181D),
            surface_low: c(0x1E1C22),
            surface_container: c(0x211F26),
            surface_high: c(0x292730),
            surface_highest: c(0x302E38),
            is_dark: true,
            desktop: false,
        }
    }

    /// Mikeyomi default light theme (`TachiyomiColorScheme.lightScheme`).
    pub fn mikeyomi_light() -> Self {
        Self {
            primary: c(0x0058CA),
            on_primary: c(0xFFFFFF),
            primary_container: c(0xD9E2FF),
            on_primary_container: c(0x001945),
            secondary: c(0x0058CA),
            on_secondary: c(0xFFFFFF),
            secondary_container: c(0xD9E2FF),
            on_secondary_container: c(0x001945),
            tertiary: c(0x006E1B),
            on_tertiary: c(0xFFFFFF),
            tertiary_container: c(0x95F990),
            on_tertiary_container: c(0x002203),
            background: c(0xFEFBFF),
            on_background: c(0x1B1B1F),
            surface: c(0xFEFBFF),
            on_surface: c(0x1B1B1F),
            surface_variant: c(0xF3EDF7),
            on_surface_variant: c(0x44464F),
            error: c(0xBA1A1A),
            on_error: c(0xFFFFFF),
            error_container: c(0xFFDAD6),
            on_error_container: c(0x410002),
            outline: c(0x757780),
            outline_variant: c(0xC5C6D0),
            surface_lowest: c(0xF5F1F8),
            surface_low: c(0xF7F2FA),
            surface_container: c(0xF3EDF7),
            surface_high: c(0xFCF7FF),
            surface_highest: c(0xFCF7FF),
            is_dark: false,
            desktop: false,
        }
    }

    /// Builds the palette for the chosen theme, accent color and OLED-black option.
    pub fn for_theme(dark: bool, accent: AccentColor, oled_black: bool) -> Self {
        let mut pal = if dark {
            Self::mikeyomi_dark()
        } else {
            Self::mikeyomi_light()
        };
        pal.apply_accent(accent);
        if dark && oled_black {
            pal.apply_oled();
        }
        pal
    }

    /// Seed color used for the accent swatch in Settings.
    pub fn accent_seed_rgb(accent: AccentColor) -> (u8, u8, u8) {
        match accent {
            AccentColor::Blue => (0x4C, 0x8D, 0xF6),
            AccentColor::Purple => (0x8B, 0x5C, 0xF6),
            AccentColor::Green => (0x2E, 0xB8, 0x6A),
            AccentColor::Orange => (0xF5, 0x8A, 0x2E),
            AccentColor::Pink => (0xEC, 0x5C, 0x9A),
            AccentColor::Teal => (0x16, 0xB8, 0xA6),
        }
    }

    pub fn accent_swatch(accent: AccentColor) -> Color32 {
        let (r, g, b) = Self::accent_seed_rgb(accent);
        Color32::from_rgb(r, g, b)
    }

    /// Recolors the Material primary/secondary/tertiary roles from the accent hue while keeping
    /// the neutral Mikeyomi surface palette. Mikeyomi blue is the original palette and is left as-is.
    fn apply_accent(&mut self, accent: AccentColor) {
        if accent == AccentColor::Blue {
            return;
        }
        let (r, g, b) = Self::accent_seed_rgb(accent);
        let (h, s, _) = rgb_to_hsl(r, g, b);
        let h3 = (h + 52.0) % 360.0;
        if self.is_dark {
            self.primary = hsl_to_color(h, s.clamp(0.55, 0.86), 0.80);
            self.on_primary = hsl_to_color(h, 0.65, 0.14);
            self.primary_container = hsl_to_color(h, 0.62, 0.32);
            self.on_primary_container = hsl_to_color(h, 0.78, 0.91);
            self.secondary = hsl_to_color(h, 0.32, 0.78);
            self.on_secondary = hsl_to_color(h, 0.40, 0.16);
            self.secondary_container = hsl_to_color(h, 0.34, 0.31);
            self.on_secondary_container = hsl_to_color(h, 0.45, 0.90);
            self.tertiary = hsl_to_color(h3, 0.45, 0.75);
            self.on_tertiary = hsl_to_color(h3, 0.50, 0.15);
            self.tertiary_container = hsl_to_color(h3, 0.42, 0.28);
            self.on_tertiary_container = hsl_to_color(h3, 0.55, 0.90);
        } else {
            self.primary = hsl_to_color(h, s.clamp(0.55, 0.80), 0.40);
            self.on_primary = hsl_to_color(h, 0.35, 0.99);
            self.primary_container = hsl_to_color(h, 0.65, 0.89);
            self.on_primary_container = hsl_to_color(h, 0.70, 0.17);
            self.secondary = hsl_to_color(h, 0.35, 0.42);
            self.on_secondary = hsl_to_color(h, 0.35, 0.99);
            self.secondary_container = hsl_to_color(h, 0.38, 0.90);
            self.on_secondary_container = hsl_to_color(h, 0.50, 0.17);
            self.tertiary = hsl_to_color(h3, 0.45, 0.36);
            self.on_tertiary = hsl_to_color(h3, 0.35, 0.99);
            self.tertiary_container = hsl_to_color(h3, 0.45, 0.86);
            self.on_tertiary_container = hsl_to_color(h3, 0.55, 0.15);
        }
    }

    /// Pure-black surfaces for OLED displays, keeping the colored accents and readable text.
    fn apply_oled(&mut self) {
        self.background = c(0x000000);
        self.on_background = c(0xECEBEF);
        self.surface = c(0x000000);
        self.on_surface = c(0xECEBEF);
        self.surface_lowest = c(0x000000);
        self.surface_low = c(0x060608);
        self.surface_variant = c(0x0D0D10);
        self.surface_container = c(0x0B0B0E);
        self.surface_high = c(0x141418);
        self.surface_highest = c(0x1D1D22);
        self.outline_variant = c(0x34343C);
        self.on_surface_variant = c(0xC5C6D0);
    }

    pub fn alpha(color: Color32, alpha: u8) -> Color32 {
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
    }

    pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
        let t = t.clamp(0.0, 1.0);
        let m = |x: u8, y: u8| ((x as f32) * (1.0 - t) + (y as f32) * t).round() as u8;
        Color32::from_rgba_unmultiplied(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()), 255)
    }
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let r = r as f32 / 255.0;
    let g = g as f32 / 255.0;
    let b = b as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    if (max - min).abs() < f32::EPSILON {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

fn hsl_to_color(h: f32, s: f32, l: f32) -> Color32 {
    let h = ((h % 360.0) + 360.0) % 360.0 / 360.0;
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);
    if s <= f32::EPSILON {
        let v = (l * 255.0).round() as u8;
        return Color32::from_rgb(v, v, v);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue_to_rgb = |mut t: f32| -> f32 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgb(
        to_u8(hue_to_rgb(h + 1.0 / 3.0)),
        to_u8(hue_to_rgb(h)),
        to_u8(hue_to_rgb(h - 1.0 / 3.0)),
    )
}

pub fn apply_visuals(ctx: &egui::Context, pal: &Palette) {
    let mut visuals = if pal.is_dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.panel_fill = pal.surface;
    visuals.window_fill = pal.surface_high;
    visuals.extreme_bg_color = pal.surface_high;
    visuals.faint_bg_color = pal.surface_high;
    visuals.override_text_color = Some(pal.on_surface);
    visuals.selection.bg_fill = pal.primary_container;
    visuals.selection.stroke = Stroke::new(1.0, pal.on_primary_container);
    visuals.hyperlink_color = pal.primary;
    visuals.window_rounding = Rounding::same(16.0);
    visuals.menu_rounding = Rounding::same(12.0);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, pal.outline_variant);
    visuals.widgets.noninteractive.bg_fill = pal.surface_low;
    visuals.widgets.inactive.bg_fill = pal.surface_high;
    visuals.widgets.inactive.weak_bg_fill = pal.surface_high;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, pal.on_surface_variant);
    visuals.widgets.hovered.bg_fill = pal.surface_highest;
    visuals.widgets.hovered.weak_bg_fill = pal.surface_highest;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, pal.on_surface);
    visuals.widgets.active.bg_fill = pal.surface_highest;
    visuals.widgets.active.weak_bg_fill = pal.surface_highest;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, pal.primary);
    visuals.widgets.open.bg_fill = pal.surface_high;
    visuals.widgets.open.weak_bg_fill = pal.surface_high;
    ctx.set_visuals(visuals);
    ctx.style_mut(|style| {
        style.spacing.scroll = egui::style::ScrollStyle::solid();
        style.spacing.scroll.floating = true;
        style.spacing.scroll.bar_width = 6.0;
    });
}

/// Soft ambient background used behind all main screens: a faint vertical tonal wash plus two
/// low-alpha radial glows so dark content does not look flat and light cards stand out.
pub fn paint_ambient_background(ui: &Ui, pal: &Palette) {
    let rect = ui.max_rect();
    let painter = ui.painter();
    painter.rect_filled(rect, Rounding::ZERO, pal.surface);
    let (top_strength, bottom_strength) = if pal.is_dark { (0.065, 0.045) } else { (0.04, 0.028) };
    let top_left = Palette::mix(pal.surface, pal.primary, top_strength);
    let top_right = Palette::mix(pal.surface, pal.primary, top_strength * 1.45);
    let bottom_left = Palette::mix(pal.surface, pal.tertiary, bottom_strength * 1.15);
    let bottom_right = Palette::mix(pal.surface, pal.tertiary, bottom_strength * 0.55);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top_left);
    mesh.colored_vertex(rect.right_top(), top_right);
    mesh.colored_vertex(rect.right_bottom(), bottom_right);
    mesh.colored_vertex(rect.left_bottom(), bottom_left);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// Tinted backdrop for the manga detail hero. `tint` can come from the cover's average color;
/// it fades to the normal surface towards the right and bottom.
pub fn paint_hero_backdrop(ui: &Ui, pal: &Palette, rect: Rect, tint: Option<Color32>) {
    let tint = tint.unwrap_or(pal.primary);
    let strength = if pal.is_dark { 34u8 } else { 20u8 };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), Palette::alpha(tint, strength));
    mesh.colored_vertex(rect.right_top(), Palette::alpha(tint, strength / 4));
    mesh.colored_vertex(rect.left_bottom(), Color32::TRANSPARENT);
    mesh.colored_vertex(rect.right_bottom(), Color32::TRANSPARENT);
    mesh.add_triangle(0, 1, 3);
    mesh.add_triangle(0, 3, 2);
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// Subtle hairline used to separate top bars and bottom navigation from content.
pub fn paint_hairline(painter: &egui::Painter, from: Pos2, to: Pos2, pal: &Palette) {
    painter.line_segment(
        [from, to],
        Stroke::new(1.0, Palette::alpha(pal.outline_variant, if pal.is_dark { 120 } else { 150 })),
    );
}

// ---------------------------------------------------------------------------------------------
// Typography
// ---------------------------------------------------------------------------------------------

static FONTS_LOADED: AtomicBool = AtomicBool::new(false);

fn read_first_font(paths: &[&str]) -> Option<Vec<u8>> {
    paths.iter().find_map(|path| std::fs::read(path).ok())
}

pub fn install_fonts(ctx: &egui::Context) {
    let regular_paths: &[&str] = if cfg!(windows) {
        &[r"C:\Windows\Fonts\segoeui.ttf"]
    } else {
        &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/liberation2/LiberationSans-Regular.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
        ]
    };
    let semibold_paths: &[&str] = if cfg!(windows) {
        &[r"C:\Windows\Fonts\seguisb.ttf"]
    } else {
        &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/truetype/liberation2/LiberationSans-Bold.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
            "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Bold.ttf",
        ]
    };
    let bold_paths: &[&str] = if cfg!(windows) {
        &[r"C:\Windows\Fonts\segoeuib.ttf"]
    } else {
        semibold_paths
    };
    let regular = read_first_font(regular_paths);
    let semibold = read_first_font(semibold_paths);
    let bold = read_first_font(bold_paths);
    if let (Some(regular), Some(semibold)) = (regular, semibold) {
        let bold = bold.unwrap_or_else(|| semibold.clone());
        let mut fonts = egui::FontDefinitions::default();
        fonts
            .font_data
            .insert("mikeyomi-regular".into(), egui::FontData::from_owned(regular).into());
        fonts
            .font_data
            .insert("mikeyomi-semibold".into(), egui::FontData::from_owned(semibold).into());
        fonts
            .font_data
            .insert("mikeyomi-bold".into(), egui::FontData::from_owned(bold).into());
        for (family, font) in [
            ("mikeyomi-regular", "mikeyomi-regular"),
            ("mikeyomi-medium", "mikeyomi-semibold"),
            ("mikeyomi-bold", "mikeyomi-bold"),
        ] {
            fonts
                .families
                .insert(FontFamily::Name(family.into()), vec![font.to_owned()]);
        }
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "mikeyomi-regular".into());
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "mikeyomi-regular".into());
        ctx.set_fonts(fonts);
        FONTS_LOADED.store(true, Ordering::Relaxed);
    }
}

pub fn font_regular(size: f32) -> FontId {
    if FONTS_LOADED.load(Ordering::Relaxed) {
        FontId::new(size, FontFamily::Name("mikeyomi-regular".into()))
    } else {
        FontId::proportional(size)
    }
}

pub fn font_medium(size: f32) -> FontId {
    if FONTS_LOADED.load(Ordering::Relaxed) {
        FontId::new(size, FontFamily::Name("mikeyomi-medium".into()))
    } else {
        FontId::proportional(size)
    }
}

pub fn font_bold(size: f32) -> FontId {
    if FONTS_LOADED.load(Ordering::Relaxed) {
        FontId::new(size, FontFamily::Name("mikeyomi-bold".into()))
    } else {
        FontId::proportional(size)
    }
}

fn measure(ctx: &egui::Context, text: &str, font: &FontId) -> f32 {
    ctx.fonts(|f| {
        f.layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE)
            .size()
            .x
    })
}

/// Shortens `text` with an ellipsis so it fits in `max_width` pixels.
pub fn ellipsize(ctx: &egui::Context, text: &str, font: &FontId, max_width: f32) -> String {
    if max_width <= 0.0 {
        return String::new();
    }
    if measure(ctx, text, font) <= max_width {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    let mut best = String::from("…");
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let mut candidate: String = chars[..mid.min(chars.len())].iter().collect();
        candidate.push('…');
        if measure(ctx, &candidate, font) <= max_width {
            best = candidate;
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    best
}

/// Wraps `text` into at most `max_lines` lines, ellipsizing the last line if needed.
pub fn wrap_lines(
    ctx: &egui::Context,
    text: &str,
    font: &FontId,
    max_width: f32,
    max_lines: usize,
) -> Vec<String> {
    if max_lines == 0 || max_width <= 0.0 {
        return Vec::new();
    }
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut i = 0;
    while i < words.len() {
        let word = words[i];
        if lines.len() + 1 == max_lines {
            // Last allowed line: take everything that's left, ellipsize if needed.
            let mut rest = current.clone();
            for (j, w) in words[i..].iter().enumerate() {
                if j > 0 || !rest.is_empty() {
                    rest.push(' ');
                }
                rest.push_str(w);
            }
            lines.push(ellipsize(ctx, &rest, font, max_width));
            return lines;
        }
        let candidate = if current.is_empty() {
            word.to_owned()
        } else {
            format!("{current} {word}")
        };
        if measure(ctx, &candidate, font) <= max_width || current.is_empty() {
            if current.is_empty() && measure(ctx, &word, font) > max_width {
                // A single very long word.
                current = ellipsize(ctx, word, font, max_width);
            } else {
                current = candidate;
            }
            i += 1;
        } else {
            lines.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines.truncate(max_lines);
    lines
}

// ---------------------------------------------------------------------------------------------
// Vector icons (Material Symbols style, 24x24 grid)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Computer,
    MenuBook,
    Updates,
    History,
    Explore,
    More,
    Search,
    Back,
    ArrowRight,
    Refresh,
    Globe,
    Sort,
    Filter,
    Favorite,
    FavoriteBorder,
    Play,
    Close,
    Settings,
    Extension,
    Download,
    Check,
    ChevronRight,
    Info,
    Trash,
    Plus,
    Bookmark,
    BookmarkFilled,
    Folder,
    Theme,
    Clean,
    Cloud,
    File,
    Translate,
}

pub fn paint_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32, stroke_w: f32) {
    let center = rect.center();
    let scale = rect.width().min(rect.height()) / 24.0;
    let p = |x: f32, y: f32| Pos2::new(center.x + (x - 12.0) * scale, center.y + (y - 12.0) * scale);
    let stroke = Stroke::new((stroke_w * scale).max(1.1), color);
    let line = |pts: &[(f32, f32)]| {
        let v: Vec<Pos2> = pts.iter().map(|&(x, y)| p(x, y)).collect();
        painter.add(egui::Shape::line(v, stroke));
    };
    let closed = |pts: &[(f32, f32)]| {
        let mut v: Vec<Pos2> = pts.iter().map(|&(x, y)| p(x, y)).collect();
        if let Some(first) = v.first().copied() {
            v.push(first);
        }
        painter.add(egui::Shape::line(v, stroke));
    };
    let fill_poly = |pts: &[(f32, f32)]| {
        let v: Vec<Pos2> = pts.iter().map(|&(x, y)| p(x, y)).collect();
        painter.add(egui::Shape::convex_polygon(v, color, Stroke::NONE));
    };
    let dot = |x: f32, y: f32, r: f32| {
        painter.circle_filled(p(x, y), r * scale, color);
    };
    match icon {
        Icon::Computer => {
            painter.rect_stroke(Rect::from_min_max(p(2.5, 4.0), p(21.5, 17.0)), 1.6 * scale, stroke);
            line(&[(12.0, 17.0), (12.0, 20.5)]);
            line(&[(7.5, 20.5), (16.5, 20.5)]);
        }
        Icon::MenuBook => {
            closed(&[(3.2, 5.4), (10.4, 6.8), (10.4, 19.6), (3.2, 18.2)]);
            closed(&[(20.8, 5.4), (13.6, 6.8), (13.6, 19.6), (20.8, 18.2)]);
            line(&[(12.0, 7.0), (12.0, 19.8)]);
        }
        Icon::Updates => {
            // Circular arrows (refresh / updates).
            let arc = |from: f32, to: f32| {
                let mut pts = Vec::new();
                let steps = 14;
                for i in 0..=steps {
                    let a = (from + (to - from) * (i as f32 / steps as f32)).to_radians();
                    pts.push(p(12.0 + 7.6 * a.cos(), 12.0 + 7.6 * a.sin()));
                }
                painter.add(egui::Shape::line(pts, stroke));
            };
            arc(-55.0, 200.0);
            line(&[(15.2, 4.4), (17.3, 8.4), (13.0, 9.3)]);
            arc(125.0, 380.0);
            line(&[(8.8, 19.6), (6.7, 15.6), (11.0, 14.7)]);
        }
        Icon::History => {
            painter.circle_stroke(p(12.0, 12.0), 8.3 * scale, stroke);
            line(&[(12.0, 7.2), (12.0, 12.2), (15.6, 14.2)]);
        }
        Icon::Explore => {
            painter.circle_stroke(p(12.0, 12.0), 8.4 * scale, stroke);
            closed(&[(15.8, 8.2), (13.7, 13.7), (8.2, 15.8), (10.3, 10.3)]);
        }
        Icon::More => {
            dot(6.0, 12.0, 1.7);
            dot(12.0, 12.0, 1.7);
            dot(18.0, 12.0, 1.7);
        }
        Icon::Search => {
            painter.circle_stroke(p(10.6, 10.6), 6.1 * scale, stroke);
            line(&[(15.2, 15.2), (20.0, 20.0)]);
        }
        Icon::Back => {
            line(&[(19.0, 12.0), (5.4, 12.0)]);
            line(&[(11.2, 5.8), (5.0, 12.0), (11.2, 18.2)]);
        }
        Icon::ArrowRight => {
            line(&[(5.0, 12.0), (19.0, 12.0)]);
            line(&[(12.8, 5.8), (19.0, 12.0), (12.8, 18.2)]);
        }
        Icon::Globe => {
            painter.circle_stroke(center, 9.0 * scale, stroke);
            line(&[(3.0, 12.0), (21.0, 12.0)]);
            let meridian = (0..=32).map(|i| {
                let angle = i as f32 * std::f32::consts::TAU / 32.0;
                p(12.0 + 4.0 * angle.cos(), 12.0 + 9.0 * angle.sin())
            }).collect();
            painter.add(egui::Shape::line(meridian, stroke));
        }
        Icon::Refresh => {
            let arc = |from: f32, to: f32| {
                let mut pts = Vec::new();
                let steps = 16;
                for i in 0..=steps {
                    let a = (from + (to - from) * (i as f32 / steps as f32)).to_radians();
                    pts.push(p(12.0 + 7.4 * a.cos(), 12.0 + 7.4 * a.sin()));
                }
                painter.add(egui::Shape::line(pts, stroke));
            };
            arc(-50.0, 210.0);
            line(&[(15.6, 4.8), (17.6, 8.8), (13.4, 9.6)]);
            arc(130.0, 390.0);
            line(&[(8.4, 19.2), (6.4, 15.2), (10.6, 14.4)]);
        }
        Icon::Sort => {
            line(&[(4.2, 7.0), (19.8, 7.0)]);
            line(&[(4.2, 12.0), (14.5, 12.0)]);
            line(&[(4.2, 17.0), (9.5, 17.0)]);
        }
        Icon::Filter => {
            closed(&[(4.0, 5.4), (20.0, 5.4), (14.0, 12.0), (14.0, 19.2), (10.0, 17.2), (10.0, 12.0)]);
        }
        Icon::Favorite => {
            let pts = [
                (12.0, 20.0), (4.6, 13.0), (4.0, 9.4), (5.7, 6.6), (8.7, 6.6),
                (12.0, 9.6), (15.3, 6.6), (18.3, 6.6), (20.0, 9.4), (19.4, 13.0),
            ];
            let v: Vec<Pos2> = pts.iter().map(|&(x, y)| p(x, y)).collect();
            painter.add(egui::Shape::convex_polygon(v, color, Stroke::NONE));
        }
        Icon::FavoriteBorder => {
            closed(&[
                (12.0, 19.6), (5.0, 12.8), (4.5, 9.5), (6.0, 7.0), (8.5, 7.0),
                (12.0, 10.2), (15.5, 7.0), (18.0, 7.0), (19.5, 9.5), (19.0, 12.8),
            ]);
        }
        Icon::Play => {
            fill_poly(&[(8.0, 5.4), (19.2, 12.0), (8.0, 18.6)]);
        }
        Icon::Close => {
            line(&[(6.0, 6.0), (18.0, 18.0)]);
            line(&[(18.0, 6.0), (6.0, 18.0)]);
        }
        Icon::Settings => {
            line(&[(4.0, 7.5), (8.2, 7.5)]);
            line(&[(12.2, 7.5), (20.0, 7.5)]);
            painter.circle_stroke(p(10.2, 7.5), 2.2 * scale, stroke);
            line(&[(4.0, 16.5), (11.8, 16.5)]);
            line(&[(15.8, 16.5), (20.0, 16.5)]);
            painter.circle_stroke(p(13.8, 16.5), 2.2 * scale, stroke);
        }
        Icon::Extension => {
            let sq = |x: f32, y: f32| {
                closed(&[(x, y), (x + 5.6, y), (x + 5.6, y + 5.6), (x, y + 5.6)]);
            };
            sq(4.0, 4.0);
            sq(14.4, 4.0);
            sq(4.0, 14.4);
            line(&[(17.2, 13.8), (17.2, 20.6)]);
            line(&[(13.8, 17.2), (20.6, 17.2)]);
        }
        Icon::Download => {
            line(&[(12.0, 4.2), (12.0, 15.2)]);
            line(&[(7.6, 10.8), (12.0, 15.2), (16.4, 10.8)]);
            line(&[(5.0, 19.4), (19.0, 19.4)]);
        }
        Icon::Check => {
            line(&[(5.0, 12.6), (10.0, 17.6), (19.2, 7.4)]);
        }
        Icon::ChevronRight => {
            line(&[(9.2, 5.6), (15.6, 12.0), (9.2, 18.4)]);
        }
        Icon::Info => {
            painter.circle_stroke(p(12.0, 12.0), 8.4 * scale, stroke);
            dot(12.0, 7.8, 1.15);
            line(&[(12.0, 11.0), (12.0, 16.6)]);
        }
        Icon::Trash => {
            line(&[(5.0, 7.0), (19.0, 7.0)]);
            line(&[(9.6, 7.0), (9.6, 4.8), (14.4, 4.8), (14.4, 7.0)]);
            line(&[(6.8, 7.0), (7.6, 19.8), (16.4, 19.8), (17.2, 7.0)]);
            line(&[(10.3, 10.6), (10.6, 16.4)]);
            line(&[(13.7, 10.6), (13.4, 16.4)]);
        }
        Icon::Plus => {
            line(&[(12.0, 5.0), (12.0, 19.0)]);
            line(&[(5.0, 12.0), (19.0, 12.0)]);
        }
        Icon::Bookmark => {
            closed(&[(7.0, 4.2), (17.0, 4.2), (17.0, 20.0), (12.0, 16.4), (7.0, 20.0)]);
        }
        Icon::BookmarkFilled => {
            let pts = [(7.0, 4.2), (17.0, 4.2), (17.0, 20.0), (12.0, 16.4), (7.0, 20.0)];
            let v: Vec<Pos2> = pts.iter().map(|&(x, y)| p(x, y)).collect();
            painter.add(egui::Shape::convex_polygon(v, color, Stroke::NONE));
        }
        Icon::Folder => {
            closed(&[(3.4, 6.6), (9.4, 6.6), (11.4, 8.8), (20.6, 8.8), (20.6, 18.6), (3.4, 18.6)]);
        }
        Icon::Theme => {
            painter.circle_stroke(p(12.0, 12.0), 8.2 * scale, stroke);
            let mut pts = Vec::new();
            for i in 0..=12 {
                let a = (-90.0_f32 + 180.0 * (i as f32 / 12.0)).to_radians();
                pts.push(p(12.0 + 8.2 * a.cos(), 12.0 + 8.2 * a.sin()));
            }
            painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Clean => {
            line(&[(6.0, 6.0), (18.0, 18.0)]);
            line(&[(18.0, 6.0), (6.0, 18.0)]);
            line(&[(9.4, 4.0), (10.8, 4.0)]);
        }
        Icon::Cloud => {
            closed(&[(7.0, 18.0), (5.0, 16.2), (5.0, 13.4), (7.2, 11.8), (8.0, 9.0), (10.8, 7.4), (14.0, 8.2), (15.4, 10.6), (18.0, 11.4), (19.2, 13.6), (18.4, 16.2), (16.4, 18.0)]);
        }
        Icon::File => {
            closed(&[(6.0, 3.6), (14.0, 3.6), (18.0, 7.6), (18.0, 20.4), (6.0, 20.4)]);
            line(&[(14.0, 3.6), (14.0, 7.6), (18.0, 7.6)]);
            line(&[(8.8, 12.4), (15.2, 12.4)]);
            line(&[(8.8, 16.0), (15.2, 16.0)]);
        }
        Icon::Translate => {
            // "A" + character strokes, Material translate style.
            line(&[(3.2, 16.0), (7.3, 5.2), (11.4, 16.0)]);
            line(&[(4.9, 12.4), (9.7, 12.4)]);
            line(&[(14.0, 8.2), (20.8, 8.2)]);
            line(&[(17.4, 5.2), (17.4, 8.2)]);
            line(&[(19.7, 8.2), (15.2, 16.4)]);
            line(&[(15.8, 8.2), (20.5, 16.4)]);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Widgets
// ---------------------------------------------------------------------------------------------

pub fn icon_button(ui: &mut Ui, pal: &Palette, icon: Icon, tooltip: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(42.0), Sense::click());
    let hovered = response.hovered();
    if hovered || response.is_pointer_button_down_on() {
        ui.painter().circle_filled(rect.center(), 20.0, pal.surface_high);
    }
    let color = if response.is_pointer_button_down_on() {
        pal.primary
    } else if hovered {
        pal.on_surface
    } else {
        pal.on_surface_variant
    };
    paint_icon(
        ui.painter(),
        Rect::from_center_size(rect.center(), Vec2::splat(24.0)),
        icon,
        color,
        1.95,
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let response = if tooltip.is_empty() {
        response
    } else {
        response.on_hover_text(tooltip)
    };
    response
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Filled,
    Tonal,
    Outlined,
    Text,
    Error,
}

pub fn m3_button(
    ui: &mut Ui,
    pal: &Palette,
    kind: ButtonKind,
    label: &str,
    icon: Option<Icon>,
    enabled: bool,
) -> Response {
    let font = font_medium(14.0);
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), Color32::WHITE)
        .size()
        .x;
    let icon_w = if icon.is_some() { 18.0 + 8.0 } else { 0.0 };
    let width = (text_w + icon_w + 40.0).max(64.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 40.0), sense);
    let (base_bg, fg, stroke) = match kind {
        ButtonKind::Filled => (pal.primary, pal.on_primary, None),
        ButtonKind::Tonal => (pal.secondary_container, pal.on_secondary_container, None),
        ButtonKind::Outlined => (Color32::TRANSPARENT, pal.primary, Some(Stroke::new(1.0, pal.outline))),
        ButtonKind::Text => (Color32::TRANSPARENT, pal.primary, None),
        ButtonKind::Error => (pal.error_container, pal.on_error_container, None),
    };
    let fg = if enabled { fg } else { Palette::alpha(fg, 100) };
    let hovered = enabled && response.hovered();
    let bg = if !enabled {
        if base_bg == Color32::TRANSPARENT {
            Color32::TRANSPARENT
        } else {
            Palette::alpha(base_bg, 40)
        }
    } else if hovered {
        match kind {
            ButtonKind::Filled => Palette::mix(base_bg, pal.on_primary, 0.10),
            ButtonKind::Tonal => Palette::mix(base_bg, pal.on_secondary_container, 0.10),
            ButtonKind::Error => Palette::mix(base_bg, pal.on_error_container, 0.10),
            ButtonKind::Outlined | ButtonKind::Text => Palette::alpha(pal.primary, 22),
        }
    } else {
        base_bg
    };
    let rounding = Rounding::same(if pal.desktop {
        7.0
    } else if matches!(kind, ButtonKind::Text) {
        8.0
    } else {
        20.0
    });
    ui.painter().rect_filled(rect, rounding, bg);
    if let Some(st) = stroke {
        let st = if enabled { st } else { Stroke::new(1.0, Palette::alpha(pal.outline, 90)) };
        ui.painter().rect_stroke(rect, rounding, st);
    }
    let content_w = text_w + icon_w;
    let start_x = rect.center().x - content_w / 2.0;
    if let Some(ic) = icon {
        let ic_rect = Rect::from_center_size(
            Pos2::new(start_x + 9.0, rect.center().y),
            Vec2::splat(18.0),
        );
        paint_icon(ui.painter(), ic_rect, ic, fg, 2.0);
    }
    ui.painter().text(
        Pos2::new(start_x + icon_w, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        fg,
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response
}

pub fn chip(ui: &mut Ui, pal: &Palette, label: &str, selected: bool) -> Response {
    let font = font_medium(13.0);
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), Color32::WHITE)
        .size()
        .x;
    let width = text_w + 28.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
    let (bg, fg, stroke) = if selected {
        let bg = if response.hovered() {
            Palette::mix(pal.secondary_container, pal.on_secondary_container, 0.10)
        } else {
            pal.secondary_container
        };
        (bg, pal.on_secondary_container, Some(Stroke::new(1.0, Palette::alpha(pal.primary, 90))))
    } else if response.hovered() {
        (pal.surface_high, pal.on_surface, Some(Stroke::new(1.0, pal.outline)))
    } else {
        (Color32::TRANSPARENT, pal.on_surface_variant, Some(Stroke::new(1.0, pal.outline_variant)))
    };
    ui.painter().rect_filled(rect, Rounding::same(8.0), bg);
    if let Some(st) = stroke {
        ui.painter().rect_stroke(rect, Rounding::same(8.0), st);
    }
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, label, font, fg);
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response
}

pub fn toggle_switch(ui: &mut Ui, pal: &Palette, value: &mut bool) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(52.0, 32.0), Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    let (track, thumb) = if *value {
        (pal.primary, pal.on_primary)
    } else {
        (pal.surface_highest, pal.outline)
    };
    ui.painter().rect_filled(rect, Rounding::same(16.0), track);
    if !*value {
        ui.painter().rect_stroke(rect, Rounding::same(16.0), Stroke::new(1.4, pal.outline));
    }
    let cx = if *value { rect.right() - 16.0 } else { rect.left() + 16.0 };
    let r = if *value { 11.0 } else { 8.0 };
    ui.painter().circle_filled(Pos2::new(cx, rect.center().y), r, thumb);
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response
}

pub fn divider(ui: &mut Ui, pal: &Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        Stroke::new(1.0, Palette::alpha(pal.outline_variant, 150)),
    );
}

/// Rounded Material 3 search field (returns the inner TextEdit response).
pub fn search_field(
    ui: &mut Ui,
    pal: &Palette,
    query: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    let mut inner: Option<Response> = None;
    let rounding = Rounding::same(if pal.desktop { 8.0 } else { 28.0 });
    let focus_search = pal.desktop && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F));
    let fill = if pal.is_dark {
        pal.surface_high
    } else {
        pal.surface_container
    };
    let frame = egui::Frame::none()
        .fill(fill)
        .rounding(rounding)
        .inner_margin(egui::Margin::symmetric(16.0, 9.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                paint_icon(
                    ui.painter(),
                    icon_rect,
                    Icon::Search,
                    pal.on_surface_variant,
                    1.9,
                );
                ui.add_space(8.0);
                let text_w = (width - 76.0).max(60.0);
                let edit = egui::TextEdit::singleline(query)
                    .frame(false)
                    .hint_text(egui::RichText::new(hint).color(Palette::alpha(pal.on_surface_variant, 190)))
                    .font(font_regular(15.0))
                    .text_color(pal.on_surface)
                    .desired_width(text_w);
                let response = ui.add(edit);
                if focus_search {
                    response.request_focus();
                }
                inner = Some(response);
            });
        });
    let rect = frame.response.rect;
    let focused = inner.as_ref().is_some_and(|response| response.has_focus());
    let hovered = ui.rect_contains_pointer(rect);
    let stroke = if focused {
        Stroke::new(1.5, pal.primary)
    } else if hovered {
        Stroke::new(1.0, Palette::alpha(pal.primary, 150))
    } else {
        Stroke::new(1.0, Palette::alpha(pal.outline_variant, if pal.is_dark { 130 } else { 160 }))
    };
    ui.painter().rect_stroke(rect, rounding, stroke);
    inner.unwrap_or_else(|| ui.allocate_response(Vec2::ZERO, Sense::hover()))
}

/// Paints a small rounded Material badge and returns its size.
pub fn paint_badge(
    painter: &egui::Painter,
    ctx: &egui::Context,
    top_left: Pos2,
    text: &str,
    bg: Color32,
    fg: Color32,
) -> Vec2 {
    let font = font_medium(11.0);
    let galley = ctx.fonts(|f| f.layout_no_wrap(text.to_owned(), font, fg));
    let size = Vec2::new(galley.size().x + 14.0, 20.0);
    let rect = Rect::from_min_size(top_left, size);
    painter.rect_filled(rect, Rounding::same(10.0), bg);
    painter.galley(
        Pos2::new(rect.center().x - galley.size().x / 2.0, rect.center().y - galley.size().y / 2.0),
        galley,
        fg,
    );
    size
}

/// Paints a manga cover (real image when available, otherwise a colorful Mikeyomi-style placeholder).
/// Real covers are drawn with rounded corners, a soft drop shadow and a hairline edge highlight.
/// Part of an image that fills `area` without distorting it.
pub fn cover_crop(image: egui::Vec2, area: egui::Vec2) -> Rect {
    let scale = (area.x / image.x).max(area.y / image.y);
    let visible = area / (image * scale);
    // Portrait covers usually put the face above the midpoint and lettering at the foot.
    Rect::from_min_size(
        egui::pos2((1. - visible.x) * 0.5, (1. - visible.y) * 0.38),
        visible,
    )
}

pub fn paint_cover(
    ui: &Ui,
    pal: &Palette,
    rect: Rect,
    texture: Option<&egui::TextureHandle>,
    title: &str,
    radius: f32,
) {
    let painter = ui.painter();
    let radius = (radius * cover_corner_scale())
        .clamp(0.0, rect.width().min(rect.height()) * 0.5);
    let shadow_alpha = if pal.is_dark { 36 } else { 16 };
    for (spread, dy) in [(5.0, 2.5), (3.0, 2.0), (1.2, 1.2)] {
        let shadow_rect = rect.expand(spread).translate(egui::vec2(0.0, dy));
        painter.rect_filled(
            shadow_rect,
            Rounding::same(radius + spread),
            Palette::alpha(Color32::BLACK, shadow_alpha),
        );
    }
    let backdrop = if pal.is_dark {
        Color32::from_rgb(26, 26, 32)
    } else {
        Color32::from_rgb(226, 223, 232)
    };
    painter.rect_filled(rect, Rounding::same(radius), backdrop);
    if let Some(texture) = texture {
        egui::Image::new(texture)
            .uv(cover_crop(texture.size_vec2(), rect.size()))
            .rounding(Rounding::same(radius))
            .fit_to_exact_size(rect.size())
            .paint_at(ui, rect);
    } else {
        paint_placeholder_cover(ui, rect, title, radius);
    }
    let edge = if pal.is_dark {
        Palette::alpha(Color32::WHITE, 22)
    } else {
        Palette::alpha(Color32::BLACK, 24)
    };
    ui.painter().rect_stroke(
        rect.shrink(0.5),
        Rounding::same(radius),
        Stroke::new(1.0, edge),
    );
}

/// Paints an extension icon (real artwork when loaded, otherwise a tonal puzzle placeholder)
/// inside a rounded square with a subtle shadow and hairline edge.
pub fn paint_extension_icon(
    ui: &Ui,
    pal: &Palette,
    rect: Rect,
    texture: Option<&egui::TextureHandle>,
    radius: f32,
) {
    let shadow_alpha = if pal.is_dark { 28 } else { 12 };
    ui.painter().rect_filled(
        rect.expand(1.0).translate(egui::vec2(0.0, 1.2)),
        Rounding::same(radius + 1.0),
        Palette::alpha(Color32::BLACK, shadow_alpha),
    );
    if let Some(texture) = texture {
        egui::Image::new(texture)
            .rounding(Rounding::same(radius))
            .fit_to_exact_size(rect.size())
            .paint_at(ui, rect);
    } else {
        let fill = if pal.is_dark {
            pal.surface_high
        } else {
            pal.surface_container
        };
        ui.painter().rect_filled(rect, Rounding::same(radius), fill);
        paint_icon(
            ui.painter(),
            Rect::from_center_size(rect.center(), Vec2::splat((rect.width() * 0.52).max(14.0))),
            Icon::Extension,
            pal.primary,
            1.8,
        );
    }
    let edge = if pal.is_dark {
        Palette::alpha(Color32::WHITE, 20)
    } else {
        Palette::alpha(Color32::BLACK, 24)
    };
    ui.painter().rect_stroke(
        rect.shrink(0.5),
        Rounding::same(radius),
        Stroke::new(1.0, edge),
    );
}

fn title_hash(title: &str) -> u32 {
    let mut hash: u32 = 2166136261;
    for byte in title.bytes() {
        hash ^= byte as u32;
        hash = hash.wrapping_mul(16777619);
    }
    hash
}

pub fn paint_placeholder_cover(ui: &Ui, rect: Rect, title: &str, radius: f32) {
    const PALETTES: [(u32, u32); 8] = [
        (0x2B3F73, 0xD9E2FF),
        (0x4B3566, 0xEADDFF),
        (0x24544A, 0xB8F0D2),
        (0x5A3D2A, 0xFFDCC2),
        (0x334B5C, 0xCDE7F5),
        (0x5C3348, 0xFFD8E4),
        (0x3E4A2E, 0xD9F0B8),
        (0x3A3F6B, 0xDAD9FF),
    ];
    let (base, ink) = PALETTES[(title_hash(title) as usize) % PALETTES.len()];
    let base = c(base);
    let ink = c(ink);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, Rounding::same(radius), base);
    let w = rect.width();
    let h = rect.height();
    // Decorative soft circles and a diagonal ribbon, clipped to the cover rect.
    painter.circle_filled(
        Pos2::new(rect.right() - w * 0.12, rect.top() + h * 0.20),
        w * 0.42,
        Palette::alpha(ink, 26),
    );
    painter.circle_filled(
        Pos2::new(rect.left() + w * 0.08, rect.bottom() - h * 0.06),
        w * 0.36,
        Palette::alpha(ink, 18),
    );
    let ribbon = vec![
        Pos2::new(rect.left(), rect.top() + h * 0.62),
        Pos2::new(rect.right(), rect.top() + h * 0.42),
        Pos2::new(rect.right(), rect.top() + h * 0.56),
        Pos2::new(rect.left(), rect.top() + h * 0.76),
    ];
    painter.add(egui::Shape::convex_polygon(ribbon, Palette::alpha(ink, 20), Stroke::NONE));
    // Book icon.
    let icon_size = (w * 0.34).clamp(22.0, 46.0);
    paint_icon(
        &painter,
        Rect::from_center_size(
            Pos2::new(rect.center().x, rect.top() + h * 0.32),
            Vec2::splat(icon_size),
        ),
        Icon::MenuBook,
        Palette::alpha(ink, 200),
        1.9,
    );
    // Initials.
    let initials: String = title
        .split_whitespace()
        .filter_map(|word| word.chars().find(|ch| ch.is_alphanumeric()))
        .take(2)
        .flat_map(|ch| ch.to_uppercase())
        .collect();
    let initials = if initials.is_empty() { "M".to_owned() } else { initials };
    let font = font_bold((w * 0.30).clamp(20.0, 40.0));
    painter.text(
        Pos2::new(rect.center().x, rect.top() + h * 0.68),
        Align2::CENTER_CENTER,
        initials,
        font,
        ink,
    );
}

/// An empty-state illustration: large soft icon in tonal halo/circle.
pub fn empty_state(ui: &mut Ui, pal: &Palette, icon: Icon, title: &str, subtitle: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(44.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(132.0), Sense::hover());
        let center = rect.center();
        ui.painter().circle_filled(center, 64.0, Palette::alpha(pal.primary, 14));
        ui.painter().circle_filled(center, 53.0, pal.surface_high);
        ui.painter().circle_stroke(
            center,
            53.0,
            Stroke::new(1.0, Palette::alpha(pal.outline_variant, 110)),
        );
        paint_icon(
            ui.painter(),
            Rect::from_center_size(center, Vec2::splat(48.0)),
            icon,
            pal.primary,
            1.75,
        );
        ui.add_space(14.0);
        ui.label(
            egui::RichText::new(title)
                .font(font_medium(20.0))
                .color(pal.on_surface),
        );
        if !subtitle.is_empty() {
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(subtitle)
                        .font(font_regular(14.0))
                        .color(pal.on_surface_variant),
                )
                .wrap(),
            );
        }
    });
}
