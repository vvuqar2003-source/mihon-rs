//! Offline chapter downloads: CBZ files stored under
//! `%LOCALAPPDATA%\mikeyomi\downloads\<manga>\<chapter>.cbz` (Mikeyomi's download layout).
//!
//! Folder/file names are percent-encoded for characters Windows does not allow in file names
//! (`<>:"/\|?*%`, control characters, trailing dots and spaces, reserved names) so the original manga/chapter names can be recovered
//! when the downloads folder is scanned on the next start.

pub mod location;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

pub fn downloads_root() -> PathBuf {
    crate::app_paths::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("downloads")
}

fn escape(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        let byte = ch as u32;
        if byte < 0x20 || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '%')
        {
            out.push_str(&format!("%{:02X}", byte));
        } else {
            out.push(ch);
        }
    }
    out
}

/// Device names Windows reserves, with or without an extension.
fn is_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

/// Encodes whatever Windows does not allow in a file name as `%XX`: special characters, trailing
/// dots and spaces, and the first letter of a reserved name.
pub fn encode_name(name: &str) -> String {
    let body = name.trim_end_matches(['.', ' ']);
    let mut out = escape(body);
    for byte in name[body.len()..].bytes() {
        out.push_str(&format!("%{byte:02X}"));
    }
    if out.is_empty() {
        "x".to_string()
    } else if is_reserved(&out) {
        format!("%{:02X}{}", out.as_bytes()[0], &out[1..])
    } else {
        out
    }
}

/// What a file saved for `name` by versions up to 0.3.1 scans back as, when that differs: they
/// dropped surrounding spaces and trailing dots and put `_` before reserved names.
fn old_name(name: &str) -> Option<String> {
    let escaped = escape(name.trim());
    let old = match escaped.trim_end_matches(['.', ' ']) {
        "" => "x".to_string(),
        old if is_reserved(old) => format!("_{old}"),
        old => old.to_string(),
    };
    Some(decode_name(&old)).filter(|old| old != name)
}

/// [`old_name`], unless the file could just as well belong to another of the `known` names.
fn unambiguous_old_name(name: &str, known: &[&str]) -> Option<String> {
    let old = old_name(name)?;
    let shared = known
        .iter()
        .any(|&other| other != name && (other == old || old_name(other).as_deref() == Some(&old)));
    (!shared).then_some(old)
}

/// Files downloads saved by older versions under the names the app knows them by. The files stay
/// where they are, and one that could belong to several titles or chapters keeps its scanned name.
pub fn adopt_old_names(
    files: &mut HashMap<(String, String), PathBuf>,
    titles: &[&str],
    listings: &[(&str, Vec<&str>)],
) {
    fn rename(files: &mut HashMap<(String, String), PathBuf>, from: (String, String), to: (String, String)) {
        if !files.contains_key(&to) {
            if let Some(path) = files.remove(&from) {
                files.insert(to, path);
            }
        }
    }
    for title in titles {
        if let Some(old) = unambiguous_old_name(title, titles) {
            let chapters: Vec<_> = files.keys().filter(|(m, _)| *m == old).cloned().collect();
            for from in chapters {
                let to = (title.to_string(), from.1.clone());
                rename(files, from, to);
            }
        }
    }
    for (title, chapters) in listings {
        for chapter in chapters {
            if let Some(old) = unambiguous_old_name(chapter, chapters) {
                rename(files, (title.to_string(), old), (title.to_string(), chapter.to_string()));
            }
        }
    }
}

