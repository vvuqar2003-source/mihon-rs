//! Port of Mihon's local source reading pieces: `LocalSource` library/chapter listing,
//! `Format`/`Archive` detection, `DirectoryPageLoader`/`ArchivePageLoader` page listing and
//! `ImageUtil.isImage`. Adapted from https://github.com/mihonapp/mihon (Apache-2.0).
//!
//! Supported local chapters: folders of images, ZIP/CBZ (and ZIP-based EPUB), TAR/CBT, RAR/CBR,
//! 7z/CB7 and single image files (as standalone manga or one-page chapters).

use crate::chapter_recognition::{parse_chapter_numbers, to_double, ChapterInput};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, Receiver};
use std::sync::{Mutex, OnceLock};
use zip::ZipArchive;

pub const SUPPORTED_ARCHIVE_TYPES: [&str; 8] =
    ["zip", "cbz", "rar", "cbr", "7z", "cb7", "tar", "cbt"];
pub const IMAGE_EXTENSIONS: [&str; 18] = [
    "avif", "gif", "heif", "jpg", "jpeg", "jfif", "jxl", "png", "webp", "jp2", "jpx", "bmp", "ico",
    "tif", "tiff", "pnm", "qoi", "tga",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChapterKind {
    Directory,
    Archive,
    Epub,
    Image,
    Unsupported,
}

impl ChapterKind {
    pub fn label(self) -> &'static str {
        match self {
            ChapterKind::Directory => "Directory",
            ChapterKind::Archive => "Archive",
            ChapterKind::Epub => "Epub",
            ChapterKind::Image => "Image",
            ChapterKind::Unsupported => "Unsupported",
        }
    }
}

#[derive(Debug, Clone)]
pub struct MangaDir {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct ChapterEntry {
    pub path: PathBuf,
    pub name: String,
    pub kind: ChapterKind,
    pub volume: Option<String>,
    pub number: Option<String>,
    pub number_value: f64,
}

fn extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
}

/// Lowercase extension of a file name or archive entry path.
fn name_extension(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    base.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .filter(|ext| !ext.is_empty())
}

pub fn chapter_kind(path: &Path) -> ChapterKind {
    if path.is_dir() {
        return ChapterKind::Directory;
    }
    match extension(path).as_deref() {
        Some("epub") => ChapterKind::Epub,
        Some(ext) if SUPPORTED_ARCHIVE_TYPES.contains(&ext) => ChapterKind::Archive,
        Some(ext) if IMAGE_EXTENSIONS.contains(&ext) => ChapterKind::Image,
        _ => ChapterKind::Unsupported,
    }
}

/// True when the path can be added as a local manga (folder, archive, EPUB or single image).
pub fn is_supported_local_file(path: &Path) -> bool {
    path.is_file() && chapter_kind(path) != ChapterKind::Unsupported
}

/// Case-insensitive natural order, matching `compareToCaseInsensitiveNaturalOrder`.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let a: Vec<char> = a.to_lowercase().chars().collect();
    let b: Vec<char> = b.to_lowercase().chars().collect();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let start_i = i;
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            let start_j = j;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let num_a: String = a[start_i..i].iter().collect();
            let num_b: String = b[start_j..j].iter().collect();
            let trimmed_a = num_a.trim_start_matches('0');
            let trimmed_b = num_b.trim_start_matches('0');
            let ord = trimmed_a
                .len()
                .cmp(&trimmed_b.len())
                .then_with(|| trimmed_a.cmp(trimmed_b));
            if ord != Ordering::Equal {
                return ord;
            }
        } else {
            let ord = a[i].cmp(&b[j]);
            if ord != Ordering::Equal {
                return ord;
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

fn sort_pages(pages: &mut [String]) {
    pages.sort_by(|a, b| natural_cmp(a, b));
}

/// `ImageUtil.isImage(name)`: the extension is one of `ImageType`'s.
pub fn is_image_name(name: &str) -> bool {
    name_extension(name).is_some_and(|ext| IMAGE_EXTENSIONS.contains(&ext.as_str()))
}

/// Archive metadata / macOS resource-fork entries that should never be treated as pages.
fn is_junk_entry(name: &str) -> bool {
    name.replace('\\', "/")
        .split('/')
        .any(|part| part == "__MACOSX" || (part.starts_with('.') && part != "." && part != ".."))
}

/// `ImageUtil.findImageType(stream)`: magic-byte sniffing used when the extension doesn't tell.
pub fn sniff_image(bytes: &[u8]) -> bool {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return true; // JPEG
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return true; // PNG
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return true; // GIF
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return true; // WEBP
    }
    if bytes.len() >= 2 && &bytes[0..2] == b"BM" {
        return true; // BMP
    }
    if bytes.len() >= 4
        && (bytes.starts_with(&[0x49, 0x49, 0x2A, 0x00])
            || bytes.starts_with(&[0x4D, 0x4D, 0x00, 0x2A]))
    {
        return true; // TIFF
    }
    if bytes.len() >= 4 && bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        return true; // ICO
    }
    if bytes.len() >= 4 && bytes.starts_with(b"qoif") {
        return true; // QOI
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand = &bytes[8..12];
        if [
            b"avif", b"avis", b"heic", b"heix", b"mif1", b"msf1", b"heif",
        ]
        .iter()
        .any(|b| brand == *b)
        {
            return true; // AVIF / HEIF
        }
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0x0A {
        return true; // JXL codestream
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"JXL " {
        return true; // JXL container
    }
    if bytes.len() >= 12
        && bytes[0..4] == [0, 0, 0, 0x0C]
        && &bytes[4..8] == b"jP  "
        && bytes[8..12] == [0x0D, 0x0A, 0x87, 0x0A]
    {
        return true; // JP2 / JPX
    }
    false
}

fn read_prefix<R: Read>(reader: &mut R, len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    let mut read = 0;
    while read < len {
        match reader.read(&mut buf[read..]) {
            Ok(0) => break,
            Ok(n) => read += n,
            Err(_) => break,
        }
    }
    buf.truncate(read);
    buf
}

fn is_image_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if is_image_name(&name) {
        return true;
    }
    File::open(path)
        .ok()
        .map(|mut file| sniff_image(&read_prefix(&mut file, 64)))
        .unwrap_or(false)
}

/// `LocalSource.getMangaList`: non-hidden directories of the base directory.
pub fn scan_library(base: &Path) -> io::Result<Vec<MangaDir>> {
    let mut mangas = Vec::new();
    let mut seen = HashSet::new();
    for entry in fs::read_dir(base)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !seen.insert(name.clone()) {
            continue;
        }
        mangas.push(MangaDir { name, path });
    }
    mangas.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(mangas)
}

