//! Keep the visible record until disk cleanup succeeds, so a failed deletion can be retried.
use super::*;
use std::io;

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

impl HistoryDelete {
    fn matches_title(&self, title: &str) -> bool {
        match self {
            Self::One(name, _) | Self::Series(name, ..) => name == title,
            Self::All => true,
        }
    }

    fn remaining(&self, progress: &Progress) -> Progress {
        let entries = progress
            .entries
            .iter()
            .filter(|((m, c), _)| {
                !self.matches_title(m) || matches!(self, Self::One(_,chapter) if chapter!=c)
            })
            .map(|(key, value)| (key.clone(), *value))
            .collect();
        Progress {
            entries,
            path: progress.path.clone(),
        }
    }
}

fn persist_history(progress: &Progress, meta: &HashMap<String, HistoryManga>) -> io::Result<()> {
    let path = progress
        .path
        .as_ref()
        .ok_or_else(|| io::Error::other("History storage is unavailable"))?;
    storage::replace(
        &path.with_file_name("history_meta.tsv"),
        &history_meta_text(meta),
    )?;
    storage::replace(path, &progress.to_text())
}

impl ReaderApp {
    /// Browsing a detail page alone must not create a permanent History entry.
    pub(super) fn remember_source(&mut self, index: usize) -> io::Result<()> {
        let m = &self.mangas[index];
        let (Some(source), Some(url)) = (&m.online_source, &m.online_url) else {
            return Ok(());
        };
        if self
            .history_meta
            .get(&m.name)
            .is_some_and(|e| e.source_id == *source && e.online_url == *url)
        {
            return Ok(());
        }
        let mut next = self.history_meta.clone();
        next.insert(
            m.name.clone(),
            HistoryManga {
                source_id: source.clone(),
                online_url: url.clone(),
                author: m.author.clone(),
                thumbnail: m.thumbnail.clone(),
                description: m.description.clone(),
                source_label: m.source_label.clone(),
            },
        );
        let path = history_meta_path().ok_or_else(|| io::Error::other("History storage is unavailable"))?;
        storage::replace(&path, history_meta_text(&next))?;
        self.history_meta = next;
        Ok(())
    }

    pub(super) fn erase_history(&mut self, choice: &HistoryDelete) -> Result<(), String> {
        self.erase_records(choice)
            .map_err(|e| format!("Deletion incomplete. Check storage and retry. {e}"))
    }

