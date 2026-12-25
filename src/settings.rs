//! Persisted app settings: segmented download configuration and reader key bindings.
//!
//! Stored as a small key=value file under `%LOCALAPPDATA%\mikeyomi\settings.tsv` so bindings and
//! download settings survive restarts without touching the rest of the app data.

use eframe::egui::{InputState, Key};
use std::fs;
use std::path::PathBuf;

pub const DEFAULT_DOWNLOAD_CONNECTIONS: usize = 8;
pub const MAX_DOWNLOAD_CONNECTIONS: usize = 16;
/// Number of chapters downloaded simultaneously (parallel chapter jobs).
pub const DEFAULT_DOWNLOAD_CONCURRENCY: usize = 2;
pub const MAX_DOWNLOAD_CONCURRENCY: usize = 8;

/// UI language. Persisted as `language=tr` / `language=en` in settings.tsv.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UiLanguage {
    Turkish,
    English,
}

impl UiLanguage {
    pub const ALL: [UiLanguage; 2] = [UiLanguage::Turkish, UiLanguage::English];

    pub fn code(self) -> &'static str {
        match self {
            UiLanguage::Turkish => "tr",
            UiLanguage::English => "en",
        }
    }

    /// Native name shown in the language selector (never translated).
    pub fn native_name(self) -> &'static str {
        match self {
            UiLanguage::Turkish => "Türkçe",
            UiLanguage::English => "English",
        }
    }

    pub fn from_setting(value: &str) -> Option<Self> {
        match value.trim().to_lowercase().as_str() {
            "tr" | "tr-tr" | "turkish" | "türkçe" => Some(UiLanguage::Turkish),
            "en" | "en-us" | "en-gb" | "english" => Some(UiLanguage::English),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BindAction {
    ScrollUp,
    ScrollDown,
    PrevChapter,
    NextChapter,
}

impl BindAction {
    pub const ALL: [BindAction; 4] = [
        BindAction::ScrollUp,
        BindAction::ScrollDown,
        BindAction::PrevChapter,
        BindAction::NextChapter,
    ];

    pub fn index(self) -> usize {
        match self {
            BindAction::ScrollUp => 0,
            BindAction::ScrollDown => 1,
            BindAction::PrevChapter => 2,
            BindAction::NextChapter => 3,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BindAction::ScrollUp => crate::i18n::t("Yukarı kaydır"),
            BindAction::ScrollDown => crate::i18n::t("Aşağı kaydır"),
            BindAction::PrevChapter => crate::i18n::t("Önceki bölüm"),
            BindAction::NextChapter => crate::i18n::t("Sonraki bölüm"),
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            BindAction::ScrollUp => crate::i18n::t("Basılı tutunca yukarı kaydırır (Webtoon ve geniş sayfa)"),
            BindAction::ScrollDown => crate::i18n::t("Basılı tutunca aşağı kaydırır (Webtoon ve geniş sayfa)"),
            BindAction::PrevChapter => crate::i18n::t("Önceki bölüme geçer"),
            BindAction::NextChapter => crate::i18n::t("Sonraki bölüme geçer"),
        }
    }
}

/// Two assignable key slots per action. Defaults: W/↑, S/↓ scroll; ←/P previous chapter;
/// →/N next chapter.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct KeyBindings {
    pub slots: [[Option<Key>; 2]; 4],
}

impl Default for KeyBindings {
    fn default() -> Self {
        Self {
            slots: [
                [Some(Key::W), Some(Key::ArrowUp)],
                [Some(Key::S), Some(Key::ArrowDown)],
                [Some(Key::ArrowLeft), Some(Key::P)],
                [Some(Key::ArrowRight), Some(Key::N)],
            ],
        }
    }
}

impl KeyBindings {
    pub fn keys(&self, action: BindAction) -> impl Iterator<Item = Key> + '_ {
        self.slots[action.index()].iter().flatten().copied()
    }

    pub fn has(&self, action: BindAction, key: Key) -> bool {
        self.slots[action.index()]
            .iter()
            .any(|slot| *slot == Some(key))
    }

    pub fn owns_key(&self, key: Key) -> bool {
        self.slots
            .iter()
            .flatten()
            .any(|slot| *slot == Some(key))
    }

    pub fn any_down(&self, input: &InputState, action: BindAction) -> bool {
        self.keys(action).any(|key| input.key_down(key))
    }

    /// True when the action key was pressed this frame (initial press, not key-repeat).
    pub fn any_pressed_once(&self, input: &InputState, action: BindAction) -> bool {
        self.keys(action).any(|bound| {
            input.events.iter().any(|event| {
                matches!(
                    event,
                    eframe::egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        ..
                    } if *key == bound
                )
            })
        })
    }

    /// Assigns `key` to `(action, slot)` and clears the same key from every other slot so one
    /// physical key never triggers two actions.
    pub fn assign(&mut self, action: BindAction, slot: usize, key: Key) {
        for a in 0..self.slots.len() {
            for s in 0..self.slots[a].len() {
                if self.slots[a][s] == Some(key) {
                    self.slots[a][s] = None;
                }
            }
        }
        if let Some(target) = self.slots[action.index()].get_mut(slot) {
            *target = Some(key);
        }
    }

    pub fn clear(&mut self, action: BindAction, slot: usize) {
        if let Some(target) = self.slots[action.index()].get_mut(slot) {
            *target = None;
        }
    }
}