fn dir_has_direct_images(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !path.is_file() {
            continue;
        }
        if is_image_file(&path) {
            return true;
        }
    }
    false
}

/// True when the directory directly contains archive or EPUB chapter files (not loose images).
fn dir_has_direct_archive(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !path.is_file() {
            continue;
        }
        if matches!(chapter_kind(&path), ChapterKind::Archive | ChapterKind::Epub) {
            return true;
        }
    }
    false
}

fn dir_has_nonhidden_subdir(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        !name.starts_with('.') && entry.path().is_dir()
    })
}

/// Decides whether a user-added folder is one manga (chapters inside it) or a folder that
/// contains several manga folders.
fn directory_is_single_manga(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return true;
    };
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if !name.starts_with('.') && path.is_dir() {
            subdirs.push(path);
        }
    }
    if subdirs.is_empty() {
        // No subfolders: either chapter files directly here, loose images, or empty.
        return true;
    }
    // If any subfolder itself has chapters (archive files or its own chapter folders), this
    // folder is a container of several manga (e.g. `Library/One Piece/Chapter 1.cbz`).
    let contains_manga_folders = subdirs
        .iter()
        .any(|sub| dir_has_direct_archive(sub) || dir_has_nonhidden_subdir(sub));
    if contains_manga_folders {
        return false;
    }
    // A manga folder with chapter archives and/or loose images is a single manga.
    if dir_has_direct_archive(dir) || dir_has_direct_images(dir) {
        return true;
    }
    // Chapter folders (`Manga/Chapter 1/001.jpg`, `Manga/Chapter 2/002.jpg`) are one manga.
    subdirs.iter().all(|sub| dir_has_direct_images(sub))
}

fn path_key(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn push_unique_manga(
    out: &mut Vec<MangaDir>,
    seen_paths: &mut HashSet<PathBuf>,
    seen_names: &mut HashSet<String>,
    name: String,
    path: PathBuf,
) {
    if name.is_empty() || !seen_paths.insert(path_key(&path)) {
        return;
    }
    let mut unique = name.clone();
    let mut suffix = 2usize;
    while !seen_names.insert(unique.clone()) {
        unique = format!("{name} ({suffix})");
        suffix += 1;
    }
    out.push(MangaDir {
        name: unique,
        path,
    });
}

fn scan_library_container(
    dir: &Path,
    out: &mut Vec<MangaDir>,
    seen_paths: &mut HashSet<PathBuf>,
    seen_names: &mut HashSet<String>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            push_unique_manga(out, seen_paths, seen_names, name, path);
        } else if path.is_file() && is_supported_local_file(&path) {
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| name.clone());
            push_unique_manga(out, seen_paths, seen_names, stem, path);
        }
    }
}

/// Discovers local manga in the built-in library folder plus user-added files/folders.
///
/// * Folders directly under the library folder are manga (existing Mihon layout).
/// * Standalone archive/EPUB/image files directly under the library folder are one-chapter manga.
/// * An extra folder is either a single manga folder or a folder containing several manga.
/// * An extra archive/EPUB/image file is a standalone manga.
pub fn scan_library_with_paths(base: &Path, extra_paths: &[PathBuf]) -> io::Result<Vec<MangaDir>> {
    let mut out = Vec::new();
    let mut seen_paths = HashSet::new();
    let mut seen_names = HashSet::new();

    // The built-in library folder must be readable; propagate its error like `scan_library`.
    let base_entries: Vec<_> = fs::read_dir(base)?.flatten().collect();
    for entry in base_entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            push_unique_manga(&mut out, &mut seen_paths, &mut seen_names, name, path);
        } else if path.is_file() && is_supported_local_file(&path) {
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| name.clone());
            push_unique_manga(&mut out, &mut seen_paths, &mut seen_names, stem, path);
        }
    }

    for path in extra_paths {
        if path.is_dir() {
            if directory_is_single_manga(path) {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                push_unique_manga(&mut out, &mut seen_paths, &mut seen_names, name, path.clone());
            } else {
                scan_library_container(path, &mut out, &mut seen_paths, &mut seen_names);
            }
        } else if path.is_file() && is_supported_local_file(path) {
            let name = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            push_unique_manga(&mut out, &mut seen_paths, &mut seen_names, name, path.clone());
        }
    }

    out.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(out)
}

/// Names a user-added local path contributes to the library (used to un-hide re-added manga).
pub fn local_path_manga_names(path: &Path) -> Vec<String> {
    if path.is_file() {
        return path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .into_iter()
            .collect();
    }
    if !path.is_dir() {
        return Vec::new();
    }
    if directory_is_single_manga(path) {
        return path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .into_iter()
            .collect();
    }
    let mut names = Vec::new();
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            if p.is_dir() {
                names.push(name);
            } else if p.is_file() && is_supported_local_file(&p) {
                if let Some(stem) = p.file_stem() {
                    names.push(stem.to_string_lossy().into_owned());
                }
            }
        }
    }
    names
}