/// Reverses [`encode_name`].
pub fn decode_name(name: &str) -> String {
    let bytes = name.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(hex) = name.get(i + 1..i + 3) {
                if let Ok(value) = u8::from_str_radix(hex, 16) {
                    out.push(value);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn chapter_path(root: &Path, manga: &str, chapter: &str) -> PathBuf {
    root.join(encode_name(manga))
        .join(format!("{}.cbz", encode_name(chapter)))
}

#[derive(Clone, Debug)]
pub struct DownloadedFile {
    pub manga: String,
    pub chapter: String,
    pub path: PathBuf,
}

/// Lists all downloaded chapter CBZ files, sorted by manga/chapter name.
pub fn scan(root: &Path) -> Vec<DownloadedFile> {
    try_scan(root).unwrap_or_else(|e| {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("Cannot scan {}: {e}", root.display());
        }
        Vec::new()
    })
}

pub fn try_scan(root: &Path) -> std::io::Result<Vec<DownloadedFile>> {
    let mut out = Vec::new();
    for manga_entry in fs::read_dir(root)? {
        let manga_entry = manga_entry?;
        if !manga_entry.file_type()?.is_dir() { continue; }
        let manga = decode_name(&manga_entry.file_name().to_string_lossy());
        for file_entry in fs::read_dir(manga_entry.path())? {
            let file_entry = file_entry?;
            if !file_entry.file_type()?.is_file() { continue; }
            let path = file_entry.path();
            if !path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("cbz"))
            {
                continue;
            }
            let chapter = path
                .file_stem()
                .map(|stem| decode_name(&stem.to_string_lossy()))
                .unwrap_or_default();
            if manga.is_empty() || chapter.is_empty() {
                continue;
            }
            out.push(DownloadedFile {
                manga: manga.clone(),
                chapter,
                path,
            });
        }
    }
    out.sort_by(|a, b| {
        a.manga
            .to_lowercase()
            .cmp(&b.manga.to_lowercase())
            .then_with(|| a.chapter.cmp(&b.chapter))
    });
    Ok(out)
}

fn guess_extension(bytes: &[u8]) -> &'static str {
    match image::guess_format(bytes) {
        Ok(image::ImageFormat::Png) => "png",
        Ok(image::ImageFormat::WebP) => "webp",
        Ok(image::ImageFormat::Gif) => "gif",
        _ => "jpg",
    }
}

fn new_archive(path: &Path) -> Result<(PathBuf, File), String> {
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err("Unsafe chapter directory".into());
        }
    }
    let tmp = path.with_extension("cbz.part");
    if tmp.symlink_metadata().is_ok_and(|m| m.is_file()) {
        fs::remove_file(&tmp).map_err(|e| e.to_string())?;
    }
    let file = File::create_new(&tmp).map_err(|e| crate::trf!("geçici dosya açılamadı: {e}", "could not open temporary file: {e}"))?;
    Ok((tmp, file))
}

/// Writes page images into a CBZ archive at `path` (atomically via a `.part` file).
pub fn write_cbz(path: &Path, pages: &[Vec<u8>]) -> Result<u64, String> {
    if pages.is_empty() {
        return Err(crate::i18n::t("indirilecek sayfa yok").to_string());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| crate::trf!("klasör oluşturulamadı: {e}", "could not create folder: {e}"))?;
    }
    let (tmp, file) = new_archive(path)?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .unix_permissions(0o644);
    for (index, bytes) in pages.iter().enumerate() {
        let name = format!("{:03}.{}", index + 1, guess_extension(bytes));
        zip.start_file(name, options)
            .map_err(|e| crate::trf!("CBZ girdisi yazılamadı: {e}", "could not write CBZ entry: {e}"))?;
        zip.write_all(bytes)
            .map_err(|e| crate::trf!("CBZ sayfası yazılamadı: {e}", "could not write CBZ page: {e}"))?;
    }
    let file = zip
        .finish()
        .map_err(|e| crate::trf!("CBZ tamamlanamadı: {e}", "could not finalize CBZ: {e}"))?;
    let _ = file.sync_all();
    drop(file);
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|e| crate::trf!("CBZ kaydedilemedi: {e}", "could not save CBZ: {e}"))?;
    Ok(fs::metadata(path).map(|m| m.len()).unwrap_or(0))
}

