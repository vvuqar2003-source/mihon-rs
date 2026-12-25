//! Font selection for the target language (Windows, Linux and macOS).

use ab_glyph::{Font, FontArc, FontRef, FontVec};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Bundled fallback font (Noto Sans, SIL OFL 1.1) so translation rendering
/// always has a usable font even on minimal Linux systems without fonts.
const BUNDLED_FONT: &[u8] = include_bytes!("../assets/NotoSans-Regular.ttf");
const BUNDLED_FONT_NAME: &str = "NotoSans-Regular.ttf";

/// The font for the target script plus the bundled Noto Sans for characters it
/// lacks (script fonts often come without Latin letters and digits).
pub struct FontSet {
    main: FontArc,
    fallback: FontArc,
    /// Fallback size relative to the main font so both share one em size.
    fallback_scale: f32,
}

/// Part of a line drawn with a single font.
pub struct Run<'a> {
    pub font: &'a FontArc,
    pub size: f32,
    /// Distance to move down so the run sits on the main font's baseline.
    pub dy: i32,
    pub text: &'a str,
}

impl FontSet {
    fn new(main: FontArc) -> Result<Self, String> {
        let fallback = FontRef::try_from_slice(BUNDLED_FONT).map_err(|e| e.to_string())?.into();
        let height_per_em = |font: &FontArc| {
            font.units_per_em().map(|em| font.height_unscaled() / em).filter(|h| *h > 0.0)
        };
        let fallback_scale = match (height_per_em(&fallback), height_per_em(&main)) {
            (Some(fallback), Some(main)) => fallback / main,
            _ => 1.0,
        };
        Ok(Self { main, fallback, fallback_scale })
    }

    fn uses_fallback(&self, ch: char) -> bool {
        !has_glyph(&self.main, ch) && has_glyph(&self.fallback, ch)
    }

    /// Split `text` wherever the font changes.
    pub fn runs<'a>(&'a self, size: f32, text: &'a str) -> Vec<Run<'a>> {
        let ascent = |font: &FontArc, size: f32| {
            font.ascent_unscaled() / font.height_unscaled().max(1.0) * size
        };
        let mut runs = Vec::new();
        let mut rest = text;
        while let Some(first) = rest.chars().next() {
            let fallback = self.uses_fallback(first);
            let end = rest.find(|ch| self.uses_fallback(ch) != fallback).unwrap_or(rest.len());
            let (text, tail) = rest.split_at(end);
            runs.push(if fallback {
                let scaled = size * self.fallback_scale;
                let dy = ascent(&self.main, size) - ascent(&self.fallback, scaled);
                Run { font: &self.fallback, size: scaled, dy: dy.round() as i32, text }
            } else {
                Run { font: &self.main, size, dy: 0, text }
            });
            rest = tail;
        }
        runs
    }
}

fn has_glyph(font: &impl Font, ch: char) -> bool {
    font.glyph_id(ch).0 != 0
}

/// Characters a font must have to be usable for `lang`. Arabic letters are
/// drawn through their presentation forms.
fn required_chars(lang: &str) -> &'static str {
    let l = lang.to_ascii_lowercase();
    match l.split('-').next().unwrap_or_default() {
        "ja" => "あア日",
        "ko" => "가한",
        "zh" | "ch" => "的不",
        "th" => "กที่",
        "ar" | "fa" => "ع\u{FEC9}\u{FECB}\u{FEFB}",
        "he" => "אש",
        "vi" => "ạữ",
        "ru" | "uk" | "mn" => "Яж",
        "el" => "Ωά",
        _ => "Aa",
    }
}

fn covers(font: &impl Font, lang: &str) -> bool {
    required_chars(lang).chars().all(|ch| has_glyph(font, ch))
}