/// `LocalSource.getChapterList` + chapter-number recognition, returned in reading order
/// (ascending recognized chapter number, unnumbered chapters last).
///
/// Accepts a manga folder, a folder full of images (single chapter), or a standalone
/// archive/EPUB/image file (single chapter covering the whole file).
pub fn list_chapters(manga_dir: &Path) -> io::Result<Vec<ChapterEntry>> {
    if manga_dir.is_file() {
        let kind = chapter_kind(manga_dir);
        if kind == ChapterKind::Unsupported {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("unsupported file format: {}", manga_dir.display()),
            ));
        }
        let name = manga_dir
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .or_else(|| {
                manga_dir
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| manga_dir.display().to_string());
        return Ok(vec![ChapterEntry {
            path: manga_dir.to_path_buf(),
            name,
            kind,
            volume: None,
            number: None,
            number_value: -1.0,
        }]);
    }
    let title = manga_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut files: Vec<(PathBuf, String, ChapterKind)> = Vec::new();
    let mut direct_images = 0usize;
    for entry in fs::read_dir(manga_dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if file_name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            files.push((path, file_name, ChapterKind::Directory));
            continue;
        }
        let kind = chapter_kind(&path);
        match kind {
            ChapterKind::Archive | ChapterKind::Epub => {
                let name = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or(file_name);
                files.push((path, name, kind));
            }
            ChapterKind::Image if is_image_file(&path) => direct_images += 1,
            _ => {
                // Unknown extension but image bytes: treat like a loose image.
                if is_image_file(&path) {
                    direct_images += 1;
                }
            }
        }
    }
    if files.is_empty() {
        if direct_images > 0 {
            // A folder containing only images is one chapter; its pages are the images.
            return Ok(vec![ChapterEntry {
                path: manga_dir.to_path_buf(),
                name: title,
                kind: ChapterKind::Directory,
                volume: None,
                number: None,
                number_value: -1.0,
            }]);
        }
        return Ok(Vec::new());
    }

    // A directory and one or more archives can have the same chapter name.
    // Keep the directory name and show archive extensions only where needed.
    // Reserve every original name first, including names like "One.cbz".
    let mut used = HashSet::new();
    let mut duplicates = HashSet::new();
    for (_, name, _) in &files {
        if !used.insert(name.clone()) {
            duplicates.insert(name.clone());
        }
    }
    for (path, name, kind) in &mut files {
        if *kind == ChapterKind::Directory || !duplicates.contains(name) {
            continue;
        }
        let filename = path.file_name().unwrap().to_string_lossy();
        *name = filename.to_string();
        let mut suffix = 2;
        while !used.insert(name.clone()) {
            *name = format!("{filename} ({suffix})");
            suffix += 1;
        }
    }

    // Recognition reads the list from the most to the least recent; local files have no source
    // order, so feed it names in descending natural order.
    files.sort_by(|a, b| natural_cmp(&b.1, &a.1));
    let inputs: Vec<ChapterInput> = files
        .iter()
        .map(|(_, name, _)| ChapterInput {
            name: name.clone(),
            number: None,
            volume: None,
        })
        .collect();
    let numbering = parse_chapter_numbers(&title, &inputs);

    let mut chapters: Vec<ChapterEntry> = files
        .into_iter()
        .zip(numbering)
        .map(|((path, name, kind), numbers)| ChapterEntry {
            path,
            name,
            kind,
            number_value: numbers.chapter.as_deref().map_or(-1.0, to_double),
            volume: numbers.volume,
            number: numbers.chapter,
        })
        .collect();

    chapters.sort_by(|a, b| match (a.number.is_some(), b.number.is_some()) {
        (true, true) => a
            .number_value
            .partial_cmp(&b.number_value)
            .unwrap_or(Ordering::Equal)
            .then_with(|| natural_cmp(&a.name, &b.name)),
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => natural_cmp(&a.name, &b.name),
    });
    Ok(chapters)
}

fn open_zip(path: &Path) -> Result<ZipArchive<File>, String> {
    let file = File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    ZipArchive::new(file).map_err(|e| format!("cannot read zip {}: {e}", path.display()))
}

fn zip_pages(path: &Path) -> Result<Vec<String>, String> {
    let mut archive = open_zip(path)?;
    let mut pages = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();
        if is_junk_entry(&name) {
            continue;
        }
        let sniffed = if is_image_name(&name) {
            true
        } else {
            let prefix = read_prefix(&mut entry, 64);
            sniff_image(&prefix)
        };
        if sniffed {
            pages.push(name);
        }
    }
    sort_pages(&mut pages);
    Ok(pages)
}

fn zip_read_page(archive: &mut ZipArchive<File>, page: &str) -> Result<Vec<u8>, String> {
    let mut entry = archive
        .by_name(page)
        .map_err(|e| format!("cannot find page {page}: {e}"))?;
    let mut bytes = Vec::with_capacity(entry.size() as usize);
    entry
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read page {page}: {e}"))?;
    Ok(bytes)
}

fn tar_pages(path: &Path) -> Result<Vec<String>, String> {
    let file = File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let mut archive = tar::Archive::new(file);
    let mut pages = Vec::new();
    let entries = archive
        .entries()
        .map_err(|e| format!("cannot read tar {}: {e}", path.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot read tar entry: {e}"))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let Some(path) = entry.path().ok() else {
            continue;
        };
        let name = path.to_string_lossy().replace('\\', "/");
        if is_junk_entry(&name) {
            continue;
        }
        if is_image_name(&name) {
            pages.push(name);
        }
    }
    sort_pages(&mut pages);
    Ok(pages)
}

fn tar_read_page(path: &Path, page: &str) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let mut archive = tar::Archive::new(file);
    let entries = archive
        .entries()
        .map_err(|e| format!("cannot read tar {}: {e}", path.display()))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("cannot read tar entry: {e}"))?;
        let Some(entry_path) = entry.path().ok() else {
            continue;
        };
        let name = entry_path.to_string_lossy().replace('\\', "/");
        if name == page {
            let mut bytes = Vec::with_capacity(entry.size().min(64 * 1024 * 1024) as usize);
            entry
                .read_to_end(&mut bytes)
                .map_err(|e| format!("cannot read page {page}: {e}"))?;
            return Ok(bytes);
        }
    }
    Err(format!("cannot find page {page}"))
}

fn rar_pages(path: &Path) -> Result<Vec<String>, String> {
    let archive = rar_reader::Archive::open_path(path, rar_reader::Limits::default())
        .map_err(|e| format!("cannot read rar {}: {e}", path.display()))?;
    let mut pages: Vec<String> = archive
        .entries()
        .iter()
        .filter(|entry| entry.is_file())
        .map(|entry| entry.name.clone())
        .filter(|name| !is_junk_entry(name) && is_image_name(name))
        .collect();
    sort_pages(&mut pages);
    Ok(pages)
}

/// Reuses the last opened RAR archive so sequential page reads from a solid RAR are decoded
/// incrementally instead of restarting from the first entry for every page.
type RarArchive = rar_reader::Archive<std::io::BufReader<File>>;
static RAR_CACHE: OnceLock<Mutex<Option<(PathBuf, RarArchive)>>> = OnceLock::new();

fn rar_read_page(path: &Path, page: &str) -> Result<Vec<u8>, String> {
    let key = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let cache = RAR_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache
        .lock()
        .map_err(|_| "RAR reader lock was poisoned".to_string())?;
    let needs_open = !matches!(guard.as_ref(), Some((cached, _)) if *cached == key);
    if needs_open {
        let archive = rar_reader::Archive::open_path(path, rar_reader::Limits::default())
            .map_err(|e| format!("cannot read rar {}: {e}", path.display()))?;
        *guard = Some((key, archive));
    }
    let Some((_, archive)) = guard.as_mut() else {
        return Err(format!("cannot open rar {}", path.display()));
    };
    let index = archive
        .entries()
        .iter()
        .position(|entry| entry.is_file() && entry.name == page)
        .ok_or_else(|| format!("cannot find page {page}"))?;
    let result = archive.extract_to_vec(index);
    if result.is_err() {
        *guard = None;
    }
    result.map_err(|e| format!("cannot read page {page}: {e}"))
}

fn sevenz_pages(path: &Path) -> Result<Vec<String>, String> {
    // Metadata-only open: listing pages does not decompress the archive contents.
    let archive = sevenz_rust2::Archive::open(path)
        .map_err(|e| format!("cannot read 7z {}: {e}", path.display()))?;
    let mut pages: Vec<String> = archive
        .files
        .iter()
        .filter(|entry| !entry.is_directory && !is_junk_entry(&entry.name) && is_image_name(&entry.name))
        .map(|entry| entry.name.clone())
        .collect();
    sort_pages(&mut pages);
    Ok(pages)
}

