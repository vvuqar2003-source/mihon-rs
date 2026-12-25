//! Portable JSON backup/restore of library state, settings, history, repositories and tracking.
//! Downloaded CBZ files and translation caches are intentionally not part of the backup.

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const FORMAT: &str = "mikeyomi.backup.v1";

/// Persisted state files included in a backup. Downloads, extensions and translation caches
/// stay on the device because they can be large and are not portable between machines.
pub const BACKUP_FILES: [&str; 9] = [
    "settings.tsv",
    "library.tsv",
    "library_hidden.tsv",
    "progress.tsv",
    "history_meta.tsv",
    "remote_chapters.tsv",
    "local_paths.tsv",
    "repos.tsv",
    "tracking.json",
];

pub fn encode(files: &BTreeMap<String, String>) -> Result<String, String> {
    let payload = json!({
        "format": FORMAT,
        "app_version": env!("CARGO_PKG_VERSION"),
        "created_at": chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        "files": files,
    });
    serde_json::to_string_pretty(&payload)
        .map_err(|error| crate::trf!("Yedek kodlanamadı: {error}", "Could not encode backup: {error}"))
}

pub fn decode(text: &str) -> Result<BTreeMap<String, String>, String> {
    let value: Value = serde_json::from_str(text)
        .map_err(|error| crate::trf!("Yedek dosyası okunamadı: {error}", "Could not read backup file: {error}"))?;
    let format = value.get("format").and_then(Value::as_str).unwrap_or_default();
    if format != FORMAT {
        return Err(crate::trf!(
            "Bu dosya geçerli bir Mikeyomi yedeği değil.",
            "This file is not a valid Mikeyomi backup."
        )
        .to_string());
    }
    let files = value
        .get("files")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            crate::trf!(
                "Yedek içeriği eksik veya bozuk.",
                "Backup contents are missing or corrupted."
            )
            .to_string()
        })?;
    let mut out = BTreeMap::new();
    for (name, content) in files {
        if let Some(text) = content.as_str() {
            out.insert(name.clone(), text.to_string());
        }
    }
    if out.is_empty() {
        return Err(crate::trf!("Yedek boş.", "Backup is empty.").to_string());
    }
    Ok(out)
}

/// Reads the known persisted files from `data_dir`. Missing files are simply omitted.
pub fn collect(data_dir: &Path) -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    for name in BACKUP_FILES {
        let path = data_dir.join(name);
        match fs::read_to_string(&path) {
            Ok(text) => {
                files.insert(name.to_string(), text);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => eprintln!("Backup: cannot read {}: {error}", path.display()),
        }
    }
    // A fresh profile may not have written settings.tsv yet; an empty file represents defaults
    // and guarantees that even a first-run backup is valid and restorable.
    files
        .entry("settings.tsv".to_string())
        .or_default();
    files
}

fn unique_suffix() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos())
}

/// Atomically replaces `path` with raw bytes (used for backups and `.tachibk` exports).
pub fn write_bytes_atomic(path: &Path, contents: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("missing parent folder: {}", path.display()))?;
    fs::create_dir_all(parent).map_err(|error| {
        crate::trf!(
            "Klasör oluşturulamadı ({}): {error}",
            "Could not create folder ({}): {error}",
            parent.display()
        )
        .to_string()
    })?;
    let file_name = path
        .file_name()
        .map_or_else(|| "backup".into(), |name| name.to_string_lossy().into_owned());
    let temp = parent.join(format!(
        ".{file_name}.tmp-{}-{}",
        std::process::id(),
        unique_suffix()
    ));
    fs::write(&temp, contents).map_err(|error| {
        format!(
            "{}: {error}",
            crate::trf!("Dosya yazılamadı", "Could not write file")
        )
    })?;
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(format!(
            "{} ({}): {error}",
            crate::trf!("Dosya kaydedilemedi", "Could not save file"),
            path.display()
        ));
    }
    Ok(())
}

fn atomic_write(path: &Path, contents: &str) -> Result<(), String> {
    write_bytes_atomic(path, contents.as_bytes())
}

/// Writes all known persisted files into a timestamped JSON backup inside `dest_dir`.
pub fn create_backup(data_dir: &Path, dest_dir: &Path) -> Result<PathBuf, String> {
    if dest_dir.to_string_lossy().trim().is_empty() {
        return Err(crate::trf!("Yedek klasörü seçin.", "Choose a backup folder.").to_string());
    }
    let files = collect(data_dir);
    if files.is_empty() {
        return Err(crate::trf!(
            "Yedeklenecek veri bulunamadı.",
            "No data to back up was found."
        )
        .to_string());
    }
    let encoded = encode(&files)?;
    fs::create_dir_all(dest_dir).map_err(|error| {
        crate::trf!(
            "Yedek klasörü oluşturulamadı: {error}",
            "Could not create backup folder: {error}"
        )
        .to_string()
    })?;
    let mut dest = dest_dir.join(timestamp_filename());
    let mut counter = 1u32;
    while dest.exists() {
        dest = dest_dir.join(format!(
            "mikeyomi-backup-{}-{counter}.json",
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        ));
        counter += 1;
    }
    atomic_write(&dest, &encoded).map_err(|error| {
        crate::trf!("Yedek kaydedilemedi: {error}", "Could not save backup: {error}").to_string()
    })?;
    Ok(dest)
}