fn candidates(lang: &str) -> Vec<&'static str> {
    let l = lang.to_ascii_lowercase();
    let mut names: Vec<&'static str> = Vec::new();
    if l.starts_with("ja") {
        names.extend([
            "meiryo.ttc", "YuGothM.ttc", "msgothic.ttc", "msmincho.ttc",
            "NotoSansCJK-Regular.ttc", "NotoSansCJKjp-Regular.otf",
            "NotoSansJP-Regular.ttf", "NotoSansJP-Regular.otf",
            "IPAGothic.ttf", "IPAPGothic.ttf", "TakaoGothic.ttf",
            "VL-Gothic-Regular.ttf", "DroidSansFallbackFull.ttf",
        ]);
    } else if l.starts_with("ko") {
        names.extend([
            "malgun.ttf", "gulim.ttc", "batang.ttc",
            "NotoSansCJK-Regular.ttc", "NotoSansCJKkr-Regular.otf",
            "NotoSansKR-Regular.ttf", "NotoSansKR-Regular.otf",
            "NanumGothic.ttf", "UnDotum.ttf", "DroidSansFallbackFull.ttf",
        ]);
    } else if l.starts_with("zh-tw") || l.starts_with("zh-hant") {
        names.extend([
            "msjh.ttc", "mingliu.ttc",
            "NotoSansCJK-Regular.ttc", "NotoSansCJKtc-Regular.otf",
            "NotoSansTC-Regular.ttf", "NotoSansTC-Regular.otf",
            "wqy-zenhei.ttc", "wqy-microhei.ttc", "DroidSansFallbackFull.ttf",
        ]);
    } else if l.starts_with("zh") || l.starts_with("ch") {
        names.extend([
            "msyh.ttc", "simsun.ttc", "simhei.ttf",
            "NotoSansCJK-Regular.ttc", "NotoSansCJKsc-Regular.otf",
            "NotoSansSC-Regular.ttf", "NotoSansSC-Regular.otf",
            "wqy-zenhei.ttc", "wqy-microhei.ttc", "DroidSansFallbackFull.ttf",
        ]);
    } else if l.starts_with("th") {
        names.extend([
            "leelawui.ttf", "tahoma.ttf", "arial.ttf",
            "NotoSansThai-Regular.ttf", "NotoSansThai-Regular.otf",
            "Loma.ttf", "Garuda.ttf", "Norasi.ttf", "Waree.ttf", "Sawasdee.ttf",
        ]);
    } else if l.starts_with("ar") || l.starts_with("fa") || l.starts_with("he") {
        names.extend([
            "tahoma.ttf", "arial.ttf", "segoeui.ttf",
            "NotoSansArabic-Regular.ttf", "NotoSansArabic-Regular.otf",
            "NotoNaskhArabic-Regular.ttf", "DejaVuSans.ttf", "FreeSans.ttf",
            "LiberationSans-Regular.ttf",
        ]);
    } else {
        names.extend([
            "arial.ttf", "segoeui.ttf", "tahoma.ttf", "verdana.ttf",
            "DejaVuSans.ttf", "LiberationSans-Regular.ttf", "NotoSans-Regular.ttf",
            "FreeSans.ttf", "NimbusSans-Regular.otf", "Ubuntu-R.ttf",
        ]);
    }
    for name in [
        "NotoSans-Regular.ttf",
        "DejaVuSans.ttf",
        "LiberationSans-Regular.ttf",
        "FreeSans.ttf",
    ] {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

fn font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if cfg!(windows) {
        if let Some(windir) = std::env::var_os("WINDIR").filter(|value| !value.is_empty()) {
            dirs.push(PathBuf::from(windir).join("Fonts"));
        }
        dirs.push(PathBuf::from(r"C:\Windows\Fonts"));
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty()) {
            dirs.push(
                PathBuf::from(local)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Fonts"),
            );
        }
    } else {
        dirs.push(PathBuf::from("/usr/share/fonts"));
        dirs.push(PathBuf::from("/usr/local/share/fonts"));
        if let Some(data) = std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
            dirs.push(PathBuf::from(data).join("fonts"));
        } else if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
            dirs.push(PathBuf::from(&home).join(".local/share/fonts"));
            dirs.push(PathBuf::from(home).join(".fonts"));
        }
        // Flatpak/Snap host fonts and common macOS locations.
        dirs.push(PathBuf::from("/run/host/usr/share/fonts"));
        dirs.push(PathBuf::from("/Library/Fonts"));
        dirs.push(PathBuf::from("/System/Library/Fonts"));
        if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
            dirs.push(PathBuf::from(home).join("Library/Fonts"));
        }
    }
    dirs
}

fn collect_fonts(dir: &Path, map: &mut HashMap<String, PathBuf>, depth: usize) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_fonts(&path, map, depth + 1);
        } else if path.is_file() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name.ends_with(".ttf") || name.ends_with(".otf") || name.ends_with(".ttc") {
                map.entry(name).or_insert(path);
            }
        }
    }
}