/// Pages of the open 7z archive kept for stepping back without decompressing from the start.
const SEVENZ_RECENT: usize = 8;

/// A 7z archive being decompressed front to back on its own thread, which waits between pages.
/// Solid archives can only be read in order, so reading on continues where the last page ended.
struct SevenzStream {
    path: PathBuf,
    entries: Receiver<(String, Result<Vec<u8>, String>)>,
    recent: VecDeque<(String, Vec<u8>)>,
}

static SEVENZ_CACHE: Mutex<Option<SevenzStream>> = Mutex::new(None);

impl SevenzStream {
    fn open(path: PathBuf) -> Result<Self, String> {
        let mut reader =
            sevenz_rust2::ArchiveReader::open(&path, sevenz_rust2::Password::empty())
                .map_err(|e| format!("cannot read 7z {}: {e}", path.display()))?;
        let (tx, entries) = sync_channel(1);
        std::thread::spawn(move || {
            let result = reader.for_each_entries_with_decision(|entry, input| {
                if entry.is_directory() || !is_image_name(entry.name()) {
                    return Ok(sevenz_rust2::EntryDecision::Continue);
                }
                let mut bytes = Vec::with_capacity(entry.size().min(64 * 1024 * 1024) as usize);
                let page = input.read_to_end(&mut bytes).map(|_| bytes);
                let sent = tx.send((entry.name().to_string(), page.map_err(|e| e.to_string())));
                // Nobody listens once another archive is opened or the reader closes.
                Ok(match sent {
                    Ok(()) => sevenz_rust2::EntryDecision::Continue,
                    Err(_) => sevenz_rust2::EntryDecision::Stop,
                })
            });
            if let Err(error) = result {
                let _ = tx.send((String::new(), Err(error.to_string())));
            }
        });
        Ok(Self { path, entries, recent: VecDeque::new() })
    }

    /// Continues to `page`; `None` when the rest of the archive does not contain it.
    fn read(&mut self, page: &str) -> Option<Result<Vec<u8>, String>> {
        if let Some((_, bytes)) = self.recent.iter().find(|(name, _)| name == page) {
            return Some(Ok(bytes.clone()));
        }
        while let Ok((name, result)) = self.entries.recv() {
            match result {
                Ok(bytes) => {
                    let found = (name == page).then(|| bytes.clone());
                    self.recent.push_back((name, bytes));
                    if self.recent.len() > SEVENZ_RECENT {
                        self.recent.pop_front();
                    }
                    if found.is_some() {
                        return found.map(Ok);
                    }
                }
                Err(error) if name == page || name.is_empty() => return Some(Err(error)),
                Err(_) => (),
            }
        }
        None
    }
}

fn sevenz_read_page(path: &Path, page: &str) -> Result<Vec<u8>, String> {
    let key = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut stream = SEVENZ_CACHE.lock().map_err(|_| "7z reader lock was poisoned".to_string())?;
    let open = stream.as_mut().filter(|open| open.path == key);
    if let Some(Ok(bytes)) = open.and_then(|open| open.read(page)) {
        return Ok(bytes);
    }
    // Another archive, or a page further back than the recent ones: start from the front.
    *stream = None;
    let fresh = stream.insert(SevenzStream::open(key)?);
    fresh
        .read(page)
        .unwrap_or_else(|| Err(format!("cannot find page {page}")))
        .map_err(|e| format!("cannot read page {page}: {e}"))
}

/// Closes archives kept open for sequential reading.
pub fn release_archives() {
    if let Ok(mut stream) = SEVENZ_CACHE.lock() {
        *stream = None;
    }
    if let Some(Ok(mut archive)) = RAR_CACHE.get().map(Mutex::lock) {
        *archive = None;
    }
}

/// Reads a single page without keeping the archive open.
fn sevenz_read_once(path: &Path, page: &str) -> Result<Vec<u8>, String> {
    let mut reader = sevenz_rust2::ArchiveReader::open(path, sevenz_rust2::Password::empty())
        .map_err(|e| format!("cannot read 7z {}: {e}", path.display()))?;
    let mut bytes: Option<Vec<u8>> = None;
    let mut read_error: Option<String> = None;
    let result = reader.for_each_entries_with_decision(|entry, input| {
        if !entry.is_directory() && entry.name() == page {
            let mut buf = Vec::with_capacity(entry.size().min(64 * 1024 * 1024) as usize);
            match input.read_to_end(&mut buf) {
                Ok(_) => bytes = Some(buf),
                Err(e) => read_error = Some(e.to_string()),
            }
            return Ok(sevenz_rust2::EntryDecision::Stop);
        }
        Ok(sevenz_rust2::EntryDecision::Continue)
    });
    if let Some(bytes) = bytes {
        return Ok(bytes);
    }
    if let Some(error) = read_error {
        return Err(format!("cannot read page {page}: {error}"));
    }
    result.map_err(|e| format!("cannot read 7z {}: {e}", path.display()))?;
    Err(format!("cannot find page {page}"))
}

// ---------------------------------------------------------------------------------------------
// EPUB (ZIP container: META-INF/container.xml -> OPF manifest/spine -> XHTML image references)
// ---------------------------------------------------------------------------------------------