/// Removes a downloaded CBZ and its manga folder if it became empty.
fn fnv1a_hex(text: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// Root folder for per-chapter staging (downloaded pages waiting to become a CBZ). Kept between
/// attempts so an interrupted or cancelled download resumes from the pages already fetched.
pub fn staging_root() -> PathBuf {
    crate::app_paths::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("download_staging")
}

fn staging_dir_for(manga: &str, chapter: &str) -> PathBuf {
    staging_root()
        .join(fnv1a_hex(manga))
        .join(fnv1a_hex(chapter))
}

/// Prepares the staging folder for a chapter and invalidates old pages if the page list changed.
pub fn prepare_staging(manga: &str, chapter: &str, pages: &[String]) -> Result<PathBuf, String> {
    let dir = staging_dir_for(manga, chapter);
    prepare_staging_dir(&dir, manga, chapter, pages)?;
    Ok(dir)
}

fn prepare_staging_dir(
    dir: &Path,
    manga: &str,
    chapter: &str,
    pages: &[String],
) -> Result<(), String> {
    let wanted = serde_json::json!({
        "manga": manga,
        "chapter": chapter,
        "pages": pages,
    });
    let meta_path = dir.join("pages.json");
    if dir.exists() {
        let same = fs::read_to_string(&meta_path)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .is_some_and(|value| value == wanted);
        if !same {
            let _ = fs::remove_dir_all(dir);
        }
    }
    fs::create_dir_all(dir).map_err(|e| crate::trf!("indirme geçici klasörü oluşturulamadı: {e}", "could not create download staging folder: {e}"))?;
    if !meta_path.is_file() {
        fs::write(&meta_path, wanted.to_string())
            .map_err(|e| crate::trf!("indirme bilgisi yazılamadı: {e}", "could not write download info: {e}"))?;
    }
    Ok(())
}

pub fn staging_page_path(dir: &Path, index: usize) -> PathBuf {
    dir.join(format!("page-{:04}.bin", index + 1))
}

pub fn staged_page_valid(path: &Path) -> bool {
    fs::metadata(path)
        .map(|meta| meta.is_file() && meta.len() > 0)
        .unwrap_or(false)
}

pub fn staged_page_count(dir: &Path, total: usize) -> usize {
    (0..total)
        .filter(|&index| staged_page_valid(&staging_page_path(dir, index)))
        .count()
}

/// Saves one downloaded page atomically (`.tmp` + rename), so a crash never leaves a half page.
pub fn save_staged_page(dir: &Path, index: usize, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Err(crate::i18n::t("boş sayfa kaydedilemez").to_string());
    }
    let final_path = staging_page_path(dir, index);
    let tmp_path = dir.join(format!("page-{:04}.tmp", index + 1));
    fs::write(&tmp_path, bytes).map_err(|e| crate::trf!("sayfa geçici dosyası yazılamadı: {e}", "could not write page temporary file: {e}"))?;
    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&tmp_path, &final_path).map_err(|e| crate::trf!("sayfa kaydedilemedi: {e}", "could not save page: {e}"))
}

/// Zips the staged pages into the final CBZ (stored, no recompression; streamed from disk so the
/// pages do not have to stay in memory).
pub fn write_cbz_from_staging(path: &Path, dir: &Path, total: usize) -> Result<u64, String> {
    if total == 0 {
        return Err(crate::i18n::t("indirilecek sayfa yok").to_string());
    }
    for index in 0..total {
        let page = staging_page_path(dir, index);
        if !staged_page_valid(&page) {
            return Err(crate::trf!("sayfa {} indirilmemiş", "page {} not downloaded", index + 1));
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| crate::trf!("klasör oluşturulamadı: {e}", "could not create folder: {e}"))?;
    }
    let (tmp, file) = new_archive(path)?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .unix_permissions(0o644);
    for index in 0..total {
        let page = staging_page_path(dir, index);
        let mut page_file = File::open(&page).map_err(|e| crate::trf!("sayfa açılamadı: {e}", "could not open page: {e}"))?;
        let mut head = [0u8; 32];
        let read = page_file
            .read(&mut head)
            .map_err(|e| crate::trf!("sayfa okunamadı: {e}", "could not read page: {e}"))?;
        page_file
            .seek(SeekFrom::Start(0))
            .map_err(|e| crate::trf!("sayfa okunamadı: {e}", "could not read page: {e}"))?;
        let name = format!("{:03}.{}", index + 1, guess_extension(&head[..read]));
        zip.start_file(name, options)
            .map_err(|e| crate::trf!("CBZ girdisi yazılamadı: {e}", "could not write CBZ entry: {e}"))?;
        std::io::copy(&mut page_file, &mut zip)
            .map_err(|e| crate::trf!("CBZ sayfası yazılamadı: {e}", "could not write CBZ page: {e}"))?;
    }
    let file = zip
        .finish()
        .map_err(|e| crate::trf!("CBZ tamamlanamadı: {e}", "could not finalize CBZ: {e}"))?;
    let _ = file.sync_all();
    drop(file);
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|e| crate::trf!("CBZ kaydedilemedi: {e}", "could not save CBZ: {e}"))?;
    Ok(fs::metadata(path).map(|m| m.len()).unwrap_or(0))
}

pub fn clear_staging(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
    if let Some(parent) = dir.parent() {
        let _ = fs::remove_dir(parent);
    }
}

/// Only the active download root and private resume cache are eligible for removal. `files` are the
/// chapters known to belong to the series, which older versions may have saved under another name.
pub fn forget_series(root: &Path, name: &str, files: &[PathBuf]) -> std::io::Result<()> {
    forget_files(root, &staging_root(), name, files)
}