pub fn key_label(key: Key) -> String {
    match key {
        Key::ArrowUp => "↑".to_string(),
        Key::ArrowDown => "↓".to_string(),
        Key::ArrowLeft => "←".to_string(),
        Key::ArrowRight => "→".to_string(),
        Key::Space => crate::i18n::t("Boşluk").to_string(),
        Key::Escape => "Esc".to_string(),
        Key::PageUp => "Page Up".to_string(),
        Key::PageDown => "Page Down".to_string(),
        other => other.name().to_string(),
    }
}

fn key_storage_name(key: Key) -> &'static str {
    key.name()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReaderModeSetting {
    Ltr,
    Rtl,
    Webtoon,
}

impl ReaderModeSetting {
    pub fn code(self) -> &'static str {
        match self {
            ReaderModeSetting::Ltr => "ltr",
            ReaderModeSetting::Rtl => "rtl",
            ReaderModeSetting::Webtoon => "webtoon",
        }
    }

    pub fn from_setting(value: &str) -> Option<Self> {
        match value.trim().to_lowercase().as_str() {
            "ltr" | "left-to-right" => Some(ReaderModeSetting::Ltr),
            "rtl" | "right-to-left" => Some(ReaderModeSetting::Rtl),
            "webtoon" | "vertical" => Some(ReaderModeSetting::Webtoon),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LibrarySortSetting {
    Alphabetical,
    Chapters,
    Recent,
}

impl LibrarySortSetting {
    pub fn code(self) -> &'static str {
        match self {
            LibrarySortSetting::Alphabetical => "alphabetical",
            LibrarySortSetting::Chapters => "chapters",
            LibrarySortSetting::Recent => "recent",
        }
    }

    pub fn from_setting(value: &str) -> Option<Self> {
        match value.trim().to_lowercase().as_str() {
            "alphabetical" | "alpha" | "title" => Some(LibrarySortSetting::Alphabetical),
            "chapters" | "chapter_count" => Some(LibrarySortSetting::Chapters),
            "recent" | "last_read" => Some(LibrarySortSetting::Recent),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum HistoryGrouping {
    #[default]
    Title,
    Date,
    None,
}

impl HistoryGrouping {
    fn code(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Date => "date",
            Self::None => "none",
        }
    }
}

/// Accent color used for primary controls, highlights and gradients.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AccentColor {
    Blue,
    Purple,
    Green,
    Orange,
    Pink,
    Teal,
}

impl AccentColor {
    pub const ALL: [AccentColor; 6] = [
        AccentColor::Blue,
        AccentColor::Purple,
        AccentColor::Green,
        AccentColor::Orange,
        AccentColor::Pink,
        AccentColor::Teal,
    ];

    pub fn code(self) -> &'static str {
        match self {
            AccentColor::Blue => "blue",
            AccentColor::Purple => "purple",
            AccentColor::Green => "green",
            AccentColor::Orange => "orange",
            AccentColor::Pink => "pink",
            AccentColor::Teal => "teal",
        }
    }

    pub fn from_setting(value: &str) -> Option<Self> {
        match value.trim().to_lowercase().as_str() {
            "blue" | "mavi" | "default" => Some(AccentColor::Blue),
            "purple" | "mor" | "violet" => Some(AccentColor::Purple),
            "green" | "yesil" | "yeşil" => Some(AccentColor::Green),
            "orange" | "turuncu" => Some(AccentColor::Orange),
            "pink" | "pembe" | "rose" => Some(AccentColor::Pink),
            "teal" | "turkuaz" | "cyan" => Some(AccentColor::Teal),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        crate::i18n::t(match self {
            AccentColor::Blue => "Mavi",
            AccentColor::Purple => "Mor",
            AccentColor::Green => "Yeşil",
            AccentColor::Orange => "Turuncu",
            AccentColor::Pink => "Pembe",
            AccentColor::Teal => "Turkuaz",
        })
    }
}

/// Corner rounding style for covers (and other rounded artwork).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CoverCorners {
    Sharp,
    Standard,
    Round,
}

impl CoverCorners {
    pub const ALL: [CoverCorners; 3] = [
        CoverCorners::Sharp,
        CoverCorners::Standard,
        CoverCorners::Round,
    ];

    pub fn code(self) -> &'static str {
        match self {
            CoverCorners::Sharp => "sharp",
            CoverCorners::Standard => "standard",
            CoverCorners::Round => "round",
        }
    }

    pub fn from_setting(value: &str) -> Option<Self> {
        match value.trim().to_lowercase().as_str() {
            "sharp" | "none" | "keskin" => Some(CoverCorners::Sharp),
            "standard" | "normal" | "standart" => Some(CoverCorners::Standard),
            "round" | "rounded" | "yuvarlak" => Some(CoverCorners::Round),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        crate::i18n::t(match self {
            CoverCorners::Sharp => "Keskin",
            CoverCorners::Standard => "Standart",
            CoverCorners::Round => "Yuvarlak",
        })
    }

    /// Multiplier applied to every cover corner radius.
    pub fn scale(self) -> f32 {
        match self {
            CoverCorners::Sharp => 0.0,
            CoverCorners::Standard => 1.0,
            CoverCorners::Round => 1.8,
        }
    }
}

/// Allowed interface scale range in percent.
pub const MIN_UI_SCALE_PERCENT: usize = 80;
pub const MAX_UI_SCALE_PERCENT: usize = 140;
pub const DEFAULT_UI_SCALE_PERCENT: usize = 100;

fn parse_bool_setting(value: &str) -> Option<bool> {
    match value.trim().to_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Some(true),
        "0" | "false" | "off" | "no" => Some(false),
        _ => None,
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AppSettings {
    /// UI language (default Turkish; older settings files without this key stay Turkish).
    pub language: UiLanguage,
    pub desktop: bool,
    pub reduce_motion: bool,
    pub compact_covers: bool,
    pub extension_grid: bool,
    pub auto_rotate_continue: bool,
    pub history_grouping: HistoryGrouping,
    pub show_authors: bool,
    /// None follows the interface language. An explicit empty list means all languages.
    pub reading_languages: Option<Vec<String>>,
    /// Dark theme on/off (default dark).
    pub dark_theme: bool,
    /// Accent color (default Mikeyomi blue).
    pub accent: AccentColor,
    /// Use pure black surfaces in dark mode (OLED screens).
    pub oled_black: bool,
    /// Corner roundness for covers.
    pub cover_corners: CoverCorners,
    /// Whole-interface zoom in percent (80..=140, default 100).
    pub ui_scale_percent: usize,
    /// Show NSFW sources/extensions (default true).
    pub show_nsfw: bool,
    /// Reader mode last chosen in the reader toolbar.
    pub reader_mode: ReaderModeSetting,
    #[cfg(translation)]
    pub(crate) zoom: crate::zoom::Settings,
    /// Translation source language code for downloaded chapters (Windows only).
    pub translation_source: String,
    /// Translation target language code for downloaded chapters (Windows only).
    pub translation_target: String,
    /// Whether pages are fit to the available width/height.
    pub fit_width: bool,
    /// Library grid sort order.
    pub library_sort: LibrarySortSetting,
    pub library_sort_reversed: bool,
    /// Chapters downloaded at the same time (1..=8, default 2).
    pub download_concurrency: usize,
    /// Segments per file (1 = single connection, up to 16).
    pub download_connections: usize,
    pub key_bindings: KeyBindings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            language: UiLanguage::Turkish,
            desktop: false,
            reduce_motion: false,
            compact_covers: false,
            extension_grid: false,
            auto_rotate_continue: false,
            history_grouping: HistoryGrouping::Title,
            show_authors: true,
            reading_languages: None,
            dark_theme: true,
            accent: AccentColor::Blue,
            oled_black: false,
            cover_corners: CoverCorners::Standard,
            ui_scale_percent: DEFAULT_UI_SCALE_PERCENT,
            show_nsfw: true,
            reader_mode: ReaderModeSetting::Ltr,
            #[cfg(translation)]
            zoom: Default::default(),
            translation_source: "ja".to_string(),
            translation_target: "tr".to_string(),
            fit_width: false,
            library_sort: LibrarySortSetting::Alphabetical,
            library_sort_reversed: false,
            download_concurrency: DEFAULT_DOWNLOAD_CONCURRENCY,
            download_connections: DEFAULT_DOWNLOAD_CONNECTIONS,
            key_bindings: KeyBindings::default(),
        }
    }
}