fn percent_decode(input: &str) -> String {
    fn hex(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(hi * 16 + lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn normalize_zip_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let normalized = path.replace('\\', "/");
    for part in normalized.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn join_archive_path(base_file: &str, href: &str) -> String {
    let href = href.split(['#', '?']).next().unwrap_or("");
    let decoded = percent_decode(href);
    if decoded.starts_with('/') {
        return normalize_zip_path(&decoded);
    }
    let base_dir = base_file
        .replace('\\', "/")
        .rsplit_once('/')
        .map(|(dir, _)| dir.to_string())
        .unwrap_or_default();
    if base_dir.is_empty() {
        normalize_zip_path(&decoded)
    } else {
        normalize_zip_path(&format!("{base_dir}/{decoded}"))
    }
}

fn find_zip_entry(zip: &ZipArchive<File>, wanted: &str) -> Option<String> {
    let wanted = normalize_zip_path(wanted);
    if let Some(name) = zip.file_names().find(|name| *name == wanted) {
        return Some(name.to_string());
    }
    let lower = wanted.to_lowercase();
    zip.file_names()
        .find(|name| normalize_zip_path(name).to_lowercase() == lower)
        .map(str::to_string)
}

fn read_zip_text(zip: &mut ZipArchive<File>, path: &str) -> Option<String> {
    let mut entry = zip.by_name(path).ok()?;
    let mut text = String::new();
    entry.read_to_string(&mut text).ok()?;
    Some(text)
}

/// Collects `<tag ...>` opening tags (tag names are case-sensitive in XML and lower-case here).
fn find_tags(xml: &str, tag: &str) -> Vec<String> {
    let mut out = Vec::new();
    let needle = format!("<{tag}");
    let bytes = xml.as_bytes();
    let mut pos = 0;
    while let Some(rel) = xml[pos..].find(&needle) {
        let start = pos + rel;
        let after = start + needle.len();
        let boundary = bytes
            .get(after)
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/');
        if boundary {
            if let Some(end_rel) = xml[after..].find('>') {
                let end = after + end_rel + 1;
                out.push(xml[start..end].to_string());
                pos = end;
                continue;
            }
        }
        pos = after;
    }
    out
}

/// Reads `name="value"` / `name='value'` from an XML tag (ignores prefix matches like xlink:href).
fn attr_value(tag: &str, name: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let mut search_from = 0;
    while let Some(rel) = tag[search_from..].find(name) {
        let idx = search_from + rel;
        let before_ok = idx == 0
            || bytes[idx - 1].is_ascii_whitespace()
            || bytes[idx - 1] == b'<';
        let after_name = idx + name.len();
        if before_ok && after_name < bytes.len() {
            let mut j = after_name;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let quote = bytes[j];
                    let value_start = j + 1;
                    if let Some(end_rel) = tag[value_start..].find(quote as char) {
                        return Some(tag[value_start..value_start + end_rel].to_string());
                    }
                }
            }
        }
        search_from = after_name;
    }
    None
}

fn xhtml_image_refs(xhtml: &str) -> Vec<String> {
    let mut refs: Vec<(usize, String)> = Vec::new();
    for tag_name in ["img", "image"] {
        let needle = format!("<{tag_name}");
        let bytes = xhtml.as_bytes();
        let mut pos = 0;
        while let Some(rel) = xhtml[pos..].find(&needle) {
            let start = pos + rel;
            let after = start + needle.len();
            let boundary = bytes
                .get(after)
                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/');
            if boundary {
                if let Some(end_rel) = xhtml[after..].find('>') {
                    let end = after + end_rel + 1;
                    let tag = &xhtml[start..end];
                    if let Some(value) = attr_value(tag, "src")
                        .or_else(|| attr_value(tag, "xlink:href"))
                        .or_else(|| attr_value(tag, "href"))
                    {
                        refs.push((start, value));
                    }
                    pos = end;
                    continue;
                }
            }
            pos = after;
        }
    }
    // Preserve document order when a single XHTML file has several image elements.
    refs.sort_by_key(|(position, _)| *position);
    refs.into_iter().map(|(_, value)| value).collect()
}

fn push_epub_page(
    zip: &ZipArchive<File>,
    pages: &mut Vec<String>,
    seen: &mut HashSet<String>,
    resolved: &str,
) {
    if let Some(actual) = find_zip_entry(zip, resolved) {
        if seen.insert(actual.clone()) {
            pages.push(actual);
        }
    }
}

fn epub_pages(path: &Path) -> Result<Vec<String>, String> {
    let mut zip = open_zip(path)?;
    let mut opf_path: Option<String> = None;
    if let Some(container) = find_zip_entry(&zip, "META-INF/container.xml") {
        if let Some(text) = read_zip_text(&mut zip, &container) {
            for tag in find_tags(&text, "rootfile") {
                if let Some(full_path) = attr_value(&tag, "full-path") {
                    let resolved = normalize_zip_path(&percent_decode(&full_path));
                    opf_path = find_zip_entry(&zip, &resolved);
                    if opf_path.is_some() {
                        break;
                    }
                }
            }
        }
    }
    if opf_path.is_none() {
        opf_path = zip
            .file_names()
            .find(|name| name.to_lowercase().ends_with(".opf"))
            .map(str::to_string);
    }
    let opf_path = opf_path.ok_or_else(|| {
        format!(
            "EPUB package file (.opf) not found in {}",
            path.display()
        )
    })?;
    let opf = read_zip_text(&mut zip, &opf_path)
        .ok_or_else(|| format!("cannot read EPUB package file {opf_path}"))?;

    struct ManifestItem {
        href: String,
        media_type: String,
    }
    let mut manifest: HashMap<String, ManifestItem> = HashMap::new();
    for tag in find_tags(&opf, "item") {
        if let (Some(id), Some(href)) = (attr_value(&tag, "id"), attr_value(&tag, "href")) {
            manifest.insert(
                id,
                ManifestItem {
                    href,
                    media_type: attr_value(&tag, "media-type").unwrap_or_default(),
                },
            );
        }
    }

    let mut pages = Vec::new();
    let mut seen = HashSet::new();
    for tag in find_tags(&opf, "itemref") {
        let Some(idref) = attr_value(&tag, "idref") else {
            continue;
        };
        let Some(item) = manifest.get(&idref) else {
            continue;
        };
        let resolved = join_archive_path(&opf_path, &item.href);
        let media = item.media_type.to_ascii_lowercase();
        if media.starts_with("image/") || is_image_name(&resolved) {
            push_epub_page(&zip, &mut pages, &mut seen, &resolved);
            continue;
        }
        let looks_like_document = media.contains("html")
            || media.contains("xml")
            || resolved.to_ascii_lowercase().ends_with(".xhtml")
            || resolved.to_ascii_lowercase().ends_with(".html")
            || resolved.to_ascii_lowercase().ends_with(".htm")
            || resolved.to_ascii_lowercase().ends_with(".svg");
        if !looks_like_document {
            continue;
        }
        let Some(doc_name) = find_zip_entry(&zip, &resolved) else {
            continue;
        };
        let Some(text) = read_zip_text(&mut zip, &doc_name) else {
            continue;
        };
        for href in xhtml_image_refs(&text) {
            let image_path = join_archive_path(&doc_name, &href);
            let looks_image = is_image_name(&image_path)
                || find_zip_entry(&zip, &image_path)
                    .is_some_and(|actual| is_image_name(&actual));
            if looks_image {
                push_epub_page(&zip, &mut pages, &mut seen, &image_path);
            }
        }
    }

    if pages.is_empty() {
        // Fixed-layout / comic EPUBs without a useful spine: fall back to every image entry.
        let mut all: Vec<String> = zip
            .file_names()
            .filter(|name| !is_junk_entry(name) && is_image_name(name))
            .map(str::to_string)
            .collect();
        sort_pages(&mut all);
        pages = all;
    }
    if pages.is_empty() {
        return Err(
            "EPUB içinde görsel sayfa bulunamadı (metin tabanlı EPUB desteklenmiyor)".to_string(),
        );
    }
    Ok(pages)
}

/// Page entries of a chapter, in reading order (`DirectoryPageLoader` / `ArchivePageLoader`).
pub fn list_pages(chapter_path: &Path) -> Result<Vec<String>, String> {
    match chapter_kind(chapter_path) {
        ChapterKind::Directory => {
            let mut pages = Vec::new();
            let entries = fs::read_dir(chapter_path)
                .map_err(|e| format!("cannot list {}: {e}", chapter_path.display()))?;
            for entry in entries {
                let entry = entry.map_err(|e| e.to_string())?;
                let name = entry.file_name().to_string_lossy().into_owned();
                let path = entry.path();
                if name.starts_with('.') || path.is_dir() || !is_image_file(&path) {
                    continue;
                }
                pages.push(name);
            }
            sort_pages(&mut pages);
            Ok(pages)
        }
        ChapterKind::Archive => {
            let ext = extension(chapter_path).unwrap_or_default();
            match ext.as_str() {
                "zip" | "cbz" => zip_pages(chapter_path),
                "tar" | "cbt" => tar_pages(chapter_path),
                "rar" | "cbr" => rar_pages(chapter_path),
                "7z" | "cb7" => sevenz_pages(chapter_path),
                other => Err(format!("unsupported archive type '.{other}'")),
            }
        }
        ChapterKind::Epub => epub_pages(chapter_path),
        ChapterKind::Image => {
            let name = chapter_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .ok_or_else(|| format!("invalid image path: {}", chapter_path.display()))?;
            Ok(vec![name])
        }
        ChapterKind::Unsupported => Err(format!(
            "unsupported chapter format: {}",
            chapter_path.display()
        )),
    }
}

/// Reads one page listed by `list_pages`.
pub fn read_page(chapter_path: &Path, page: &str) -> Result<Vec<u8>, String> {
    match chapter_kind(chapter_path) {
        ChapterKind::Directory => {
            if matches!(page, "" | "." | "..") || page.contains(['/', '\\']) {
                return Err("invalid page name".to_string());
            }
            fs::read(chapter_path.join(page)).map_err(|e| format!("cannot read page {page}: {e}"))
        }
        ChapterKind::Archive => {
            let ext = extension(chapter_path).unwrap_or_default();
            match ext.as_str() {
                "zip" | "cbz" => zip_read_page(&mut open_zip(chapter_path)?, page),
                "tar" | "cbt" => tar_read_page(chapter_path, page),
                "rar" | "cbr" => rar_read_page(chapter_path, page),
                "7z" | "cb7" => sevenz_read_page(chapter_path, page),
                other => Err(format!("unsupported archive type '.{other}'")),
            }
        }
        ChapterKind::Epub => zip_read_page(&mut open_zip(chapter_path)?, page),
        ChapterKind::Image => {
            let name = chapter_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if page == name || page.is_empty() {
                fs::read(chapter_path).map_err(|e| format!("cannot read page {name}: {e}"))
            } else {
                Err(format!("cannot find page {page}"))
            }
        }
        ChapterKind::Unsupported => Err("chapter format is not readable in mihon-rs".to_string()),
    }
}

/// Covers load for many series at once, so they leave the archive being read alone.
fn read_cover_page(path: &Path, page: &str) -> Result<Vec<u8>, String> {
    match extension(path).as_deref() {
        Some("7z" | "cb7") if path.is_file() => sevenz_read_once(path, page),
        _ => read_page(path, page),
    }
}

/// Finds a cover for a local manga: explicit `cover.*` files, otherwise the first readable page
/// of the first chapter (works for CBZ/CBR/CB7/CBT/EPUB and image folders).
pub fn cover_bytes(path: &Path) -> Result<Vec<u8>, String> {
    if path.is_dir() {
        for name in [
            "cover.jpg", "cover.jpeg", "cover.png", "cover.webp", "cover.JPG", "cover.PNG",
            "Cover.jpg", "Cover.png", "folder.jpg", "folder.png",
        ] {
            let file = path.join(name);
            if file.is_file() {
                if let Ok(bytes) = fs::read(&file) {
                    return Ok(bytes);
                }
            }
        }
        let chapters = list_chapters(path).map_err(|e| format!("cannot list chapters: {e}"))?;
        for chapter in chapters {
            let Ok(pages) = list_pages(&chapter.path) else {
                continue;
            };
            if let Some(first) = pages.first() {
                if let Ok(bytes) = read_cover_page(&chapter.path, first) {
                    return Ok(bytes);
                }
            }
        }
        return Err("no cover or readable page found".to_string());
    }
    match chapter_kind(path) {
        ChapterKind::Image => fs::read(path).map_err(|e| format!("cannot read cover: {e}")),
        ChapterKind::Unsupported => Err(format!("unsupported local file: {}", path.display())),
        _ => {
            let pages = list_pages(path)?;
            let first = pages
                .first()
                .ok_or_else(|| "no pages in archive".to_string())?;
            read_cover_page(path, first)
        }
    }
}

/// Writes every page of a chapter to `out_dir`, numbered so the folder sorts in reading order.
pub fn export_chapter(chapter_path: &Path, out_dir: &Path) -> Result<usize, String> {
    let pages = list_pages(chapter_path)?;
    fs::create_dir_all(out_dir).map_err(|e| format!("cannot create {}: {e}", out_dir.display()))?;
    if chapter_path.is_file() && chapter_kind(chapter_path) == ChapterKind::Image {
        let bytes = read_page(chapter_path, pages.first().map(String::as_str).unwrap_or(""))?;
        let base = chapter_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "page".to_string());
        let target = out_dir.join(format!("0001_{base}"));
        fs::write(&target, bytes).map_err(|e| format!("cannot write {}: {e}", target.display()))?;
        return Ok(1);
    }
    // Reuse the central directory across pages instead of reparsing it for each read.
    let mut zip = match chapter_kind(chapter_path) {
        ChapterKind::Epub => Some(open_zip(chapter_path)?),
        ChapterKind::Archive if matches!(extension(chapter_path).as_deref(), Some("zip" | "cbz")) => {
            Some(open_zip(chapter_path)?)
        }
        _ => None,
    };
    for (i, page) in pages.iter().enumerate() {
        let bytes = match &mut zip {
            Some(archive) => zip_read_page(archive, page)?,
            None => read_page(chapter_path, page)?,
        };
        let base = page
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(page)
            .replace([':', '*', '?', '"', '<', '>', '|'], "_");
        let target = out_dir.join(format!("{:04}_{base}", i + 1));
        fs::write(&target, bytes).map_err(|e| format!("cannot write {}: {e}", target.display()))?;
    }
    Ok(pages.len())
}