fn forget_files(root: &Path, resume: &Path, name: &str, files: &[PathBuf]) -> std::io::Result<()> {
    let staging = resume.join(fnv1a_hex(name));
    if staging.try_exists()? {
        for entry in fs::read_dir(&staging)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() { continue; }
            let manifest = entry.path().join("pages.json");
            if manifest.try_exists()? {
                let data: serde_json::Value = serde_json::from_slice(&fs::read(manifest)?)?;
                if data["manga"].as_str() != Some(name) {
                    return Err(std::io::Error::other("Staging record does not match this title"));
                }
                for page in data["pages"].as_array().into_iter().flatten().filter_map(|p| p.as_str()) {
                    let parts = crate::download_manager::parts_dir(page);
                    if parts.try_exists()? { fs::remove_dir_all(parts)?; }
                }
            }
        }
        fs::remove_dir_all(staging)?;
    }
    if root == downloads_root() && !root.try_exists()? { return Ok(()); }
    let mut dirs = vec![root.join(encode_name(name))];
    for file in try_scan(root)? {
        if file.manga != name && !files.contains(&file.path) { continue; }
        dirs.extend(file.path.parent().map(Path::to_path_buf));
        remove_download(&file.path).map_err(std::io::Error::other)?;
    }
    for dir in dirs {
        if !dir.try_exists()? || !dir.symlink_metadata()?.is_dir() { continue; }
        for entry in fs::read_dir(&dir)? {
            let entry=entry?;
            if entry.file_type()?.is_file() && entry.file_name().to_string_lossy().ends_with(".cbz.part") {
                fs::remove_file(entry.path())?;
            }
        }
        match fs::remove_dir(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty => (),
            other => other?,
        }
    }
    Ok(())
}

pub fn remove_download(path: &Path) -> Result<(), String> {
    if path.try_exists().map_err(|e| e.to_string())? {
        fs::remove_file(path).map_err(|e| crate::trf!("dosya silinemedi: {e}", "could not delete file: {e}"))?;
    }
    if let Some(parent) = path.parent() {
        let _ = fs::remove_dir(parent);
    }
    Ok(())
}

