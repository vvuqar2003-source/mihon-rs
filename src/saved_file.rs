//! Loading and replacing the small text files that hold user data (progress, library, settings,
//! extension lists) without losing them to a torn write or a failed read.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// Files whose contents could not be loaded (or kept aside), so saving would destroy them.
static PROTECTED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Parses every non-empty line; `parse` returns `None` for a line it cannot read. The original of a
/// damaged file is kept beside it, because the next save drops whatever was unreadable.
pub fn read_lines<T>(path: &Path, parse: impl FnMut(&str) -> Option<T>) -> Vec<T> {
    let (items, result) = match fs::read(path) {
        Ok(bytes) => {
            let (items, damaged) = parse_lines(&bytes, parse);
            (items, if damaged { keep_original(path, &bytes) } else { Ok(()) })
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (Vec::new(), Ok(())),
        Err(e) => (Vec::new(), Err(e)),
    };
    let mut protected = PROTECTED.lock().unwrap_or_else(PoisonError::into_inner);
    match result {
        Ok(()) => {
            protected.remove(path);
        }
        Err(error) => {
            eprintln!("Cannot load {}, it will not be overwritten: {error}", path.display());
            protected.insert(path.to_path_buf());
        }
    }
    items
}

fn parse_lines<T>(bytes: &[u8], mut parse: impl FnMut(&str) -> Option<T>) -> (Vec<T>, bool) {
    let text = String::from_utf8_lossy(bytes);
    // A write cut short by a power loss can leave blocks of zeros behind.
    let mut damaged = std::str::from_utf8(bytes).is_err() || text.contains('\0');
    let mut items = Vec::new();
    for line in text.lines().map(|line| line.trim_matches('\0')) {
        if line.trim().is_empty() {
            continue;
        }
        match parse(line) {
            Some(item) => items.push(item),
            None => damaged = true,
        }
    }
    (items, damaged)
}

/// Copies a damaged file to `<name>.damaged` (`.damaged2`, ... when an earlier one is there).
fn keep_original(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut copy = 1;
    loop {
        let mut name = path.as_os_str().to_owned();
        name.push(".damaged");
        if copy > 1 {
            name.push(copy.to_string());
        }
        match fs::read(&name) {
            Ok(kept) if kept == bytes => return Ok(()),
            Ok(_) => copy += 1,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return replace(Path::new(&name), bytes)
            }
            Err(e) => return Err(e),
        }
    }
}

/// Replaces `path` in one step and waits until the contents are on disk.
pub fn replace(path: &Path, contents: impl AsRef<[u8]>) -> io::Result<()> {
    write(path, contents.as_ref(), true)
}

/// [`replace`] without waiting for the disk, for saves that happen often.
pub fn replace_unsynced(path: &Path, contents: impl AsRef<[u8]>) -> io::Result<()> {
    write(path, contents.as_ref(), false)
}

fn write(path: &Path, contents: &[u8], sync: bool) -> io::Result<()> {
    if PROTECTED.lock().unwrap_or_else(PoisonError::into_inner).contains(path) {
        return Err(io::Error::other(crate::trf!(
            "{} okunamadığı için üzerine yazılmadı",
            "{} could not be read, so it was not overwritten",
            path.display()
        )));
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing profile directory"))?;
    fs::create_dir_all(parent)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let temp = path.with_extension(format!("tmp-{}-{now}", std::process::id()));
    let mut f = fs::File::create_new(&temp)?;
    let result = (|| {
        f.write_all(contents)?;
        if sync {
            f.sync_all()?;
        }
        drop(f);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_originals_are_kept_once_each() {
        let dir = std::env::temp_dir().join(format!("mihon-damaged-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("list.tsv");
        let load = || read_lines(&file, |line| line.strip_prefix("ok ").map(str::to_owned));
        fs::write(&file, b"ok one\n\0\0\0").unwrap();
        assert_eq!(load(), ["one"]);
        assert_eq!(load(), ["one"]);
        assert_eq!(fs::read(dir.join("list.tsv.damaged")).unwrap(), b"ok one\n\0\0\0");
        assert!(!dir.join("list.tsv.damaged2").exists());
        fs::write(&file, b"ok two\ntorn").unwrap();
        assert_eq!(load(), ["two"]);
        assert_eq!(fs::read(dir.join("list.tsv.damaged")).unwrap(), b"ok one\n\0\0\0");
        assert_eq!(fs::read(dir.join("list.tsv.damaged2")).unwrap(), b"ok two\ntorn");
        fs::remove_dir_all(dir).unwrap();
    }
}