pub fn content_type_for(page: &str, bytes: &[u8]) -> &'static str {
    let ext = page
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "heif" | "heic" => "image/heic",
        "jxl" => "image/jxl",
        "jp2" => "image/jp2",
        "jpx" => "image/jpx",
        _ => {
            if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
                "image/jpeg"
            } else if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
                "image/png"
            } else if bytes.starts_with(b"GIF8") {
                "image/gif"
            } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
                "image/webp"
            } else {
                "application/octet-stream"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn temp_dir(tag: &str) -> PathBuf {
        let unique = format!(
            "mihon-rs-local-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let dir = std::env::temp_dir().join(unique);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_stored_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, bytes) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];
    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

    #[test]
    fn natural_order_compares_numbers_numerically() {
        let mut names = vec!["page10.jpg", "page2.jpg", "page1.jpg", "Page3.jpg"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            vec!["page1.jpg", "page2.jpg", "Page3.jpg", "page10.jpg"]
        );
        assert_eq!(natural_cmp("file2", "file10"), Ordering::Less);
        assert_eq!(natural_cmp("abc", "ABC"), Ordering::Equal);
    }

    #[test]
    fn image_names_and_magic_bytes() {
        assert!(is_image_name("001.JPG"));
        assert!(is_image_name("cover.webp"));
        assert!(is_image_name("page_01.PNG"));
        assert!(!is_image_name("ComicInfo.xml"));
        assert!(sniff_image(&[0xFF, 0xD8, 0xFF, 0xE0]));
        assert!(sniff_image(&[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A
        ]));
        assert!(sniff_image(b"BM\x00\x00\x00\x00"));
        assert!(!sniff_image(b"<html>not an image</html>"));
    }

    #[test]
    fn chapter_kinds() {
        assert_eq!(chapter_kind(Path::new("x.cbz")), ChapterKind::Archive);
        assert_eq!(chapter_kind(Path::new("x.CBR")), ChapterKind::Archive);
        assert_eq!(chapter_kind(Path::new("x.cb7")), ChapterKind::Archive);
        assert_eq!(chapter_kind(Path::new("x.cbt")), ChapterKind::Archive);
        assert_eq!(chapter_kind(Path::new("x.EPUB")), ChapterKind::Epub);
        assert_eq!(chapter_kind(Path::new("x.png")), ChapterKind::Image);
        assert_eq!(chapter_kind(Path::new("x.txt")), ChapterKind::Unsupported);
    }

    #[test]
    fn directory_pages_allow_repeated_dots_inside_filenames() {
        let root = temp_dir("dots");
        fs::write(root.join("page..01.png"), PNG).unwrap();
        let pages = list_pages(&root).unwrap();
        assert_eq!(pages, ["page..01.png"]);
        assert_eq!(read_page(&root, &pages[0]).unwrap(), PNG);
        for name in ["", ".", "..", "../page.png", r"..\page.png", "sub/page.png"] {
            assert_eq!(read_page(&root, name).unwrap_err(), "invalid page name");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn export_cbz_preserves_page_order_and_contents() {
        let root = temp_dir("export");
        let book = root.join("book.cbz");
        let out = root.join("out");
        write_stored_zip(
            &book,
            &[("pages/10.jpg", JPEG), ("pages/2.png", PNG), ("info.txt", b"text")],
        );
        assert_eq!(export_chapter(&book, &out).unwrap(), 2);
        assert_eq!(fs::read(out.join("0001_2.png")).unwrap(), PNG);
        assert_eq!(fs::read(out.join("0002_10.jpg")).unwrap(), JPEG);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn matching_folder_and_archive_names_have_separate_progress_keys() {
        let root = temp_dir("same-name");
        fs::create_dir(root.join("One")).unwrap();
        for file in ["One.cbz", "One.zip", "One.cbz.zip", "Two.cbz"] {
            write_stored_zip(&root.join(file), &[("001.png", PNG)]);
        }
        let names: HashSet<_> = list_chapters(&root).unwrap().into_iter().map(|c| c.name).collect();
        assert_eq!(names.len(), 5);
        for name in ["One", "One.cbz", "One.zip", "Two"] {
            assert!(names.contains(name));
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reads_cbz_chapters_and_standalone_files() {
        let root = temp_dir("cbz");
        let manga = root.join("My Manga");
        fs::create_dir_all(manga.join("Chapter 1")).unwrap();
        fs::write(manga.join("Chapter 1").join("001.jpg"), JPEG).unwrap();
        fs::write(manga.join("Chapter 1").join("002.jpg"), JPEG).unwrap();
        write_stored_zip(
            &manga.join("Chapter 2.cbz"),
            &[("pages/001.png", PNG), ("pages/002.png", PNG)],
        );
        let chapters = list_chapters(&manga).unwrap();
        assert_eq!(chapters.len(), 2);
        assert_eq!(list_pages(&chapters[0].path).unwrap().len(), 2);
        assert_eq!(
            list_pages(&chapters[1].path).unwrap(),
            vec!["pages/001.png", "pages/002.png"]
        );
        assert_eq!(read_page(&chapters[1].path, "pages/002.png").unwrap(), PNG);

        // Standalone CBZ as a one-chapter manga.
        let standalone = root.join("Single Volume.cbz");
        write_stored_zip(&standalone, &[("01.jpg", JPEG), ("02.jpg", JPEG)]);
        let chapters = list_chapters(&standalone).unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters[0].name, "Single Volume");
        assert_eq!(
            list_pages(&chapters[0].path).unwrap(),
            vec!["01.jpg", "02.jpg"]
        );

        // Image-only folder as a one-chapter manga.
        let images_only = root.join("Images Only");
        fs::create_dir_all(&images_only).unwrap();
        fs::write(images_only.join("001.jpg"), JPEG).unwrap();
        fs::write(images_only.join("002.jpg"), JPEG).unwrap();
        let chapters = list_chapters(&images_only).unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters[0].path, images_only);
        assert_eq!(list_pages(&chapters[0].path).unwrap().len(), 2);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn library_with_extra_paths_discovers_standalone_files_and_folders() {
        let root = temp_dir("scan");
        let library = root.join("library");
        fs::create_dir_all(library.join("Builtin Manga")).unwrap();
        let single_cbz = root.join("External Manga.cbz");
        write_stored_zip(&single_cbz, &[("001.jpg", JPEG)]);
        let extra_root = root.join("External Library");
        fs::create_dir_all(extra_root.join("Series A").join("Chapter 1")).unwrap();
        fs::write(extra_root.join("Series A").join("Chapter 1").join("001.jpg"), JPEG).unwrap();
        write_stored_zip(&extra_root.join("Series B.cbz"), &[("001.jpg", JPEG)]);
        let chapter_folder = root.join("Chapter Folder Manga");
        fs::create_dir_all(chapter_folder.join("Ch 1")).unwrap();
        fs::write(chapter_folder.join("Ch 1").join("001.jpg"), JPEG).unwrap();

        let mangas = scan_library_with_paths(
            &library,
            &[
                single_cbz.clone(),
                extra_root.clone(),
                chapter_folder.clone(),
            ],
        )
        .unwrap();
        let names: Vec<&str> = mangas.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"Builtin Manga"));
        assert!(names.contains(&"External Manga"));
        assert!(names.contains(&"Series A"));
        assert!(names.contains(&"Series B"));
        assert!(names.contains(&"Chapter Folder Manga"));
        let series_a = mangas.iter().find(|m| m.name == "Series A").unwrap();
        assert_eq!(list_chapters(&series_a.path).unwrap().len(), 1);
        let standalone = mangas.iter().find(|m| m.name == "External Manga").unwrap();
        assert!(standalone.path.is_file());
        assert_eq!(list_chapters(&standalone.path).unwrap().len(), 1);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reads_epub_spine_images_in_order() {
        let root = temp_dir("epub");
        let epub = root.join("comic.epub");
        write_stored_zip(
            &epub,
            &[
                (
                    "META-INF/container.xml",
                    br#"<?xml version="1.0"?><container><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
                ),
                (
                    "OEBPS/content.opf",
                    br#"<?xml version="1.0"?><package><manifest><item id="p2" href="text/p2.xhtml" media-type="application/xhtml+xml"/><item id="p1" href="text/p1.xhtml" media-type="application/xhtml+xml"/><item id="img" href="images/001.jpg" media-type="image/jpeg"/></manifest><spine><itemref idref="p1"/><itemref idref="p2"/></spine></package>"#,
                ),
                (
                    "OEBPS/text/p1.xhtml",
                    br#"<html><body><img src="../images/002.jpg"/></body></html>"#,
                ),
                (
                    "OEBPS/text/p2.xhtml",
                    br#"<html><body><svg><image xlink:href="../images/001.jpg"/></svg><img src="../images/003%20final.jpg"/></body></html>"#,
                ),
                ("OEBPS/images/001.jpg", JPEG),
                ("OEBPS/images/002.jpg", JPEG),
                ("OEBPS/images/003 final.jpg", JPEG),
            ],
        );
        let pages = list_pages(&epub).unwrap();
        assert_eq!(
            pages,
            vec![
                "OEBPS/images/002.jpg",
                "OEBPS/images/001.jpg",
                "OEBPS/images/003 final.jpg"
            ]
        );
        assert_eq!(read_page(&epub, &pages[0]).unwrap(), JPEG);

        // Standalone EPUB is a one-chapter manga, and its first image can serve as cover.
        let chapters = list_chapters(&epub).unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters[0].kind, ChapterKind::Epub);
        assert_eq!(cover_bytes(&epub).unwrap(), JPEG);
        let _ = fs::remove_dir_all(&root);
    }

    fn from_hex(text: &str) -> Vec<u8> {
        let bytes = text.as_bytes();
        let digit = |b: u8| match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            _ => 0,
        };
        bytes
            .chunks_exact(2)
            .map(|pair| digit(pair[0]) * 16 + digit(pair[1]))
            .collect()
    }

    #[test]
    fn reads_rar_and_7z_archives() {
        let root = temp_dir("rar7z");
        let cbr = root.join("sample.cbr");
        fs::write(
            &cbr,
            from_hex("526172211a070100c1df5f5603010400c38a8e602302030bc40004c4002059a95090800000073030312e706e670a030200cea87d6e90dd0189504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da63fcff1f0003030200efbfa7db0000000049454e44ae426082313e46492302030bc40004c4002059a95090800000073030322e706e670a030200cea87d6e90dd0189504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da63fcff1f0003030200efbfa7db0000000049454e44ae4260821d77565103050400"),
        )
        .unwrap();
        let pages = list_pages(&cbr).unwrap();
        assert_eq!(pages, vec!["001.png", "002.png"]);
        let first = read_page(&cbr, "001.png").unwrap();
        assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
        let second = read_page(&cbr, "002.png").unwrap();
        assert_eq!(first, second);
        assert_eq!(cover_bytes(&cbr).unwrap(), first);

        let cb7 = root.join("sample.cb7");
        fs::write(
            &cb7,
            from_hex("377abcaf271c0004308b5eaab5000000000000001400000000000000eeb4ff01e0008700455d00449405c47a27f6f7ee898e509088b3aad55020963377f6c0f91dd2e97de3e8b034c1c126f6ac60eccfea09a04d6047381bcd2be5e3eff550681a3fa574a10306e7c3c0000000e0007800605d0000813307ae0fd29aba3d40bb94641c7eeb6263f6b997922ae1a2ed1c8005d7d0b21661eee1f877d472ae3863544f946cd45ecded12ece875764d6db5e4018d88ddb84e4663540b4ebfae40d7a07f482d4825a3d5f3da1b9ca470443059ca00000017064d01096800070b010001212101180c790000"),
        )
        .unwrap();
        let pages = list_pages(&cb7).unwrap();
        assert_eq!(pages, vec!["001.png", "002.png"]);
        assert_eq!(read_page(&cb7, &pages[0]).unwrap(), first);
        assert_eq!(read_page(&cb7, &pages[1]).unwrap(), first);
        // Stepping back, asking for a missing page and reopening all recover.
        assert_eq!(read_page(&cb7, &pages[0]).unwrap(), first);
        assert!(read_page(&cb7, "missing.png").is_err());
        assert_eq!(read_page(&cb7, &pages[1]).unwrap(), first);
        release_archives();
        assert_eq!(read_page(&cb7, &pages[0]).unwrap(), first);
        assert_eq!(cover_bytes(&cb7).unwrap(), first);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parser_helpers_handle_attributes_and_relative_paths() {
        let tag = r#"<item id="p1" href="text/ch1.xhtml" media-type="application/xhtml+xml">"#;
        assert_eq!(attr_value(tag, "id").as_deref(), Some("p1"));
        assert_eq!(attr_value(tag, "href").as_deref(), Some("text/ch1.xhtml"));
        assert_eq!(attr_value(tag, "data-x").as_deref(), None);
        assert_eq!(
            attr_value(r#"<image xlink:href="../images/a.jpg"/>"#, "href").as_deref(),
            None
        );
        assert_eq!(
            attr_value(r#"<image xlink:href="../images/a.jpg"/>"#, "xlink:href").as_deref(),
            Some("../images/a.jpg")
        );
        assert_eq!(join_archive_path("OEBPS/text/p1.xhtml", "../images/a.jpg"), "OEBPS/images/a.jpg");
        assert_eq!(join_archive_path("content.opf", "images/a%20b.png#frag"), "images/a b.png");
        assert_eq!(percent_decode("a%20b%2Fc"), "a b/c");
    }
}