fn settings_path() -> Option<PathBuf> {
    Some(crate::app_paths::data_dir()?.join("settings.tsv"))
}

impl AppSettings {
    pub fn reading_languages(&self) -> Vec<String> {
        self.reading_languages.clone().unwrap_or_else(|| vec![self.language.code().to_owned()])
    }

    pub fn load() -> Self {
        let Some(path) = settings_path() else {
            return Self::default();
        };
        match fs::read_to_string(path) {
            Ok(text) => Self::from_text(&text),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) {
        let Some(path) = settings_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, self.to_text());
    }

    pub fn from_text(text: &str) -> Self {
        let mut settings = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim_end_matches('\r');
            match key {
                #[cfg(translation)]
                "reader_zoom" => settings.zoom = serde_json::from_str(value).unwrap_or_default(),
                "interface" => settings.desktop = value == "desktop",
                "reduce_motion" => settings.reduce_motion = parse_bool_setting(value).unwrap_or(false),
                "history_grouping" => settings.history_grouping = match value {
                    "date" => HistoryGrouping::Date,
                    "none" => HistoryGrouping::None,
                    _ => HistoryGrouping::Title,
                },
                "library_sort_reversed" => settings.library_sort_reversed = parse_bool_setting(value).unwrap_or(false),
                "extension_grid" => settings.extension_grid = parse_bool_setting(value).unwrap_or(false),
                "auto_rotate_continue" => settings.auto_rotate_continue = parse_bool_setting(value).unwrap_or(false),
                "compact_covers" => settings.compact_covers = parse_bool_setting(value).unwrap_or(false),
                "show_authors" => settings.show_authors = parse_bool_setting(value).unwrap_or(true),
                _ => {}
            }
            if key == "language" {
                if let Some(language) = UiLanguage::from_setting(value) {
                    settings.language = language;
                }
                continue;
            }
            if key == "reading_languages" {
                let mut codes = Vec::new();
                for code in value.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    let code = code.to_ascii_lowercase();
                    if !codes.contains(&code) {
                        codes.push(code);
                    }
                }
                settings.reading_languages = Some(codes);
                continue;
            }
            if key == "theme" {
                match value.trim().to_lowercase().as_str() {
                    "dark" => settings.dark_theme = true,
                    "light" => settings.dark_theme = false,
                    _ => {}
                }
                continue;
            }
            if key == "accent" {
                if let Some(accent) = AccentColor::from_setting(value) {
                    settings.accent = accent;
                }
                continue;
            }
            if key == "oled_black" {
                if let Some(oled) = parse_bool_setting(value) {
                    settings.oled_black = oled;
                }
                continue;
            }
            if key == "cover_corners" {
                if let Some(corners) = CoverCorners::from_setting(value) {
                    settings.cover_corners = corners;
                }
                continue;
            }
            if key == "ui_scale" {
                if let Ok(scale) = value.trim().parse::<usize>() {
                    settings.ui_scale_percent =
                        scale.clamp(MIN_UI_SCALE_PERCENT, MAX_UI_SCALE_PERCENT);
                }
                continue;
            }
            if key == "show_nsfw" {
                if let Some(show) = parse_bool_setting(value) {
                    settings.show_nsfw = show;
                }
                continue;
            }
            if key == "reader_mode" {
                if let Some(mode) = ReaderModeSetting::from_setting(value) {
                    settings.reader_mode = mode;
                }
                continue;
            }
            if key == "translate_source" {
                let value = value.trim();
                if !value.is_empty() && value.len() <= 16 && value.is_ascii() {
                    settings.translation_source = value.to_string();
                }
                continue;
            }
            if key == "translate_target" {
                let value = value.trim();
                if !value.is_empty() && value.len() <= 16 && value.is_ascii() {
                    settings.translation_target = value.to_string();
                }
                continue;
            }
            if key == "fit_width" {
                if let Some(fit) = parse_bool_setting(value) {
                    settings.fit_width = fit;
                }
                continue;
            }
            if key == "library_sort" {
                if let Some(sort) = LibrarySortSetting::from_setting(value) {
                    settings.library_sort = sort;
                }
                continue;
            }
            if key == "download_connections" {
                if let Ok(connections) = value.trim().parse::<usize>() {
                    settings.download_connections = connections.clamp(1, MAX_DOWNLOAD_CONNECTIONS);
                }
                continue;
            }
            if key == "download_concurrency" {
                if let Ok(concurrency) = value.trim().parse::<usize>() {
                    settings.download_concurrency =
                        concurrency.clamp(1, MAX_DOWNLOAD_CONCURRENCY);
                }
                continue;
            }
            // key.<action>.<slot>=<key name>  (empty value = cleared slot)
            let parts: Vec<&str> = key.split('.').collect();
            if parts.len() == 3 && parts[0] == "key" {
                let (Ok(action), Ok(slot)) =
                    (parts[1].parse::<usize>(), parts[2].parse::<usize>())
                else {
                    continue;
                };
                if action < settings.key_bindings.slots.len()
                    && slot < settings.key_bindings.slots[action].len()
                {
                    let parsed = if value.trim().is_empty() {
                        None
                    } else {
                        Key::from_name(value.trim())
                    };
                    settings.key_bindings.slots[action][slot] = parsed;
                }
            }
        }
        settings
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("language={}\n", self.language.code()));
        out.push_str(if self.desktop { "interface=desktop\n" } else { "interface=classic\n" });
        out.push_str(&format!("history_grouping={}\n", self.history_grouping.code()));
        out.push_str(&format!("library_sort_reversed={}\n", self.library_sort_reversed as u8));
        out.push_str(&format!("extension_grid={}\n", self.extension_grid as u8));
        out.push_str(&format!("auto_rotate_continue={}\n", self.auto_rotate_continue as u8));
        out.push_str(&format!("reduce_motion={}\ncompact_covers={}\nshow_authors={}\n",
            self.reduce_motion as u8, self.compact_covers as u8, self.show_authors as u8));
        if let Some(codes) = &self.reading_languages {
            out.push_str(&format!("reading_languages={}\n", codes.join(",")));
        }
        out.push_str(&format!(
            "theme={}\n",
            if self.dark_theme { "dark" } else { "light" }
        ));
        out.push_str(&format!("accent={}\n", self.accent.code()));
        out.push_str(&format!(
            "oled_black={}\n",
            if self.oled_black { 1 } else { 0 }
        ));
        out.push_str(&format!("cover_corners={}\n", self.cover_corners.code()));
        out.push_str(&format!(
            "ui_scale={}\n",
            self.ui_scale_percent
                .clamp(MIN_UI_SCALE_PERCENT, MAX_UI_SCALE_PERCENT)
        ));
        out.push_str(&format!(
            "show_nsfw={}\n",
            if self.show_nsfw { 1 } else { 0 }
        ));
        out.push_str(&format!("reader_mode={}\n", self.reader_mode.code()));
        #[cfg(translation)]
        if let Ok(value) = serde_json::to_string(&self.zoom) {
            out.push_str(&format!("reader_zoom={value}\n"));
        }
        out.push_str(&format!("translate_source={}\n", self.translation_source));
        out.push_str(&format!("translate_target={}\n", self.translation_target));
        out.push_str(&format!(
            "fit_width={}\n",
            if self.fit_width { 1 } else { 0 }
        ));
        out.push_str(&format!(
            "library_sort={}\n",
            self.library_sort.code()
        ));
        out.push_str(&format!(
            "download_connections={}\n",
            self.download_connections.clamp(1, MAX_DOWNLOAD_CONNECTIONS)
        ));
        out.push_str(&format!(
            "download_concurrency={}\n",
            self.download_concurrency.clamp(1, MAX_DOWNLOAD_CONCURRENCY)
        ));
        for action in 0..self.key_bindings.slots.len() {
            for slot in 0..self.key_bindings.slots[action].len() {
                let value = self.key_bindings.slots[action][slot]
                    .map(key_storage_name)
                    .unwrap_or("");
                out.push_str(&format!("key.{action}.{slot}={value}\n"));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_languages_follow_ui_until_selected_and_roundtrip_including_all() {
        let mut settings = AppSettings::from_text("language=en\n");
        assert_eq!(settings.reading_languages(), ["en"]);
        settings.language = UiLanguage::Turkish;
        assert_eq!(AppSettings::from_text(&settings.to_text()).reading_languages(), ["tr"]);

        let selected = AppSettings::from_text("reading_languages=EN, pt-BR,en\nlanguage=tr\n");
        assert_eq!(AppSettings::from_text(&selected.to_text()).reading_languages(), ["en", "pt-br"]);
        settings.reading_languages = Some(Vec::new());
        assert!(AppSettings::from_text(&settings.to_text()).reading_languages().is_empty());
    }

    #[test]
    fn classic_by_default_and_desktop_preferences_survive_switches() {
        let mut settings = AppSettings::from_text("language=en\nreading_languages=en,es\n");
        assert!(!settings.desktop);
        settings.desktop = true;
        settings.reduce_motion = true;
        settings.compact_covers = true;
        settings.extension_grid = true;
        settings.library_sort_reversed = true;
        settings.auto_rotate_continue = true;
        assert_eq!(settings.history_grouping, HistoryGrouping::Title);
        settings.history_grouping = HistoryGrouping::Date;
        settings.show_authors = false;
        let mut loaded = AppSettings::from_text(&settings.to_text());
        assert_eq!(loaded, settings);
        loaded.desktop = false;
        let classic = AppSettings::from_text(&loaded.to_text());
        assert!(!classic.desktop);
        assert!(classic.reduce_motion && classic.compact_covers && !classic.show_authors);
        assert_eq!(classic.reading_languages(), ["en", "es"]);
    }

    #[test]
    fn defaults_cover_scroll_and_chapter_keys() {
        let bindings = KeyBindings::default();
        let up: Vec<Key> = bindings.keys(BindAction::ScrollUp).collect();
        let down: Vec<Key> = bindings.keys(BindAction::ScrollDown).collect();
        assert_eq!(up, vec![Key::W, Key::ArrowUp]);
        assert_eq!(down, vec![Key::S, Key::ArrowDown]);
        assert!(bindings.has(BindAction::PrevChapter, Key::ArrowLeft));
        assert!(bindings.has(BindAction::NextChapter, Key::ArrowRight));
    }

    #[test]
    fn assign_moves_key_and_roundtrips_settings_text() {
        let mut settings = AppSettings::default();
        assert_eq!(settings.language, UiLanguage::Turkish);
        settings.language = UiLanguage::English;
        settings.dark_theme = false;
        settings.accent = AccentColor::Purple;
        settings.oled_black = true;
        settings.cover_corners = CoverCorners::Round;
        settings.ui_scale_percent = 115;
        settings.show_nsfw = false;
        settings.reader_mode = ReaderModeSetting::Webtoon;
        settings.translation_source = "en".to_string();
        settings.translation_target = "tr".to_string();
        settings.fit_width = true;
        settings.library_sort = LibrarySortSetting::Recent;
        settings.download_connections = 16;
        settings.download_concurrency = 4;
        // Assigning S to next chapter must remove S from scroll down.
        settings
            .key_bindings
            .assign(BindAction::NextChapter, 1, Key::S);
        assert_eq!(
            settings.key_bindings.keys(BindAction::ScrollDown).collect::<Vec<_>>(),
            vec![Key::ArrowDown]
        );
        assert_eq!(
            settings.key_bindings.keys(BindAction::NextChapter).collect::<Vec<_>>(),
            vec![Key::ArrowRight, Key::S]
        );
        // Clearing a slot is persisted as an empty value and restores as None.
        settings.key_bindings.clear(BindAction::ScrollUp, 0);
        settings.key_bindings.assign(BindAction::PrevChapter, 0, Key::Space);
        let text = settings.to_text();
        let loaded = AppSettings::from_text(&text);
        assert_eq!(loaded, settings);
        assert_eq!(loaded.download_connections, 16);
        assert_eq!(loaded.download_concurrency, 4);
        assert_eq!(loaded.language, UiLanguage::English);
        assert_eq!(loaded.accent, AccentColor::Purple);
        assert!(loaded.oled_black);
        assert_eq!(loaded.cover_corners, CoverCorners::Round);
        assert_eq!(loaded.ui_scale_percent, 115);
        let look = AppSettings::from_text(
            "accent=teal\noled_black=1\ncover_corners=sharp\nui_scale=150\n",
        );
        assert_eq!(look.accent, AccentColor::Teal);
        assert!(look.oled_black);
        assert_eq!(look.cover_corners, CoverCorners::Sharp);
        assert_eq!(look.ui_scale_percent, MAX_UI_SCALE_PERCENT);
        let bad_look = AppSettings::from_text(
            "accent=chartreuse\ncover_corners=pillow\nui_scale=10\n",
        );
        assert_eq!(bad_look.accent, AccentColor::Blue);
        assert_eq!(bad_look.cover_corners, CoverCorners::Standard);
        assert_eq!(bad_look.ui_scale_percent, MIN_UI_SCALE_PERCENT);
        assert!(!bad_look.oled_black);
        assert_eq!(AppSettings::from_text("language=tr\n").language, UiLanguage::Turkish);
        assert_eq!(AppSettings::from_text("language=EN\n").language, UiLanguage::English);
        assert_eq!(AppSettings::from_text("language=xx\n").language, UiLanguage::Turkish);
        assert_eq!(AppSettings::from_text("download_connections=4\n").language, UiLanguage::Turkish);
        assert_eq!(loaded.key_bindings.slots[BindAction::ScrollUp.index()][0], None);
        assert_eq!(
            loaded.key_bindings.slots[BindAction::PrevChapter.index()][0],
            Some(Key::Space)
        );
        assert!(loaded.key_bindings.has(BindAction::NextChapter, Key::S));
        let defaults = AppSettings::default();
        assert_eq!(defaults.download_connections, 8);
        assert_eq!(defaults.download_concurrency, 2);
        assert!(defaults.dark_theme);
        assert!(defaults.show_nsfw);
        assert_eq!(defaults.reader_mode, ReaderModeSetting::Ltr);
        assert!(!defaults.fit_width);
        assert!(!loaded.dark_theme);
        assert!(!loaded.show_nsfw);
        assert_eq!(loaded.reader_mode, ReaderModeSetting::Webtoon);
        assert_eq!(loaded.translation_source, "en");
        assert_eq!(loaded.translation_target, "tr");
        assert!(loaded.fit_width);
        assert_eq!(loaded.library_sort, LibrarySortSetting::Recent);
        let prefs = AppSettings::from_text(
            "theme=light\nshow_nsfw=0\nreader_mode=RTL\nfit_width=true\nlibrary_sort=chapters\n",
        );
        assert!(!prefs.dark_theme);
        assert!(!prefs.show_nsfw);
        assert_eq!(prefs.reader_mode, ReaderModeSetting::Rtl);
        assert!(prefs.fit_width);
        assert_eq!(prefs.library_sort, LibrarySortSetting::Chapters);
        let bad_prefs = AppSettings::from_text(
            "theme=blue\nshow_nsfw=maybe\nreader_mode=diagonal\nfit_width=2\nlibrary_sort=random\n",
        );
        assert!(bad_prefs.dark_theme);
        assert!(bad_prefs.show_nsfw);
        assert_eq!(bad_prefs.reader_mode, ReaderModeSetting::Ltr);
        assert!(!bad_prefs.fit_width);
        assert_eq!(bad_prefs.library_sort, LibrarySortSetting::Alphabetical);
        assert_eq!(AppSettings::from_text("download_connections=99\n").download_connections, 16);
        // Settings files from before the concurrency option default to 2 chapters at once.
        let old = AppSettings::from_text("download_connections=4\nkey.0.0=W\n");
        assert_eq!(old.download_connections, 4);
        assert_eq!(old.download_concurrency, 2);
        assert_eq!(AppSettings::from_text("download_concurrency=99\n").download_concurrency, 8);
        assert_eq!(AppSettings::from_text("download_concurrency=0\n").download_concurrency, 1);
    }
}