    fn erase_records(&mut self, choice: &HistoryDelete) -> io::Result<()> {
        let next = choice.remaining(&self.progress);
        let mut meta = self.history_meta.clone();
        let retained: HashSet<_> = next.entries.keys().map(|(m, _)| m.as_str()).collect();
        meta.retain(|name, _| !choice.matches_title(name) || retained.contains(name.as_str()));
        let mut covers = HashSet::new();
        for (name, entry) in &self.history_meta {
            if !meta.contains_key(name) && !entry.thumbnail.is_empty() {
                covers.insert(entry.thumbnail.clone());
            }
        }
        if let HistoryDelete::Series(name, _, true) = choice {
            if self.folder.unavailable || self.changing_folder() {
                return Err(io::Error::other("Reconnect your downloads folder first."));
            }
            if !self.download_active.is_empty() || !self.download_queue.is_empty() {
                return Err(io::Error::other("Finish or cancel active downloads first."));
            }
            #[cfg(translation)]
            if self.translation_busy() {
                return Err(io::Error::other("Finish or cancel active translations first."));
            }
            if let Some(m) = self.online_library.get(name) {
                covers.insert(m.thumbnail.clone());
            }
            for m in &self.mangas {
                if m.name == *name {
                    covers.insert(m.thumbnail.clone());
                }
            }
        }
        let mut keys = HashSet::new();
        for url in covers.into_iter().filter(|u| !u.is_empty()) {
            keys.insert(format!("url:{}", apk_bridge::normalize_cover_url(&url)));
            keys.insert(format!("url:{url}"));
        }
        if !keys.is_disjoint(&self.cover_pending) {
            return Err(io::Error::other(
                "Cover still loading. Try again in a moment.",
            ));
        }
        for key in keys {
            if let Some(path) = thumbnail_cache_path(&key) {
                remove_if_present(&path)?;
            }
            self.cover_textures.remove(&key);
            self.cover_failed.remove(&key);
        }
        if let HistoryDelete::Series(name, _, true) = choice {
            let paths: Vec<PathBuf> = self
                .downloaded
                .iter()
                .filter(|((m, _), _)| m == name)
                .map(|(_, path)| path.clone())
                .collect();
            downloads::forget_series(&self.download_root, name, &paths)?;
            #[cfg(translation)]
            {
                for path in &paths {
                    self.forget_chapter_translations(path);
                }
                let _ = crate::translation::remove_series_cache(&self.download_root, name);
            }
            self.downloaded.retain(|(m, _), _| m != name);
            self.download_errors.retain(|(m, _), _| m != name);
            if self.online_library.contains_key(name) {
                let mut library = self.online_library.clone();
                library.remove(name);
                let path = online_library_path()
                    .ok_or_else(|| io::Error::other("Library storage unavailable"))?;
                storage::replace(&path, &online_library_text(&library))?;
                self.online_library = library;
            }
            self.online_search_gen += 1;
            self.global_gen += 1;
            self.online_searching = false;
            self.global_searching = false;
            self.global_active = false;
            self.online_results.clear();
            self.global_results.clear();
            self.global_query.clear();
            self.global_query_used.clear();
            self.online_query.clear();
            self.filter.clear();
            self.feeds = feeds::Feeds::default();
            self.updates_errors.clear();
            self.online_cover_resolved.clear();
            for m in &mut self.mangas {
                if m.name == *name && m.path.as_os_str().is_empty() {
                    m.chapters = None;
                }
            }
        }
        persist_history(&next, &meta)?;
        self.desktop.reset_continue();
        self.pending_history_open = None;
        self.progress = next;
        self.history_meta = meta;
        self.desktop.reset_history();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deletes_persist_and_failed_writes_leave_records_available_to_retry() {
        let dir = std::env::temp_dir().join(format!("mihon-history-{}", std::process::id()));
        let file = dir.join("progress.tsv");
        let mut log = Progress::from_path(Some(file.clone()));
        log.set("A", "one", 3, 12);
        log.set("A", "two", 6, 7);
        log.set("B", "one", 1, 4);
        let one = HistoryDelete::One("A".into(), "one".into()).remaining(&log);
        let mut meta = HashMap::new();
        meta.insert(
            "A".into(),
            HistoryManga {
                source_id: "source".into(),
                online_url: "example".into(),
                author: String::new(),
                thumbnail: String::new(),
                description: String::new(),
                source_label: String::new(),
            },
        );
        persist_history(&one, &meta).unwrap();
        let on_disk = Progress::from_path(Some(file.clone()));
        assert!(on_disk.get("A", "one").is_none());
        assert_eq!(on_disk.get("A", "two").unwrap().page, 6);
        assert!(on_disk.get("B", "one").is_some());
        let all = HistoryDelete::Series("A".into(), "two".into(), true).remaining(&on_disk);
        let m = dir.join("history_meta.tsv");
        fs::remove_file(&m).unwrap();
        fs::create_dir(&m).unwrap();
        assert!(persist_history(&all, &HashMap::new()).is_err());
        assert_eq!(Progress::from_path(Some(file.clone())).entries.len(), 2);
        fs::remove_dir(&m).unwrap();
        persist_history(&all, &HashMap::new()).unwrap();
        assert!(fs::read_to_string(&m).unwrap().is_empty());
        assert_eq!(Progress::from_path(Some(file.clone())).entries.len(), 1);
        persist_history(&HistoryDelete::All.remaining(&all), &HashMap::new()).unwrap();
        assert!(fs::read_to_string(file).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}