/// Restores the known state files from `backup_path` into `data_dir`.
///
/// The backup is decoded and validated completely before any existing file is overwritten.
pub fn restore_backup(data_dir: &Path, backup_path: &Path) -> Result<usize, String> {
    let text = fs::read_to_string(backup_path).map_err(|error| {
        crate::trf!(
            "Yedek dosyası okunamadı: {error}",
            "Could not read backup file: {error}"
        )
        .to_string()
    })?;
    let files = decode(&text)?;
    let mut restored = 0usize;
    for (name, contents) in &files {
        if !BACKUP_FILES.contains(&name.as_str()) {
            continue;
        }
        atomic_write(&data_dir.join(name), contents).map_err(|error| {
            crate::trf!(
                "Yedek geri yüklenemedi ({name}): {error}",
                "Could not restore backup ({name}): {error}"
            )
            .to_string()
        })?;
        restored += 1;
    }
    if restored == 0 {
        return Err(crate::trf!(
            "Yedekte geri yüklenecek bilinen bir dosya yok.",
            "The backup contains no known files to restore."
        )
        .to_string());
    }
    // A backup represents a complete snapshot: persisted files that did not exist when the
    // backup was created must not survive a restore as stale data.
    for name in BACKUP_FILES {
        if files.contains_key(name) {
            continue;
        }
        let path = data_dir.join(name);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(crate::trf!(
                    "Eski durum dosyası kaldırılamadı ({name}): {error}",
                    "Could not remove stale state file ({name}): {error}"
                )
                .to_string())
            }
        }
    }
    Ok(restored)
}

pub fn timestamp_filename() -> String {
    format!(
        "mikeyomi-backup-{}.json",
        chrono::Local::now().format("%Y%m%d-%H%M%S")
    )
}

fn is_backup_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (name.starts_with("mikeyomi-backup-") && lower.ends_with(".json"))
        || lower.ends_with(".tachibk")
}

/// Newest backup JSON in `dir`, if any.
pub fn latest_backup(dir: &Path) -> Option<PathBuf> {
    list_backups(dir, 1).into_iter().next()
}

/// Lists backup JSON files in `dir`, newest first.
pub fn list_backups(dir: &Path, limit: usize) -> Vec<PathBuf> {
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if !is_backup_file(&name) {
                        return None;
                    }
                    let modified = entry.metadata().ok()?.modified().ok()?;
                    Some((modified, entry.path()))
                })
                .collect()
        })
        .unwrap_or_default();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().take(limit).map(|(_, path)| path).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_roundtrip_and_rejects_foreign_files() {
        let mut files = BTreeMap::new();
        files.insert("settings.tsv".into(), "language=en\n".into());
        files.insert("progress.tsv".into(), "Manga\tCh 1\t2\t10\t1\n".into());
        let text = encode(&files).unwrap();
        assert!(text.contains(FORMAT));
        assert_eq!(decode(&text).unwrap(), files);
        assert!(decode("{\"format\":\"other\",\"files\":{}}").is_err());
        assert!(decode("not json").is_err());
        assert!(decode("{\"format\":\"mikeyomi.backup.v1\",\"files\":{}}").is_err());
        assert!(timestamp_filename().starts_with("mikeyomi-backup-"));
    }

    #[test]
    fn create_and_restore_backup_roundtrip_in_temp_dirs() {
        let root = std::env::temp_dir().join(format!(
            "mikeyomi-backup-test-{}-{}",
            std::process::id(),
            unique_suffix()
        ));
        let data = root.join("data");
        let backups = root.join("backups");
        fs::create_dir_all(&data).unwrap();
        let empty_collect = collect(&data);
        assert!(empty_collect.contains_key("settings.tsv"));
        let fresh = create_backup(&data, &backups).unwrap();
        assert!(fresh.exists());
        fs::remove_file(&fresh).unwrap();
        fs::write(data.join("settings.tsv"), "language=tr\n").unwrap();
        fs::write(data.join("progress.tsv"), "Manga\tCh 1\t3\t10\t42\n").unwrap();
        fs::write(data.join("tracking.json"), "{}").unwrap();
        let backup = create_backup(&data, &backups).unwrap();
        assert!(backup.exists());
        assert_eq!(latest_backup(&backups).as_deref(), Some(backup.as_path()));
        assert_eq!(list_backups(&backups, 5).len(), 1);

        fs::write(data.join("settings.tsv"), "language=en\n").unwrap();
        fs::write(data.join("progress.tsv"), "").unwrap();
        fs::remove_file(data.join("tracking.json")).unwrap();
        fs::write(data.join("repos.tsv"), "stale-repo\n").unwrap();
        let restored = restore_backup(&data, &backup).unwrap();
        assert_eq!(restored, 3);
        assert_eq!(fs::read_to_string(data.join("settings.tsv")).unwrap(), "language=tr\n");
        assert_eq!(
            fs::read_to_string(data.join("progress.tsv")).unwrap(),
            "Manga\tCh 1\t3\t10\t42\n"
        );
        assert_eq!(fs::read_to_string(data.join("tracking.json")).unwrap(), "{}");
        // Known files absent from the snapshot are removed instead of surviving as stale data.
        assert!(!data.join("repos.tsv").exists());

        // Unknown file names in a backup must never be written outside the known set.
        let hostile = root.join("hostile.json");
        fs::write(
            &hostile,
            "{\"format\":\"mikeyomi.backup.v1\",\"files\":{\"../escape.tsv\":\"x\"}}",
        )
        .unwrap();
        assert!(restore_backup(&data, &hostile).is_err());
        assert!(!root.join("escape.tsv").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
