//! Native desktop reader built with egui/eframe.

use crate::apk_bridge::{self, ApkSource};
use crate::chapter_recognition::{parse_chapter_numbers, to_double, ChapterInput};
use crate::download_manager;
use crate::downloads;
use crate::extensions::{self, AvailableExtension, ExtensionStore, InstalledExtension};
use crate::settings::{self, AppSettings, BindAction, KeyBindings};
use crate::local;
use crate::script::{self, ScriptExtension, SearchResult};
use crate::ui_theme::{self, ButtonKind, Icon, Palette};
use eframe::egui;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

/// Decodes the embedded application logo into the window/taskbar icon.
fn app_icon() -> egui::IconData {
    const BYTES: &[u8] = include_bytes!("../assets/icon.png");
    match image::load_from_memory(BYTES) {
        Ok(decoded) => {
            let rgba = decoded.into_rgba8();
            egui::IconData {
                width: rgba.width(),
                height: rgba.height(),
                rgba: rgba.into_raw(),
            }
        }
        Err(_) => egui::IconData {
            rgba: vec![0, 0, 0, 0],
            width: 1,
            height: 1,
        },
    }
}

static LAST_UI_ACTIVITY_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn touch_ui_activity() {
    LAST_UI_ACTIVITY_MS.store(now_ms(), std::sync::atomic::Ordering::Relaxed);
}

#[cfg(windows)]
fn trim_own_working_set() {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn SetProcessWorkingSetSize(
            process: *mut core::ffi::c_void,
            minimum: usize,
            maximum: usize,
        ) -> i32;
    }
    unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

pub fn run(library: PathBuf) -> Result<(), String> {
    run_with_local(library, Vec::new())
}

/// Opens the GUI and adds `initial_local` files/folders to the user's local sources.
pub fn run_with_local(library: PathBuf, initial_local: Vec<PathBuf>) -> Result<(), String> {
    touch_ui_activity();
    #[cfg(windows)]
    thread::spawn(|| loop {
        thread::sleep(std::time::Duration::from_secs(5));
        let last = LAST_UI_ACTIVITY_MS.load(std::sync::atomic::Ordering::Relaxed);
        if last != 0 && now_ms().saturating_sub(last) >= 12_000 {
            trim_own_working_set();
        }
    });
    // Background UI tests launch the window off screen without activating it so they never
    // disturb whatever is on the user's desktop.
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1000.0, 600.0])
        .with_min_inner_size([760.0, 480.0])
        .with_app_id("mikeyomi")
        .with_icon(std::sync::Arc::new(app_icon()))
        .with_title("Mikeyomi");
    if std::env::var_os("MIKEYOMI_TEST_OFFSCREEN").is_some() {
        viewport = viewport
            .with_position([-3000.0, -3000.0])
            .with_active(false)
            .with_taskbar(false);
    } else {
        viewport = viewport.with_position([20.0, 10.0]);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Mikeyomi",
        options,
        Box::new(move |cc| Ok(Box::new(ReaderApp::new(cc, library, initial_local)))),
    )
    .map_err(|e| format!("window error: {e}"))
}

#[derive(Clone, Copy)]
struct ProgressEntry {
    page: usize,
    total: usize,
    at: u64,
}

/// A chapter is marked as read/watched only once the last page has been reached.
fn progress_is_completed(entry: &ProgressEntry) -> bool {
    entry.total > 0 && entry.page + 1 >= entry.total
}

/// Merely opening a chapter saves page 0; legacy files may contain such entries. They are not
/// real reading progress (a 1-page chapter at page 0 is still valid/completed).
fn progress_entry_is_started(page: usize, total: usize) -> bool {
    total > 0 && (page > 0 || total == 1)
}

#[derive(Default)]
struct Progress {
    entries: HashMap<(String, String), ProgressEntry>,
    path: Option<PathBuf>,
}

impl Progress {
    fn load() -> Self {
        Self::from_path(progress_path())
    }

    fn from_path(path: Option<PathBuf>) -> Self {
        let mut entries = HashMap::new();
        if let Some(path) = &path {
            if let Ok(text) = fs::read_to_string(path) {
                for line in text.lines() {
                    let parts: Vec<&str> = line.split('\t').collect();
                    if parts.len() >= 5 {
                        if let (Ok(page), Ok(total), Ok(at)) = (
                            parts[2].parse::<usize>(),
                            parts[3].parse::<usize>(),
                            parts[4].parse::<u64>(),
                        ) {
                            if progress_entry_is_started(page, total) {
                                entries.insert(
                                    (parts[0].to_string(), parts[1].to_string()),
                                    ProgressEntry { page, total, at },
                                );
                            }
                        }
                    }
                }
            }
        }
        Self { entries, path }
    }

    fn get(&self, manga: &str, chapter: &str) -> Option<&ProgressEntry> {
        self.entries.get(&(manga.to_string(), chapter.to_string()))
    }

    /// Scan history once for the filtered library, keeping unread titles at zero.
    fn latest_for_titles<'a>(
        &self,
        titles: impl Iterator<Item = &'a str>,
    ) -> HashMap<&'a str, u64> {
        let mut latest: HashMap<_, _> = titles.map(|name| (name, 0)).collect();
        for ((name, _), entry) in &self.entries {
            if let Some(at) = latest.get_mut(name.as_str()) {
                *at = entry.at.max(*at);
            }
        }
        latest
    }

    fn last_for(&self, manga: &str) -> Option<(String, usize)> {
        self.entries
            .iter()
            .filter(|((m, _), _)| m == manga)
            .max_by_key(|(_, entry)| entry.at)
            .map(|((_, chapter), entry)| (chapter.clone(), entry.page))
    }

    fn set(&mut self, manga: &str, chapter: &str, page: usize, total: usize) {
        self.entries.insert(
            (manga.to_string(), chapter.to_string()),
            ProgressEntry {
                page,
                total,
                at: now_ms(),
            },
        );
        if let Some(path) = &self.path {
            // Page turns are frequent. Reserve the synced replacement for explicit deletions.
            let save = || -> std::io::Result<()> {
                if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
                fs::write(path, self.to_text())
            };
            if let Err(error) = save() {
                eprintln!("Could not save reading progress: {error}");
            }
        }
    }

    fn to_text(&self) -> String {
        let mut out = String::new();
        for ((manga, chapter), entry) in &self.entries {
            let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\n",
                clean(manga),
                clean(chapter),
                entry.page,
                entry.total,
                entry.at
            ));
        }
        out
    }
}

/// Persisted metadata of an online manga seen in History, so an entry can be resumed later even
/// when the manga is not part of the local library or not open in the current session.
#[derive(Clone)]
struct HistoryManga {
    source_id: String,
    online_url: String,
    author: String,
    thumbnail: String,
    description: String,
    source_label: String,
}

fn history_meta_path() -> Option<PathBuf> {
    progress_path().map(|path| path.with_file_name("history_meta.tsv"))
}

fn clean_tsv_field(value: &str) -> String {
    value.replace(['\t', '\n', '\r'], " ")
}

fn load_history_meta() -> HashMap<String, HistoryManga> {
    let mut out = HashMap::new();
    let Some(path) = history_meta_path() else {
        return out;
    };
    let Ok(text) = fs::read_to_string(path) else {
        return out;
    };
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 7 || parts[0].is_empty() {
            continue;
        }
        out.insert(
            parts[0].to_string(),
            HistoryManga {
                source_id: parts[1].to_string(),
                online_url: parts[2].to_string(),
                author: parts[3].to_string(),
                thumbnail: parts[4].to_string(),
                description: parts[5].to_string(),
                source_label: parts[6].to_string(),
            },
        );
    }
    out
}

fn save_history_meta(meta: &HashMap<String, HistoryManga>) {
    if let Some(path) = history_meta_path() {
        if let Err(error) = storage::replace(&path, &history_meta_text(meta)) {
            eprintln!("Cannot save {}: {error}",path.display());
        }
    }
}

fn history_meta_text(meta: &HashMap<String, HistoryManga>) -> String {
    let mut out = String::new();
    for (manga, entry) in meta {
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            clean_tsv_field(manga),
            clean_tsv_field(&entry.source_id),
            clean_tsv_field(&entry.online_url),
            clean_tsv_field(&entry.author),
            clean_tsv_field(&entry.thumbnail),
            clean_tsv_field(&entry.description),
            clean_tsv_field(&entry.source_label),
        ));
    }
    out
}

/// Chapter metadata remembered from fetched chapter lists or imported phone backups so a
/// Mihon/Tachiyomi export can include real chapter URLs even if the manga is not open.
#[derive(Clone, Debug)]
struct RemoteChapter {
    url: String,
    name: String,
    volume: Option<String>,
    number: Option<String>,
    number_value: f64,
}

fn remote_chapters_path() -> Option<PathBuf> {
    progress_path().map(|path| path.with_file_name("remote_chapters.tsv"))
}

fn load_remote_chapters() -> HashMap<String, Vec<RemoteChapter>> {
    let mut out: HashMap<String, Vec<RemoteChapter>> = HashMap::new();
    let Some(path) = remote_chapters_path() else {
        return out;
    };
    let Ok(text) = fs::read_to_string(path) else {
        return out;
    };
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 6 || parts[0].is_empty() || parts[1].is_empty() || parts[2].is_empty() {
            continue;
        }
        let opt = |index: usize| (!parts[index].is_empty()).then(|| parts[index].to_string());
        out.entry(parts[0].to_string())
            .or_default()
            .push(RemoteChapter {
                url: parts[1].to_string(),
                name: parts[2].to_string(),
                volume: opt(3),
                number: opt(4),
                number_value: parts[5].parse().unwrap_or(-1.0),
            });
    }
    out
}

fn save_remote_chapters(cache: &HashMap<String, Vec<RemoteChapter>>) {
    let Some(path) = remote_chapters_path() else {
        return;
    };
    let mut out = String::new();
    for (manga, chapters) in cache {
        for chapter in chapters {
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\n",
                clean_tsv_field(manga),
                clean_tsv_field(&chapter.url),
                clean_tsv_field(&chapter.name),
                clean_tsv_field(chapter.volume.as_deref().unwrap_or("")),
                clean_tsv_field(chapter.number.as_deref().unwrap_or("")),
                chapter.number_value
            ));
        }
    }
    if let Err(error) = storage::replace(&path, &out) {
        eprintln!("Cannot save {}: {error}", path.display());
    }
}

/// Persisted entry of an online manga added to the library ("Kütüphaneye ekle").
#[derive(Clone)]
struct LibraryManga {
    source_id: String,
    online_url: String,
    author: String,
    thumbnail: String,
    description: String,
    source_label: String,
    chapter_count: usize,
    /// Latest chapter the user has already seen (or the anchor before pending updates).
    latest_chapter_seen: String,
    /// Chapters newer than `latest_chapter_seen`; shown in Updates and as badges.
    new_chapters: Vec<String>,
}

fn online_library_path() -> Option<PathBuf> {
    progress_path().map(|path| path.with_file_name("library.tsv"))
}

fn hidden_local_path() -> Option<PathBuf> {
    progress_path().map(|path| path.with_file_name("library_hidden.tsv"))
}

fn load_online_library() -> HashMap<String, LibraryManga> {
    let mut out = HashMap::new();
    let Some(path) = online_library_path() else {
        return out;
    };
    let Ok(text) = fs::read_to_string(path) else {
        return out;
    };
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 8 || parts[0].is_empty() {
            continue;
        }
        out.insert(
            parts[0].to_string(),
            LibraryManga {
                source_id: parts[1].to_string(),
                online_url: parts[2].to_string(),
                author: parts[3].to_string(),
                thumbnail: parts[4].to_string(),
                description: parts[5].to_string(),
                source_label: parts[6].to_string(),
                chapter_count: parts[7].parse::<usize>().unwrap_or(0),
                latest_chapter_seen: parts.get(8).copied().unwrap_or("").to_string(),
                new_chapters: parts
                    .get(9)
                    .copied()
                    .unwrap_or("")
                    .split('\u{1f}')
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_string)
                    .collect(),
            },
        );
    }
    out
}

fn save_online_library(library: &HashMap<String, LibraryManga>) {
    if let Some(path) = online_library_path() {
        if let Err(error) = storage::replace(&path, &online_library_text(library)) {
            eprintln!("Cannot save {}: {error}",path.display());
        }
    }
}

fn online_library_text(library: &HashMap<String, LibraryManga>) -> String {
    let mut out = String::new();
    for (manga, entry) in library {
        let new_chapters = entry
            .new_chapters
            .iter()
            .map(|name| clean_tsv_field(name))
            .collect::<Vec<_>>()
            .join("\u{1f}");
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            clean_tsv_field(manga),
            clean_tsv_field(&entry.source_id),
            clean_tsv_field(&entry.online_url),
            clean_tsv_field(&entry.author),
            clean_tsv_field(&entry.thumbnail),
            clean_tsv_field(&entry.description),
            clean_tsv_field(&entry.source_label),
            entry.chapter_count,
            clean_tsv_field(&entry.latest_chapter_seen),
            new_chapters,
        ));
    }
    out
}

/// Compares a freshly fetched chapter list (ascending order) with the entry's last-seen anchor
/// and updates `new_chapters` / `chapter_count`. Preserves pending updates until the user views
/// the manga or marks updates as read; handles legacy entries that only stored a chapter count.
fn apply_update_listing(entry: &mut LibraryManga, chapters: &[String]) {
    let total = chapters.len();
    let latest = chapters.last().cloned().unwrap_or_default();
    let seen = entry.latest_chapter_seen.clone();
    if seen.is_empty() {
        // Legacy entry (only chapter_count persisted): use the count delta to find new chapters.
        if total > entry.chapter_count {
            let delta = total - entry.chapter_count;
            let start = total - delta;
            entry.new_chapters = chapters[start..].to_vec();
            entry.latest_chapter_seen = if start > 0 {
                chapters[start - 1].clone()
            } else {
                latest
            };
        } else {
            entry.latest_chapter_seen = latest;
        }
        entry.chapter_count = total;
        return;
    }
    if let Some(pos) = chapters.iter().position(|name| name == &seen) {
        // Fresh listing still contains the last seen chapter: everything after it is new.
        entry.new_chapters = chapters[pos + 1..].to_vec();
    } else if total > entry.chapter_count {
        // Anchor vanished (source renumbered chapters) but the list grew: fall back to delta.
        let delta = total - entry.chapter_count;
        let start = total - delta;
        entry.new_chapters = chapters[start..].to_vec();
        entry.latest_chapter_seen = if start > 0 {
            chapters[start - 1].clone()
        } else {
            latest
        };
    } else if entry.new_chapters.is_empty() && !latest.is_empty() {
        entry.latest_chapter_seen = latest;
    }
    entry.chapter_count = total;
}

fn load_hidden_local() -> HashSet<String> {
    let mut out = HashSet::new();
    let Some(path) = hidden_local_path() else {
        return out;
    };
    let Ok(text) = fs::read_to_string(path) else {
        return out;
    };
    for line in text.lines() {
        let name = line.trim();
        if !name.is_empty() {
            out.insert(name.to_string());
        }
    }
    out
}

fn save_hidden_local(hidden: &HashSet<String>) {
    let Some(path) = hidden_local_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut names: Vec<&String> = hidden.iter().collect();
    names.sort();
    let mut out = String::new();
    for name in names {
        out.push_str(&clean_tsv_field(name));
        out.push('\n');
    }
    let _ = fs::write(path, out);
}

fn local_paths_file() -> Option<PathBuf> {
    progress_path().map(|path| path.with_file_name("local_paths.tsv"))
}

fn load_local_paths() -> Vec<PathBuf> {
    let Some(path) = local_paths_file() else {
        return Vec::new();
    };
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = Vec::new();
    for line in text.lines() {
        let raw = line.trim_end_matches('\r').trim();
        if raw.is_empty() {
            continue;
        }
        let path = PathBuf::from(raw);
        if !out.iter().any(|existing| same_user_path(existing, &path)) {
            out.push(path);
        }
    }
    out
}

fn save_local_paths(paths: &[PathBuf]) {
    let Some(path) = local_paths_file() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut out = String::new();
    for path in paths {
        out.push_str(&path.to_string_lossy().replace(['\t', '\n', '\r'], " "));
        out.push('\n');
    }
    let _ = fs::write(path, out);
}

/// Absolute, canonical path for user-added files/folders (strips the Windows `\\?\` prefix).
fn normalize_user_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let canonical = fs::canonicalize(&absolute).unwrap_or(absolute);
    #[cfg(windows)]
    {
        let text = canonical.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    canonical
}

fn same_user_path(a: &Path, b: &Path) -> bool {
    let na = normalize_user_path(a);
    let nb = normalize_user_path(b);
    #[cfg(windows)]
    {
        na.to_string_lossy().to_lowercase() == nb.to_string_lossy().to_lowercase()
    }
    #[cfg(not(windows))]
    {
        na == nb
    }
}

fn home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            if !profile.is_empty() {
                return PathBuf::from(profile);
            }
        }
        if let (Some(drive), Some(path)) =
            (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH"))
        {
            let mut home = PathBuf::from(drive);
            home.push(path);
            return home;
        }
    }
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn documents_dir() -> PathBuf {
    #[cfg(not(windows))]
    if let Some(documents) = xdg_user_dir("XDG_DOCUMENTS_DIR") {
        return documents;
    }
    home_dir().join("Documents")
}

fn default_backup_dir() -> PathBuf {
    documents_dir().join("Mikeyomi Yedekleri")
}

/// Opens an http(s) URL in the user's default browser.
fn open_external_url(url: &str) -> Result<(), String> {
    use std::process::Command;
    #[cfg(target_os = "windows")]
    let result = Command::new("rundll32.exe")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let result = Command::new("open").arg(url).spawn();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let result = Command::new("xdg-open").arg(url).spawn().or_else(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            Command::new("gio").args(["open", url]).spawn()
        } else {
            Err(error)
        }
    });
    result
        .map(|_| ())
        .map_err(|error| crate::trf!("Tarayıcı açılamadı: {error}", "Could not open browser: {error}").to_string())
}

/// Reads a localized XDG user folder (Desktop/Documents/Download) on Linux desktops.
#[cfg(not(windows))]
fn xdg_user_dir(key: &str) -> Option<PathBuf> {
    let home = home_dir();
    let text = fs::read_to_string(home.join(".config/user-dirs.dirs")).ok()?;
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix(&format!("{key}=")) else {
            continue;
        };
        let value = rest.trim().trim_matches('"');
        let path = if let Some(relative) = value.strip_prefix("$HOME/") {
            home.join(relative)
        } else if value == "$HOME" {
            home.clone()
        } else {
            PathBuf::from(value)
        };
        if path.is_dir() {
            return Some(path);
        }
    }
    None
}

fn local_shortcuts(library: &Path) -> Vec<(String, PathBuf)> {
    let home = home_dir();
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    let push = |out: &mut Vec<(String, PathBuf)>, label: String, path: PathBuf| {
        if path.is_dir() && !out.iter().any(|(_, existing)| *existing == path) {
            out.push((label, path));
        }
    };
    push(&mut out, crate::i18n::t("Ana dizin").to_string(), home.clone());
    #[cfg(not(windows))]
    {
        let desktop = xdg_user_dir("XDG_DESKTOP_DIR").unwrap_or_else(|| home.join("Desktop"));
        push(&mut out, crate::i18n::t("Masaüstü").to_string(), desktop);
        let documents =
            xdg_user_dir("XDG_DOCUMENTS_DIR").unwrap_or_else(|| home.join("Documents"));
        push(&mut out, crate::i18n::t("Belgeler").to_string(), documents);
        let downloads =
            xdg_user_dir("XDG_DOWNLOAD_DIR").unwrap_or_else(|| home.join("Downloads"));
        push(
            &mut out,
            crate::i18n::t("İndirilenler").to_string(),
            downloads,
        );
    }
    #[cfg(windows)]
    {
        push(
            &mut out,
            crate::i18n::t("Masaüstü").to_string(),
            home.join("Desktop"),
        );
        push(
            &mut out,
            crate::i18n::t("Belgeler").to_string(),
            home.join("Documents"),
        );
        push(
            &mut out,
            crate::i18n::t("İndirilenler").to_string(),
            home.join("Downloads"),
        );
    }
    push(
        &mut out,
        crate::i18n::t("Kitaplık klasörü").to_string(),
        library.to_path_buf(),
    );
    out
}

fn system_roots() -> Vec<(String, PathBuf)> {
    let mut roots = Vec::new();
    #[cfg(windows)]
    {
        for letter in b'A'..=b'Z' {
            let label = format!("{}:", letter as char);
            let path = PathBuf::from(format!("{label}\\"));
            if path.exists() {
                roots.push((label, path));
            }
        }
    }
    #[cfg(not(windows))]
    {
        roots.push(("/".to_string(), PathBuf::from("/")));
        if let Some(user) = std::env::var_os("USER") {
            let media = PathBuf::from("/media").join(&user);
            if media.is_dir() {
                roots.push((media.display().to_string(), media));
            }
            let run_media = PathBuf::from("/run/media").join(&user);
            if run_media.is_dir() {
                roots.push((run_media.display().to_string(), run_media));
            }
        }
        let mnt = PathBuf::from("/mnt");
        if mnt.is_dir() {
            roots.push(("/mnt".to_string(), mnt));
        }
    }
    roots
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LocalPickerMode {
    File,
    Folder,
}

struct LocalPicker {
    mode: LocalPickerMode,
    dir: PathBuf,
    selected: Option<PathBuf>,
    path_edit: String,
    error: Option<String>,
    shortcuts: Vec<(String, PathBuf)>,
    roots: Vec<(String, PathBuf)>,
}

impl LocalPicker {
    fn new(mode: LocalPickerMode, start: PathBuf, library: &Path) -> Self {
        let dir = if start.is_dir() {
            start
        } else {
            let home = home_dir();
            if home.is_dir() {
                home
            } else {
                library.to_path_buf()
            }
        };
        Self {
            mode,
            path_edit: dir.to_string_lossy().into_owned(),
            selected: (mode == LocalPickerMode::Folder).then(|| dir.clone()),
            dir,
            error: None,
            shortcuts: local_shortcuts(library),
            roots: system_roots(),
        }
    }

    fn navigate(&mut self, dir: PathBuf) {
        if !dir.is_dir() {
            self.error = Some(crate::trf!(
                "Klasör bulunamadı: {}",
                "Folder not found: {}",
                dir.display()
            ));
            return;
        }
        self.dir = dir;
        self.path_edit = self.dir.to_string_lossy().into_owned();
        self.selected = if self.mode == LocalPickerMode::Folder {
            Some(self.dir.clone())
        } else {
            None
        };
        self.error = None;
    }
}

fn chapter_kind_hint(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("cbz") | Some("zip") => "ZIP/CBZ",
        Some("cbr") | Some("rar") => "RAR/CBR",
        Some("cb7") | Some("7z") => "7Z/CB7",
        Some("cbt") | Some("tar") => "TAR/CBT",
        Some("epub") => "EPUB",
        _ => crate::i18n::t("Resim"),
    }
}

/// Chapter index a batch download starts from: right after the last completed chapter in reading
/// order, or 0 when nothing was finished yet. A chapter counts as finished when its saved page is
/// the last page. If every chapter is already finished, start over from the first chapter.
fn batch_start_from_progress(progress: &[Option<(usize, usize)>]) -> usize {
    let mut next = 0usize;
    for (index, entry) in progress.iter().enumerate() {
        if let Some((page, total)) = entry {
            if *total > 0 && page + 1 >= *total {
                next = index + 1;
            }
        }
    }
    if next >= progress.len() {
        0
    } else {
        next
    }
}

/// Rotates a reading-order candidate list so it begins at the first chapter at/after
/// `start_chapter`; earlier chapters are appended at the end.
fn rotate_batch_plan(mut available: Vec<usize>, start_chapter: usize) -> Vec<usize> {
    if available.is_empty() {
        return available;
    }
    let start_pos = available
        .iter()
        .position(|&index| index >= start_chapter)
        .unwrap_or(0);
    available.rotate_left(start_pos);
    available
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn progress_path() -> Option<PathBuf> {
    Some(crate::app_paths::data_dir()?.join("progress.tsv"))
}

#[derive(Debug, Clone)]
enum PageRef {
    Local(String),
    Remote(String),
}

#[derive(Clone)]
enum OnlineSourceKind {
    Script(ScriptExtension),
    Apk {
        jar: PathBuf,
        pkg: String,
        index: usize,
        base_url: String,
    },
}

#[derive(Clone)]
struct OnlineSource {
    id: String,
    name: String,
    lang: String,
    version: String,
    nsfw: bool,
    description: String,
    kind: OnlineSourceKind,
}

#[derive(Clone)]
struct ChapterUi {
    path: PathBuf,
    name: String,
    pages: Vec<PageRef>,
    error: Option<String>,
    online_url: Option<String>,
    /// Extra JSON from the source ("memo", e.g. mangaPath for Madara) needed by page fetching.
    online_memo: String,
    pages_loaded: bool,
    volume: Option<String>,
    number: Option<String>,
    number_value: f64,
}

struct MangaUi {
    name: String,
    path: PathBuf,
    chapter_count: usize,
    chapters: Option<Vec<ChapterUi>>,
    online_source: Option<String>,
    online_url: Option<String>,
    author: String,
    thumbnail: String,
    description: String,
    source_label: String,
}

struct CurrentPage {
    texture: egui::TextureHandle,
    size: [usize; 2],
    #[cfg(translation)]
    source: std::sync::Arc<egui::ColorImage>,
}

#[cfg(translation)]
#[derive(Clone)]
struct TranslatedPageUi {
    texture: egui::TextureHandle,
    size: [usize; 2],
    source: std::sync::Arc<egui::ColorImage>,
}

/// Maximum number of translated page textures kept in memory.
#[cfg(translation)]
const TRANSLATION_CACHE_LIMIT: usize = 8;
/// Upcoming paged-reader pages translated ahead while the current page is ready.
#[cfg(translation)]
const PAGED_TRANSLATION_PREFETCH: usize = 2;
/// Concurrent chapter-list batch translation jobs (matches the worker pool).
#[cfg(translation)]
const TRANSLATION_BATCH_MAX_IN_FLIGHT: usize = 2;

/// Bounded progress snapshot passed to chapter rows.
#[derive(Clone, Copy, Default)]
struct ChapterTranslationInfo {
    translated: usize,
    total: usize,
    failed: usize,
    active: bool,
}

impl ChapterTranslationInfo {
    fn remaining(self) -> usize {
        self.total.saturating_sub(self.translated)
    }

    fn percent(self) -> u32 {
        if self.total == 0 {
            0
        } else {
            ((self.translated as u64 * 100) / self.total as u64) as u32
        }
    }
}

/// Per-chapter translation progress and batch queue state.
#[cfg(translation)]
struct ChapterTranslationUi {
    pages: Vec<String>,
    translated: HashSet<String>,
    failed: HashMap<String, String>,
    active: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Library,
    Updates,
    History,
    Browse,
    More,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MorePage {
    Root,
    Extensions,
    Downloads,
    Settings,
    About,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LibrarySort {
    Alphabetical,
    Chapters,
    Recent,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BrowseView {
    Popular,
    Latest,
    Search,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SuggestKind {
    Popular,
    Latest,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadingMode {
    Ltr,
    Rtl,
    Webtoon,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DownloadUiState {
    Available,
    Queued,
    Downloading(usize, usize),
    Done,
    Failed,
}

#[derive(Clone)]
struct DownloadJob {
    manga: String,
    chapter: String,
    source: OnlineSource,
    chapter_url: String,
    chapter_memo: String,
    known_pages: Vec<String>,
}

#[derive(Clone)]
struct GlobalSourceDone {
    source_idx: usize,
    result: Result<Vec<SearchResult>, String>,
}

#[derive(Clone)]
enum DeleteConfirm {
    One(String, String),
    All,
    Manga(String),
}

#[derive(Clone)]
enum HistoryDelete {
    One(String, String),
    Series(String, String, bool),
    All,
}

#[derive(Clone)]
enum BackupRequest {
    Create,
    CreateTachibk,
    Restore(PathBuf),
    ImportTachibk(PathBuf),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BackupFormat {
    Mikeyomi,
    Tachibk,
}

#[derive(Clone)]
enum BackupConfirm {
    RestoreMikeyomi(PathBuf),
    ImportTachibk(PathBuf),
}

struct CoverBitmap {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

enum DownloadOutcome {
    Done(Result<PathBuf, String>),
    Canceled,
}

struct CachedCover {
    texture: egui::TextureHandle,
    tint: Option<egui::Color32>,
    last_used: u64,
}

// About 10.5 MiB at 240 x 360 RGBA. Never evict a visible cover, even on large displays.
const COVER_CACHE_LIMIT: usize = 32;

fn trim_covers(covers: &mut HashMap<String, CachedCover>, pass: u64) {
    while covers.len() > COVER_CACHE_LIMIT {
        let oldest = covers
            .iter()
            .filter(|(_, cover)| cover.last_used < pass)
            .min_by_key(|(_, cover)| cover.last_used)
            .map(|(key, _)| key.clone());
        let Some(key) = oldest else { break };
        covers.remove(&key);
    }
}

// A completed request wakes the UI, which can then fill another visible slot.
const COVER_LOAD_LIMIT: usize = 6;

/// Reserve space for every item so scrolling stays stable, but only load and paint
/// visible covers. Requesting the entire list would continually evict and reload
/// textures when the list is larger than the cache.
fn visible_cover_slot(ui: &mut egui::Ui, size: egui::Vec2) -> Option<(egui::Rect, egui::Response)> {
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    ui.is_rect_visible(rect).then_some((rect, response))
}

/// Failed remote cover downloads are retried after this delay (allows transient Cloudflare /
/// worker-start hiccups to recover on the next repaint).
const COVER_RETRY_AFTER_MS: u64 = 20_000;
/// Retry interval for detail-page cover lookups when an extension's result has no thumbnail.
const MISSING_COVER_RETRY_AFTER_MS: u64 = 60_000;
/// Maximum decoded extension icons kept as GPU textures (older ones stay cached on disk).
const EXTENSION_ICON_CACHE_LIMIT: usize = 160;
/// Retry delay for extension icon downloads that failed (e.g. temporary network hiccup).
const EXTENSION_ICON_RETRY_AFTER_MS: u64 = 60_000;
/// Maximum decoded webtoon page textures kept in memory; older pages keep their dimensions and
/// are transparently re-decoded when scrolled back into view.
const WEBTOON_TEXTURE_LIMIT: usize = 6;
const WEBTOON_ZOOM_MIN: f32 = 0.30;
const WEBTOON_ZOOM_MAX: f32 = 1.0;
const WEBTOON_ZOOM_STEP: f32 = 0.05;
const WEBTOON_ZOOM_DEFAULT: f32 = 0.80;
/// Pixels per second scrolled while a bound scroll-up/down key is held down.
const KEY_SCROLL_SPEED: f32 = 950.0;
/// Webtoon pages are prefetched this far ahead/behind the viewport (decoding happens off the UI
/// thread) so the next image is ready before it scrolls into view.
const WEBTOON_PREFETCH_AHEAD: f32 = 2000.0;
const WEBTOON_PREFETCH_BEHIND: f32 = 1200.0;
const WEBTOON_PREFETCH_MAX_PER_FRAME: usize = 3;
/// When jumping to a page whose height is still unknown, load this many missing
/// pages per frame until the target row can be laid out and scrolled to.
const WEBTOON_JUMP_LOAD_BATCH: usize = 8;
/// Webtoon page translation is prefetched only this far around the viewport, so a
/// handful of translated pages stays in cache while scrolling. `AHEAD` covers a
/// tall webtoon page so the next page can translate while the current one is read.
#[cfg(translation)]
const WEBTOON_TRANSLATE_AHEAD: f32 = 3600.0;
#[cfg(translation)]
const WEBTOON_TRANSLATE_BEHIND: f32 = 600.0;
/// Nearest webtoon pages considered for translation at once (must fit the cache).
#[cfg(translation)]
const WEBTOON_TRANSLATE_NEAR_PAGES: usize = 6;
/// Maximum number of queued webtoon translation jobs.
#[cfg(translation)]
const WEBTOON_TRANSLATE_MAX_PENDING: usize = 2;

/// Result of an online chapter-list fetch: optional updated manga metadata (author,
/// description, thumbnail) for APK/KeiSource extensions plus the chapter list.
struct OnlineChapters {
    meta: Option<apk_bridge::MangaMeta>,
    chapters: Vec<script::ScriptChapter>,
}

/// Result of checking one online library entry for new chapters (ascending chapter names).
struct UpdateCheck {
    name: String,
    source_id: String,
    online_url: String,
    result: Result<Vec<String>, String>,
}

struct TrackOAuthSuccess {
    token: String,
    account: String,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
    client_id: String,
    client_secret: String,
}

enum ExtMsg {
    WebViewDone {
        source_id: Option<String>,
        result: Result<(), String>,
    },
    TrackConnected {
        service: crate::tracking::TrackerService,
        result: Result<String, String>,
    },
    TrackOAuthDone {
        service: crate::tracking::TrackerService,
        result: Result<TrackOAuthSuccess, String>,
    },
    TrackSearchDone {
        generation: u64,
        service: crate::tracking::TrackerService,
        result: Result<Vec<crate::tracking::TrackSearchResult>, String>,
    },
    TrackSynced {
        manga: String,
        result: Result<(), String>,
    },
    UpdatesProgress {
        done: usize,
        total: usize,
    },
    UpdatesDone {
        results: Vec<UpdateCheck>,
    },
    StoreFetched {
        url: String,
        result: Result<ExtensionStore, String>,
    },
    ExtensionsFetched {
        index_url: String,
        result: Result<Vec<AvailableExtension>, String>,
    },
    Installed {
        pkg: String,
        result: Result<InstalledExtension, String>,
    },
    Uninstalled {
        pkg: String,
        result: Result<(), String>,
    },
    ApkListed {
        pkg: String,
        result: Result<Vec<ApkSource>, String>,
    },
    SearchDone {
        generation: u64,
        result: Result<Vec<SearchResult>, String>,
    },
    ChaptersDone {
        manga_idx: usize,
        result: Result<OnlineChapters, String>,
    },
    PagesDone {
        manga_idx: usize,
        chapter_idx: usize,
        result: Result<Vec<String>, String>,
    },
    PageFetched {
        manga_idx: usize,
        chapter_idx: usize,
        page: usize,
        result: Result<egui::ColorImage, String>,
    },
    CoverLoaded {
        key: String,
        result: Result<CoverBitmap, String>,
    },
    ExtensionIconLoaded {
        pkg: String,
        result: Result<CoverBitmap, String>,
    },
    /// A missing catalog thumbnail resolved from the manga's detail page.
    ResultCover {
        source_id: String,
        manga_url: String,
        result: Result<String, String>,
    },
    SuggestDone {
        generation: u64,
        source_id: String,
        kind: SuggestKind,
        page: usize,
        result: Result<Vec<SearchResult>, String>,
    },
    GlobalSourceDone {
        generation: u64,
        source_idx: usize,
        result: Result<Vec<SearchResult>, String>,
    },
    DownloadProgress {
        manga: String,
        chapter: String,
        done: usize,
        total: usize,
    },
    DownloadDone {
        manga: String,
        chapter: String,
        result: Result<PathBuf, String>,
        canceled: bool,
    },
}

mod feeds;
mod desktop;
mod storage;
mod privacy;

mod packages;
use packages::*;

struct ReaderApp {
    desktop: desktop::Desktop,
    library: PathBuf,
    /// User-added local manga files/folders (persisted in `local_paths.tsv`).
    local_paths: Vec<PathBuf>,
    /// In-app file/folder picker for adding local manga.
    local_picker: Option<LocalPicker>,
    mangas: Vec<MangaUi>,
    selected_manga: Option<usize>,
    selected_chapter: Option<usize>,
    page: usize,
    page_error: Option<String>,
    current: Option<CurrentPage>,
    current_key: Option<(usize, usize, usize)>,
    fit_width: bool,
    filter: String,
    library_error: Option<String>,
    progress: Progress,
    history_meta: HashMap<String, HistoryManga>,
    remote_chapters: HashMap<String, Vec<RemoteChapter>>,
    history_confirm: Option<HistoryDelete>,
    history_error: Option<String>,
    pending_history_open: Option<(usize, String, usize)>,
    online_library: HashMap<String, LibraryManga>,
    hidden_local: HashSet<String>,
    updates_checking: bool,
    updates_auto_started: bool,
    updates_done: usize,
    updates_total: usize,
    updates_last_checked: Option<u64>,
    updates_errors: Vec<String>,
    library_confirm: Option<usize>,
    tab: Tab,
    more_page: MorePage,
    reader_open: bool,
    #[cfg(translation)]
    zoom: crate::zoom::Zoom,
    library_search_open: bool,
    library_sort: LibrarySort,
    dark_theme: bool,
    cover_textures: HashMap<String, CachedCover>,
    /// Package name -> icon URL advertised by the repository catalog.
    extension_icon_urls: HashMap<String, String>,
    extension_icon_textures: HashMap<String, egui::TextureHandle>,
    extension_icon_order: VecDeque<String>,
    extension_icon_pending: HashSet<String>,
    extension_icon_failed: HashMap<String, u64>,
    cover_pending: HashSet<String>,
    cover_failed: HashMap<String, u64>,
    /// Catalog items without a thumbnail -> resolved detail-page cover URL.
    online_cover_resolved: HashMap<String, String>,
    online_cover_pending: HashSet<String>,
    online_cover_failed: HashMap<String, u64>,
    repos: Vec<ExtensionStore>,
    catalogs: HashMap<String, Vec<AvailableExtension>>,
    repo_errors: HashMap<String, String>,
    repo_loading: HashSet<String>,
    installed: Vec<InstalledExtension>,
    installing: HashSet<String>,
    new_repo_url: String,
    ext_filter: PackageFilter,
    show_nsfw: bool,
    ext_status: Option<(String, bool)>,
    ext_tx: Sender<ExtMsg>,
    ext_rx: Receiver<ExtMsg>,
    script_exts: Vec<ScriptExtension>,
    online_sources: Vec<OnlineSource>,
    apk_sources: HashMap<String, Result<Vec<ApkSource>, String>>,
    /// Mihon/Tachiyomi numeric source id -> Mikeyomi online source id (`apk:pkg:index`).
    apk_source_num_to_online: HashMap<i64, String>,
    apk_listing: HashSet<String>,
    online_source: Option<usize>,
    online_query: String,
    online_searching: bool,
    online_results: Vec<SearchResult>,
    online_error: Option<String>,
    webview_busy: bool,
    webview_message: Option<String>,
    webview_clear: Option<String>,
    online_search_gen: u64,
    browse_lang_open: bool,
    ext_lang_open: bool,
    global_query: String,
    global_active: bool,
    global_searching: bool,
    global_gen: u64,
    global_query_used: String,
    global_lang_used: Vec<String>,
    global_sources: Vec<usize>,
    global_results: Vec<GlobalSourceDone>,
    global_error: Option<String>,
    browse_view: BrowseView,
    suggest_kind: SuggestKind,
    feeds: feeds::Feeds,
    reading_mode: ReadingMode,
    webtoon_textures: HashMap<usize, CurrentPage>,
    webtoon_sizes: HashMap<usize, [usize; 2]>,
    webtoon_pending: HashSet<usize>,
    webtoon_error: Option<String>,
    webtoon_focus: usize,
    webtoon_zoom: f32,
    webtoon_session: u64,
    download_root: PathBuf,
    folder: storage::Folder,
    downloaded: HashMap<(String, String), PathBuf>,
    download_progress: HashMap<(String, String), (usize, usize)>,
    download_errors: HashMap<(String, String), String>,
    download_queue: VecDeque<DownloadJob>,
    /// Currently running chapter downloads -> per-job cancellation flag.
    download_active: HashMap<(String, String), Arc<AtomicBool>>,
    batch_dialog: Option<usize>,
    batch_confirm: Option<(usize, Option<usize>)>,
    download_confirm: Option<DeleteConfirm>,
    online_loading_chapters: Option<usize>,
    loading_pages: Option<(usize, usize)>,
    page_loading: bool,
    page_picker_open: bool,
    page_picker_page: usize,
    page_picker_input: String,
    browse_extensions_open: bool,
    logo_texture: Option<egui::TextureHandle>,
    settings: AppSettings,
    key_capture: Option<(BindAction, usize)>,
    captcha: crate::captcha::CaptchaUi,
    /// Lazy translation worker for downloaded chapters.
    #[cfg(translation)]
    translation: crate::translation::TranslationService,
    #[cfg(translation)]
    translation_enabled: bool,
    #[cfg(translation)]
    translation_next_id: u64,
    #[cfg(translation)]
    translation_pending: HashMap<u64, crate::translation::TranslationKey>,
    #[cfg(translation)]
    translation_pending_keys: HashSet<crate::translation::TranslationKey>,
    /// Job ids that belong to chapter-list batch translation.
    #[cfg(translation)]
    batch_pending: HashSet<u64>,
    /// Cancellation flags for in-flight translation jobs.
    #[cfg(translation)]
    translation_cancel: HashMap<u64, Arc<AtomicBool>>,
    /// Pending "delete saved translations" confirmation: (chapter CBZ path, title).
    #[cfg(translation)]
    translation_delete_confirm: Option<(PathBuf, String)>,
    /// True after the first batch page finished, so the second worker pipeline
    /// is only initialized after initial page latency has been preserved.
    #[cfg(translation)]
    translation_batch_warm: bool,
    #[cfg(translation)]
    translation_cache: HashMap<crate::translation::TranslationKey, TranslatedPageUi>,
    #[cfg(translation)]
    translation_order: VecDeque<crate::translation::TranslationKey>,
    #[cfg(translation)]
    translation_errors: HashMap<crate::translation::TranslationKey, String>,
    #[cfg(translation)]
    translation_shown: Option<crate::translation::TranslationKey>,
    /// Webtoon pages near the viewport whose translations should stay cached.
    #[cfg(translation)]
    webtoon_translation_pages: Vec<usize>,
    /// Per-chapter progress (keyed by chapter CBZ path + source/target language).
    #[cfg(translation)]
    translation_chapters: HashMap<(PathBuf, String, String), ChapterTranslationUi>,
    /// Pending page jump in Webtoon mode (0-based page index).
    webtoon_scroll_to: Option<usize>,
    /// Hide the reader's top and bottom bars for immersive reading.
    reader_bars_hidden: bool,
    tracking: crate::tracking::TrackingStore,
    tracking_service: crate::tracking::TrackerService,
    tracking_token_input: String,
    tracking_client_id_input: String,
    tracking_client_secret_input: String,
    tracking_busy: bool,
    tracking_oauth_pending: bool,
    tracking_search_busy: bool,
    tracking_message: Option<String>,
    tracking_error: Option<String>,
    tracking_dialog_manga: Option<usize>,
    tracking_query: String,
    tracking_results: Vec<crate::tracking::TrackSearchResult>,
    tracking_search_gen: u64,
    backup_dir: String,
    backup_format: BackupFormat,
    backup_file: String,
    backup_message: Option<String>,
    backup_error: Option<String>,
    backup_confirm: Option<BackupConfirm>,
    backup_request: Option<BackupRequest>,
}

impl ReaderApp {
    fn new(cc: &eframe::CreationContext<'_>, library: PathBuf, initial_local: Vec<PathBuf>) -> Self {
        ui_theme::install_fonts(&cc.egui_ctx);
        let settings_loaded = AppSettings::load();
        crate::i18n::set_language(settings_loaded.language);
        let saved_dark = settings_loaded.dark_theme;
        let saved_nsfw = settings_loaded.show_nsfw;
        let saved_fit = settings_loaded.fit_width;
        ui_theme::set_cover_corner_scale(settings_loaded.cover_corners.scale());
        cc.egui_ctx
            .set_zoom_factor(settings_loaded.ui_scale_percent as f32 / 100.0);
        let saved_mode = match settings_loaded.reader_mode {
            settings::ReaderModeSetting::Ltr => ReadingMode::Ltr,
            settings::ReaderModeSetting::Rtl => ReadingMode::Rtl,
            settings::ReaderModeSetting::Webtoon => ReadingMode::Webtoon,
        };
        let saved_sort = match settings_loaded.library_sort {
            settings::LibrarySortSetting::Alphabetical => LibrarySort::Alphabetical,
            settings::LibrarySortSetting::Chapters => LibrarySort::Chapters,
            settings::LibrarySortSetting::Recent => LibrarySort::Recent,
        };
        let palette = desktop::palette(&settings_loaded);
        ui_theme::apply_visuals(&cc.egui_ctx, &palette);

        let mut local_paths = load_local_paths();
        let mut local_paths_changed = false;
        for raw in initial_local {
            if !raw.exists() {
                continue;
            }
            if raw.is_file() && !local::is_supported_local_file(&raw) {
                continue;
            }
            let path = normalize_user_path(&raw);
            if same_user_path(&path, &library)
                || local_paths.iter().any(|existing| same_user_path(existing, &path))
            {
                continue;
            }
            local_paths.push(path);
            local_paths_changed = true;
        }
        if local_paths_changed {
            save_local_paths(&local_paths);
        }

        let (ext_tx, ext_rx) = mpsc::channel();
        let (download_root, folder) = storage::load();
        let repos = extensions::load_repos();
        let installed = extensions::load_installed();
        // Use the cached source lists of installed extensions right away so the source list and
        // language menu work without starting the Java worker; the worker starts lazily only when
        // an online operation actually needs it.
        let source_cache = apk_bridge::load_source_cache();
        let mut apk_sources: HashMap<String, Result<Vec<ApkSource>, String>> = HashMap::new();
        for entry in &installed {
            if let Some((version_code, list)) = source_cache.get(&entry.pkg_name) {
                if *version_code == entry.version_code {
                    apk_sources.insert(entry.pkg_name.clone(), Ok(list.clone()));
                }
            }
        }
        let mut app = Self {
            desktop: desktop::Desktop::default(),
            library,
            local_paths,
            local_picker: None,
            mangas: Vec::new(),
            selected_manga: None,
            selected_chapter: None,
            page: 0,
            page_error: None,
            current: None,
            current_key: None,
            fit_width: saved_fit,
            filter: String::new(),
            library_error: None,
            progress: Progress::load(),
            history_meta: load_history_meta(),
            remote_chapters: load_remote_chapters(),
            history_confirm: None,
            history_error: None,
            pending_history_open: None,
            online_library: load_online_library(),
            hidden_local: load_hidden_local(),
            updates_checking: false,
            updates_auto_started: false,
            updates_done: 0,
            updates_total: 0,
            updates_last_checked: None,
            updates_errors: Vec::new(),
            library_confirm: None,
            tab: Tab::Library,
            more_page: MorePage::Root,
            reader_open: false,
            #[cfg(translation)]
            zoom: Default::default(),
            library_search_open: false,
            library_sort: saved_sort,
            dark_theme: saved_dark,
            cover_textures: HashMap::new(),
            extension_icon_urls: HashMap::new(),
            extension_icon_textures: HashMap::new(),
            extension_icon_order: VecDeque::new(),
            extension_icon_pending: HashSet::new(),
            extension_icon_failed: HashMap::new(),
            cover_pending: HashSet::new(),
            cover_failed: HashMap::new(),
            online_cover_resolved: HashMap::new(),
            online_cover_pending: HashSet::new(),
            online_cover_failed: HashMap::new(),
            repos,
            catalogs: HashMap::new(),
            repo_errors: HashMap::new(),
            repo_loading: HashSet::new(),
            installed,
            installing: HashSet::new(),
            new_repo_url: String::new(),
            ext_filter: PackageFilter::default(),
            show_nsfw: saved_nsfw,
            ext_status: None,
            ext_tx,
            ext_rx,
            script_exts: script::load_script_extensions(),
            online_sources: Vec::new(),
            apk_sources,
            apk_source_num_to_online: HashMap::new(),
            apk_listing: HashSet::new(),
            online_source: None,
            online_query: String::new(),
            online_searching: false,
            online_results: Vec::new(),
            online_error: None,
            webview_busy: false,
            webview_message: None,
            webview_clear: None,
            online_search_gen: 0,
            browse_lang_open: false,
            ext_lang_open: false,
            global_query: String::new(),
            global_active: false,
            global_searching: false,
            global_gen: 0,
            global_query_used: String::new(),
            global_lang_used: Vec::new(),
            global_sources: Vec::new(),
            global_results: Vec::new(),
            global_error: None,
            browse_view: BrowseView::Popular,
            suggest_kind: SuggestKind::Popular,
            feeds: feeds::Feeds::default(),
            reading_mode: saved_mode,
            webtoon_textures: HashMap::new(),
            webtoon_sizes: HashMap::new(),
            webtoon_pending: HashSet::new(),
            webtoon_error: None,
            webtoon_focus: 0,
            webtoon_zoom: WEBTOON_ZOOM_DEFAULT,
            webtoon_session: 0,
            download_root,
            folder,
            downloaded: HashMap::new(),
            download_progress: HashMap::new(),
            download_errors: HashMap::new(),
            download_queue: VecDeque::new(),
            download_active: HashMap::new(),
            batch_dialog: None,
            batch_confirm: None,
            download_confirm: None,
            online_loading_chapters: None,
            loading_pages: None,
            page_loading: false,
            page_picker_open: false,
            page_picker_page: 0,
            page_picker_input: String::new(),
            browse_extensions_open: false,
            logo_texture: None,
            settings: settings_loaded,
            key_capture: None,
            captcha: crate::captcha::start(cc.egui_ctx.clone()),
            #[cfg(translation)]
            translation: crate::translation::TranslationService::new(cc.egui_ctx.clone()),
            #[cfg(translation)]
            translation_enabled: false,
            #[cfg(translation)]
            translation_next_id: 1,
            #[cfg(translation)]
            translation_pending: HashMap::new(),
            #[cfg(translation)]
            translation_pending_keys: HashSet::new(),
            #[cfg(translation)]
            batch_pending: HashSet::new(),
            #[cfg(translation)]
            translation_cancel: HashMap::new(),
            #[cfg(translation)]
            translation_delete_confirm: None,
            #[cfg(translation)]
            translation_batch_warm: false,
            #[cfg(translation)]
            translation_cache: HashMap::new(),
            #[cfg(translation)]
            translation_order: VecDeque::new(),
            #[cfg(translation)]
            translation_errors: HashMap::new(),
            #[cfg(translation)]
            translation_shown: None,
            #[cfg(translation)]
            webtoon_translation_pages: Vec::new(),
            #[cfg(translation)]
            translation_chapters: HashMap::new(),
            webtoon_scroll_to: None,
            reader_bars_hidden: false,
            tracking: crate::tracking::TrackingStore::load(),
            tracking_service: crate::tracking::TrackerService::AniList,
            tracking_token_input: String::new(),
            tracking_client_id_input: String::new(),
            tracking_client_secret_input: String::new(),
            tracking_busy: false,
            tracking_oauth_pending: false,
            tracking_search_busy: false,
            tracking_message: None,
            tracking_error: None,
            tracking_dialog_manga: None,
            tracking_query: String::new(),
            tracking_results: Vec::new(),
            tracking_search_gen: 0,
            backup_dir: default_backup_dir().to_string_lossy().into_owned(),
            backup_format: BackupFormat::Mikeyomi,
            backup_file: String::new(),
            backup_message: None,
            backup_error: None,
            backup_confirm: None,
            backup_request: None,
        };
        app.tracking_token_input = app.tracking.token(app.tracking_service).to_string();
        app.tracking_client_id_input = app
            .tracking
            .client_ids
            .get(app.tracking_service.id())
            .cloned()
            .unwrap_or_default();
        app.tracking_client_secret_input = app
            .tracking
            .client_secrets
            .get(app.tracking_service.id())
            .cloned()
            .unwrap_or_default();
        if let Some(latest) = crate::backup::latest_backup(std::path::Path::new(&app.backup_dir)) {
            app.backup_file = latest.to_string_lossy().into_owned();
        }
        if !app.folder.unavailable { app.rescan_downloads(); }
        app.reload_library();
        app.rebuild_online_sources();
        // Debug/testing hooks (used by offscreen smoke tests and UI screenshots).
        if let Ok(path) = std::env::var("MIKEYOMI_TEST_IMPORT_TACHIBK") {
            match app.import_tachibk_backup(&cc.egui_ctx, std::path::Path::new(&path)) {
                Ok(message) => eprintln!("[tachibk-import] {message}"),
                Err(error) => eprintln!("[tachibk-import] ERROR: {error}"),
            }
        }
        if let Ok(dir) = std::env::var("MIKEYOMI_TEST_BACKUP_DIR") {
            app.backup_dir = dir;
        }
        if std::env::var_os("MIKEYOMI_TEST_EXPORT_TACHIBK").is_some() {
            match app.write_tachibk_backup() {
                Ok(path) => eprintln!("[tachibk-export] {}", path.display()),
                Err(error) => eprintln!("[tachibk-export] ERROR: {error}"),
            }
        }
        if let Ok(page) = std::env::var("MIKEYOMI_TEST_PAGE") {
            match page.as_str() {
                "settings" => {
                    app.tab = Tab::More;
                    app.more_page = MorePage::Settings;
                }
                "settings-tracking" => {
                    app.tab = Tab::More;
                    app.more_page = MorePage::Settings;
                    if app.settings.desktop {
                        app.desktop.preferences = 6;
                    }
                }
                "settings-backup" => {
                    app.tab = Tab::More;
                    app.more_page = MorePage::Settings;
                    if app.settings.desktop {
                        app.desktop.preferences = 7;
                    }
                }
                "tracking-dialog" => {
                    if !app.mangas.is_empty() {
                        app.tab = Tab::Library;
                        app.selected_manga = Some(0);
                        app.open_tracking_dialog(0);
                    }
                }
                "picker-file" => app.open_local_picker(LocalPickerMode::File),
                "picker-folder" => app.open_local_picker(LocalPickerMode::Folder),
                _ => {}
            }
        }
        #[cfg(translation)]
        if let Ok(spec) = std::env::var("MIKEYOMI_TEST_DETAIL_DOWNLOADED") {
            let (manga, chapter) = if let Some((m, c)) = spec.split_once('|') {
                (m.to_string(), c.to_string())
            } else if spec.is_empty() {
                let mut keys: Vec<(String, String)> = app.downloaded.keys().cloned().collect();
                keys.sort();
                keys.into_iter().next().unwrap_or_default()
            } else {
                (spec.clone(), String::new())
            };
            if !manga.is_empty() {
                let chapter = if chapter.is_empty() {
                    app.downloaded
                        .keys()
                        .filter(|(m, _)| m == &manga)
                        .map(|(_, c)| c.clone())
                        .min_by(|a, b| local::natural_cmp(a, b))
                        .unwrap_or_default()
                } else {
                    chapter
                };
                if !chapter.is_empty() {
                    if let Some((manga_idx, chapter_idx)) =
                        app.downloaded_detail_entry(&manga, &chapter)
                    {
                        app.selected_manga = Some(manga_idx);
                        app.selected_chapter = None;
                        app.reader_open = false;
                        app.tab = Tab::Library;
                        if std::env::var_os("MIKEYOMI_TEST_BATCH_TRANSLATE").is_some() {
                            app.toggle_chapter_batch_translation(
                                &cc.egui_ctx,
                                manga_idx,
                                chapter_idx,
                            );
                        }
                    }
                }
            }
        }
        #[cfg(translation)]
        if let Ok(spec) = std::env::var("MIKEYOMI_TEST_OPEN_DOWNLOADED") {
            let (manga, chapter) = if let Some((m, c)) = spec.split_once('|') {
                (m.to_string(), c.to_string())
            } else if spec.is_empty() {
                let mut keys: Vec<(String, String)> = app.downloaded.keys().cloned().collect();
                keys.sort();
                keys.into_iter().next().unwrap_or_default()
            } else {
                (spec.clone(), String::new())
            };
            if !manga.is_empty() {
                let chapter = if chapter.is_empty() {
                    app.downloaded
                        .keys()
                        .filter(|(m, _)| m == &manga)
                        .map(|(_, c)| c.clone())
                        .min_by(|a, b| local::natural_cmp(a, b))
                        .unwrap_or_default()
                } else {
                    chapter
                };
                if !chapter.is_empty() {
                    app.open_downloaded_chapter(&cc.egui_ctx, &manga, &chapter);
                    if std::env::var_os("MIKEYOMI_TEST_TRANSLATE").is_some() {
                        app.toggle_translation(&cc.egui_ctx);
                    }
                    if let Ok(page) = std::env::var("MIKEYOMI_TEST_JUMP_PAGE") {
                        if let Ok(page) = page.parse::<usize>() {
                            if page >= 1 {
                                app.jump_to_page(&cc.egui_ctx, page - 1);
                            }
                        }
                    }
                    if std::env::var_os("MIKEYOMI_TEST_PAGE_PICKER").is_some() {
                        let total = app.chapter().map_or(0, |chapter| chapter.pages.len());
                        if total > 0 {
                            let current = app.reader_current_page_index().min(total - 1);
                            app.page_picker_open = true;
                            app.page_picker_page = current;
                            app.page_picker_input = (current + 1).to_string();
                        }
                    }
                }
            }
        }
        app
    }

    #[cfg(translation)]
    fn reader_page_index(&self) -> usize {
        if self.reading_mode == ReadingMode::Webtoon {
            self.webtoon_focus
        } else {
            self.page
        }
    }

    #[cfg(translation)]
    fn downloaded_page_at_current(&self) -> Option<(PathBuf, String)> {
        let chapter = self.chapter()?;
        if !chapter.path.starts_with(&self.download_root) {
            return None;
        }
        match chapter.pages.get(self.reader_page_index())? {
            PageRef::Local(page_name) => Some((chapter.path.clone(), page_name.clone())),
            PageRef::Remote(_) => None,
        }
    }

    #[cfg(translation)]
    fn translation_key_for_page(&self, chapter_path: &Path, page_name: &str) -> crate::translation::TranslationKey {
        crate::translation::TranslationKey {
            chapter_path: chapter_path.to_path_buf(),
            page_name: page_name.to_string(),
            source: self.settings.translation_source.clone(),
            target: self.settings.translation_target.clone(),
        }
    }

    #[cfg(translation)]
    fn translation_key_for_chapter_page(
        &self,
        chapter_idx: usize,
        page: usize,
    ) -> Option<crate::translation::TranslationKey> {
        let chapter = self.chapter_at(chapter_idx)?;
        if !chapter.path.starts_with(&self.download_root) {
            return None;
        }
        match chapter.pages.get(page)? {
            PageRef::Local(page_name) => Some(self.translation_key_for_page(&chapter.path, page_name)),
            PageRef::Remote(_) => None,
        }
    }

    #[cfg(translation)]
    fn current_translation_key(&self) -> Option<crate::translation::TranslationKey> {
        let (path, page) = self.downloaded_page_at_current()?;
        Some(self.translation_key_for_page(&path, &page))
    }

    #[cfg(translation)]
    fn request_webtoon_page_translation(&mut self, ctx: &egui::Context, page: usize) {
        if !self.translation_enabled || self.reading_mode != ReadingMode::Webtoon {
            return;
        }
        let Some(chapter_idx) = self.selected_chapter else {
            return;
        };
        let Some(key) = self.translation_key_for_chapter_page(chapter_idx, page) else {
            return;
        };
        if self.translation_pending_keys.contains(&key)
            || self.translation_cache.contains_key(&key)
            || self.translation_errors.contains_key(&key)
        {
            return;
        }
        self.request_translation(ctx, key);
    }

    #[cfg(translation)]
    fn evict_translation_cache(&mut self) {
        while self.translation_cache.len() > TRANSLATION_CACHE_LIMIT {
            let victim = if self.reading_mode == ReadingMode::Webtoon {
                let focus = self.webtoon_focus;
                let keep = &self.webtoon_translation_pages;
                let chapter = self.chapter();
                self.translation_cache
                    .keys()
                    .max_by_key(|key| {
                        let page = chapter.and_then(|chapter| {
                            if chapter.path == key.chapter_path {
                                chapter.pages.iter().position(|page_ref| {
                                    matches!(page_ref, PageRef::Local(name) if name == &key.page_name)
                                })
                            } else {
                                None
                            }
                        });
                        match page {
                            // Pages in the current viewport window stay cached; evict
                            // old-chapter pages first, then the farthest current page.
                            Some(page) if keep.contains(&page) => (0u8, page.abs_diff(focus)),
                            Some(page) => (1u8, page.abs_diff(focus)),
                            None => (2u8, 0),
                        }
                    })
                    .cloned()
            } else {
                self.translation_order
                    .iter()
                    .find(|key| {
                        self.translation_shown.as_ref() != Some(*key)
                            && self.translation_cache.contains_key(*key)
                    })
                    .cloned()
                    .or_else(|| {
                        self.translation_cache
                            .keys()
                            .find(|key| self.translation_shown.as_ref() != Some(*key))
                            .cloned()
                    })
            };
            let Some(victim) = victim else {
                break;
            };
            self.translation_cache.remove(&victim);
            self.translation_order.retain(|key| key != &victim);
        }
    }

    #[cfg(translation)]
    fn page_ui_key(&self) -> Option<(usize, usize, usize)> {
        Some((self.selected_manga?, self.selected_chapter?, self.page))
    }

    #[cfg(translation)]
    fn submit_translation_job(
        &mut self,
        ctx: &egui::Context,
        key: crate::translation::TranslationKey,
    ) -> Option<u64> {
        if self.translation_pending_keys.contains(&key) {
            return None;
        }
        let id = self.translation_next_id;
        self.translation_next_id = self.translation_next_id.saturating_add(1);
        self.translation_pending_keys.insert(key.clone());
        self.translation_pending.insert(id, key.clone());
        let Some(cancel) = self.translation.submit(id, key.clone()) else {
            self.translation_pending.remove(&id);
            self.translation_pending_keys.remove(&key);
            return None;
        };
        self.translation_cancel.insert(id, cancel);
        ctx.request_repaint();
        Some(id)
    }

    #[cfg(translation)]
    fn request_translation(&mut self, ctx: &egui::Context, key: crate::translation::TranslationKey) {
        if self.translation_pending_keys.contains(&key) || self.translation_cache.contains_key(&key) {
            return;
        }
        self.translation_errors.remove(&key);
        if self.submit_translation_job(ctx, key.clone()).is_none() {
            self.translation_errors.insert(
                key,
                crate::trf!("Çeviri başlatılamadı.", "Could not start translation.").to_string(),
            );
        }
    }

    #[cfg(translation)]
    fn poll_translations(&mut self, ctx: &egui::Context) {
        while let Some(response) = self.translation.try_recv() {
            self.translation_cancel.remove(&response.id);
            let tracked = self.translation_pending.remove(&response.id).is_some();
            let batch_job = self.batch_pending.remove(&response.id);
            if !tracked {
                // Cancelled jobs must not touch a newer job's state for the same page.
                continue;
            }
            self.translation_pending_keys.remove(&response.key);
            if batch_job {
                self.translation_batch_warm = true;
            }
            let reader_active = self.translation_enabled && self.reader_open;
            match response.result {
                Ok(Some(page)) => {
                    // Successful pages are already persisted by the worker; keep
                    // chapter progress up to date even while the reader is closed.
                    self.note_translation_success(&response.key);
                    if !reader_active {
                        ctx.request_repaint();
                        continue;
                    }
                    if let Ok(save_path) = std::env::var("MIKEYOMI_TEST_TRANSLATE_SAVE") {
                        let _ = page.image.save(&save_path);
                    }
                    let size = [page.image.width() as usize, page.image.height() as usize];
                    let color = egui::ColorImage::from_rgb(size, page.image.as_raw());
                    let source = std::sync::Arc::new(color);
                    let texture = ctx.load_texture(
                        format!("translated-{}-{}-{}", response.id, size[0], size[1]),
                        egui::ImageData::Color(source.clone()),
                        egui::TextureOptions::LINEAR,
                    );
                    self.translation_errors.remove(&response.key);
                    self.translation_cache.insert(
                        response.key.clone(),
                        TranslatedPageUi {
                            texture,
                            size,
                            source,
                        },
                    );
                    self.translation_order.push_back(response.key.clone());
                    self.evict_translation_cache();
                    if self.reading_mode != ReadingMode::Webtoon
                        && self.current_translation_key().as_ref() == Some(&response.key)
                    {
                        if let Some(cached) = self.translation_cache.get(&response.key) {
                            self.current = Some(CurrentPage {
                                texture: cached.texture.clone(),
                                size: cached.size,
                                source: cached.source.clone(),
                            });
                            self.current_key = self.page_ui_key();
                            self.page_loading = false;
                            self.page_error = None;
                            self.translation_shown = Some(response.key);
                        }
                    }
                }
                Ok(None) => {
                    // Cancelled before the page was saved; nothing to update.
                    ctx.request_repaint();
                    continue;
                }
                Err(error) => {
                    self.note_translation_failure(&response.key, &error, batch_job);
                    let affects_reader = !batch_job
                        || self.current_translation_key().as_ref() == Some(&response.key);
                    if reader_active && affects_reader {
                        self.translation_errors.insert(response.key, error);
                    }
                }
            }
            ctx.request_repaint();
        }
    }

    #[cfg(translation)]
    fn disable_reader_translation(&mut self, ctx: &egui::Context) {
        self.translation_enabled = false;
        let was_shown = self.translation_shown.take().is_some();
        if self.reading_mode != ReadingMode::Webtoon && was_shown {
            self.current = None;
            self.current_key = None;
            self.page_loading = false;
            self.load_page(ctx);
        }
        // Webtoon pages already have their original textures (or are re-fetched
        // lazily when scrolled into view), so disabling is instant there.
        ctx.request_repaint();
    }

    #[cfg(translation)]
    fn toggle_translation(&mut self, ctx: &egui::Context) {
        if self.translation_enabled {
            self.disable_reader_translation(ctx);
            return;
        }
        let Some(key) = self.current_translation_key() else {
            return;
        };
        self.translation_enabled = true;
        self.translation_errors.clear();
        if self.reading_mode == ReadingMode::Webtoon {
            self.translation_shown = None;
            self.request_translation(ctx, key);
            ctx.request_repaint();
            return;
        }
        if let Some(cached) = self.translation_cache.get(&key).cloned() {
            self.current = Some(CurrentPage {
                texture: cached.texture,
                size: cached.size,
                source: cached.source,
            });
            self.current_key = self.page_ui_key();
            self.page_loading = false;
            self.page_error = None;
            self.translation_shown = Some(key);
            ctx.request_repaint();
            return;
        }
        // Keep/show the original page while the translation worker runs.
        let ui_key = self.page_ui_key();
        if self.current_key != ui_key || (self.current.is_none() && !self.page_loading) {
            self.current_key = None;
            self.load_page(ctx);
        }
        self.request_translation(ctx, key);
        ctx.request_repaint();
    }

    #[cfg(translation)]
    fn cancel_translation_job(&mut self, id: u64) {
        if let Some(cancel) = self.translation_cancel.remove(&id) {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Some(key) = self.translation_pending.remove(&id) {
            self.translation_pending_keys.remove(&key);
        }
        self.batch_pending.remove(&id);
    }

    #[cfg(translation)]
    fn cancel_chapter_jobs(&mut self, chapter_path: &Path) {
        let ids: Vec<u64> = self
            .translation_pending
            .iter()
            .filter(|(_, key)| key.chapter_path == chapter_path)
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            self.cancel_translation_job(id);
        }
        for ((path, _, _), state) in self.translation_chapters.iter_mut() {
            if path == chapter_path {
                state.active = false;
            }
        }
    }

    #[cfg(translation)]
    fn current_chapter_path(&self) -> Option<PathBuf> {
        let chapter = self.chapter()?;
        (chapter.path.starts_with(&self.download_root) && chapter.path.is_file())
            .then(|| chapter.path.clone())
    }

    #[cfg(translation)]
    fn cancel_reader_translation(&mut self, ctx: &egui::Context) {
        let Some(path) = self.current_chapter_path() else {
            return;
        };
        self.cancel_chapter_jobs(&path);
        if self.translation_enabled {
            self.disable_reader_translation(ctx);
        }
        ctx.request_repaint();
    }

    #[cfg(translation)]
    fn request_translation_delete(&mut self, chapter_path: PathBuf) {
        let manga = self
            .selected_manga
            .and_then(|idx| self.mangas.get(idx))
            .map(|manga| manga.name.clone())
            .unwrap_or_default();
        let chapter = self
            .chapter()
            .map(|chapter| chapter.name.clone())
            .unwrap_or_default();
        let title = match (manga.is_empty(), chapter.is_empty()) {
            (false, false) => format!("{manga} — {chapter}"),
            (false, true) => manga,
            (true, false) => chapter,
            (true, true) => chapter_path
                .file_stem()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
        };
        self.translation_delete_confirm = Some((chapter_path, title));
    }

    #[cfg(translation)]
    fn translation_busy(&self) -> bool {
        !self.translation_pending.is_empty()
            || !self.batch_pending.is_empty()
            || self.translation_chapters.values().any(|state| state.active)
    }

    #[cfg(translation)]
    fn cancel_stale_translation_jobs(&mut self) {
        let source = self.settings.translation_source.clone();
        let target = self.settings.translation_target.clone();
        let stale: Vec<u64> = self
            .translation_pending
            .iter()
            .filter(|(_, key)| key.source != source || key.target != target)
            .map(|(&id, _)| id)
            .collect();
        for id in stale {
            self.cancel_translation_job(id);
        }
        for ((_, state_source, state_target), state) in self.translation_chapters.iter_mut() {
            if state_source != &source || state_target != &target {
                state.active = false;
            }
        }
    }

    #[cfg(translation)]
    fn clear_chapter_translation_state(&mut self, chapter_path: &Path) {
        self.translation_chapters
            .retain(|(path, _, _), _| path != chapter_path);
        self.translation_cache
            .retain(|key, _| key.chapter_path != chapter_path);
        self.translation_order
            .retain(|key| key.chapter_path != chapter_path);
        self.translation_errors
            .retain(|key, _| key.chapter_path != chapter_path);
    }

    /// Drops in-memory progress and disk cache for a chapter whose downloads are removed.
    #[cfg(translation)]
    fn forget_chapter_translations(&mut self, chapter_path: &Path) {
        self.cancel_chapter_jobs(chapter_path);
        let _ = crate::translation::remove_chapter_cache(chapter_path);
        self.clear_chapter_translation_state(chapter_path);
        if self
            .translation_shown
            .as_ref()
            .is_some_and(|key| key.chapter_path == chapter_path)
        {
            self.translation_shown = None;
        }
    }

    #[cfg(translation)]
    fn delete_chapter_translations(&mut self, ctx: &egui::Context, chapter_path: &Path) {
        let reader_showing_chapter = self
            .chapter()
            .is_some_and(|chapter| chapter.path == chapter_path);
        if reader_showing_chapter {
            // Keep `translation_shown` intact until the viewer reloads the original page.
            if self.translation_enabled {
                self.disable_reader_translation(ctx);
            }
            self.translation_shown = None;
            self.webtoon_translation_pages.clear();
        }
        self.forget_chapter_translations(chapter_path);
        if chapter_path.is_file() {
            self.ensure_chapter_translation_status(chapter_path);
        }
        ctx.request_repaint();
    }

    #[cfg(translation)]
    fn reset_translation_for_root_change(&mut self, ctx: &egui::Context) {
        if self.reader_open && self.translation_enabled {
            self.disable_reader_translation(ctx);
        }
        let ids: Vec<u64> = self.translation_pending.keys().copied().collect();
        for id in ids {
            self.cancel_translation_job(id);
        }
        self.translation_cancel.clear();
        self.translation_pending.clear();
        self.translation_pending_keys.clear();
        self.batch_pending.clear();
        self.translation_chapters.clear();
        self.translation_cache.clear();
        self.translation_order.clear();
        self.translation_errors.clear();
        self.translation_delete_confirm = None;
        self.translation_batch_warm = false;
        self.translation_enabled = false;
        self.translation_shown = None;
        self.webtoon_translation_pages.clear();
        ctx.request_repaint();
    }

    #[cfg(translation)]
    fn chapter_translation_key_for_path(&self, chapter_path: &Path) -> (PathBuf, String, String) {
        (
            chapter_path.to_path_buf(),
            self.settings.translation_source.clone(),
            self.settings.translation_target.clone(),
        )
    }

    /// CBZ path of a downloaded chapter, whether it comes from an online source
    /// (the `downloaded` map) or from the offline "İndirilenler" listing.
    #[cfg(translation)]
    fn chapter_archive_path(&self, manga: &MangaUi, chapter: &ChapterUi) -> Option<PathBuf> {
        if chapter.path.starts_with(&self.download_root) && chapter.path.is_file() {
            return Some(chapter.path.clone());
        }
        self.downloaded
            .get(&(manga.name.clone(), chapter.name.clone()))
            .filter(|path| path.starts_with(&self.download_root) && path.is_file())
            .cloned()
    }

    #[cfg(translation)]
    fn chapter_archive_path_by_index(&self, manga_idx: usize, chapter_idx: usize) -> Option<PathBuf> {
        let manga = self.mangas.get(manga_idx)?;
        let chapter = manga.chapters.as_ref()?.get(chapter_idx)?;
        self.chapter_archive_path(manga, chapter)
    }

    #[cfg(translation)]
    fn ensure_chapter_translation_status(&mut self, chapter_path: &Path) {
        let key = self.chapter_translation_key_for_path(chapter_path);
        if self.translation_chapters.contains_key(&key) {
            return;
        }
        let pages = local::list_pages(chapter_path).unwrap_or_default();
        let mut translated = HashSet::new();
        if !pages.is_empty() {
            if let Some(dir) =
                crate::translation::chapter_translation_dir(chapter_path, &key.1, &key.2)
            {
                if let Ok(entries) = std::fs::read_dir(&dir) {
                    let existing: HashSet<String> = entries
                        .filter_map(|entry| entry.ok())
                        .filter(|entry| {
                            entry.file_type().map(|kind| kind.is_file()).unwrap_or(false)
                        })
                        .filter_map(|entry| entry.file_name().into_string().ok())
                        .collect();
                    for page in &pages {
                        if existing.contains(&crate::translation::page_cache_filename(page)) {
                            translated.insert(page.clone());
                        }
                    }
                }
            }
        }
        self.translation_chapters.insert(
            key,
            ChapterTranslationUi {
                pages,
                translated,
                failed: HashMap::new(),
                active: false,
            },
        );
    }

    #[cfg(translation)]
    fn ensure_manga_chapter_translations(&mut self, manga_idx: usize) {
        let paths: Vec<PathBuf> = {
            let Some(manga) = self.mangas.get(manga_idx) else {
                return;
            };
            let Some(chapters) = manga.chapters.as_ref() else {
                return;
            };
            let source = &self.settings.translation_source;
            let target = &self.settings.translation_target;
            let mut seen = HashSet::new();
            let mut missing = Vec::new();
            for chapter in chapters {
                let Some(path) = self.chapter_archive_path(manga, chapter) else {
                    continue;
                };
                if !seen.insert(path.clone()) {
                    continue;
                }
                let key = (path.clone(), source.clone(), target.clone());
                if !self.translation_chapters.contains_key(&key) {
                    missing.push(path);
                }
            }
            missing
        };
        for path in paths {
            self.ensure_chapter_translation_status(&path);
        }
    }

    #[cfg(translation)]
    fn chapter_translation_info(&self, state: &ChapterTranslationUi) -> Option<ChapterTranslationInfo> {
        if state.pages.is_empty() {
            return None;
        }
        Some(ChapterTranslationInfo {
            translated: state.translated.len().min(state.pages.len()),
            total: state.pages.len(),
            failed: state.failed.len(),
            active: state.active,
        })
    }

    #[cfg(translation)]
    fn chapter_translation_info_for(
        &self,
        manga: &MangaUi,
        chapter: &ChapterUi,
    ) -> Option<ChapterTranslationInfo> {
        let path = self.chapter_archive_path(manga, chapter)?;
        let key = self.chapter_translation_key_for_path(&path);
        let state = self.translation_chapters.get(&key)?;
        self.chapter_translation_info(state)
    }

    #[cfg(translation)]
    fn current_chapter_translation_info(&self) -> Option<ChapterTranslationInfo> {
        let chapter = self.chapter()?;
        if !chapter.path.starts_with(&self.download_root) {
            return None;
        }
        let key = self.chapter_translation_key_for_path(&chapter.path);
        let state = self.translation_chapters.get(&key)?;
        self.chapter_translation_info(state)
    }

    #[cfg(translation)]
    fn reader_translation_ui_state(&self) -> ReaderTranslationUiState {
        let available = self.current_translation_key().is_some();
        let info = self.current_chapter_translation_info();
        let chapter_path = self.current_chapter_path();
        let running = chapter_path.as_ref().is_some_and(|path| {
            self.translation_pending
                .values()
                .any(|key| &key.chapter_path == path)
                || self
                    .translation_chapters
                    .iter()
                    .any(|((chapter_path, _, _), state)| chapter_path == path && state.active)
        });
        ReaderTranslationUiState {
            available,
            enabled: self.translation_enabled,
            info,
            running,
            can_delete: info.is_some_and(|info| info.translated > 0),
        }
    }

    #[cfg(translation)]
    fn apply_reader_translation_clicks(
        &mut self,
        ctx: &egui::Context,
        clicks: ReaderTranslationUiClicks,
    ) {
        if clicks.toggle {
            self.toggle_translation(ctx);
        }
        if clicks.cancel {
            self.cancel_reader_translation(ctx);
        }
        if clicks.delete {
            if let Some(path) = self.current_chapter_path() {
                self.request_translation_delete(path);
            }
        }
    }

    #[cfg(translation)]
    fn note_translation_success(&mut self, key: &crate::translation::TranslationKey) {
        let state_key = (
            key.chapter_path.clone(),
            key.source.clone(),
            key.target.clone(),
        );
        let Some(state) = self.translation_chapters.get_mut(&state_key) else {
            return;
        };
        if state.pages.iter().any(|page| page == &key.page_name) {
            state.translated.insert(key.page_name.clone());
            state.failed.remove(&key.page_name);
        }
    }

    #[cfg(translation)]
    fn note_translation_failure(
        &mut self,
        key: &crate::translation::TranslationKey,
        error: &str,
        batch_job: bool,
    ) {
        let state_key = (
            key.chapter_path.clone(),
            key.source.clone(),
            key.target.clone(),
        );
        let Some(state) = self.translation_chapters.get_mut(&state_key) else {
            return;
        };
        if state.pages.iter().any(|page| page == &key.page_name)
            && !state.translated.contains(&key.page_name)
            && (batch_job || state.active)
        {
            state
                .failed
                .insert(key.page_name.clone(), error.to_string());
        }
    }

    #[cfg(translation)]
    fn toggle_chapter_batch_translation(
        &mut self,
        ctx: &egui::Context,
        manga_idx: usize,
        chapter_idx: usize,
    ) {
        let Some(path) = self.chapter_archive_path_by_index(manga_idx, chapter_idx) else {
            return;
        };
        self.ensure_chapter_translation_status(&path);
        let key = self.chapter_translation_key_for_path(&path);
        let cancel_running = {
            let Some(state) = self.translation_chapters.get_mut(&key) else {
                return;
            };
            if state.pages.is_empty() {
                return;
            }
            if state.active {
                state.active = false;
                true
            } else if state.translated.len() < state.pages.len() || !state.failed.is_empty() {
                state.failed.clear();
                state.active = true;
                false
            } else {
                return;
            }
        };
        if cancel_running {
            self.cancel_chapter_jobs(&path);
        } else {
            self.schedule_batch_translation(ctx);
        }
        ctx.request_repaint();
    }

    /// Keeps up to two batch pages in the shared two-worker translation pool.
    /// Interactive reader translations take priority whenever the reader is in translated mode.
    #[cfg(translation)]
    fn schedule_batch_translation(&mut self, ctx: &egui::Context) {
        if self.reader_open && self.translation_enabled {
            return;
        }
        let source = self.settings.translation_source.clone();
        let target = self.settings.translation_target.clone();
        let max_in_flight = if self.translation_batch_warm {
            TRANSLATION_BATCH_MAX_IN_FLIGHT
        } else {
            1
        };
        while self.batch_pending.len() < max_in_flight {
            let next = self.translation_chapters.iter().find_map(
                |((path, state_source, state_target), state)| {
                    if !state.active
                        || state_source != &source
                        || state_target != &target
                        || !path.is_file()
                    {
                        return None;
                    }
                    state.pages.iter().find_map(|page| {
                        if state.translated.contains(page) || state.failed.contains_key(page) {
                            return None;
                        }
                        let key = crate::translation::TranslationKey {
                            chapter_path: path.clone(),
                            page_name: page.clone(),
                            source: source.clone(),
                            target: target.clone(),
                        };
                        (!self.translation_pending_keys.contains(&key)).then_some(key)
                    })
                },
            );
            let Some(key) = next else {
                break;
            };
            let state_key = (
                key.chapter_path.clone(),
                key.source.clone(),
                key.target.clone(),
            );
            let Some(id) = self.submit_translation_job(ctx, key.clone()) else {
                if let Some(state) = self.translation_chapters.get_mut(&state_key) {
                    state.failed.insert(
                        key.page_name.clone(),
                        crate::trf!("Çeviri başlatılamadı.", "Could not start translation.")
                            .to_string(),
                    );
                }
                break;
            };
            self.batch_pending.insert(id);
        }
        // Deactivate chapters that finished or whose source file vanished and
        // have no pages left in flight.
        for ((path, state_source, state_target), state) in
            self.translation_chapters.iter_mut()
        {
            if !state.active || state_source != &source || state_target != &target {
                continue;
            }
            let has_pending = state.pages.iter().any(|page| {
                let key = crate::translation::TranslationKey {
                    chapter_path: path.clone(),
                    page_name: page.clone(),
                    source: source.clone(),
                    target: target.clone(),
                };
                self.translation_pending_keys.contains(&key)
            });
            let has_work = path.is_file()
                && state.pages.iter().any(|page| {
                    !state.translated.contains(page) && !state.failed.contains_key(page)
                });
            if !has_pending && !has_work {
                state.active = false;
            }
        }
    }

    /// Translates the next couple of paged-reader pages ahead of time once the
    /// visible page is ready, so turning pages does not wait for the worker.
    #[cfg(translation)]
    fn prefetch_paged_translations(&mut self, ctx: &egui::Context) {
        if !self.reader_open
            || !self.translation_enabled
            || self.reading_mode == ReadingMode::Webtoon
        {
            return;
        }
        let Some(chapter_idx) = self.selected_chapter else {
            return;
        };
        let total = self.chapter().map_or(0, |chapter| chapter.pages.len());
        let page = self.page;
        if page >= total {
            return;
        }
        let Some(current_key) = self.translation_key_for_chapter_page(chapter_idx, page) else {
            return;
        };
        if self.translation_pending_keys.contains(&current_key)
            || self.translation_errors.contains_key(&current_key)
            || !self.translation_cache.contains_key(&current_key)
        {
            return;
        }
        let queue_limit = PAGED_TRANSLATION_PREFETCH + 1;
        for offset in 1..=PAGED_TRANSLATION_PREFETCH {
            let next = page + offset;
            if next >= total || self.translation_pending.len() >= queue_limit {
                break;
            }
            let Some(key) = self.translation_key_for_chapter_page(chapter_idx, next) else {
                continue;
            };
            if self.translation_pending_keys.contains(&key)
                || self.translation_cache.contains_key(&key)
                || self.translation_errors.contains_key(&key)
            {
                continue;
            }
            self.request_translation(ctx, key);
        }
    }

    fn rebuild_online_sources(&mut self) {
        let selected_id = self.online_source.and_then(|index| {
            self.online_sources
                .get(index)
                .map(|source| source.id.clone())
        });
        let mut list = Vec::new();
        for ext in &self.script_exts {
            list.push(OnlineSource {
                id: format!("script:{}", ext.manifest.id),
                name: ext.manifest.name.clone(),
                lang: ext.manifest.lang.clone(),
                version: ext.manifest.version.clone(),
                nsfw: ext.manifest.nsfw,
                description: ext.manifest.description.clone(),
                kind: OnlineSourceKind::Script(ext.clone()),
            });
        }
        let mut num_map = HashMap::new();
        for entry in &self.installed {
            let jar = extensions::installed_jar_path(entry);
            if !jar.is_file() {
                continue;
            }
            let Some(Ok(sources)) = self.apk_sources.get(&entry.pkg_name) else {
                continue;
            };
            // Every source of every installed extension is listed; multi-language extensions
            // (MangaDex has one source per language) get the language code in the name and the
            // Browse screen offers language chips to pick the wanted language.
            let multi = sources.len() > 1;
            for source in sources {
                let base = if multi {
                    format!("{} ({})", source.name, language_badge(&source.lang))
                } else {
                    source.name.clone()
                };
                let online_id = format!("apk:{}:{}", entry.pkg_name, source.index);
                num_map.insert(source.id, online_id.clone());
                list.push(OnlineSource {
                    id: online_id,
                    name: format!("{base} [APK]"),
                    lang: source.lang.clone(),
                    version: entry.version_name.clone(),
                    nsfw: false,
                    description: crate::trf!("{} {} — Android eklentisi, gömülü JVM köprüsü ile çalışıyor", "{} {} — Android extension, runs via embedded JVM bridge", entry.name, entry.version_name
                    ),
                    kind: OnlineSourceKind::Apk {
                        jar: jar.clone(),
                        pkg: entry.pkg_name.clone(),
                        index: source.index,
                        base_url: source.base_url.clone(),
                    },
                });
            }
        }
        // Order: Turkish, English, multi-language, then the remaining languages alphabetically
        // (scripts come before APK sources within the same language).
        list.sort_by_key(|source| {
            (
                source.id.starts_with("apk:"),
                language_priority(&source.lang),
                source.lang.to_lowercase(),
            )
        });
        self.online_sources = list;
        self.online_source = selected_id.and_then(|id| {
            self.online_sources
                .iter()
                .position(|source| source.id == id)
        });
        self.apk_source_num_to_online = num_map;
        self.resolve_imported_online_sources();
    }

    /// Rewrites imported Mihon/Tachiyomi library entries that referenced a numeric source id
    /// (`tachi:<id>`) once the matching extension source becomes available.
    fn resolve_imported_online_sources(&mut self) {
        if self.apk_source_num_to_online.is_empty() {
            return;
        }
        let mut changed = false;
        for entry in self.online_library.values_mut() {
            let Some(number) = entry
                .source_id
                .strip_prefix("tachi:")
                .and_then(|value| value.parse::<i64>().ok())
            else {
                continue;
            };
            let Some(online_id) = self.apk_source_num_to_online.get(&number).cloned() else {
                continue;
            };
            if let Some(source) = self.online_sources.iter().find(|source| source.id == online_id)
            {
                entry.source_label = source.name.clone();
            }
            entry.source_id = online_id;
            changed = true;
        }
        if changed {
            save_online_library(&self.online_library);
        }
        for manga in &mut self.mangas {
            let Some(number) = manga
                .online_source
                .as_deref()
                .and_then(|value| value.strip_prefix("tachi:"))
                .and_then(|value| value.parse::<i64>().ok())
            else {
                continue;
            };
            let Some(online_id) = self.apk_source_num_to_online.get(&number).cloned() else {
                continue;
            };
            if let Some(source) = self.online_sources.iter().find(|source| source.id == online_id)
            {
                manga.source_label = source.name.clone();
            }
            manga.online_source = Some(online_id);
        }
    }

    fn refresh_apk_sources(&mut self, ctx: &egui::Context) {
        for entry in &self.installed {
            let jar = extensions::installed_jar_path(entry);
            if !jar.is_file()
                || self.apk_sources.contains_key(&entry.pkg_name)
                || self.apk_listing.contains(&entry.pkg_name)
            {
                continue;
            }
            self.apk_listing.insert(entry.pkg_name.clone());
            let pkg = entry.pkg_name.clone();
            let tx = self.ext_tx.clone();
            let ctx = ctx.clone();
            thread::spawn(move || {
                let result = apk_bridge::list_sources(&jar);
                let _ = tx.send(ExtMsg::ApkListed { pkg, result });
                ctx.request_repaint();
            });
        }
    }

    fn poll_extensions(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.ext_rx.try_recv() {
            touch_ui_activity();
            match message {
                ExtMsg::WebViewDone { source_id, result } => {
                    self.webview_busy = false;
                    match result {
                        Err(error) => self.webview_message = Some(error),
                        Ok(()) if source_id.is_none() => {
                            self.webview_message = Some(desktop::tr("Çerezler temizlendi", "Cookies cleared").into());
                        }
                        Ok(()) => {
                            let current = self.online_source.and_then(|i| self.online_sources.get(i));
                            if current.is_some_and(|source| Some(&source.id) == source_id.as_ref()) {
                                // Invalidate both cached feeds and any in-flight list response.
                                for kind in [SuggestKind::Popular, SuggestKind::Latest] {
                                    *self.feeds.list(kind) = Default::default();
                                }
                                self.reload_source(ctx);
                            }
                        }
                    }
                }
                ExtMsg::TrackConnected { service, result } => {
                    self.tracking_busy = false;
                    self.tracking_oauth_pending = false;
                    match result {
                        Ok(account) => {
                            let token = self.tracking_token_input.trim().to_string();
                            self.tracking.tokens.insert(service.id().to_string(), token);
                            self.tracking
                                .accounts
                                .insert(service.id().to_string(), account.clone());
                            // A manually pasted token has no refresh token; drop any stale OAuth
                            // refresh token from a previous account so it cannot be mixed up.
                            self.tracking.refresh_tokens.remove(service.id());
                            self.tracking.expires_at_ms.remove(service.id());
                            self.tracking.save();
                            self.tracking_error = None;
                            self.tracking_message = Some(crate::trf!(
                                "{} hesabına bağlandı: {}",
                                "Connected to {} as {}",
                                service.label(),
                                account
                            ));
                        }
                        Err(error) => {
                            self.tracking_error = Some(error);
                        }
                    }
                }
                ExtMsg::TrackOAuthDone { service, result } => {
                    self.tracking_busy = false;
                    self.tracking_oauth_pending = false;
                    match result {
                        Ok(success) => {
                            self.tracking
                                .tokens
                                .insert(service.id().to_string(), success.token.clone());
                            self.tracking.accounts.insert(
                                service.id().to_string(),
                                success.account.clone(),
                            );
                            if let Some(refresh) = success.refresh_token {
                                self.tracking
                                    .refresh_tokens
                                    .insert(service.id().to_string(), refresh);
                            } else {
                                self.tracking.refresh_tokens.remove(service.id());
                            }
                            if let Some(expires_in) = success.expires_in {
                                self.tracking.expires_at_ms.insert(
                                    service.id().to_string(),
                                    now_ms().saturating_add(expires_in.saturating_mul(1000)),
                                );
                            } else {
                                self.tracking.expires_at_ms.remove(service.id());
                            }
                            if !success.client_id.trim().is_empty() {
                                self.tracking.client_ids.insert(
                                    service.id().to_string(),
                                    success.client_id.trim().to_string(),
                                );
                            }
                            if !success.client_secret.trim().is_empty() {
                                self.tracking.client_secrets.insert(
                                    service.id().to_string(),
                                    success.client_secret.trim().to_string(),
                                );
                            }
                            self.tracking.save();
                            self.tracking_token_input = success.token;
                            self.tracking_error = None;
                            self.tracking_message = Some(crate::trf!(
                                "{} hesabına tarayıcı ile bağlandı: {}",
                                "Connected to {} via browser as {}",
                                service.label(),
                                success.account
                            ));
                        }
                        Err(error) => {
                            self.tracking_error = Some(error);
                        }
                    }
                }
                ExtMsg::TrackSearchDone {
                    generation,
                    service,
                    result,
                } => {
                    if generation == self.tracking_search_gen {
                        self.tracking_search_busy = false;
                        match result {
                            Ok(items) => {
                                self.tracking_results = items;
                                self.tracking_error = None;
                                if self.tracking_results.is_empty() {
                                    self.tracking_error = Some(crate::trf!(
                                        "{} üzerinde sonuç bulunamadı.",
                                        "No results found on {}.",
                                        service.label()
                                    ));
                                }
                            }
                            Err(error) => {
                                self.tracking_results.clear();
                                self.tracking_error = Some(error);
                            }
                        }
                    }
                }
                ExtMsg::TrackSynced { manga, result } => {
                    match result {
                        Ok(()) => {
                            self.tracking_error = None;
                            self.tracking_message = Some(crate::trf!(
                                "\"{manga}\" takip listesiyle eşitlendi.",
                                "\"{manga}\" synced with tracking list."
                            ));
                        }
                        Err(error) => {
                            self.tracking_error = Some(crate::trf!(
                                "\"{manga}\" eşitlenemedi: {error}",
                                "Could not sync \"{manga}\": {error}"
                            ));
                        }
                    }
                }
                ExtMsg::StoreFetched { url, result } => {
                    match result {
                        Ok(store) => {
                            let key = store.index_url.clone();
                            if let Some(existing) = self.repos.iter_mut().find(|repo| {
                                repo.index_url == store.index_url || repo.index_url == url
                            }) {
                                *existing = store.clone();
                            } else {
                                self.repos.push(store.clone());
                            }
                            let _ = extensions::save_repos(&self.repos);
                            self.repo_errors.remove(&url);
                            self.repo_errors.remove(&key);
                            self.new_repo_url.clear();
                            self.desktop.adding_repo=false;
                            self.ext_status =
                                Some((crate::trf!("Depo eklendi: '{}'", "Repository added: '{}'", store.name), false));
                            self.repo_loading.insert(key);
                            spawn_fetch_extensions(ctx, &self.ext_tx, &store);
                        }
                        Err(error) => {
                            self.repo_loading.remove(&url);
                            self.ext_status =
                                Some((crate::trf!("Depo eklenemedi: {error}", "Could not add repository: {error}"), true));
                        }
                    }
                }
                ExtMsg::ExtensionsFetched { index_url, result } => {
                    self.repo_loading.remove(&index_url);
                    match result {
                        Ok(list) => {
                            for extension in &list {
                                if let Some(url) = extension
                                    .icon_url
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|url| !url.is_empty())
                                {
                                    self.extension_icon_urls.insert(
                                        extension.pkg_name.clone(),
                                        apk_bridge::normalize_cover_url(url),
                                    );
                                }
                            }
                            self.catalogs.insert(index_url.clone(), list);
                            self.repo_errors.remove(&index_url);
                        }
                        Err(error) => {
                            self.repo_errors.insert(index_url, error);
                        }
                    }
                }
                ExtMsg::Installed { pkg, result } => {
                    self.installing.remove(&pkg);
                    match result {
                        Ok(entry) => {
                            self.installed.retain(|e| e.pkg_name != entry.pkg_name);
                            self.ext_status = Some((
                                crate::trf!("Kuruldu: {} {} (JVM köprüsüyle çalışmaya hazır)", "Installed: {} {} (ready via JVM bridge)", entry.name, entry.version_name
                                ),
                                false,
                            ));
                            let pkg_name = entry.pkg_name.clone();
                            self.installed.push(entry);
                            self.apk_sources.remove(&pkg_name);
                            self.rebuild_online_sources();
                            self.refresh_apk_sources(ctx);
                        }
                        Err(error) => {
                            self.ext_status = Some((crate::trf!("Kurulum başarısız: {error}", "Installation failed: {error}"), true));
                        }
                    }
                }
                ExtMsg::Uninstalled { pkg, result } => match result {
                    Ok(()) => {
                        self.installed.retain(|e| e.pkg_name != pkg);
                        self.apk_sources.remove(&pkg);
                        self.apk_listing.remove(&pkg);
                        apk_bridge::remove_source_cache_entry(&pkg);
                        self.rebuild_online_sources();
                        self.ext_status = Some((crate::trf!("Kaldırıldı: {pkg}", "Removed: {pkg}"), false));
                    }
                    Err(error) => {
                        self.ext_status = Some((crate::trf!("Kaldırma başarısız: {error}", "Removal failed: {error}"), true));
                    }
                },
                ExtMsg::ApkListed { pkg, result } => {
                    self.apk_listing.remove(&pkg);
                    if let Ok(list) = &result {
                        if let Some(entry) = self.installed.iter().find(|entry| entry.pkg_name == pkg) {
                            apk_bridge::save_source_cache_entry(&pkg, entry.version_code, list);
                        }
                    } else if let Err(error) = &result {
                        eprintln!("[mikeyomi] cannot list sources of {pkg}: {error}");
                    }
                    self.apk_sources.insert(pkg, result);
                    self.rebuild_online_sources();
                }
                ExtMsg::SearchDone { generation, result } => {
                    if generation != self.online_search_gen {
                        continue;
                    }
                    self.online_searching = false;
                    match result {
                        Ok(results) => {
                            self.online_results = results;
                            self.online_error = None;
                        }
                        Err(error) => {
                            self.online_results.clear();
                            self.online_error = Some(error);
                        }
                    }
                }
                ExtMsg::ChaptersDone { manga_idx, result } => {
                    if self.online_loading_chapters == Some(manga_idx) {
                        self.online_loading_chapters = None;
                    }
                    match result {
                        Ok(OnlineChapters { meta, chapters: raw_chapters }) => {
                            if let Some(meta) = meta {
                                let author = if !meta.author.trim().is_empty() {
                                    meta.author.trim().to_string()
                                } else {
                                    meta.artist.trim().to_string()
                                };
                                let description = meta.description.trim().to_string();
                                let thumbnail = meta.thumbnail.trim().to_string();
                                if let Some(manga) = self.mangas.get_mut(manga_idx) {
                                    if !author.is_empty() {
                                        manga.author = author.clone();
                                    }
                                    if !description.is_empty() {
                                        manga.description = description.clone();
                                    }
                                    if !thumbnail.is_empty() {
                                        manga.thumbnail = thumbnail.clone();
                                    }
                                }
                                let snapshot = self.mangas.get(manga_idx).and_then(|manga| {
                                    Some((
                                        manga.name.clone(),
                                        manga.online_source.clone()?,
                                        manga.online_url.clone()?,
                                        manga.author.clone(),
                                        manga.description.clone(),
                                        manga.thumbnail.clone(),
                                        manga.source_label.clone(),
                                    ))
                                });
                                if let Some((name, source_id, online_url, author, description, thumbnail, source_label)) =
                                    snapshot
                                {
                                    let mut save_library = false;
                                    if let Some(entry) = self.online_library.get_mut(&name) {
                                        if entry.source_id == source_id && entry.online_url == online_url {
                                            if !author.is_empty() && entry.author != author {
                                                entry.author = author.clone();
                                                save_library = true;
                                            }
                                            if !description.is_empty() && entry.description != description {
                                                entry.description = description.clone();
                                                save_library = true;
                                            }
                                            if !thumbnail.is_empty() && entry.thumbnail != thumbnail {
                                                entry.thumbnail = thumbnail.clone();
                                                save_library = true;
                                            }
                                            if entry.source_label != source_label {
                                                entry.source_label = source_label.clone();
                                                save_library = true;
                                            }
                                        }
                                    }
                                    if save_library {
                                        save_online_library(&self.online_library);
                                    }
                                    let mut save_history = false;
                                    if let Some(entry) = self.history_meta.get_mut(&name) {
                                        if entry.source_id == source_id && entry.online_url == online_url {
                                            if !author.is_empty() && entry.author != author {
                                                entry.author = author;
                                                save_history = true;
                                            }
                                            if !description.is_empty() && entry.description != description {
                                                entry.description = description;
                                                save_history = true;
                                            }
                                            if !thumbnail.is_empty() && entry.thumbnail != thumbnail {
                                                entry.thumbnail = thumbnail;
                                                save_history = true;
                                            }
                                            if entry.source_label != source_label {
                                                entry.source_label = source_label;
                                                save_history = true;
                                            }
                                        }
                                    }
                                    if save_history {
                                        save_history_meta(&self.history_meta);
                                    }
                                }
                            }
                            let title = self
                                .mangas
                                .get(manga_idx)
                                .map(|manga| manga.name.clone())
                                .unwrap_or_default();
                            let inputs: Vec<ChapterInput> = raw_chapters
                                .iter()
                                .map(|chapter| ChapterInput {
                                    name: chapter.name.clone(),
                                    number: chapter.number.clone(),
                                    volume: chapter.volume.clone(),
                                })
                                .collect();
                            let numbering = parse_chapter_numbers(&title, &inputs);
                            let mut chapters: Vec<ChapterUi> = raw_chapters
                                .into_iter()
                                .zip(numbering)
                                .map(|(chapter, numbers)| ChapterUi {
                                    path: PathBuf::new(),
                                    name: chapter.name,
                                    pages: Vec::new(),
                                    error: None,
                                    online_url: Some(chapter.url),
                                    online_memo: chapter.memo,
                                    pages_loaded: false,
                                    number_value: numbers
                                        .chapter
                                        .as_deref()
                                        .map_or(-1.0, to_double),
                                    volume: numbers.volume,
                                    number: numbers.chapter,
                                })
                                .collect();
                            chapters.sort_by(|a, b| {
                                match (a.number.is_some(), b.number.is_some()) {
                                    (true, true) => a
                                        .number_value
                                        .partial_cmp(&b.number_value)
                                        .unwrap_or(std::cmp::Ordering::Equal),
                                    (true, false) => std::cmp::Ordering::Less,
                                    (false, true) => std::cmp::Ordering::Greater,
                                    (false, false) => std::cmp::Ordering::Equal,
                                }
                            });
                            let total = chapters.len();
                            let latest_seen = chapters
                                .last()
                                .map(|chapter| chapter.name.clone())
                                .unwrap_or_default();
                            let cache_entries: Vec<RemoteChapter> = chapters
                                .iter()
                                .filter_map(|chapter| {
                                    Some(RemoteChapter {
                                        url: chapter.online_url.clone()?,
                                        name: chapter.name.clone(),
                                        volume: chapter.volume.clone(),
                                        number: chapter.number.clone(),
                                        number_value: chapter.number_value,
                                    })
                                })
                                .collect();
                            if !cache_entries.is_empty() {
                                self.remote_chapters.insert(title.clone(), cache_entries);
                                save_remote_chapters(&self.remote_chapters);
                            }
                            if let Some(manga) = self.mangas.get_mut(manga_idx) {
                                manga.chapter_count = total;
                                manga.chapters = Some(chapters);
                            }
                            let library_key = self.mangas.get(manga_idx).and_then(|manga| {
                                if manga.online_source.is_some() {
                                    Some((manga.name.clone(), manga.online_url.clone()))
                                } else {
                                    None
                                }
                            });
                            if let Some((library_name, library_url)) = library_key {
                                if let Some(entry) = self.online_library.get_mut(&library_name) {
                                    if Some(entry.online_url.as_str()) == library_url.as_deref() {
                                        let mut changed = false;
                                        if entry.chapter_count != total {
                                            entry.chapter_count = total;
                                            changed = true;
                                        }
                                        if entry.latest_chapter_seen != latest_seen {
                                            entry.latest_chapter_seen = latest_seen;
                                            changed = true;
                                        }
                                        if !entry.new_chapters.is_empty() {
                                            entry.new_chapters.clear();
                                            changed = true;
                                        }
                                        if changed {
                                            save_online_library(&self.online_library);
                                        }
                                    }
                                }
                            }
                            if let Some((pending_idx, chapter_name, saved_page)) =
                                self.pending_history_open.clone()
                            {
                                if pending_idx == manga_idx {
                                    self.pending_history_open = None;
                                    if self.selected_manga == Some(manga_idx) {
                                        let chapter_idx = self.mangas[manga_idx]
                                            .chapters
                                            .as_ref()
                                            .and_then(|list| {
                                                list.iter().position(|c| c.name == chapter_name)
                                            });
                                        if let Some(chapter_idx) = chapter_idx {
                                            self.open_chapter(ctx, chapter_idx, saved_page);
                                        } else {
                                            self.page_error = Some(crate::trf!("Bölüm bulunamadı: {chapter_name}", "Chapter not found: {chapter_name}"));
                                        }
                                    }
                                }
                            }
                        }
                        Err(error) => {
                            if let Some(manga) = self.mangas.get_mut(manga_idx) {
                                manga.chapter_count = 0;
                                manga.chapters = Some(Vec::new());
                            }
                            if self
                                .pending_history_open
                                .as_ref()
                                .is_some_and(|(idx, _, _)| *idx == manga_idx)
                            {
                                self.pending_history_open = None;
                            }
                            if self.selected_manga == Some(manga_idx) {
                                self.page_error = Some(error);
                            }
                        }
                    }
                }
                ExtMsg::PagesDone {
                    manga_idx,
                    chapter_idx,
                    result,
                } => {
                    if self.loading_pages == Some((manga_idx, chapter_idx)) {
                        self.loading_pages = None;
                    }
                    let is_selected = self.selected_manga == Some(manga_idx)
                        && self.selected_chapter == Some(chapter_idx);
                    match result {
                        Ok(urls) => {
                            let mut total = 0;
                            let mut chapter_name = String::new();
                            if let Some(chapter) = self
                                .mangas
                                .get_mut(manga_idx)
                                .and_then(|manga| manga.chapters.as_mut())
                                .and_then(|chapters| chapters.get_mut(chapter_idx))
                            {
                                chapter.pages = urls.into_iter().map(PageRef::Remote).collect();
                                chapter.pages_loaded = true;
                                chapter.error = None;
                                total = chapter.pages.len();
                                chapter_name = chapter.name.clone();
                            }
                            if is_selected {
                                if total == 0 {
                                    self.current = None;
                                    self.current_key = None;
                                    self.page_error =
                                        Some(crate::i18n::t("Bu bölümde okunabilir sayfa yok.").to_string());
                                } else {
                                    self.page = self.page.min(total - 1);
                                    if self.reading_mode == ReadingMode::Webtoon {
                                        self.current = None;
                                        self.current_key = None;
                                        self.webtoon_textures.clear();
                                        self.webtoon_sizes.clear();
                                        self.webtoon_pending.clear();
                                        self.webtoon_error = None;
                                        self.webtoon_focus = 0;
                                        self.webtoon_session += 1;
                                        self.webtoon_request_page(ctx, 0);
                                    } else {
                                        self.load_page(ctx);
                                    }
                                }
                            }
                        }
                        Err(error) => {
                            if let Some(chapter) = self
                                .mangas
                                .get_mut(manga_idx)
                                .and_then(|manga| manga.chapters.as_mut())
                                .and_then(|chapters| chapters.get_mut(chapter_idx))
                            {
                                chapter.pages_loaded = true;
                                chapter.error = Some(error.clone());
                            }
                            if is_selected {
                                self.current = None;
                                self.current_key = None;
                                self.page_error = Some(error);
                            }
                        }
                    }
                }
                ExtMsg::PageFetched {
                    manga_idx,
                    chapter_idx,
                    page,
                    result,
                } => {
                    let key = (manga_idx, chapter_idx, page);
                    let selected = self.selected_manga == Some(manga_idx)
                        && self.selected_chapter == Some(chapter_idx);
                    if selected && self.reader_open && self.reading_mode == ReadingMode::Webtoon {
                        self.webtoon_pending.remove(&page);
                        match result {
                            Ok(bitmap) => {
                                let page_image = page_texture_from_bitmap(ctx, key, bitmap);
                                self.webtoon_store_texture(page, page_image);
                                self.webtoon_error = None;
                            }
                            Err(error) => {
                                self.webtoon_error = Some(error);
                            }
                        }
                    } else if self.current_key == Some(key) && selected && self.page == page {
                        self.set_page_image(ctx, key, result);
                    }
                }
                ExtMsg::UpdatesProgress { done, total } => {
                    self.updates_done = done;
                    self.updates_total = total;
                }
                ExtMsg::UpdatesDone { results } => {
                    self.updates_checking = false;
                    self.updates_done = self.updates_total;
                    self.updates_last_checked = Some(now_ms());
                    self.updates_errors.clear();
                    let mut changed = false;
                    for check in results {
                        match check.result {
                            Ok(chapters) => {
                                if let Some(entry) = self.online_library.get_mut(&check.name) {
                                    if entry.source_id == check.source_id
                                        && entry.online_url == check.online_url
                                    {
                                        apply_update_listing(entry, &chapters);
                                        changed = true;
                                    }
                                }
                            }
                            Err(error) => {
                                self.updates_errors.push(crate::trf!("{}: {error}", "{}: {error}", check.name));
                            }
                        }
                    }
                    if changed {
                        // Keep the Library in sync even after update notices are dismissed.
                        for manga in &mut self.mangas {
                            if let Some(entry) = self.online_library.get(&manga.name) {
                                if manga.online_source.as_deref() == Some(&entry.source_id)
                                    && manga.online_url.as_deref() == Some(&entry.online_url)
                                {
                                    manga.chapter_count = entry.chapter_count;
                                }
                            }
                        }
                        save_online_library(&self.online_library);
                    }
                    ctx.request_repaint();
                }
                ExtMsg::CoverLoaded { key, result } => {
                    touch_ui_activity();
                    self.cover_pending.remove(&key);
                    match result {
                        Ok(bitmap) => {
                            let size = [bitmap.width, bitmap.height];
                            let color =
                                egui::ColorImage::from_rgba_unmultiplied(size, &bitmap.rgba);
                            let texture = ctx.load_texture(
                                format!("cover-{key}"),
                                color,
                                egui::TextureOptions::LINEAR,
                            );
                            self.cover_failed.remove(&key);
                            self.cover_textures.insert(key, CachedCover {
                                texture,
                                tint: dominant_cover_tint(bitmap.width, bitmap.height, &bitmap.rgba),
                                last_used: ctx.cumulative_pass_nr(),
                            });
                        }
                        Err(_) => {
                            self.cover_failed.insert(key, now_ms());
                        }
                    }
                }
                ExtMsg::ExtensionIconLoaded { pkg, result } => {
                    touch_ui_activity();
                    self.extension_icon_pending.remove(&pkg);
                    match result {
                        Ok(bitmap) => {
                            let color = egui::ColorImage::from_rgba_unmultiplied(
                                [bitmap.width, bitmap.height],
                                &bitmap.rgba,
                            );
                            let texture = ctx.load_texture(
                                format!("ext-icon-{pkg}"),
                                color,
                                egui::TextureOptions::LINEAR,
                            );
                            self.extension_icon_failed.remove(&pkg);
                            self.extension_icon_textures.insert(pkg.clone(), texture);
                            self.extension_icon_order.push_back(pkg);
                            while self.extension_icon_textures.len() > EXTENSION_ICON_CACHE_LIMIT {
                                let Some(oldest) = self.extension_icon_order.pop_front() else {
                                    break;
                                };
                                if self.extension_icon_pending.contains(&oldest) {
                                    continue;
                                }
                                self.extension_icon_textures.remove(&oldest);
                            }
                        }
                        Err(_) => {
                            self.extension_icon_failed.insert(pkg, now_ms());
                        }
                    }
                }
                ExtMsg::ResultCover {
                    source_id,
                    manga_url,
                    result,
                } => {
                    let key = cover_lookup_key(&source_id, &manga_url);
                    self.online_cover_pending.remove(&key);
                    match result {
                        Ok(url) if !url.trim().is_empty() => {
                            let url = apk_bridge::normalize_cover_url(&url);
                            self.online_cover_failed.remove(&key);
                            self.online_cover_resolved.insert(key, url.clone());
                            for item in &mut self.online_results {
                                if item.url == manga_url && item.thumbnail.trim().is_empty() {
                                    item.thumbnail = url.clone();
                                }
                            }
                            for item in &mut self.feeds.list(self.suggest_kind).items {
                                if item.url == manga_url && item.thumbnail.trim().is_empty() {
                                    item.thumbnail = url.clone();
                                }
                            }
                            for done in &mut self.global_results {
                                if let Ok(items) = &mut done.result {
                                    for item in items {
                                        if item.url == manga_url && item.thumbnail.trim().is_empty() {
                                            item.thumbnail = url.clone();
                                        }
                                    }
                                }
                            }
                            for manga in &mut self.mangas {
                                if manga.online_source.as_deref() == Some(source_id.as_str())
                                    && manga.online_url.as_deref() == Some(manga_url.as_str())
                                    && manga.thumbnail.trim().is_empty()
                                {
                                    manga.thumbnail = url.clone();
                                }
                            }
                            let mut save_library = false;
                            for entry in self.online_library.values_mut() {
                                if entry.source_id == source_id
                                    && entry.online_url == manga_url
                                    && entry.thumbnail.trim().is_empty()
                                {
                                    entry.thumbnail = url.clone();
                                    save_library = true;
                                }
                            }
                            if save_library {
                                save_online_library(&self.online_library);
                            }
                            let mut save_history = false;
                            for entry in self.history_meta.values_mut() {
                                if entry.source_id == source_id
                                    && entry.online_url == manga_url
                                    && entry.thumbnail.trim().is_empty()
                                {
                                    entry.thumbnail = url.clone();
                                    save_history = true;
                                }
                            }
                            if save_history {
                                save_history_meta(&self.history_meta);
                            }
                        }
                        _ => {
                            self.online_cover_failed.insert(key, now_ms());
                        }
                    }
                }
                ExtMsg::SuggestDone {
                    generation,
                    source_id,
                    kind,
                    page,
                    result,
                } => {
                    let script = source_id.starts_with("script:");
                    self.feeds.complete(kind, generation, page, script, result, std::time::Instant::now());
                }
                ExtMsg::GlobalSourceDone {
                    generation,
                    source_idx,
                    result,
                } => {
                    if generation != self.global_gen {
                        continue;
                    }
                    if !self.global_sources.contains(&source_idx)
                        || self
                            .global_results
                            .iter()
                            .any(|done| done.source_idx == source_idx)
                    {
                        continue;
                    }
                    self.global_results.push(GlobalSourceDone {
                        source_idx,
                        result,
                    });
                    if self.global_results.len() >= self.global_sources.len() {
                        self.global_searching = false;
                    }
                }
                ExtMsg::DownloadProgress {
                    manga,
                    chapter,
                    done,
                    total,
                } => {
                    self.download_progress.insert((manga, chapter), (done, total));
                }
                ExtMsg::DownloadDone {
                    manga,
                    chapter,
                    result,
                    canceled,
                } => {
                    let key = (manga, chapter);
                    self.download_active.remove(&key);
                    self.download_progress.remove(&key);
                    if canceled {
                        // A cancellation can race with the final CBZ write; drop any late file.
                        if let Ok(path) = result {
                            if !path.as_os_str().is_empty() {
                                let _ = downloads::remove_download(&path);
                            }
                        }
                        continue;
                    }
                    match result {
                        Ok(path) => {
                            self.downloaded.insert(key.clone(), path);
                            self.download_errors.remove(&key);
                        }
                        Err(error) => {
                            self.download_errors.insert(key, error);
                        }
                    }
                }
            }
        }
    }

    fn add_repo(&mut self, ctx: &egui::Context, raw_url: &str) {
        let url = extensions::normalize_repo_url(raw_url);
        if url.is_empty() {
            self.ext_status = Some((crate::i18n::t("Önce bir depo URL'si girin").to_string(), true));
            return;
        }
        if self.repo_loading.contains(&url) {
            return;
        }
        self.repo_loading.insert(url.clone());
        self.ext_status = Some((crate::trf!("Depo alınıyor: {url} ...", "Fetching repository: {url} ..."), false));
        let tx = self.ext_tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = extensions::fetch_store(&url);
            let _ = tx.send(ExtMsg::StoreFetched { url, result });
            ctx.request_repaint();
        });
    }

    fn refresh_repos(&mut self, ctx: &egui::Context) {
        for repo in &self.repos {
            if self.repo_loading.insert(repo.index_url.clone()) {
                spawn_fetch_extensions(ctx, &self.ext_tx, repo);
            }
        }
    }

    fn install_extension(&mut self, ctx: &egui::Context, extension: &AvailableExtension) {
        if !self.installing.insert(extension.pkg_name.clone()) {
            return;
        }
        self.ext_status = Some((
            crate::trf!("İndiriliyor: {} {} ...", "Downloading: {} {} ...", extension.name, extension.version_name
            ),
            false,
        ));
        let tx = self.ext_tx.clone();
        let ctx = ctx.clone();
        let extension = extension.clone();
        thread::spawn(move || {
            let pkg = extension.pkg_name.clone();
            let result = extensions::install_extension(&extension);
            let _ = tx.send(ExtMsg::Installed { pkg, result });
            ctx.request_repaint();
        });
    }

    fn uninstall_extension(&mut self, ctx: &egui::Context, pkg: &str) {
        let tx = self.ext_tx.clone();
        let ctx = ctx.clone();
        let pkg = pkg.to_string();
        thread::spawn(move || {
            let result = extensions::uninstall_extension(&pkg);
            let _ = tx.send(ExtMsg::Uninstalled {
                pkg: pkg.clone(),
                result,
            });
            ctx.request_repaint();
        });
    }

    fn reload_library(&mut self) {
        self.mangas.clear();
        match local::scan_library_with_paths(&self.library, &self.local_paths) {
            Ok(mangas) => {
                self.library_error = None;
                for manga in mangas {
                    if self.hidden_local.contains(&manga.name) {
                        continue;
                    }
                    let chapter_count = local::list_chapters(&manga.path)
                        .map(|c| c.len())
                        .unwrap_or(0);
                    self.mangas.push(MangaUi {
                        name: manga.name,
                        path: manga.path,
                        chapter_count,
                        chapters: None,
                        online_source: None,
                        online_url: None,
                        author: String::new(),
                        thumbnail: String::new(),
                        description: String::new(),
                        source_label: "Yerel kaynak".to_string(),
                    });
                }
            }
            Err(e) => self.library_error = Some(format!("Cannot read library: {e}")),
        }
        let mut online: Vec<(String, LibraryManga)> = self
            .online_library
            .iter()
            .map(|(name, entry)| (name.clone(), entry.clone()))
            .collect();
        online.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        for (name, entry) in online {
            self.mangas.push(MangaUi {
                name,
                path: PathBuf::new(),
                chapter_count: entry.chapter_count,
                chapters: None,
                online_source: Some(entry.source_id),
                online_url: Some(entry.online_url),
                author: entry.author,
                thumbnail: entry.thumbnail,
                description: entry.description,
                source_label: entry.source_label,
            });
        }
    }

    fn open_local_picker(&mut self, mode: LocalPickerMode) {
        let start = match mode {
            LocalPickerMode::File => self
                .local_paths
                .iter()
                .rev()
                .find(|path| path.is_file())
                .and_then(|path| path.parent().map(Path::to_path_buf))
                .unwrap_or_else(|| self.library.clone()),
            LocalPickerMode::Folder => home_dir(),
        };
        self.local_picker = Some(LocalPicker::new(mode, start, &self.library));
    }

    /// Adds local files/folders to the persisted local sources and refreshes the library.
    fn add_local_paths(
        &mut self,
        ctx: &egui::Context,
        paths: Vec<PathBuf>,
    ) -> Result<usize, String> {
        let mut added = 0usize;
        let mut errors: Vec<String> = Vec::new();
        let mut hidden_changed = false;
        for raw in paths {
            if !raw.exists() {
                errors.push(crate::trf!(
                    "Yol bulunamadı: {}",
                    "Path not found: {}",
                    raw.display()
                ));
                continue;
            }
            let path = normalize_user_path(&raw);
            let valid =
                path.is_dir() || (path.is_file() && local::is_supported_local_file(&path));
            if !valid {
                errors.push(crate::trf!(
                    "Desteklenmeyen dosya türü: {}",
                    "Unsupported file type: {}",
                    raw.display()
                ));
                continue;
            }
            if same_user_path(&path, &self.library) {
                errors.push(crate::i18n::t("Bu klasör zaten kitaplık klasörü.").to_string());
                continue;
            }
            if !self
                .local_paths
                .iter()
                .any(|existing| same_user_path(existing, &path))
            {
                self.local_paths.push(path.clone());
                added += 1;
            }
            // Re-adding a previously hidden source makes it visible again.
            let hidden_before = self.hidden_local.len();
            for name in local::local_path_manga_names(&path) {
                self.hidden_local.remove(&name);
                let prefix = format!("{name} (");
                let suffixed: Vec<String> = self
                    .hidden_local
                    .iter()
                    .filter(|hidden| hidden.starts_with(&prefix) && hidden.ends_with(')'))
                    .cloned()
                    .collect();
                for hidden in suffixed {
                    self.hidden_local.remove(&hidden);
                }
            }
            if self.hidden_local.len() != hidden_before {
                hidden_changed = true;
            }
        }
        if added > 0 {
            save_local_paths(&self.local_paths);
        }
        if hidden_changed {
            save_hidden_local(&self.hidden_local);
        }
        if added > 0 || hidden_changed {
            self.reload_library();
            ctx.request_repaint();
        }
        if added == 0 && !errors.is_empty() {
            return Err(errors.join("\n"));
        }
        Ok(added)
    }

    fn remove_local_source(&mut self, index: usize) {
        if index < self.local_paths.len() {
            self.local_paths.remove(index);
            save_local_paths(&self.local_paths);
            self.reload_library();
        }
    }

    fn local_picker_ui(&mut self, ctx: &egui::Context) {
        let Some(mut picker) = self.local_picker.take() else {
            return;
        };
        let pal = self.pal();
        let mut close = false;
        let mut navigate: Option<PathBuf> = None;
        let mut select: Option<Option<PathBuf>> = None;
        let mut add_path: Option<PathBuf> = None;
        let mut new_mode: Option<LocalPickerMode> = None;
        let mut go_requested = false;

        let mut dirs: Vec<(String, PathBuf)> = Vec::new();
        let mut files: Vec<(String, PathBuf)> = Vec::new();
        let mut read_error: Option<String> = None;
        match fs::read_dir(&picker.dir) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') || name.starts_with('$') {
                        continue;
                    }
                    let path = entry.path();
                    if path.is_dir() {
                        dirs.push((name, path));
                    } else if path.is_file() && local::is_supported_local_file(&path) {
                        files.push((name, path));
                    }
                }
            }
            Err(error) => read_error = Some(error.to_string()),
        }
        dirs.sort_by(|a, b| local::natural_cmp(&a.0, &b.0));
        files.sort_by(|a, b| local::natural_cmp(&a.0, &b.0));

        egui::Area::new(egui::Id::new("local_picker_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(ctx.screen_rect().min)
            .show(ctx, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(ctx.screen_rect().size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(165));
                if response.clicked() {
                    close = true;
                }
            });
        let card_w = 660.0_f32.min(ctx.screen_rect().width() - 28.0);
        let max_h = (ctx.screen_rect().height() - 36.0).max(380.0);
        let list_h = (max_h - 450.0).clamp(100.0, 250.0);
        egui::Area::new(egui::Id::new("local_picker_card"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(pal.surface_high)
                    .rounding(egui::Rounding::same(24.0))
                    .stroke(egui::Stroke::new(1.0, pal.outline_variant))
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 8.0),
                        blur: 28.0,
                        spread: 0.0,
                        color: egui::Color32::from_black_alpha(150),
                    })
                    .inner_margin(egui::Margin::same(20.0))
                    .show(ui, |ui| {
                        ui.set_width(card_w - 40.0);
                        egui::ScrollArea::vertical()
                            .id_salt("local_picker_scroll")
                            .max_height(max_h - 36.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                        ui.set_width(card_w - 58.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(crate::i18n::t("Yerel manga ekle"))
                                    .font(ui_theme::font_bold(19.0))
                                    .color(pal.on_surface),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui_theme::icon_button(
                                        ui,
                                        &pal,
                                        Icon::Close,
                                        crate::i18n::t("Kapat"),
                                    )
                                    .clicked()
                                    {
                                        close = true;
                                    }
                                },
                            );
                        });
                        ui.add_space(2.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(crate::i18n::t(
                                    "Desteklenen biçimler: CBZ, CBR, CB7, CBT, ZIP, RAR, 7Z, TAR, EPUB ve resim dosyaları.",
                                ))
                                .font(ui_theme::font_regular(12.0))
                                .color(pal.on_surface_variant),
                            )
                            .wrap(),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui_theme::chip(
                                ui,
                                &pal,
                                crate::i18n::t("Dosya"),
                                picker.mode == LocalPickerMode::File,
                            )
                            .clicked()
                            {
                                new_mode = Some(LocalPickerMode::File);
                            }
                            ui.add_space(2.0);
                            if ui_theme::chip(
                                ui,
                                &pal,
                                crate::i18n::t("Klasör"),
                                picker.mode == LocalPickerMode::Folder,
                            )
                            .clicked()
                            {
                                new_mode = Some(LocalPickerMode::Folder);
                            }
                            ui.add_space(8.0);
                            let hint = if picker.mode == LocalPickerMode::File {
                                crate::i18n::t("Bir CBZ/CBR/CB7/CBT/EPUB veya resim dosyası seçin.")
                            } else {
                                crate::i18n::t("Bir manga klasörü ya da manga klasörlerini içeren bir üst klasör seçin.")
                            };
                            ui.label(
                                egui::RichText::new(hint)
                                    .font(ui_theme::font_regular(11.5))
                                    .color(pal.on_surface_variant),
                            );
                        });
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            for (label, path) in picker.shortcuts.iter().chain(picker.roots.iter())
                            {
                                if ui_theme::m3_button(
                                    ui,
                                    &pal,
                                    ButtonKind::Tonal,
                                    label,
                                    None,
                                    true,
                                )
                                .clicked()
                                {
                                    navigate = Some(path.clone());
                                }
                                ui.add_space(4.0);
                            }
                        });
                        ui.add_space(6.0);
                        let mut go_clicked = false;
                        ui.horizontal(|ui| {
                            if ui_theme::icon_button(
                                ui,
                                &pal,
                                Icon::Back,
                                crate::i18n::t("Yukarı"),
                            )
                            .clicked()
                            {
                                if let Some(parent) = picker.dir.parent() {
                                    navigate = Some(parent.to_path_buf());
                                }
                            }
                            let edit_w = (ui.available_width() - 64.0).max(120.0);
                            let response = ui.add_sized(
                                [edit_w, 34.0],
                                egui::TextEdit::singleline(&mut picker.path_edit)
                                    .font(ui_theme::font_regular(13.0))
                                    .hint_text(crate::i18n::t("Yol")),
                            );
                            if response.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                go_clicked = true;
                            }
                            if ui_theme::m3_button(
                                ui,
                                &pal,
                                ButtonKind::Tonal,
                                crate::i18n::t("Git"),
                                None,
                                true,
                            )
                            .clicked()
                            {
                                go_clicked = true;
                            }
                        });
                        if go_clicked {
                            go_requested = true;
                        }
                        if let Some(error) = &picker.error {
                            ui.add_space(3.0);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(error)
                                        .font(ui_theme::font_regular(12.0))
                                        .color(pal.error),
                                )
                                .wrap(),
                            );
                        }
                        ui.add_space(6.0);
                        egui::Frame::none()
                            .fill(pal.surface_container)
                            .rounding(egui::Rounding::same(14.0))
                            .inner_margin(egui::Margin::same(6.0))
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .id_salt("local_picker_list")
                                    .max_height(list_h)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        if let Some(error) = &read_error {
                                            ui.add_space(6.0);
                                            ui.label(
                                                egui::RichText::new(error)
                                                    .font(ui_theme::font_regular(12.0))
                                                    .color(pal.error),
                                            );
                                            return;
                                        }
                                        let mut any = false;
                                        for (name, path) in &dirs {
                                            any = true;
                                            let is_selected =
                                                picker.selected.as_deref() == Some(path.as_path());
                                            let (rect, response) = ui.allocate_exact_size(
                                                egui::vec2(ui.available_width(), 32.0),
                                                egui::Sense::click(),
                                            );
                                            if is_selected {
                                                ui.painter().rect_filled(
                                                    rect,
                                                    egui::Rounding::same(8.0),
                                                    pal.secondary_container,
                                                );
                                            } else if response.hovered() {
                                                ui.painter().rect_filled(
                                                    rect,
                                                    egui::Rounding::same(8.0),
                                                    pal.surface_high,
                                                );
                                            }
                                            let fg = if is_selected {
                                                pal.on_secondary_container
                                            } else {
                                                pal.on_surface
                                            };
                                            let icon_color = if is_selected {
                                                pal.on_secondary_container
                                            } else {
                                                pal.primary
                                            };
                                            ui_theme::paint_icon(
                                                ui.painter(),
                                                egui::Rect::from_center_size(
                                                    egui::pos2(rect.left() + 19.0, rect.center().y),
                                                    egui::vec2(18.0, 18.0),
                                                ),
                                                Icon::Folder,
                                                icon_color,
                                                1.7,
                                            );
                                            let font = ui_theme::font_medium(13.5);
                                            let label = ui_theme::ellipsize(
                                                ui.ctx(),
                                                name,
                                                &font,
                                                (rect.width() - 48.0).max(40.0),
                                            );
                                            ui.painter().text(
                                                egui::pos2(rect.left() + 36.0, rect.center().y),
                                                egui::Align2::LEFT_CENTER,
                                                label,
                                                font,
                                                fg,
                                            );
                                            if response.hovered() {
                                                ui.ctx().set_cursor_icon(
                                                    egui::CursorIcon::PointingHand,
                                                );
                                            }
                                            if picker.mode == LocalPickerMode::File {
                                                if response.clicked() {
                                                    navigate = Some(path.clone());
                                                }
                                            } else if response.double_clicked() {
                                                navigate = Some(path.clone());
                                            } else if response.clicked() {
                                                select = Some(Some(path.clone()));
                                            }
                                        }
                                        if picker.mode == LocalPickerMode::File {
                                            for (name, path) in &files {
                                                any = true;
                                                let is_selected = picker.selected.as_deref()
                                                    == Some(path.as_path());
                                                let (rect, response) = ui.allocate_exact_size(
                                                    egui::vec2(ui.available_width(), 32.0),
                                                    egui::Sense::click(),
                                                );
                                                if is_selected {
                                                    ui.painter().rect_filled(
                                                        rect,
                                                        egui::Rounding::same(8.0),
                                                        pal.secondary_container,
                                                    );
                                                } else if response.hovered() {
                                                    ui.painter().rect_filled(
                                                        rect,
                                                        egui::Rounding::same(8.0),
                                                        pal.surface_high,
                                                    );
                                                }
                                                let fg = if is_selected {
                                                    pal.on_secondary_container
                                                } else {
                                                    pal.on_surface
                                                };
                                                let icon_color = if is_selected {
                                                    pal.on_secondary_container
                                                } else {
                                                    pal.on_surface_variant
                                                };
                                                ui_theme::paint_icon(
                                                    ui.painter(),
                                                    egui::Rect::from_center_size(
                                                        egui::pos2(
                                                            rect.left() + 19.0,
                                                            rect.center().y,
                                                        ),
                                                        egui::vec2(18.0, 18.0),
                                                    ),
                                                    Icon::File,
                                                    icon_color,
                                                    1.7,
                                                );
                                                let kind_note = chapter_kind_hint(path);
                                                let label_font = ui_theme::font_medium(13.5);
                                                let note_font = ui_theme::font_regular(10.5);
                                                let label = ui_theme::ellipsize(
                                                    ui.ctx(),
                                                    name,
                                                    &label_font,
                                                    (rect.width() - 130.0).max(40.0),
                                                );
                                                ui.painter().text(
                                                    egui::pos2(
                                                        rect.left() + 36.0,
                                                        rect.center().y,
                                                    ),
                                                    egui::Align2::LEFT_CENTER,
                                                    label,
                                                    label_font,
                                                    fg,
                                                );
                                                let note_w = ui.ctx().fonts(|fonts| {
                                                    fonts
                                                        .layout_no_wrap(
                                                            kind_note.to_string(),
                                                            note_font.clone(),
                                                            fg,
                                                        )
                                                        .size()
                                                        .x
                                                });
                                                ui.painter().text(
                                                    egui::pos2(
                                                        rect.right() - 10.0 - note_w,
                                                        rect.center().y,
                                                    ),
                                                    egui::Align2::LEFT_CENTER,
                                                    kind_note,
                                                    note_font,
                                                    pal.on_surface_variant,
                                                );
                                                if response.hovered() {
                                                    ui.ctx().set_cursor_icon(
                                                        egui::CursorIcon::PointingHand,
                                                    );
                                                }
                                                if response.double_clicked() {
                                                    select = Some(Some(path.clone()));
                                                    add_path = Some(path.clone());
                                                } else if response.clicked() {
                                                    select = Some(Some(path.clone()));
                                                }
                                            }
                                        }
                                        if !any {
                                            ui.add_space(14.0);
                                            ui.vertical_centered(|ui| {
                                                let empty_text = if picker.mode
                                                    == LocalPickerMode::File
                                                {
                                                    crate::i18n::t(
                                                        "Bu klasörde desteklenen dosya yok.",
                                                    )
                                                } else {
                                                    crate::i18n::t("Klasör boş.")
                                                };
                                                ui.label(
                                                    egui::RichText::new(empty_text)
                                                        .font(ui_theme::font_regular(12.5))
                                                        .color(pal.on_surface_variant),
                                                );
                                            });
                                            ui.add_space(14.0);
                                        }
                                    });
                            });
                        ui.add_space(8.0);
                        let choice = picker.selected.clone();
                        let choice_ok = match picker.mode {
                            LocalPickerMode::File => choice.as_ref().is_some_and(|path| {
                                path.is_file() && local::is_supported_local_file(path)
                            }),
                            LocalPickerMode::Folder => {
                                choice.as_ref().is_some_and(|path| path.is_dir())
                            }
                        };
                        let choice_text = choice
                            .as_ref()
                            .map(|path| path.display().to_string())
                            .unwrap_or_else(|| "—".to_string());
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(crate::trf!(
                                    "Seçili: {choice_text}",
                                    "Selected: {choice_text}"
                                ))
                                .font(ui_theme::font_regular(12.0))
                                .color(pal.on_surface_variant),
                            )
                            .wrap(),
                        );
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let add_label = if picker.mode == LocalPickerMode::File {
                                crate::i18n::t("Seçilen dosyayı ekle")
                            } else {
                                crate::i18n::t("Seçili klasörü ekle")
                            };
                            if ui_theme::m3_button(
                                ui,
                                &pal,
                                ButtonKind::Filled,
                                add_label,
                                Some(Icon::Plus),
                                choice_ok,
                            )
                            .clicked()
                            {
                                if let Some(path) = choice.clone() {
                                    add_path = Some(path);
                                }
                            }
                            ui.add_space(4.0);
                            if ui_theme::m3_button(
                                ui,
                                &pal,
                                ButtonKind::Tonal,
                                crate::i18n::t("Vazgeç"),
                                None,
                                true,
                            )
                            .clicked()
                            {
                                close = true;
                            }
                            if picker.mode == LocalPickerMode::Folder {
                                ui.add_space(4.0);
                                if ui_theme::m3_button(
                                    ui,
                                    &pal,
                                    ButtonKind::Text,
                                    crate::i18n::t("Bu klasörü ekle"),
                                    Some(Icon::Folder),
                                    true,
                                )
                                .clicked()
                                {
                                    add_path = Some(picker.dir.clone());
                                }
                            }
                        });
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(crate::i18n::t(
                                "Dosyaları buraya sürükleyip bırakabilirsiniz.",
                            ))
                            .font(ui_theme::font_regular(11.0))
                            .color(pal.on_surface_variant),
                        );
                            });
                    });
            });

        if let Some(mode) = new_mode {
            if picker.mode != mode {
                picker.mode = mode;
                picker.error = None;
                match mode {
                    LocalPickerMode::File => {
                        if picker.selected.as_ref().is_some_and(|path| path.is_dir()) {
                            picker.selected = None;
                        }
                    }
                    LocalPickerMode::Folder => {
                        picker.selected = Some(picker.dir.clone());
                    }
                }
            }
        }
        if go_requested {
            let raw = picker.path_edit.trim().trim_matches('"').to_string();
            let typed = PathBuf::from(&raw);
            let candidate = if typed.is_absolute() {
                typed
            } else {
                picker.dir.join(&typed)
            };
            if candidate.is_dir() {
                navigate = Some(candidate);
            } else if candidate.is_file() && local::is_supported_local_file(&candidate) {
                picker.dir = candidate
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| picker.dir.clone());
                picker.path_edit = picker.dir.to_string_lossy().into_owned();
                select = Some(Some(candidate));
                picker.error = None;
            } else if candidate.is_file() {
                picker.error = Some(crate::trf!(
                    "Desteklenmeyen dosya türü: {raw}",
                    "Unsupported file type: {raw}"
                ));
            } else {
                picker.error = Some(crate::trf!(
                    "Yol bulunamadı: {raw}",
                    "Path not found: {raw}"
                ));
            }
        }
        if let Some(selected) = select {
            picker.selected = selected;
            picker.error = None;
        }
        if let Some(dir) = navigate {
            picker.navigate(dir);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if let Some(path) = add_path {
            match self.add_local_paths(ctx, vec![path]) {
                Ok(_) => close = true,
                Err(error) => picker.error = Some(error),
            }
        }
        if !close {
            self.local_picker = Some(picker);
        }
    }

    fn manga_in_library(&self, manga: &MangaUi) -> bool {
        match &manga.online_source {
            Some(source_id) => self.online_library.get(&manga.name).is_some_and(|entry| {
                &entry.source_id == source_id
                    && manga.online_url.as_deref() == Some(entry.online_url.as_str())
            }),
            None if !manga.path.as_os_str().is_empty() => {
                !self.hidden_local.contains(&manga.name)
            }
            None if manga.source_label == "İndirilenler" => self
                .online_library
                .get(&manga.name)
                .is_some_and(|entry| entry.source_id.is_empty() && entry.online_url.is_empty()),
            None => false,
        }
    }

    fn add_to_library(&mut self, ctx: &egui::Context, manga_idx: usize) {
        let Some(manga) = self.mangas.get(manga_idx) else {
            return;
        };
        let name = manga.name.clone();
        let downloaded_only = manga.online_source.is_none()
            && manga.path.as_os_str().is_empty()
            && manga.source_label == "İndirilenler";
        match &manga.online_source {
            Some(source_id) => {
                let Some(online_url) = manga.online_url.clone() else {
                    return;
                };
                let latest_seen = manga
                    .chapters
                    .as_ref()
                    .and_then(|list| list.last())
                    .map(|chapter| chapter.name.clone())
                    .unwrap_or_default();
                self.online_library.insert(
                    name,
                    LibraryManga {
                        source_id: source_id.clone(),
                        online_url,
                        author: manga.author.clone(),
                        thumbnail: manga.thumbnail.clone(),
                        description: manga.description.clone(),
                        source_label: manga.source_label.clone(),
                        chapter_count: manga.chapter_count,
                        latest_chapter_seen: latest_seen,
                        new_chapters: Vec::new(),
                    },
                );
                save_online_library(&self.online_library);
            }
            None if downloaded_only => {
                // Downloaded-only detail (opened from History/Downloads): if we still know its
                // online source, upgrade it to a full online library entry and fetch all chapters.
                let meta = self.history_meta.get(&name).cloned();
                if let Some(meta) = meta {
                    let source_ready = !meta.online_url.is_empty()
                        && self.online_sources.iter().any(|source| source.id == meta.source_id);
                    if source_ready {
                        self.online_library.insert(
                            name,
                            LibraryManga {
                                source_id: meta.source_id.clone(),
                                online_url: meta.online_url.clone(),
                                author: meta.author.clone(),
                                thumbnail: meta.thumbnail.clone(),
                                description: meta.description.clone(),
                                source_label: meta.source_label.clone(),
                                chapter_count: 0,
                                latest_chapter_seen: String::new(),
                                new_chapters: Vec::new(),
                            },
                        );
                        save_online_library(&self.online_library);
                        if let Some(manga) = self.mangas.get_mut(manga_idx) {
                            manga.online_source = Some(meta.source_id.clone());
                            manga.online_url = Some(meta.online_url.clone());
                            manga.author = meta.author.clone();
                            manga.thumbnail = meta.thumbnail.clone();
                            manga.description = meta.description.clone();
                            manga.source_label = meta.source_label.clone();
                            manga.chapters = None;
                            manga.chapter_count = 0;
                        }
                        self.page_error = None;
                        self.ensure_online_chapters(ctx, manga_idx);
                        return;
                    }
                }
                // No online metadata: keep it as an offline library entry backed by its CBZ files.
                let chapter_count = self.mangas[manga_idx]
                    .chapters
                    .as_ref()
                    .map_or(self.mangas[manga_idx].chapter_count, Vec::len);
                self.online_library.insert(
                    name,
                    LibraryManga {
                        source_id: String::new(),
                        online_url: String::new(),
                        author: String::new(),
                        thumbnail: String::new(),
                        description: String::new(),
                        source_label: "İndirilenler".to_string(),
                        chapter_count,
                        latest_chapter_seen: String::new(),
                        new_chapters: Vec::new(),
                    },
                );
                save_online_library(&self.online_library);
            }
            None => {
                if self.hidden_local.remove(&name) {
                    save_hidden_local(&self.hidden_local);
                }
            }
        }
    }

    fn remove_from_library(&mut self, manga_idx: usize) {
        let Some(manga) = self.mangas.get(manga_idx) else {
            return;
        };
        let name = manga.name.clone();
        let downloaded_only = manga.online_source.is_none()
            && manga.path.as_os_str().is_empty()
            && manga.source_label == "İndirilenler";
        if manga.online_source.is_some() || downloaded_only {
            if self.online_library.remove(&name).is_some() {
                save_online_library(&self.online_library);
            }
        } else if self.hidden_local.insert(name) {
            save_hidden_local(&self.hidden_local);
        }
    }

    fn library_remove_dialog(&mut self, ctx: &egui::Context, pal: &Palette, manga_idx: usize) {
        let Some(manga) = self.mangas.get(manga_idx) else {
            self.library_confirm = None;
            return;
        };
        let name = manga.name.clone();
        let is_online = manga.online_source.is_some();
        let message = if is_online {
            crate::trf!("\"{name}\" kütüphaneden kaldırılsın mı? İndirilen bölümler ve okuma geçmişi silinmez.", "Remove \"{name}\" from library? Downloaded chapters and reading history will not be deleted.")
        } else {
            crate::trf!("\"{name}\" kütüphaneden kaldırılsın mı? Diskteki dosya/klasör silinmez, yalnızca listeden gizlenir.", "Remove \"{name}\" from library? The file/folder on disk is not deleted, only hidden from the list.")
        };
        let mut close = false;
        let mut confirmed = false;
        egui::Area::new(egui::Id::new("lib_confirm_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(ctx.screen_rect().min)
            .show(ctx, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(ctx.screen_rect().size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(150));
                if response.clicked() {
                    close = true;
                }
            });
        let card_w = 380.0_f32.min(ctx.screen_rect().width() - 32.0);
        egui::Area::new(egui::Id::new("lib_confirm_card"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(pal.surface_high)
                    .rounding(egui::Rounding::same(24.0))
                    .stroke(egui::Stroke::new(1.0, pal.outline_variant))
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 8.0),
                        blur: 28.0,
                        spread: 0.0,
                        color: egui::Color32::from_black_alpha(140),
                    })
                    .inner_margin(egui::Margin::same(22.0))
                    .show(ui, |ui| {
                        ui.set_width(card_w - 44.0);
                        ui.label(
                            egui::RichText::new(crate::i18n::t("Kütüphaneden sil"))
                                .font(ui_theme::font_bold(19.0))
                                .color(pal.on_surface),
                        );
                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&message)
                                    .font(ui_theme::font_regular(13.5))
                                    .color(pal.on_surface_variant),
                            )
                            .wrap(),
                        );
                        ui.add_space(18.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui_theme::m3_button(
                                        ui,
                                        pal,
                                        ButtonKind::Error,
                                        crate::i18n::t("Kütüphaneden sil"),
                                        Some(Icon::Trash),
                                        true,
                                    )
                                    .clicked()
                                    {
                                        confirmed = true;
                                    }
                                    ui.add_space(6.0);
                                    if ui_theme::m3_button(
                                        ui,
                                        pal,
                                        ButtonKind::Tonal,
                                        crate::i18n::t("Vazgeç"),
                                        None,
                                        true,
                                    )
                                    .clicked()
                                    {
                                        close = true;
                                    }
                                },
                            );
                        });
                    });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if confirmed {
            self.remove_from_library(manga_idx);
            close = true;
        }
        if close {
            self.library_confirm = None;
        }
    }

    fn chapter(&self) -> Option<&ChapterUi> {
        let manga = self.selected_manga?;
        let chapter = self.selected_chapter?;
        self.mangas[manga].chapters.as_ref()?.get(chapter)
    }

    fn chapter_at(&self, index: usize) -> Option<&ChapterUi> {
        let manga = self.selected_manga?;
        self.mangas[manga].chapters.as_ref()?.get(index)
    }

    fn open_manga(&mut self, ctx: &egui::Context, index: usize) {
        if index >= self.mangas.len() {
            return;
        }
        self.library_confirm = None;
        let offline_library_entry = self.mangas[index].online_source.as_deref() == Some("")
            && self.mangas[index].online_url.as_deref() == Some("");
        if self.mangas[index].chapters.is_none() && offline_library_entry {
            let name = self.mangas[index].name.clone();
            let chapters = self.downloaded_chapters_for(&name);
            self.mangas[index].chapter_count = chapters.len();
            self.mangas[index].chapters = Some(chapters);
        }
        if self.mangas[index].chapters.is_none() && self.mangas[index].online_source.is_none() {
            let path = self.mangas[index].path.clone();
            let chapters = match local::list_chapters(&path) {
                Ok(entries) => entries
                    .into_iter()
                    .map(|entry| {
                        let (pages, error) = match local::list_pages(&entry.path) {
                            Ok(pages) => (pages.into_iter().map(PageRef::Local).collect(), None),
                            Err(e) => (Vec::new(), Some(e)),
                        };
                        ChapterUi {
                            path: entry.path,
                            name: entry.name,
                            pages,
                            error,
                            online_url: None,
                            online_memo: String::new(),
                            pages_loaded: true,
                            number_value: entry.number_value,
                            volume: entry.volume,
                            number: entry.number,
                        }
                    })
                    .collect(),
                Err(e) => {
                    self.library_error = Some(format!("Cannot read chapters: {e}"));
                    Vec::new()
                }
            };
            self.mangas[index].chapter_count = chapters.len();
            self.mangas[index].chapters = Some(chapters);
        }
        // If the entry has pending updates, refresh its chapter list so the new chapters show up.
        let has_pending_updates = self
            .mangas
            .get(index)
            .filter(|manga| manga.online_source.is_some())
            .is_some_and(|manga| {
                self.online_library.get(&manga.name).is_some_and(|entry| {
                    !entry.new_chapters.is_empty()
                        && manga.online_source.as_deref() == Some(entry.source_id.as_str())
                        && manga.online_url.as_deref() == Some(entry.online_url.as_str())
                })
            });
        if has_pending_updates {
            self.mangas[index].chapters = None;
        }
        self.selected_manga = Some(index);
        self.selected_chapter = None;
        self.reader_open = false;
        self.current = None;
        self.current_key = None;
        self.page_error = None;
        self.page_loading = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
            "{} | Mikeyomi",
            self.mangas[index].name
        )));
        if self.mangas[index].online_source.is_some() && self.mangas[index].chapters.is_none() {
            self.ensure_online_chapters(ctx, index);
        }
    }

    fn open_chapter(&mut self, ctx: &egui::Context, index: usize, page: usize) {
        let Some(manga_idx) = self.selected_manga else {
            return;
        };
        let manga_name = self.mangas[manga_idx].name.clone();
        // Downloaded online chapters are served from their local CBZ (offline reading).
        let online_info = self.mangas[manga_idx]
            .chapters
            .as_ref()
            .and_then(|list| list.get(index))
            .map(|chapter| (chapter.name.clone(), chapter.online_url.clone()));
        if let Some((chapter_name, Some(_))) = online_info {
            if let Some(cbz) = self
                .downloaded
                .get(&(manga_name.clone(), chapter_name))
                .cloned()
            {
                if let Ok(pages) = local::list_pages(&cbz) {
                    if let Some(chapter) = self.mangas[manga_idx]
                        .chapters
                        .as_mut()
                        .and_then(|list| list.get_mut(index))
                    {
                        chapter.path = cbz;
                        chapter.pages = pages.into_iter().map(PageRef::Local).collect();
                        chapter.pages_loaded = true;
                        chapter.error = None;
                    }
                }
            }
        }
        let Some(chapter) = self.chapter_at(index) else {
            return;
        };
        let chapter_name = chapter.name.clone();
        let total = chapter.pages.len();
        let error = chapter.error.clone();
        let online_url = chapter
            .online_url
            .clone()
            .filter(|_| !chapter.pages_loaded && error.is_none());
        let online_memo = chapter.online_memo.clone();
        #[cfg(translation)]
        let chapter_downloadable =
            chapter.path.starts_with(&self.download_root) && !chapter.pages.is_empty();
        #[cfg(translation)]
        let chapter_translation_path = if chapter_downloadable {
            Some(chapter.path.clone())
        } else {
            None
        };
        #[cfg(translation)]
        let mut enable_translation = self.translation_enabled;
        #[cfg(translation)]
        if !chapter_downloadable {
            enable_translation = false;
        }
        #[cfg(translation)]
        {
            self.translation_shown = None;
            self.webtoon_translation_pages.clear();
            self.translation_errors.clear();
            if let Some(path) = chapter_translation_path {
                self.ensure_chapter_translation_status(&path);
                let key = self.chapter_translation_key_for_path(&path);
                if self
                    .translation_chapters
                    .get(&key)
                    .is_some_and(|state| !state.translated.is_empty())
                {
                    // Reopening a chapter that already has saved translations shows
                    // the translated version immediately instead of reverting to raw pages.
                    enable_translation = true;
                }
            }
            self.translation_enabled = enable_translation;
        }
        self.reader_bars_hidden = false;
        self.page_picker_open = false;
        self.webtoon_scroll_to = None;
        self.selected_chapter = Some(index);
        self.reader_open = true;
        self.webtoon_textures.clear();
        self.webtoon_sizes.clear();
        self.webtoon_pending.clear();
        self.webtoon_error = None;
        self.webtoon_focus = 0;
        self.webtoon_session += 1;
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
            "{chapter_name} - {manga_name} | Mikeyomi"
        )));
        if let Some(url) = online_url {
            self.page = page;
            self.current = None;
            self.current_key = None;
            self.page_error = None;
            self.page_loading = false;
            let source_id = self.mangas[manga_idx]
                .online_source
                .clone()
                .unwrap_or_default();
            let source = self
                .online_sources
                .iter()
                .find(|source| source.id == source_id)
                .cloned();
            let pages_name = chapter_name.clone();
            if self.loading_pages != Some((manga_idx, index)) {
                self.loading_pages = Some((manga_idx, index));
                let tx = self.ext_tx.clone();
                let ctx2 = ctx.clone();
                thread::spawn(move || {
                    let result = match source {
                        Some(source) => online_pages(&source, &url, &pages_name, &online_memo),
                        None => Err(crate::trf!("'{source_id}' çevrimiçi kaynağı kullanılamıyor", "Online source '{source_id}' is unavailable")),
                    };
                    let _ = tx.send(ExtMsg::PagesDone {
                        manga_idx,
                        chapter_idx: index,
                        result,
                    });
                    ctx2.request_repaint();
                });
            }
            return;
        }
        self.page_loading = false;
        if total == 0 || error.is_some() {
            self.page = 0;
            self.current = None;
            self.current_key = None;
            self.page_error = Some(
                error.unwrap_or_else(|| crate::i18n::t("Bu bölümde okunabilir sayfa yok.").to_string()),
            );
            return;
        }
        self.page = page.min(total - 1);
        // Do not record progress just for opening a chapter; it is saved once the reader actually
        // advances to another page (or scrolls to another webtoon page).
        self.current_key = None;
        if self.reading_mode == ReadingMode::Webtoon {
            self.current = None;
            self.webtoon_request_page(ctx, 0);
        } else {
            self.load_page(ctx);
        }
    }

    fn load_page(&mut self, ctx: &egui::Context) {
        let (Some(manga_idx), Some(chapter_idx)) = (self.selected_manga, self.selected_chapter)
        else {
            return;
        };
        let (chapter_path, page_ref) = {
            let Some(chapter) = self.chapter_at(chapter_idx) else {
                return;
            };
            let Some(page_ref) = chapter.pages.get(self.page).cloned() else {
                return;
            };
            (chapter.path.clone(), page_ref)
        };
        let key = (manga_idx, chapter_idx, self.page);
        #[cfg(translation)]
        let translation_key = if self.translation_enabled {
            match &page_ref {
                PageRef::Local(page_name) if chapter_path.starts_with(&self.download_root) => {
                    Some(self.translation_key_for_page(&chapter_path, page_name))
                }
                _ => None,
            }
        } else {
            None
        };
        #[cfg(translation)]
        if let Some(tkey) = &translation_key {
            if let Some(cached) = self.translation_cache.get(tkey).cloned() {
                self.current_key = Some(key);
                self.current = Some(CurrentPage {
                    texture: cached.texture,
                    size: cached.size,
                    source: cached.source,
                });
                self.page_loading = false;
                self.page_error = None;
                self.translation_shown = Some(tkey.clone());
                return;
            }
        }
        if self.current_key == Some(key) && (self.current.is_some() || self.page_loading) {
            return;
        }
        self.current_key = Some(key);
        self.current = None;
        self.page_error = None;
        #[cfg(translation)]
        {
            self.translation_shown = None;
        }
        match page_ref {
            PageRef::Local(page_name) => {
                #[cfg(translation)]
                if let Some(tkey) = translation_key {
                    self.request_translation(ctx, tkey);
                }
                self.page_loading = true;
                let tx = self.ext_tx.clone();
                let ctx2 = ctx.clone();
                let (manga_idx, chapter_idx, page) = key;
                thread::spawn(move || {
                    let result = local::read_page(&chapter_path, &page_name)
                        .and_then(|bytes| decode_page_bitmap(&bytes));
                    let _ = tx.send(ExtMsg::PageFetched {
                        manga_idx,
                        chapter_idx,
                        page,
                        result,
                    });
                    ctx2.request_repaint();
                });
            }
            PageRef::Remote(_) => {
                self.page_loading = true;
                self.spawn_page_fetch(ctx, key, page_ref);
            }
        }
    }

    fn spawn_page_fetch(
        &self,
        ctx: &egui::Context,
        key: (usize, usize, usize),
        page_ref: PageRef,
    ) {
        let (manga_idx, chapter_idx, page) = key;
        let PageRef::Remote(url) = page_ref else {
            return;
        };
        let tx = self.ext_tx.clone();
        let ctx2 = ctx.clone();
        let source_kind = self
            .mangas
            .get(manga_idx)
            .and_then(|manga| manga.online_source.as_deref())
            .and_then(|source_id| {
                self.online_sources
                    .iter()
                    .find(|source| source.id == source_id)
                    .map(|source| source.kind.clone())
            });
        let (chapter_online_url, chapter_name, chapter_memo) = self
            .chapter_at(chapter_idx)
            .map(|chapter| {
                (
                    chapter.online_url.clone().unwrap_or_default(),
                    chapter.name.clone(),
                    chapter.online_memo.clone(),
                )
            })
            .unwrap_or_default();
        thread::spawn(move || {
            let fetched = match source_kind {
                // APK extensions are asked for the image themselves: MangaDex@Home and similar
                // sources build the mirror URL (and headers) inside imageRequest(page).
                Some(OnlineSourceKind::Apk { jar, index, .. }) => apk_bridge::fetch_image(
                    &jar,
                    index,
                    &chapter_online_url,
                    &chapter_name,
                    page,
                    &chapter_memo,
                )
                .map(|image| image.bytes),
                _ => extensions::http_get(&url),
            };
            let result = fetched.and_then(|bytes| decode_page_bitmap(&bytes));
            let _ = tx.send(ExtMsg::PageFetched {
                manga_idx,
                chapter_idx,
                page,
                result,
            });
            ctx2.request_repaint();
        });
    }

    fn webtoon_request_page(&mut self, ctx: &egui::Context, page: usize) {
        let (Some(manga_idx), Some(chapter_idx)) = (self.selected_manga, self.selected_chapter)
        else {
            return;
        };
        let total = self.chapter().map_or(0, |chapter| chapter.pages.len());
        if page >= total
            || self.webtoon_textures.contains_key(&page)
            || self.webtoon_pending.contains(&page)
        {
            return;
        }
        let Some(page_ref) = self
            .chapter_at(chapter_idx)
            .and_then(|chapter| chapter.pages.get(page))
            .cloned()
        else {
            return;
        };
        self.webtoon_error = None;
        match page_ref {
            PageRef::Local(page_name) => {
                let path = self
                    .chapter_at(chapter_idx)
                    .map(|chapter| chapter.path.clone())
                    .unwrap_or_default();
                self.webtoon_pending.insert(page);
                let tx = self.ext_tx.clone();
                let ctx2 = ctx.clone();
                thread::spawn(move || {
                    let result = local::read_page(&path, &page_name)
                        .and_then(|bytes| decode_page_bitmap(&bytes));
                    let _ = tx.send(ExtMsg::PageFetched {
                        manga_idx,
                        chapter_idx,
                        page,
                        result,
                    });
                    ctx2.request_repaint();
                });
            }
            PageRef::Remote(_) => {
                self.webtoon_pending.insert(page);
                self.spawn_page_fetch(ctx, (manga_idx, chapter_idx, page), page_ref);
            }
        }
    }

    /// Saves reading progress when the webtoon viewport actually moves to another page; merely
    /// opening a chapter does not create a progress entry.
    fn record_webtoon_progress(&mut self, ctx: &egui::Context, page: usize) {
        let (Some(manga_idx), Some(chapter_idx)) = (self.selected_manga, self.selected_chapter)
        else {
            return;
        };
        let total = self.chapter().map_or(0, |chapter| chapter.pages.len());
        if total == 0 {
            return;
        }
        let page = page.min(total - 1);
        self.page = page;
        let manga_name = self.mangas[manga_idx].name.clone();
        let chapter_name = self
            .chapter_at(chapter_idx)
            .map(|chapter| chapter.name.clone())
            .unwrap_or_default();
        if progress_entry_is_started(page, total) {
            self.remember_source(manga_idx);
            self.progress.set(&manga_name, &chapter_name, page, total);
            if self
                .progress
                .get(&manga_name, &chapter_name)
                .is_some_and(progress_is_completed)
            {
                self.tracking_progress_changed(ctx, manga_idx);
            }
        }
    }

    fn webtoon_store_texture(&mut self, page: usize, image: CurrentPage) {
        self.webtoon_sizes.insert(page, image.size);
        self.webtoon_textures.insert(page, image);
        // Keep only a small window of decoded pages around the visible one; dimensions stay in
        // `webtoon_sizes` so the scroll layout is stable and evicted pages can be re-decoded.
        while self.webtoon_textures.len() > WEBTOON_TEXTURE_LIMIT {
            let focus = self.webtoon_focus;
            let victim = self
                .webtoon_textures
                .keys()
                .copied()
                .filter(|&index| index != page)
                .max_by_key(|&index| (index.abs_diff(focus), u8::from(index < focus)));
            let Some(victim) = victim else {
                break;
            };
            self.webtoon_textures.remove(&victim);
        }
    }

    fn set_reading_mode(&mut self, ctx: &egui::Context, mode: ReadingMode) {
        if self.reading_mode == mode {
            return;
        }
        self.reading_mode = mode;
        self.page_picker_open = false;
        self.webtoon_scroll_to = None;
        self.settings.reader_mode = match mode {
            ReadingMode::Ltr => settings::ReaderModeSetting::Ltr,
            ReadingMode::Rtl => settings::ReaderModeSetting::Rtl,
            ReadingMode::Webtoon => settings::ReaderModeSetting::Webtoon,
        };
        self.settings.save();
        #[cfg(translation)]
        {
            // Translation stays enabled across reading modes; only the paged page state
            // and the Webtoon keep-window are reset.
            self.translation_shown = None;
            self.webtoon_translation_pages.clear();
        }
        self.webtoon_textures.clear();
        self.webtoon_sizes.clear();
        self.webtoon_pending.clear();
        self.webtoon_error = None;
        self.webtoon_focus = 0;
        self.webtoon_session += 1;
        let total = self.chapter().map_or(0, |chapter| chapter.pages.len());
        if total == 0 {
            return;
        }
        let pages_ready = self
            .selected_chapter
            .and_then(|index| self.chapter_at(index))
            .is_some_and(|chapter| chapter.pages_loaded);
        if !pages_ready {
            return;
        }
        let page = self.page.min(total - 1);
        self.page = page;
        match mode {
            ReadingMode::Webtoon => {
                self.current = None;
                self.current_key = None;
                self.webtoon_request_page(ctx, 0);
            }
            ReadingMode::Ltr | ReadingMode::Rtl => {
                self.current = None;
                self.current_key = None;
                self.load_page(ctx);
            }
        }
    }

    fn webtoon_zoom_by(&mut self, delta: f32) {
        self.webtoon_zoom = (self.webtoon_zoom + delta).clamp(WEBTOON_ZOOM_MIN, WEBTOON_ZOOM_MAX);
    }

    fn webtoon_zoom_factor(&mut self, factor: f32) {
        if factor.is_finite() && factor > 0.0 {
            self.webtoon_zoom =
                (self.webtoon_zoom * factor).clamp(WEBTOON_ZOOM_MIN, WEBTOON_ZOOM_MAX);
        }
    }

    fn set_page_image(
        &mut self,
        ctx: &egui::Context,
        key: (usize, usize, usize),
        result: Result<egui::ColorImage, String>,
    ) {
        self.page_loading = false;
        if self.current_key != Some(key) {
            return;
        }
        #[cfg(translation)]
        if self.translation_enabled {
            if let Some(tkey) = self.current_translation_key() {
                if self.translation_cache.contains_key(&tkey) {
                    return;
                }
            }
        }
        match result {
            Ok(bitmap) => {
                self.current = Some(page_texture_from_bitmap(ctx, key, bitmap));
                self.page_error = None;
            }
            Err(error) => self.page_error = Some(error),
        }
    }

    fn reader_current_page_index(&self) -> usize {
        if self.reading_mode == ReadingMode::Webtoon {
            self.webtoon_focus
        } else {
            self.page
        }
    }

    fn jump_to_page(&mut self, ctx: &egui::Context, page: usize) {
        let total = self.chapter().map_or(0, |chapter| chapter.pages.len());
        if total == 0 || page >= total {
            return;
        }
        if self.reading_mode == ReadingMode::Webtoon {
            self.webtoon_scroll_to = Some(page);
            ctx.request_repaint();
        } else {
            self.show_page(ctx, page);
        }
    }

    fn show_page(&mut self, ctx: &egui::Context, page: usize) {
        let Some(chapter) = self.chapter() else {
            return;
        };
        let total = chapter.pages.len();
        if page >= total {
            return;
        }
        let Some(manga_idx) = self.selected_manga else {
            return;
        };
        let Some(chapter_idx) = self.selected_chapter else {
            return;
        };
        let manga_name = self.mangas[manga_idx].name.clone();
        let chapter_name = chapter.name.clone();
        self.page = page;
        if progress_entry_is_started(page, total) {
            self.remember_source(manga_idx);
            self.progress.set(&manga_name, &chapter_name, page, total);
            if self
                .progress
                .get(&manga_name, &chapter_name)
                .is_some_and(progress_is_completed)
            {
                self.tracking_progress_changed(ctx, manga_idx);
            }
        }
        self.load_page(ctx);
        let _ = chapter_idx;
    }

    fn next_page(&mut self, ctx: &egui::Context) {
        let total = self.chapter().map_or(0, |c| c.pages.len());
        if self.page + 1 < total {
            self.show_page(ctx, self.page + 1);
        } else {
            self.jump_chapter(ctx, 1);
        }
    }

    fn prev_page(&mut self, ctx: &egui::Context) {
        if self.page > 0 {
            self.show_page(ctx, self.page - 1);
        }
    }

    fn jump_chapter(&mut self, ctx: &egui::Context, dir: i32) {
        let Some(current) = self.selected_chapter else {
            return;
        };
        let target = current as i32 + dir;
        if target < 0 {
            return;
        }
        let target = target as usize;
        let Some(target_chapter) = self.chapter_at(target) else {
            return;
        };
        let pages = target_chapter.pages.len();
        // Webtoon (and fit-width) chapters open at the top in both directions; only paged
        // reading enters a previous chapter at its last page.
        let page = if self.reading_mode == ReadingMode::Webtoon || self.fit_width {
            0
        } else if dir < 0 {
            pages.saturating_sub(1)
        } else {
            0
        };
        self.open_chapter(ctx, target, page);
    }

    fn start_online_search(&mut self, ctx: &egui::Context) {
        let Some(source_idx) = self.online_source else {
            return;
        };
        let Some(source) = self.online_sources.get(source_idx).cloned() else {
            return;
        };
        let query = self.online_query.trim().to_string();
        self.browse_view = BrowseView::Search;
        self.online_search_gen += 1;
        let generation = self.online_search_gen;
        if query.is_empty() {
            self.online_searching = false;
            self.online_results.clear();
            self.online_error = Some(crate::i18n::t("Arama için bir manga adı yazın.").to_string());
            return;
        }
        self.online_searching = true;
        self.online_error = None;
        self.online_results.clear();
        let tx = self.ext_tx.clone();
        let ctx2 = ctx.clone();
        thread::spawn(move || {
            let result = online_search(&source, &query);
            let _ = tx.send(ExtMsg::SearchDone { generation, result });
            ctx2.request_repaint();
        });
    }

    fn start_suggestions(&mut self, ctx: &egui::Context, kind: SuggestKind, page: usize) {
        self.request_suggestions(ctx, kind, page, false);
    }

    fn request_suggestions(&mut self, ctx: &egui::Context, kind: SuggestKind, page: usize, refresh: bool) {
        let Some(source) = self.online_source.and_then(|i| self.online_sources.get(i)) else {
            return;
        };
        self.online_search_gen += 1;
        self.online_searching = false;
        self.suggest_kind = kind;
        self.browse_view = match kind {
            SuggestKind::Popular => BrowseView::Popular,
            SuggestKind::Latest => BrowseView::Latest,
        };
        let Some(generation) = self.feeds.begin(&source.id, kind, page, refresh, std::time::Instant::now()) else {
            return;
        };
        let source = source.clone();
        let tx = self.ext_tx.clone();
        let ctx2 = ctx.clone();
        thread::spawn(move || {
            let result = online_suggestions(&source, kind, page);
            let source_id = source.id.clone();
            let _ = tx.send(ExtMsg::SuggestDone {
                generation,
                source_id,
                kind,
                page,
                result,
            });
            ctx2.request_repaint();
        });
    }

    fn enqueue_chapter_download(&mut self, manga_idx: usize, chapter_idx: usize) {
        let Some(manga) = self.mangas.get(manga_idx) else {
            return;
        };
        let manga_name = manga.name.clone();
        let Some(source_id) = manga.online_source.clone() else {
            return;
        };
        let Some(chapter) = manga.chapters.as_ref().and_then(|list| list.get(chapter_idx)) else {
            return;
        };
        let chapter_name = chapter.name.clone();
        let chapter_memo = chapter.online_memo.clone();
        let Some(chapter_url) = chapter.online_url.clone() else {
            return;
        };
        let key = (manga_name.clone(), chapter_name.clone());
        if self.downloaded.contains_key(&key)
            || self.download_active.contains_key(&key)
            || self
                .download_queue
                .iter()
                .any(|job| job.manga == manga_name && job.chapter == chapter_name)
        {
            return;
        }
        let Some(source) = self
            .online_sources
            .iter()
            .find(|source| source.id == source_id)
            .cloned()
        else {
            return;
        };
        let known_pages: Vec<String> = if chapter.pages_loaded {
            chapter
                .pages
                .iter()
                .filter_map(|page| match page {
                    PageRef::Remote(url) => Some(url.clone()),
                    _ => None,
                })
                .collect()
        } else {
            Vec::new()
        };
        self.download_errors.remove(&key);
        self.download_queue.push_back(DownloadJob {
            manga: manga_name,
            chapter: chapter_name,
            source,
            chapter_url,
            chapter_memo,
            known_pages,
        });
    }

    /// Downloadable chapters in reading order: lowest chapter number first (the UI shows them
    /// newest-first, but batch downloads must follow the story order).
    fn downloadable_chapter_indices(&self, manga_idx: usize) -> Vec<usize> {
        let Some(manga) = self.mangas.get(manga_idx) else {
            return Vec::new();
        };
        if manga.online_source.is_none() {
            return Vec::new();
        }
        let name = manga.name.clone();
        let Some(chapters) = manga.chapters.as_ref() else {
            return Vec::new();
        };
        chapters
            .iter()
            .enumerate()
            .filter(|(_, chapter)| chapter.online_url.is_some())
            .filter(|(_, chapter)| {
                let key = (name.clone(), chapter.name.clone());
                !self.downloaded.contains_key(&key)
                    && !self.download_active.contains_key(&key)
                    && !self
                        .download_queue
                        .iter()
                        .any(|job| job.manga == name && job.chapter == chapter.name)
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// Index of the chapter where a batch download should begin: right after the last completed
    /// chapter (in reading order), so finished chapters are skipped. Partial chapters and untouched
    /// ones are included; when nothing was finished it starts from the first chapter.
    fn batch_resume_chapter_index(&self, manga_idx: usize) -> usize {
        let Some(manga) = self.mangas.get(manga_idx) else {
            return 0;
        };
        let Some(chapters) = manga.chapters.as_ref() else {
            return 0;
        };
        let progress: Vec<Option<(usize, usize)>> = chapters
            .iter()
            .map(|chapter| {
                self.progress
                    .get(&manga.name, &chapter.name)
                    .map(|entry| (entry.page, entry.total))
            })
            .collect();
        batch_start_from_progress(&progress)
    }

    /// Full ordered plan for a batch download: starts at the first not-yet-downloaded chapter at or
    /// after the resume point and continues in reading order, wrapping to earlier chapters.
    fn batch_download_plan(&self, manga_idx: usize) -> Vec<usize> {
        let available = self.downloadable_chapter_indices(manga_idx);
        let resume = self.batch_resume_chapter_index(manga_idx);
        rotate_batch_plan(available, resume)
    }

    fn enqueue_batch_downloads(&mut self, manga_idx: usize, limit: Option<usize>) {
        let indices = self.batch_download_plan(manga_idx);
        let take = limit.unwrap_or(usize::MAX);
        for idx in indices.into_iter().take(take) {
            self.enqueue_chapter_download(manga_idx, idx);
        }
    }

    fn pump_downloads(&mut self, ctx: &egui::Context) {
        let limit = self
            .settings
            .download_concurrency
            .clamp(1, settings::MAX_DOWNLOAD_CONCURRENCY);
        // Keep up to `limit` chapters downloading at the same time (default 2). Batch options
        // like "İlk 5 / İlk 10 / Tüm bölümler" only decide the total queue length.
        while self.download_active.len() < limit {
            let Some(job) = self.download_queue.pop_front() else {
                break;
            };
            let key = (job.manga.clone(), job.chapter.clone());
            if self.download_active.contains_key(&key) {
                continue;
            }
            if self.folder.unavailable || (self.download_root != downloads::downloads_root() && !self.download_root.is_dir()) {
                self.folder.unavailable = true;
                self.download_errors.insert(key, "Download folder unavailable. Check Settings → Downloads.".into());
                continue;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            self.download_active.insert(key.clone(), cancel.clone());
            self.download_progress.insert(key, (0, 0));
            let root = self.download_root.clone();
            let tx = self.ext_tx.clone();
            let ctx2 = ctx.clone();
            let connections = self.settings.download_connections;
            thread::spawn(move || {
                let outcome = run_download_job(&job, &root, &tx, &ctx2, cancel, connections);
                let (result, was_canceled) = match outcome {
                    DownloadOutcome::Done(result) => (result, false),
                    DownloadOutcome::Canceled => (Ok(PathBuf::new()), true),
                };
                let _ = tx.send(ExtMsg::DownloadDone {
                    manga: job.manga.clone(),
                    chapter: job.chapter.clone(),
                    result,
                    canceled: was_canceled,
                });
                ctx2.request_repaint();
            });
        }
    }

    /// Stops every active download (workers check their flag between pages / chunks) and drops
    /// the queue.
    fn cancel_downloads(&mut self) {
        for flag in self.download_active.values() {
            flag.store(true, Ordering::Relaxed);
        }
        self.download_queue.clear();
    }

    /// Cancels one running chapter download; the remaining active jobs and the queue continue.
    fn cancel_download(&mut self, key: &(String, String)) {
        if let Some(flag) = self.download_active.get(key) {
            flag.store(true, Ordering::Relaxed);
        }
    }

    fn batch_download_dialog(&mut self, ctx: &egui::Context, manga_idx: usize, pal: &Palette) {
        let plan = self.batch_download_plan(manga_idx);
        let remaining = plan.len();
        let resume_idx = self.batch_resume_chapter_index(manga_idx);
        let starts_after_read =
            resume_idx > 0 && plan.first().is_some_and(|&idx| idx >= resume_idx);
        let next_chapter = plan.first().and_then(|&chapter_idx| {
            self.mangas
                .get(manga_idx)?
                .chapters
                .as_ref()?
                .get(chapter_idx)
                .map(|chapter| chapter.name.clone())
        });
        let title = self
            .mangas
            .get(manga_idx)
            .map(|manga| manga.name.clone())
            .unwrap_or_default();
        let active_limit = self
            .settings
            .download_concurrency
            .clamp(1, settings::MAX_DOWNLOAD_CONCURRENCY);
        let confirm_choice = self
            .batch_confirm
            .as_ref()
            .filter(|(idx, _)| *idx == manga_idx)
            .map(|(_, limit)| *limit);
        let mut close = false;
        let mut choose: Option<Option<usize>> = None;
        let mut start_now: Option<Option<usize>> = None;
        let mut back_to_choices = false;
        egui::Area::new(egui::Id::new("batch_dialog_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(ctx.screen_rect().min)
            .show(ctx, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(ctx.screen_rect().size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(150));
                if response.clicked() {
                    close = true;
                }
            });
        let card_w = 360.0_f32.min(ctx.screen_rect().width() - 32.0);
        egui::Area::new(egui::Id::new("batch_dialog_card"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(pal.surface_high)
                    .rounding(egui::Rounding::same(24.0))
                    .stroke(egui::Stroke::new(1.0, pal.outline_variant))
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 8.0),
                        blur: 28.0,
                        spread: 0.0,
                        color: egui::Color32::from_black_alpha(140),
                    })
                    .inner_margin(egui::Margin::same(22.0))
                    .show(ui, |ui| {
                        ui.set_width(card_w - 44.0);
                        ui.label(
                            egui::RichText::new(if confirm_choice.is_some() {
                                crate::i18n::t("İndirmeyi onayla")
                            } else {
                                crate::i18n::t("Toplu indirme")
                            })
                            .font(ui_theme::font_bold(20.0))
                            .color(pal.on_surface),
                        );
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&title)
                                    .font(ui_theme::font_medium(13.5))
                                    .color(pal.primary),
                            )
                            .truncate(),
                        );
                        ui.add_space(6.0);
                        if let Some(selected_limit) = confirm_choice {
                            let take = plan.len().min(selected_limit.unwrap_or(usize::MAX));
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(crate::trf!("Seçim: {take} bölüm. Bu {take} bölüm kuyruğa alınacak; aynı anda en fazla {active_limit} bölüm indirilecek (Ayarlar > Aynı anda indirilecek bölüm sayısı).", "Selection: {take} chapters. These {take} chapters will be queued; at most {active_limit} chapters will download at once (Settings > Simultaneous chapter downloads)."))
                                    .font(ui_theme::font_regular(13.0))
                                    .color(pal.on_surface_variant),
                                )
                                .wrap(),
                            );
                            if let Some(next_chapter) = &next_chapter {
                                ui.add_space(6.0);
                                let start_hint = if starts_after_read {
                                    crate::trf!("Okuduğunuz bölümler atlanır; sıradaki ilk bölüm: {next_chapter}", "Read chapters are skipped; first upcoming chapter: {next_chapter}")
                                } else {
                                    crate::trf!("İlk bölümden başlanır: {next_chapter}", "Starting from the first chapter: {next_chapter}")
                                };
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(start_hint)
                                            .font(ui_theme::font_medium(12.5))
                                            .color(pal.primary),
                                    )
                                    .wrap(),
                                );
                            }
                            ui.add_space(14.0);
                            ui.horizontal(|ui| {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui_theme::m3_button(
                                            ui,
                                            pal,
                                            ButtonKind::Filled,
                                            crate::i18n::t("İndirmeyi başlat"),
                                            Some(Icon::Download),
                                            take > 0,
                                        )
                                        .clicked()
                                        {
                                            start_now = Some(selected_limit);
                                        }
                                        ui.add_space(6.0);
                                        if ui_theme::m3_button(
                                            ui,
                                            pal,
                                            ButtonKind::Tonal,
                                            crate::i18n::t("Vazgeç"),
                                            None,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            close = true;
                                        }
                                        ui.add_space(6.0);
                                        if ui_theme::m3_button(
                                            ui,
                                            pal,
                                            ButtonKind::Text,
                                            crate::i18n::t("Geri"),
                                            None,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            back_to_choices = true;
                                        }
                                    },
                                );
                            });
                        } else {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(if remaining > 0 {
                                        crate::trf!("İndirilebilecek {remaining} bölüm var. Kaç bölüm indirilsin?", "{remaining} chapters can be downloaded. How many should be downloaded?")
                                    } else {
                                        crate::i18n::t("İndirilebilecek yeni bölüm yok.").to_string()
                                    })
                                    .font(ui_theme::font_regular(13.0))
                                    .color(pal.on_surface_variant),
                                )
                                .wrap(),
                            );
                            if let Some(next_chapter) = &next_chapter {
                                ui.add_space(6.0);
                                let start_hint = if starts_after_read {
                                    crate::trf!("Okuduğunuz bölümler atlanır; sıradaki ilk bölüm: {next_chapter}", "Read chapters are skipped; first upcoming chapter: {next_chapter}")
                                } else {
                                    crate::trf!("İlk bölümden başlanır: {next_chapter}", "Starting from the first chapter: {next_chapter}")
                                };
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(start_hint)
                                            .font(ui_theme::font_medium(12.5))
                                            .color(pal.primary),
                                    )
                                    .wrap(),
                                );
                            }
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new(crate::trf!("Aynı anda en fazla {active_limit} bölüm indirilir (Ayarlar'dan değiştirilir).", "At most {active_limit} chapters download at once (change in Settings)."))
                                .font(ui_theme::font_regular(12.0))
                                .color(pal.on_surface_variant),
                            );
                            ui.add_space(12.0);
                            for (label, limit) in [
                                (crate::i18n::t("İlk 5 bölüm"), Some(5usize)),
                                (crate::i18n::t("İlk 10 bölüm"), Some(10usize)),
                                (crate::i18n::t("Tüm bölümler"), None),
                            ] {
                                let enabled = remaining > 0;
                                let text = match limit {
                                    Some(n) => {
                                        if remaining > 0 {
                                            format!("{label} ({})", n.min(remaining))
                                        } else {
                                            label.to_string()
                                        }
                                    }
                                    None => {
                                        if remaining > 0 {
                                            format!("{label} ({remaining})")
                                        } else {
                                            label.to_string()
                                        }
                                    }
                                };
                                if dialog_option_button(ui, pal, &text, Some(Icon::Download), enabled) {
                                    choose = Some(limit);
                                }
                                ui.add_space(6.0);
                            }
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui_theme::m3_button(
                                            ui,
                                            pal,
                                            ButtonKind::Tonal,
                                            crate::i18n::t("İptal"),
                                            None,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            close = true;
                                        }
                                    },
                                );
                            });
                        }
                    });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if let Some(limit) = choose {
            // Explicit confirmation so a batch choice never starts downloading many chapters
            // from a single accidental click.
            self.batch_confirm = Some((manga_idx, limit));
        }
        if back_to_choices {
            self.batch_confirm = None;
        }
        if let Some(limit) = start_now {
            self.enqueue_batch_downloads(manga_idx, limit);
            self.batch_confirm = None;
            close = true;
        }
        if close {
            self.batch_dialog = None;
            self.batch_confirm = None;
        }
    }

    #[cfg(translation)]
    fn translation_delete_dialog(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some((path, title)) = self.translation_delete_confirm.clone() else {
            return;
        };
        let mut close = false;
        let mut confirmed = false;
        egui::Area::new(egui::Id::new("translation_delete_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(ctx.screen_rect().min)
            .show(ctx, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(ctx.screen_rect().size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(150));
                if response.clicked() {
                    close = true;
                }
            });
        let card_w = 390.0_f32.min(ctx.screen_rect().width() - 32.0);
        egui::Area::new(egui::Id::new("translation_delete_card"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(pal.surface_high)
                    .rounding(egui::Rounding::same(24.0))
                    .stroke(egui::Stroke::new(1.0, pal.outline_variant))
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 8.0),
                        blur: 28.0,
                        spread: 0.0,
                        color: egui::Color32::from_black_alpha(140),
                    })
                    .inner_margin(egui::Margin::same(22.0))
                    .show(ui, |ui| {
                        ui.set_width(card_w - 44.0);
                        ui.label(
                            egui::RichText::new(crate::trf!("Çeviriyi sil", "Delete translation"))
                                .font(ui_theme::font_bold(19.0))
                                .color(pal.on_surface),
                        );
                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(crate::trf!(
                                    "\"{}\" için kaydedilmiş tüm çeviriler silinsin mi? Bu işlem geri alınamaz.",
                                    "Delete all saved translations for \"{}\"? This cannot be undone.",
                                    title
                                ))
                                .font(ui_theme::font_regular(13.5))
                                .color(pal.on_surface_variant),
                            )
                            .wrap(),
                        );
                        ui.add_space(18.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui_theme::m3_button(
                                        ui,
                                        pal,
                                        ButtonKind::Error,
                                        &crate::trf!("Sil", "Delete"),
                                        Some(Icon::Trash),
                                        true,
                                    )
                                    .clicked()
                                    {
                                        confirmed = true;
                                    }
                                    ui.add_space(6.0);
                                    if ui_theme::m3_button(
                                        ui,
                                        pal,
                                        ButtonKind::Tonal,
                                        &crate::trf!("Vazgeç", "Cancel"),
                                        None,
                                        true,
                                    )
                                    .clicked()
                                    {
                                        close = true;
                                    }
                                },
                            );
                        });
                    });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if confirmed {
            self.translation_delete_confirm = None;
            self.delete_chapter_translations(ctx, &path);
        } else if close {
            self.translation_delete_confirm = None;
        }
    }

    fn page_picker_dialog(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(chapter) = self.chapter() else {
            self.page_picker_open = false;
            return;
        };
        let total = chapter.pages.len();
        if total == 0 {
            self.page_picker_open = false;
            return;
        }
        let chapter_name = chapter.name.clone();
        let current = self.reader_current_page_index().min(total - 1);
        if self.page_picker_page >= total {
            self.page_picker_page = current;
        }
        let mut close = false;
        let mut jump: Option<usize> = None;
        egui::Area::new(egui::Id::new("page_picker_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(ctx.screen_rect().min)
            .show(ctx, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(ctx.screen_rect().size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(150));
                if response.clicked() {
                    close = true;
                }
            });
        let card_w = 380.0_f32.min(ctx.screen_rect().width() - 32.0);
        egui::Area::new(egui::Id::new("page_picker_card"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(pal.surface_high)
                    .rounding(egui::Rounding::same(24.0))
                    .stroke(egui::Stroke::new(1.0, pal.outline_variant))
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 8.0),
                        blur: 28.0,
                        spread: 0.0,
                        color: egui::Color32::from_black_alpha(140),
                    })
                    .inner_margin(egui::Margin::same(22.0))
                    .show(ui, |ui| {
                        ui.set_width(card_w - 44.0);
                        ui.label(
                            egui::RichText::new(crate::trf!("Sayfaya git", "Go to page"))
                                .font(ui_theme::font_bold(19.0))
                                .color(pal.on_surface),
                        );
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&chapter_name)
                                    .font(ui_theme::font_medium(13.5))
                                    .color(pal.primary),
                            )
                            .truncate(),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new(crate::trf!(
                                "Sayfa {} / {}",
                                "Page {} / {}",
                                current + 1,
                                total
                            ))
                            .font(ui_theme::font_regular(12.5))
                            .color(pal.on_surface_variant),
                        );
                        ui.add_space(10.0);
                        let mut target = self.page_picker_page.min(total - 1);
                        let previous = target;
                        ui.scope(|ui| {
                            ui.visuals_mut().widgets.inactive.bg_fill =
                                Palette::alpha(pal.on_surface_variant, 85);
                            ui.visuals_mut().widgets.hovered.bg_fill =
                                Palette::alpha(pal.on_surface_variant, 120);
                            ui.visuals_mut().widgets.active.bg_fill = pal.primary;
                            ui.spacing_mut().slider_width = (card_w - 44.0 - 16.0).max(120.0);
                            ui.add(
                                egui::Slider::new(&mut target, 0..=total - 1)
                                    .show_value(false)
                                    .trailing_fill(true),
                            );
                        });
                        if target != previous {
                            self.page_picker_page = target;
                            self.page_picker_input = (target + 1).to_string();
                        }
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if ui_theme::m3_button(
                                ui,
                                pal,
                                ButtonKind::Tonal,
                                &crate::trf!("İlk", "First"),
                                None,
                                total > 1,
                            )
                            .clicked()
                            {
                                jump = Some(0);
                            }
                            if ui_theme::m3_button(
                                ui,
                                pal,
                                ButtonKind::Tonal,
                                &crate::trf!("Son", "Last"),
                                None,
                                total > 1,
                            )
                            .clicked()
                            {
                                jump = Some(total - 1);
                            }
                            ui.add_space(4.0);
                            egui::Frame::none()
                                .fill(pal.surface_container)
                                .rounding(egui::Rounding::same(9.0))
                                .stroke(egui::Stroke::new(1.0, pal.outline_variant))
                                .inner_margin(egui::Margin::symmetric(9.0, 5.0))
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.page_picker_input)
                                            .frame(false)
                                            .desired_width(46.0)
                                            .hint_text(format!("1-{total}")),
                                    );
                                });
                            ui.label(
                                egui::RichText::new(format!("/ {total}"))
                                    .font(ui_theme::font_regular(12.5))
                                    .color(pal.on_surface_variant),
                            );
                        });
                        let parsed = self
                            .page_picker_input
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .filter(|&page| (1..=total).contains(&page));
                        if parsed.is_none() {
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(crate::trf!(
                                    "1 ile {} arasında bir sayfa girin.",
                                    "Enter a page between 1 and {}.",
                                    total
                                ))
                                .font(ui_theme::font_regular(11.5))
                                .color(pal.error),
                            );
                        }
                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui_theme::m3_button(
                                        ui,
                                        pal,
                                        ButtonKind::Filled,
                                        &crate::trf!("Git", "Go"),
                                        Some(Icon::ArrowRight),
                                        parsed.is_some(),
                                    )
                                    .clicked()
                                    {
                                        jump = parsed.map(|page| page - 1);
                                    }
                                    ui.add_space(6.0);
                                    if ui_theme::m3_button(
                                        ui,
                                        pal,
                                        ButtonKind::Tonal,
                                        &crate::trf!("Vazgeç", "Cancel"),
                                        None,
                                        true,
                                    )
                                    .clicked()
                                    {
                                        close = true;
                                    }
                                },
                            );
                        });
                    });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if jump.is_none()
            && !close
            && ctx.input(|i| i.key_pressed(egui::Key::Enter))
        {
            if let Ok(page) = self.page_picker_input.trim().parse::<usize>() {
                if (1..=total).contains(&page) {
                    jump = Some(page - 1);
                }
            }
        }
        if let Some(page) = jump {
            self.page_picker_open = false;
            self.jump_to_page(ctx, page);
        } else if close {
            self.page_picker_open = false;
        }
    }

    fn confirm_delete_dialog(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(confirm) = self.download_confirm.clone() else {
            return;
        };
        let (title, message, confirm_label) = match &confirm {
            DeleteConfirm::One(manga, chapter) => (
                crate::i18n::t("İndirilen bölümü sil").to_string(),
                crate::trf!("\"{manga}\" — {chapter} cihazdan silinsin mi?", "Delete \"{manga}\" — {chapter} from this device?"),
                crate::i18n::t("Sil"),
            ),
            DeleteConfirm::All => {
                let count = self.downloaded.len() + self.download_errors.len();
                (
                    crate::i18n::t("Tüm indirilenleri sil").to_string(),
                    crate::trf!("{count} kayıt silinsin mi? İndirilen CBZ dosyaları diskten kaldırılacak.", "Delete {count} entries? Downloaded CBZ files will be removed from disk."),
                    crate::i18n::t("Tümünü sil"),
                )
            }
            DeleteConfirm::Manga(manga) => {
                let count = self
                    .downloaded
                    .keys()
                    .filter(|(entry_manga, _)| entry_manga == manga)
                    .count();
                (
                    crate::i18n::t("İndirilen bölümleri sil").to_string(),
                    crate::trf!("\"{manga}\" için indirilen {count} bölüm cihazdan silinsin mi? CBZ dosyaları diskten kaldırılacak.", "Delete {count} downloaded chapters for \"{manga}\" from this device? CBZ files will be removed from disk."),
                    crate::i18n::t("Tümünü sil"),
                )
            }
        };
        let mut close = false;
        let mut confirmed = false;
        egui::Area::new(egui::Id::new("dl_confirm_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(ctx.screen_rect().min)
            .show(ctx, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(ctx.screen_rect().size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(150));
                if response.clicked() {
                    close = true;
                }
            });
        let card_w = 380.0_f32.min(ctx.screen_rect().width() - 32.0);
        egui::Area::new(egui::Id::new("dl_confirm_card"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(pal.surface_high)
                    .rounding(egui::Rounding::same(24.0))
                    .stroke(egui::Stroke::new(1.0, pal.outline_variant))
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 8.0),
                        blur: 28.0,
                        spread: 0.0,
                        color: egui::Color32::from_black_alpha(140),
                    })
                    .inner_margin(egui::Margin::same(22.0))
                    .show(ui, |ui| {
                        ui.set_width(card_w - 44.0);
                        ui.label(
                            egui::RichText::new(&title)
                                .font(ui_theme::font_bold(19.0))
                                .color(pal.on_surface),
                        );
                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&message)
                                    .font(ui_theme::font_regular(13.5))
                                    .color(pal.on_surface_variant),
                            )
                            .wrap(),
                        );
                        ui.add_space(18.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui_theme::m3_button(
                                        ui,
                                        pal,
                                        ButtonKind::Error,
                                        confirm_label,
                                        Some(Icon::Trash),
                                        true,
                                    )
                                    .clicked()
                                    {
                                        confirmed = true;
                                    }
                                    ui.add_space(6.0);
                                    if ui_theme::m3_button(
                                        ui,
                                        pal,
                                        ButtonKind::Tonal,
                                        crate::i18n::t("Vazgeç"),
                                        None,
                                        true,
                                    )
                                    .clicked()
                                    {
                                        close = true;
                                    }
                                },
                            );
                        });
                    });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if confirmed {
            match &confirm {
                DeleteConfirm::One(manga, chapter) => {
                    let key = (manga.clone(), chapter.clone());
                    self.delete_download(&key);
                }
                DeleteConfirm::All => {
                    let keys: Vec<(String, String)> = self.downloaded.keys().cloned().collect();
                    for key in keys {
                        self.delete_download(&key);
                    }
                    self.download_errors.clear();
                }
                DeleteConfirm::Manga(manga) => {
                    let keys: Vec<(String, String)> = self
                        .downloaded
                        .keys()
                        .filter(|(entry_manga, _)| entry_manga == manga)
                        .cloned()
                        .collect();
                    for key in keys {
                        self.delete_download(&key);
                    }
                    self.download_errors
                        .retain(|(entry_manga, _), _| entry_manga != manga);
                }
            }
            close = true;
        }
        if close {
            self.download_confirm = None;
        }
    }

    fn delete_download(&mut self, key: &(String, String)) {
        if let Some(path) = self.downloaded.remove(key) {
            #[cfg(translation)]
            self.forget_chapter_translations(&path);
            let _ = downloads::remove_download(&path);
        }
        self.download_errors.remove(key);
        if let Some(manga) = self
            .mangas
            .iter_mut()
            .find(|manga| manga.name == key.0 && manga.source_label == "İndirilenler")
        {
            if let Some(chapters) = manga.chapters.as_mut() {
                chapters.retain(|chapter| chapter.name != key.1);
            }
            manga.chapter_count = manga.chapters.as_ref().map_or(0, Vec::len);
        }
    }

    /// Builds an offline chapter list from the downloaded CBZ files of a manga.
    fn downloaded_chapters_for(&self, manga_name: &str) -> Vec<ChapterUi> {
        let mut chapters: Vec<ChapterUi> = self
            .downloaded
            .iter()
            .filter(|((manga, _), _)| manga == manga_name)
            .map(|((_, name), path)| {
                let (pages, error) = match local::list_pages(path) {
                    Ok(list) => (list.into_iter().map(PageRef::Local).collect(), None),
                    Err(error) => (Vec::new(), Some(error)),
                };
                ChapterUi {
                    path: path.clone(),
                    name: name.clone(),
                    pages,
                    error,
                    online_url: None,
                    online_memo: String::new(),
                    pages_loaded: true,
                    volume: None,
                    number: None,
                    number_value: -1.0,
                }
            })
            .collect();
        chapters.sort_by(|a, b| local::natural_cmp(&a.name, &b.name));
        chapters
    }

    /// Adds/updates the offline "İndirilenler" detail entry for a manga and returns
    /// `(manga_idx, chapter_idx)` for the requested chapter.
    fn downloaded_detail_entry(&mut self, manga_name: &str, chapter_name: &str) -> Option<(usize, usize)> {
        let chapters = self.downloaded_chapters_for(manga_name);
        if chapters.is_empty() {
            return None;
        }
        let target_chapter = chapters
            .iter()
            .position(|chapter| chapter.name == chapter_name)
            .unwrap_or(0);
        let manga_idx = if let Some(idx) = self.mangas.iter().position(|manga| {
            manga.name == manga_name
                && manga.path.as_os_str().is_empty()
                && manga.online_source.is_none()
                && manga.source_label == "İndirilenler"
        }) {
            let count = chapters.len();
            self.mangas[idx].chapters = Some(chapters);
            self.mangas[idx].chapter_count = count;
            idx
        } else {
            let count = chapters.len();
            let idx = self.mangas.len();
            self.mangas.push(MangaUi {
                name: manga_name.to_string(),
                path: PathBuf::new(),
                chapter_count: count,
                chapters: Some(chapters),
                online_source: None,
                online_url: None,
                author: String::new(),
                thumbnail: String::new(),
                description: String::new(),
                source_label: "İndirilenler".to_string(),
            });
            idx
        };
        Some((manga_idx, target_chapter))
    }

    fn open_downloaded_chapter(&mut self, ctx: &egui::Context, manga_name: &str, chapter_name: &str) {
        self.library_confirm = None;
        let Some((manga_idx, target_chapter)) = self.downloaded_detail_entry(manga_name, chapter_name) else {
            return;
        };
        self.selected_manga = Some(manga_idx);
        self.selected_chapter = None;
        self.reader_open = false;
        self.current = None;
        self.current_key = None;
        self.page_error = None;
        self.page_loading = false;
        let page = self
            .progress
            .last_for(manga_name)
            .and_then(|(chapter, page)| {
                if chapter == chapter_name {
                    Some(page)
                } else {
                    None
                }
            })
            .unwrap_or(0);
        self.open_chapter(ctx, target_chapter, page);
    }

    /// Fetches the chapter list of an online manga (e.g. opened from the library) once; shows a
    /// clear error when its source is no longer installed or has no URL.
    fn ensure_online_chapters(&mut self, ctx: &egui::Context, manga_idx: usize) {
        let Some(manga) = self.mangas.get(manga_idx) else {
            return;
        };
        if manga.chapters.is_some() || manga.online_source.is_none() {
            return;
        }
        if self.online_loading_chapters == Some(manga_idx) {
            return;
        }
        let source_id = manga.online_source.clone().unwrap_or_default();
        let online_url = manga.online_url.clone().unwrap_or_default();
        let title = manga.name.clone();
        let source_label = manga.source_label.clone();
        if online_url.is_empty() {
            if let Some(manga) = self.mangas.get_mut(manga_idx) {
                manga.chapters = Some(Vec::new());
                manga.chapter_count = 0;
            }
            self.page_error = Some(crate::i18n::t("Bu manga için kaynak adresi yok.").to_string());
            return;
        }
        let Some(source) = self
            .online_sources
            .iter()
            .find(|source| source.id == source_id)
            .cloned()
        else {
            if let Some(manga) = self.mangas.get_mut(manga_idx) {
                manga.chapters = Some(Vec::new());
                manga.chapter_count = 0;
            }
            self.page_error = Some(crate::trf!("'{source_label}' kaynağı yüklü değil; bölümler alınamıyor.", "Source '{source_label}' is not installed; chapters cannot be loaded."));
            return;
        };
        self.fetch_online_chapters(ctx, manga_idx, source, online_url, title);
    }

    fn fetch_online_chapters(
        &mut self,
        ctx: &egui::Context,
        manga_idx: usize,
        source: OnlineSource,
        url: String,
        title: String,
    ) {
        self.online_loading_chapters = Some(manga_idx);
        let tx = self.ext_tx.clone();
        let ctx2 = ctx.clone();
        thread::spawn(move || {
            let chapters = online_chapters(&source, &url, &title);
            let _ = tx.send(ExtMsg::ChaptersDone {
                manga_idx,
                result: chapters,
            });
            ctx2.request_repaint();
        });
    }

    fn open_online_manga(&mut self, ctx: &egui::Context, result: &SearchResult) {
        let Some(source_idx) = self.online_source else {
            return;
        };
        let Some(source) = self.online_sources.get(source_idx).cloned() else {
            return;
        };
        self.library_confirm = None;
        // Reuse an already known manga entry (library or previous search session) so the same
        // online manga never appears twice in the library grid.
        let existing = self.mangas.iter().position(|manga| {
            manga.online_source.as_deref() == Some(source.id.as_str())
                && manga.online_url.as_deref() == Some(result.url.as_str())
        });
        let manga_idx = if let Some(idx) = existing {
            let manga = &mut self.mangas[idx];
            manga.name = result.title.clone();
            manga.chapter_count = 0;
            manga.chapters = None;
            manga.author = result.author.clone();
            manga.thumbnail = result.thumbnail.clone();
            manga.description = source.description.clone();
            manga.source_label = source.name.clone();
            idx
        } else {
            let idx = self.mangas.len();
            self.mangas.push(MangaUi {
                name: result.title.clone(),
                path: PathBuf::new(),
                chapter_count: 0,
                chapters: None,
                online_source: Some(source.id.clone()),
                online_url: Some(result.url.clone()),
                author: result.author.clone(),
                thumbnail: result.thumbnail.clone(),
                description: source.description.clone(),
                source_label: source.name.clone(),
            });
            idx
        };
        if let Some(entry) = self.online_library.get_mut(&result.title) {
            if entry.source_id == source.id && entry.online_url == result.url {
                entry.author = result.author.clone();
                entry.thumbnail = result.thumbnail.clone();
                entry.description = source.description.clone();
                entry.source_label = source.name.clone();
                save_online_library(&self.online_library);
            }
        }
        self.selected_manga = Some(manga_idx);
        self.selected_chapter = None;
        self.reader_open = false;
        self.current = None;
        self.current_key = None;
        self.page_error = None;
        self.page_loading = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
            "{} | Mikeyomi",
            result.title
        )));
        self.fetch_online_chapters(ctx, manga_idx, source, result.url.clone(), result.title.clone());
    }

    /// Opens an History entry at the saved chapter/page. Works for local library manga, downloaded
    /// chapters and online manga (re-fetching chapters through the saved source when needed).
    fn resume_history_entry(
        &mut self,
        ctx: &egui::Context,
        manga_name: &str,
        chapter_name: &str,
        page: usize,
    ) {
        self.history_error = None;
        // Local library manga already scanned into the library.
        if let Some(idx) = self.mangas.iter().position(|manga| {
            manga.name == manga_name
                && manga.online_source.is_none()
                && !manga.path.as_os_str().is_empty()
        }) {
            self.open_manga(ctx, idx);
            if let Some(chapter_idx) = self.mangas[idx]
                .chapters
                .as_ref()
                .and_then(|list| list.iter().position(|chapter| chapter.name == chapter_name))
            {
                self.open_chapter(ctx, chapter_idx, page);
            } else {
                self.page_error = Some(crate::trf!("Bölüm bulunamadı: {chapter_name}", "Chapter not found: {chapter_name}"));
            }
            return;
        }
        // Online manga already loaded in this session (library entry or earlier fetch) first, so a
        // downloaded chapter still opens inside the full chapter list.
        if let Some(idx) = self
            .mangas
            .iter()
            .position(|manga| manga.name == manga_name && manga.online_source.is_some())
        {
            if let Some(chapter_idx) = self.mangas[idx]
                .chapters
                .as_ref()
                .and_then(|list| list.iter().position(|chapter| chapter.name == chapter_name))
            {
                self.selected_manga = Some(idx);
                self.selected_chapter = None;
                self.reader_open = false;
                self.current = None;
                self.current_key = None;
                self.page_error = None;
                self.page_loading = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                    "{manga_name} | Mikeyomi"
                )));
                self.open_chapter(ctx, chapter_idx, page);
                return;
            }
            if self.mangas[idx].chapters.is_none() {
                let source_id = self.mangas[idx].online_source.clone().unwrap_or_default();
                let online_url = self.mangas[idx].online_url.clone().unwrap_or_default();
                if let Some(source) = self
                    .online_sources
                    .iter()
                    .find(|source| source.id == source_id)
                    .cloned()
                {
                    self.selected_manga = Some(idx);
                    self.selected_chapter = None;
                    self.reader_open = false;
                    self.current = None;
                    self.current_key = None;
                    self.page_error = None;
                    self.page_loading = false;
                    self.pending_history_open =
                        Some((idx, chapter_name.to_string(), page));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                        "{manga_name} | Mikeyomi"
                    )));
                    self.fetch_online_chapters(
                        ctx,
                        idx,
                        source,
                        online_url,
                        manga_name.to_string(),
                    );
                    return;
                }
            }
        }
        // Downloaded chapter (offline CBZ) for this manga when no online entry is open.
        if self
            .downloaded
            .contains_key(&(manga_name.to_string(), chapter_name.to_string()))
        {
            self.open_downloaded_chapter(ctx, manga_name, chapter_name);
            return;
        }
        // Online manga from persisted history metadata.
        let Some(meta) = self.history_meta.get(manga_name).cloned() else {
            self.history_error = Some(crate::trf!("Bu manga için kaynak bilgisi yok: {manga_name}", "No source information for this manga: {manga_name}"));
            return;
        };
        let Some(source) = self
            .online_sources
            .iter()
            .find(|source| source.id == meta.source_id)
            .cloned()
        else {
            self.history_error = Some(crate::trf!("'{}' kaynağı yüklü değil; bu manga şu an açılamıyor.", "Source '{}' is not installed; this manga cannot be opened right now.", meta.source_label
            ));
            return;
        };
        let idx = self.mangas.len();
        self.mangas.push(MangaUi {
            name: manga_name.to_string(),
            path: PathBuf::new(),
            chapter_count: 0,
            chapters: None,
            online_source: Some(meta.source_id.clone()),
            online_url: Some(meta.online_url.clone()),
            author: meta.author.clone(),
            thumbnail: meta.thumbnail.clone(),
            description: meta.description.clone(),
            source_label: meta.source_label.clone(),
        });
        self.selected_manga = Some(idx);
        self.selected_chapter = None;
        self.reader_open = false;
        self.current = None;
        self.current_key = None;
        self.page_error = None;
        self.page_loading = false;
        self.pending_history_open = Some((idx, chapter_name.to_string(), page));
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
            "{manga_name} | Mikeyomi"
        )));
        self.fetch_online_chapters(
            ctx,
            idx,
            source,
            meta.online_url.clone(),
            manga_name.to_string(),
        );
    }

    fn history_confirm_dialog(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(confirm) = self.history_confirm.clone() else {
            return;
        };
        use desktop::tr;
        let mut choice = confirm.clone();
        let title = match &confirm {
            HistoryDelete::All => crate::i18n::t("Tüm geçmişi sil"),
            _ => tr("Okuma kaydını sil", "Remove reading activity"),
        };
        let mut close = false;
        let mut confirmed = false;
        egui::Area::new(egui::Id::new("hist_confirm_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(ctx.screen_rect().min)
            .show(ctx, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(ctx.screen_rect().size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(150));
                if response.clicked() {
                    close = true;
                }
            });
        let card_w = 492.0_f32.min(ctx.screen_rect().width() - 32.0);
        egui::Area::new(egui::Id::new("hist_confirm_card"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(pal.surface_high)
                    .rounding(egui::Rounding::same(24.0))
                    .stroke(egui::Stroke::new(1.0, pal.outline_variant))
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 8.0),
                        blur: 28.0,
                        spread: 0.0,
                        color: egui::Color32::from_black_alpha(140),
                    })
                    .inner_margin(egui::Margin::same(22.0))
                    .show(ui, |ui| {
                        ui.set_width(card_w - 44.0);
                        ui.label(
                            egui::RichText::new(title)
                                .font(ui_theme::font_bold(19.0))
                                .color(pal.on_surface),
                        );
                        ui.add_space(8.0);
                        let confirm_label = match &confirm {
                            HistoryDelete::All => {
                                let count = self.progress.entries.len();
                                ui.label(crate::trf!("{count} okuma kaydı silinecek. Kitaplık ve indirilenler kalır.", "Delete all {count} reading records and saved history details? Library entries and downloads stay."));
                                crate::i18n::t("Tümünü sil")
                            }
                            HistoryDelete::One(name,chapter) | HistoryDelete::Series(name,chapter,_) => {
                                ui.label(egui::RichText::new(name).font(ui_theme::font_medium(15.)).color(pal.primary));
                                ui.add_space(6.);
                                let mut scope = match confirm { HistoryDelete::One(..) => 0, HistoryDelete::Series(_,_,false) => 1, _=>2 };
                                let count = self.progress.entries.keys().filter(|(m,_)| m==name).count();
                                ui.spacing_mut().item_spacing.y = 8.;
                                ui.spacing_mut().interact_size.y = 23.;
                                let widgets = &mut ui.visuals_mut().widgets;
                                for state in [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active] {
                                    state.bg_stroke = egui::Stroke::new(1.4, pal.on_surface_variant);
                                    state.fg_stroke.color = pal.primary;
                                }
                                ui.radio_value(&mut scope,0,crate::trf!("Yalnız bu bölüm · {chapter}", "This chapter only · {chapter}"));
                                ui.radio_value(&mut scope,1,crate::trf!("Bu serinin geçmişi ({count})","All history for this series ({count})"));
                                ui.radio_value(&mut scope,2,tr("Bu seriyi unut","Forget this series"));
                                choice = if scope == 0 {HistoryDelete::One(name.clone(),chapter.clone())}
                                    else { HistoryDelete::Series(name.clone(),chapter.clone(),scope==2) };
                                ui.add_space(8.);
                                if scope==2 {
                                    let n=self.downloaded.keys().filter(|(m,_)| m==name).count();
                                    ui.colored_label(pal.error, crate::trf!("Geçmiş, çevrimiçi kitaplık kaydı, kapak, geçici veriler ve bu klasördeki indirilen bölümler ({n}) silinir.", "Deletes history, the online library entry, cached cover, partial downloads and all downloaded chapters with this title in the current folder ({n})."));
                                    ui.label(tr("Yerel kitaplar ve diğer klasörler korunur.","Original local books and other folders stay untouched."));
                                    tr("Seriyi unut","Forget series")
                                } else {
                                    ui.label(tr("Okuma ilerlemesi silinir. Kitaplık ve indirilenler kalır.","Removes saved progress. Library entries and downloads stay."));
                                    crate::i18n::t("Sil")
                                }
                            }
                        };
                        if let Some(error)=&self.history_error {ui.colored_label(pal.error,error);}
                        ui.add_space(18.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui_theme::m3_button(
                                        ui,
                                        pal,
                                        ButtonKind::Error,
                                        confirm_label,
                                        Some(Icon::Trash),
                                        true,
                                    )
                                    .clicked()
                                    {
                                        confirmed = true;
                                    }
                                    ui.add_space(6.0);
                                    if ui_theme::m3_button(
                                        ui,
                                        pal,
                                        ButtonKind::Tonal,
                                        crate::i18n::t("Vazgeç"),
                                        None,
                                        true,
                                    )
                                    .clicked()
                                    {
                                        close = true;
                                    }
                                },
                            );
                        });
                    });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if confirmed {
            self.history_error = self.erase_history(&choice).err();
            close = self.history_error.is_none();
        }
        self.history_confirm = if close {None} else {Some(choice)};
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        #[cfg(translation)]
        if ctx.input(|i| i.key_pressed(egui::Key::Space)) && self.zoom.space() {
            return;
        }
        if ctx.memory(|m| m.focused()).is_some() {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.desktop.reader_settings_open {
                self.desktop.reader_settings_open = false;
            } else {
                self.reader_open = false;
            }
            return;
        }
        let (next_ch, prev_ch) = ctx.input(|i| {
            (
                self.settings
                    .key_bindings
                    .any_pressed_once(i, BindAction::NextChapter),
                self.settings
                    .key_bindings
                    .any_pressed_once(i, BindAction::PrevChapter),
            )
        });
        if next_ch {
            self.jump_chapter(ctx, 1);
        }
        if prev_ch {
            self.jump_chapter(ctx, -1);
        }
        if self.reading_mode == ReadingMode::Webtoon {
            // Scroll-up/down keys are applied continuously inside the webtoon ScrollArea.
            let (zoom_in, zoom_out, zoom_factor) = ctx.input(|i| {
                (
                    i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals),
                    i.key_pressed(egui::Key::Minus),
                    i.zoom_delta(),
                )
            });
            if zoom_in {
                self.webtoon_zoom_by(WEBTOON_ZOOM_STEP);
            }
            if zoom_out {
                self.webtoon_zoom_by(-WEBTOON_ZOOM_STEP);
            }
            if (zoom_factor - 1.0).abs() > 0.001 {
                self.webtoon_zoom_factor(zoom_factor);
            }
            return;
        }
        let bindings = self.settings.key_bindings.clone();
        let (
            right,
            left,
            pgdn,
            pgup,
            space,
            home,
            end,
            fit,
            scroll_down_pressed,
            scroll_up_pressed,
        ) = ctx.input(|i| {
            let free = |key: egui::Key| !bindings.owns_key(key);
            (
                i.key_pressed(egui::Key::ArrowRight) && free(egui::Key::ArrowRight),
                i.key_pressed(egui::Key::ArrowLeft) && free(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::PageDown) && free(egui::Key::PageDown),
                i.key_pressed(egui::Key::PageUp) && free(egui::Key::PageUp),
                i.key_pressed(egui::Key::Space) && free(egui::Key::Space),
                i.key_pressed(egui::Key::Home) && free(egui::Key::Home),
                i.key_pressed(egui::Key::End) && free(egui::Key::End),
                i.key_pressed(egui::Key::F) && free(egui::Key::F),
                bindings.any_pressed_once(i, BindAction::ScrollDown),
                bindings.any_pressed_once(i, BindAction::ScrollUp),
            )
        });
        let rtl = self.reading_mode == ReadingMode::Rtl;
        let page_next = if rtl {
            left || pgdn || space
        } else {
            right || pgdn || space
        };
        let page_prev = if rtl { right || pgup } else { left || pgup };
        // In fit-width mode the scroll keys scroll the page smoothly (handled in the view);
        // otherwise they turn pages like PageDown/PageUp.
        let next_key = if self.fit_width {
            page_next
        } else {
            page_next || scroll_down_pressed
        };
        let prev_key = if self.fit_width {
            page_prev
        } else {
            page_prev || scroll_up_pressed
        };
        if next_key {
            self.next_page(ctx);
        }
        if prev_key {
            self.prev_page(ctx);
        }
        if home {
            self.show_page(ctx, 0);
        }
        if end {
            let last = self
                .chapter()
                .map_or(0, |c| c.pages.len().saturating_sub(1));
            self.show_page(ctx, last);
        }
        if fit {
            self.fit_width = !self.fit_width;
        self.settings.fit_width = self.fit_width;
        self.settings.save();
        }
    }

    // ==================================================================== Mikeyomi UI helpers

    fn pal(&self) -> Palette {
        desktop::palette(&self.settings)
    }

    fn show_bottom_nav(&self) -> bool {
        if self.selected_manga.is_some() {
            return false;
        }
        match self.tab {
            Tab::Library | Tab::Updates | Tab::History => true,
            Tab::Browse => self.online_source.is_none() && !self.browse_extensions_open,
            Tab::More => self.more_page == MorePage::Root,
        }
    }

    fn manga_cover_key(&self, manga_idx: usize) -> Option<String> {
        let manga = self.mangas.get(manga_idx)?;
        if !manga.thumbnail.is_empty() {
            return Some(format!(
                "url:{}",
                apk_bridge::normalize_cover_url(&manga.thumbnail)
            ));
        }
        if !manga.path.as_os_str().is_empty() {
            // The worker checks explicit cover files before extracting a page.
            return Some(format!("localcover:{}", manga.path.to_string_lossy()));
        }
        None
    }

    fn manga_cover_tint(&self, manga_idx: usize) -> Option<egui::Color32> {
        let key = self.manga_cover_key(manga_idx)?;
        self.cover_textures.get(&key)?.tint
    }

    fn cover_texture(&mut self, ctx: &egui::Context, manga_idx: usize) -> Option<egui::TextureHandle> {
        self.cover_for_key(ctx, self.manga_cover_key(manga_idx)?)
    }

    fn url_cover(&mut self, ctx: &egui::Context, url: &str) -> Option<egui::TextureHandle> {
        let url = apk_bridge::normalize_cover_url(url);
        if url.is_empty() {
            return None;
        }
        self.cover_for_key(ctx, format!("url:{url}"))
    }

    fn cover_for_key(&mut self, ctx: &egui::Context, key: String) -> Option<egui::TextureHandle> {
        if let Some(cover) = self.cover_textures.get_mut(&key) {
            cover.last_used = ctx.cumulative_pass_nr();
            return Some(cover.texture.clone());
        }
        if self.cover_pending.contains(&key) {
            return None;
        }
        if let Some(&failed_at) = self.cover_failed.get(&key) {
            let elapsed = now_ms().saturating_sub(failed_at);
            if elapsed < COVER_RETRY_AFTER_MS {
                ctx.request_repaint_after(std::time::Duration::from_millis(
                    COVER_RETRY_AFTER_MS - elapsed + 50,
                ));
                return None;
            }
            self.cover_failed.remove(&key);
        }
        if self.cover_pending.len() >= COVER_LOAD_LIMIT {
            return None;
        }
        self.cover_pending.insert(key.clone());
        let tx = self.ext_tx.clone();
        let ctx2 = ctx.clone();
        thread::spawn(move || {
            let result = load_cover(&key);
            let _ = tx.send(ExtMsg::CoverLoaded { key, result });
            ctx2.request_repaint();
        });
        None
    }

    /// Returns the extension's cached icon texture, or starts an asynchronous fetch/disk-cache
    /// load and returns None until it is ready. Icons are keyed by package name and cached under
    /// `%LOCALAPPDATA%\mikeyomi\icons`.
    fn extension_icon_texture(
        &mut self,
        ctx: &egui::Context,
        pkg: &str,
        icon_url: Option<&str>,
    ) -> Option<egui::TextureHandle> {
        if let Some(texture) = self.extension_icon_textures.get(pkg) {
            return Some(texture.clone());
        }
        let url = icon_url
            .map(str::trim)
            .filter(|url| !url.is_empty())
            .map(str::to_string)
            .or_else(|| self.extension_icon_urls.get(pkg).cloned());
        if self.extension_icon_pending.contains(pkg) {
            return None;
        }
        if let Some(&failed_at) = self.extension_icon_failed.get(pkg) {
            let elapsed = now_ms().saturating_sub(failed_at);
            if elapsed < EXTENSION_ICON_RETRY_AFTER_MS {
                ctx.request_repaint_after(std::time::Duration::from_millis(
                    EXTENSION_ICON_RETRY_AFTER_MS - elapsed + 50,
                ));
                return None;
            }
            self.extension_icon_failed.remove(pkg);
        }
        self.extension_icon_pending.insert(pkg.to_string());
        let tx = self.ext_tx.clone();
        let ctx2 = ctx.clone();
        let pkg_owned = pkg.to_string();
        thread::spawn(move || {
            let cache = extension_icon_cache_path(&pkg_owned);
            let cached = cache
                .as_ref()
                .and_then(|path| fs::read(path).ok())
                .and_then(|bytes| decode_icon_bitmap(&bytes).ok());
            let result = match cached {
                Some(bitmap) => Ok(bitmap),
                None => {
                    // Installed packages carry their launcher icon under `res/`; extracting it
                    // locally works even with no repository configured. Uninstalled catalog
                    // entries fall back to the repository's iconUrl.
                    let local = installed_extension_icon_bytes(&pkg_owned);
                    let fetched = if local.is_some() {
                        None
                    } else if let Some(url) = url.as_deref() {
                        fetch_remote_cover_bytes(url).ok()
                    } else {
                        None
                    };
                    match local.or(fetched) {
                        Some(bytes) => decode_icon_bitmap(&bytes).map(|bitmap| {
                            if let Some(path) = &cache {
                                if let Some(parent) = path.parent() {
                                    let _ = fs::create_dir_all(parent);
                                }
                                let _ = fs::write(path, &bytes);
                            }
                            bitmap
                        }),
                        None => Err(match url {
                            Some(url) => format!("extension icon unavailable: {url}"),
                            None => "extension icon not found in installed package".to_string(),
                        }),
                    }
                }
            };
            let _ = tx.send(ExtMsg::ExtensionIconLoaded {
                pkg: pkg_owned,
                result,
            });
            ctx2.request_repaint();
        });
        None
    }

    /// Cover for a catalog result. When the extension omitted the thumbnail (site markup drift),
    /// lazily extracts it from the manga's detail page and caches it for this source + URL.
    fn result_cover(
        &mut self,
        ctx: &egui::Context,
        source_idx: usize,
        result: &SearchResult,
    ) -> Option<egui::TextureHandle> {
        let direct = apk_bridge::normalize_cover_url(&result.thumbnail);
        if !direct.is_empty() {
            return self.url_cover(ctx, &direct);
        }
        let source = self.online_sources.get(source_idx)?.clone();
        let OnlineSourceKind::Apk { jar, index, .. } = source.kind else {
            return None;
        };
        let key = cover_lookup_key(&source.id, &result.url);
        if let Some(url) = self.online_cover_resolved.get(&key).cloned() {
            return self.url_cover(ctx, &url);
        }
        if self.online_cover_pending.contains(&key) {
            return None;
        }
        if let Some(&failed_at) = self.online_cover_failed.get(&key) {
            let elapsed = now_ms().saturating_sub(failed_at);
            if elapsed < MISSING_COVER_RETRY_AFTER_MS {
                ctx.request_repaint_after(std::time::Duration::from_millis(
                    MISSING_COVER_RETRY_AFTER_MS - elapsed + 50,
                ));
                return None;
            }
            self.online_cover_failed.remove(&key);
        }
        if self.online_cover_pending.len() >= COVER_LOAD_LIMIT {
            return None;
        }
        self.online_cover_pending.insert(key);
        let tx = self.ext_tx.clone();
        let ctx2 = ctx.clone();
        let source_id = source.id.clone();
        let manga_url = result.url.clone();
        thread::spawn(move || {
            let result = apk_bridge::manga_cover(&jar, index, &manga_url);
            let _ = tx.send(ExtMsg::ResultCover {
                source_id,
                manga_url,
                result,
            });
            ctx2.request_repaint();
        });
        None
    }

    // ==================================================================== bottom navigation

    fn bottom_nav_ui(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let items = [
            (Tab::Library, Icon::MenuBook, crate::i18n::t("Kütüphane")),
            (Tab::Updates, Icon::Updates, crate::i18n::t("Güncellemeler")),
            (Tab::History, Icon::History, crate::i18n::t("Geçmiş")),
            (Tab::Browse, Icon::Explore, crate::i18n::t("Göz At")),
            (Tab::More, Icon::More, crate::i18n::t("Daha Fazla")),
        ];
        let pending_updates = self.pending_update_count();
        let panel_rect = ui.max_rect();
        ui_theme::paint_hairline(
            ui.painter(),
            panel_rect.left_top(),
            panel_rect.right_top(),
            pal,
        );
        let width = ui.available_width();
        let item_w = width / items.len() as f32;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            for (tab, icon, label) in items {
                let (rect, response) = ui.allocate_exact_size(
                    egui::vec2(item_w, 76.0),
                    egui::Sense::click(),
                );
                let selected = self.tab == tab;
                let hovered = response.hovered();
                let pill = egui::Rect::from_center_size(
                    egui::pos2(rect.center().x, rect.top() + 22.0),
                    egui::vec2(64.0, 32.0),
                );
                if selected {
                    ui.painter().rect_filled(
                        pill.expand(3.0),
                        egui::Rounding::same(19.0),
                        egui::Color32::from_rgba_unmultiplied(
                            pal.primary.r(),
                            pal.primary.g(),
                            pal.primary.b(),
                            22,
                        ),
                    );
                    ui.painter().rect_filled(
                        pill,
                        egui::Rounding::same(16.0),
                        pal.secondary_container,
                    );
                } else if hovered {
                    ui.painter().rect_filled(
                        pill,
                        egui::Rounding::same(16.0),
                        pal.surface_high,
                    );
                }
                let icon_color = if selected {
                    pal.on_secondary_container
                } else if hovered {
                    pal.on_surface
                } else {
                    pal.on_surface_variant
                };
                ui_theme::paint_icon(
                    ui.painter(),
                    egui::Rect::from_center_size(pill.center(), egui::vec2(24.0, 24.0)),
                    icon,
                    icon_color,
                    1.95,
                );
                if tab == Tab::Updates && pending_updates > 0 {
                    let text = if pending_updates > 99 {
                        "99+".to_string()
                    } else {
                        pending_updates.to_string()
                    };
                    let font = ui_theme::font_medium(10.0);
                    let tw = ui.ctx().fonts(|f| {
                        f.layout_no_wrap(text.clone(), font.clone(), pal.on_error)
                            .size()
                            .x
                    });
                    let bw = (tw + 10.0).max(18.0);
                    let brect = egui::Rect::from_center_size(
                        egui::pos2(pill.right() - 2.0, pill.top() + 4.0),
                        egui::vec2(bw, 18.0),
                    );
                    ui.painter().rect_filled(brect, egui::Rounding::same(9.0), pal.error);
                    ui.painter().text(
                        brect.center(),
                        egui::Align2::CENTER_CENTER,
                        text,
                        font,
                        pal.on_error,
                    );
                }
                ui.painter().text(
                    egui::pos2(rect.center().x, rect.bottom() - 15.0),
                    egui::Align2::CENTER_CENTER,
                    label,
                    ui_theme::font_medium(11.5),
                    if selected { pal.on_surface } else { pal.on_surface_variant },
                );
                if hovered {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if response.clicked() && self.tab != tab {
                    self.tab = tab;
                    if tab != Tab::More {
                        self.more_page = MorePage::Root;
                    }
                }
            }
        });
    }

    // ==================================================================== Library

    fn save_library_sort(&mut self) {
        self.settings.library_sort = match self.library_sort {
            LibrarySort::Alphabetical => settings::LibrarySortSetting::Alphabetical,
            LibrarySort::Chapters => settings::LibrarySortSetting::Chapters,
            LibrarySort::Recent => settings::LibrarySortSetting::Recent,
        };
        self.settings.save();
    }

    fn library_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.pal();
        let mut toggle_search = false;
        let mut cycle_sort = false;
        let mut refresh = false;
        let mut open_picker: Option<LocalPickerMode> = None;
        if !pal.desktop {
            screen_top_bar(ui, &pal, crate::i18n::t("Kütüphane"), false, |ui| {
                if ui_theme::icon_button(ui, &pal, Icon::Plus, crate::i18n::t("Yerel dosya ekle")).clicked() {
                    open_picker = Some(LocalPickerMode::File);
                }
                if ui_theme::icon_button(ui, &pal, Icon::Folder, crate::i18n::t("Klasör ekle")).clicked() {
                    open_picker = Some(LocalPickerMode::Folder);
                }
                if ui_theme::icon_button(ui, &pal, Icon::Refresh, crate::i18n::t("Kitaplığı yenile")).clicked() {
                    refresh = true;
                }
                if ui_theme::icon_button(ui, &pal, Icon::Sort, crate::i18n::t("Sıralamayı değiştir")).clicked() {
                    cycle_sort = true;
                }
                if ui_theme::icon_button(ui, &pal, Icon::Search, crate::i18n::t("Ara")).clicked() {
                    toggle_search = true;
                }
            });
        }
        if let Some(mode) = open_picker {
            self.open_local_picker(mode);
        }
        if refresh {
            self.reload_library();
            self.refresh_apk_sources(ctx);
        }
        if cycle_sort {
            self.library_sort = match self.library_sort {
                LibrarySort::Alphabetical => LibrarySort::Chapters,
                LibrarySort::Chapters => LibrarySort::Recent,
                LibrarySort::Recent => LibrarySort::Alphabetical,
            };
            self.save_library_sort();
        }
        if toggle_search {
            self.library_search_open = !self.library_search_open;
            if !self.library_search_open {
                self.filter.clear();
            }
        }
        let mut reset_scroll = false;
        if pal.desktop {
            reset_scroll = self.desktop_library_header(ui, ctx, &pal);
        } else if self.library_search_open {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                let field_w = (ui.available_width() - 84.0).max(120.0);
                let _ = ui_theme::search_field(ui, &pal, &mut self.filter, crate::i18n::t("Kitaplıkta ara..."), field_w);
                ui.add_space(2.0);
                if ui_theme::icon_button(ui, &pal, Icon::Close, crate::i18n::t("Aramayı kapat")).clicked() {
                    self.filter.clear();
                    self.library_search_open = false;
                }
            });
        }
        ui.add_space(2.0);
        let sort_label = match self.library_sort {
            LibrarySort::Alphabetical => crate::i18n::t("Alfabetik"),
            LibrarySort::Chapters => crate::i18n::t("Bölüm sayısı"),
            LibrarySort::Recent => crate::i18n::t("Son okunan"),
        };
        let filter = self.filter.trim().to_lowercase();
        let mut indices: Vec<usize> = self.mangas.iter().enumerate()
            .filter(|(_, manga)| self.manga_in_library(manga))
            .filter(|(_, manga)| filter.is_empty() || manga.name.to_lowercase().contains(&filter)
                || (pal.desktop && manga.author.to_lowercase().contains(&filter)))
            .map(|(index, _)| index)
            .collect();
        let activity = pal.desktop.then(|| self.filter_library(&mut indices));
        let reverse = pal.desktop && self.settings.library_sort_reversed;
        match self.library_sort {
            LibrarySort::Alphabetical => {
                indices.sort_by_cached_key(|&i| self.mangas[i].name.to_lowercase());
                if reverse { indices.reverse(); }
            }
            LibrarySort::Chapters => {
                indices.sort_by_cached_key(|&i| {
                    let manga = &self.mangas[i];
                    let count = if reverse { manga.chapter_count } else { usize::MAX - manga.chapter_count };
                    (count, manga.name.to_lowercase())
                });
            }
            LibrarySort::Recent => {
                let last_read = activity.is_none().then(|| self.progress.latest_for_titles(
                    indices.iter().map(|&i| self.mangas[i].name.as_str()),
                ));
                indices.sort_by_cached_key(|&i| {
                    let name = self.mangas[i].name.as_str();
                    let at = match &last_read {
                        Some(times) => times[name],
                        None => activity.as_ref().and_then(|a| a.get(&i)).map_or(0, |(_, e)| e.at),
                    };
                    (at == 0, if reverse { at } else { u64::MAX - at }, name.to_lowercase())
                });
            }
        }
        if !pal.desktop {
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                let count_text = if indices.is_empty() {
                    crate::i18n::t("Kitaplık").to_string()
                } else {
                    format!("{} manga", indices.len())
                };
                ui.label(
                    egui::RichText::new(count_text)
                        .font(ui_theme::font_regular(12.5))
                        .color(pal.on_surface_variant),
                );
                ui.label(
                    egui::RichText::new(crate::trf!("• Sırala: {sort_label}", "• Sort: {sort_label}"))
                        .font(ui_theme::font_regular(12.5))
                        .color(pal.on_surface_variant),
                );
            });
        }
        if let Some(error) = &self.library_error {
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(error)
                            .font(ui_theme::font_regular(13.0))
                            .color(pal.error),
                    )
                    .wrap(),
                );
            });
        }
        ui.add_space(4.0);
        if indices.is_empty() {
            if pal.desktop && self.library_restricted() {
                self.empty_shelf(ui, &pal);
            } else if !filter.is_empty() {
                self.empty_state(
                    ui,
                    &pal,
                    Icon::Search,
                    crate::i18n::t("Sonuç bulunamadı"),
                    crate::i18n::t("Farklı bir arama deneyin."),
                );
            } else if pal.desktop {
                self.empty_library(ui, ctx, &pal);
            } else {
                self.empty_state(
                    ui,
                    &pal,
                    Icon::MenuBook,
                    crate::i18n::t("Kitaplığınız boş"),
                    &crate::trf!("Göz At'ta bir manga açıp \"Kütüphaneye ekle\" deyin veya CBZ, CBR, CB7, CBT, EPUB ya da klasör ekleyin. Dosyaları pencereye sürükleyip bırakabilirsiniz.", "Open a manga in Browse and tap \"Add to library\", or add CBZ, CBR, CB7, CBT, EPUB files or folders. You can also drag and drop files onto the window."),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let pad = ((ui.available_width() - 390.0) * 0.5).max(16.0);
                    ui.add_space(pad);
                    if ui_theme::m3_button(
                        ui,
                        &pal,
                        ButtonKind::Filled,
                        crate::i18n::t("Yerel dosya ekle"),
                        Some(Icon::Plus),
                        true,
                    )
                    .clicked()
                    {
                        self.open_local_picker(LocalPickerMode::File);
                    }
                    ui.add_space(6.0);
                    if ui_theme::m3_button(
                        ui,
                        &pal,
                        ButtonKind::Tonal,
                        crate::i18n::t("Klasör ekle"),
                        Some(Icon::Folder),
                        true,
                    )
                    .clicked()
                    {
                        self.open_local_picker(LocalPickerMode::Folder);
                    }
                });
            }
            return;
        }
        let mut open_request = None;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("library_grid_scroll")
            .auto_shrink([false, false]);
        if reset_scroll {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show(ui, |ui| {
            ui.add_space(6.0);
            open_request = match &activity {
                Some(latest) => self.desktop_grid(ui, ctx, &pal, desktop::Shelf::Library(&indices, latest)),
                None => self.manga_grid(ui, ctx, &pal, &indices),
            };
            ui.add_space(18.0);
        });
        if let Some(index) = open_request {
            self.open_manga(ctx, index);
        }
    }

    fn manga_grid(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        pal: &Palette,
        indices: &[usize],
    ) -> Option<usize> {
        let avail_w = ui.available_width().max(120.0);
        let side_pad = 16.0;
        let spacing = 14.0;
        let inner_w = (avail_w - side_pad * 2.0).max(100.0);
        let cols = (((inner_w + spacing) / (148.0 + spacing)).floor() as usize).clamp(2, 9);
        let cell_w = ((inner_w - spacing * (cols as f32 - 1.0)) / cols as f32).floor().max(80.0);
        let cover_h = (cell_w * 1.44).round();
        let cell_h = cover_h + 54.0;
        let mut clicked = None;
        for chunk in indices.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(spacing, 0.0);
                ui.add_space(side_pad);
                for &manga_idx in chunk {
                    let Some((rect, response)) = visible_cover_slot(ui, egui::vec2(cell_w, cell_h)) else {
                        continue;
                    };
                    let title = self.mangas[manga_idx].name.clone();
                    let count = self.mangas[manga_idx].chapter_count;
                    let new_count = self
                        .mangas
                        .get(manga_idx)
                        .and_then(|manga| {
                            let entry = self.online_library.get(&manga.name)?;
                            (manga.online_source.as_deref() == Some(entry.source_id.as_str())
                                && manga.online_url.as_deref() == Some(entry.online_url.as_str()))
                            .then_some(entry.new_chapters.len())
                        })
                        .unwrap_or(0);
                    let texture = self.cover_texture(ctx, manga_idx);
                    let cover_rect = egui::Rect::from_min_size(rect.min, egui::vec2(cell_w, cover_h));
                    let corner_radius = 10.0 * ui_theme::cover_corner_scale();
                    if response.hovered() {
                        ui.painter().rect_filled(
                            cover_rect.expand(3.0),
                            egui::Rounding::same(corner_radius + 3.0),
                            pal.surface_high,
                        );
                    }
                    ui_theme::paint_cover(ui, &pal, cover_rect, texture.as_ref(), &title, 10.0);
                    if response.hovered() {
                        ui.painter().rect_stroke(
                            cover_rect,
                            egui::Rounding::same(corner_radius),
                            egui::Stroke::new(1.5, pal.primary),
                        );
                    }
                    if new_count > 0 {
                        let font = ui_theme::font_medium(10.5);
                        let text = crate::trf!("+{} yeni", "+{} new", new_count);
                        let gw = ctx.fonts(|f| {
                            f.layout_no_wrap(text.clone(), font.clone(), pal.on_primary)
                                .size()
                                .x
                        });
                        let bw = (gw + 14.0).max(24.0);
                        let brect = egui::Rect::from_min_size(
                            egui::pos2(cover_rect.left() + 6.0, cover_rect.top() + 6.0),
                            egui::vec2(bw, 20.0),
                        );
                        ui.painter().rect_filled(brect, egui::Rounding::same(10.0), pal.primary);
                        ui.painter().text(
                            brect.center(),
                            egui::Align2::CENTER_CENTER,
                            text,
                            font,
                            pal.on_primary,
                        );
                    }
                    if count > 0 {
                        let font = ui_theme::font_medium(11.0);
                        let text = count.to_string();
                        let gw = ctx
                            .fonts(|f| f.layout_no_wrap(text.clone(), font.clone(), pal.on_secondary).size().x);
                        let bw = (gw + 14.0).max(24.0);
                        let brect = egui::Rect::from_min_size(
                            egui::pos2(cover_rect.right() - bw - 6.0, cover_rect.bottom() - 26.0),
                            egui::vec2(bw, 20.0),
                        );
                        ui.painter().rect_filled(brect, egui::Rounding::same(10.0), pal.secondary);
                        ui.painter().text(
                            brect.center(),
                            egui::Align2::CENTER_CENTER,
                            text,
                            font,
                            pal.on_secondary,
                        );
                    }
                    let lines = ui_theme::wrap_lines(
                        ctx,
                        &title,
                        &ui_theme::font_medium(14.0),
                        cell_w - 2.0,
                        2,
                    );
                    for (i, line) in lines.iter().enumerate() {
                        ui.painter().text(
                            egui::pos2(rect.left() + 1.0, cover_rect.bottom() + 9.0 + i as f32 * 19.0),
                            egui::Align2::LEFT_TOP,
                            line,
                            ui_theme::font_medium(14.0),
                            pal.on_surface,
                        );
                    }
                    if response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if response.clicked() {
                        clicked = Some(manga_idx);
                    }
                }
            });
            ui.add_space(12.0);
        }
        clicked
    }

    // ==================================================================== Manga details

    fn chapter_download_state(&self, manga: &MangaUi, chapter: &ChapterUi) -> Option<DownloadUiState> {
        let online = manga.online_source.is_some() && chapter.online_url.is_some();
        if !online && manga.source_label != "İndirilenler" {
            return None;
        }
        let key = (manga.name.clone(), chapter.name.clone());
        if self.downloaded.contains_key(&key) {
            Some(DownloadUiState::Done)
        } else if !online {
            None
        } else if let Some(&(done, total)) = self.download_progress.get(&key) {
            Some(DownloadUiState::Downloading(done, total))
        } else if self.download_queue.iter().any(|job| {
            job.manga == manga.name && job.chapter == chapter.name
        }) {
            Some(DownloadUiState::Queued)
        } else if self.download_errors.contains_key(&key) {
            Some(DownloadUiState::Failed)
        } else {
            Some(DownloadUiState::Available)
        }
    }

    fn manga_detail_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, manga_idx: usize) {
        let pal = self.pal();
        let Some(manga) = self.mangas.get(manga_idx) else {
            self.selected_manga = None;
            return;
        };
        let name = manga.name.clone();
        let author = manga.author.clone();
        let description = manga.description.clone();
        let source_label = manga.source_label.clone();
        let is_online = manga.online_source.is_some();
        let in_library = self.manga_in_library(manga);
        let path_text = if manga.path.as_os_str().is_empty() {
            String::new()
        } else {
            manga.path.to_string_lossy().into_owned()
        };
        let chapters_loaded = manga.chapters.is_some();
        let chapter_count = manga.chapters.as_ref().map_or(manga.chapter_count, Vec::len);
        let texture = self.cover_texture(ctx, manga_idx);
        let cover_tint = self.manga_cover_tint(manga_idx);
        let chapters_loading = self.online_loading_chapters == Some(manga_idx);
        let load_error = if !chapters_loaded || chapter_count == 0 {
            self.page_error.clone()
        } else {
            None
        };
        let last_progress = self.progress.last_for(&name);
        #[cfg(translation)]
        self.ensure_manga_chapter_translations(manga_idx);
        let manga = &self.mangas[manga_idx];
        let chapters = manga.chapters.as_deref().unwrap_or_default();
        let continue_idx = last_progress
            .as_ref()
            .and_then(|(chapter, _)| chapters.iter().position(|c| &c.name == chapter))
            .unwrap_or(0);
        let continue_page = if last_progress.is_some() {
            last_progress.as_ref().map(|(_, page)| *page).unwrap_or(0)
        } else {
            0
        };
        let has_progress = last_progress.is_some();
        let downloaded_for_manga = self
            .downloaded
            .keys()
            .filter(|(entry_manga, _)| entry_manga == &name)
            .count();

        let tracked = self.tracking.links.get(&name).cloned();
        let mut open_batch = false;
        let mut add_library = false;
        let mut remove_library = false;
        let mut delete_all_downloads = false;
        let mut tracking_requested = false;
        let back = screen_top_bar(ui, &pal, &name, true, |ui| {
            if is_online && chapters_loaded && chapter_count > 0 {
                if ui_theme::icon_button(ui, &pal, Icon::Download, crate::i18n::t("Toplu indir")).clicked() {
                    open_batch = true;
                }
            }
        });
        if back {
            self.close_details(ctx);
            return;
        }
        if open_batch {
            self.batch_dialog = Some(manga_idx);
            self.batch_confirm = None;
        }

        let mut action: Option<(usize, usize)> = None;
        let mut open_request: Option<(usize, usize)> = None;
        let mut download_request: Option<usize> = None;
        let mut delete_chapter_request: Option<usize> = None;
        let mut translate_request: Option<usize> = None;
        let mut translation_delete_request: Option<usize> = None;
        let can_read = chapters_loaded && !chapters.is_empty() && !chapters_loading;
        egui::ScrollArea::vertical()
            .id_salt("manga_detail_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let hero_rect = egui::Rect::from_min_size(
                    egui::pos2(ui.cursor().min.x, ui.cursor().min.y),
                    egui::vec2(ui.available_width(), 360.0),
                );
                ui_theme::paint_hero_backdrop(ui, &pal, hero_rect, cover_tint);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(20.0);
                    let (cover_rect, _) =
                        ui.allocate_exact_size(egui::vec2(136.0, 196.0), egui::Sense::hover());
                    ui_theme::paint_cover(ui, &pal, cover_rect, texture.as_ref(), &name, 12.0);
                    ui.add_space(18.0);
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&name)
                                    .font(ui_theme::font_bold(24.0))
                                    .color(pal.on_surface),
                            )
                            .wrap(),
                        );
                        if !author.is_empty() {
                            ui.add_space(4.0);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(crate::trf!("Yazar: {author}", "Author: {author}"))
                                        .font(ui_theme::font_regular(13.5))
                                        .color(pal.on_surface_variant),
                                )
                                .wrap(),
                            );
                        }
                        ui.add_space(7.0);
                        ui.horizontal_wrapped(|ui| {
                            tag(ui, &pal, &display_source_label(&source_label), pal.surface_high, pal.on_surface_variant);
                            if !is_online {
                                tag(ui, &pal, crate::i18n::t("Yerel"), pal.tertiary_container, pal.on_tertiary_container);
                            }
                            if chapter_count > 0 {
                                tag(
                                    ui,
                                    &pal,
                                    &crate::trf!("{chapter_count} bölüm", "{chapter_count} chapters"),
                                    pal.primary_container,
                                    pal.on_primary_container,
                                );
                            }
                        });
                        ui.add_space(8.0);
                        let desc = if !description.is_empty() {
                            description.clone()
                        } else if !path_text.is_empty() {
                            crate::trf!("Klasör: {path_text}", "Folder: {path_text}")
                        } else {
                            crate::i18n::t("Açıklama yok.").to_string()
                        };
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(desc)
                                    .font(ui_theme::font_regular(13.5))
                                    .color(pal.on_surface_variant),
                            )
                            .wrap(),
                        );
                    });
                    ui.add_space(20.0);
                });
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.add_space(20.0);
                    let continue_label = if has_progress {
                        crate::i18n::t("Okumaya devam et")
                    } else {
                        crate::i18n::t("Okumaya başla")
                    };
                    if ui_theme::m3_button(
                        ui,
                        &pal,
                        ButtonKind::Filled,
                        continue_label,
                        Some(Icon::Play),
                        can_read,
                    )
                    .clicked()
                    {
                        action = Some((continue_idx, continue_page));
                    }
                    if has_progress && can_read {
                        ui.add_space(8.0);
                        if ui_theme::m3_button(
                            ui,
                            &pal,
                            ButtonKind::Tonal,
                            crate::i18n::t("Baştan başla"),
                            None,
                            true,
                        )
                        .clicked()
                        {
                            action = Some((0, 0));
                        }
                    }
                    if is_online || !path_text.is_empty() || source_label == "İndirilenler" {
                        ui.add_space(8.0);
                        if in_library {
                            if ui_theme::m3_button(
                                ui,
                                &pal,
                                ButtonKind::Outlined,
                                crate::i18n::t("Kütüphaneden sil"),
                                Some(Icon::Trash),
                                true,
                            )
                            .clicked()
                            {
                                remove_library = true;
                            }
                        } else if ui_theme::m3_button(
                            ui,
                            &pal,
                            ButtonKind::Tonal,
                            crate::i18n::t("Kütüphaneye ekle"),
                            Some(Icon::FavoriteBorder),
                            true,
                        )
                        .clicked()
                        {
                            add_library = true;
                        }
                    }
                    ui.add_space(8.0);
                    let (track_label, track_icon, track_kind) = if let Some(link) = &tracked {
                        (
                            crate::trf!("Takip: {}", "Tracking: {}", link.service.label()),
                            Icon::BookmarkFilled,
                            ButtonKind::Tonal,
                        )
                    } else {
                        (
                            crate::i18n::t("Takip et").to_string(),
                            Icon::Bookmark,
                            ButtonKind::Outlined,
                        )
                    };
                    if ui_theme::m3_button(ui, &pal, track_kind, &track_label, Some(track_icon), true)
                        .clicked()
                    {
                        tracking_requested = true;
                    }
                    if downloaded_for_manga > 0 {
                        ui.add_space(8.0);
                        if ui_theme::m3_button(
                            ui,
                            &pal,
                            ButtonKind::Outlined,
                            &crate::trf!("İndirilenleri sil ({downloaded_for_manga})", "Delete downloads ({downloaded_for_manga})"),
                            Some(Icon::Trash),
                            true,
                        )
                        .clicked()
                        {
                            delete_all_downloads = true;
                        }
                    }
                    ui.add_space(20.0);
                });
                ui.add_space(12.0);
                ui_theme::divider(ui, &pal);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(20.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(20.0);
                        if chapter_count > 0 {
                            ui.label(
                                egui::RichText::new(crate::trf!("{chapter_count} bölüm", "{chapter_count} chapters"))
                                    .font(ui_theme::font_regular(12.5))
                                    .color(pal.on_surface_variant),
                            );
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.label(
                                egui::RichText::new(crate::i18n::t("Bölümler"))
                                    .font(ui_theme::font_medium(17.0))
                                    .color(pal.on_surface),
                            );
                        });
                    });
                });
                ui.add_space(4.0);
                if chapters_loading && chapters.is_empty() {
                    ui.add_space(18.0);
                    ui.horizontal(|ui| {
                        ui.add_space(20.0);
                        ui.label(
                            egui::RichText::new(crate::i18n::t("Bölümler yükleniyor..."))
                                .font(ui_theme::font_regular(14.0))
                                .color(pal.on_surface_variant),
                        );
                    });
                    ui.add_space(18.0);
                } else if let Some(error) = &load_error {
                    ui.add_space(18.0);
                    ui.horizontal(|ui| {
                        ui.add_space(20.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(error)
                                    .font(ui_theme::font_regular(13.5))
                                    .color(pal.error),
                            )
                            .wrap(),
                        );
                    });
                    ui.add_space(18.0);
                } else if chapters.is_empty() {
                    ui.add_space(18.0);
                    ui.horizontal(|ui| {
                        ui.add_space(20.0);
                        ui.label(
                            egui::RichText::new(if chapters_loaded {
                                crate::i18n::t("Bölüm bulunamadı.")
                            } else {
                                crate::i18n::t("Bölümler yükleniyor...")
                            })
                            .font(ui_theme::font_regular(14.0))
                            .color(pal.on_surface_variant),
                        );
                    });
                    ui.add_space(18.0);
                } else {
                    for (idx, chapter) in chapters.iter().enumerate().rev() {
                        let progress = self.progress.get(&name, &chapter.name);
                        let download = self.chapter_download_state(manga, chapter);
                        #[cfg(translation)]
                        let translation_info = self.chapter_translation_info_for(manga, chapter);
                        #[cfg(not(translation))]
                        let translation_info = None;
                        let (open_clicked, row_action) = chapter_row(
                            ui,
                            &pal,
                            chapter,
                            progress,
                            self.loading_pages == Some((manga_idx, idx)),
                            idx,
                            download,
                            translation_info,
                        );
                        match row_action {
                            Some(ChapterRowAction::Download) => download_request = Some(idx),
                            Some(ChapterRowAction::Delete) => delete_chapter_request = Some(idx),
                            Some(ChapterRowAction::Translate) => translate_request = Some(idx),
                            Some(ChapterRowAction::DeleteTranslation) => {
                                translation_delete_request = Some(idx)
                            }
                            None => {}
                        }
                        if open_clicked {
                            open_request = Some((idx, progress.map_or(0, |p| p.page)));
                        }
                    }
                }
                ui.add_space(26.0);
            });
        if tracking_requested {
            self.open_tracking_dialog(manga_idx);
        }
        self.finish_details(ctx, manga_idx, desktop::DetailActions {
            open: action.or(open_request), download: download_request, delete: delete_chapter_request,
            add: add_library, remove: remove_library, delete_all: delete_all_downloads,
            translate: translate_request, delete_translation: translation_delete_request,
        });
    }

    fn close_details(&mut self, ctx: &egui::Context) {
        self.pending_history_open = None;
        self.desktop.chapters = Default::default();
        self.selected_manga = None;
        self.selected_chapter = None;
        self.reader_open = false;
        self.current = None;
        self.current_key = None;
        self.page_error = None;
        self.page_loading = false;
        self.library_confirm = None;
        self.tracking_dialog_manga = None;
        self.tracking_search_gen += 1;
        self.tracking_search_busy = false;
        if self.batch_dialog.is_some() {
            self.batch_dialog = None;
            self.batch_confirm = None;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Title("Mikeyomi".to_string()));
    }

    fn finish_details(&mut self, ctx: &egui::Context, manga_idx: usize, actions: desktop::DetailActions) {
        let name = self.mangas[manga_idx].name.clone();
        let pal = self.pal();
        let desktop::DetailActions { open: open_request, download: download_request, delete: delete_chapter_request,
            add: add_library, remove: remove_library, delete_all: delete_all_downloads,
            translate: translate_request, delete_translation: delete_translation_request } = actions;
        #[cfg(translation)]
        if let Some(chapter_idx) = translate_request {
            self.toggle_chapter_batch_translation(ctx, manga_idx, chapter_idx);
        }
        #[cfg(translation)]
        if let Some(chapter_idx) = delete_translation_request {
            if let Some(path) = self.chapter_archive_path_by_index(manga_idx, chapter_idx) {
                let chapter_title = self
                    .mangas
                    .get(manga_idx)
                    .and_then(|manga| manga.chapters.as_ref())
                    .and_then(|chapters| chapters.get(chapter_idx))
                    .map(|chapter| chapter.name.clone())
                    .unwrap_or_default();
                self.translation_delete_confirm = Some((path, format!("{name} — {chapter_title}")));
            }
        }
        #[cfg(not(translation))]
        let _ = (translate_request, delete_translation_request);
        if let Some(chapter_idx) = download_request {
            self.enqueue_chapter_download(manga_idx, chapter_idx);
        }
        if let Some(chapter_idx) = delete_chapter_request {
            let chapter_name = self
                .mangas
                .get(manga_idx)
                .and_then(|manga| manga.chapters.as_ref())
                .and_then(|chapters| chapters.get(chapter_idx))
                .map(|chapter| chapter.name.clone());
            if let Some(chapter_name) = chapter_name {
                self.download_confirm = Some(DeleteConfirm::One(name.clone(), chapter_name));
            }
        }
        if delete_all_downloads {
            self.download_confirm = Some(DeleteConfirm::Manga(name.clone()));
        }
        if add_library {
            self.add_to_library(ctx, manga_idx);
        }
        if remove_library {
            self.library_confirm = Some(manga_idx);
        }
        if self.batch_dialog == Some(manga_idx) {
            self.batch_download_dialog(ctx, manga_idx, &pal);
        }
        if self.download_confirm.is_some() {
            self.confirm_delete_dialog(ctx, &pal);
        }
        if self.library_confirm == Some(manga_idx) {
            self.library_remove_dialog(ctx, &pal, manga_idx);
        }
        if open_request.is_some()
            && (download_request.is_some() || delete_chapter_request.is_some())
        {
            return;
        }
        if let Some((chapter_idx, page)) = open_request {
            self.open_chapter(ctx, chapter_idx, page);
        }
    }

    // ==================================================================== Updates

    fn pending_update_count(&self) -> usize {
        self.online_library
            .values()
            .map(|entry| entry.new_chapters.len())
            .sum()
    }

    fn start_updates_check(&mut self, ctx: &egui::Context) {
        if self.updates_checking {
            return;
        }
        let mut jobs = Vec::new();
        let mut errors = Vec::new();
        for (name, entry) in &self.online_library {
            if entry.source_id.is_empty() || entry.online_url.is_empty() {
                continue;
            }
            match self
                .online_sources
                .iter()
                .find(|source| source.id == entry.source_id)
                .cloned()
            {
                Some(source) => jobs.push((
                    name.clone(),
                    entry.source_id.clone(),
                    entry.online_url.clone(),
                    source,
                )),
                None => errors.push(crate::trf!(
                    "{}: kaynak yüklü değil",
                    "{}: source not installed",
                    name
                )),
            }
        }
        self.updates_errors = errors;
        self.updates_last_checked = Some(now_ms());
        self.updates_done = 0;
        self.updates_total = jobs.len();
        if jobs.is_empty() {
            ctx.request_repaint();
            return;
        }
        self.updates_checking = true;
        let tx = self.ext_tx.clone();
        let ctx2 = ctx.clone();
        thread::spawn(move || {
            let total = jobs.len();
            let mut results = Vec::new();
            for (idx, (name, source_id, online_url, source)) in jobs.into_iter().enumerate() {
                let _ = tx.send(ExtMsg::UpdatesProgress {
                    done: idx,
                    total,
                });
                ctx2.request_repaint();
                let result = online_chapters(&source, &online_url, &name)
                    .map(|online| ordered_chapter_names(&name, &online.chapters));
                results.push(UpdateCheck {
                    name,
                    source_id,
                    online_url,
                    result,
                });
            }
            let _ = tx.send(ExtMsg::UpdatesProgress {
                done: total,
                total,
            });
            let _ = tx.send(ExtMsg::UpdatesDone { results });
            ctx2.request_repaint();
        });
    }

    fn updates_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.pal();
        let online_count = self
            .online_library
            .values()
            .filter(|entry| !entry.source_id.is_empty() && !entry.online_url.is_empty())
            .count();
        let mut refresh = false;
        screen_top_bar(ui, &pal, crate::i18n::t("Güncellemeler"), false, |ui| {
            if self.updates_checking {
                ui.label(
                    egui::RichText::new(format!("{} / {}", self.updates_done, self.updates_total))
                        .font(ui_theme::font_medium(14.))
                        .color(pal.primary),
                );
            } else if ui_theme::icon_button(ui, &pal, Icon::Refresh, crate::i18n::t("Kaynakları denetle")).clicked() {
                refresh = true;
            }
        });
        if !self.updates_auto_started && !self.updates_checking && online_count > 0 {
            self.updates_auto_started = true;
            self.start_updates_check(ctx);
        }
        if refresh {
            self.start_updates_check(ctx);
        }
        let pending_total = self.pending_update_count();
        ui.add_space(6.0);
        if self.updates_checking && pending_total == 0 {
            ui.add_space(18.);
        } else if self.updates_checking {
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                ui.label(
                    egui::RichText::new(crate::trf!(
                        "Kaynaklar denetleniyor... ({}/{})",
                        "Checking sources... ({}/{})",
                        self.updates_done,
                        self.updates_total
                    ))
                    .font(ui_theme::font_medium(12.5))
                    .color(pal.primary),
                );
            });
        } else if let Some(at) = self.updates_last_checked {
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                let when = format_ago(now_ms(), at);
                ui.label(
                    egui::RichText::new(crate::trf!(
                        "Son denetim: {when}",
                        "Last checked: {when}"
                    ))
                    .font(ui_theme::font_regular(12.0))
                    .color(pal.on_surface_variant),
                );
            });
        }
        if !self.updates_errors.is_empty() {
            ui.add_space(4.0);
            for error in self.updates_errors.iter().take(3) {
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("•  {error}"))
                                .font(ui_theme::font_regular(12.0))
                                .color(pal.error),
                        )
                        .wrap(),
                    );
                });
            }
            if self.updates_errors.len() > 3 {
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.label(
                        egui::RichText::new(crate::trf!(
                            "+{} kaynak daha denetlenemedi",
                            "+{} more sources could not be checked",
                            self.updates_errors.len() - 3
                        ))
                        .font(ui_theme::font_regular(12.0))
                        .color(pal.error),
                    );
                });
            }
        }
        let mut items: Vec<(String, LibraryManga)> = self
            .online_library
            .iter()
            .filter(|(_, entry)| !entry.new_chapters.is_empty())
            .map(|(name, entry)| (name.clone(), entry.clone()))
            .collect();
        items.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        let mut check_again = false;
        if items.is_empty() {
            if !pal.desktop { ui.add_space(22.0); }
            if online_count == 0 {
                self.empty_state(
                    ui,
                    &pal,
                    Icon::Updates,
                    crate::i18n::t("Kitaplığınızda çevrimiçi manga yok."),
                    if pal.desktop { desktop::tr("Yeni bölümleri görmek için bir seriyi kitaplığa ekleyin.", "Save a series from Discover to see new chapters here.") }
                    else { crate::i18n::t("Göz At'ta bir manga açıp \"Kütüphaneye ekle\" deyin; yeni bölümler burada listelenir.") },
                );
            } else {
                let (title, hint) = if self.updates_checking {
                    (
                        desktop::tr("Kaynaklar denetleniyor…", "Checking sources…"),
                        desktop::tr("Yeni bölümler aranıyor.", "Looking for new chapters in your library."),
                    )
                } else if !self.updates_errors.is_empty() {
                    (desktop::tr("Denetim tamamlanamadı", "Check incomplete"), "")
                } else {
                    (
                        crate::i18n::t("Güncelleme yok"),
                        crate::i18n::t("Kitaplığınızdaki mangalar için yeni bölüm bulunamadı."),
                    )
                };
                self.empty_state(ui, &pal, Icon::Updates, title, hint);
                ui.add_space(16.0);
                ui.vertical_centered(|ui| {
                    if ui_theme::m3_button(
                        ui,
                        &pal,
                        ButtonKind::Tonal,
                        if self.updates_checking {
                            desktop::tr("Denetleniyor…", "Checking…")
                        } else {
                            crate::i18n::t("Kaynakları denetle")
                        },
                        Some(Icon::Refresh),
                        !self.updates_checking,
                    )
                    .clicked()
                    {
                        check_again = true;
                    }
                });
            }
        } else {
            let mut mark_all = false;
            let mut open_update: Option<(String, String)> = None;
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                ui.label(
                    egui::RichText::new(new_chapters_label(pending_total))
                        .font(ui_theme::font_medium(12.5))
                        .color(pal.primary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(14.0);
                    if ui_theme::m3_button(
                        ui,
                        &pal,
                        ButtonKind::Text,
                        crate::i18n::t("Tüm güncellemeleri okundu say"),
                        Some(Icon::Check),
                        true,
                    )
                    .clicked()
                    {
                        mark_all = true;
                    }
                });
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .id_salt("updates_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    for (name, entry) in &items {
                        let avail_w = ui.available_width();
                        let Some((rect, response)) = visible_cover_slot(ui, egui::vec2(avail_w, 96.0)) else {
                            continue;
                        };
                        let inner = egui::Rect::from_min_max(
                            egui::pos2(rect.left() + 10.0, rect.top() + 2.0),
                            egui::pos2(rect.right() - 10.0, rect.bottom() - 2.0),
                        );
                        if response.hovered() {
                            ui.painter().rect_filled(
                                inner,
                                egui::Rounding::same(14.0),
                                pal.surface_high,
                            );
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        let cover_rect = egui::Rect::from_min_size(
                            egui::pos2(inner.left() + 10.0, inner.top() + 8.0),
                            egui::vec2(52.0, 74.0),
                        );
                        let texture = if let Some(idx) = self.mangas.iter().position(|manga| {
                            manga.online_source.as_deref() == Some(entry.source_id.as_str())
                                && manga.online_url.as_deref() == Some(entry.online_url.as_str())
                        }) {
                            self.cover_texture(ctx, idx)
                        } else {
                            self.url_cover(ctx, &entry.thumbnail)
                        };
                        ui_theme::paint_cover(ui, &pal, cover_rect, texture.as_ref(), name, 8.0);
                        let text_x = cover_rect.right() + 12.0;
                        let text_w = (inner.right() - text_x - 10.0).max(80.0);
                        let title_font = ui_theme::font_medium(15.0);
                        let title = ui_theme::ellipsize(ctx, name, &title_font, text_w - 112.0);
                        ui.painter().text(
                            egui::pos2(text_x, inner.top() + 14.0),
                            egui::Align2::LEFT_TOP,
                            title,
                            title_font,
                            pal.on_surface,
                        );
                        let badge_text = crate::trf!(
                            "{} yeni",
                            "{} new",
                            entry.new_chapters.len()
                        );
                        let badge_font = ui_theme::font_medium(11.0);
                        let badge_w = ctx.fonts(|f| {
                            f.layout_no_wrap(badge_text.clone(), badge_font.clone(), pal.on_primary)
                                .size()
                                .x
                        }) + 16.0;
                        let badge_rect = egui::Rect::from_min_size(
                            egui::pos2(inner.right() - badge_w - 8.0, inner.top() + 12.0),
                            egui::vec2(badge_w, 22.0),
                        );
                        ui.painter().rect_filled(
                            badge_rect,
                            egui::Rounding::same(11.0),
                            pal.primary,
                        );
                        ui.painter().text(
                            badge_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            badge_text,
                            badge_font,
                            pal.on_primary,
                        );
                        let newest: Vec<String> = entry
                            .new_chapters
                            .iter()
                            .rev()
                            .take(2)
                            .cloned()
                            .collect();
                        let mut summary = newest.join("  •  ");
                        if entry.new_chapters.len() > 2 {
                            summary.push_str(&format!("  •  +{}", entry.new_chapters.len() - 2));
                        }
                        let info_font = ui_theme::font_regular(12.5);
                        let summary = ui_theme::ellipsize(ctx, &summary, &info_font, text_w);
                        ui.painter().text(
                            egui::pos2(text_x, inner.top() + 42.0),
                            egui::Align2::LEFT_TOP,
                            summary,
                            info_font,
                            pal.on_surface_variant,
                        );
                        ui.painter().text(
                            egui::pos2(text_x, inner.top() + 63.0),
                            egui::Align2::LEFT_TOP,
                            chapters_total_label(entry.chapter_count),
                            ui_theme::font_regular(11.5),
                            pal.outline,
                        );
                        if response.clicked() {
                            open_update = Some((
                                entry.source_id.clone(),
                                entry.online_url.clone(),
                            ));
                        }
                    }
                    ui.add_space(18.0);
                });
            if mark_all {
                for entry in self.online_library.values_mut() {
                    if !entry.new_chapters.is_empty() {
                        if let Some(last) = entry.new_chapters.last().cloned() {
                            entry.latest_chapter_seen = last;
                        }
                        entry.new_chapters.clear();
                    }
                }
                save_online_library(&self.online_library);
                ctx.request_repaint();
            }
            if let Some((source_id, online_url)) = open_update {
                if let Some(idx) = self.mangas.iter().position(|manga| {
                    manga.online_source.as_deref() == Some(source_id.as_str())
                        && manga.online_url.as_deref() == Some(online_url.as_str())
                }) {
                    self.mangas[idx].chapters = None;
                    self.open_manga(ctx, idx);
                }
            }
        }
        if check_again {
            self.start_updates_check(ctx);
        }
    }

    // ==================================================================== History

    fn history_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.pal();
        if pal.desktop {
            self.desktop_history(ui, ctx, &pal);
            return;
        }
        let mut clear_all = false;
        let _ = screen_top_bar(ui, &pal, crate::i18n::t("Geçmiş"), false, |ui| {
            if (!self.progress.entries.is_empty() || !self.history_meta.is_empty())
                && ui_theme::icon_button(ui, &pal, Icon::Trash, crate::i18n::t("Tüm geçmişi sil")).clicked()
            {
                clear_all = true;
            }
        });
        if clear_all {
            self.history_confirm = Some(HistoryDelete::All);
        }
        let mut entries: Vec<(String, String, usize, usize, u64)> = self
            .progress
            .entries
            .iter()
            .map(|((manga, chapter), entry)| {
                (manga.clone(), chapter.clone(), entry.page, entry.total, entry.at)
            })
            .collect();
        entries.sort_by(|a, b| b.4.cmp(&a.4));
        if let Some(error) = &self.history_error {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(error)
                            .font(ui_theme::font_regular(13.0))
                            .color(pal.error),
                    )
                    .wrap(),
                );
            });
        }
        if entries.is_empty() {
            if !pal.desktop { ui.add_space(30.0); }
            self.empty_state(
                ui,
                &pal,
                Icon::History,
                crate::i18n::t("Geçmiş boş"),
                crate::i18n::t("Okuduğunuz bölümler burada listelenir."),
            );
        } else {
            let now = now_ms();
            let mut open_request: Option<(String, String, usize)> = None;
            let mut delete_request: Option<(String, String)> = None;
            egui::ScrollArea::vertical()
                .id_salt("history_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    for (manga_name, chapter_name, page, total, at) in &entries {
                        let avail_w = ui.available_width();
                        let Some((rect, response)) = visible_cover_slot(ui, egui::vec2(avail_w, 96.0)) else {
                            continue;
                        };
                        let inner = egui::Rect::from_min_max(
                            egui::pos2(rect.left() + 10.0, rect.top() + 2.0),
                            egui::pos2(rect.right() - 10.0, rect.bottom() - 2.0),
                        );
                        let del_rect = egui::Rect::from_center_size(
                            egui::pos2(inner.right() - 24.0, inner.center().y),
                            egui::vec2(42.0, 42.0),
                        );
                        let del_resp = ui.interact(
                            del_rect,
                            ui.id().with(("hist_del", manga_name, chapter_name)),
                            egui::Sense::click(),
                        );
                        let over_trash = ui
                            .ctx()
                            .pointer_interact_pos()
                            .map(|pos| del_rect.contains(pos))
                            .unwrap_or(false);
                        if (response.hovered() && !over_trash) || del_resp.hovered() {
                            ui.painter()
                                .rect_filled(inner, egui::Rounding::same(16.0), pal.surface_high);
                        }
                        let cover_rect = egui::Rect::from_min_size(
                            egui::pos2(inner.left() + 12.0, inner.top() + 8.0),
                            egui::vec2(54.0, 76.0),
                        );
                        let texture = if let Some(idx) = self.mangas.iter().position(|m| &m.name == manga_name) {
                            self.cover_texture(ctx, idx)
                        } else {
                            let url = self.history_meta.get(manga_name).map(|meta| meta.thumbnail.clone());
                            url.and_then(|url| self.url_cover(ctx, &url))
                        };
                        ui_theme::paint_cover(ui, &pal, cover_rect, texture.as_ref(), manga_name, 8.0);
                        let text_x = cover_rect.right() + 16.0;
                        let max_w = (del_rect.left() - 12.0 - text_x).max(60.0);
                        let title_font = ui_theme::font_medium(15.5);
                        let title = ui_theme::ellipsize(ctx, manga_name, &title_font, max_w);
                        ui.painter().text(
                            egui::pos2(text_x, inner.center().y - 21.0),
                            egui::Align2::LEFT_CENTER,
                            title,
                            title_font,
                            pal.on_surface,
                        );
                        let chapter_font = ui_theme::font_regular(13.5);
                        let chapter = ui_theme::ellipsize(ctx, chapter_name, &chapter_font, max_w);
                        ui.painter().text(
                            egui::pos2(text_x, inner.center().y + 1.0),
                            egui::Align2::LEFT_CENTER,
                            chapter,
                            chapter_font,
                            pal.on_surface_variant,
                        );
                        let shown = (*page + 1).min((*total).max(1));
                        let meta = crate::trf!("Sayfa {shown}/{}  •  {}  •  devam et", "Page {shown}/{}  •  {}  •  continue", (*total).max(1),
                            format_ago(now, *at)
                        );
                        let meta_font = ui_theme::font_regular(12.0);
                        let meta = ui_theme::ellipsize(ctx, &meta, &meta_font, max_w);
                        ui.painter().text(
                            egui::pos2(text_x, inner.center().y + 22.0),
                            egui::Align2::LEFT_CENTER,
                            meta,
                            meta_font,
                            pal.on_surface_variant,
                        );
                        if del_resp.hovered() {
                            ui.painter().circle_filled(del_rect.center(), 20.0, pal.surface_highest);
                        }
                        ui_theme::paint_icon(
                            ui.painter(),
                            egui::Rect::from_center_size(del_rect.center(), egui::vec2(21.0, 21.0)),
                            Icon::Trash,
                            if del_resp.hovered() {
                                pal.error
                            } else {
                                pal.on_surface_variant
                            },
                            1.9,
                        );
                        if del_resp.clicked() {
                            delete_request = Some((manga_name.clone(), chapter_name.clone()));
                        } else if response.clicked() {
                            open_request = Some((manga_name.clone(), chapter_name.clone(), *page));
                        }
                        if (response.hovered() && !over_trash) || del_resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                    }
                    ui.add_space(16.0);
                });
            if let Some((manga, chapter)) = delete_request {
                self.history_confirm = Some(HistoryDelete::One(manga, chapter));
            }
            if let Some((manga, chapter, page)) = open_request {
                self.resume_history_entry(ctx, &manga, &chapter, page);
            }
        }
        if self.history_confirm.is_some() {
            self.history_confirm_dialog(ctx, &pal);
        }
    }

    // ==================================================================== Browse (sources)

    fn browse_sources_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.pal();
        let mut reload = false;
        let mut open_extensions = false;
        let title = if pal.desktop { desktop::tr("Keşfet", "Discover") } else { crate::i18n::t("Göz At") };
        screen_top_bar(ui, &pal, title, false, |ui| {
            if ui_theme::icon_button(ui, &pal, Icon::Extension, crate::i18n::t("Uzantıları yönet")).clicked() {
                open_extensions = true;
            }
            if ui_theme::icon_button(ui, &pal, Icon::Refresh, crate::i18n::t("Kaynakları yenile")).clicked() {
                reload = true;
            }
        });
        if open_extensions {
            if pal.desktop {
                self.navigate(ctx, Tab::More, MorePage::Extensions, None);
            } else {
                self.browse_extensions_open = true;
            }
            return;
        }
        if reload {
            self.script_exts = script::load_script_extensions();
            self.apk_listing.clear();
            self.apk_sources.clear();
            self.rebuild_online_sources();
            self.refresh_apk_sources(ctx);
        } else {
            // Only extensions without a cached source list start the Java worker here.
            self.refresh_apk_sources(ctx);
        }
        let loading = !self.apk_listing.is_empty();
        let mut selected = self.settings.reading_languages();
        if loading && self.online_sources.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(30.0);
                ui.label(crate::trf!("Kaynaklar yükleniyor...", "Loading sources..."));
            });
            return;
        }
        struct SourceRow {
            name: String,
            lang: String,
            version: String,
            nsfw: bool,
            is_apk: bool,
            /// APK extension package name (used to fetch/cache its real icon); None for scripts.
            pkg: Option<String>,
            icon_url: Option<String>,
        }
        let total_sources = self.online_sources.len();
        if total_sources == 0 {
            if !pal.desktop { ui.add_space(30.0); }
            self.empty_state(
                ui,
                &pal,
                Icon::Explore,
                crate::i18n::t("Kaynak yok"),
                if pal.desktop { desktop::tr("Bir kaynak eklemek için bir uzantı yükleyin.", "Install an extension to add a source.") } else { crate::i18n::t("Daha Fazla > Uzantılar bölümünden bir eklenti yükleyin.") },
            );
            ui.add_space(16.0);
            ui.vertical_centered(|ui| {
                if ui_theme::m3_button(
                    ui,
                    &pal,
                    ButtonKind::Tonal,
                    crate::i18n::t("Uzantılara git"),
                    Some(Icon::Extension),
                    true,
                )
                .clicked()
                {
                    if pal.desktop {
                        self.navigate(ctx, Tab::More, MorePage::Extensions, None);
                    } else {
                        self.browse_extensions_open = true;
                    }
                }
            });
            return;
        }
        ui.add_space(2.0);
        let mut search_now = false;
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            let field_w = (ui.available_width() - if pal.desktop { 155.0 } else { 112.0 }).max(140.0);
            let resp = ui_theme::search_field(
                ui,
                &pal,
                &mut self.global_query,
                &crate::trf!("Manga ara...", "Search manga..."),
                field_w,
            );
            let enter = (resp.lost_focus() || resp.has_focus())
                && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(6.0);
            if ui_theme::m3_button(
                ui,
                &pal,
                ButtonKind::Filled,
                crate::i18n::t("Ara"),
                Some(Icon::Search),
                true,
            )
            .clicked()
                || enter
            {
                search_now = true;
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            if language_select(
                ui, &pal, "browse", &mut selected, &mut self.browse_lang_open,
                || {
                    let mut counts = HashMap::new();
                    for source in &self.online_sources {
                        *counts.entry(source.lang.trim().to_ascii_lowercase()).or_default() += 1;
                    }
                    (total_sources, counts)
                },
            ) {
                self.settings.reading_languages = Some(selected.clone());
                self.settings.save();
            }
            ui.add_space(12.0);
            ui.label(egui::RichText::new(crate::trf!("Okuma dilleri", "Reading languages"))
                .font(ui_theme::font_regular(12.5))
                .color(pal.on_surface_variant));
        });
        // Wait until the menu closes before issuing a new query for a multi-selection.
        if search_now
            || (self.global_active && !self.browse_lang_open && self.global_lang_used != selected)
        {
            self.start_global_search(ctx);
        }
        if self.global_active {
            self.browse_global_results_ui(ui, ctx, &pal);
            return;
        }
        let sources: Vec<(usize, SourceRow)> = self
            .online_sources
            .iter()
            .enumerate()
            .filter(|(_, source)| language_matches(&selected, &source.lang))
            .map(|(orig_idx, source)| {
                let pkg = match &source.kind {
                    OnlineSourceKind::Apk { pkg, .. } => Some(pkg.clone()),
                    OnlineSourceKind::Script(_) => None,
                };
                let icon_url = pkg
                    .as_ref()
                    .and_then(|pkg| self.extension_icon_urls.get(pkg).cloned());
                (
                    orig_idx,
                    SourceRow {
                        name: display_source_name(&source.name),
                        lang: source.lang.clone(),
                        version: source.version.clone(),
                        nsfw: source.nsfw,
                        is_apk: matches!(source.kind, OnlineSourceKind::Apk { .. }),
                        pkg,
                        icon_url,
                    },
                )
            })
            .collect();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            let summary = if sources.is_empty() {
                crate::trf!("Bu dillerde kaynak yok. Okuma dillerini değiştirin veya bir uzantı yükleyin.",
                    "No sources for these languages. Change reading languages or install an extension.")
            } else {
                crate::trf!("Kaynaklar  •  {}", "Sources  •  {}", sources.len())
            };
            ui.label(
                egui::RichText::new(summary)
                    .font(ui_theme::font_medium(13.0))
                    .color(pal.primary),
            );
        });
        ui.add_space(4.0);
        let mut clicked: Option<usize> = None;
        egui::ScrollArea::vertical()
            .id_salt(("sources_scroll", &selected))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(2.0);
                for (orig_idx, source) in &sources {
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 74.0),
                        egui::Sense::click(),
                    );
                    let inner = egui::Rect::from_min_max(
                        egui::pos2(rect.left() + 12.0, rect.top() + 2.0),
                        egui::pos2(rect.right() - 12.0, rect.bottom() - 2.0),
                    );
                    if response.hovered() {
                        ui.painter()
                            .rect_filled(inner, egui::Rounding::same(16.0), pal.surface_high);
                    }
                    let text_x = if let Some(pkg) = &source.pkg {
                        let texture = self.extension_icon_texture(
                            ctx,
                            pkg,
                            source.icon_url.as_deref(),
                        );
                        let icon_rect = egui::Rect::from_center_size(
                            egui::pos2(inner.left() + 34.0, inner.center().y),
                            egui::vec2(44.0, 44.0),
                        );
                        ui_theme::paint_extension_icon(ui, &pal, icon_rect, texture.as_ref(), 11.5);
                        icon_rect.right() + 14.0
                    } else {
                        let badge_rect = egui::Rect::from_center_size(
                            egui::pos2(inner.left() + 34.0, inner.center().y),
                            egui::vec2(44.0, 44.0),
                        );
                        ui.painter().circle_filled(
                            badge_rect.center(),
                            22.0,
                            if source.is_apk { pal.primary_container } else { pal.tertiary_container },
                        );
                        let badge_fg = if source.is_apk {
                            pal.on_primary_container
                        } else {
                            pal.on_tertiary_container
                        };
                        let lang_label = language_badge(&source.lang);
                        let badge_font = if lang_label.chars().count() > 3 {
                            ui_theme::font_medium(8.5)
                        } else {
                            ui_theme::font_medium(11.5)
                        };
                        ui.painter().text(
                            badge_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            lang_label,
                            badge_font,
                            badge_fg,
                        );
                        badge_rect.right() + 16.0
                    };
                    let right_reserve = if source.nsfw { 84.0 } else { 34.0 };
                    let max_w = (inner.right() - right_reserve - text_x).max(60.0);
                    let title_font = ui_theme::font_medium(16.0);
                    let title = ui_theme::ellipsize(ctx, &source.name, &title_font, max_w);
                    ui.painter().text(
                        egui::pos2(text_x, inner.center().y - 11.0),
                        egui::Align2::LEFT_CENTER,
                        title,
                        title_font,
                        pal.on_surface,
                    );
                    let sub = format!(
                        "{}  •  v{}  •  {}",
                        language_display_name(&source.lang),
                        source.version,
                        if source.is_apk { crate::i18n::t("APK eklentisi") } else { "Script" }
                    );
                    let sub_font = ui_theme::font_regular(12.5);
                    let sub = ui_theme::ellipsize(ctx, &sub, &sub_font, max_w);
                    ui.painter().text(
                        egui::pos2(text_x, inner.center().y + 11.0),
                        egui::Align2::LEFT_CENTER,
                        sub,
                        sub_font,
                        pal.on_surface_variant,
                    );
                    if source.nsfw {
                        let size = ui_theme::paint_badge(
                            ui.painter(),
                            ctx,
                            egui::pos2(inner.right() - 76.0, inner.center().y - 10.0),
                            "NSFW",
                            pal.error_container,
                            pal.on_error_container,
                        );
                        let _ = size;
                    }
                    let chev = egui::Rect::from_center_size(
                        egui::pos2(inner.right() - 18.0, inner.center().y),
                        egui::vec2(20.0, 20.0),
                    );
                    ui_theme::paint_icon(ui.painter(), chev, Icon::ChevronRight, pal.on_surface_variant, 1.9);
                    if response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if response.clicked() {
                        clicked = Some(*orig_idx);
                    }
                }
                ui.add_space(14.0);
            });
        if let Some(idx) = clicked {
            self.select_source(ctx, idx);
        }
    }

    fn select_source(&mut self, ctx: &egui::Context, idx: usize) {
        self.browse_lang_open = false;
        self.global_active = false;
        self.global_gen += 1;
        self.global_searching = false;
        self.online_source = Some(idx);
        self.online_results.clear();
        self.online_error = None;
        self.online_searching = false;
        self.online_query.clear();
        self.online_search_gen += 1;
        self.browse_view = BrowseView::Popular;
        self.start_suggestions(ctx, SuggestKind::Popular, 1);
    }

    fn start_global_search(&mut self, ctx: &egui::Context) {
        let query = self.global_query.trim().to_string();
        self.global_gen += 1;
        let generation = self.global_gen;
        self.global_results.clear();
        self.global_sources.clear();
        self.global_error = None;
        self.global_query_used = query.clone();
        self.global_lang_used = self.settings.reading_languages();
        self.global_active = true;
        self.browse_lang_open = false;
        if query.is_empty() {
            self.global_searching = false;
            self.global_error = Some(crate::i18n::t("Arama için bir manga adı yazın.").to_string());
            return;
        }
        let indices = global_search_source_indices(&self.online_sources, &self.global_lang_used);
        self.global_sources = indices.clone();
        self.global_searching = !indices.is_empty();
        if indices.is_empty() {
            self.global_error = Some(crate::i18n::t("Bu dilde aranabilir kaynak yok.").to_string());
            return;
        }
        for source_idx in indices {
            let Some(source) = self.online_sources.get(source_idx).cloned() else {
                continue;
            };
            let tx = self.ext_tx.clone();
            let ctx2 = ctx.clone();
            let q = query.clone();
            thread::spawn(move || {
                let result = online_search(&source, &q);
                let _ = tx.send(ExtMsg::GlobalSourceDone {
                    generation,
                    source_idx,
                    result,
                });
                ctx2.request_repaint();
            });
        }
    }

    fn open_from_global(&mut self, ctx: &egui::Context, source_idx: usize, result: &SearchResult) {
        self.online_source = Some(source_idx);
        self.open_online_manga(ctx, result);
        // The manga keeps its own source id; clearing `online_source` makes "back" from the
        // detail screen return to the global results instead of the single-source screen.
        self.online_source = None;
    }

    fn browse_global_results_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, pal: &Palette) {
        let mut back_to_sources = false;
        ui.add_space(4.0);
        let query = self.global_query_used.clone();
        let heading = if query.is_empty() {
            crate::i18n::t("Genel arama").to_string()
        } else {
            crate::trf!("\"{query}\" için sonuçlar", "Results for \"{query}\"")
        };
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            if ui_theme::m3_button(
                ui,
                pal,
                ButtonKind::Tonal,
                crate::i18n::t("Kaynaklara dön"),
                Some(Icon::Back),
                true,
            )
            .clicked()
            {
                back_to_sources = true;
            }
            ui.add_space(8.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(heading)
                        .font(ui_theme::font_medium(17.0))
                        .color(pal.on_surface),
                )
                .truncate(),
            );
        });
        if back_to_sources {
            self.global_active = false;
            return;
        }
        let total_results: usize = self
            .global_results
            .iter()
            .map(|done| match &done.result {
                Ok(items) => items.len(),
                Err(_) => 0,
            })
            .sum();
        let errors = self
            .global_results
            .iter()
            .filter(|done| done.result.is_err())
            .count();
        let done_count = self.global_results.len();
        let total_sources = self.global_sources.len();
        let searching = self.global_searching;
        let lang_name = language_selection_name(&self.global_lang_used);
        let summary = if searching {
            crate::trf!("{lang_name}  •  {done_count}/{total_sources} kaynak tarandı  •  {total_results} sonuç", "{lang_name}  •  {done_count}/{total_sources} sources searched  •  {total_results} results")
        } else if errors > 0 {
            crate::trf!("{lang_name}  •  {total_sources} kaynak  •  {total_results} sonuç  •  {errors} kaynak hata verdi", "{lang_name}  •  {total_sources} sources  •  {total_results} results  •  {errors} sources failed")
        } else {
            crate::trf!("{lang_name}  •  {total_sources} kaynak  •  {total_results} sonuç", "{lang_name}  •  {total_sources} sources  •  {total_results} results")
        };
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            ui.label(
                egui::RichText::new(summary)
                    .font(ui_theme::font_medium(12.5))
                    .color(pal.primary),
            );
        });
        if let Some(error) = self.global_error.clone() {
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(error)
                            .font(ui_theme::font_regular(13.0))
                            .color(pal.error),
                    )
                    .wrap(),
                );
            });
        }
        if total_sources == 0 {
            return;
        }
        let results = std::mem::take(&mut self.global_results);
        struct GlobalSection<'a> {
            source_idx: usize,
            name: String,
            state: Option<&'a Result<Vec<SearchResult>, String>>,
        }
        let sections: Vec<GlobalSection> = self
            .global_sources
            .iter()
            .filter_map(|&src_idx| {
                let name = self
                    .online_sources
                    .get(src_idx)
                    .map(|source| display_source_name(&source.name))?;
                let state = results
                    .iter()
                    .find(|done| done.source_idx == src_idx)
                    .map(|done| &done.result);
                Some(GlobalSection {
                    source_idx: src_idx,
                    name,
                    state,
                })
            })
            .collect();
        let mut open_result: Option<(usize, SearchResult)> = None;
        let gen = self.global_gen;
        egui::ScrollArea::vertical()
            .id_salt(("global_results_scroll", gen))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(6.0);
                for section in &sections {
                    match section.state {
                        None => {
                            ui.horizontal(|ui| {
                                ui.add_space(18.0);
                                ui.label(
                                    egui::RichText::new(&section.name)
                                        .font(ui_theme::font_medium(14.5))
                                        .color(pal.on_surface_variant),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    egui::RichText::new(crate::i18n::t("aranıyor..."))
                                        .font(ui_theme::font_regular(12.5))
                                        .color(pal.outline),
                                );
                            });
                            ui.add_space(6.0);
                        }
                        Some(Ok(items)) if items.is_empty() => {
                            ui.horizontal(|ui| {
                                ui.add_space(18.0);
                                ui.label(
                                    egui::RichText::new(&section.name)
                                        .font(ui_theme::font_medium(14.5))
                                        .color(pal.on_surface_variant),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    egui::RichText::new(crate::i18n::t("sonuç yok"))
                                        .font(ui_theme::font_regular(12.5))
                                        .color(pal.outline),
                                );
                            });
                            ui.add_space(6.0);
                        }
                        Some(Ok(items)) => {
                            ui.horizontal(|ui| {
                                ui.add_space(18.0);
                                ui.label(
                                    egui::RichText::new(&section.name)
                                        .font(ui_theme::font_medium(15.5))
                                        .color(pal.primary),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    egui::RichText::new(crate::trf!("•  {} sonuç", "•  {} results", items.len()))
                                        .font(ui_theme::font_regular(12.5))
                                        .color(pal.on_surface_variant),
                                );
                            });
                            ui.add_space(2.0);
                            if let Some(idx) = self
                                .online_results_grid(ui, ctx, pal, items, section.source_idx)
                            {
                                if let Some(result) = items.get(idx) {
                                    open_result = Some((section.source_idx, result.clone()));
                                }
                            }
                            ui.add_space(14.0);
                        }
                        Some(Err(error)) => {
                            ui.horizontal(|ui| {
                                ui.add_space(18.0);
                                ui.label(
                                    egui::RichText::new(&section.name)
                                        .font(ui_theme::font_medium(14.5))
                                        .color(pal.on_surface),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    egui::RichText::new(format!("•  {error}"))
                                        .font(ui_theme::font_regular(12.0))
                                        .color(pal.error),
                                );
                            });
                            ui.add_space(6.0);
                        }
                    }
                }
                if !searching && total_results == 0 && errors == 0 {
                    ui.add_space(10.0);
                    self.empty_state(
                        ui,
                        pal,
                        Icon::Search,
                        crate::i18n::t("Sonuç bulunamadı"),
                        crate::i18n::t("Farklı bir manga adı veya farklı bir dil deneyin."),
                    );
                }
                ui.add_space(20.0);
            });
        self.global_results = results;
        if let Some((source_idx, result)) = open_result {
            self.open_from_global(ctx, source_idx, &result);
        }
    }

    fn reload_source(&mut self, ctx: &egui::Context) {
        match self.browse_view {
            BrowseView::Search if !self.online_query.trim().is_empty() => {
                self.start_online_search(ctx)
            }
            BrowseView::Latest => self.request_suggestions(ctx, SuggestKind::Latest, 1, true),
            _ => self.request_suggestions(ctx, SuggestKind::Popular, 1, true),
        }
    }

    fn webview_button(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        pal: &Palette,
        icon: bool,
    ) {
        let Some(source) = self.online_source.and_then(|i| self.online_sources.get(i)) else {
            return;
        };
        let OnlineSourceKind::Apk {
            jar,
            index,
            base_url,
            ..
        } = &source.kind
        else {
            return;
        };
        let label = desktop::tr("WebView'da aç", "Open in WebView");
        let clicked = if icon {
            ui.add_enabled_ui(!self.webview_busy, |ui| {
                ui_theme::icon_button(ui, pal, Icon::Globe, label).clicked()
            })
            .inner
        } else {
            ui_theme::m3_button(
                ui,
                pal,
                ButtonKind::Outlined,
                label,
                Some(Icon::Globe),
                !self.webview_busy,
            )
            .clicked()
        };
        if clicked {
            let (jar, index, mut url) = (jar.clone(), *index, base_url.clone());
            let id = source.id.clone();
            self.webview_clear = None;
            self.webview_busy = true;
            self.webview_message = None;
            let tx = self.ext_tx.clone();
            let ctx = ctx.clone();
            thread::spawn(move || {
                let result = (|| {
                    if url.trim().is_empty() {
                        url = apk_bridge::list_sources(&jar)?
                            .into_iter()
                            .find(|source| source.index == index)
                            .map(|source| source.base_url)
                            .unwrap_or_default();
                    }
                    if url.trim().is_empty() {
                        return Err(desktop::tr(
                            "Kaynak adresi bulunamadı",
                            "Source URL unavailable",
                        )
                        .into());
                    }
                    apk_bridge::webview("open", &id, &url)
                })();
                let _ = tx.send(ExtMsg::WebViewDone {
                    source_id: Some(id),
                    result,
                });
                ctx.request_repaint();
            });
        }
    }

    fn webview_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, pal: &Palette) {
        settings_section_label(ui, pal, desktop::tr("WebView çerezleri", "WebView cookies"));
        ui.label(desktop::tr(
            "Çerezler ve tarayıcı profilleri silinir.",
            "Clearing cookies also deletes browser profiles.",
        ));
        if let Some(message) = &self.webview_message {
            ui.label(message);
        }
        let clear = desktop::tr("Çerezleri temizle", "Clear cookies");
        for (id, name) in std::iter::once(("", desktop::tr("Tüm kaynaklar", "All sources"))).chain(
            self.online_sources.iter().filter_map(|source| {
                matches!(source.kind, OnlineSourceKind::Apk { .. })
                    .then_some((source.id.as_str(), source.name.as_str()))
            }),
        ) {
            ui.horizontal_wrapped(|ui| {
                ui.label(name);
                if self.webview_clear.as_deref() == Some(id) {
                    if ui.button(desktop::tr("İptal", "Cancel")).clicked() {
                        self.webview_clear = None;
                    }
                    if ui.button(desktop::tr("Sil", "Delete")).clicked() {
                        let id = id.to_owned();
                        self.webview_clear = None;
                        self.webview_message = None;
                        self.webview_busy = true;
                        let tx = self.ext_tx.clone();
                        let ctx = ctx.clone();
                        thread::spawn(move || {
                            let action = if id.is_empty() { "clear-all" } else { "clear" };
                            let result = apk_bridge::webview(action, &id, "");
                            let _ = tx.send(ExtMsg::WebViewDone {
                                source_id: None,
                                result,
                            });
                            ctx.request_repaint();
                        });
                    }
                } else if ui
                    .add_enabled(!self.webview_busy, egui::Button::new(clear))
                    .clicked()
                {
                    self.webview_clear = Some(id.to_owned());
                }
            });
        }
    }

    fn tracking_connect_controls(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        pal: &Palette,
    ) {
        let busy = self.tracking_busy || self.tracking_search_busy;
        ui.label(
            egui::RichText::new(crate::i18n::t("Takip servisi"))
                .font(ui_theme::font_medium(13.5))
                .color(pal.on_surface),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for service in crate::tracking::TrackerService::ALL {
                let selected = self.tracking_service == service;
                let clicked = ui
                    .add_enabled_ui(!busy, |ui| {
                        ui_theme::chip(ui, pal, service.label(), selected)
                    })
                    .inner
                    .clicked();
                if clicked && !selected {
                    self.tracking_service = service;
                    self.tracking_token_input = self.tracking.token(service).to_string();
                    self.tracking_client_id_input = self
                        .tracking
                        .client_ids
                        .get(service.id())
                        .cloned()
                        .unwrap_or_default();
                    self.tracking_client_secret_input = self
                        .tracking
                        .client_secrets
                        .get(service.id())
                        .cloned()
                        .unwrap_or_default();
                    self.tracking_error = None;
                    self.tracking_message = None;
                    self.tracking_results.clear();
                    self.tracking_query.clear();
                    self.tracking_search_gen += 1;
                }
                ui.add_space(4.0);
            }
        });
        let service = self.tracking_service;
        let account = self.tracking.account(service).to_string();
        let mut disconnect = false;
        ui.horizontal_wrapped(|ui| {
            let status = if account.is_empty() {
                crate::i18n::t("Bağlı değil").to_string()
            } else {
                crate::trf!("Bağlı hesap: {account}", "Connected account: {account}").to_string()
            };
            ui.label(
                egui::RichText::new(status)
                    .font(ui_theme::font_medium(12.5))
                    .color(if account.is_empty() {
                        pal.on_surface_variant
                    } else {
                        pal.primary
                    }),
            );
            if !account.is_empty()
                && ui_theme::m3_button(
                    ui,
                    pal,
                    ButtonKind::Outlined,
                    desktop::tr("Bağlantıyı kes", "Disconnect"),
                    Some(Icon::Close),
                    !busy,
                )
                .clicked()
            {
                disconnect = true;
            }
        });
        if disconnect {
            self.tracking.tokens.remove(service.id());
            self.tracking.accounts.remove(service.id());
            self.tracking.refresh_tokens.remove(service.id());
            self.tracking.expires_at_ms.remove(service.id());
            self.tracking
                .links
                .retain(|_, link| link.service != service);
            self.tracking.save();
            self.tracking_token_input.clear();
            self.tracking_message = Some(
                crate::trf!(
                    "{} bağlantısı kesildi.",
                    "{} disconnected.",
                    service.label()
                )
                .to_string(),
            );
            self.tracking_error = None;
        }

        ui.add_space(8.0);
        let preset_id = crate::tracking::preset_client_id(service);
        let has_preset = !preset_id.is_empty();
        let connect_label = match service {
            crate::tracking::TrackerService::AniList => {
                desktop::tr("AniList ile bağlan", "Connect with AniList")
            }
            crate::tracking::TrackerService::MyAnimeList => {
                desktop::tr("MyAnimeList ile bağlan", "Connect with MyAnimeList")
            }
        };
        let can_connect = !busy
            && (has_preset || !self.tracking_client_id_input.trim().is_empty());
        if ui
            .add_enabled_ui(can_connect, |ui| {
                ui_theme::m3_button(
                    ui,
                    pal,
                    ButtonKind::Filled,
                    connect_label,
                    Some(Icon::Globe),
                    true,
                )
            })
            .inner
            .clicked()
        {
            self.start_tracking_oauth(ctx);
        }
        if self.tracking_busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(if self.tracking_oauth_pending {
                    desktop::tr(
                        "Tarayıcıda giriş tamamlanması bekleniyor...",
                        "Waiting for browser login...",
                    )
                } else {
                    crate::i18n::t("Bağlanıyor...")
                });
            });
        } else if has_preset {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(match service {
                        crate::tracking::TrackerService::AniList => desktop::tr(
                            "Tek tıkla bağlan: tarayıcıda AniList oturumunu açıp onaylaman yeterli.",
                            "One-click connect: just sign in to AniList in the browser and approve.",
                        ),
                        crate::tracking::TrackerService::MyAnimeList => desktop::tr(
                            "Tek tıkla bağlan: tarayıcıda MyAnimeList oturumunu açıp izin vermen yeterli.",
                            "One-click connect: just sign in to MyAnimeList in the browser and allow access.",
                        ),
                    })
                    .font(ui_theme::font_regular(11.5))
                    .color(pal.on_surface_variant),
                )
                .wrap(),
            );
        }

        if !has_preset {
            // No embedded OAuth application is compiled into this build: guide the user once
            // through creating their own free API client (public PKCE / implicit app).
            ui.add_space(6.0);
            let instructions = match service {
                crate::tracking::TrackerService::AniList => crate::trf!(
                    "AniList anonim girişe izin vermez. Bir kez kendi ücretsiz API uygulamanı oluştur: AniList geliştirici sayfasında Create New Application → Redirect URL: {}. Sonra Client ID'yi aşağıya yaz ve 'AniList ile bağlan' düğmesine bas.",
                    "AniList does not allow anonymous login. Create your free API application once: on the AniList developer page choose Create New Application → Redirect URL: {}. Then enter the Client ID below and press 'Connect with AniList'.",
                    crate::tracking::OAUTH_REDIRECT_URI
                ),
                crate::tracking::TrackerService::MyAnimeList => crate::trf!(
                    "MyAnimeList anonim girişe izin vermez. Bir kez kendi ücretsiz API uygulamanı oluştur: API sayfasında Create ID → App Type: other, Redirect URL: {}. Sonra Client ID'yi aşağıya yaz ve 'MyAnimeList ile bağlan' düğmesine bas.",
                    "MyAnimeList does not allow anonymous login. Create your free API application once: on the API page choose Create ID → App Type: other, Redirect URL: {}. Then enter the Client ID below and press 'Connect with MyAnimeList'.",
                    crate::tracking::OAUTH_REDIRECT_URI
                ),
            };
            ui.add(
                egui::Label::new(
                    egui::RichText::new(instructions)
                        .font(ui_theme::font_regular(11.5))
                        .color(pal.on_surface_variant),
                )
                .wrap(),
            );
            let mut open_page = false;
            let mut copy_redirect = false;
            ui.horizontal_wrapped(|ui| {
                let page_label = match service {
                    crate::tracking::TrackerService::AniList => desktop::tr(
                        "AniList geliştirici sayfasını aç",
                        "Open AniList developer page",
                    ),
                    crate::tracking::TrackerService::MyAnimeList => desktop::tr(
                        "MyAnimeList API sayfasını aç",
                        "Open MyAnimeList API page",
                    ),
                };
                if ui
                    .add_enabled_ui(!busy, |ui| {
                        ui_theme::m3_button(
                            ui,
                            pal,
                            ButtonKind::Tonal,
                            page_label,
                            Some(Icon::Globe),
                            true,
                        )
                    })
                    .inner
                    .clicked()
                {
                    open_page = true;
                }
                if ui_theme::m3_button(
                    ui,
                    pal,
                    ButtonKind::Text,
                    desktop::tr("Bağlantı adresini kopyala", "Copy redirect URL"),
                    None,
                    true,
                )
                .clicked()
                {
                    copy_redirect = true;
                }
            });
            if open_page {
                let url = match service {
                    crate::tracking::TrackerService::AniList => {
                        "https://anilist.co/settings/developer"
                    }
                    crate::tracking::TrackerService::MyAnimeList => {
                        "https://myanimelist.net/apiconfig"
                    }
                };
                if let Err(error) = open_external_url(url) {
                    self.tracking_error = Some(error);
                }
            }
            if copy_redirect {
                ctx.copy_text(crate::tracking::OAUTH_REDIRECT_URI.to_string());
                self.tracking_message = Some(
                    crate::trf!(
                        "Yönlendirme adresi kopyalandı: {}",
                        "Redirect URL copied: {}",
                        crate::tracking::OAUTH_REDIRECT_URI
                    )
                    .to_string(),
                );
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let id_w = (ui.available_width() - 150.0).max(140.0);
                ui.add_enabled_ui(!busy, |ui| {
                    ui.add_sized(
                        [id_w, 32.0],
                        egui::TextEdit::singleline(&mut self.tracking_client_id_input)
                            .font(ui_theme::font_regular(13.0))
                            .text_color(pal.on_surface)
                            .hint_text(desktop::tr("Client ID", "Client ID")),
                    );
                });
            });
            if service == crate::tracking::TrackerService::MyAnimeList {
                ui.add_enabled_ui(!busy, |ui| {
                    ui.add_sized(
                        [ui.available_width().max(140.0), 32.0],
                        egui::TextEdit::singleline(&mut self.tracking_client_secret_input)
                            .password(true)
                            .font(ui_theme::font_regular(13.0))
                            .text_color(pal.on_surface)
                            .hint_text(desktop::tr(
                                "Client Secret (isteğe bağlı)",
                                "Client Secret (optional)",
                            )),
                    );
                });
            }
        }

        // Keep manual token entry and custom API client fallback available in a collapsed
        // section so the normal flow stays one-click.
        ui.add_space(6.0);
        let mut connect_now = false;
        let mut open_token_page = false;
        egui::CollapsingHeader::new(desktop::tr(
            "Gelişmiş: elle token yapıştır",
            "Advanced: paste token manually",
        ))
        .id_salt(("tracking_advanced", service.id()))
        .default_open(false)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let edit_w = (ui.available_width() - 190.0).max(140.0);
                ui.add_enabled_ui(!busy, |ui| {
                    ui.add_sized(
                        [edit_w, 32.0],
                        egui::TextEdit::singleline(&mut self.tracking_token_input)
                            .password(true)
                            .font(ui_theme::font_regular(13.0))
                            .text_color(pal.on_surface)
                            .hint_text(crate::i18n::t("Erişim anahtarı (token)")),
                    );
                });
                if ui
                    .add_enabled_ui(!busy, |ui| {
                        ui_theme::m3_button(
                            ui,
                            pal,
                            ButtonKind::Tonal,
                            crate::i18n::t("Bağlan"),
                            Some(Icon::Check),
                            true,
                        )
                    })
                    .inner
                    .clicked()
                {
                    connect_now = true;
                }
            });
            ui.add_space(4.0);
            if ui_theme::m3_button(
                ui,
                pal,
                ButtonKind::Text,
                desktop::tr("Token / API sayfasını aç", "Open token / API page"),
                Some(Icon::Globe),
                !busy,
            )
            .clicked()
            {
                open_token_page = true;
            }
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(crate::i18n::t(
                        "AniList (anilist.co/settings/developer) veya MyAnimeList (myanimelist.net/apiconfig) üzerinden aldığınız OAuth erişim anahtarını yapıştırın. Anahtar yalnızca bu cihazda saklanır.",
                    ))
                    .font(ui_theme::font_regular(11.5))
                    .color(pal.on_surface_variant),
                )
                .wrap(),
            );
        });
        if open_token_page {
            let url = match service {
                crate::tracking::TrackerService::AniList => "https://anilist.co/settings/developer",
                crate::tracking::TrackerService::MyAnimeList => "https://myanimelist.net/apiconfig",
            };
            if let Err(error) = open_external_url(url) {
                self.tracking_error = Some(error);
            }
        }
        if connect_now {
            self.start_tracking_connect(ctx);
        }
    }

    fn start_tracking_oauth(&mut self, ctx: &egui::Context) {
        if self.tracking_busy || self.tracking_search_busy {
            return;
        }
        let service = self.tracking_service;
        let preset_id = crate::tracking::preset_client_id(service);
        let client_id = if preset_id.is_empty() {
            self.tracking_client_id_input.trim().to_string()
        } else {
            preset_id
        };
        if client_id.is_empty() {
            self.tracking_error = Some(
                desktop::tr(
                    "Önce API sayfasından aldığınız Client ID'yi girin.",
                    "Enter the Client ID from the API page first.",
                )
                .into(),
            );
            self.tracking_message = None;
            return;
        }
        let client_secret = if crate::tracking::has_preset_client(service) {
            crate::tracking::preset_client_secret(service)
        } else if service == crate::tracking::TrackerService::MyAnimeList {
            self.tracking_client_secret_input.trim().to_string()
        } else {
            String::new()
        };
        let listener = match crate::tracking::bind_oauth_listener() {
            Ok(listener) => listener,
            Err(error) => {
                self.tracking_error = Some(error);
                self.tracking_message = None;
                return;
            }
        };
        let flow = match service {
            crate::tracking::TrackerService::AniList => crate::tracking::OAuthFlow::AniListImplicit,
            crate::tracking::TrackerService::MyAnimeList => {
                crate::tracking::OAuthFlow::MyAnimeListCode
            }
        };
        let state = if flow == crate::tracking::OAuthFlow::MyAnimeListCode {
            crate::tracking::oauth_state()
        } else {
            String::new()
        };
        let verifier = if flow == crate::tracking::OAuthFlow::MyAnimeListCode {
            crate::tracking::pkce_verifier()
        } else {
            String::new()
        };
        let url = match flow {
            crate::tracking::OAuthFlow::AniListImplicit => crate::tracking::anilist_authorize_url(
                &client_id,
                crate::tracking::OAUTH_REDIRECT_URI,
            ),
            crate::tracking::OAuthFlow::MyAnimeListCode => crate::tracking::mal_authorize_url(
                &client_id,
                crate::tracking::OAUTH_REDIRECT_URI,
                &state,
                &verifier,
            ),
        };
        if let Err(error) = open_external_url(&url) {
            self.tracking_error = Some(error);
            self.tracking_message = None;
            return;
        }
        self.tracking
            .client_ids
            .insert(service.id().to_string(), client_id.clone());
        if client_secret.is_empty() {
            self.tracking.client_secrets.remove(service.id());
        } else {
            self.tracking
                .client_secrets
                .insert(service.id().to_string(), client_secret.clone());
        }
        self.tracking.save();
        self.tracking_busy = true;
        self.tracking_oauth_pending = true;
        self.tracking_error = None;
        self.tracking_message = None;
        let tx = self.ext_tx.clone();
        let ctx2 = ctx.clone();
        thread::spawn(move || {
            let result = (|| -> Result<TrackOAuthSuccess, String> {
                let callback = crate::tracking::wait_for_oauth(
                    listener,
                    flow,
                    &state,
                    std::time::Duration::from_secs(180),
                )?;
                if let Some(error) = callback.error {
                    return Err(error);
                }
                let (token, refresh_token, expires_in) = match service {
                    crate::tracking::TrackerService::AniList => {
                        let token = callback.access_token.ok_or_else(|| {
                            desktop::tr(
                                "AniList erişim anahtarı alınamadı.",
                                "Could not obtain the AniList access token.",
                            )
                            .to_string()
                        })?;
                        (token, None, callback.expires_in)
                    }
                    crate::tracking::TrackerService::MyAnimeList => {
                        let code = callback.code.ok_or_else(|| {
                            desktop::tr(
                                "MyAnimeList yetkilendirme kodu alınamadı.",
                                "Could not obtain the MyAnimeList authorization code.",
                            )
                            .to_string()
                        })?;
                        let tokens = crate::tracking::exchange_mal_code(
                            &client_id,
                            &client_secret,
                            &code,
                            &verifier,
                            crate::tracking::OAUTH_REDIRECT_URI,
                        )?;
                        (tokens.access_token, tokens.refresh_token, tokens.expires_in)
                    }
                };
                let account = crate::tracking::verify(service, &token)?;
                Ok(TrackOAuthSuccess {
                    token,
                    account,
                    refresh_token,
                    expires_in,
                    client_id,
                    client_secret,
                })
            })();
            let _ = tx.send(ExtMsg::TrackOAuthDone { service, result });
            ctx2.request_repaint();
        });
    }

    fn start_tracking_connect(&mut self, ctx: &egui::Context) {
        if self.tracking_busy || self.tracking_search_busy {
            return;
        }
        let service = self.tracking_service;
        let token = self.tracking_token_input.trim().to_string();
        if token.is_empty() {
            self.tracking_error = Some(crate::i18n::t("Erişim anahtarı boş.").to_string());
            self.tracking_message = None;
            return;
        }
        self.tracking_busy = true;
        self.tracking_oauth_pending = false;
        self.tracking_error = None;
        self.tracking_message = None;
        let tx = self.ext_tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = crate::tracking::verify(service, &token);
            let _ = tx.send(ExtMsg::TrackConnected { service, result });
            ctx.request_repaint();
        });
    }

    /// Returns a usable access token, refreshing MyAnimeList OAuth tokens shortly before they
    /// expire when a refresh token and client credentials were saved.
    fn tracking_token_for_request(
        &mut self,
        service: crate::tracking::TrackerService,
    ) -> String {
        if service != crate::tracking::TrackerService::MyAnimeList {
            return self.tracking.token(service).to_string();
        }
        let refresh = self
            .tracking
            .refresh_tokens
            .get(service.id())
            .cloned()
            .unwrap_or_default();
        let client_id = self
            .tracking
            .client_ids
            .get(service.id())
            .cloned()
            .unwrap_or_default();
        let client_secret = self
            .tracking
            .client_secrets
            .get(service.id())
            .cloned()
            .unwrap_or_default();
        let expires_at = self
            .tracking
            .expires_at_ms
            .get(service.id())
            .copied()
            .unwrap_or(0);
        if !refresh.is_empty()
            && !client_id.is_empty()
            && expires_at > 0
            && expires_at <= now_ms().saturating_add(120_000)
        {
            match crate::tracking::refresh_mal_token(&client_id, &client_secret, &refresh) {
                Ok(tokens) => {
                    self.tracking
                        .tokens
                        .insert(service.id().to_string(), tokens.access_token.clone());
                    if let Some(new_refresh) = tokens.refresh_token {
                        self.tracking
                            .refresh_tokens
                            .insert(service.id().to_string(), new_refresh);
                    }
                    if let Some(expires_in) = tokens.expires_in {
                        self.tracking.expires_at_ms.insert(
                            service.id().to_string(),
                            now_ms().saturating_add(expires_in.saturating_mul(1000)),
                        );
                    }
                    self.tracking.save();
                    self.tracking_token_input = tokens.access_token.clone();
                    return tokens.access_token;
                }
                Err(error) => {
                    self.tracking_error = Some(
                        crate::trf!(
                            "MyAnimeList oturumu yenilenemedi: {error}. Lütfen yeniden bağlanın.",
                            "Could not refresh MyAnimeList session: {error}. Please connect again."
                        )
                        .to_string(),
                    );
                    return String::new();
                }
            }
        }
        self.tracking.token(service).to_string()
    }

    fn tracking_read_chapters(&self, manga_idx: usize) -> u32 {
        let Some(manga) = self.mangas.get(manga_idx) else {
            return 0;
        };
        let Some(chapters) = manga.chapters.as_ref() else {
            return 0;
        };
        chapters
            .iter()
            .filter(|chapter| {
                self.progress
                    .get(&manga.name, &chapter.name)
                    .is_some_and(progress_is_completed)
            })
            .count() as u32
    }

    fn start_tracking_search(&mut self, ctx: &egui::Context) {
        if self.tracking_busy || self.tracking_search_busy {
            return;
        }
        let query = self.tracking_query.trim().to_string();
        if query.is_empty() {
            self.tracking_error =
                Some(crate::i18n::t("Aramak için bir manga adı yazın.").to_string());
            self.tracking_results.clear();
            return;
        }
        let service = self.tracking_service;
        self.tracking_error = None;
        let token = self.tracking_token_for_request(service);
        if token.trim().is_empty() {
            if self.tracking_error.is_none() {
                self.tracking_error = Some(
                    crate::trf!(
                        "Önce {} hesabına bağlanın.",
                        "Connect to {} first.",
                        service.label()
                    )
                    .to_string(),
                );
            }
            self.tracking_results.clear();
            return;
        }
        self.tracking_search_gen += 1;
        let generation = self.tracking_search_gen;
        self.tracking_search_busy = true;
        self.tracking_error = None;
        self.tracking_results.clear();
        let tx = self.ext_tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = crate::tracking::search(service, &token, &query);
            let _ = tx.send(ExtMsg::TrackSearchDone {
                generation,
                service,
                result,
            });
            ctx.request_repaint();
        });
    }

    fn queue_tracking_sync(&mut self, ctx: &egui::Context, manga_name: &str) {
        let Some(link) = self.tracking.links.get(manga_name).cloned() else {
            return;
        };
        self.tracking_error = None;
        let token = self.tracking_token_for_request(link.service);
        if token.trim().is_empty() {
            if self.tracking_error.is_none() {
                self.tracking_error = Some(
                    crate::trf!(
                        "{} için erişim anahtarı yok. Ayarlar > Takip bölümünden bağlanın.",
                        "No access token for {}. Connect in Settings > Tracking.",
                        link.service.label()
                    )
                    .to_string(),
                );
            }
            return;
        }
        let tx = self.ext_tx.clone();
        let ctx = ctx.clone();
        let manga = manga_name.to_string();
        thread::spawn(move || {
            let result = crate::tracking::update(link.service, &token, &link);
            let _ = tx.send(ExtMsg::TrackSynced { manga, result });
            ctx.request_repaint();
        });
    }

    /// When a chapter is completed, advance the linked tracking entry (never backwards) and
    /// sync it to the remote service in the background.
    fn tracking_progress_changed(&mut self, ctx: &egui::Context, manga_idx: usize) {
        let Some(manga_name) = self.mangas.get(manga_idx).map(|manga| manga.name.clone()) else {
            return;
        };
        if !self.tracking.links.contains_key(&manga_name) {
            return;
        }
        let read = self.tracking_read_chapters(manga_idx);
        let changed = self
            .tracking
            .links
            .get_mut(&manga_name)
            .is_some_and(|link| crate::tracking::advance_progress(link, read));
        if changed {
            self.tracking.save();
            self.queue_tracking_sync(ctx, &manga_name);
        }
    }

    fn open_tracking_dialog(&mut self, manga_idx: usize) {
        self.tracking_dialog_manga = Some(manga_idx);
        self.tracking_query.clear();
        self.tracking_results.clear();
        self.tracking_error = None;
        self.tracking_message = None;
        self.tracking_search_gen += 1;
        self.tracking_search_busy = false;
        self.tracking_token_input = self.tracking.token(self.tracking_service).to_string();
        self.tracking_client_id_input = self
            .tracking
            .client_ids
            .get(self.tracking_service.id())
            .cloned()
            .unwrap_or_default();
        self.tracking_client_secret_input = self
            .tracking
            .client_secrets
            .get(self.tracking_service.id())
            .cloned()
            .unwrap_or_default();
    }

    fn tracking_settings(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        pal: &Palette,
    ) {
        ui.add(
            egui::Label::new(
                egui::RichText::new(crate::i18n::t(
                    "AniList veya MyAnimeList hesabınızı bağlayın. Takip ettiğiniz mangaların okuma ilerlemesi yeni bir bölüm tamamlandığında otomatik olarak eşitlenir.",
                ))
                .font(ui_theme::font_regular(12.0))
                .color(pal.on_surface_variant),
            )
            .wrap(),
        );
        ui.add_space(8.0);
        self.tracking_connect_controls(ui, ctx, pal);
        ui.add_space(10.0);
        ui_theme::divider(ui, pal);
        ui.add_space(10.0);
        ui.label(
            egui::RichText::new(crate::i18n::t("Takip edilen mangalar"))
                .font(ui_theme::font_medium(14.0))
                .color(pal.on_surface),
        );
        ui.add_space(4.0);
        if self.tracking.links.is_empty() {
            ui.label(
                egui::RichText::new(crate::i18n::t(
                    "Henüz takip edilen manga yok. Bir manganın detay sayfasındaki Takip düğmesini kullanın.",
                ))
                .font(ui_theme::font_regular(12.0))
                .color(pal.on_surface_variant),
            );
        } else {
            let mut names: Vec<String> = self.tracking.links.keys().cloned().collect();
            names.sort_by_key(|name| name.to_lowercase());
            let mut remove: Option<String> = None;
            for name in names {
                let Some(link) = self.tracking.links.get(&name).cloned() else {
                    continue;
                };
                egui::Frame::none()
                    .fill(pal.surface_high)
                    .rounding(egui::Rounding::same(10.0))
                    .inner_margin(egui::Margin::symmetric(10.0, 8.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&name)
                                            .font(ui_theme::font_medium(13.5))
                                            .color(pal.on_surface),
                                    )
                                    .truncate(),
                                );
                                let progress = if let Some(total) = link.total {
                                    format!("{} / {total}", link.progress)
                                } else {
                                    link.progress.to_string()
                                };
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} · {} · {}",
                                        link.service.label(),
                                        link.status.label(),
                                        progress
                                    ))
                                    .font(ui_theme::font_regular(11.5))
                                    .color(pal.on_surface_variant),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui_theme::icon_button(
                                        ui,
                                        pal,
                                        Icon::Close,
                                        crate::i18n::t("Takibi kaldır"),
                                    )
                                    .clicked()
                                    {
                                        remove = Some(name.clone());
                                    }
                                },
                            );
                        });
                    });
                ui.add_space(5.0);
            }
            if let Some(name) = remove {
                self.tracking.links.remove(&name);
                self.tracking.save();
            }
        }
        if let Some(message) = &self.tracking_message {
            ui.add_space(8.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(message)
                        .font(ui_theme::font_medium(12.5))
                        .color(pal.primary),
                )
                .wrap(),
            );
        }
        if let Some(error) = &self.tracking_error {
            ui.add_space(8.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(error)
                        .font(ui_theme::font_regular(12.5))
                        .color(pal.error),
                )
                .wrap(),
            );
        }
    }

    fn tracking_dialog(&mut self, ctx: &egui::Context) {
        let Some(manga_idx) = self.tracking_dialog_manga else {
            return;
        };
        let Some(manga_name) = self.mangas.get(manga_idx).map(|manga| manga.name.clone()) else {
            self.tracking_dialog_manga = None;
            return;
        };
        let pal = self.pal();
        let mut close = false;
        let card_w = 460.0_f32.min(ctx.screen_rect().width() - 32.0);
        egui::Area::new(egui::Id::new("track_dialog_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(ctx.screen_rect().min)
            .show(ctx, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(ctx.screen_rect().size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(150));
                if response.clicked() {
                    close = true;
                }
            });
        egui::Area::new(egui::Id::new("track_dialog_card"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(pal.surface_high)
                    .rounding(egui::Rounding::same(24.0))
                    .stroke(egui::Stroke::new(1.0, pal.outline_variant))
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 8.0),
                        blur: 28.0,
                        spread: 0.0,
                        color: egui::Color32::from_black_alpha(140),
                    })
                    .inner_margin(egui::Margin::same(22.0))
                    .show(ui, |ui| {
                        ui.set_width(card_w - 44.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(crate::i18n::t("Takip"))
                                    .font(ui_theme::font_bold(20.0))
                                    .color(pal.on_surface),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui_theme::icon_button(
                                        ui,
                                        &pal,
                                        Icon::Close,
                                        crate::i18n::t("Kapat"),
                                    )
                                    .clicked()
                                    {
                                        close = true;
                                    }
                                },
                            );
                        });
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&manga_name)
                                    .font(ui_theme::font_medium(13.5))
                                    .color(pal.primary),
                            )
                            .truncate(),
                        );
                        ui.add_space(8.0);
                        if let Some(mut link) = self.tracking.links.get(&manga_name).cloned() {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!(
                                        "{} · {}",
                                        link.service.label(),
                                        link.title
                                    ))
                                    .font(ui_theme::font_regular(13.0))
                                    .color(pal.on_surface_variant),
                                )
                                .wrap(),
                            );
                            ui.add_space(8.0);
                            ui.label(
                                egui::RichText::new(crate::i18n::t("Durum"))
                                    .font(ui_theme::font_medium(13.0))
                                    .color(pal.on_surface),
                            );
                            ui.horizontal_wrapped(|ui| {
                                for status in crate::tracking::TrackStatus::ALL {
                                    if ui_theme::chip(ui, &pal, status.label(), link.status == status)
                                        .clicked()
                                    {
                                        link.status = status;
                                    }
                                }
                            });
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(crate::i18n::t("Okunan bölüm"))
                                        .font(ui_theme::font_medium(13.0))
                                        .color(pal.on_surface),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut link.progress)
                                        .speed(1.0)
                                        .clamp_range(0..=99999u32),
                                );
                                if let Some(total) = link.total {
                                    ui.label(
                                        egui::RichText::new(format!("/ {total}"))
                                            .font(ui_theme::font_regular(12.5))
                                            .color(pal.on_surface_variant),
                                    );
                                }
                            });
                            ui.add_space(8.0);
                            ui.label(
                                egui::RichText::new(crate::i18n::t("Puan"))
                                    .font(ui_theme::font_medium(13.0))
                                    .color(pal.on_surface),
                            );
                            ui.horizontal_wrapped(|ui| {
                                if ui_theme::chip(ui, &pal, crate::i18n::t("Yok"), link.score == 0)
                                    .clicked()
                                {
                                    link.score = 0;
                                }
                                for score in 1..=10u8 {
                                    if ui_theme::chip(ui, &pal, &score.to_string(), link.score == score)
                                        .clicked()
                                    {
                                        link.score = score;
                                    }
                                }
                            });
                            if self.tracking.links.get(&manga_name) != Some(&link) {
                                self.tracking.links.insert(manga_name.clone(), link.clone());
                                self.tracking.save();
                            }
                            ui.add_space(12.0);
                            ui.horizontal_wrapped(|ui| {
                                if ui_theme::m3_button(
                                    ui,
                                    &pal,
                                    ButtonKind::Filled,
                                    crate::i18n::t("Şimdi eşitle"),
                                    Some(Icon::Check),
                                    !(self.tracking_busy || self.tracking_search_busy),
                                )
                                .clicked()
                                {
                                    self.queue_tracking_sync(ctx, &manga_name);
                                }
                                if ui_theme::m3_button(
                                    ui,
                                    &pal,
                                    ButtonKind::Outlined,
                                    crate::i18n::t("Takibi kaldır"),
                                    Some(Icon::Close),
                                    true,
                                )
                                .clicked()
                                {
                                    self.tracking.links.remove(&manga_name);
                                    self.tracking.save();
                                    self.tracking_message = Some(
                                        crate::trf!(
                                            "\"{manga_name}\" takibi kaldırıldı.",
                                            "\"{manga_name}\" untracked."
                                        )
                                        .to_string(),
                                    );
                                    self.tracking_error = None;
                                }
                                if ui_theme::m3_button(
                                    ui,
                                    &pal,
                                    ButtonKind::Text,
                                    crate::i18n::t("Kapat"),
                                    None,
                                    true,
                                )
                                .clicked()
                                {
                                    close = true;
                                }
                            });
                        } else {
                            self.tracking_connect_controls(ui, ctx, &pal);
                            ui.add_space(8.0);
                            ui_theme::divider(ui, &pal);
                            ui.add_space(8.0);
                            let service = self.tracking_service;
                            let connected = !self.tracking.token(service).trim().is_empty();
                            if !connected {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(crate::trf!(
                                            "{} hesabına bağlanmadan manga arayamazsınız.",
                                            "Connect to {} to search for manga.",
                                            service.label()
                                        ))
                                        .font(ui_theme::font_regular(12.5))
                                        .color(pal.on_surface_variant),
                                    )
                                    .wrap(),
                                );
                            } else {
                                ui.label(
                                    egui::RichText::new(crate::trf!(
                                        "{} üzerinde manga ara",
                                        "Search manga on {}",
                                        service.label()
                                    ))
                                    .font(ui_theme::font_medium(13.0))
                                    .color(pal.on_surface),
                                );
                                ui.add_space(4.0);
                                let mut search_now = false;
                                ui.horizontal(|ui| {
                                    let edit_w = (ui.available_width() - 86.0).max(120.0);
                                    let resp = ui.add_sized(
                                        [edit_w, 32.0],
                                        egui::TextEdit::singleline(&mut self.tracking_query)
                                            .font(ui_theme::font_regular(13.0))
                                            .text_color(pal.on_surface)
                                            .hint_text(crate::i18n::t("Manga adı")),
                                    );
                                    if resp.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                    {
                                        search_now = true;
                                    }
                                    if ui
                                        .add_enabled_ui(
                                            !(self.tracking_busy || self.tracking_search_busy),
                                            |ui| {
                                                ui_theme::m3_button(
                                                    ui,
                                                    &pal,
                                                    ButtonKind::Filled,
                                                    crate::i18n::t("Ara"),
                                                    Some(Icon::Search),
                                                    true,
                                                )
                                            },
                                        )
                                        .inner
                                        .clicked()
                                    {
                                        search_now = true;
                                    }
                                });
                                if search_now {
                                    self.start_tracking_search(ctx);
                                }
                                if self.tracking_search_busy {
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.label(crate::i18n::t("Aranıyor..."));
                                    });
                                }
                                if !self.tracking_results.is_empty() {
                                    ui.add_space(6.0);
                                    let mut attach: Option<crate::tracking::TrackSearchResult> =
                                        None;
                                    let results = self.tracking_results.clone();
                                    egui::ScrollArea::vertical()
                                        .id_salt("tracking_results")
                                        .max_height(240.0)
                                        .show(ui, |ui| {
                                            for result in &results {
                                                egui::Frame::none()
                                                    .fill(pal.surface_container)
                                                    .rounding(egui::Rounding::same(10.0))
                                                    .inner_margin(egui::Margin::symmetric(10.0, 8.0))
                                                    .show(ui, |ui| {
                                                        ui.horizontal(|ui| {
                                                            ui.vertical(|ui| {
                                                                ui.add(
                                                                    egui::Label::new(
                                                                        egui::RichText::new(&result.title)
                                                                            .font(ui_theme::font_medium(13.5))
                                                                            .color(pal.on_surface),
                                                                    )
                                                                    .truncate(),
                                                                );
                                                                if let Some(chapters) = result.chapters {
                                                                    ui.label(
                                                                        egui::RichText::new(crate::trf!(
                                                                            "{} bölüm",
                                                                            "{} chapters",
                                                                            chapters
                                                                        ))
                                                                        .font(ui_theme::font_regular(11.5))
                                                                        .color(pal.on_surface_variant),
                                                                    );
                                                                }
                                                            });
                                                            ui.with_layout(
                                                                egui::Layout::right_to_left(
                                                                    egui::Align::Center,
                                                                ),
                                                                |ui| {
                                                                    if ui_theme::m3_button(
                                                                        ui,
                                                                        &pal,
                                                                        ButtonKind::Tonal,
                                                                        crate::i18n::t("Bağla"),
                                                                        Some(Icon::Plus),
                                                                        true,
                                                                    )
                                                                    .clicked()
                                                                    {
                                                                        attach = Some(result.clone());
                                                                    }
                                                                },
                                                            );
                                                        });
                                                    });
                                                ui.add_space(6.0);
                                            }
                                        });
                                    if let Some(result) = attach {
                                        let read = self.tracking_read_chapters(manga_idx);
                                        let status = if result
                                            .chapters
                                            .is_some_and(|total| total > 0 && read >= total)
                                        {
                                            crate::tracking::TrackStatus::Completed
                                        } else {
                                            crate::tracking::TrackStatus::Reading
                                        };
                                        let link = crate::tracking::TrackLink {
                                            service: result.service,
                                            remote_id: result.remote_id,
                                            title: result.title,
                                            total: result.chapters,
                                            status,
                                            progress: read,
                                            score: 0,
                                        };
                                        self.tracking.links.insert(manga_name.clone(), link);
                                        self.tracking.save();
                                        self.tracking_results.clear();
                                        self.tracking_query.clear();
                                        self.tracking_message = Some(
                                            crate::trf!(
                                                "\"{manga_name}\" takibe alındı.",
                                                "\"{manga_name}\" is now tracked."
                                            )
                                            .to_string(),
                                        );
                                        self.tracking_error = None;
                                        self.queue_tracking_sync(ctx, &manga_name);
                                    }
                                }
                            }
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui_theme::m3_button(
                                            ui,
                                            &pal,
                                            ButtonKind::Tonal,
                                            crate::i18n::t("Kapat"),
                                            None,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            close = true;
                                        }
                                    },
                                );
                            });
                        }
                        if let Some(message) = &self.tracking_message {
                            ui.add_space(8.0);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(message)
                                        .font(ui_theme::font_medium(12.5))
                                        .color(pal.primary),
                                )
                                .wrap(),
                            );
                        }
                        if let Some(error) = &self.tracking_error {
                            ui.add_space(8.0);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(error)
                                        .font(ui_theme::font_regular(12.5))
                                        .color(pal.error),
                                )
                                .wrap(),
                            );
                        }
                    });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if close {
            self.tracking_dialog_manga = None;
            self.tracking_search_gen += 1;
            self.tracking_search_busy = false;
            self.tracking_results.clear();
            self.tracking_error = None;
            self.tracking_message = None;
        }
    }

    fn browse_source_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.pal();
        let Some(source_idx) = self.online_source.filter(|&i| i < self.online_sources.len()) else {
            self.online_source = None;
            return;
        };
        let source = self.online_sources[source_idx].clone();
        let title = display_source_name(&source.name);
        let is_apk = matches!(source.kind, OnlineSourceKind::Apk { .. });
        let mut reload_view = false;
        if self.webview_busy {
            ui.label(desktop::tr("WebView işlemi sürüyor…", "WebView operation in progress…"));
        } else if let Some(message) = &self.webview_message {
            ui.label(message);
        }
        if pal.desktop {
            self.desktop_source(ui, ctx, &pal, &title);
            return;
        }
        let back = screen_top_bar(ui, &pal, &title, true, |ui| {
            self.webview_button(ui, ctx, &pal, true);
            if ui_theme::icon_button(ui, &pal, Icon::Refresh, crate::i18n::t("Yenile")).clicked() {
                reload_view = true;
            }
            tag(
                ui,
                &pal,
                &format!(
                    "{} · {}",
                    language_badge(&source.lang),
                    if is_apk { "APK" } else { "Script" }
                ),
                if is_apk { pal.primary_container } else { pal.tertiary_container },
                if is_apk { pal.on_primary_container } else { pal.on_tertiary_container },
            );
        });
        if back {
            self.online_source = None;
            self.online_results.clear();
            self.online_error = None;
            self.online_searching = false;
            self.online_search_gen += 1;
            return;
        }
        if reload_view {
            self.reload_source(ctx);
        }
        ui.add_space(2.0);
        let mut search_now = false;
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            let field_w = (ui.available_width() - 116.0).max(120.0);
            let resp = ui_theme::search_field(
                ui,
                &pal,
                &mut self.online_query,
                &crate::trf!("{} içinde ara...", "Search in {}...", title),
                field_w,
            );
            let enter = (resp.lost_focus() || resp.has_focus())
                && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(6.0);
            if ui_theme::m3_button(
                ui,
                &pal,
                ButtonKind::Filled,
                crate::i18n::t("Ara"),
                Some(Icon::Search),
                !self.online_searching,
            )
            .clicked()
                || enter
            {
                search_now = true;
            }
        });
        if search_now {
            self.start_online_search(ctx);
        }
        ui.add_space(4.0);
        let mut new_kind: Option<SuggestKind> = None;
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.spacing_mut().item_spacing.x = 6.0;
            if ui_theme::chip(
                ui,
                &pal,
                crate::i18n::t("Önerilenler"),
                self.browse_view == BrowseView::Popular,
            )
            .clicked()
            {
                new_kind = Some(SuggestKind::Popular);
            }
            if ui_theme::chip(
                ui,
                &pal,
                crate::i18n::t("Son Güncellemeler"),
                self.browse_view == BrowseView::Latest,
            )
            .clicked()
            {
                new_kind = Some(SuggestKind::Latest);
            }
            if self.browse_view == BrowseView::Search {
                let query = self.online_query.trim();
                let label = if query.is_empty() {
                    crate::i18n::t("Arama").to_string()
                } else {
                    crate::trf!("Arama: {query}", "Search: {query}")
                };
                ui_theme::chip(ui, &pal, &label, true);
            }
        });
        if let Some(kind) = new_kind {
            let target = match kind {
                SuggestKind::Popular => BrowseView::Popular,
                SuggestKind::Latest => BrowseView::Latest,
            };
            if self.browse_view != target {
                self.start_suggestions(ctx, kind, 1);
            }
        }
        ui.add_space(2.0);
        match self.browse_view {
            BrowseView::Search => self.browse_search_results_ui(ui, ctx, &pal),
            BrowseView::Popular | BrowseView::Latest => {
                self.browse_suggestions_ui(ui, ctx, &pal)
            }
        }
    }

    fn browse_search_results_ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        pal: &Palette,
    ) {
        if self.online_searching && !self.online_results.is_empty() {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                ui.label(
                    egui::RichText::new(crate::i18n::t("Aranıyor..."))
                        .font(ui_theme::font_regular(12.5))
                        .color(pal.primary),
                );
            });
        }
        if let Some(error) = &self.online_error {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(error)
                            .font(ui_theme::font_regular(13.0))
                            .color(pal.error),
                    )
                    .wrap(),
                );
            });
        }
        if self.online_results.is_empty() {
            ui.add_space(18.0);
            if self.online_searching {
                self.empty_state(
                    ui,
                    pal,
                    Icon::Refresh,
                    crate::i18n::t("Aranıyor..."),
                    crate::i18n::t("Kaynaktan sonuçlar getiriliyor."),
                );
            } else if self.online_error.is_none() {
                self.empty_state(
                    ui,
                    pal,
                    Icon::Search,
                    crate::i18n::t("Kaynakta arayın"),
                    crate::i18n::t("Manga adını yazıp Ara'ya basın veya Önerilenler'e dönün."),
                );
            }
            ui.add_space(16.0);
            return;
        }
        let results = std::mem::take(&mut self.online_results);
        let mut open_result: Option<SearchResult> = None;
        let gen = self.online_search_gen;
        egui::ScrollArea::vertical()
            .id_salt(("source_search_scroll", gen))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(6.0);
                let source_idx = self.online_source.unwrap_or(usize::MAX);
                if let Some(idx) = self.online_results_grid(ui, ctx, pal, &results, source_idx) {
                    open_result = results.get(idx).cloned();
                }
                ui.add_space(18.0);
            });
        self.online_results = results;
        if let Some(result) = open_result {
            self.open_online_manga(ctx, &result);
        }
    }

    fn browse_suggestions_ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        pal: &Palette,
    ) {
        let is_latest = self.browse_view == BrowseView::Latest;
        let heading = if is_latest {
            crate::i18n::t("Son Güncellemeler")
        } else {
            crate::i18n::t("Önerilenler")
        };
        let kind = self.suggest_kind;
        let list = self.feeds.list(kind);
        let loading = list.pending.is_some();
        let error = list.error.clone();
        let has_more = list.has_more;
        let page = list.page;
        let scroll_id = match self.online_source.and_then(|idx| self.online_sources.get(idx)) {
            Some(source) => format!("sugg_scroll_{}_{}", source.id, is_latest),
            None => format!("sugg_scroll_none_{is_latest}"),
        };
        let mut retry = false;
        if list.items.is_empty() {
            ui.add_space(16.0);
            if loading {
                self.empty_state(
                    ui,
                    pal,
                    Icon::Refresh,
                    &crate::trf!("{heading} yükleniyor...", "Loading {heading}..."),
                    crate::i18n::t("Kaynaktan manga listesi getiriliyor."),
                );
            } else if let Some(message) = &error {
                ui.vertical_centered(|ui| {
                    ui.add_space(10.0);
                    ui.label(
                        egui::RichText::new(crate::i18n::t("Liste alınamadı"))
                            .font(ui_theme::font_medium(17.0))
                            .color(pal.on_surface),
                    );
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(message)
                                .font(ui_theme::font_regular(12.5))
                                .color(pal.on_surface_variant),
                        )
                        .wrap(),
                    );
                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        retry = ui_theme::m3_button(
                            ui, pal, ButtonKind::Tonal, crate::i18n::t("Tekrar dene"),
                            Some(Icon::Refresh), true,
                        ).clicked();
                        self.webview_button(ui, ctx, pal, false);
                    });
                });
            } else {
                self.empty_state(
                    ui,
                    pal,
                    Icon::Explore,
                    &crate::trf!("{heading} boş", "{heading} is empty"),
                    crate::i18n::t("Bu kaynak liste döndürmedi. Yukarıdaki arama alanını deneyebilirsiniz."),
                );
            }
            ui.add_space(16.0);
            if retry {
                self.request_suggestions(ctx, kind, 1, true);
            }
            return;
        }
        let results = std::mem::take(&mut list.items);
        let mut open_result: Option<SearchResult> = None;
        let mut load_more = false;
        egui::ScrollArea::vertical()
            .id_salt(scroll_id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(6.0);
                let source_idx = self.online_source.unwrap_or(usize::MAX);
                if let Some(idx) = self.online_results_grid(ui, ctx, pal, &results, source_idx) {
                    open_result = results.get(idx).cloned();
                }
                ui.add_space(8.0);
                if let Some(message) = &error {
                    ui.horizontal(|ui| {
                        ui.add_space(18.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(message)
                                    .font(ui_theme::font_regular(12.5))
                                    .color(pal.error),
                            )
                            .wrap(),
                        );
                    });
                    ui.add_space(4.0);
                }
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.add_space(2.0);
                    if has_more {
                        if ui_theme::m3_button(
                            ui,
                            pal,
                            ButtonKind::Outlined,
                            if loading { crate::i18n::t("Yükleniyor...") } else { crate::i18n::t("Daha fazla") },
                            Some(Icon::Refresh),
                            !loading,
                        )
                        .clicked()
                        {
                            load_more = true;
                        }
                    } else if error.is_some() {
                        if ui_theme::m3_button(
                            ui,
                            pal,
                            ButtonKind::Tonal,
                            crate::i18n::t("Tekrar dene"),
                            Some(Icon::Refresh),
                            !loading,
                        )
                        .clicked()
                        {
                            load_more = true;
                        }
                    } else {
                        ui.label(
                            egui::RichText::new(crate::i18n::t("Listenin sonu"))
                                .font(ui_theme::font_regular(12.5))
                                .color(pal.on_surface_variant),
                        );
                    }
                });
                ui.add_space(24.0);
            });
        self.feeds.list(kind).items = results;
        if let Some(result) = open_result {
            self.open_online_manga(ctx, &result);
        }
        if load_more {
            self.start_suggestions(ctx, kind, page + 1);
        }
    }

    fn online_results_grid(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        pal: &Palette,
        results: &[SearchResult],
        source_idx: usize,
    ) -> Option<usize> {
        if pal.desktop {
            return self.desktop_grid(ui, ctx, pal, desktop::Shelf::Catalog(results, source_idx));
        }
        let avail_w = ui.available_width().max(120.0);
        let side_pad = 16.0;
        let spacing = 14.0;
        let inner_w = (avail_w - side_pad * 2.0).max(100.0);
        let cols = (((inner_w + spacing) / (148.0 + spacing)).floor() as usize).clamp(2, 9);
        let cell_w = ((inner_w - spacing * (cols as f32 - 1.0)) / cols as f32).floor().max(80.0);
        let cover_h = (cell_w * 1.44).round();
        let cell_h = cover_h + 72.0;
        let mut clicked = None;
        for (chunk_idx, chunk) in results.chunks(cols).enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(spacing, 0.0);
                ui.add_space(side_pad);
                for (offset, result) in chunk.iter().enumerate() {
                    let result_idx = chunk_idx * cols + offset;
                    let Some((rect, response)) = visible_cover_slot(ui, egui::vec2(cell_w, cell_h)) else {
                        continue;
                    };
                    let texture = self.result_cover(ctx, source_idx, result);
                    let cover_rect = egui::Rect::from_min_size(rect.min, egui::vec2(cell_w, cover_h));
                    if response.hovered() {
                        ui.painter().rect_filled(
                            cover_rect.expand(3.0),
                            egui::Rounding::same(13.0),
                            pal.surface_high,
                        );
                    }
                    ui_theme::paint_cover(ui, &pal, cover_rect, texture.as_ref(), &result.title, 10.0);
                    if response.hovered() {
                        ui.painter().rect_stroke(
                            cover_rect,
                            egui::Rounding::same(10.0),
                            egui::Stroke::new(1.5, pal.primary),
                        );
                    }
                    let lines = ui_theme::wrap_lines(
                        ctx,
                        &result.title,
                        &ui_theme::font_medium(14.0),
                        cell_w - 2.0,
                        2,
                    );
                    for (i, line) in lines.iter().enumerate() {
                        ui.painter().text(
                            egui::pos2(rect.left() + 1.0, cover_rect.bottom() + 9.0 + i as f32 * 19.0),
                            egui::Align2::LEFT_TOP,
                            line,
                            ui_theme::font_medium(14.0),
                            pal.on_surface,
                        );
                    }
                    if !result.author.is_empty() {
                        let author_font = ui_theme::font_regular(12.0);
                        let author = ui_theme::ellipsize(ctx, &result.author, &author_font, cell_w - 2.0);
                        ui.painter().text(
                            egui::pos2(rect.left() + 1.0, cover_rect.bottom() + 48.0),
                            egui::Align2::LEFT_TOP,
                            author,
                            author_font,
                            pal.on_surface_variant,
                        );
                    }
                    if response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if response.clicked() {
                        clicked = Some(result_idx);
                    }
                }
            });
            ui.add_space(12.0);
        }
        clicked
    }

    // ==================================================================== More

    /// Share one small logo texture across the sidebar, More and About.
    fn app_logo(&mut self, ctx: &egui::Context) -> egui::TextureHandle {
        if let Some(texture) = &self.logo_texture {
            return texture.clone();
        }
        const BYTES: &[u8] = include_bytes!("../assets/icon.png");
        let decoded = image::load_from_memory(BYTES).expect("embedded app logo");
        let rgba = decoded.to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        let color = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
        let texture = ctx.load_texture("app-logo", color, egui::TextureOptions::LINEAR);
        self.logo_texture = Some(texture.clone());
        texture
    }

    fn more_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.pal();
        let _ = screen_top_bar(ui, &pal, crate::i18n::t("Daha Fazla"), false, |_ui| {});
        let logo = self.app_logo(ctx);
        let installed_count = self.installed.len() + self.script_exts.len();
        let source_count = self.online_sources.len();
        let mut action: Option<MorePage> = None;
        let mut browse = false;
        egui::ScrollArea::vertical()
            .id_salt("more_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    let card_w = (ui.available_width() - 16.0).max(200.0);
                    egui::Frame::none()
                        .fill(pal.surface_container)
                        .rounding(egui::Rounding::same(22.0))
                        .stroke(egui::Stroke::new(
                            1.0,
                            Palette::alpha(pal.outline_variant, if pal.is_dark { 85 } else { 120 }),
                        ))
                        .inner_margin(egui::Margin::symmetric(18.0, 16.0))
                        .show(ui, |ui| {
                            ui.set_width(card_w - 36.0);
                            ui.horizontal(|ui| {
                                let (logo_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(52.0, 52.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().image(
                                    logo.id(),
                                    logo_rect,
                                    egui::Rect::from_min_max(
                                        egui::pos2(0.0, 0.0),
                                        egui::pos2(1.0, 1.0),
                                    ),
                                    egui::Color32::WHITE,
                                );
                                ui.add_space(10.0);
                                ui.vertical(|ui| {
                                    ui.label(
                                        egui::RichText::new("Mikeyomi")
                                            .font(ui_theme::font_bold(24.0))
                                            .color(pal.on_surface),
                                    );
                                    ui.label(
                                        egui::RichText::new(crate::i18n::t("Rust • egui masaüstü portu  •  v0.1.0"))
                                            .font(ui_theme::font_regular(12.5))
                                            .color(pal.on_surface_variant),
                                    );
                                });
                            });
                        });
                });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    ui.label(
                        egui::RichText::new(crate::i18n::t("Genel"))
                            .font(ui_theme::font_medium(13.5))
                            .color(pal.primary),
                    );
                });
                ui.add_space(2.0);
                if more_item(
                    ui,
                    &pal,
                    Icon::Extension,
                    crate::i18n::t("Uzantılar"),
                    &crate::trf!("{installed_count} uzantı yüklü", "{installed_count} extensions installed"),
                ) {
                    action = Some(MorePage::Extensions);
                }
                if more_item(
                    ui,
                    &pal,
                    Icon::Folder,
                    crate::i18n::t("Kaynaklar"),
                    &crate::trf!("{source_count} çevrimiçi kaynak", "{source_count} online sources"),
                ) {
                    browse = true;
                }
                if more_item(
                    ui,
                    &pal,
                    Icon::Download,
                    crate::i18n::t("İndirilenler"),
                    &crate::trf!("{} indirilen bölüm", "{} downloaded chapters", self.downloaded.len()),
                ) {
                    action = Some(MorePage::Downloads);
                }
                if more_item(
                    ui,
                    &pal,
                    Icon::Settings,
                    crate::i18n::t("Ayarlar"),
                    crate::i18n::t("Tema, kitaplık ve içerik"),
                ) {
                    action = Some(MorePage::Settings);
                }
                if more_item(
                    ui,
                    &pal,
                    Icon::Info,
                    crate::i18n::t("Hakkında"),
                    &crate::trf!(
                        "Sürüm {} ve lisanslar",
                        "Version {} and licenses",
                        env!("CARGO_PKG_VERSION")
                    ),
                ) {
                    action = Some(MorePage::About);
                }
                ui.add_space(18.0);
            });
        if browse {
            self.tab = Tab::Browse;
            self.online_source = None;
        }
        if let Some(page) = action {
            self.more_page = page;
        }
    }

    fn extensions_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.pal();
        let mut refresh = false;
        let back = screen_top_bar(ui, &pal, crate::i18n::t("Uzantılar"), !pal.desktop, |ui| {
            if ui_theme::icon_button(ui, &pal, Icon::Refresh, crate::i18n::t("Depoları yenile")).clicked() {
                refresh = true;
            }
            if pal.desktop {
                self.extension_view_switch(ui, &pal);
            }
        });
        if back {
            if self.tab == Tab::Browse && self.browse_extensions_open {
                self.browse_extensions_open = false;
            } else {
                self.more_page = MorePage::Root;
            }
            return;
        }
        // Reading and browsing installed extensions do not need the repository indexes.
        if refresh || (self.catalogs.is_empty() && self.repo_errors.is_empty() && self.repo_loading.is_empty()) {
            self.refresh_repos(ctx);
        }
        let total_w = ui.available_width();
        let total_h = ui.available_height();
        let left_w = (total_w * 0.36).clamp(310.0, 380.0);
        let divider_w = 1.0;
        let right_w = (total_w - left_w - divider_w).max(260.0);
        let mut new_repo_text = self.new_repo_url.clone();
        let mut actions: (Option<String>, Option<String>) = (None, None);
        if pal.desktop {
            if self.extensions_tabs(ui, &pal) == desktop::ExtensionsPage::Repositories {
                actions = self.desktop_repositories(ui, &pal, &mut new_repo_text);
            } else {
                self.extensions_right_ui(ui, ctx, &pal, total_w);
            }
        } else {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(left_w, total_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(left_w);
                        actions = self.extensions_left_ui(ui, &pal, left_w, &mut new_repo_text);
                    },
                );
                ui.allocate_ui_with_layout(
                    egui::vec2(divider_w, total_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(divider_w, total_h), egui::Sense::hover());
                        ui.painter().line_segment(
                            [rect.center_top(), rect.center_bottom()],
                            egui::Stroke::new(1.0_f32, Palette::alpha(pal.outline_variant, 150)),
                        );
                    },
                );
                ui.allocate_ui_with_layout(
                    egui::vec2(right_w, total_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(right_w);
                        self.extensions_right_ui(ui, ctx, &pal, right_w);
                    },
                );
            });
        }
        let (add_request, remove_repo) = actions;
        if self.new_repo_url != new_repo_text {
            self.new_repo_url = new_repo_text;
        }
        if let Some(url) = add_request {
            if url.is_empty() {
                self.ext_status = Some((crate::i18n::t("Önce bir depo URL'si girin").to_string(), true));
            } else {
                self.add_repo(ctx, &url);
            }
        }
        if let Some(url) = remove_repo {
            self.repos.retain(|repo| repo.index_url != url);
            self.catalogs.remove(&url);
            self.repo_errors.remove(&url);
            self.repo_loading.remove(&url);
            let _ = extensions::save_repos(&self.repos);
            self.ext_status = Some((crate::i18n::t("Depo kaldırıldı").to_string(), false));
        }
    }

    fn extensions_left_ui(
        &self,
        ui: &mut egui::Ui,
        pal: &Palette,
        left_w: f32,
        new_repo_text: &mut String,
    ) -> (Option<String>, Option<String>) {
        let mut add_request: Option<String> = None;
        let mut remove_repo: Option<String> = None;
        let pad = 12.0;
        let inner_w = (left_w - pad * 2.0 - 24.0).max(170.0);
        egui::ScrollArea::vertical()
            .id_salt("extensions_left")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    ui.label(
                        egui::RichText::new(crate::i18n::t("Depolar"))
                            .font(ui_theme::font_medium(16.0))
                            .color(pal.on_surface),
                    );
                });
                ui.add_space(2.0);
                if self.repos.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(pad);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(crate::i18n::t("Henüz depo yok. Aşağıdan bir depo URL'si ekleyin."))
                                    .font(ui_theme::font_regular(12.5))
                                    .color(pal.on_surface_variant),
                            )
                            .wrap(),
                        );
                    });
                    ui.add_space(2.0);
                }
                for repo in &self.repos {
                    ui.horizontal(|ui| {
                        ui.add_space(pad);
                        egui::Frame::none()
                            .fill(pal.surface_low)
                            .rounding(egui::Rounding::same(16.0))
                            .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                            .show(ui, |ui| {
                                ui.vertical(|ui| {
                                ui.set_width(inner_w);
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui_theme::icon_button(ui, pal, Icon::Trash, crate::i18n::t("Depoyu kaldır")).clicked() {
                                        remove_repo = Some(repo.index_url.clone());
                                    }
                                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                        ui.vertical(|ui| {
                                            let loading = self.repo_loading.contains(&repo.index_url);
                                            let title = format!(
                                                "{}{}",
                                                repo.name,
                                                if loading { " ..." } else { "" }
                                            );
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(title)
                                                        .font(ui_theme::font_medium(15.0))
                                                        .color(pal.on_surface),
                                                )
                                                .truncate(),
                                            );
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(format!(
                                                        "{}  •  {}",
                                                        repo.badge_label, repo.index_url
                                                    ))
                                                    .font(ui_theme::font_regular(11.5))
                                                    .color(pal.on_surface_variant),
                                                )
                                                .truncate(),
                                            );
                                        });
                                    });
                                });
                                if let Some(error) = self.repo_errors.get(&repo.index_url) {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(error)
                                                .font(ui_theme::font_regular(12.0))
                                                .color(pal.error),
                                        )
                                        .wrap(),
                                    );
                                }
                                });
                            });
                    });
                    ui.add_space(6.0);
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    egui::Frame::none()
                        .fill(pal.surface_low)
                        .rounding(egui::Rounding::same(16.0))
                        .inner_margin(egui::Margin::symmetric(12.0, 10.0))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                            ui.set_width(inner_w);
                            rounded_input(
                                ui,
                                pal,
                                new_repo_text,
                                crate::i18n::t("Depo URL'si (index.json / index.pb)"),
                                inner_w - 2.0,
                            );
                            ui.add_space(8.0);
                            if ui_theme::m3_button(ui, pal, ButtonKind::Tonal, crate::i18n::t("Depo ekle"), Some(Icon::Plus), true).clicked() {
                                add_request = Some(new_repo_text.trim().to_string());
                            }
                            });
                        });
                });
                ui.add_space(8.0);
                if let Some((message, is_error)) = &self.ext_status {
                    ui.horizontal(|ui| {
                        ui.add_space(pad + 2.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(message)
                                    .font(ui_theme::font_regular(12.5))
                                    .color(if *is_error { pal.error } else { pal.primary }),
                            )
                            .wrap(),
                        );
                    });
                    ui.add_space(4.0);
                }
                ui.add_space(14.0);
            });
        (add_request, remove_repo)
    }

    fn extensions_right_ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        pal: &Palette,
        right_w: f32,
    ) {
        let mut selected = self.settings.reading_languages();
        if pal.desktop {
            self.extension_filters(ui, pal, &mut selected);
        } else {
            ui.add_space(8.0);
            {
                let filter = &mut self.ext_filter.search;
                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    let field_w = (right_w - 14.0 - 104.0).max(120.0);
                    let _ = ui_theme::search_field(
                        ui,
                        pal,
                        filter,
                        crate::i18n::t("Uzantılarda ara..."),
                        field_w,
                    );
                });
            }
            ui.add_space(4.0);
            {
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    ui.label(
                        egui::RichText::new(crate::trf!("Okuma dilleri", "Reading languages"))
                            .font(ui_theme::font_medium(12.5))
                            .color(pal.on_surface_variant),
                    );
                });
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    self.extension_languages(ui, pal, &mut selected);
                });
                ui.add_space(4.0);
                {
                    let show_nsfw = &mut self.show_nsfw;
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        ui.label(
                            egui::RichText::new(crate::i18n::t("NSFW kaynaklarını göster"))
                                .font(ui_theme::font_regular(13.0))
                                .color(pal.on_surface_variant),
                        );
                        ui.add_space(8.0);
                        ui_theme::toggle_switch(ui, pal, show_nsfw);
                    });
                }
                ui.add_space(2.0);
            }
        }
        let (install_request, uninstall_request) = self.catalog_ui(ui, ctx, pal, &selected);
        if let Some(extension) = install_request {
            self.install_extension(ctx, &extension);
        }
        if let Some(pkg) = uninstall_request {
            self.uninstall_extension(ctx, &pkg);
        }
    }

    fn extension_languages(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        selected: &mut Vec<String>,
    ) {
        if language_select(ui, pal, "ext", selected, &mut self.ext_lang_open, || {
            let mut counts = HashMap::new();
            let mut packages = HashSet::new();
            let mut seen = HashSet::new();
            for extension in self.catalogs.values().flatten() {
                if !self.show_nsfw && extension.content_warning.is_nsfw() {
                    continue;
                }
                packages.insert(&extension.pkg_name);
                for lang in extension.languages() {
                    let code = lang.to_ascii_lowercase();
                    if seen.insert((&extension.pkg_name, code.clone())) {
                        *counts.entry(code).or_default() += 1;
                    }
                }
            }
            (packages.len(), counts)
        }) {
            self.settings.reading_languages = Some(selected.to_vec());
            self.settings.save();
        }
    }

    fn catalog_ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        pal: &Palette,
        selected: &[String],
    ) -> (Option<AvailableExtension>, Option<String>) {
        let mut uninstall_request: Option<String> = None;
        let mut install_pkg: Option<String> = None;
        let page = if pal.desktop {
            self.desktop.extensions_page
        } else {
            None
        };
        let entries = CatalogRow::collect(
            &self.repos,
            &self.catalogs,
            &self.installed,
            selected,
            if pal.desktop { self.desktop.packages() } else { &self.ext_filter },
            self.show_nsfw,
            page,
        );
        let installed_only = page == Some(desktop::ExtensionsPage::Installed);
        if pal.desktop {
            return self.desktop_packages(ui, ctx, pal, &entries, selected, installed_only);
        }
        let loading = self.repo_loading.len();
        let mut summary = crate::trf!(
            "{} uzantı  •  {} yüklü",
            "{} extensions  •  {} installed",
            entries.len(),
            self.installed.len()
        );
        if loading > 0 {
            summary.push_str(&crate::trf!(
                "  •  {loading} depo yükleniyor",
                "  •  loading {loading} repositories"
            ));
        }
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            ui.label(
                egui::RichText::new(summary)
                    .font(ui_theme::font_regular(12.0))
                    .color(pal.on_surface_variant),
            );
        });
        ui.add_space(4.0);
        if entries.is_empty() {
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                ui.label(
                    egui::RichText::new(if self.repos.is_empty() {
                        crate::i18n::t("Katalog için önce bir depo ekleyin.")
                    } else {
                        crate::i18n::t("Katalogda eşleşen uzantı yok.")
                    })
                    .font(ui_theme::font_regular(13.0))
                    .color(pal.on_surface_variant),
                );
            });
            return (None, uninstall_request);
        }
        let row_height = 68.0;
        egui::ScrollArea::vertical()
            .id_salt(("catalog_scroll", installed_only))
            .auto_shrink([false, false])
            .show_rows(ui, row_height, entries.len(), |ui, range| {
                for index in range {
                    let extension = &entries[index];
                    let row_rect = egui::Rect::from_min_size(
                        ui.cursor().min,
                        egui::vec2(ui.available_width(), row_height),
                    );
                    let hovered = ui.rect_contains_pointer(row_rect);
                    if hovered {
                        ui.painter().rect_filled(
                            egui::Rect::from_min_max(
                                egui::pos2(row_rect.left() + 10.0, row_rect.top() + 2.0),
                                egui::pos2(row_rect.right() - 10.0, row_rect.bottom() - 2.0),
                            ),
                            egui::Rounding::same(12.0),
                            pal.surface_high,
                        );
                    }
                    let icon_texture = self.extension_icon_texture(
                        ctx,
                        &extension.pkg_name,
                        extension.icon_url.as_deref(),
                    );
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), row_height),
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            ui.add_space(12.0);
                            let busy = self.installing.contains(&extension.pkg_name);
                            if let Some((installed_code, installed_version)) = &extension.installed {
                                if ui_theme::icon_button(ui, pal, Icon::Trash, crate::i18n::t("Kaldır"))
                                    .clicked()
                                {
                                    uninstall_request = Some(extension.pkg_name.clone());
                                }
                                if *installed_code < extension.version_code {
                                    if ui_theme::m3_button(
                                        ui,
                                        pal,
                                        ButtonKind::Tonal,
                                        if busy { "..." } else { crate::i18n::t("Güncelle") },
                                        None,
                                        !busy,
                                    )
                                    .on_hover_text(crate::trf!(
                                        "Yüklü {} → {}",
                                        "Installed {} → {}",
                                        installed_version,
                                        extension.version_name
                                    ))
                                    .clicked()
                                    {
                                        install_pkg = Some(extension.pkg_name.clone());
                                    }
                                } else {
                                    tag(
                                        ui,
                                        pal,
                                        crate::i18n::t("Yüklü"),
                                        pal.tertiary_container,
                                        pal.on_tertiary_container,
                                    );
                                }
                            } else if ui_theme::m3_button(
                                ui,
                                pal,
                                ButtonKind::Tonal,
                                if busy { "..." } else { crate::i18n::t("Yükle") },
                                None,
                                !busy,
                            )
                            .clicked()
                            {
                                install_pkg = Some(extension.pkg_name.clone());
                            }
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.add_space(10.0);
                                let (icon_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(44.0, 44.0),
                                    egui::Sense::hover(),
                                );
                                ui_theme::paint_extension_icon(
                                    ui,
                                    pal,
                                    icon_rect,
                                    icon_texture.as_ref(),
                                    11.0,
                                );
                                ui.add_space(10.0);
                                ui.vertical(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(format!(
                                                "{}  v{}",
                                                extension.name, extension.version_name
                                            ))
                                            .font(ui_theme::font_medium(15.0))
                                            .color(pal.on_surface),
                                        )
                                        .truncate(),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&extension.summary)
                                                .font(ui_theme::font_regular(11.5))
                                                .color(pal.on_surface_variant),
                                        )
                                        .truncate(),
                                    );
                                });
                            });
                        },
                    );
                }
            });
        let install_request = install_pkg.and_then(|pkg| {
            let row = entries.iter().find(|entry| entry.pkg_name == pkg)?;
            row.package(&self.repos, &self.catalogs).cloned()
        });
        (install_request, uninstall_request)
    }

    fn downloads_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.pal();
        let can_clear = !self.downloaded.is_empty() || !self.download_errors.is_empty();
        let mut delete_all_open = false;
        let back = screen_top_bar(ui, &pal, crate::i18n::t("İndirilenler"), !pal.desktop, |ui| {
            if can_clear
                && ui_theme::icon_button(ui, &pal, Icon::Trash, crate::i18n::t("Tüm indirilenleri sil")).clicked()
            {
                delete_all_open = true;
            }
        });
        if back {
            self.more_page = MorePage::Root;
            return;
        }
        if self.folder.unavailable || self.folder.notice.is_some() {
            self.folder_controls(ui, &pal);
        }
        let downloaded_count = self.downloaded.len();
        if can_clear {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                let label = if downloaded_count > 0 {
                    crate::trf!("{downloaded_count} indirilen bölüm", "{downloaded_count} downloaded chapters")
                } else {
                    crate::trf!("{} başarısız kayıt", "{} failed entries", self.download_errors.len())
                };
                ui.label(
                    egui::RichText::new(label)
                        .font(ui_theme::font_regular(13.0))
                        .color(pal.on_surface_variant),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(16.0);
                    if ui_theme::m3_button(
                        ui,
                        &pal,
                        ButtonKind::Tonal,
                        crate::i18n::t("Tüm bölümleri sil"),
                        Some(Icon::Trash),
                        true,
                    )
                    .clicked()
                    {
                        delete_all_open = true;
                    }
                });
            });
        }
        if delete_all_open {
            self.download_confirm = Some(DeleteConfirm::All);
        }
        let mut active_keys: Vec<(String, String)> = self.download_active.keys().cloned().collect();
        active_keys.sort_by(|a, b| {
            a.0.to_lowercase()
                .cmp(&b.0.to_lowercase())
                .then_with(|| local::natural_cmp(&a.1, &b.1))
        });
        let concurrency = self.settings.download_concurrency.max(1);
        let progress = self.download_progress.clone();
        let queue_len = self.download_queue.len();
        let mut failures: Vec<(String, String, String)> = self
            .download_errors
            .iter()
            .map(|((manga, chapter), error)| (manga.clone(), chapter.clone(), error.clone()))
            .collect();
        failures.sort_by(|a, b| {
            a.0.to_lowercase()
                .cmp(&b.0.to_lowercase())
                .then_with(|| local::natural_cmp(&a.1, &b.1))
        });
        let mut items: Vec<(String, String, u64)> = self
            .downloaded
            .iter()
            .map(|((manga, chapter), path)| {
                (
                    manga.clone(),
                    chapter.clone(),
                    std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0),
                )
            })
            .collect();
        items.sort_by(|a, b| {
            a.0.to_lowercase()
                .cmp(&b.0.to_lowercase())
                .then_with(|| local::natural_cmp(&a.1, &b.1))
        });
        let mut delete_request: Option<(String, String)> = None;
        let mut confirm_request: Option<(String, String)> = None;
        let mut open_request: Option<(String, String)> = None;
        let mut cancel_request = false;
        let mut cancel_key_request: Option<(String, String)> = None;
        egui::ScrollArea::vertical()
            .id_salt("downloads_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !active_keys.is_empty() {
                    for key in &active_keys {
                        ui.add_space(6.0);
                        let (done, total) = progress.get(key).copied().unwrap_or((0, 0));
                        ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        let card_w = (ui.available_width() - 16.0).max(200.0);
                        egui::Frame::none()
                            .fill(pal.surface_low)
                            .rounding(egui::Rounding::same(16.0))
                            .inner_margin(egui::Margin::symmetric(14.0, 12.0))
                            .show(ui, |ui| {
                                ui.set_width(card_w - 28.0);
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui_theme::m3_button(
                                                    ui,
                                                    &pal,
                                                    ButtonKind::Text,
                                                    crate::i18n::t("İptal"),
                                                    Some(Icon::Close),
                                                    true,
                                                )
                                                .clicked()
                                                {
                                                    cancel_key_request = Some(key.clone());
                                                }
                                                ui.with_layout(
                                                    egui::Layout::left_to_right(egui::Align::Center),
                                                    |ui| {
                                                        ui.label(
                                                            egui::RichText::new(crate::i18n::t("İndiriliyor"))
                                                                .font(ui_theme::font_medium(13.0))
                                                                .color(pal.primary),
                                                        );
                                                    },
                                                );
                                            },
                                        );
                                    });
                                    ui.add_space(2.0);
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(format!("{}  •  {}", key.0, key.1))
                                                .font(ui_theme::font_medium(15.0))
                                                .color(pal.on_surface),
                                        )
                                        .truncate(),
                                    );
                                    ui.add_space(4.0);
                                    ui.label(
                                        egui::RichText::new(if total > 0 {
                                            crate::trf!("{done} / {total} sayfa", "{done} / {total} pages")
                                        } else {
                                            crate::i18n::t("Sayfa listesi alınıyor...").to_string()
                                        })
                                        .font(ui_theme::font_regular(12.5))
                                        .color(pal.on_surface_variant),
                                    );
                                    ui.add_space(6.0);
                                    let frac = if total > 0 {
                                        (done as f32 / total as f32).clamp(0.0, 1.0)
                                    } else {
                                        0.0
                                    };
                                    let (bar, _) = ui.allocate_exact_size(
                                        egui::vec2((card_w - 28.0).max(50.0), 6.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().rect_filled(
                                        bar,
                                        egui::Rounding::same(3.0),
                                        pal.surface_highest,
                                    );
                                    if frac > 0.0 {
                                        let fill = egui::Rect::from_min_size(
                                            bar.min,
                                            egui::vec2(bar.width() * frac, bar.height()),
                                        );
                                        ui.painter().rect_filled(
                                            fill,
                                            egui::Rounding::same(3.0),
                                            pal.primary,
                                        );
                                    }
                                });
                            });
                        });
                    }
                    if queue_len > 0 || active_keys.len() > 1 {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add_space(18.0);
                            let info = if queue_len > 0 {
                                crate::trf!("Sırada {queue_len} bölüm var  •  aynı anda {} / {concurrency} indiriliyor", "{queue_len} chapters queued  •  downloading {} / {concurrency} at once", active_keys.len().min(concurrency)
                                )
                            } else {
                                crate::trf!("Aynı anda {} / {concurrency} bölüm indiriliyor", "Downloading {} / {concurrency} chapters at once", active_keys.len().min(concurrency)
                                )
                            };
                            ui.label(
                                egui::RichText::new(info)
                                    .font(ui_theme::font_regular(12.5))
                                    .color(pal.on_surface_variant),
                            );
                            if queue_len > 0 {
                                ui.add_space(8.0);
                                if ui_theme::m3_button(
                                    ui,
                                    &pal,
                                    ButtonKind::Text,
                                    crate::i18n::t("Tümünü iptal et"),
                                    Some(Icon::Close),
                                    true,
                                )
                                .clicked()
                                {
                                    cancel_request = true;
                                }
                            }
                        });
                    }
                } else if queue_len > 0 {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add_space(18.0);
                        ui.label(
                            egui::RichText::new(crate::trf!("Sırada {queue_len} bölüm var", "{queue_len} chapters queued"))
                                .font(ui_theme::font_regular(12.5))
                                .color(pal.on_surface_variant),
                        );
                        ui.add_space(8.0);
                        if ui_theme::m3_button(
                            ui,
                            &pal,
                            ButtonKind::Text,
                            crate::i18n::t("İptal et"),
                            Some(Icon::Close),
                            true,
                        )
                        .clicked()
                        {
                            cancel_request = true;
                        }
                    });
                }
                if !failures.is_empty() {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add_space(18.0);
                        ui.label(
                            egui::RichText::new(crate::trf!("Başarısız indirmeler  •  {}", "Failed downloads  •  {}", failures.len()
                            ))
                            .font(ui_theme::font_medium(13.0))
                            .color(pal.error),
                        );
                    });
                    ui.add_space(2.0);
                }
                ui.add_space(6.0);
                if items.is_empty() && failures.is_empty() {
                    if active_keys.is_empty() && queue_len == 0 {
                        self.empty_state(
                            ui,
                            &pal,
                            Icon::Download,
                            crate::i18n::t("İndirilen bölüm yok"),
                            crate::i18n::t("Manga detayında bölümlerin indirme simgesine dokunun."),
                        );
                    } else {
                        ui.add_space(10.0);
                    }
                } else {
                    for (manga, chapter, size) in &items {
                        let (rect, response) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 70.0),
                            egui::Sense::click(),
                        );
                        let inner = egui::Rect::from_min_max(
                            egui::pos2(rect.left() + 10.0, rect.top() + 2.0),
                            egui::pos2(rect.right() - 10.0, rect.bottom() - 2.0),
                        );
                        if response.hovered() {
                            ui.painter().rect_filled(
                                inner,
                                egui::Rounding::same(14.0),
                                pal.surface_high,
                            );
                        }
                        let icon_center = egui::pos2(inner.left() + 34.0, inner.center().y);
                        ui.painter()
                            .circle_filled(icon_center, 22.0, pal.primary_container);
                        ui_theme::paint_icon(
                            ui.painter(),
                            egui::Rect::from_center_size(icon_center, egui::vec2(22.0, 22.0)),
                            Icon::Download,
                            pal.on_primary_container,
                            1.9,
                        );
                        let text_x = icon_center.x + 38.0;
                        let max_w = (inner.right() - 64.0 - text_x).max(80.0);
                        let title_font = ui_theme::font_medium(15.5);
                        let title = ui_theme::ellipsize(ctx, manga, &title_font, max_w);
                        ui.painter().text(
                            egui::pos2(text_x, inner.center().y - 12.0),
                            egui::Align2::LEFT_CENTER,
                            title,
                            title_font,
                            pal.on_surface,
                        );
                        let sub_font = ui_theme::font_regular(13.0);
                        let sub = ui_theme::ellipsize(
                            ctx,
                            &format!("{}  •  {}", chapter, downloads::format_size(*size)),
                            &sub_font,
                            max_w,
                        );
                        ui.painter().text(
                            egui::pos2(text_x, inner.center().y + 8.0),
                            egui::Align2::LEFT_CENTER,
                            sub,
                            sub_font,
                            pal.on_surface_variant,
                        );
                        let del_rect = egui::Rect::from_center_size(
                            egui::pos2(inner.right() - 22.0, inner.center().y),
                            egui::vec2(42.0, 42.0),
                        );
                        let del_resp = ui.interact(
                            del_rect,
                            ui.id().with(("dl_del", manga, chapter)),
                            egui::Sense::click(),
                        );
                        if del_resp.hovered() {
                            ui.painter().circle_filled(del_rect.center(), 20.0, pal.surface_highest);
                        }
                        ui_theme::paint_icon(
                            ui.painter(),
                            egui::Rect::from_center_size(del_rect.center(), egui::vec2(22.0, 22.0)),
                            Icon::Trash,
                            if del_resp.hovered() {
                                pal.error
                            } else {
                                pal.on_surface_variant
                            },
                            1.9,
                        );
                        let trash_clicked = del_resp.clicked();
                        if trash_clicked {
                            confirm_request = Some((manga.clone(), chapter.clone()));
                        }
                        let over_trash = ui
                            .ctx()
                            .pointer_interact_pos()
                            .map(|pos| del_rect.contains(pos))
                            .unwrap_or(false);
                        if response.clicked() && !trash_clicked && !over_trash {
                            open_request = Some((manga.clone(), chapter.clone()));
                        }
                        if response.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                    }
                }
                for (manga, chapter, error) in &failures {
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 70.0),
                        egui::Sense::hover(),
                    );
                    let inner = egui::Rect::from_min_max(
                        egui::pos2(rect.left() + 10.0, rect.top() + 2.0),
                        egui::pos2(rect.right() - 10.0, rect.bottom() - 2.0),
                    );
                    let icon_center = egui::pos2(inner.left() + 34.0, inner.center().y);
                    ui.painter().circle_filled(icon_center, 22.0, pal.error_container);
                    ui_theme::paint_icon(
                        ui.painter(),
                        egui::Rect::from_center_size(icon_center, egui::vec2(20.0, 20.0)),
                        Icon::Close,
                        pal.on_error_container,
                        2.1,
                    );
                    let text_x = icon_center.x + 38.0;
                    let max_w = (inner.right() - 64.0 - text_x).max(80.0);
                    let title_font = ui_theme::font_medium(15.5);
                    let title = ui_theme::ellipsize(ctx, manga, &title_font, max_w);
                    ui.painter().text(
                        egui::pos2(text_x, inner.center().y - 12.0),
                        egui::Align2::LEFT_CENTER,
                        title,
                        title_font,
                        pal.on_surface,
                    );
                    let sub_font = ui_theme::font_regular(12.5);
                    let sub = ui_theme::ellipsize(
                        ctx,
                        &format!("{chapter}  •  {error}"),
                        &sub_font,
                        max_w,
                    );
                    ui.painter().text(
                        egui::pos2(text_x, inner.center().y + 9.0),
                        egui::Align2::LEFT_CENTER,
                        sub,
                        sub_font,
                        pal.error,
                    );
                    let del_rect = egui::Rect::from_center_size(
                        egui::pos2(inner.right() - 22.0, inner.center().y),
                        egui::vec2(42.0, 42.0),
                    );
                    let del_resp = ui.interact(
                        del_rect,
                        ui.id().with(("dl_err_del", manga, chapter)),
                        egui::Sense::click(),
                    );
                    if del_resp.hovered() {
                        ui.painter().circle_filled(del_rect.center(), 20.0, pal.surface_highest);
                    }
                    ui_theme::paint_icon(
                        ui.painter(),
                        egui::Rect::from_center_size(del_rect.center(), egui::vec2(22.0, 22.0)),
                        Icon::Trash,
                        if del_resp.hovered() {
                            pal.error
                        } else {
                            pal.on_surface_variant
                        },
                        1.9,
                    );
                    if del_resp.clicked() {
                        delete_request = Some((manga.clone(), chapter.clone()));
                    }
                }
                ui.add_space(16.0);
            });
        if cancel_request {
            self.cancel_downloads();
        }
        if let Some(key) = cancel_key_request {
            self.cancel_download(&key);
        }
        if let Some(key) = delete_request {
            self.delete_download(&key);
        }
        if let Some((manga, chapter)) = confirm_request {
            self.download_confirm = Some(DeleteConfirm::One(manga, chapter));
        }
        if let Some((manga, chapter)) = open_request {
            self.open_downloaded_chapter(ctx, &manga, &chapter);
        }
        if self.download_confirm.is_some() {
            self.confirm_delete_dialog(ctx, &pal);
        }
    }

    fn settings_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.pal();
        // Key-capture mode: the next non-modifier key press fills the selected slot.
        if let Some((action, slot)) = self.key_capture {
            enum Captured {
                Key(egui::Key),
                Clear,
                Cancel,
            }
            let captured = ctx.input(|i| {
                if i.key_pressed(egui::Key::Escape) {
                    return Some(Captured::Cancel);
                }
                if i.key_pressed(egui::Key::Backspace) || i.key_pressed(egui::Key::Delete) {
                    return Some(Captured::Clear);
                }
                for event in &i.events {
                    if let egui::Event::Key {
                        key, pressed: true, ..
                    } = event
                    {
                        return Some(Captured::Key(*key));
                    }
                }
                None
            });
            if let Some(captured) = captured {
                match captured {
                    Captured::Cancel => {}
                    Captured::Clear => {
                        self.settings.key_bindings.clear(action, slot);
                        self.settings.save();
                    }
                    Captured::Key(key) => {
                        self.settings.key_bindings.assign(action, slot, key);
                        self.settings.save();
                    }
                }
                self.key_capture = None;
            }
        }
        if pal.desktop {
            self.desktop_settings(ui, ctx, &pal);
            return;
        }
        let back = screen_top_bar(ui, &pal, crate::i18n::t("Ayarlar"), true, |_ui| {});
        let mut use_desktop = false;
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.label(desktop::tr("Arayüz", "Interface"));
            ui_theme::m3_button(ui, &pal, ButtonKind::Filled, desktop::tr("Klasik","Classic"), None, true);
            use_desktop = ui_theme::m3_button(ui, &pal, ButtonKind::Outlined, desktop::tr("Masaüstü", "Desktop"), None, true).clicked();
        });
        if use_desktop {
            self.settings.desktop = true;
            self.settings.save();
            self.desktop = desktop::Desktop::default();
            self.key_capture = None;
            ui_theme::apply_visuals(ctx, &self.pal());
            ctx.request_repaint();
            return;
        }
        if back {
            self.key_capture = None;
            self.more_page = MorePage::Root;
            return;
        }
        let mut dark = self.dark_theme;
        let mut accent = self.settings.accent;
        let mut oled_black = self.settings.oled_black;
        let mut cover_corners = self.settings.cover_corners;
        let mut ui_scale_percent = self.settings.ui_scale_percent;
        let mut reset_appearance = false;
        #[cfg(translation)]
        let mut translation_source = self.settings.translation_source.clone();
        #[cfg(translation)]
        let mut translation_target = self.settings.translation_target.clone();
        let local_paths_snapshot = self.local_paths.clone();
        let mut open_picker: Option<LocalPickerMode> = None;
        let mut remove_local_source: Option<usize> = None;
        let mut nsfw = self.show_nsfw;
        let mut refresh_library = false;
        let library_path = self.library.to_string_lossy().into_owned();
        let mut concurrency = self.settings.download_concurrency;
        let mut connections = self.settings.download_connections;
        let mut language = self.settings.language;
        let bindings = self.settings.key_bindings.clone();
        let capturing = self.key_capture;
        let mut rebind_request: Option<(BindAction, usize)> = None;
        let mut reset_keys = false;
        egui::ScrollArea::vertical()
            .id_salt("settings_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(6.0);
                settings_section_label(ui, &pal, crate::i18n::t("Görünüm"));
                settings_card(ui, &pal, |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui_theme::toggle_switch(ui, &pal, &mut dark);
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let (ic, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
                            ui_theme::paint_icon(ui.painter(), ic, Icon::Theme, pal.on_surface_variant, 1.9);
                            ui.add_space(10.0);
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new(crate::i18n::t("Koyu tema")).font(ui_theme::font_medium(15.0)).color(pal.on_surface));
                                ui.label(egui::RichText::new(crate::i18n::t("Mikeyomi'un varsayılan koyu renk şeması; kapatınca açık tema")).font(ui_theme::font_regular(12.0)).color(pal.on_surface_variant));
                            });
                        });
                    });
                    if dark {
                        ui.add_space(10.0);
                        ui_theme::divider(ui, &pal);
                        ui.add_space(10.0);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui_theme::toggle_switch(ui, &pal, &mut oled_black);
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                let (ic, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
                                ui_theme::paint_icon(ui.painter(), ic, Icon::Cloud, pal.on_surface_variant, 1.9);
                                ui.add_space(10.0);
                                ui.vertical(|ui| {
                                    ui.label(egui::RichText::new(crate::i18n::t("OLED siyah arka plan")).font(ui_theme::font_medium(15.0)).color(pal.on_surface));
                                    ui.label(egui::RichText::new(crate::i18n::t("Koyu temada saf siyah yüzeyler kullanır (OLED ekranlar için).")).font(ui_theme::font_regular(12.0)).color(pal.on_surface_variant));
                                });
                            });
                        });
                    }
                });
                ui.add_space(10.0);
                settings_card(ui, &pal, |ui| {
                    ui.label(egui::RichText::new(crate::i18n::t("Vurgu rengi")).font(ui_theme::font_medium(15.0)).color(pal.on_surface));
                    ui.add_space(3.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(crate::i18n::t("Düğmeler, seçimler ve vurgular için renk paletini seçin."))
                                .font(ui_theme::font_regular(12.0))
                                .color(pal.on_surface_variant),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for option in settings::AccentColor::ALL {
                            let selected = accent == option;
                            let (rect, response) = ui.allocate_exact_size(egui::vec2(38.0, 38.0), egui::Sense::click());
                            let center = rect.center();
                            let swatch = Palette::accent_swatch(option);
                            ui.painter().circle_filled(center, 12.5, swatch);
                            if selected {
                                ui.painter().circle_stroke(center, 16.0, egui::Stroke::new(2.2, pal.primary));
                                ui_theme::paint_icon(
                                    ui.painter(),
                                    egui::Rect::from_center_size(center, egui::vec2(13.0, 13.0)),
                                    Icon::Check,
                                    egui::Color32::WHITE,
                                    2.0,
                                );
                            } else if response.hovered() {
                                ui.painter().circle_stroke(center, 16.0, egui::Stroke::new(1.2, pal.outline));
                            }
                            if response.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let response = response.on_hover_text(option.label());
                            if response.clicked() {
                                accent = option;
                            }
                            ui.add_space(4.0);
                        }
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new(accent.label())
                                .font(ui_theme::font_medium(12.5))
                                .color(pal.primary),
                        );
                    });
                    ui.add_space(10.0);
                    ui_theme::divider(ui, &pal);
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new(crate::i18n::t("Köşe yuvarlaklığı")).font(ui_theme::font_medium(15.0)).color(pal.on_surface));
                    ui.add_space(3.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(crate::i18n::t("Kapak ve kart köşelerinin yuvarlaklığı."))
                                .font(ui_theme::font_regular(12.0))
                                .color(pal.on_surface_variant),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for option in settings::CoverCorners::ALL {
                            if ui_theme::chip(ui, &pal, option.label(), cover_corners == option).clicked() {
                                cover_corners = option;
                            }
                            ui.add_space(4.0);
                        }
                    });
                    ui.add_space(10.0);
                    ui_theme::divider(ui, &pal);
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new(crate::i18n::t("Arayüz ölçeği")).font(ui_theme::font_medium(15.0)).color(pal.on_surface));
                    ui.add_space(3.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(crate::i18n::t("Tüm arayüzü ve yazıları büyütür veya küçültür."))
                                .font(ui_theme::font_regular(12.0))
                                .color(pal.on_surface_variant),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for percent in [90usize, 100, 110, 120, 130] {
                            let label = format!("{percent}%");
                            if ui_theme::chip(ui, &pal, &label, ui_scale_percent == percent).clicked() {
                                ui_scale_percent = percent;
                            }
                            ui.add_space(4.0);
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(crate::trf!("Etkin: %{ui_scale_percent}", "Active: {ui_scale_percent}%"))
                            .font(ui_theme::font_medium(12.5))
                            .color(pal.primary),
                    );
                    ui.add_space(8.0);
                    if ui_theme::m3_button(
                        ui,
                        &pal,
                        ButtonKind::Text,
                        crate::i18n::t("Görünüm varsayılanlarına dön"),
                        Some(Icon::Refresh),
                        true,
                    )
                    .clicked()
                    {
                        reset_appearance = true;
                    }
                });
                #[cfg(translation)]
                {
                    ui.add_space(10.0);
                    let translation_label = crate::trf!("Çeviri", "Translation");
                    settings_section_label(ui, &pal, &translation_label);
                    settings_card(ui, &pal, |ui| {
                        let description = crate::trf!(
                            "Sayfa çevirisi yalnızca indirilmiş bölümlerde kullanılabilir. Kaynak ve hedef dili seçin; okuyucudaki Çevir düğmesiyle sayfayı çevirin.",
                            "Page translation is available only for downloaded chapters. Pick source and target languages, then translate pages with the Translate button in the reader."
                        );
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(description)
                                    .font(ui_theme::font_regular(12.0))
                                    .color(pal.on_surface_variant),
                            )
                            .wrap(),
                        );
                        ui.add_space(10.0);
                        let source_label = crate::trf!("Kaynak dil", "Source language");
                        ui.label(
                            egui::RichText::new(source_label)
                                .font(ui_theme::font_medium(15.0))
                                .color(pal.on_surface),
                        );
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            for &code in crate::translation::SOURCE_LANGS {
                                if ui_theme::chip(
                                    ui,
                                    &pal,
                                    crate::translation::language_label(code),
                                    translation_source.as_str() == code,
                                )
                                .clicked()
                                {
                                    translation_source = code.to_string();
                                }
                                ui.add_space(4.0);
                            }
                        });
                        ui.add_space(10.0);
                        ui_theme::divider(ui, &pal);
                        ui.add_space(10.0);
                        let target_label = crate::trf!("Hedef dil", "Target language");
                        ui.label(
                            egui::RichText::new(target_label)
                                .font(ui_theme::font_medium(15.0))
                                .color(pal.on_surface),
                        );
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            for &code in crate::translation::TARGET_LANGS {
                                if ui_theme::chip(
                                    ui,
                                    &pal,
                                    crate::translation::language_label(code),
                                    translation_target.as_str() == code,
                                )
                                .clicked()
                                {
                                    translation_target = code.to_string();
                                }
                                ui.add_space(4.0);
                            }
                        });
                        ui.add_space(8.0);
                        let note = crate::trf!(
                            "Çeviri için internet bağlantısı gerekir (Google çeviri). Modeller ilk kullanımda yüklenir.",
                            "Translation needs an internet connection (Google Translate). Models load on first use."
                        );
                        ui.label(
                            egui::RichText::new(note)
                                .font(ui_theme::font_regular(11.5))
                                .color(pal.on_surface_variant),
                        );
                    });
                }
                ui.add_space(10.0);
                settings_section_label(ui, &pal, crate::i18n::t("Dil"));
                settings_card(ui, &pal, |ui| {
                    ui.label(
                        egui::RichText::new(crate::i18n::t("Arayüz dili"))
                            .font(ui_theme::font_medium(15.0))
                            .color(pal.on_surface),
                    );
                    ui.add_space(3.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(crate::i18n::t(
                                "Uygulama arayüzü için Türkçe veya İngilizce seçin.",
                            ))
                            .font(ui_theme::font_regular(12.0))
                            .color(pal.on_surface_variant),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for option in settings::UiLanguage::ALL {
                            if ui_theme::chip(ui, &pal, option.native_name(), language == option)
                                .clicked()
                            {
                                language = option;
                            }
                            ui.add_space(4.0);
                        }
                    });
                });
                ui.add_space(10.0);
                self.webview_settings(ui, ctx, &pal);
                settings_section_label(ui, &pal, crate::i18n::t("İçerik"));
                settings_card(ui, &pal, |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui_theme::toggle_switch(ui, &pal, &mut nsfw);
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let (ic, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
                            ui_theme::paint_icon(ui.painter(), ic, Icon::Info, pal.on_surface_variant, 1.9);
                            ui.add_space(10.0);
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new(crate::i18n::t("NSFW kaynaklarını göster")).font(ui_theme::font_medium(15.0)).color(pal.on_surface));
                                ui.label(egui::RichText::new(crate::i18n::t("Uzantı kataloğunda +18 içerikli uzantıları da listeler")).font(ui_theme::font_regular(12.0)).color(pal.on_surface_variant));
                            });
                        });
                    });
                });
                ui.add_space(10.0);
                settings_section_label(ui, &pal, crate::i18n::t("İndirme"));
                settings_card(ui, &pal, |ui| {
                    ui.label(egui::RichText::new(crate::i18n::t("Aynı anda indirilecek bölüm sayısı")).font(ui_theme::font_medium(15.0)).color(pal.on_surface));
                    ui.add_space(3.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(crate::i18n::t("Toplu indirmede seçilen toplam bölüm (İlk 5, İlk 10, Tüm bölümler) bu sayı kadar paralel indirilir. Varsayılan: 2 bölüm."))
                                .font(ui_theme::font_regular(12.0))
                                .color(pal.on_surface_variant),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for (label, count) in [
                            (crate::i18n::t("1 bölüm"), 1usize),
                            (crate::i18n::t("2 bölüm"), 2usize),
                            (crate::i18n::t("3 bölüm"), 3usize),
                            (crate::i18n::t("4 bölüm"), 4usize),
                            (crate::i18n::t("6 bölüm"), 6usize),
                            (crate::i18n::t("8 bölüm"), 8usize),
                        ] {
                            if ui_theme::chip(ui, &pal, label, concurrency == count).clicked() {
                                concurrency = count;
                            }
                            ui.add_space(4.0);
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(crate::trf!("Etkin: aynı anda en fazla {concurrency} bölüm indirilir.", "Active: at most {concurrency} chapters download at once."))
                        .font(ui_theme::font_medium(12.5))
                        .color(pal.primary),
                    );
                    ui.add_space(10.0);
                    ui_theme::divider(ui, &pal);
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new(crate::i18n::t("Dosya başına bağlantı (segmentli indirme)")).font(ui_theme::font_medium(15.0)).color(pal.on_surface));
                    ui.add_space(3.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(crate::i18n::t("Dosyalar HTTP Range istekleriyle parçalara bölünür, aynı anda birden fazla bağlantıyla indirilir ve parçalar sırayla birleştirilir. Yarım kalan indirmeler kaldığı yerden devam eder; Range desteklemeyen sunucularda normal indirmeye geçilir."))
                                .font(ui_theme::font_regular(12.0))
                                .color(pal.on_surface_variant),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for (label, count) in [
                            (crate::i18n::t("Kapalı (1)"), 1usize),
                            (crate::i18n::t("4 bağlantı"), 4usize),
                            (crate::i18n::t("8 bağlantı"), 8usize),
                            (crate::i18n::t("16 bağlantı"), 16usize),
                        ] {
                            if ui_theme::chip(ui, &pal, label, connections == count).clicked() {
                                connections = count;
                            }
                            ui.add_space(4.0);
                        }
                    });
                    ui.add_space(6.0);
                    let summary = if connections <= 1 {
                        crate::i18n::t("Etkin: tek bağlantı (segmentli indirme kapalı).").to_string()
                    } else {
                        crate::trf!("Etkin: her dosya en fazla {connections} parçaya bölünüp paralel indirilir.", "Active: each file is split into up to {connections} parts and downloaded in parallel.")
                    };
                    ui.label(
                        egui::RichText::new(summary)
                            .font(ui_theme::font_medium(12.5))
                            .color(pal.primary),
                    );
                    ui.add_space(4.0);
                    self.folder_controls(ui, &pal);
                });
                ui.add_space(10.0);
                settings_section_label(ui, &pal, crate::i18n::t("Klavye kısayolları"));
                settings_card(ui, &pal, |ui| {
                    ui.label(egui::RichText::new(crate::i18n::t("Okuyucu tuş atamaları")).font(ui_theme::font_medium(15.0)).color(pal.on_surface));
                    ui.add_space(3.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(crate::i18n::t("Bir tuşu değiştirmek için üzerine tıklayın, ardından yeni tuşa basın. Kaydırma tuşları basılı tutulduğunda sürekli kaydırır; sol/sağ oklar bölüm değiştirir. Boş yuva için Backspace, iptal için Esc."))
                                .font(ui_theme::font_regular(12.0))
                                .color(pal.on_surface_variant),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);
                    for action in BindAction::ALL {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new(action.label())
                                        .font(ui_theme::font_medium(14.5))
                                        .color(pal.on_surface),
                                );
                                ui.label(
                                    egui::RichText::new(action.hint())
                                        .font(ui_theme::font_regular(11.5))
                                        .color(pal.on_surface_variant),
                                );
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                for slot in [1usize, 0usize] {
                                    let key = bindings.slots[action.index()][slot];
                                    let is_capturing = capturing == Some((action, slot));
                                    let label = if is_capturing {
                                        crate::i18n::t("Tuş bekleniyor…").to_string()
                                    } else {
                                        key.map(settings::key_label)
                                            .unwrap_or_else(|| "—".to_string())
                                    };
                                    let kind = if is_capturing {
                                        ButtonKind::Filled
                                    } else if key.is_some() {
                                        ButtonKind::Tonal
                                    } else {
                                        ButtonKind::Outlined
                                    };
                                    if ui_theme::m3_button(ui, &pal, kind, &label, None, true).clicked() {
                                        rebind_request = Some((action, slot));
                                    }
                                    ui.add_space(4.0);
                                }
                            });
                        });
                        ui.add_space(6.0);
                    }
                    if let Some((action, _)) = capturing {
                        ui.label(
                            egui::RichText::new(crate::trf!("{} için bir tuşa basın… (Backspace: temizle, Esc: iptal)", "Press a key for {}… (Backspace: clear, Esc: cancel)", action.label()
                            ))
                            .font(ui_theme::font_medium(12.0))
                            .color(pal.primary),
                        );
                        ui.add_space(4.0);
                    }
                    if bindings != KeyBindings::default()
                        && ui_theme::m3_button(
                            ui,
                            &pal,
                            ButtonKind::Text,
                            crate::i18n::t("Varsayılan tuşlara dön"),
                            Some(Icon::Refresh),
                            true,
                        )
                        .clicked()
                    {
                        reset_keys = true;
                    }
                });
                ui.add_space(10.0);
                settings_section_label(ui, &pal, crate::i18n::t("Kitaplık"));
                settings_card(ui, &pal, |ui| {
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(crate::i18n::t("Yerel kitaplık klasörü")).font(ui_theme::font_medium(15.0)).color(pal.on_surface));
                        ui.add_space(2.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&library_path)
                                    .font(ui_theme::font_regular(12.5))
                                    .color(pal.on_surface_variant),
                            )
                            .wrap(),
                        );
                        ui.add_space(8.0);
                        if ui_theme::m3_button(ui, &pal, ButtonKind::Tonal, crate::i18n::t("Kitaplığı yeniden tara"), Some(Icon::Refresh), true).clicked() {
                            refresh_library = true;
                        }
                        ui.add_space(10.0);
                        ui_theme::divider(ui, &pal);
                        ui.add_space(10.0);
                        ui.label(egui::RichText::new(crate::i18n::t("Eklenen yerel kaynaklar")).font(ui_theme::font_medium(15.0)).color(pal.on_surface));
                        ui.add_space(2.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(crate::i18n::t("CBZ, CBR, CB7, CBT, ZIP, RAR, 7Z, TAR, EPUB veya resim dosyaları ile manga klasörleri ekleyin."))
                                    .font(ui_theme::font_regular(12.0))
                                    .color(pal.on_surface_variant),
                            )
                            .wrap(),
                        );
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui_theme::m3_button(ui, &pal, ButtonKind::Tonal, crate::i18n::t("Yerel dosya ekle"), Some(Icon::Plus), true).clicked() {
                                open_picker = Some(LocalPickerMode::File);
                            }
                            ui.add_space(4.0);
                            if ui_theme::m3_button(ui, &pal, ButtonKind::Tonal, crate::i18n::t("Klasör ekle"), Some(Icon::Folder), true).clicked() {
                                open_picker = Some(LocalPickerMode::Folder);
                            }
                        });
                        ui.add_space(8.0);
                        if local_paths_snapshot.is_empty() {
                            ui.label(
                                egui::RichText::new(crate::i18n::t("Henüz eklenen yerel dosya veya klasör yok."))
                                    .font(ui_theme::font_regular(12.0))
                                    .color(pal.on_surface_variant),
                            );
                        } else {
                            for (index, path) in local_paths_snapshot.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    let (ic, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
                                    ui_theme::paint_icon(
                                        ui.painter(),
                                        ic,
                                        if path.is_dir() { Icon::Folder } else { Icon::File },
                                        pal.on_surface_variant,
                                        1.7,
                                    );
                                    let full = path.display().to_string();
                                    let label_w = (ui.available_width() - 52.0).max(80.0);
                                    let font = ui_theme::font_regular(12.0);
                                    let clipped = ui_theme::ellipsize(ui.ctx(), &full, &font, label_w);
                                    ui.label(
                                        egui::RichText::new(clipped)
                                            .font(font)
                                            .color(pal.on_surface_variant),
                                    )
                                    .on_hover_text(&full);
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui_theme::icon_button(ui, &pal, Icon::Close, crate::i18n::t("Kaldır")).clicked() {
                                            remove_local_source = Some(index);
                                        }
                                    });
                                });
                            }
                        }
                    });
                });
                ui.add_space(10.0);
                settings_section_label(ui, &pal, crate::i18n::t("Yedekleme"));
                settings_card(ui, &pal, |ui| {
                    self.backup_settings(ui, ctx, &pal);
                });
                ui.add_space(18.0);
            });
        #[cfg(translation)]
        {
            let mut translation_changed = false;
            if self.settings.translation_source != translation_source
                && crate::translation::is_source_lang(&translation_source)
            {
                self.settings.translation_source = translation_source;
                translation_changed = true;
            }
            if self.settings.translation_target != translation_target
                && crate::translation::is_target_lang(&translation_target)
            {
                self.settings.translation_target = translation_target;
                translation_changed = true;
            }
            if translation_changed {
                self.settings.save();
                self.cancel_stale_translation_jobs();
            }
        }
        if reset_appearance {
            dark = true;
            accent = settings::AccentColor::Blue;
            oled_black = false;
            cover_corners = settings::CoverCorners::Standard;
            ui_scale_percent = settings::DEFAULT_UI_SCALE_PERCENT;
        }
        let mut appearance_changed = false;
        if self.dark_theme != dark {
            self.dark_theme = dark;
            self.settings.dark_theme = dark;
            appearance_changed = true;
        }
        if self.settings.accent != accent {
            self.settings.accent = accent;
            appearance_changed = true;
        }
        if self.settings.oled_black != oled_black {
            self.settings.oled_black = oled_black;
            appearance_changed = true;
        }
        if self.settings.cover_corners != cover_corners {
            self.settings.cover_corners = cover_corners;
            appearance_changed = true;
        }
        if self.settings.ui_scale_percent != ui_scale_percent {
            self.settings.ui_scale_percent = ui_scale_percent;
            appearance_changed = true;
        }
        if appearance_changed {
            self.settings.save();
            ui_theme::set_cover_corner_scale(cover_corners.scale());
            ui_theme::apply_visuals(ctx, &self.pal());
            ctx.set_zoom_factor(ui_scale_percent as f32 / 100.0);
            ctx.request_repaint();
        }
        if let Some(mode) = open_picker {
            self.open_local_picker(mode);
        }
        if let Some(index) = remove_local_source {
            self.remove_local_source(index);
        }
        if self.show_nsfw != nsfw {
            self.show_nsfw = nsfw;
            self.settings.show_nsfw = nsfw;
            self.settings.save();
        }
        if language != self.settings.language {
            self.settings.language = language;
            crate::i18n::set_language(language);
            self.settings.save();
            ctx.request_repaint();
        }
        if concurrency != self.settings.download_concurrency
            || connections != self.settings.download_connections
        {
            self.settings.download_concurrency = concurrency;
            self.settings.download_connections = connections;
            self.settings.save();
        }
        if let Some(request) = rebind_request {
            self.key_capture = Some(request);
        }
        if reset_keys {
            self.settings.key_bindings = KeyBindings::default();
            self.key_capture = None;
            self.settings.save();
        }
        if refresh_library {
            self.reload_library();
            self.ext_status = Some((crate::i18n::t("Kitaplık yeniden tarandı").to_string(), false));
        }
    }

    fn about_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.pal();
        let logo = self.app_logo(ctx);
        let back = screen_top_bar(ui, &pal, crate::i18n::t("Hakkında"), !pal.desktop, |_ui| {});
        if back {
            self.more_page = MorePage::Root;
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("about_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(10.0);
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(84.0, 84.0), egui::Sense::hover());
                    ui.painter().image(
                        logo.id(),
                        rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new("Mikeyomi").font(ui_theme::font_bold(24.0)).color(pal.on_surface));
                    ui.label(
                        egui::RichText::new(crate::trf!(
                            "Sürüm {}  •  Rust + egui",
                            "Version {}  •  Rust + egui",
                            env!("CARGO_PKG_VERSION")
                        ))
                        .font(ui_theme::font_regular(13.0))
                        .color(pal.on_surface_variant),
                    );
                });
                ui.add_space(16.0);
                settings_card(ui, &pal, |ui| {
                    ui.label(egui::RichText::new(crate::trf!("Masaüstü manga okuyucu", "Desktop manga reader")).font(ui_theme::font_medium(15.0)).color(pal.on_surface));
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(crate::trf!(
                                "Mikeyomi; yerel manga kütüphanesi, bölüm tanıma, okuyucu, indirme ve çeviri özelliklerini tek masaüstü uygulamasında birleştirir. Android eklentileri (APK/JAR) gömülü Suwayomi-Server + AndroidCompat çalışma zamanı ile çalışır; Cloudflare Turnstile doğrulaması görünmez bir yardımcı tarayıcıda çözülür ve sonuç Mikeyomi penceresindeki captcha katmanına iletilir.",
                                "Mikeyomi brings a local manga library, chapter recognition, reader, downloads and translation together in one desktop app. Android extensions (APK/JAR) run on the embedded Suwayomi-Server + AndroidCompat runtime; Cloudflare Turnstile verification is solved in an invisible helper browser and passed to the captcha layer in the Mikeyomi window."
                            ))
                                .font(ui_theme::font_regular(13.0))
                                .color(pal.on_surface_variant),
                        )
                        .wrap(),
                    );
                });
                ui.add_space(10.0);
                settings_card(ui, &pal, |ui| {
                    ui.label(egui::RichText::new(crate::trf!("Teşekkürler", "Thank you")).font(ui_theme::font_medium(15.0)).color(pal.on_surface));
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(crate::trf!(
                                "Masaüstü düzeni, özel indirme klasörü, okuma dilleri, geçmiş temizliği ve diğer tüm PR katkıları için Nyxalium'a teşekkürler!",
                                "Thank you to Nyxalium for the Desktop layout, custom download folder, reading languages, history cleanup and all the other PR contributions!"
                            ))
                                .font(ui_theme::font_regular(13.0))
                                .color(pal.on_surface_variant),
                        )
                        .wrap(),
                    );
                });
                ui.add_space(10.0);
                settings_card(ui, &pal, |ui| {
                    ui.label(egui::RichText::new(crate::i18n::t("Atıflar ve lisanslar")).font(ui_theme::font_medium(15.0)).color(pal.on_surface));
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(crate::trf!(
                                "• Suwayomi-Server & AndroidCompat — MPL 2.0 (değiştirilmiş dosyalar kaynak kodda belirtilmiştir)\n• egui / eframe — MIT / Apache-2.0\n• Diğer bileşenler ve lisanslar: THIRD_PARTY_NOTICES.md",
                                "• Suwayomi-Server & AndroidCompat — MPL 2.0 (modified files are noted in the source code)\n• egui / eframe — MIT / Apache-2.0\n• Other components and licenses: THIRD_PARTY_NOTICES.md"
                            ))
                                .font(ui_theme::font_regular(13.0))
                                .color(pal.on_surface_variant),
                        )
                        .wrap(),
                    );
                });
                ui.add_space(18.0);
            });
    }

    // ==================================================================== Reader

    fn reader_top_bar_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = Palette::mikeyomi_dark();
        let chapter_title = self
            .selected_chapter
            .and_then(|ci| self.chapter_at(ci))
            .map(|c| c.name.clone())
            .unwrap_or_default();
        let manga_title = self
            .selected_manga
            .and_then(|m| self.mangas.get(m).map(|manga| manga.name.clone()))
            .unwrap_or_default();
        let total = self.chapter().map_or(0, |c| c.pages.len());
        let current_page = self.reader_current_page_index().min(total.saturating_sub(1));
        let mut close = false;
        let mut open_page_picker = false;
        #[cfg(translation)]
        let translation_state = self.reader_translation_ui_state();
        #[cfg(translation)]
        let mut translation_clicks = ReaderTranslationUiClicks::default();
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 54.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.add_space(10.0);
                if total > 0 {
                    let page_label = format!("{} / {}", (current_page + 1).min(total), total);
                    let font = ui_theme::font_medium(12.5);
                    let text_w = ui
                        .painter()
                        .layout_no_wrap(page_label.clone(), font.clone(), pal.on_surface)
                        .size()
                        .x;
                    let (rect, page_response) = ui.allocate_exact_size(
                        egui::vec2(text_w + 22.0, 28.0),
                        egui::Sense::click(),
                    );
                    let page_response =
                        page_response.on_hover_text(crate::trf!("Sayfaya git", "Go to page"));
                    if page_response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        ui.painter().rect_filled(
                            rect,
                            egui::Rounding::same(14.0),
                            pal.surface_highest,
                        );
                    } else {
                        ui.painter().rect_filled(
                            rect,
                            egui::Rounding::same(14.0),
                            pal.surface_high,
                        );
                    }
                    if page_response.clicked() {
                        open_page_picker = true;
                    }
                    ui.painter().rect_stroke(
                        rect,
                        egui::Rounding::same(14.0),
                        egui::Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(
                            pal.outline_variant.r(),
                            pal.outline_variant.g(),
                            pal.outline_variant.b(),
                            120,
                        )),
                    );
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        page_label,
                        font,
                        pal.on_surface,
                    );
                    ui.add_space(2.0);
                }
                #[cfg(translation)]
                {
                    let clicks = reader_translation_controls_ui(ui, &pal, translation_state);
                    if clicks.toggle {
                        translation_clicks.toggle = true;
                    }
                    if clicks.cancel {
                        translation_clicks.cancel = true;
                    }
                    if clicks.delete {
                        translation_clicks.delete = true;
                    }
                }
                if ui_theme::icon_button(ui, &pal, Icon::Close, crate::i18n::t("Okuyucuyu kapat (Esc)")).clicked() {
                    close = true;
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add_space(8.0);
                    if ui_theme::icon_button(ui, &pal, Icon::Back, crate::i18n::t("Geri (Esc)")).clicked() {
                        close = true;
                    }
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(if chapter_title.is_empty() {
                                    crate::i18n::t("Okuyucu")
                                } else {
                                    &chapter_title
                                })
                                .font(ui_theme::font_medium(15.0))
                                .color(pal.on_surface),
                            )
                            .truncate(),
                        );
                        if !manga_title.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&manga_title)
                                        .font(ui_theme::font_regular(11.5))
                                        .color(pal.on_surface_variant),
                                )
                                .truncate(),
                            );
                        }
                    });
                });
            },
        );
        if close {
            self.reader_open = false;
            self.page_picker_open = false;
            let title = self
                .selected_manga
                .and_then(|idx| self.mangas.get(idx))
                .map(|manga| format!("{} | Mikeyomi", manga.name))
                .unwrap_or_else(|| "Mikeyomi".to_string());
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        } else {
            if open_page_picker {
                self.page_picker_open = true;
                self.page_picker_page = current_page;
                self.page_picker_input = (current_page + 1).to_string();
            }
            #[cfg(translation)]
            self.apply_reader_translation_clicks(ctx, translation_clicks);
        }
    }

    fn reader_bottom_bar_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = Palette::mikeyomi_dark();
        let chapter_count = self
            .selected_manga
            .and_then(|m| self.mangas.get(m))
            .and_then(|manga| manga.chapters.as_ref().map(Vec::len))
            .unwrap_or(0);
        let current = self.selected_chapter.unwrap_or(0);
        let has_prev = current > 0;
        let has_next = current + 1 < chapter_count;
        let is_webtoon = self.reading_mode == ReadingMode::Webtoon;
        let mut jump = 0;
        let mut toggle_fit = false;
        let mut new_mode: Option<ReadingMode> = None;
        let mut zoom_delta = 0.0_f32;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 50.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.add_space(8.0);
                if ui_theme::m3_button(
                    ui,
                    &pal,
                    ButtonKind::Text,
                    crate::i18n::t("Sonraki bölüm"),
                    Some(Icon::ArrowRight),
                    has_next,
                )
                .clicked()
                {
                    jump = 1;
                }
                ui.add_space(2.0);
                if is_webtoon {
                    if zoom_text_button(ui, &pal, "+", crate::i18n::t("Yakınlaştır (+)")).clicked() {
                        zoom_delta += WEBTOON_ZOOM_STEP;
                    }
                    let pct = format!("{}%", (self.webtoon_zoom * 100.0).round() as i32);
                    let (pct_rect, _) =
                        ui.allocate_exact_size(egui::vec2(44.0, 32.0), egui::Sense::hover());
                    ui.painter().text(
                        pct_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        pct,
                        ui_theme::font_medium(12.5),
                        pal.on_surface,
                    );
                    if zoom_text_button(ui, &pal, "-", crate::i18n::t("Uzaklaştır (-)")).clicked() {
                        zoom_delta -= WEBTOON_ZOOM_STEP;
                    }
                    ui.add_space(6.0);
                } else {
                    if ui_theme::m3_button(
                        ui,
                        &pal,
                        ButtonKind::Text,
                        if self.fit_width { crate::i18n::t("Genişlik (F)") } else { crate::i18n::t("Ekran (F)") },
                        None,
                        true,
                    )
                    .clicked()
                    {
                        toggle_fit = true;
                    }
                    ui.add_space(8.0);
                }
                if ui_theme::chip(ui, &pal, "Webtoon", is_webtoon).clicked() {
                    new_mode = Some(ReadingMode::Webtoon);
                }
                if ui_theme::chip(ui, &pal, crate::i18n::t("Sağ → Sol"), self.reading_mode == ReadingMode::Rtl)
                    .clicked()
                {
                    new_mode = Some(ReadingMode::Rtl);
                }
                if ui_theme::chip(ui, &pal, crate::i18n::t("Sol → Sağ"), self.reading_mode == ReadingMode::Ltr)
                    .clicked()
                {
                    new_mode = Some(ReadingMode::Ltr);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add_space(8.0);
                    if ui_theme::m3_button(
                        ui,
                        &pal,
                        ButtonKind::Text,
                        crate::i18n::t("Önceki bölüm"),
                        Some(Icon::Back),
                        has_prev,
                    )
                    .clicked()
                    {
                        jump = -1;
                    }
                });
            },
        );
        if zoom_delta != 0.0 {
            self.webtoon_zoom_by(zoom_delta);
        }
        if let Some(mode) = new_mode {
            self.set_reading_mode(ctx, mode);
        }
        if toggle_fit {
            self.fit_width = !self.fit_width;
        self.settings.fit_width = self.fit_width;
        self.settings.save();
        }
        if jump != 0 {
            self.jump_chapter(ctx, jump);
        }
    }

    #[cfg(translation)]
    fn zoom_turn(&mut self, ctx: &egui::Context, page: usize, dir: i32) {
        if dir == 0 {
            return;
        }
        let total = self.chapter().map_or(0, |c| c.pages.len());
        if let Some(next) = page.checked_add_signed(dir as isize).filter(|p| *p < total) {
            self.zoom.follow(next, dir);
            self.jump_to_page(ctx, next);
        } else if dir > 0 {
            self.zoom.close();
            self.next_page(ctx);
        }
    }

    fn reader_pages_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        #[cfg(translation)]
        let zoom_view = ui.clip_rect();
        let mut nav = 0;
        let mut center_toggle = false;
        let avail = ui.available_size();
        if self.reading_mode == ReadingMode::Webtoon {
            let pal = Palette::mikeyomi_dark();
            let total = self.chapter().map_or(0, |c| c.pages.len());
            if total == 0 {
                let (message, color) = if self.loading_pages.is_some() {
                    (crate::i18n::t("Sayfalar yükleniyor...").to_string(), pal.on_surface_variant)
                } else if let Some(error) = &self.page_error {
                    (error.clone(), pal.error)
                } else {
                    (
                        crate::i18n::t("Webtoon sayfaları hazırlanıyor...").to_string(),
                        pal.on_surface_variant,
                    )
                };
                ui.vertical_centered(|ui| {
                    ui.add_space((avail.y * 0.40).max(0.0));
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(message)
                                .font(ui_theme::font_medium(16.0))
                                .color(color),
                        )
                        .wrap(),
                    );
                });
                return;
            }
            let key_scroll = ctx.input(|i| {
                let bindings = &self.settings.key_bindings;
                let mut direction = 0.0f32;
                if bindings.any_down(i, BindAction::ScrollDown) {
                    direction += 1.0;
                }
                if bindings.any_down(i, BindAction::ScrollUp) {
                    direction -= 1.0;
                }
                direction * KEY_SCROLL_SPEED * i.stable_dt.clamp(0.001, 0.05)
            });
            if key_scroll != 0.0 {
                ctx.request_repaint();
            }
            let mut request_pages: Vec<usize> = Vec::new();
            #[cfg(translation)]
            let mut translation_candidates: Vec<(f32, usize)> = Vec::new();
            #[cfg(translation)]
            let translation_keys: Vec<Option<crate::translation::TranslationKey>> =
                if self.translation_enabled {
                    self.chapter()
                        .filter(|chapter| chapter.path.starts_with(&self.download_root))
                        .map(|chapter| {
                            chapter
                                .pages
                                .iter()
                                .map(|page_ref| match page_ref {
                                    PageRef::Local(page_name) => {
                                        Some(self.translation_key_for_page(&chapter.path, page_name))
                                    }
                                    PageRef::Remote(_) => None,
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
            #[cfg(translation)]
            let translations = &self.translation_cache;
            let textures = &self.webtoon_textures;
            let sizes = &self.webtoon_sizes;
            let pending = &self.webtoon_pending;
            let webtoon_error = self.webtoon_error.clone();
            let zoom = self.webtoon_zoom;
            let session = self.webtoon_session;
            let jump_target = self.webtoon_scroll_to.map(|page| page.min(total - 1));
            let jump_ready = jump_target
                .filter(|&target| (0..=target).all(|page| self.webtoon_sizes.contains_key(&page)));
            let mut first_visible: Option<usize> = None;
            #[cfg(translation)]
            let mut zoom_page = None;
            let mut next_unknown = total;
            egui::ScrollArea::vertical()
                .id_salt(("reader_webtoon_scroll", session))
                .auto_shrink([false, false])
                .animated(false)
                .show_viewport(ui, |ui, viewport| {
                    if key_scroll != 0.0 {
                        ui.scroll_with_delta_animation(
                            egui::vec2(0.0, -key_scroll),
                            egui::style::ScrollAnimation::none(),
                        );
                    }
                    // Consecutive webtoon pages must touch without any gap.
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                    let full_w = ui.available_width().max(100.0);
                    let width = (full_w * zoom).clamp(80.0, full_w);
                    let x_off = ((full_w - width) * 0.5).max(0.0);
                    let prefetch_top = viewport.min.y - WEBTOON_PREFETCH_BEHIND;
                    let prefetch_bottom = viewport.max.y + WEBTOON_PREFETCH_AHEAD;
                    let mut content_y = 0.0f32;
                    let mut known = 0usize;
                    while known < total {
                        let Some(&size) = sizes.get(&known) else {
                            break;
                        };
                        let [w, h] = size;
                        let height = (h as f32 * width / (w.max(1) as f32)).ceil().max(1.0);
                        let (row_rect, _) = ui.allocate_exact_size(
                            egui::vec2(full_w, height),
                            egui::Sense::hover(),
                        );
                        // `viewport` is relative to the content, while `row_rect` is in screen
                        // coordinates, so visibility is computed from our own content cursor.
                        let row_top = content_y;
                        let row_bottom = content_y + height;
                        content_y = row_bottom;
                        let visible =
                            row_bottom > viewport.min.y && row_top < viewport.max.y;
                        if visible && first_visible.is_none() {
                            first_visible = Some(known);
                        }
                        if Some(known) == jump_ready {
                            // Shift past the page boundary (and the ScrollArea's outer
                            // item spacing) so the target page becomes the focused page.
                            let target_rect = row_rect.translate(egui::vec2(0.0, 6.0));
                            ui.scroll_to_rect(target_rect, Some(egui::Align::TOP));
                        }
                        #[cfg(translation)]
                        if !translation_keys.is_empty() {
                            let ahead = (row_top - viewport.max.y).max(0.0);
                            let behind = (viewport.min.y - row_bottom).max(0.0);
                            if ahead <= WEBTOON_TRANSLATE_AHEAD
                                && behind <= WEBTOON_TRANSLATE_BEHIND
                            {
                                translation_candidates.push((ahead.max(behind), known));
                            }
                        }
                        // Overlap adjacent pages by a fraction of a pixel to hide any
                        // anti-aliasing seam between two quads.
                        let overlap = if known > 0 { 0.6 } else { 0.0 };
                        let img_rect = egui::Rect::from_min_max(
                            egui::pos2(row_rect.left() + x_off, row_rect.top() - overlap),
                            egui::pos2(
                                row_rect.left() + x_off + width,
                                row_rect.bottom() + 0.6,
                            ),
                        );
                        #[cfg(translation)]
                        let page_entry: Option<(egui::TextureId, std::sync::Arc<egui::ColorImage>)> =
                            translation_keys
                                .get(known)
                                .and_then(|key| key.as_ref())
                                .and_then(|key| translations.get(key))
                                .map(|page| (page.texture.id(), page.source.clone()))
                                .or_else(|| {
                                    textures
                                        .get(&known)
                                        .map(|page| (page.texture.id(), page.source.clone()))
                                });
                        #[cfg(not(translation))]
                        let texture_id: Option<egui::TextureId> =
                            textures.get(&known).map(|page| page.texture.id());
                        #[cfg(translation)]
                        let texture_id: Option<egui::TextureId> =
                            page_entry.as_ref().map(|(id, _)| *id);
                        if let Some(texture_id) = texture_id {
                            if visible {
                                ui.painter().image(
                                    texture_id,
                                    img_rect,
                                    egui::Rect::from_min_max(
                                        egui::pos2(0.0, 0.0),
                                        egui::pos2(1.0, 1.0),
                                    ),
                                    egui::Color32::WHITE,
                                );
                                #[cfg(translation)]
                                if let Some((_, source)) = page_entry {
                                    let focus = self.zoom.target().map_or_else(
                                        || {
                                            self.zoom.active(texture_id)
                                                || ui.rect_contains_pointer(img_rect)
                                        },
                                        |target| target == known,
                                    );
                                    if focus || zoom_page.is_none() {
                                        zoom_page = Some((known, img_rect, texture_id, source));
                                    }
                                }
                            }
                        } else {
                            if visible {
                                // Decoded texture is not ready yet (or was evicted to bound
                                // memory); only visible pages draw a placeholder.
                                ui.painter().rect_filled(
                                    img_rect,
                                    egui::Rounding::same(6.0),
                                    egui::Color32::from_rgb(18, 18, 22),
                                );
                                let label = if pending.contains(&known) {
                                    crate::trf!("Sayfa {} yükleniyor...", "Loading page {}...", known + 1)
                                } else {
                                    crate::trf!("Sayfa {}", "Page {}", known + 1)
                                };
                                ui.painter().text(
                                    img_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    label,
                                    ui_theme::font_regular(13.0),
                                    pal.on_surface_variant,
                                );
                            }
                            if webtoon_error.is_none()
                                && !pending.contains(&known)
                                && row_top <= prefetch_bottom
                                && row_bottom >= prefetch_top
                                && request_pages.len() < WEBTOON_PREFETCH_MAX_PER_FRAME
                            {
                                request_pages.push(known);
                            }
                        }
                        known += 1;
                    }
                    next_unknown = known;
                    if known < total {
                        let (prect, prect_resp) = ui.allocate_exact_size(
                            egui::vec2(full_w, 360.0),
                            egui::Sense::click(),
                        );
                        let prect_top = content_y;
                        let prect_bottom = prect_top + 360.0;
                        let prect_visible =
                            prect_bottom >= viewport.min.y && prect_top <= viewport.max.y;
                        #[cfg(translation)]
                        if !translation_keys.is_empty() {
                            // The next page can be translated before its original image (and
                            // therefore its height) is fetched; useful for tall webtoon pages.
                            let ahead = (prect_top - viewport.max.y).max(0.0);
                            if ahead <= WEBTOON_TRANSLATE_AHEAD {
                                translation_candidates.push((ahead, known));
                            }
                        }
                        if let Some(error) = &webtoon_error {
                            if prect_visible {
                                ui.painter().text(
                                    prect.center() + egui::vec2(0.0, -12.0),
                                    egui::Align2::CENTER_CENTER,
                                    error.clone(),
                                    ui_theme::font_regular(14.0),
                                    pal.error,
                                );
                                ui.painter().text(
                                    prect.center() + egui::vec2(0.0, 12.0),
                                    egui::Align2::CENTER_CENTER,
                                    crate::i18n::t("Yeniden denemek için dokunun"),
                                    ui_theme::font_regular(12.0),
                                    pal.on_surface_variant,
                                );
                            }
                            if prect_resp.clicked() {
                                request_pages.clear();
                                request_pages.push(known);
                            }
                        } else {
                            if prect_visible {
                                let msg = if pending.contains(&known) {
                                    crate::trf!("Sayfa {} yükleniyor...", "Loading page {}...", known + 1)
                                } else {
                                    crate::trf!("Sayfa {} sırada...", "Page {} queued...", known + 1)
                                };
                                ui.painter().text(
                                    prect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    msg,
                                    ui_theme::font_regular(14.0),
                                    pal.on_surface_variant,
                                );
                            }
                            if !pending.contains(&known)
                                && prect_top <= prefetch_bottom
                                && request_pages.len() < WEBTOON_PREFETCH_MAX_PER_FRAME
                            {
                                request_pages.push(known);
                            }
                        }
                    } else {
                        ui.add_space(24.0);
                    }
                });
            if let Some(focus) = first_visible {
                let previous_focus = self.webtoon_focus;
                self.webtoon_focus = focus;
                if focus != previous_focus {
                    self.record_webtoon_progress(ctx, focus);
                }
            }
            if let Some(target) = jump_ready {
                self.webtoon_scroll_to = None;
                self.webtoon_focus = target;
                self.record_webtoon_progress(ctx, target);
                ctx.request_repaint();
            }
            for page in request_pages {
                self.webtoon_request_page(ctx, page);
            }
            if jump_ready.is_none() {
                if let Some(target) = jump_target {
                    if self.webtoon_error.is_none() {
                        let mut missing = 0usize;
                        for page in next_unknown..=target {
                            if self.webtoon_sizes.contains_key(&page) {
                                continue;
                            }
                            missing += 1;
                            if !self.webtoon_pending.contains(&page) {
                                self.webtoon_request_page(ctx, page);
                            }
                            if missing >= WEBTOON_JUMP_LOAD_BATCH {
                                break;
                            }
                        }
                    }
                }
            }
            #[cfg(translation)]
            {
                translation_candidates.sort_by(|a, b| {
                    a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1))
                });
                translation_candidates.truncate(WEBTOON_TRANSLATE_NEAR_PAGES);
                self.webtoon_translation_pages = if translation_keys.is_empty() {
                    Vec::new()
                } else {
                    translation_candidates.iter().map(|&(_, page)| page).collect()
                };
                if !translation_keys.is_empty() {
                    for &(_, page) in &translation_candidates {
                        if self.translation_pending.len() >= WEBTOON_TRANSLATE_MAX_PENDING {
                            break;
                        }
                        self.request_webtoon_page_translation(ctx, page);
                    }
                }
                if self.translation_enabled && self.webtoon_scroll_to.is_none() {
                    let status: Option<(String, egui::Color32)> =
                        match self.current_translation_key() {
                            Some(key) => {
                                if let Some(error) = self.translation_errors.get(&key) {
                                    Some((error.clone(), pal.error))
                                } else {
                                    let any_pending = self.chapter().is_some_and(|chapter| {
                                        self.translation_pending_keys.iter().any(|key| {
                                            key.chapter_path == chapter.path
                                        })
                                    });
                                    any_pending.then(|| {
                                        (
                                            crate::trf!("Çevriliyor…", "Translating…"),
                                            pal.on_surface_variant,
                                        )
                                    })
                                }
                            }
                            None => None,
                        };
                    if let Some((text, color)) = status {
                        reader_status_overlay(ui, &pal, &text, color);
                    }
                }
            }
            if let Some(target) = self.webtoon_scroll_to {
                let (text, color) = if let Some(error) = &self.webtoon_error {
                    (error.clone(), pal.error)
                } else {
                    (
                        crate::trf!("Sayfa {} hazırlanıyor…", "Preparing page {}…", target + 1),
                        pal.on_surface_variant,
                    )
                };
                reader_status_overlay(ui, &pal, &text, color);
            }
            #[cfg(translation)]
            let mut webtoon_zoom_active = false;
            #[cfg(translation)]
            if !self.desktop.reader_settings_open {
                if let Some((number, rect, id, image)) = zoom_page {
                    if let Some(dir) = self.zoom.show(
                        ui,
                        zoom_view,
                        rect,
                        id,
                        &image,
                        &self.settings.zoom,
                        false,
                        number,
                        self.settings.reduce_motion,
                    ) {
                        webtoon_zoom_active = true;
                        if dir != 0 {
                            self.zoom_turn(ctx, number, dir);
                            return;
                        }
                    }
                }
            }
            #[cfg(not(translation))]
            let webtoon_zoom_active = false;
            if !self.desktop.reader_settings_open
                && !webtoon_zoom_active
                && center_tap_in_area(ctx, ui.max_rect())
            {
                self.reader_bars_hidden = !self.reader_bars_hidden;
            }
            return;
        }
        let reverse = self.reading_mode == ReadingMode::Rtl;
        let page_data = self.current.as_ref().map(|page| (page.texture.id(), page.size));
        if let Some((texture_id, [w, h])) = page_data {
            #[cfg(translation)]
            let mut zoom_action = None;
            let (wf, hf) = (w as f32, h as f32);
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            if self.fit_width {
                let scale = (avail.x / wf).min(1.5);
                let size = egui::vec2(wf * scale, hf * scale);
                let key_scroll = ctx.input(|i| {
                    let bindings = &self.settings.key_bindings;
                    let mut direction = 0.0f32;
                    if bindings.any_down(i, BindAction::ScrollDown) {
                        direction += 1.0;
                    }
                    if bindings.any_down(i, BindAction::ScrollUp) {
                        direction -= 1.0;
                    }
                    direction * KEY_SCROLL_SPEED * i.stable_dt.clamp(0.001, 0.05)
                });
                if key_scroll != 0.0 {
                    ctx.request_repaint();
                }
                egui::ScrollArea::vertical()
                    .id_salt("reader_fit_width")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if key_scroll != 0.0 {
                            ui.scroll_with_delta_animation(
                                egui::vec2(0.0, -key_scroll),
                                egui::style::ScrollAnimation::none(),
                            );
                        }
                        ui.vertical_centered(|ui| {
                            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::click());
                            ui.painter().image(texture_id, rect, uv, egui::Color32::WHITE);
                            #[cfg(translation)]
                            if !self.desktop.reader_settings_open {
                                if let Some(page) = self.current.as_ref() {
                                    zoom_action = self.zoom.show(
                                        ui,
                                        zoom_view,
                                        rect,
                                        page.texture.id(),
                                        &page.source,
                                        &self.settings.zoom,
                                        reverse,
                                        self.page,
                                        self.settings.reduce_motion,
                                    );
                                }
                            }
                            #[cfg(translation)]
                            if zoom_action.is_some() {
                                return;
                            }
                            if !self.desktop.reader_settings_open {
                                let (delta, toggle) = click_zones(ui, rect, reverse);
                                nav |= delta;
                                center_toggle |= toggle;
                            }
                        });
                    });
            } else {
                let scale = (avail.x / wf).min(avail.y / hf);
                let size = egui::vec2(wf * scale, hf * scale);
                let pos = egui::pos2(
                    ui.min_rect().left() + ((avail.x - size.x) * 0.5).max(0.0),
                    ui.min_rect().top() + ((avail.y - size.y) * 0.5).max(0.0),
                );
                let rect = egui::Rect::from_min_size(pos, size);
                ui.painter().image(texture_id, rect, uv, egui::Color32::WHITE);
                #[cfg(translation)]
                if !self.desktop.reader_settings_open {
                    if let Some(page) = self.current.as_ref() {
                        zoom_action = self.zoom.show(
                            ui,
                            zoom_view,
                            rect,
                            page.texture.id(),
                            &page.source,
                            &self.settings.zoom,
                            reverse,
                            self.page,
                            self.settings.reduce_motion,
                        );
                    }
                }
                #[cfg(translation)]
                if zoom_action.is_none() && !self.desktop.reader_settings_open {
                    let (delta, toggle) = click_zones(ui, rect, reverse);
                    nav |= delta;
                    center_toggle |= toggle;
                }
                #[cfg(not(translation))]
                if !self.desktop.reader_settings_open {
                    let (delta, toggle) = click_zones(ui, rect, reverse);
                    nav |= delta;
                    center_toggle |= toggle;
                }
            }
            #[cfg(translation)]
            if let Some(dir) = zoom_action {
                self.zoom_turn(ctx, self.page, dir);
            }
        } else {
            let pal = Palette::mikeyomi_dark();
            let (message, color) = if self.loading_pages.is_some() {
                (crate::i18n::t("Sayfalar yükleniyor...").to_string(), pal.on_surface_variant)
            } else if self.page_loading {
                (crate::i18n::t("Sayfa yükleniyor...").to_string(), pal.on_surface_variant)
            } else if let Some(error) = &self.page_error {
                (error.clone(), pal.error)
            } else {
                (crate::i18n::t("Sayfa yükleniyor...").to_string(), pal.on_surface_variant)
            };
            ui.vertical_centered(|ui| {
                ui.add_space((avail.y * 0.40).max(0.0));
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(message)
                            .font(ui_theme::font_medium(16.0))
                            .color(color),
                    )
                    .wrap(),
                );
            });
        }
        #[cfg(translation)]
        {
            let pal = Palette::mikeyomi_dark();
            if self.translation_enabled {
                if let Some(key) = self.current_translation_key() {
                    let status: Option<(String, egui::Color32)> =
                        if let Some(error) = self.translation_errors.get(&key) {
                            Some((error.clone(), pal.error))
                        } else if self.translation_pending_keys.contains(&key) {
                            Some((
                                crate::trf!("Çevriliyor…", "Translating…"),
                                pal.on_surface_variant,
                            ))
                        } else {
                            None
                        };
                    if let Some((text, color)) = status {
                        reader_status_overlay(ui, &pal, &text, color);
                    }
                }
            }
        }
        if center_toggle {
            self.reader_bars_hidden = !self.reader_bars_hidden;
            ctx.request_repaint();
        }
        let ctx2 = ui.ctx().clone();
        if nav < 0 {
            self.prev_page(&ctx2);
        } else if nav > 0 {
            self.next_page(&ctx2);
        }
    }
}

/// Bottom-center status pill shown over the reader (page preparation / translation status).
fn reader_status_overlay(
    ui: &egui::Ui,
    pal: &Palette,
    text: &str,
    color: egui::Color32,
) {
    let font = ui_theme::font_medium(13.0);
    let galley = ui
        .ctx()
        .fonts(|fonts| fonts.layout_no_wrap(text.to_string(), font, color));
    let size = galley.size() + egui::vec2(24.0, 12.0);
    let pos = egui::pos2(
        ui.max_rect().center().x,
        ui.max_rect().bottom() - 28.0,
    );
    let pill = egui::Rect::from_center_size(pos, size);
    ui.painter().rect_filled(
        pill,
        egui::Rounding::same(14.0),
        Palette::alpha(pal.surface_high, 235),
    );
    ui.painter().rect_stroke(
        pill,
        egui::Rounding::same(14.0),
        egui::Stroke::new(1.0, pal.outline_variant),
    );
    ui.painter().galley(
        egui::pos2(pill.left() + 12.0, pill.top() + 6.0),
        galley,
        color,
    );
}

#[cfg(translation)]
#[derive(Clone, Copy)]
struct ReaderTranslationUiState {
    available: bool,
    enabled: bool,
    info: Option<ChapterTranslationInfo>,
    running: bool,
    can_delete: bool,
}

#[cfg(translation)]
#[derive(Clone, Copy, Default)]
struct ReaderTranslationUiClicks {
    toggle: bool,
    cancel: bool,
    delete: bool,
}

/// Translation controls shared by the Classic and Desktop reader top bars.
#[cfg(translation)]
fn reader_translation_controls_ui(
    ui: &mut egui::Ui,
    pal: &Palette,
    state: ReaderTranslationUiState,
) -> ReaderTranslationUiClicks {
    let mut clicks = ReaderTranslationUiClicks::default();
    if let Some(info) = state.info {
        if info.total > 0 {
            translation_progress_chip(ui, pal, info);
            ui.add_space(4.0);
        }
    }
    if state.available {
        let label = if state.enabled {
            crate::trf!("Çeviri Açık", "Translation On")
        } else {
            crate::trf!("Çevir", "Translate")
        };
        if ui_theme::chip(ui, pal, &label, state.enabled).clicked() {
            clicks.toggle = true;
        }
        ui.add_space(4.0);
    }
    if state.running {
        let label = crate::trf!("İptal", "Cancel");
        if ui_theme::chip(ui, pal, &label, false).clicked() {
            clicks.cancel = true;
        }
        ui.add_space(4.0);
    }
    if state.can_delete {
        let tooltip = crate::trf!("Çeviriyi sil", "Delete translation");
        if ui_theme::icon_button(ui, pal, Icon::Trash, &tooltip).clicked() {
            clicks.delete = true;
        }
        ui.add_space(2.0);
    }
    clicks
}

/// Translated / remaining page counts with a small circular progress ring for the reader top bar.
#[cfg(translation)]
fn translation_progress_chip(ui: &mut egui::Ui, pal: &Palette, info: ChapterTranslationInfo) {
    let remaining = info.remaining();
    let percent = format!("{}%", info.percent());
    let text = crate::trf!(
        "{}/{} çevrildi · {} kaldı ({})",
        "{}/{} translated · {} left ({})",
        info.translated,
        info.total,
        remaining,
        percent
    );
    let font = ui_theme::font_medium(11.5);
    let text_w = ui
        .painter()
        .layout_no_wrap(text.clone(), font.clone(), pal.on_surface)
        .size()
        .x;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(text_w + 40.0, 28.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::Rounding::same(14.0), pal.surface_high);
    let center = egui::pos2(rect.left() + 15.0, rect.center().y);
    let complete = info.translated >= info.total;
    paint_progress_ring(
        ui.painter(),
        center,
        7.5,
        info.translated as f32 / info.total.max(1) as f32,
        Palette::alpha(pal.on_surface_variant, 80),
        if complete { pal.tertiary } else { pal.primary },
        2.2,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 28.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        font,
        pal.on_surface,
    );
}


// ============================================================================================
// Free helpers used by the Mikeyomi-styled screens
// ============================================================================================

fn screen_top_bar(
    ui: &mut egui::Ui,
    pal: &Palette,
    title: &str,
    back: bool,
    trailing: impl FnOnce(&mut egui::Ui),
) -> bool {
    let mut back_clicked = false;
    let bar = ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 60.0),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.add_space(10.0);
            trailing(ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                if back {
                    if ui_theme::icon_button(ui, pal, Icon::Back, crate::i18n::t("Geri")).clicked() {
                        back_clicked = true;
                    }
                    ui.add_space(2.0);
                } else {
                    ui.add_space(8.0);
                }
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(title)
                            .font(if pal.desktop { ui_theme::font_bold(25.0) } else { ui_theme::font_medium(23.0) })
                            .color(pal.on_surface),
                    )
                    .truncate(),
                );
            });
        },
    );
    if pal.desktop {
        return back_clicked;
    }
    let bar_rect = bar.response.rect;
    ui_theme::paint_hairline(
        ui.painter(),
        bar_rect.left_bottom(),
        bar_rect.right_bottom(),
        pal,
    );
    back_clicked
}

fn tag(ui: &mut egui::Ui, pal: &Palette, text: &str, bg: egui::Color32, fg: egui::Color32) {
    let font = ui_theme::font_medium(11.5);
    let text_w = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), fg)
        .size()
        .x;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(text_w + 16.0, 24.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, egui::Rounding::same(8.0), bg);
    ui.painter()
        .text(rect.center(), egui::Align2::CENTER_CENTER, text, font, fg);
    let _ = pal;
}

fn paint_progress_ring(
    painter: &egui::Painter,
    center: egui::Pos2,
    radius: f32,
    fraction: f32,
    track: egui::Color32,
    fill: egui::Color32,
    stroke_width: f32,
) {
    painter.circle_stroke(center, radius, egui::Stroke::new(stroke_width, track));
    let fraction = fraction.clamp(0.0, 1.0);
    if fraction <= 0.0 {
        return;
    }
    if fraction >= 1.0 {
        painter.circle_stroke(center, radius, egui::Stroke::new(stroke_width, fill));
        return;
    }
    let steps = ((fraction * 48.0).ceil() as usize).max(2);
    let mut points = Vec::with_capacity(steps + 1);
    for step in 0..=steps {
        let angle = -std::f32::consts::FRAC_PI_2
            + std::f32::consts::TAU * fraction * (step as f32 / steps as f32);
        points.push(center + egui::vec2(angle.cos(), angle.sin()) * radius);
    }
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(stroke_width, fill),
    ));
}

fn chapter_translation_tooltip(info: ChapterTranslationInfo, clickable: bool) -> String {
    let counts = crate::trf!(
        "{}/{} çevrildi · {} kaldı (%{}).",
        "{}/{} translated · {} left ({}%).",
        info.translated,
        info.total,
        info.remaining(),
        info.percent()
    );
    let action = if info.active {
        crate::trf!("Çeviriyi iptal et", "Cancel translation")
    } else if info.total > 0 && info.translated >= info.total {
        crate::trf!("Çeviri tamamlandı", "Translation complete")
    } else if info.translated > 0 || info.failed > 0 {
        crate::trf!("Çeviriye devam et", "Continue translation")
    } else {
        crate::trf!("Bu bölümü çevir", "Translate this chapter")
    };
    if clickable {
        format!("{action}\n{counts}")
    } else {
        counts
    }
}

#[derive(Clone, Copy)]
enum ChapterRowAction {
    Download,
    Delete,
    Translate,
    DeleteTranslation,
}

fn chapter_row(
    ui: &mut egui::Ui,
    pal: &Palette,
    chapter: &ChapterUi,
    progress: Option<&ProgressEntry>,
    loading: bool,
    row_id: usize,
    download: Option<DownloadUiState>,
    translation: Option<ChapterTranslationInfo>,
) -> (bool, Option<ChapterRowAction>) {
    let avail_w = ui.available_width();
    let height = if pal.desktop { desktop::details::ROW_HEIGHT } else { 62.0 };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(avail_w, height), egui::Sense::hover());
    let inner = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 8.0, rect.top() + 1.0),
        egui::pos2(rect.right() - 8.0, rect.bottom() - 1.0),
    );
    let translation_control = translation.filter(|info| info.total > 0);
    let translation_delete_visible =
        translation_control.is_some_and(|info| info.translated > 0);
    let translation_clickable = translation_control.is_some_and(|info| {
        info.active || info.translated < info.total || info.failed > 0
    });
    let slot_count = usize::from(download.is_some())
        + usize::from(translation_control.is_some())
        + usize::from(translation_delete_visible);
    let controls_width = if slot_count == 0 {
        0.0
    } else {
        46.0 + 42.0 * (slot_count - 1) as f32
    };
    let main_right = inner.right() - controls_width;
    let main_rect = egui::Rect::from_min_max(inner.min, egui::pos2(main_right, inner.bottom()));
    let main_response = ui.interact(
        main_rect,
        ui.id().with(("chapter_open", row_id)),
        egui::Sense::click(),
    );
    let download_center_x = download.is_some().then_some(inner.right() - 22.0);
    let translate_slot = usize::from(download.is_some());
    let translate_center_x = translation_control
        .is_some()
        .then_some(inner.right() - 22.0 - 42.0 * translate_slot as f32);
    let delete_slot = translate_slot + usize::from(translation_control.is_some());
    let delete_center_x = translation_delete_visible
        .then_some(inner.right() - 22.0 - 42.0 * delete_slot as f32);
    let mut icon_response: Option<egui::Response> = None;
    let mut icon_rect = egui::Rect::NOTHING;
    if let (Some(state), Some(center_x)) = (download, download_center_x) {
        icon_rect = egui::Rect::from_center_size(
            egui::pos2(center_x, inner.center().y),
            egui::vec2(40.0, 40.0),
        );
        let sense = match state {
            DownloadUiState::Available | DownloadUiState::Failed | DownloadUiState::Done => {
                egui::Sense::click()
            }
            _ => egui::Sense::hover(),
        };
        icon_response = Some(ui.interact(
            icon_rect,
            ui.id().with(("chapter_dl", row_id)),
            sense,
        ));
    }
    let mut translate_response: Option<egui::Response> = None;
    let mut translate_rect = egui::Rect::NOTHING;
    if let (Some(info), Some(center_x)) = (translation_control, translate_center_x) {
        translate_rect = egui::Rect::from_center_size(
            egui::pos2(center_x, inner.center().y),
            egui::vec2(40.0, 40.0),
        );
        let sense = if translation_clickable {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        };
        let response = ui.interact(
            translate_rect,
            ui.id().with(("chapter_translate", row_id)),
            sense,
        );
        translate_response = Some(response.on_hover_text(chapter_translation_tooltip(
            info,
            translation_clickable,
        )));
    }
    let mut delete_translation_response: Option<egui::Response> = None;
    let mut delete_translation_rect = egui::Rect::NOTHING;
    if let Some(center_x) = delete_center_x {
        delete_translation_rect = egui::Rect::from_center_size(
            egui::pos2(center_x, inner.center().y),
            egui::vec2(40.0, 40.0),
        );
        let response = ui.interact(
            delete_translation_rect,
            ui.id().with(("chapter_translation_delete", row_id)),
            egui::Sense::click(),
        );
        delete_translation_response = Some(response.on_hover_text(crate::trf!(
            "Kaydedilmiş çeviriyi sil",
            "Delete saved translation"
        )));
    }
    let row_action = if translate_response.as_ref().is_some_and(|resp| resp.clicked())
        && translation_clickable
    {
        Some(ChapterRowAction::Translate)
    } else if delete_translation_response
        .as_ref()
        .is_some_and(|resp| resp.clicked())
    {
        Some(ChapterRowAction::DeleteTranslation)
    } else if icon_response.as_ref().is_some_and(|resp| resp.clicked()) {
        match download {
            Some(DownloadUiState::Available) | Some(DownloadUiState::Failed) => {
                Some(ChapterRowAction::Download)
            }
            Some(DownloadUiState::Done) => Some(ChapterRowAction::Delete),
            _ => None,
        }
    } else {
        None
    };
    // Keep keyboard and pointer interactions registered even for clipped rows.
    if !ui.is_rect_visible(rect) {
        return (main_response.clicked(), row_action);
    }
    let translation_subtitle = translation_control.and_then(|info| {
        if info.translated == 0 && !info.active && info.failed == 0 {
            return None;
        }
        let remaining = info.remaining();
        Some(if info.failed > 0 {
            crate::trf!(
                "{}/{} çevrildi · {} kaldı · {} hata",
                "{}/{} translated · {} left · {} failed",
                info.translated,
                info.total,
                remaining,
                info.failed
            )
        } else {
            crate::trf!(
                "{}/{} çevrildi · {} kaldı",
                "{}/{} translated · {} left",
                info.translated,
                info.total,
                remaining
            )
        })
    });
    let icon_hovered = icon_response.as_ref().is_some_and(|resp| resp.hovered());
    let translate_hovered = translate_response.as_ref().is_some_and(|resp| resp.hovered());
    let delete_translation_hovered = delete_translation_response
        .as_ref()
        .is_some_and(|resp| resp.hovered());
    let main_hovered = main_response.hovered();
    if main_hovered || icon_hovered || translate_hovered || delete_translation_hovered {
        ui.painter()
            .rect_filled(inner, egui::Rounding::same(12.0), pal.surface_high);
    }
    if pal.desktop {
        ui_theme::paint_hairline(ui.painter(), inner.left_bottom(), inner.right_bottom(), pal);
        desktop::details::chapter_content(
            ui,
            pal,
            main_rect,
            chapter,
            progress,
            loading,
            download,
            translation_control,
            &main_response,
        );
        if let (Some(resp), Some(state)) = (&icon_response, download) {
            let label = match state {
                DownloadUiState::Available => desktop::tr("Bölümü indir", "Download chapter"),
                DownloadUiState::Failed => desktop::tr("Tekrar dene", "Retry download"),
                DownloadUiState::Done => desktop::tr("İndirmeyi sil", "Delete download"),
                DownloadUiState::Queued => desktop::tr("Sırada", "Queued"),
                DownloadUiState::Downloading(..) => desktop::tr("İndiriliyor", "Downloading"),
            };
            resp.clone().on_hover_text(label);
        }
    } else {
        let completed = progress.is_some_and(progress_is_completed);
        let subtitle = if let Some(translation_subtitle) = translation_subtitle {
            translation_subtitle
        } else if chapter.error.is_some() {
            crate::i18n::t("okunamıyor").to_string()
        } else if !chapter.pages_loaded {
            if loading {
                crate::i18n::t("yükleniyor...").to_string()
            } else {
                crate::i18n::t("bölümü açmak için dokun").to_string()
            }
        } else if chapter.pages.is_empty() {
            crate::i18n::t("sayfa yok").to_string()
        } else if let Some(p) = progress {
            crate::trf!("{} / {} sayfa", "{} / {} pages", (p.page + 1).min(chapter.pages.len()),
                chapter.pages.len()
            )
        } else {
            crate::trf!("{} sayfa", "{} pages", chapter.pages.len())
        };
        let icon_x = inner.left() + 26.0;
        let icon = if completed {
            Icon::BookmarkFilled
        } else {
            Icon::Bookmark
        };
        let icon_color = if completed {
            pal.primary
        } else {
            pal.on_surface_variant
        };
        ui_theme::paint_icon(
            ui.painter(),
            egui::Rect::from_center_size(egui::pos2(icon_x, rect.center().y), egui::vec2(22.0, 22.0)),
            icon,
            icon_color,
            1.9,
        );
        let text_x = inner.left() + 50.0;
        let max_w = (main_rect.right() - 12.0 - text_x).max(40.0);
        let title_font = if completed {
            ui_theme::font_regular(15.5)
        } else {
            ui_theme::font_medium(15.5)
        };
        let title_color = if completed {
            pal.on_surface_variant
        } else {
            pal.on_surface
        };
        let title_text = ui_theme::ellipsize(ui.ctx(), &chapter.name, &title_font, max_w);
        ui.painter().text(
            egui::pos2(text_x, rect.center().y - if subtitle.is_empty() { 0.0 } else { 9.0 }),
            egui::Align2::LEFT_CENTER,
            title_text,
            title_font,
            title_color,
        );
        let sub_font = ui_theme::font_regular(12.5);
        let sub_text = ui_theme::ellipsize(ui.ctx(), &subtitle, &sub_font, max_w);
        ui.painter().text(
            egui::pos2(text_x, rect.center().y + 11.0),
            egui::Align2::LEFT_CENTER,
            sub_text,
            sub_font,
            pal.on_surface_variant,
        );
    }
    if let Some(state) = download {
        if icon_hovered {
            let clickable = matches!(
                state,
                DownloadUiState::Available | DownloadUiState::Failed | DownloadUiState::Done
            );
            if clickable {
                ui.painter()
                    .circle_filled(icon_rect.center(), 19.0, pal.surface_highest);
            }
        }
        let center = icon_rect.center();
        match state {
            DownloadUiState::Available => {
                ui_theme::paint_icon(
                    ui.painter(),
                    egui::Rect::from_center_size(center, egui::vec2(22.0, 22.0)),
                    Icon::Download,
                    if icon_hovered { pal.primary } else { pal.on_surface_variant },
                    1.9,
                );
            }
            DownloadUiState::Queued => {
                ui_theme::paint_icon(
                    ui.painter(),
                    egui::Rect::from_center_size(center, egui::vec2(21.0, 21.0)),
                    Icon::History,
                    Palette::alpha(pal.on_surface_variant, 140),
                    1.8,
                );
            }
            DownloadUiState::Downloading(done, total) => {
                let label = if total > 0 {
                    format!("{done}/{total}")
                } else {
                    "…".to_string()
                };
                ui.painter().text(
                    center,
                    egui::Align2::CENTER_CENTER,
                    label,
                    ui_theme::font_medium(11.0),
                    pal.primary,
                );
            }
            DownloadUiState::Done => {
                if icon_hovered || pal.desktop {
                    ui_theme::paint_icon(
                        ui.painter(),
                        egui::Rect::from_center_size(center, egui::vec2(21.0, 21.0)),
                        Icon::Trash,
                        if icon_hovered { pal.error } else { pal.on_surface_variant },
                        1.9,
                    );
                } else {
                    ui_theme::paint_icon(
                        ui.painter(),
                        egui::Rect::from_center_size(center, egui::vec2(22.0, 22.0)),
                        Icon::Check,
                        pal.tertiary,
                        2.2,
                    );
                }
            }
            DownloadUiState::Failed => {
                ui_theme::paint_icon(
                    ui.painter(),
                    egui::Rect::from_center_size(center, egui::vec2(20.0, 20.0)),
                    if pal.desktop { Icon::Refresh } else { Icon::Close },
                    pal.error,
                    2.0,
                );
            }
        }
    }
    if let Some(info) = translation_control {
        let center = translate_rect.center();
        let complete = info.translated >= info.total;
        if translate_hovered && translation_clickable {
            ui.painter()
                .circle_filled(center, 19.0, pal.surface_highest);
        }
        let radius = 15.5;
        let track = Palette::alpha(pal.on_surface_variant, 70);
        let fill = if complete { pal.tertiary } else { pal.primary };
        paint_progress_ring(
            ui.painter(),
            center,
            radius,
            info.translated as f32 / info.total as f32,
            track,
            fill,
            2.6,
        );
        if info.translated > 0 || info.active {
            ui.painter().text(
                center,
                egui::Align2::CENTER_CENTER,
                format!("{}%", info.percent()),
                ui_theme::font_medium(9.5),
                if complete { pal.tertiary } else { pal.on_surface },
            );
        } else {
            ui_theme::paint_icon(
                ui.painter(),
                egui::Rect::from_center_size(center, egui::vec2(18.0, 18.0)),
                Icon::Translate,
                if translate_hovered {
                    pal.primary
                } else {
                    pal.on_surface_variant
                },
                1.7,
            );
        }
    }
    if translation_delete_visible {
        let center = delete_translation_rect.center();
        if delete_translation_hovered {
            ui.painter()
                .circle_filled(center, 19.0, pal.surface_highest);
        }
        ui_theme::paint_icon(
            ui.painter(),
            egui::Rect::from_center_size(center, egui::vec2(19.0, 19.0)),
            Icon::Trash,
            if delete_translation_hovered {
                pal.error
            } else {
                pal.on_surface_variant
            },
            1.8,
        );
    }
    let clickable_hover = main_hovered
        || (translate_hovered && translation_clickable)
        || delete_translation_hovered
        || (icon_hovered
            && matches!(
                download,
                Some(DownloadUiState::Available)
                    | Some(DownloadUiState::Failed)
                    | Some(DownloadUiState::Done)
            ));
    if clickable_hover {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    (main_response.clicked(), row_action)
}

fn more_item(ui: &mut egui::Ui, pal: &Palette, icon: Icon, title: &str, subtitle: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 64.0),
        egui::Sense::click(),
    );
    let inner = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 12.0, rect.top() + 2.0),
        egui::pos2(rect.right() - 12.0, rect.bottom() - 2.0),
    );
    if response.hovered() {
        ui.painter()
            .rect_filled(inner, egui::Rounding::same(16.0), pal.surface_high);
    }
    let icon_center = egui::pos2(inner.left() + 34.0, inner.center().y);
    let chip_rect = egui::Rect::from_center_size(icon_center, egui::vec2(40.0, 40.0));
    let (chip_bg, icon_color) = if response.hovered() {
        (pal.secondary_container, pal.on_secondary_container)
    } else {
        (pal.surface_high, pal.primary)
    };
    ui.painter()
        .rect_filled(chip_rect, egui::Rounding::same(13.0), chip_bg);
    ui_theme::paint_icon(
        ui.painter(),
        egui::Rect::from_center_size(icon_center, egui::vec2(22.0, 22.0)),
        icon,
        icon_color,
        1.9,
    );
    let text_x = inner.left() + 68.0;
    let max_w = (inner.right() - 40.0 - text_x).max(60.0);
    let title_font = ui_theme::font_medium(16.0);
    let title_text = ui_theme::ellipsize(ui.ctx(), title, &title_font, max_w);
    ui.painter().text(
        egui::pos2(text_x, inner.center().y - 9.0),
        egui::Align2::LEFT_CENTER,
        title_text,
        title_font,
        pal.on_surface,
    );
    let sub_font = ui_theme::font_regular(12.5);
    let sub_text = ui_theme::ellipsize(ui.ctx(), subtitle, &sub_font, max_w);
    ui.painter().text(
        egui::pos2(text_x, inner.center().y + 11.0),
        egui::Align2::LEFT_CENTER,
        sub_text,
        sub_font,
        pal.on_surface_variant,
    );
    ui_theme::paint_icon(
        ui.painter(),
        egui::Rect::from_center_size(
            egui::pos2(inner.right() - 18.0, inner.center().y),
            egui::vec2(20.0, 20.0),
        ),
        Icon::ChevronRight,
        if response.hovered() {
            pal.primary
        } else {
            pal.on_surface_variant
        },
        1.9,
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

fn rounded_input(ui: &mut egui::Ui, pal: &Palette, value: &mut String, hint: &str, width: f32) {
    let fill = if pal.is_dark {
        pal.surface_high
    } else {
        pal.surface_container
    };
    egui::Frame::none()
        .fill(fill)
        .rounding(egui::Rounding::same(12.0))
        .stroke(egui::Stroke::new(
            1.0,
            Palette::alpha(pal.outline_variant, if pal.is_dark { 110 } else { 150 }),
        ))
        .inner_margin(egui::Margin::symmetric(12.0, 8.0))
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(value)
                    .frame(false)
                    .hint_text(
                        egui::RichText::new(hint)
                            .font(ui_theme::font_regular(13.5))
                            .color(Palette::alpha(pal.on_surface_variant, 190)),
                    )
                    .font(ui_theme::font_regular(13.5))
                    .text_color(pal.on_surface)
                    .desired_width((width - 26.0).max(80.0)),
            );
        });
}

fn settings_section_label(ui: &mut egui::Ui, pal: &Palette, label: &str) {
    ui.horizontal(|ui| {
        ui.add_space(18.0);
        ui.label(
            egui::RichText::new(label)
                .font(ui_theme::font_medium(13.5))
                .color(pal.primary),
        );
    });
}

fn settings_card(ui: &mut egui::Ui, pal: &Palette, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        let card_w = (ui.available_width() - 16.0).max(200.0);
        egui::Frame::none()
            .fill(pal.surface_container)
            .rounding(egui::Rounding::same(18.0))
            .stroke(egui::Stroke::new(
                1.0,
                Palette::alpha(pal.outline_variant, if pal.is_dark { 85 } else { 120 }),
            ))
            .inner_margin(egui::Margin::symmetric(16.0, 12.0))
            .show(ui, |ui| {
                ui.set_width(card_w - 32.0);
                ui.vertical(|ui| {
                    add(ui);
                });
            });
    });
}

fn display_source_name(name: &str) -> String {
    name.trim_end_matches(" [APK]").to_string()
}

/// Source labels are stored/persisted in Turkish for compatibility; translate only for display.
fn display_source_label(label: &str) -> String {
    match label {
        "İndirilenler" => crate::i18n::t("İndirilenler").to_string(),
        "Yerel kaynak" => crate::i18n::t("Yerel kaynak").to_string(),
        other => other.to_string(),
    }
}

fn language_badge(lang: &str) -> String {
    let trimmed = lang.trim();
    if trimmed.is_empty() {
        "?".to_string()
    } else {
        trimmed.to_uppercase()
    }
}

/// Turkish display name for a source/catalog language code. Falls back to the upper-cased code.
fn language_display_name(code: &str) -> String {
    let lower = code.trim().to_lowercase();
    let name = match lower.as_str() {
        "" => crate::i18n::t("Tümü"),
        "all" | "multi" => crate::i18n::t("Çoklu Dil"),
        "af" => crate::i18n::t("Afrikaanca"),
        "am" => crate::i18n::t("Amharca"),
        "ar" => crate::i18n::t("Arapça"),
        "az" => crate::i18n::t("Azerbaycanca"),
        "be" => crate::i18n::t("Belarusça"),
        "bg" => crate::i18n::t("Bulgarca"),
        "bn" => crate::i18n::t("Bengalce"),
        "ca" => crate::i18n::t("Katalanca"),
        "cs" => crate::i18n::t("Çekçe"),
        "cv" => crate::i18n::t("Çuvaşça"),
        "da" => crate::i18n::t("Danca"),
        "de" => crate::i18n::t("Almanca"),
        "el" => crate::i18n::t("Yunanca"),
        "en" => crate::i18n::t("İngilizce"),
        "eo" => "Esperanto",
        "es" => crate::i18n::t("İspanyolca"),
        "es-419" => crate::i18n::t("İspanyolca (Latin Amerika)"),
        "et" => crate::i18n::t("Estonca"),
        "eu" => crate::i18n::t("Baskça"),
        "fa" => crate::i18n::t("Farsça"),
        "fi" => crate::i18n::t("Fince"),
        "fil" | "tl" => crate::i18n::t("Filipince"),
        "fr" => crate::i18n::t("Fransızca"),
        "ga" => crate::i18n::t("İrlandaca"),
        "gu" => crate::i18n::t("Güceratça"),
        "he" => crate::i18n::t("İbranice"),
        "hi" => crate::i18n::t("Hintçe"),
        "hr" => crate::i18n::t("Hırvatça"),
        "hu" => crate::i18n::t("Macarca"),
        "id" => crate::i18n::t("Endonezce"),
        "it" => crate::i18n::t("İtalyanca"),
        "ja" => crate::i18n::t("Japonca"),
        "jv" => crate::i18n::t("Cavaca"),
        "ka" => crate::i18n::t("Gürcüce"),
        "kk" => crate::i18n::t("Kazakça"),
        "km" => crate::i18n::t("Kmerce"),
        "kn" => crate::i18n::t("Kannadaca"),
        "ko" => crate::i18n::t("Korece"),
        "ku" => crate::i18n::t("Kürtçe"),
        "ky" => crate::i18n::t("Kırgızca"),
        "la" => crate::i18n::t("Latince"),
        "lo" => crate::i18n::t("Laoca"),
        "lt" => crate::i18n::t("Litvanca"),
        "lv" => crate::i18n::t("Letonca"),
        "mk" => crate::i18n::t("Makedonca"),
        "ml" => crate::i18n::t("Malayalamca"),
        "mn" => crate::i18n::t("Moğolca"),
        "mr" => crate::i18n::t("Marathice"),
        "ms" => crate::i18n::t("Malayca"),
        "my" => crate::i18n::t("Burmaca"),
        "ne" => crate::i18n::t("Nepalce"),
        "nl" => crate::i18n::t("Felemenkçe"),
        "no" | "nb" => crate::i18n::t("Norveççe"),
        "pa" => crate::i18n::t("Pencapça"),
        "pl" => crate::i18n::t("Lehçe"),
        "pt" => crate::i18n::t("Portekizce"),
        "pt-br" => crate::i18n::t("Portekizce (Brezilya)"),
        "ro" => crate::i18n::t("Romence"),
        "ru" => crate::i18n::t("Rusça"),
        "si" => crate::i18n::t("Seylanca"),
        "sk" => crate::i18n::t("Slovakça"),
        "sl" => crate::i18n::t("Slovence"),
        "sq" => crate::i18n::t("Arnavutça"),
        "sr" => crate::i18n::t("Sırpça"),
        "sv" => crate::i18n::t("İsveççe"),
        "sw" => crate::i18n::t("Svahilice"),
        "ta" => crate::i18n::t("Tamilce"),
        "te" => crate::i18n::t("Teluguca"),
        "th" => crate::i18n::t("Tayca"),
        "tg" => crate::i18n::t("Tacikçe"),
        "tk" => crate::i18n::t("Türkmence"),
        "tr" => crate::i18n::t("Türkçe"),
        "uk" => crate::i18n::t("Ukraynaca"),
        "ur" => crate::i18n::t("Urduca"),
        "uz" => crate::i18n::t("Özbekçe"),
        "vi" => crate::i18n::t("Vietnamca"),
        "yi" => crate::i18n::t("Yidiş"),
        "zh" => crate::i18n::t("Çince"),
        "zh-hans" => crate::i18n::t("Çince (Basitleştirilmiş)"),
        "zh-hant" => crate::i18n::t("Çince (Geleneksel)"),
        _ => return code.trim().to_uppercase(),
    };
    name.to_string()
}

fn language_matches(selected: &[String], lang: &str) -> bool {
    selected.is_empty() || selected.iter().any(|code| code.eq_ignore_ascii_case(lang.trim()))
}

fn language_selection_name(selected: &[String]) -> String {
    match selected {
        [] => crate::i18n::t("Tümü").to_string(),
        [code] => language_display_name(code),
        _ => selected.join(", ").to_uppercase(),
    }
}

/// Picks the sources searched by the Göz At global search:
/// - with languages selected: every source matching any of them;
/// - with "Tümü": every script source plus one source per APK extension (preferring the
///   multi-language source, then Turkish, then English) so the per-language MangaDex sources do
///   not run the same query dozens of times.
fn global_search_source_indices(sources: &[OnlineSource], selected: &[String]) -> Vec<usize> {
    if !selected.is_empty() {
        return sources
            .iter()
            .enumerate()
            .filter(|(_, source)| language_matches(selected, &source.lang))
            .map(|(index, _)| index)
            .collect();
    }
    let mut out: Vec<usize> = Vec::new();
    let mut apk_best: HashMap<String, (u8, usize)> = HashMap::new();
    for (index, source) in sources.iter().enumerate() {
        match &source.kind {
            OnlineSourceKind::Script(_) => out.push(index),
            OnlineSourceKind::Apk { pkg, .. } => {
                let prio = match source.lang.trim().to_lowercase().as_str() {
                    "all" | "multi" => 0,
                    "tr" => 1,
                    "en" => 2,
                    _ => 3,
                };
                match apk_best.get(pkg) {
                    Some((best, _)) if *best <= prio => {}
                    _ => {
                        apk_best.insert(pkg.clone(), (prio, index));
                    }
                }
            }
        }
    }
    let mut apk: Vec<usize> = apk_best.into_values().map(|(_, index)| index).collect();
    apk.sort_unstable();
    out.extend(apk);
    out.sort_unstable();
    out
}

/// Scrollable dropdown language selector (button + popup list with every language and count).
/// Returns true when the selection changed; `open` holds the popup state between frames.
fn language_select(
    ui: &mut egui::Ui,
    pal: &Palette,
    menu_key: &str,
    selected: &mut Vec<String>,
    open: &mut bool,
    counts: impl FnOnce() -> (usize, HashMap<String, usize>),
) -> bool {
    let width: f32 = 224.0;
    let mut changed = false;
    let button_label = language_selection_name(selected);
    let badge = match selected.as_slice() {
        [] => crate::i18n::t("TÜM").to_string(),
        [lang] => language_badge(lang),
        _ => selected.len().to_string(),
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 40.0), egui::Sense::click());
    let hovered = response.hovered();
    let bg = if *open || hovered { pal.surface_high } else { pal.surface_low };
    ui.painter().rect_filled(rect, egui::Rounding::same(13.0), bg);
    ui.painter().rect_stroke(
        rect,
        egui::Rounding::same(13.0),
        egui::Stroke::new(1.0, if *open || hovered { pal.primary } else { pal.outline_variant }),
    );
    let badge_center = egui::pos2(rect.left() + 23.0, rect.center().y);
    ui.painter().circle_filled(badge_center, 13.0, pal.primary_container);
    let badge_font = if badge.chars().count() > 3 {
        ui_theme::font_medium(6.8)
    } else {
        ui_theme::font_medium(8.5)
    };
    ui.painter().text(
        badge_center,
        egui::Align2::CENTER_CENTER,
        badge,
        badge_font,
        pal.on_primary_container,
    );
    let chev_x = rect.right() - 20.0;
    let chev_y = rect.center().y;
    let chev_stroke = egui::Stroke::new(1.8, if *open { pal.primary } else { pal.on_surface_variant });
    ui.painter().line_segment(
        [egui::pos2(chev_x - 4.5, chev_y - 2.0), egui::pos2(chev_x, chev_y + 2.5)],
        chev_stroke,
    );
    ui.painter().line_segment(
        [egui::pos2(chev_x, chev_y + 2.5), egui::pos2(chev_x + 4.5, chev_y - 2.0)],
        chev_stroke,
    );
    let text_left = badge_center.x + 20.0;
    let text_right = chev_x - 18.0;
    let max_w = (text_right - text_left).max(30.0);
    let label_font = ui_theme::font_medium(14.0);
    let label = ui_theme::ellipsize(ui.ctx(), &button_label, &label_font, max_w);
    ui.painter().text(
        egui::pos2(text_left, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        label_font,
        pal.on_surface,
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let scroll_gen_id = ui.make_persistent_id(("lang_menu_gen", menu_key));
    if response.clicked() {
        let was_open = *open;
        *open = !*open;
        if !was_open && *open {
            // Start at the top of the list every time the popup opens.
            ui.ctx().data_mut(|data| {
                *data.get_temp_mut_or_default::<u64>(scroll_gen_id) += 1;
            });
        }
    }
    let scroll_gen = ui
        .ctx()
        .data(|data| data.get_temp::<u64>(scroll_gen_id).unwrap_or(0));

    if *open {
        // Keep selected languages available even if a repository is loading or has no matches.
        let (total, mut counts) = counts();
        counts.remove("");
        for lang in selected.iter() {
            counts.entry(lang.clone()).or_default();
        }
        let mut langs: Vec<_> = counts.into_iter().collect();
        langs.sort_by_cached_key(|(lang, _)| (language_priority(lang), language_display_name(lang)));
        let screen = ui.ctx().screen_rect();
        let popup_w = width.max(272.0).min(screen.width() - 16.0);
        let pos = egui::pos2(
            rect.left().min(screen.right() - popup_w - 8.0).max(8.0),
            (rect.bottom() + 6.0).min(screen.bottom() - 120.0),
        );
        let max_h = (screen.bottom() - pos.y - 12.0).clamp(160.0, 360.0);
        let mut pick: Option<String> = None;
        let area_id = ui.make_persistent_id(("lang_menu", menu_key));
        let area_resp = egui::Area::new(area_id)
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ui.ctx(), |ui| {
                egui::Frame::none()
                    .fill(pal.surface_high)
                    .rounding(egui::Rounding::same(16.0))
                    .stroke(egui::Stroke::new(1.0, pal.outline_variant))
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 6.0),
                        blur: 22.0,
                        spread: 0.0,
                        color: egui::Color32::from_black_alpha(130),
                    })
                    .inner_margin(egui::Margin::same(6.0))
                    .show(ui, |ui| {
                        ui.set_width(popup_w - 12.0);
                        ui.spacing_mut().item_spacing = egui::vec2(0.0, 2.0);
                        egui::ScrollArea::vertical()
                            .id_salt(("lang_menu_scroll", menu_key, scroll_gen))
                            .max_height(max_h)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                let row_w = ui.available_width().max(200.0);
                                let draw_row = |ui: &mut egui::Ui,
                                                    label: &str,
                                                    code: &str,
                                                    count: usize,
                                                    selected_row: bool|
                                 -> bool {
                                    let (row_rect, row_resp) = ui.allocate_exact_size(
                                        egui::vec2(row_w, 38.0),
                                        egui::Sense::click(),
                                    );
                                    let row_bg = if selected_row {
                                        pal.primary_container
                                    } else if row_resp.hovered() {
                                        pal.surface_highest
                                    } else {
                                        egui::Color32::TRANSPARENT
                                    };
                                    if row_bg != egui::Color32::TRANSPARENT {
                                        ui.painter().rect_filled(
                                            row_rect,
                                            egui::Rounding::same(10.0),
                                            row_bg,
                                        );
                                    }
                                    let fg = if selected_row {
                                        pal.on_primary_container
                                    } else {
                                        pal.on_surface
                                    };
                                    let badge_fg = if selected_row {
                                        pal.on_primary
                                    } else {
                                        pal.primary
                                    };
                                    let badge_bg = if selected_row {
                                        pal.primary
                                    } else {
                                        pal.primary_container
                                    };
                                    let bc = egui::pos2(row_rect.left() + 20.0, row_rect.center().y);
                                    ui.painter().circle_filled(bc, 12.0, badge_bg);
                                    let bf = if code.chars().count() > 3 {
                                        ui_theme::font_medium(6.3)
                                    } else {
                                        ui_theme::font_medium(8.0)
                                    };
                                    ui.painter().text(
                                        bc,
                                        egui::Align2::CENTER_CENTER,
                                        code,
                                        bf,
                                        badge_fg,
                                    );
                                    let count_font = ui_theme::font_regular(12.0);
                                    let count_str = count.to_string();
                                    let cw = ui
                                        .painter()
                                        .layout_no_wrap(
                                            count_str.clone(),
                                            count_font.clone(),
                                            pal.on_surface_variant,
                                        )
                                        .size()
                                        .x;
                                    let count_color = if selected_row {
                                        pal.on_primary_container
                                    } else {
                                        pal.on_surface_variant
                                    };
                                    ui.painter().text(
                                        egui::pos2(row_rect.right() - 10.0, row_rect.center().y),
                                        egui::Align2::RIGHT_CENTER,
                                        count_str,
                                        count_font,
                                        count_color,
                                    );
                                    if selected_row {
                                        let center = egui::pos2(row_rect.right() - cw - 28.0, row_rect.center().y);
                                        ui_theme::paint_icon(ui.painter(), egui::Rect::from_center_size(
                                            center, egui::vec2(16.0, 16.0)), Icon::Check, fg, 1.8);
                                    }
                                    let name_font = ui_theme::font_medium(13.5);
                                    let max_w = (row_rect.width() - 44.0 - 12.0 - cw - 36.0).max(40.0);
                                    let name = ui_theme::ellipsize(ui.ctx(), label, &name_font, max_w);
                                    ui.painter().text(
                                        egui::pos2(row_rect.left() + 40.0, row_rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        name,
                                        name_font,
                                        fg,
                                    );
                                    if row_resp.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    row_resp.clicked()
                                };
                                if draw_row(ui, crate::i18n::t("Tümü"), crate::i18n::t("TÜM"), total, selected.is_empty()) {
                                    pick = Some(String::new());
                                }
                                for (lang, count) in &langs {
                                    let active = selected.contains(lang);
                                    if draw_row(
                                        ui,
                                        &language_display_name(lang),
                                        &language_badge(lang),
                                        *count,
                                        active,
                                    ) {
                                        pick = Some(lang.clone());
                                    }
                                }
                            });
                    });
            });
        let popup_rect = area_resp.response.rect;
        if let Some(value) = pick {
            if value.is_empty() {
                selected.clear();
                *open = false;
            } else if let Some(index) = selected.iter().position(|lang| *lang == value) {
                selected.remove(index);
            } else {
                selected.push(value);
            }
            changed = true;
        }
        if ui.ctx().input(|i| {
            i.key_pressed(egui::Key::Escape) || (i.pointer.any_click()
                && i.pointer.interact_pos().is_some_and(|pos| !popup_rect.contains(pos) && !rect.contains(pos)))
        }) {
            *open = false;
        }
    }
    changed
}

/// Sort priority for language codes: Turkish, English, multi-language, then the rest.
fn language_priority(lang: &str) -> (u8, u8) {
    match lang.trim().to_lowercase().as_str() {
        "tr" => (0, 0),
        "en" => (1, 0),
        "all" | "multi" => (2, 0),
        "" => (3, 0),
        _ => (4, 0),
    }
}

/// "1 new chapter" / "N new chapters" (and Turkish equivalent) without awkward plurals.
fn new_chapters_label(count: usize) -> String {
    if crate::i18n::is_english() {
        if count == 1 {
            "1 new chapter".to_string()
        } else {
            format!("{count} new chapters")
        }
    } else {
        format!("{count} yeni bölüm")
    }
}

/// "N chapters total" / "1 chapter total" for the updates list subtitle.
fn chapters_total_label(count: usize) -> String {
    if crate::i18n::is_english() {
        if count == 1 {
            "1 chapter total".to_string()
        } else {
            format!("{count} chapters total")
        }
    } else {
        format!("Toplam {count} bölüm")
    }
}

fn format_ago(now_ms_value: u64, at_ms: u64) -> String {
    let diff_secs = now_ms_value.saturating_sub(at_ms) / 1000;
    if diff_secs < 60 {
        crate::i18n::t("az önce").to_string()
    } else if diff_secs < 3600 {
        crate::trf!("{} dk önce", "{} min ago", diff_secs / 60)
    } else if diff_secs < 86_400 {
        crate::trf!("{} sa önce", "{} hr ago", diff_secs / 3600)
    } else if diff_secs < 86_400 * 2 {
        crate::i18n::t("dün").to_string()
    } else {
        crate::trf!("{} gün önce", "{} days ago", diff_secs / 86_400)
    }
}

fn center_tap_in_area(ctx: &egui::Context, area: egui::Rect) -> bool {
    ctx.input(|i| {
        if !i.pointer.any_released() {
            return false;
        }
        let (Some(pos), Some(origin)) = (i.pointer.interact_pos(), i.pointer.press_origin())
        else {
            return false;
        };
        origin.distance(pos) <= 10.0
            && area.contains(pos)
            && pos.x > area.left() + area.width() * 0.25
            && pos.x < area.right() - area.width() * 0.25
    })
}

fn click_zones(ui: &mut egui::Ui, rect: egui::Rect, reverse: bool) -> (i32, bool) {
    let mut nav = 0;
    let left = egui::Rect::from_min_max(
        rect.min,
        egui::pos2(rect.left() + rect.width() * 0.28, rect.max.y),
    );
    let right = egui::Rect::from_min_max(
        egui::pos2(rect.right() - rect.width() * 0.28, rect.min.y),
        rect.max,
    );
    let center = egui::Rect::from_min_max(
        egui::pos2(rect.left() + rect.width() * 0.28, rect.top()),
        egui::pos2(rect.right() - rect.width() * 0.28, rect.bottom()),
    );
    let left_response = ui.interact(left, ui.id().with("prev_zone"), egui::Sense::click());
    let right_response = ui.interact(right, ui.id().with("next_zone"), egui::Sense::click());
    let center_response = ui.interact(center, ui.id().with("center_chrome_zone"), egui::Sense::click());
    if left_response.hovered() || right_response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if left_response.clicked() {
        nav = if reverse { 1 } else { -1 };
    }
    if right_response.clicked() {
        nav = if reverse { -1 } else { 1 };
    }
    (nav, center_response.clicked())
}

/// Resizes a cover to at most 240x360 and returns raw RGBA (decoding happens on background
/// threads, never on the UI thread).
/// Downloads a remote cover image. Fast direct HTTP first; when the site rejects/redirects the
/// request to a Cloudflare challenge or hotlink protection, retries through the Java worker's
/// shared OkHttp client (cookies + User-Agent + Cloudflare solver).
fn fetch_remote_cover_bytes(url: &str) -> Result<Vec<u8>, String> {
    let normalized;
    let url = if url.starts_with("//") {
        normalized = format!("https:{url}");
        normalized.as_str()
    } else {
        url
    };
    let mut direct_error = String::new();
    match extensions::http_get(url) {
        Ok(bytes) if !bytes.is_empty() && image::guess_format(&bytes).is_ok() => return Ok(bytes),
        Ok(bytes) if bytes.is_empty() => direct_error = crate::trf!("boş yanıt: {url}", "empty response: {url}"),
        Ok(bytes) => {
            direct_error = crate::trf!("görsel olmayan yanıt ({} bayt): {url}", "non-image response ({} bytes): {url}", bytes.len()
            );
        }
        Err(error) => direct_error = error,
    }
    match apk_bridge::fetch_url(url) {
        Ok(bytes) if !bytes.is_empty() && image::guess_format(&bytes).is_ok() => Ok(bytes),
        Ok(bytes) if bytes.is_empty() => Err(crate::trf!("boş kapak yanıtı: {url} (doğrudan: {direct_error})", "empty cover response: {url} (direct: {direct_error})")),
        Ok(bytes) => Err(crate::trf!("kapak görseli çözülemedi ({} bayt): {url} (doğrudan: {direct_error})", "could not decode cover image ({} bytes): {url} (direct: {direct_error})", bytes.len()
        )),
        Err(bridge_error) => Err(crate::trf!("{direct_error}; köprü: {bridge_error}", "{direct_error}; bridge: {bridge_error}")),
    }
}

/// Samples a representative accent color from decoded cover RGBA, ignoring transparent,
/// near-black and near-white pixels, and gently boosts saturation so it works as a hero tint.
fn dominant_cover_tint(width: usize, height: usize, rgba: &[u8]) -> Option<egui::Color32> {
    let total = width.saturating_mul(height);
    if total == 0 || rgba.len() < total * 4 {
        return None;
    }
    let step = (total / 2048).max(1);
    let (mut sr, mut sg, mut sb, mut count) = (0u64, 0u64, 0u64, 0u64);
    for pixel in (0..total).step_by(step) {
        let p = &rgba[pixel * 4..pixel * 4 + 4];
        if p[3] < 160 {
            continue;
        }
        let max = p[0].max(p[1]).max(p[2]);
        let min = p[0].min(p[1]).min(p[2]);
        if max < 22 || (max > 242 && min > 232) {
            continue;
        }
        sr += p[0] as u64;
        sg += p[1] as u64;
        sb += p[2] as u64;
        count += 1;
    }
    if count == 0 {
        return None;
    }
    let (r, g, b) = ((sr / count) as f32, (sg / count) as f32, (sb / count) as f32);
    let lum = 0.299 * r + 0.587 * g + 0.114 * b;
    let boost = 1.28;
    let sat = |v: f32| (lum + (v - lum) * boost).clamp(0.0, 255.0) as u8;
    Some(egui::Color32::from_rgb(sat(r), sat(g), sat(b)))
}

fn extension_icon_cache_path(pkg: &str) -> Option<PathBuf> {
    Some(
        extensions::config_dir()
            .join("icons")
            .join(format!("{}.img", fnv1a_hex(pkg))),
    )
}

/// Extracts the launcher icon bundled in an installed extension package. Installed `.apk`/`.jar`
/// files keep the extension's `res/` drawables (several densities of the same icon); the
/// largest image is the highest-density launcher icon.
fn installed_extension_icon_bytes(pkg: &str) -> Option<Vec<u8>> {
    let dir = extensions::extensions_dir();
    for extension in ["apk", "jar"] {
        let path = dir.join(format!("{pkg}.{extension}"));
        let Ok(file) = fs::File::open(&path) else {
            continue;
        };
        let Ok(mut archive) = zip::ZipArchive::new(file) else {
            continue;
        };
        let mut best: Option<(u64, String)> = None;
        for index in 0..archive.len() {
            let Ok(entry) = archive.by_index(index) else {
                continue;
            };
            let name = entry.name().to_string();
            let lower = name.to_ascii_lowercase();
            if !lower.starts_with("res/") {
                continue;
            }
            if !(lower.ends_with(".png")
                || lower.ends_with(".webp")
                || lower.ends_with(".jpg")
                || lower.ends_with(".jpeg"))
            {
                continue;
            }
            let size = entry.size();
            if best.as_ref().map_or(true, |(best_size, _)| size > *best_size) {
                best = Some((size, name));
            }
        }
        if let Some((_, name)) = best {
            let mut bytes = Vec::new();
            if let Ok(mut entry) = archive.by_name(&name) {
                if std::io::Read::read_to_end(&mut entry, &mut bytes).is_ok() && !bytes.is_empty() {
                    return Some(bytes);
                }
            }
        }
    }
    None
}

/// Decodes an extension icon, capping it to 128 px while preserving aspect ratio and alpha.
fn decode_icon_bitmap(bytes: &[u8]) -> Result<CoverBitmap, String> {
    let decoded = image::load_from_memory(bytes)
        .map_err(|error| format!("extension icon decode: {error}"))?;
    let resized = if decoded.width() > 128 || decoded.height() > 128 {
        decoded.thumbnail(128, 128)
    } else {
        decoded
    };
    Ok(cover_bitmap(resized))
}

fn load_cover(key: &str) -> Result<CoverBitmap, String> {
    let cache = key
        .strip_prefix("url:")
        .and_then(|_| thumbnail_cache_path(key));
    if let Some(path) = &cache {
        if let Some(image) = fs::read(path)
            .ok()
            .and_then(|bytes| image::load_from_memory(&bytes).ok())
        {
            if image.width() <= 240 && image.height() <= 360 {
                return Ok(cover_bitmap(image));
            }
        }
    }
    let bytes = if let Some(path) = key.strip_prefix("localcover:") {
        local::cover_bytes(Path::new(path))?
    } else {
        fetch_remote_cover_bytes(key.strip_prefix("url:").unwrap_or(key))?
    };
    let image = image::load_from_memory(&bytes)
        .map_err(|e| crate::trf!("görsel çözülemedi: {e}", "could not decode image: {e}"))?;
    drop(bytes);
    let thumbnail = if image.width() > 240 || image.height() > 360 {
        image.thumbnail(240, 360)
    } else {
        image
    };
    if let Some(path) = cache {
        // Encode before consuming the thumbnail, without copying its RGBA buffer.
        if let Err(error) = save_thumbnail(&path, &thumbnail) {
            eprintln!("Cannot cache cover {}: {error}", path.display());
        }
    }
    Ok(cover_bitmap(thumbnail))
}

fn save_thumbnail(path: &Path, thumbnail: &image::DynamicImage) -> image::ImageResult<()> {
    let mut jpeg = std::io::Cursor::new(Vec::new());
    thumbnail.write_to(&mut jpeg, image::ImageFormat::Jpeg)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, jpeg.into_inner())?;
    Ok(())
}

fn cover_bitmap(image: image::DynamicImage) -> CoverBitmap {
    CoverBitmap {
        width: image.width() as usize,
        height: image.height() as usize,
        rgba: image.into_rgba8().into_raw(),
    }
}

fn fnv1a_hex(text: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn thumbnail_cache_path(key: &str) -> Option<PathBuf> {
    Some(
        crate::app_paths::data_dir()?
            .join("thumbs")
            .join(format!("{}.img", fnv1a_hex(key))),
    )
}

/// Decodes a page image on a worker thread: crops fully transparent top/bottom rows and flattens
/// translucent pixels onto white paper so adjacent webtoon pages meet without dark seams.
fn decode_page_bitmap(bytes: &[u8]) -> Result<egui::ColorImage, String> {
    let decoded = image::load_from_memory(bytes).map_err(|error| {
        crate::trf!(
            "Görsel çözülemedi: {error}",
            "Could not decode image: {error}"
        )
    })?;
    // Build the upload buffer on the worker. Most scans are opaque JPEGs, so
    // they need neither an intermediate RGBA image nor a transparency pass.
    let size = [decoded.width() as usize, decoded.height() as usize];
    if let Some(gray) = decoded.as_luma8() {
        return Ok(egui::ColorImage::from_gray(size, gray.as_raw()));
    }
    if let Some(rgb) = decoded.as_rgb8() {
        return Ok(egui::ColorImage::from_rgb(size, rgb.as_raw()));
    }

    let rgba = decoded.into_rgba8();
    let [width, height] = size;
    let row_has_content = |y: &usize| {
        rgba.as_raw()[y * width * 4..(y + 1) * width * 4]
            .chunks_exact(4)
            .any(|pixel| pixel[3] > 8)
    };
    // Keep the original height for a completely transparent page.
    let top = (0..height).find(row_has_content).unwrap_or(0);
    let bottom = (top..height)
        .rfind(row_has_content)
        .map_or(height, |y| y + 1);
    let pixels = rgba.as_raw()[top * width * 4..bottom * width * 4]
        .chunks_exact(4)
        .map(|pixel| {
            let alpha = u32::from(pixel[3]);
            let flatten =
                |channel: u8| ((u32::from(channel) * alpha + 255 * (255 - alpha)) / 255) as u8;
            egui::Color32::from_rgb(flatten(pixel[0]), flatten(pixel[1]), flatten(pixel[2]))
        })
        .collect();
    Ok(egui::ColorImage {
        size: [width, bottom - top],
        pixels,
    })
}

fn page_texture_from_bitmap(
    ctx: &egui::Context,
    key: (usize, usize, usize),
    color: egui::ColorImage,
) -> CurrentPage {
    let size = color.size;
    #[cfg(translation)]
    let source = std::sync::Arc::new(color);
    #[cfg(translation)]
    let color = egui::ImageData::Color(source.clone());
    let texture = ctx.load_texture(
        format!("page-{}-{}-{}", key.0, key.1, key.2),
        color,
        egui::TextureOptions::LINEAR,
    );
    CurrentPage {
        texture,
        size,
        #[cfg(translation)]
        source,
    }
}

fn dialog_option_button(
    ui: &mut egui::Ui,
    pal: &Palette,
    label: &str,
    icon: Option<Icon>,
    enabled: bool,
) -> bool {
    let width = ui.available_width();
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 44.0), sense);
    let hovered = enabled && response.hovered();
    let bg = if !enabled {
        Palette::alpha(pal.surface_low, 110)
    } else if hovered {
        pal.primary_container
    } else {
        pal.surface_low
    };
    let fg = if !enabled {
        Palette::alpha(pal.on_surface_variant, 110)
    } else if hovered {
        pal.on_primary_container
    } else {
        pal.on_surface
    };
    ui.painter().rect_filled(rect, egui::Rounding::same(14.0), bg);
    ui.painter().rect_stroke(
        rect,
        egui::Rounding::same(14.0),
        egui::Stroke::new(1.0, if hovered { pal.primary } else { pal.outline_variant }),
    );
    if let Some(ic) = icon {
        let ic_rect = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 24.0, rect.center().y),
            egui::vec2(20.0, 20.0),
        );
        ui_theme::paint_icon(ui.painter(), ic_rect, ic, fg, 2.0);
    }
    let text_x = rect.left() + if icon.is_some() { 44.0 } else { 16.0 };
    ui.painter().text(
        egui::pos2(text_x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        ui_theme::font_medium(14.0),
        fg,
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

fn zoom_text_button(ui: &mut egui::Ui, pal: &Palette, label: &str, tooltip: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::click());
    let hovered = response.hovered();
    if hovered {
        ui.painter().circle_filled(rect.center(), 16.0, pal.surface_high);
    }
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        ui_theme::font_medium(19.0),
        if hovered { pal.on_surface } else { pal.on_surface_variant },
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.on_hover_text(tooltip)
}

fn online_search(source: &OnlineSource, query: &str) -> Result<Vec<SearchResult>, String> {
    match &source.kind {
        OnlineSourceKind::Script(ext) => script::script_search(ext, query),
        OnlineSourceKind::Apk { jar, index, .. } => apk_bridge::search(jar, *index, query),
    }
}

fn online_suggestions(
    source: &OnlineSource,
    kind: SuggestKind,
    page: usize,
) -> Result<Vec<SearchResult>, String> {
    match &source.kind {
        // Native script extensions currently expose search/chapters/pages only; use an empty
        // search as the first "suggested" page (MangaDex's API returns a listing for it).
        OnlineSourceKind::Script(ext) => {
            if page <= 1 {
                script::script_search(ext, "")
            } else {
                Ok(Vec::new())
            }
        }
        OnlineSourceKind::Apk { jar, index, .. } => match kind {
            SuggestKind::Popular => apk_bridge::popular(jar, *index, page),
            SuggestKind::Latest => apk_bridge::latest(jar, *index, page),
        },
    }
}

fn fetch_page_image(
    job: &DownloadJob,
    page_url: &str,
    index: usize,
    connections: usize,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err(crate::i18n::t("indirme iptal edildi").to_string());
    }
    let direct = page_url.starts_with("http://") || page_url.starts_with("https://");
    if direct {
        // Prefer the segmented Rust HTTP client for direct image URLs (parallel Range chunks,
        // resumable). If the request fails or returns a non-image (hotlink protection, HTML
        // challenge, source-specific headers/cookies), fall through to the source-aware path.
        match download_manager::download(page_url, connections, cancel) {
            Ok(bytes) if !bytes.is_empty() && image::guess_format(&bytes).is_ok() => {
                return Ok(bytes);
            }
            Ok(_) => {}
            Err(error) => {
                if cancel.load(Ordering::Relaxed) {
                    return Err(error);
                }
            }
        }
    }
    match &job.source.kind {
        OnlineSourceKind::Apk {
            jar,
            index: source_index,
            ..
        } => apk_bridge::fetch_image(
            jar,
            *source_index,
            &job.chapter_url,
            &job.chapter,
            index,
            &job.chapter_memo,
        )
        .map(|image| image.bytes),
        OnlineSourceKind::Script(_) => extensions::http_get(page_url),
    }
}

fn run_download_job(
    job: &DownloadJob,
    root: &std::path::Path,
    tx: &Sender<ExtMsg>,
    ctx: &egui::Context,
    cancel: Arc<AtomicBool>,
    connections: usize,
) -> DownloadOutcome {
    let root_was_present = root.is_dir();
    let is_canceled = || cancel.load(Ordering::Relaxed);
    if is_canceled() {
        return DownloadOutcome::Canceled;
    }
    let pages: Vec<String> = if !job.known_pages.is_empty() {
        job.known_pages.clone()
    } else {
        match online_pages(
            &job.source,
            &job.chapter_url,
            &job.chapter,
            &job.chapter_memo,
        ) {
            Ok(pages) => pages,
            Err(error) => return DownloadOutcome::Done(Err(error)),
        }
    };
    if is_canceled() {
        return DownloadOutcome::Canceled;
    }
    if pages.is_empty() {
        return DownloadOutcome::Done(Err(crate::i18n::t("Bu bölümde sayfa bulunamadı").to_string()));
    }
    let total = pages.len();
    // Resume support: pages already fetched by a previous (cancelled/failed) attempt are reused.
    let staging = match downloads::prepare_staging(&job.manga, &job.chapter, &pages) {
        Ok(dir) => dir,
        Err(error) => return DownloadOutcome::Done(Err(error)),
    };
    let mut done = downloads::staged_page_count(&staging, total);
    let _ = tx.send(ExtMsg::DownloadProgress {
        manga: job.manga.clone(),
        chapter: job.chapter.clone(),
        done,
        total,
    });
    ctx.request_repaint();
    for (index, page_url) in pages.iter().enumerate() {
        if is_canceled() {
            return DownloadOutcome::Canceled;
        }
        let page_path = downloads::staging_page_path(&staging, index);
        if downloads::staged_page_valid(&page_path) {
            continue;
        }
        let bytes = match fetch_page_image(job, page_url, index, connections.max(1), &cancel) {
            Ok(bytes) => bytes,
            Err(error) => {
                if is_canceled() {
                    return DownloadOutcome::Canceled;
                }
                return DownloadOutcome::Done(Err(error));
            }
        };
        if bytes.is_empty() {
            return DownloadOutcome::Done(Err(crate::trf!("Sayfa {} boş döndü", "Page {} returned empty", index + 1)));
        }
        if let Err(error) = downloads::save_staged_page(&staging, index, &bytes) {
            return DownloadOutcome::Done(Err(error));
        }
        done = (done + 1).min(total);
        let _ = tx.send(ExtMsg::DownloadProgress {
            manga: job.manga.clone(),
            chapter: job.chapter.clone(),
            done,
            total,
        });
        ctx.request_repaint();
    }
    if is_canceled() {
        return DownloadOutcome::Canceled;
    }
    if root_was_present && !root.is_dir() {
        return DownloadOutcome::Done(Err("Download drive is unavailable. Reconnect it and retry.".into()));
    }
    let path = downloads::chapter_path(root, &job.manga, &job.chapter);
    match downloads::write_cbz_from_staging(&path, &staging, total) {
        Ok(_) => {
            downloads::clear_staging(&staging);
            DownloadOutcome::Done(Ok(path))
        }
        Err(error) => DownloadOutcome::Done(Err(error)),
    }
}

/// Returns chapter names sorted oldest -> newest with the same recognition rules used by the
/// chapter list screen. Used by the Updates checker to find chapters after the last-seen anchor.
fn ordered_chapter_names(title: &str, raw: &[script::ScriptChapter]) -> Vec<String> {
    let inputs: Vec<ChapterInput> = raw
        .iter()
        .map(|chapter| ChapterInput {
            name: chapter.name.clone(),
            number: chapter.number.clone(),
            volume: chapter.volume.clone(),
        })
        .collect();
    let numbering = parse_chapter_numbers(title, &inputs);
    let mut ordered: Vec<(bool, f64, String)> = raw
        .iter()
        .zip(numbering)
        .map(|(chapter, numbers)| {
            (
                numbers.chapter.is_some(),
                numbers
                    .chapter
                    .as_deref()
                    .map_or(-1.0, to_double),
                chapter.name.clone(),
            )
        })
        .collect();
    ordered.sort_by(|a, b| match (a.0, b.0) {
        (true, true) => a
            .1
            .partial_cmp(&b.1)
            .unwrap_or(std::cmp::Ordering::Equal),
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        (false, false) => std::cmp::Ordering::Equal,
    });
    ordered.into_iter().map(|(_, _, name)| name).collect()
}

fn cover_lookup_key(source_id: &str, manga_url: &str) -> String {
    format!("{source_id}\n{manga_url}")
}

fn online_chapters(
    source: &OnlineSource,
    url: &str,
    title: &str,
) -> Result<OnlineChapters, String> {
    match &source.kind {
        OnlineSourceKind::Script(ext) => script::script_chapters(ext, url).map(|chapters| {
            OnlineChapters {
                meta: None,
                chapters,
            }
        }),
        OnlineSourceKind::Apk { jar, index, .. } => {
            apk_bridge::chapters(jar, *index, url, title).map(|result| OnlineChapters {
                meta: Some(result.manga),
                chapters: result.chapters,
            })
        }
    }
}

fn online_pages(
    source: &OnlineSource,
    url: &str,
    name: &str,
    memo: &str,
) -> Result<Vec<String>, String> {
    match &source.kind {
        OnlineSourceKind::Script(ext) => script::script_pages(ext, url),
        OnlineSourceKind::Apk { jar, index, .. } => {
            apk_bridge::pages(jar, *index, url, name, memo)
        }
    }
}

fn spawn_fetch_extensions(ctx: &egui::Context, tx: &Sender<ExtMsg>, store: &ExtensionStore) {
    let ctx = ctx.clone();
    let tx = tx.clone();
    let store = store.clone();
    thread::spawn(move || {
        let result = extensions::fetch_extensions(&store);
        let _ = tx.send(ExtMsg::ExtensionsFetched {
            index_url: store.index_url.clone(),
            result,
        });
        ctx.request_repaint();
    });
}

impl eframe::App for ReaderApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| !i.events.is_empty()) {
            touch_ui_activity();
        }
        let dropped_paths: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect()
        });
        if !dropped_paths.is_empty() {
            if let Err(error) = self.add_local_paths(ctx, dropped_paths) {
                self.library_error = Some(error);
            }
        }
        self.poll_extensions(ctx);
        #[cfg(translation)]
        {
            self.poll_translations(ctx);
            self.prefetch_paged_translations(ctx);
            self.schedule_batch_translation(ctx);
        }
        self.poll_folder(ctx);
        if self.changing_folder() {
            if ctx.input(|i| i.viewport().close_requested()) { ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose); }
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() * 0.4);
                    ui.spinner();
                    ui.label(desktop::tr("İndirme klasörü değiştiriliyor…", "Changing download folder…"));
                });
            });
            return;
        }
        self.pump_downloads(ctx);
        if self.tab != Tab::History {
            self.history_confirm = None;
            if !self.settings.desktop || self.tab != Tab::Library { self.history_error = None; }
        }
        if !self.reader_open
            && (self.current.is_some()
                || !self.webtoon_textures.is_empty()
                || !self.webtoon_sizes.is_empty())
        {
            // Free decoded page textures as soon as the reader closes.
            self.current = None;
            self.current_key = None;
            self.webtoon_textures.clear();
            self.webtoon_sizes.clear();
            self.webtoon_pending.clear();
            self.webtoon_error = None;
            self.webtoon_focus = 0;
        }
        #[cfg(translation)]
        if !self.reader_open
            && (self.translation_enabled
                || self.translation_shown.is_some()
                || !self.webtoon_translation_pages.is_empty()
                || !self.translation_cache.is_empty()
                || !self.translation_errors.is_empty())
        {
            // Free translated page textures and drop the translation state when the reader closes.
            self.translation_enabled = false;
            self.translation_shown = None;
            self.webtoon_translation_pages.clear();
            self.translation_cache.clear();
            self.translation_order.clear();
            self.translation_errors.clear();
        }
        if !self.reader_open {
            #[cfg(translation)]
            self.zoom.close();
            self.desktop.reader_settings_open = false;
            self.reader_bars_hidden = false;
            self.page_picker_open = false;
            self.webtoon_scroll_to = None;
        }
        if self.tab != Tab::Browse
            || self.online_source.is_some()
            || self.browse_extensions_open
            || self.selected_manga.is_some()
            || self.reader_open
        {
            self.browse_lang_open = false;
        }
        let extensions_visible = (self.tab == Tab::More && self.more_page == MorePage::Extensions)
            || (self.tab == Tab::Browse && self.browse_extensions_open);
        if !extensions_visible {
            self.ext_lang_open = false;
        }
        if self.selected_manga.is_none() {
            self.batch_dialog = None;
            self.batch_confirm = None;
            self.tracking_dialog_manga = None;
        }
        let download_confirm_visible = (self.tab == Tab::More
            && self.more_page == MorePage::Downloads)
            || self.selected_manga.is_some();
        if !download_confirm_visible {
            self.download_confirm = None;
        }
        if !(self.tab == Tab::More && self.more_page == MorePage::Settings) {
            self.key_capture = None;
        }
        let captcha_active = self.captcha.is_active();
        let translation_dialog_open = {
            #[cfg(translation)]
            {
                self.translation_delete_confirm.is_some()
            }
            #[cfg(not(translation))]
            {
                false
            }
        };
        if self.settings.desktop && !self.reader_open {
            self.desktop_nav(ctx, captcha_active);
        }
        if self.reader_open {
            if !captcha_active && !self.page_picker_open && !translation_dialog_open {
                if ctx.input(|i| i.key_pressed(egui::Key::H)) {
                    self.reader_bars_hidden = !self.reader_bars_hidden;
                    if self.reader_bars_hidden {
                        self.desktop.reader_settings_open = false;
                    }
                } else {
                    self.handle_keys(ctx);
                }
            }
            if self.reader_open {
                let reader_pal = if self.settings.desktop { desktop::reader_palette(&self.settings) } else { Palette::mikeyomi_dark() };
                if !self.reader_bars_hidden {
                egui::TopBottomPanel::top("reader_top")
                    .exact_height(54.0)
                    .frame(
                        egui::Frame::none()
                            .fill(reader_pal.surface_container)
                            .inner_margin(egui::Margin::same(0.0)),
                    )
                    .show(ctx, |ui| {
                        let rect = ui.max_rect();
                        ui_theme::paint_hairline(
                            ui.painter(),
                            rect.left_bottom(),
                            rect.right_bottom(),
                            &reader_pal,
                        );
                        if self.settings.desktop {
                            self.desktop_reader_header(ui, ctx, &reader_pal);
                        } else {
                            self.reader_top_bar_ui(ui, ctx);
                        }
                    });
                egui::TopBottomPanel::bottom("reader_bottom")
                    .exact_height(50.0)
                    .frame(
                        egui::Frame::none()
                            .fill(reader_pal.surface_container)
                            .inner_margin(egui::Margin::same(0.0)),
                    )
                    .show(ctx, |ui| {
                        let rect = ui.max_rect();
                        ui_theme::paint_hairline(
                            ui.painter(),
                            rect.left_top(),
                            rect.right_top(),
                            &reader_pal,
                        );
                        if self.settings.desktop {
                            self.desktop_reader_tools(ui, ctx, &reader_pal);
                        } else {
                            self.reader_bottom_bar_ui(ui, ctx);
                        }
                    });
                }
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::none()
                            .fill(egui::Color32::from_rgb(8, 8, 10))
                            .inner_margin(egui::Margin::same(0.0)),
                    )
                    .show(ctx, |ui| self.reader_pages_ui(ui, ctx));
                if self.reader_open && self.settings.desktop && !self.reader_bars_hidden {
                    self.desktop_reader_mini_settings(ctx, &reader_pal);
                }
            }
            if self.reader_open && self.page_picker_open {
                self.page_picker_dialog(ctx, &Palette::mikeyomi_dark());
            }
        }
        if !self.reader_open {
            let pal = self.pal();
            if !pal.desktop && self.show_bottom_nav() {
                egui::TopBottomPanel::bottom("mikeyomi_nav")
                    .exact_height(76.0)
                    .frame(
                        egui::Frame::none()
                            .fill(pal.surface_container)
                            .inner_margin(egui::Margin::same(0.0)),
                    )
                    .show(ctx, |ui| self.bottom_nav_ui(ui, &pal));
            }
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::none()
                        .fill(pal.surface)
                        .inner_margin(if pal.desktop { egui::Margin::symmetric(24., 8.) } else { egui::Margin::same(0.) }),
                )
                .show(ctx, |ui| {
                    if pal.desktop {
                        self.desktop_transition(ui);
                    } else {
                        ui_theme::paint_ambient_background(ui, &pal);
                    }
                    if let Some(manga_idx) = self.selected_manga {
                        if manga_idx < self.mangas.len() {
                            if pal.desktop {
                                self.desktop_details(ui, ctx, manga_idx);
                            } else {
                                self.manga_detail_screen(ui, ctx, manga_idx);
                            }
                        } else {
                            self.selected_manga = None;
                        }
                    } else {
                        match self.tab {
                            Tab::Library => self.library_screen(ui, ctx),
                            Tab::Updates => self.updates_screen(ui, ctx),
                            Tab::History => self.history_screen(ui, ctx),
                            Tab::Browse => {
                                if self.browse_extensions_open {
                                    self.extensions_screen(ui, ctx);
                                } else if self.online_source.is_some() {
                                    self.browse_source_screen(ui, ctx);
                                } else {
                                    self.browse_sources_screen(ui, ctx);
                                }
                            }
                            Tab::More => match self.more_page {
                                MorePage::Root => self.more_screen(ui, ctx),
                                MorePage::Extensions => self.extensions_screen(ui, ctx),
                                MorePage::Downloads => self.downloads_screen(ui, ctx),
                                MorePage::Settings => self.settings_screen(ui, ctx),
                                MorePage::About => self.about_screen(ui, ctx),
                            },
                        }
                    }
                });
        }
        #[cfg(translation)]
        {
            let pal = self.pal();
            self.translation_delete_dialog(ctx, &pal);
        }
        if !ctx.input(|i| i.raw.hovered_files.is_empty()) {
            let pal = self.pal();
            let screen = ctx.screen_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("local_drop_overlay"),
            ));
            painter.rect_filled(screen, 0.0, egui::Color32::from_black_alpha(160));
            let rect = egui::Rect::from_center_size(screen.center(), egui::vec2(460.0, 136.0).min(screen.size() - egui::vec2(24.0, 24.0)));
            painter.rect_filled(rect, egui::Rounding::same(22.0), pal.surface_high);
            painter.rect_stroke(
                rect,
                egui::Rounding::same(22.0),
                egui::Stroke::new(1.5, pal.primary),
            );
            painter.text(
                rect.center() - egui::vec2(0.0, 16.0),
                egui::Align2::CENTER_CENTER,
                crate::i18n::t("Yerel dosya veya klasör bırakın"),
                ui_theme::font_bold(18.0),
                pal.on_surface,
            );
            painter.text(
                rect.center() + egui::vec2(0.0, 18.0),
                egui::Align2::CENTER_CENTER,
                crate::i18n::t("CBZ, CBR, CB7, CBT, EPUB, resim veya klasör"),
                ui_theme::font_regular(12.5),
                pal.on_surface_variant,
            );
        }
        self.process_backup_request(ctx);
        self.tracking_dialog(ctx);
        self.captcha.ui(ctx);
        self.local_picker_ui(ctx);
        trim_covers(&mut self.cover_textures, ctx.cumulative_pass_nr());
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_translation_progress_counts_and_percent() {
        let none = ChapterTranslationInfo::default();
        assert_eq!((none.remaining(), none.percent()), (0, 0));
        let half = ChapterTranslationInfo {
            translated: 1,
            total: 2,
            failed: 0,
            active: true,
        };
        assert_eq!((half.remaining(), half.percent()), (1, 50));
        let almost = ChapterTranslationInfo {
            translated: 227,
            total: 228,
            failed: 0,
            active: true,
        };
        // 100% is reserved for actually completed chapters.
        assert_eq!((almost.remaining(), almost.percent()), (1, 99));
        let done = ChapterTranslationInfo {
            translated: 228,
            total: 228,
            failed: 0,
            active: false,
        };
        assert_eq!((done.remaining(), done.percent()), (0, 100));
    }

    fn test_source(id: &str, lang: &str, apk_pkg: Option<&str>) -> OnlineSource {
        let kind = if let Some(pkg) = apk_pkg {
            OnlineSourceKind::Apk {
                jar: PathBuf::from("test.jar"),
                pkg: pkg.to_string(),
                index: 0,
                base_url: String::new(),
            }
        } else {
            OnlineSourceKind::Script(ScriptExtension {
                manifest: script::ScriptManifest {
                    id: id.to_string(),
                    name: id.to_string(),
                    lang: lang.to_string(),
                    version: "1.0".to_string(),
                    nsfw: false,
                    base_url: String::new(),
                    description: String::new(),
                },
                dir: PathBuf::new(),
                script_path: PathBuf::new(),
            })
        };
        OnlineSource {
            id: id.to_string(),
            name: id.to_string(),
            lang: lang.to_string(),
            version: "1".to_string(),
            nsfw: false,
            description: String::new(),
            kind,
        }
    }

    #[test]
    fn language_display_names_and_codes() {
        assert_eq!(language_display_name(""), "T\u{00fc}m\u{00fc}");
        assert_eq!(language_display_name("tr"), "T\u{00fc}rk\u{00e7}e");
        assert_eq!(language_display_name("EN"), "\u{0130}ngilizce");
        assert_eq!(language_display_name("pt-BR"), "Portekizce (Brezilya)");
        assert_eq!(language_display_name("es-419"), "\u{0130}spanyolca (Latin Amerika)");
        assert_eq!(language_display_name("zh-Hans"), "\u{00c7}ince (Basitle\u{015f}tirilmi\u{015f})");
        assert_eq!(language_display_name("all"), "\u{00c7}oklu Dil");
        assert_eq!(language_display_name("xx"), "XX");
    }

    #[test]
    fn batch_download_plan_starts_at_first_or_after_finished_chapters() {
        // Nothing read: start from the first chapter.
        let untouched = vec![None; 6];
        assert_eq!(batch_start_from_progress(&untouched), 0);
        // Only a later chapter was opened partially -> still start from the beginning.
        let mut partial = vec![None; 6];
        partial[3] = Some((4, 158));
        assert_eq!(batch_start_from_progress(&partial), 0);
        // Chapters 1-2 finished (indices 0,1), chapter 3 partially read -> start at chapter 3 (2).
        let mut finished = vec![None; 6];
        finished[0] = Some((19, 20));
        finished[1] = Some((20, 20));
        finished[2] = Some((3, 20));
        assert_eq!(batch_start_from_progress(&finished), 2);
        // All chapters finished -> wrap around to the first chapter.
        let all_done = vec![Some((9, 10)); 6];
        assert_eq!(batch_start_from_progress(&all_done), 0);

        // Reading order (oldest first), not the newest-first display order.
        assert_eq!(
            rotate_batch_plan(vec![0, 1, 2, 3, 4], 0),
            vec![0, 1, 2, 3, 4]
        );
        // Downloaded chapters are skipped while searching for the resume point.
        assert_eq!(
            rotate_batch_plan(vec![0, 1, 4, 5], 2),
            vec![4, 5, 0, 1]
        );
        // Resume point past every available chapter wraps to the beginning.
        assert_eq!(rotate_batch_plan(vec![0, 1, 2], 3), vec![0, 1, 2]);
        assert!(rotate_batch_plan(Vec::new(), 4).is_empty());
    }

    struct ImageServer {
        base: String,
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl Drop for ImageServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn start_image_server(payload: Vec<u8>) -> ImageServer {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let payload = Arc::new(payload);
        let handle = thread::spawn(move || {
            while !stop_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let payload = payload.clone();
                        thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                            let clone = match stream.try_clone() {
                                Ok(clone) => clone,
                                Err(_) => return,
                            };
                            let mut reader = BufReader::new(clone);
                            let mut line = String::new();
                            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                                return;
                            }
                            let mut range: Option<(u64, u64)> = None;
                            loop {
                                let mut header = String::new();
                                if reader.read_line(&mut header).unwrap_or(0) == 0 {
                                    break;
                                }
                                let text = header.trim_end();
                                if text.is_empty() {
                                    break;
                                }
                                if let Some((name, value)) = text.split_once(':') {
                                    if name.eq_ignore_ascii_case("range") {
                                        if let Some(spec) = value.trim().strip_prefix("bytes=") {
                                            if let Some((a, b)) = spec.split_once('-') {
                                                if let (Ok(a), Ok(b)) = (
                                                    a.trim().parse::<u64>(),
                                                    b.trim().parse::<u64>(),
                                                ) {
                                                    range = Some((a, b));
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            let total = payload.len() as u64;
                            if let Some((start, end)) = range {
                                let end = end.min(total.saturating_sub(1));
                                if start > end || start >= total {
                                    let _ = stream.write_all(
                                        b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                    );
                                    return;
                                }
                                let body = &payload[start as usize..=end as usize];
                                let head = format!(
                                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{total}\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    body.len()
                                );
                                let _ = stream.write_all(head.as_bytes());
                                let _ = stream.write_all(body);
                                return;
                            }
                            let head = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                payload.len()
                            );
                            let _ = stream.write_all(head.as_bytes());
                            let _ = stream.write_all(&payload);
                        });
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(std::time::Duration::from_millis(3));
                    }
                    Err(_) => break,
                }
            }
        });
        ImageServer {
            base: format!("http://{addr}"),
            stop,
            handle: Some(handle),
        }
    }

    #[test]
    fn download_job_resumes_staged_pages_and_builds_cbz() {
        let png = {
            let img = image::RgbaImage::from_pixel(3, 4, image::Rgba([10, 20, 30, 255]));
            let mut bytes = Vec::new();
            image::DynamicImage::ImageRgba8(img)
                .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
                .unwrap();
            bytes
        };
        let server = start_image_server(png.clone());
        let pages = vec![
            format!("{}/1.png", server.base),
            format!("{}/2.png", server.base),
            format!("{}/3.png", server.base),
        ];
        let manga = "__mikeyomi_job_test_manga__".to_string();
        let chapter = "__Bölüm test__".to_string();
        // Simulate a previous interrupted attempt that already saved page 1.
        let staging = downloads::prepare_staging(&manga, &chapter, &pages).unwrap();
        downloads::save_staged_page(&staging, 0, &png).unwrap();
        let job = DownloadJob {
            manga: manga.clone(),
            chapter: chapter.clone(),
            source: test_source("script:test", "en", None),
            chapter_url: format!("{}/chapter", server.base),
            chapter_memo: String::new(),
            known_pages: pages.clone(),
        };
        let root = std::env::temp_dir().join(format!("mikeyomi-job-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (tx, rx) = mpsc::channel();
        let ctx = egui::Context::default();
        let outcome = run_download_job(
            &job,
            &root,
            &tx,
            &ctx,
            Arc::new(AtomicBool::new(false)),
            8,
        );
        let path = match outcome {
            DownloadOutcome::Done(Ok(path)) => path,
            DownloadOutcome::Done(Err(error)) => panic!("download failed: {error}"),
            DownloadOutcome::Canceled => panic!("download was cancelled"),
        };
        assert_eq!(path, downloads::chapter_path(&root, &manga, &chapter));
        let archive = zip::ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(archive.len(), 3);
        let mut progress = Vec::new();
        while let Ok(message) = rx.try_recv() {
            if let ExtMsg::DownloadProgress { done, total, .. } = message {
                progress.push((done, total));
            }
        }
        assert!(
            progress.contains(&(1, 3)),
            "resumed download should start at 1/3: {progress:?}"
        );
        assert!(progress.contains(&(3, 3)));
        assert!(!staging.exists(), "staging must be removed after the CBZ is built");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn recent_sort_uses_latest_activity_across_chapters_in_the_filtered_library() {
        let mut progress = Progress::default();
        for (book, chapter, at) in [("A", "2", 10), ("A", "1", 50), ("B", "4", 30), ("C", "3", 60)] {
            progress.entries.insert(
                (book.to_owned(), chapter.to_owned()),
                ProgressEntry { page: 1, total: 10, at },
            );
        }
        let latest = progress.latest_for_titles(["A", "B", "Unread"].into_iter());
        assert_eq!(latest, HashMap::from([("A", 50), ("B", 30), ("Unread", 0)]));
    }

    #[test]
    fn progress_helpers_and_page_decode_flatten_alpha() {
        assert!(!progress_entry_is_started(0, 228));
        assert!(progress_entry_is_started(1, 228));
        assert!(progress_entry_is_started(0, 1));
        assert!(progress_is_completed(&ProgressEntry { page: 227, total: 228, at: 0 }));
        assert!(!progress_is_completed(&ProgressEntry { page: 4, total: 228, at: 0 }));

        // PNG with transparent top/bottom padding and a half-transparent red pixel.
        let mut img = image::RgbaImage::from_pixel(4, 6, image::Rgba([0, 0, 0, 0]));
        img.put_pixel(0, 2, image::Rgba([255, 0, 0, 255]));
        img.put_pixel(1, 2, image::Rgba([255, 0, 0, 128]));
        img.put_pixel(2, 2, image::Rgba([0, 0, 255, 0]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        let bitmap = decode_page_bitmap(&bytes).unwrap();
        // Rows 0-1 and 3-5 contain no visible pixels and are cropped -> only row 2 remains.
        assert_eq!(bitmap.size, [4, 1]);
        // Opaque red stays red; half red overlays white paper; transparent pixels become white.
        assert_eq!(bitmap.pixels[0].to_array(), [255, 0, 0, 255]);
        assert_eq!(bitmap.pixels[1].to_array(), [255, 127, 127, 255]);
        assert_eq!(bitmap.pixels[2].to_array(), [255, 255, 255, 255]);
        assert_eq!(bitmap.pixels[3].to_array(), [255, 255, 255, 255]);
    }

    #[test]
    fn opaque_pages_keep_their_dimensions_channels_and_brightness() {
        for (image, expected) in [
            (
                image::DynamicImage::ImageLuma8(image::GrayImage::from_pixel(3, 2, image::Luma([91]))),
                [91, 91, 91, 255],
            ),
            (
                image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
                    3,
                    2,
                    image::Rgb([7, 191, 250]),
                )),
                [7, 191, 250, 255],
            ),
            (
                image::DynamicImage::ImageRgba8(image::RgbaImage::new(3, 2)),
                [255; 4],
            ),
        ] {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            let page = decode_page_bitmap(bytes.get_ref()).unwrap();
            assert_eq!(page.size, [3, 2]);
            assert_eq!(page.pixels.len(), 6);
            assert!(page.pixels.iter().all(|p| p.to_array() == expected));
        }
    }

    #[test]
    fn cache_evicts_old_covers_but_keeps_every_visible_texture() {
        let ctx = egui::Context::default();
        let texture = ctx.load_texture(
            "cover",
            egui::ColorImage::new([1, 1], egui::Color32::WHITE),
            Default::default(),
        );
        let mut covers = HashMap::new();
        for i in 0..COVER_CACHE_LIMIT + 2 {
            covers.insert(
                i.to_string(),
                CachedCover {
                    texture: texture.clone(),
                    tint: None,
                    last_used: if i == 1 { 1 } else { 2 },
                },
            );
        }
        trim_covers(&mut covers, 2);
        assert!(!covers.contains_key("1"));
        assert_eq!(covers.len(), COVER_CACHE_LIMIT + 1);
        covers.get_mut("2").unwrap().last_used = 3;
        trim_covers(&mut covers, 3);
        assert!(covers.contains_key("2"));
        assert_eq!(covers.len(), COVER_CACHE_LIMIT);
    }

    #[test]
    fn clipped_covers_keep_their_space_without_requesting_the_whole_list() {
        egui::__run_test_ui(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let start = ui.next_widget_position();
            let size = egui::vec2(80.0, 100.0);
            ui.set_clip_rect(egui::Rect::from_min_size(
                start + egui::vec2(0.0, 235.0),
                size,
            ));
            let visible: Vec<_> = (0..120)
                .filter(|_| visible_cover_slot(ui, size).is_some())
                .collect();
            assert_eq!(visible, [2, 3]);
            assert_eq!(ui.next_widget_position().y - start.y, 12000.0);
        });
    }

    #[test]
    fn global_search_selection_by_language_and_all() {
        let sources = vec![
            test_source("script:mangadex", "en", None),
            test_source("apk:md:0", "all", Some("md")),
            test_source("apk:md:1", "tr", Some("md")),
            test_source("apk:md:2", "en", Some("md")),
            test_source("apk:md:3", "es", Some("md")),
            test_source("apk:golge:0", "tr", Some("golge")),
            test_source("apk:golge:1", "en", Some("golge")),
        ];
        assert_eq!(global_search_source_indices(&sources, &["TR".into()]), vec![2, 5]);
        assert_eq!(global_search_source_indices(&sources, &["en".into()]), vec![0, 3, 6]);
        assert_eq!(global_search_source_indices(&sources, &["es".into()]), vec![4]);
        assert_eq!(global_search_source_indices(&sources, &[]), vec![0, 1, 5]);
        assert!(global_search_source_indices(&sources, &["ja".into()]).is_empty());
        assert_eq!(
            global_search_source_indices(&sources, &["en".into(), "es".into()]),
            vec![0, 3, 4, 6]
        );
        let without_all: Vec<OnlineSource> = sources
            .iter()
            .filter(|source| source.id != "apk:md:0")
            .cloned()
            .collect();
        assert_eq!(global_search_source_indices(&without_all, &[]), vec![0, 1, 4]);
    }

    #[test]
    fn update_listing_tracks_new_chapters_and_legacy_entries() {
        let mut entry = LibraryManga {
            source_id: "apk:test:0".to_string(),
            online_url: "/manga/test".to_string(),
            author: String::new(),
            thumbnail: String::new(),
            description: String::new(),
            source_label: "Test".to_string(),
            chapter_count: 3,
            latest_chapter_seen: String::new(),
            new_chapters: Vec::new(),
        };
        let three: Vec<String> = ["Ch.1", "Ch.2", "Ch.3"].iter().map(|s| s.to_string()).collect();
        let five: Vec<String> = ["Ch.1", "Ch.2", "Ch.3", "Ch.4", "Ch.5"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let six: Vec<String> = ["Ch.1", "Ch.2", "Ch.3", "Ch.4", "Ch.5", "Ch.6"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let seven: Vec<String> = ["Ch.1", "Ch.2", "Ch.3", "Ch.4", "Ch.5", "Ch.6", "Ch.7"]
            .iter()
            .map(|s| s.to_string())
            .collect();

        // Legacy entry: only chapter_count=3 persisted. First scan sees 5 -> last 2 are new.
        apply_update_listing(&mut entry, &five);
        assert_eq!(entry.chapter_count, 5);
        assert_eq!(entry.latest_chapter_seen, "Ch.3");
        assert_eq!(entry.new_chapters, vec!["Ch.4", "Ch.5"]);
        // Scanning again before the user reads them keeps both pending.
        apply_update_listing(&mut entry, &five);
        assert_eq!(entry.new_chapters, vec!["Ch.4", "Ch.5"]);
        // Another new chapter arrives while updates are still pending.
        apply_update_listing(&mut entry, &six);
        assert_eq!(entry.new_chapters, vec!["Ch.4", "Ch.5", "Ch.6"]);
        assert_eq!(entry.chapter_count, 6);
        // User opens the manga: ChaptersDone clears pending and advances the anchor to Ch.6.
        entry.latest_chapter_seen = "Ch.6".to_string();
        entry.new_chapters.clear();
        apply_update_listing(&mut entry, &six);
        assert!(entry.new_chapters.is_empty());
        apply_update_listing(&mut entry, &seven);
        assert_eq!(entry.new_chapters, vec!["Ch.7"]);
        assert_eq!(entry.chapter_count, 7);
        // If pending updates disappear from the source, a scan at the anchor clears them.
        entry.latest_chapter_seen = "Ch.6".to_string();
        entry.chapter_count = 7;
        entry.new_chapters = vec!["Ch.7".to_string()];
        apply_update_listing(&mut entry, &six);
        assert!(entry.new_chapters.is_empty());
        assert_eq!(entry.chapter_count, 6);
        // Legacy entry with no count growth just establishes the anchor.
        entry.latest_chapter_seen.clear();
        entry.chapter_count = 3;
        apply_update_listing(&mut entry, &three);
        assert_eq!(entry.latest_chapter_seen, "Ch.3");
        assert!(entry.new_chapters.is_empty());
        // Anchor vanished and the list grew -> count delta fallback.
        entry.latest_chapter_seen = "Old name".to_string();
        entry.chapter_count = 5;
        entry.new_chapters.clear();
        apply_update_listing(&mut entry, &six);
        assert_eq!(entry.new_chapters, vec!["Ch.6"]);
        assert_eq!(entry.latest_chapter_seen, "Ch.5");
        assert_eq!(entry.chapter_count, 6);

        let raw: Vec<script::ScriptChapter> = ["Bölüm 10", "Bölüm 2", "Bölüm 3"]
            .iter()
            .map(|name| script::ScriptChapter {
                name: name.to_string(),
                url: "/c".to_string(),
                number: None,
                volume: None,
                memo: String::new(),
            })
            .collect();
        assert_eq!(
            ordered_chapter_names("Test Manga", &raw),
            vec!["Bölüm 2", "Bölüm 3", "Bölüm 10"]
        );
    }

    #[test]
    fn cover_tint_ignores_transparent_white_and_black_pixels() {
        // 2x2: transparent red, white, black, strong red -> only the strong red contributes.
        let rgba = vec![
            255, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 255, 200, 30, 30, 255,
        ];
        let tint = dominant_cover_tint(2, 2, &rgba).expect("tint");
        assert!(tint.r() > 200, "{tint:?}");
        assert!(tint.g() < 40, "{tint:?}");
        assert!(tint.b() < 40, "{tint:?}");
        assert!(dominant_cover_tint(0, 0, &[]).is_none());
        let blank = vec![0u8; 4 * 4];
        assert!(dominant_cover_tint(2, 2, &blank).is_none());
    }

    #[test]
    fn extension_icon_decoder_caps_size_and_keeps_alpha() {
        let mut img = image::RgbaImage::from_pixel(256, 128, image::Rgba([30, 120, 220, 255]));
        img.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let icon = decode_icon_bitmap(&png).unwrap();
        assert!(icon.width <= 128 && icon.height <= 128, "{}x{}", icon.width, icon.height);
        assert_eq!(icon.rgba.len(), icon.width * icon.height * 4);
        assert!(icon.width > icon.height);
        // Small icons keep their exact dimensions and alpha channel.
        let small = image::RgbaImage::from_fn(4, 2, |x, _| {
            if x == 0 {
                image::Rgba([0, 0, 0, 0])
            } else {
                image::Rgba([20, 200, 40, 180])
            }
        });
        let mut small_png = Vec::new();
        image::DynamicImage::ImageRgba8(small)
            .write_to(&mut std::io::Cursor::new(&mut small_png), image::ImageFormat::Png)
            .unwrap();
        let decoded = decode_icon_bitmap(&small_png).unwrap();
        assert_eq!((decoded.width, decoded.height), (4, 2));
        assert_eq!(decoded.rgba[3], 0);
        assert_eq!(&decoded.rgba[4..8], &[20, 200, 40, 180]);
        let a = extension_icon_cache_path("pkg.one").unwrap();
        let b = extension_icon_cache_path("pkg.two").unwrap();
        assert_ne!(a, b);
        assert!(a.to_string_lossy().contains("icons"));
    }
}
