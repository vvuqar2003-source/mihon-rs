//! Only completed chapters migrate. Resume data lives in the profile, independent of the destination.
use super::*;
use std::io;

pub fn validate(root: &Path) -> io::Result<()> {
    if !root.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("Select an existing directory"));
    }
    let probe = root.join(format!(".mikeyomi-check-{}", std::process::id()));
    drop(File::create_new(&probe)?);
    fs::remove_file(probe)
}

fn identical(a: &Path, b: &Path) -> io::Result<bool> {
    if !b.symlink_metadata()?.is_file() || a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let mut a = File::open(a)?;
    let mut b = File::open(b)?;
    let mut x = [0; 32768];
    let mut y = [0; 32768];
    loop {
        let len = a.read(&mut x)?;
        if len == 0 {
            return Ok(true);
        }
        b.read_exact(&mut y[..len])?;
        if x[..len] != y[..len] {
            return Ok(false);
        }
    }
}

/// Keep originals until every archive is verified and the caller has durably saved the choice.
/// An interrupted move can be retried. Never overwrite an existing, different chapter.
pub fn change(old: &Path, new: &Path, commit: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    validate(new)?;
    let _ = try_scan(new)?;
    // A bind mount or a different spelling may still refer to the same directory.
    let probe = old.join(format!(".mikeyomi-source-{}", std::process::id()));
    drop(File::create_new(&probe)?);
    let same = new.join(probe.file_name().unwrap()).try_exists();
    fs::remove_file(probe)?;
    if same? {
        return Err(io::Error::other("That folder is already in use."));
    }
    let files = try_scan(old).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("Cannot read the current downloads folder. Reconnect the drive and retry. {e}"),
        )
    })?;
    let mut copies = Vec::new();
    for item in files {
        let src = item.path;
        let dir = new.join(src.parent().unwrap().file_name().unwrap());
        match fs::create_dir(&dir) {
            Ok(()) => (),
            Err(e)
                if e.kind() == io::ErrorKind::AlreadyExists && dir.symlink_metadata()?.is_dir() =>
            {
                ()
            }
            Err(e) => return Err(e),
        }
        let dst = dir.join(src.file_name().unwrap());
        if dst.try_exists()? && !identical(&src, &dst)? {
            return Err(io::Error::other(format!(
                "Conflicting chapter in destination: {} / {}",
                item.manga, item.chapter
            )));
        }
        copies.push((src, dst));
    }
    for (src, dst) in &copies {
        if !dst.try_exists()? {
            let mut source = File::open(src)?;
            let mut out = File::create_new(dst)?;
            if let Err(e) = io::copy(&mut source, &mut out).and_then(|_| out.sync_all()) {
                drop(out);
                let _ = fs::remove_file(dst);
                return Err(e);
            }
        }
        if !identical(src, dst)? {
            return Err(io::Error::other(
                "Could not verify a copied chapter. Originals retained.",
            ));
        }
    }
    commit()?;
    for (src, dst) in copies {
        if !identical(&src, &dst)? {
            return Err(io::Error::other(
                "A chapter changed during the move. Original retained.",
            ));
        }
        remove_download(&src).map_err(io::Error::other)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn move_preserves_conflicts_and_originals_until_commit_then_merges() {
        let dir = std::env::temp_dir().join(format!("mikeyomi-change-{}", std::process::id()));
        let old = dir.join("one");
        let new = dir.join("two");
        let a = chapter_path(&old, "A / B", "ch:1");
        let b = chapter_path(&new, "A / B", "ch:1");
        let existing = chapter_path(&new, "Other", "Ch.3");
        fs::create_dir_all(a.parent().unwrap()).unwrap();
        fs::create_dir_all(b.parent().unwrap()).unwrap();
        fs::create_dir_all(existing.parent().unwrap()).unwrap();
        fs::write(&a, b"original").unwrap();
        assert!(change(&old, &old, || panic!("same directory")).is_err());
        assert!(a.is_file());
        fs::write(&b, b"conflict").unwrap();
        fs::write(&existing, b"other").unwrap();
        fs::write(old.join("notes.txt"), b"keep").unwrap();
        assert!(change(&old, &new, || panic!()).is_err());
        assert_eq!(fs::read(&b).unwrap(), b"conflict");
        fs::remove_file(&b).unwrap();
        // Even on a failed commit the verified copy is present, and we can retry.
        assert!(!b.exists());
        assert!(change(&old, &new, || Err(io::Error::other("cannot save"))).is_err());
        assert_eq!(fs::read(&a).unwrap(), b"original");
        assert_eq!(fs::read(&b).unwrap(), b"original");
        change(&old, &new, || Ok(())).unwrap();
        assert!(!a.exists());
        assert_eq!(fs::read(&b).unwrap(), b"original");
        assert_eq!(fs::read(&existing).unwrap(), b"other");
        assert!(old.join("notes.txt").exists());
        assert_eq!(scan(&new).len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn missing_source_blocks_a_switch_but_an_empty_folder_can_move() {
        let dir = std::env::temp_dir().join(format!("mikeyomi-empty-{}", std::process::id()));
        let old = dir.join("old");
        let new = dir.join("new");
        fs::create_dir_all(&new).unwrap();
        let error = change(&old, &new, || panic!("must not commit")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        fs::create_dir(&old).unwrap();
        let grant = dir.join("location");
        change(&old, &new, || fs::write(&grant, "new")).unwrap();
        assert_eq!(fs::read_to_string(grant).unwrap(), "new");
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn linked_folders_never_import_or_receive_chapters() {
        let dir = std::env::temp_dir().join(format!("mikeyomi-link-{}", std::process::id()));
        let old = dir.join("old");
        let new = dir.join("new");
        fs::create_dir_all(old.join("Title")).unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(old.join("Title/a.cbz"), b"book").unwrap();
        std::os::unix::fs::symlink(old.join("Title"), new.join("Title")).unwrap();
        assert!(scan(&new).is_empty());
        assert!(change(&old, &new, || panic!()).is_err());
        assert!(old.join("Title/a.cbz").exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