pub fn format_size(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else {
        format!("{} KB", (bytes.max(1) + 1023) / 1024)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_and_decode_roundtrip_windows_special_chars() {
        for name in [
            "Bölüm 1: Başlangıç",
            "Vol.1 Ch.1",
            "A/B\\C*D?E<F>G|H\"I%J",
            "  sondaki boşluk...  ",
            "日本語 第1話",
            "Wait...",
            "Wait",
            "...",
            "Con",
            "_Con",
            "nul.txt",
            "COM1",
            "Compass",
        ] {
            let encoded = encode_name(name);
            assert!(!encoded.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*']));
            assert!(!encoded.ends_with(['.', ' ']) && !is_reserved(&encoded), "{encoded}");
            assert_eq!(decode_name(&encoded), name);
        }
    }

    #[test]
    fn write_scan_and_remove_cbz() {
        let root = std::env::temp_dir().join(format!("mikeyomi-dl-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let png = {
            let img = image::RgbaImage::from_pixel(2, 3, image::Rgba([10, 20, 30, 255]));
            let mut bytes = Vec::new();
            image::DynamicImage::ImageRgba8(img)
                .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
                .unwrap();
            bytes
        };
        let path = chapter_path(&root, "Test: Manga", "Bölüm 1: Giriş");
        let size = write_cbz(&path, &[png.clone(), png]).unwrap();
        assert!(size > 100);
        let found = scan(&root);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].manga, "Test: Manga");
        assert_eq!(found[0].chapter, "Bölüm 1: Giriş");
        assert_eq!(found[0].path, path);
        remove_download(&path).unwrap();
        assert!(scan(&root).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn forgetting_a_series_removes_its_archives_and_staging_only() {
        let temp = std::env::temp_dir().join(format!("mikeyomi-forget-{}", std::process::id()));
        let root = temp.join("chapters");
        let resume = temp.join("resume");
        let title = "An / example";
        let book = chapter_path(&root, title, "Ch. 1");
        let partial = book.with_extension("cbz.part");
        let notes = book.with_extension("txt");
        let other = chapter_path(&root, "Other", "Ch. 1");
        let staging = resume.join(fnv1a_hex(title)).join(fnv1a_hex("Ch. 2"));
        fs::create_dir_all(book.parent().unwrap()).unwrap();
        fs::create_dir_all(other.parent().unwrap()).unwrap();
        for path in [&book, &partial, &notes, &other] { fs::write(path, b"test").unwrap(); }
        prepare_staging_dir(&staging, title, "Ch. 2", &[]).unwrap();
        forget_files(&root, &resume, title, &[]).unwrap();
        assert!(!book.exists() && !partial.exists() && !staging.exists());
        assert!(notes.is_file() && other.is_file());
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn downloads_saved_under_old_names_are_found_and_forgotten() {
        let temp = std::env::temp_dir().join(format!("mihon-old-names-{}", std::process::id()));
        let root = temp.join("chapters");
        fs::create_dir_all(root.join("To be")).unwrap();
        fs::create_dir_all(root.join("Other")).unwrap();
        for name in ["To be/Wait.cbz", "To be/_Con.cbz", "To be/End.cbz", "To be/x.cbz.part", "Other/Wait.cbz"] {
            fs::write(root.join(name), b"test").unwrap();
        }
        let mut files: HashMap<_, _> = scan(&root)
            .into_iter()
            .map(|item| ((item.manga, item.chapter), item.path))
            .collect();
        let chapters = vec!["Con", "End", "End.", "Wait..."];
        adopt_old_names(&mut files, &["Other", "To be..."], &[("To be...", chapters)]);
        let path = |title: &str, chapter: &str| files.get(&(title.to_string(), chapter.to_string()));
        assert_eq!(path("To be...", "Wait..."), Some(&root.join("To be/Wait.cbz")));
        assert_eq!(path("To be...", "Con"), Some(&root.join("To be/_Con.cbz")));
        // Either of the two chapters may have written this file, so only the exact name finds it.
        assert_eq!(path("To be...", "End"), Some(&root.join("To be/End.cbz")));
        assert_eq!(path("To be...", "End."), None);
        assert_eq!(path("Other", "Wait"), Some(&root.join("Other/Wait.cbz")));

        // Two titles that share a folder name are not told apart.
        let mut shared = HashMap::from([(("To be".to_string(), "End".to_string()), PathBuf::new())]);
        adopt_old_names(&mut shared, &["To be...", "To be"], &[]);
        assert!(shared.contains_key(&("To be".to_string(), "End".to_string())));

        let known: Vec<_> = files
            .iter()
            .filter(|((title, _), _)| title == "To be...")
            .map(|(_, path)| path.clone())
            .collect();
        forget_files(&root, &temp.join("resume"), "To be...", &known).unwrap();
        assert!(!root.join("To be").exists());
        assert!(root.join("Other/Wait.cbz").exists());
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn staging_resumes_saved_pages_and_builds_cbz() {
        let root = std::env::temp_dir().join(format!("mikeyomi-stage-test-{}", std::process::id()));
        let staging = root.join("stage");
        let out_dir = root.join("out");
        let _ = fs::remove_dir_all(&root);
        let pages = vec!["https://example.test/1.jpg".to_string(), "https://example.test/2.png".to_string()];
        prepare_staging_dir(&staging, "Manga", "Bölüm 1", &pages).unwrap();
        assert_eq!(staged_page_count(&staging, 2), 0);
        let png = {
            let img = image::RgbaImage::from_pixel(2, 3, image::Rgba([1, 2, 3, 255]));
            let mut bytes = Vec::new();
            image::DynamicImage::ImageRgba8(img)
                .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
                .unwrap();
            bytes
        };
        save_staged_page(&staging, 1, &png).unwrap();
        save_staged_page(&staging, 0, &png).unwrap();
        assert_eq!(staged_page_count(&staging, 2), 2);
        // Re-opening with the same page list keeps completed pages for resume.
        prepare_staging_dir(&staging, "Manga", "Bölüm 1", &pages).unwrap();
        assert_eq!(staged_page_count(&staging, 2), 2);
        let cbz = chapter_path(&out_dir, "Manga", "Bölüm 1");
        let size = write_cbz_from_staging(&cbz, &staging, 2).unwrap();
        assert!(size > 100);
        let archive = zip::ZipArchive::new(File::open(&cbz).unwrap()).unwrap();
        assert_eq!(archive.len(), 2);
        // A changed page list invalidates the staged pages.
        let changed = vec!["https://example.test/other.jpg".to_string()];
        prepare_staging_dir(&staging, "Manga", "Bölüm 1", &changed).unwrap();
        assert_eq!(staged_page_count(&staging, 2), 0);
        clear_staging(&staging);
        assert!(!staging.exists());
        let _ = fs::remove_dir_all(&root);
    }
}