fn font_index() -> &'static HashMap<String, PathBuf> {
    static INDEX: OnceLock<HashMap<String, PathBuf>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut map = HashMap::new();
        for dir in font_dirs() {
            collect_fonts(&dir, &mut map, 0);
        }
        map
    })
}

fn load_candidate(name: &str, lang: &str, tried: &mut Vec<String>) -> Option<(FontVec, PathBuf)> {
    for dir in font_dirs() {
        let p = dir.join(name);
        if p.is_file() {
            tried.push(p.display().to_string());
            if let Some(font) = load_path(&p).filter(|font| covers(font, lang)) {
                return Some((font, p));
            }
        }
    }
    let lower = name.to_ascii_lowercase();
    if let Some(path) = font_index().get(&lower) {
        let display = path.display().to_string();
        if !tried.iter().any(|item| item == &display) {
            tried.push(display);
        }
        if let Some(font) = load_path(path).filter(|font| covers(font, lang)) {
            return Some((font, path.clone()));
        }
    }
    None
}

/// Load the first available font that has the script of `lang`, falling back to
/// the bundled Noto Sans font where that covers it.
pub fn load(lang: &str) -> Result<(FontSet, PathBuf), String> {
    let mut tried: Vec<String> = Vec::new();
    for name in candidates(lang) {
        if let Some((font, path)) = load_candidate(name, lang, &mut tried) {
            return Ok((FontSet::new(font.into())?, path));
        }
    }
    let bundled = FontRef::try_from_slice(BUNDLED_FONT).map_err(|e| e.to_string())?;
    if covers(&bundled, lang) {
        return Ok((
            FontSet::new(bundled.into())?,
            PathBuf::from(format!("<bundled>/{BUNDLED_FONT_NAME}")),
        ));
    }
    Err(format!(
        "no installed font has the letters for \"{lang}\"; install a Noto Sans font for it (tried: {})",
        tried.join(", ")
    ))
}

fn load_path(p: &Path) -> Option<FontVec> {
    let data = std::fs::read(p).ok()?;
    if p.extension()
        .map(|e| e.eq_ignore_ascii_case("ttc"))
        .unwrap_or(false)
    {
        FontVec::try_from_vec_and_index(data, 0).ok()
    } else {
        FontVec::try_from_vec(data).ok()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Noto Sans Thai (SIL OFL 1.1) cut down to a few letters and the space.
    pub(crate) fn thai_without_latin() -> FontSet {
        let font = include_bytes!("../assets/test/NotoSansThai-subset.ttf");
        FontSet::new(FontRef::try_from_slice(font).unwrap().into()).unwrap()
    }

    #[test]
    fn only_characters_missing_from_the_script_font_use_the_fallback() {
        let fonts = thai_without_latin();
        let runs = fonts.runs(20.0, "กส Tokyo 12 ด");
        let split: Vec<_> = runs.iter().map(|run| run.text).collect();
        assert_eq!(split, ["กส ", "Tokyo", " ", "12", " ด"]);
        for run in &runs {
            assert!(run.text.chars().all(|ch| has_glyph(run.font, ch)), "{:?}", run.text);
        }
    }

    #[test]
    fn fonts_without_the_target_script_are_rejected() {
        let bundled = FontRef::try_from_slice(BUNDLED_FONT).unwrap();
        for lang in ["en", "tr", "vi", "ru", "id"] {
            assert!(covers(&bundled, lang), "{lang}");
        }
        for lang in ["ja", "ko", "zh-CN", "zh-TW", "th", "ar"] {
            assert!(!covers(&bundled, lang), "{lang}");
        }
        assert!(has_glyph(&thai_without_latin().main, 'ก'));
        assert!(!covers(&thai_without_latin().main, "ja"));
    }

    #[test]
    fn bundled_fallback_font_parses_for_all_targets() {
        let font = FontVec::try_from_vec(BUNDLED_FONT.to_vec()).expect("bundled Noto Sans");
        assert!(font.height_unscaled() > 0.0);
        for lang in ["en", "tr", "ja", "ko", "zh-CN", "ar", "th"] {
            assert!(!candidates(lang).is_empty());
        }
        let (_, path) = load("tr").expect("a usable font is always available");
        assert!(!path.as_os_str().is_empty());
    }
}
