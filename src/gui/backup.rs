//! Portable library snapshots. Read only named records, never extract archive paths.
use super::*;
use desktop::tr;
use std::io::{self, Read, Write};
use ui_theme::m3_button;
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

const LIMIT: u64 = 64 * 1024 * 1024;
const FORMAT: &str = "mihon-rs-library-1";

#[derive(Default)]
pub(super) struct Backup {
    worker: Option<Receiver<Result<Outcome, String>>>,
    preview: Option<Snapshot>,
    preferences: bool,
    paths: bool,
    notice: Option<Result<String, String>>,
    conflicts: Vec<String>,
}

enum Outcome {
    Saved(PathBuf),
    Opened(Box<Snapshot>),
}

struct Snapshot {
    library: HashMap<String, LibraryManga>,
    history: HashMap<String, HistoryManga>,
    progress: Progress,
    settings: AppSettings,
    paths: Vec<PathBuf>,
    hidden: HashSet<String>,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn records<K: std::hash::Hash + Eq, V>(
    text: &str,
    parse: impl Fn(&str) -> Option<(K, V)>,
) -> io::Result<HashMap<K, V>> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let (key, value) = parse(line).ok_or_else(|| invalid("Invalid backup record"))?;
        if map.insert(key, value).is_some() {
            return Err(invalid("Duplicate record in backup"));
        }
    }
    Ok(map)
}

impl Snapshot {
    fn capture(app: &ReaderApp) -> Self {
        Self {
            library: app.online_library.clone(),
            history: app.history_meta.clone(),
            progress: Progress {
                entries: app.progress.entries.clone(),
                path: None,
            },
            settings: app.settings.clone(),
            paths: app.local_paths.clone(),
            hidden: app.hidden_local.clone(),
        }
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        if self
            .paths
            .iter()
            .any(|p| p.to_string_lossy().contains(['\0', '\r', '\n', '\t']))
        {
            return Err(invalid(
                "A local path contains a tab or line break. Rename it before backing up.",
            ));
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(path)?;
        let result = (|| {
            let mut zip = ZipWriter::new(file);
            let mut remaining = LIMIT;
            for (name, text) in [
                ("format", FORMAT.to_owned()),
                ("library.tsv", online_library_text(&self.library)),
                ("history_meta.tsv", history_meta_text(&self.history)),
                ("progress.tsv", self.progress.to_text()),
                ("settings.tsv", self.settings.to_text()),
                ("local_paths.json", serde_json::to_string(&self.paths)?),
                ("library_hidden.tsv", hidden_local_text(&self.hidden)),
            ] {
                remaining = remaining
                    .checked_sub(text.len() as u64)
                    .ok_or_else(|| invalid("Backup exceeds 64 MiB"))?;
                zip.start_file(
                    name,
                    SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Deflated),
                )?;
                zip.write_all(text.as_bytes())?;
            }
            zip.finish()?.sync_all()
        })();
        if result.is_err() {
            let _ = fs::remove_file(path);
        }
        result
    }

    fn open(path: &Path) -> io::Result<Self> {
        let file = fs::File::open(path)?;
        if !file.metadata()?.is_file() || file.metadata()?.len() > LIMIT + 1024 * 1024 {
            return Err(invalid("Invalid backup file or size"));
        }
        let mut archive = ZipArchive::new(file)?;
        if archive.len() != 7 {
            return Err(invalid("Unexpected backup contents"));
        }
        let mut remaining = LIMIT;
        let mut read = |name: &str| -> io::Result<String> {
            let mut text = String::new();
            archive
                .by_name(name)?
                .take(remaining + 1)
                .read_to_string(&mut text)?;
            remaining = remaining
                .checked_sub(text.len() as u64)
                .ok_or_else(|| invalid("Backup exceeds 64 MiB"))?;
            if text.contains('\0') {
                return Err(invalid("Invalid backup text"));
            }
            Ok(text)
        };
        if read("format")? != FORMAT {
            return Err(invalid("Unsupported backup version"));
        }
        let library = records(&read("library.tsv")?, |line| {
            line.split('\t').nth(7)?.parse::<usize>().ok()?;
            library_record(line)
        })?;
        let history = records(&read("history_meta.tsv")?, history_record)?;
        let entries = records(&read("progress.tsv")?, progress_record)?;
        if entries.iter().any(|((title, chapter), e)| {
            title.is_empty()
                || chapter.is_empty()
                || e.page >= e.total
                || !progress_entry_is_started(e.page, e.total)
        }) {
            return Err(invalid("Invalid reading position"));
        }
        let text = read("settings.tsv")?;
        let settings = AppSettings::from_text(&text);
        if settings.to_text() != text {
            return Err(invalid("Invalid backup settings"));
        }
        let paths: Vec<PathBuf> = serde_json::from_str(&read("local_paths.json")?)?;
        if paths
            .iter()
            .any(|p| p.to_string_lossy().contains(['\0', '\r', '\n', '\t']))
        {
            return Err(invalid("Invalid local path"));
        }
        let hidden = read("library_hidden.tsv")?
            .lines()
            .map(str::to_owned)
            .collect();
        Ok(Self {
            hidden,
            library,
            history,
            progress: Progress {
                entries,
                path: None,
            },
            settings,
            paths,
        })
    }

    // Never combine an incoming title with an existing title from another source.
    fn missing_only(&mut self, app: &ReaderApp) -> Vec<String> {
        let mut conflicts = HashSet::new();
        let local: HashSet<_> = app
            .mangas
            .iter()
            .filter(|m| m.online_source.is_none() && !m.path.as_os_str().is_empty())
            .map(|m| m.name.as_str())
            .collect();
        let online =
            |name: &str| self.library.contains_key(name) || self.history.contains_key(name);
        for (name, _) in self.progress.entries.keys() {
            if !online(name)
                && (app.online_library.contains_key(name) || app.history_meta.contains_key(name))
            {
                conflicts.insert(name.clone());
            }
        }
        // The current progress format has only one key per title and chapter. If
        // the snapshot itself names two sources, neither is a safe default.
        for (name, id, url) in self
            .library
            .iter()
            .map(|(k, v)| (k, &v.source_id, &v.online_url))
            .chain(
                self.history
                    .iter()
                    .map(|(k, v)| (k, &v.source_id, &v.online_url)),
            )
        {
            if local.contains(name.as_str())
                || app.hidden_local.contains(name)
                || self
                    .library
                    .get(name)
                    .is_some_and(|m| &m.source_id != id || &m.online_url != url)
                || app
                    .online_library
                    .get(name)
                    .is_some_and(|m| &m.source_id != id || &m.online_url != url)
                || app
                    .history_meta
                    .get(name)
                    .is_some_and(|m| &m.source_id != id || &m.online_url != url)
            {
                conflicts.insert(name.clone());
            }
        }
        self.library
            .retain(|k, _| !conflicts.contains(k) && !app.online_library.contains_key(k));
        self.history
            .retain(|k, _| !conflicts.contains(k) && !app.history_meta.contains_key(k));
        self.progress
            .entries
            .retain(|k, _| !conflicts.contains(&k.0) && !app.progress.entries.contains_key(k));
        self.paths
            .retain(|p| p.is_absolute() && !app.local_paths.contains(p) && p != &app.library);
        let mut skipped: Vec<_> = conflicts.into_iter().collect();
        skipped.sort();
        skipped
    }
}

impl ReaderApp {
    pub(super) fn start_backup(
        &mut self,
        ctx: &egui::Context,
        mode: LocalPickerMode,
        path: PathBuf,
    ) {
        let snapshot = (mode == LocalPickerMode::Folder).then(|| Snapshot::capture(self));
        let (tx, rx) = mpsc::channel();
        self.backup = Backup {
            worker: Some(rx),
            ..Default::default()
        };
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = if let Some(snapshot) = snapshot {
                let now = chrono::Local::now();
                let name = now.format("Mihon-%Y-%m-%d-%H%M%S-%3f.mihon-backup");
                let file = path.join(name.to_string());
                snapshot.save(&file).and_then(|_| {
                    // Check the archive with the same reader used for recovery.
                    // A damaged or incomplete snapshot is never reported as saved.
                    if let Err(error) = Snapshot::open(&file) {
                        let _ = fs::remove_file(&file);
                        return Err(error);
                    }
                    Ok(Outcome::Saved(file))
                })
            } else {
                Snapshot::open(&path).map(|data| Outcome::Opened(Box::new(data)))
            };
            let _ = tx.send(result.map_err(|e| format!("{} — {e}", path.display())));
            ctx.request_repaint();
        });
    }

    pub(super) fn backup_controls(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.label(egui::RichText::new(tr(
            "Kitaplık, geçmiş, yerel yollar ve ayarlar kaydedilir. İndirilenler ve eklentiler dahil değildir.",
            "Includes library, history, local paths and settings. Downloads and extensions stay on this device."
        )).font(ui_theme::font_regular(14.)).color(p.on_surface_variant));
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            for (mode, label) in [
                (
                    LocalPickerMode::Folder,
                    tr("Yedek oluştur", "Create backup"),
                ),
                (
                    LocalPickerMode::File,
                    tr("Yedekten geri yükle", "Restore backup"),
                ),
            ] {
                if m3_button(
                    ui,
                    p,
                    ButtonKind::Tonal,
                    label,
                    None,
                    self.backup.worker.is_none(),
                )
                .clicked()
                {
                    let mut picker = LocalPicker::new(mode, home_dir(), &self.library);
                    picker.backup = true;
                    self.local_picker = Some(picker);
                }
            }
            if self.backup.worker.is_some() {
                ui.spinner();
            }
        });
        if let Some(note) = &self.backup.notice {
            let (text, color) = match note {
                Ok(text) => (text, p.on_surface),
                Err(text) => (text, p.error),
            };
            ui.add(
                egui::Label::new(egui::RichText::new(text).color(color))
                    .selectable(true)
                    .wrap(),
            );
        }
    }

    pub(super) fn backup_dialog(&mut self, ctx: &egui::Context) {
        if let Some(worker) = &self.backup.worker {
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            let result = match worker.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(e) => Err(e.to_string()),
            };
            self.backup.worker = None;
            ctx.request_repaint();
            match result {
                Err(e) => self.backup.notice = Some(Err(e)),
                Ok(Outcome::Saved(path)) => {
                    self.backup.notice = Some(Ok(crate::trf!(
                        "Yedek kaydedildi: {}",
                        "Backup saved to {}",
                        path.display()
                    )))
                }
                Ok(Outcome::Opened(mut data)) => {
                    self.backup.conflicts = data.missing_only(self);
                    self.backup.preview = Some(*data);
                }
            }
        }
        let Some(data) = &self.backup.preview else {
            return;
        };
        let mut decision = (false, false);
        let p = self.pal();
        let dismiss = modal::show(
            ctx,
            "restore",
            &p,
            474.,
            tr("Yedeği incele", "Review backup"),
            |ui, _| {
                let additions = !data.library.is_empty()
                    || !data.progress.entries.is_empty()
                    || !data.history.is_empty();
                if additions {
                    modal::description(
                        ui,
                        &p,
                        tr(
                            "Mevcut kayıtlar korunur.",
                            "Existing titles and reading positions are kept.",
                        ),
                    );
                    ui.add_space(12.);
                    for (label, count) in [
                        (
                            tr("Yeni kitaplık öğeleri", "New library titles"),
                            data.library.len(),
                        ),
                        (
                            tr("Yeni bölüm kayıtları", "New chapter records"),
                            data.progress.entries.len(),
                        ),
                        (
                            tr("Yeni geçmiş kaynakları", "New history sources"),
                            data.history.len(),
                        ),
                    ] {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(label)
                                    .font(ui_theme::font_regular(15.))
                                    .color(p.on_surface),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        egui::RichText::new(count.to_string())
                                            .font(ui_theme::font_medium(15.))
                                            .color(p.on_surface),
                                    );
                                },
                            );
                        });
                    }
                } else {
                    modal::description(
                        ui,
                        &p,
                        tr(
                            "Eklenecek yeni kitap veya okuma kaydı yok.",
                            "No new titles or reading activity to add.",
                        ),
                    );
                }
                ui.add_space(10.);
                ui_theme::divider(ui, &p);
                if !self.backup.conflicts.is_empty() {
                    ui.colored_label(
                        p.error,
                        crate::trf!(
                            "Kaynak çakışması nedeniyle atlananlar: {}",
                            "Skipped because sources conflict: {}",
                            self.backup.conflicts.len()
                        ),
                    )
                    .on_hover_text(self.backup.conflicts.join("\n"));
                }
                ui.add_space(8.);
                ui.horizontal(|ui| {
                    ui.label(tr("Geçerli ayarları değiştir", "Replace current settings"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui_theme::toggle_switch(ui, &p, &mut self.backup.preferences);
                    });
                });
                if !data.paths.is_empty() {
                    ui.horizontal(|ui| {
                        ui.label(tr("Yerel yolları ekle", "Add local paths"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui_theme::toggle_switch(ui, &p, &mut self.backup.paths);
                        });
                    });
                    egui::ScrollArea::vertical()
                        .max_height(120.)
                        .show(ui, |ui| {
                            for path in &data.paths {
                                ui.label(path.display().to_string());
                            }
                        });
                }
                let changed = additions || self.backup.preferences || self.backup.paths;
                decision = modal::actions(
                    ui,
                    &p,
                    tr("Geri yükle", "Restore"),
                    ButtonKind::Filled,
                    changed,
                );
            },
        );
        if dismiss || decision.0 || decision.1 {
            modal::dismiss(ctx);
        }
        if dismiss || decision.1 {
            self.backup.preview = None;
        } else if decision.0 {
            let data = self.backup.preview.take().unwrap();
            let result = self.restore_backup(ctx, data);
            self.reload_library(ctx);
            self.backup.notice = Some(match result {
                Ok(()) => Ok(tr("Yedek geri yüklendi.", "Backup restored.").into()),
                Err(e) => Err(crate::trf!(
                    "Geri yükleme tamamlanamadı: {e}",
                    "Restore incomplete. Check storage and retry. {e}"
                )),
            });
        }
    }

    // Each file is replaced atomically. Publish each change only after its write succeeds,
    // so a failed restore can be retried without duplicating earlier records.
    fn restore_backup(&mut self, ctx: &egui::Context, mut data: Snapshot) -> io::Result<()> {
        let root =
            crate::app_paths::data_dir().ok_or_else(|| io::Error::other("Profile unavailable"))?;
        if !data.library.is_empty() {
            data.library.extend(self.online_library.clone());
            storage::replace(
                &root.join("library.tsv"),
                online_library_text(&data.library),
            )?;
            self.online_library = data.library;
        }
        if !data.history.is_empty() {
            data.history.extend(self.history_meta.clone());
            storage::replace(
                &root.join("history_meta.tsv"),
                history_meta_text(&data.history),
            )?;
            self.history_meta = data.history;
        }
        if !data.progress.entries.is_empty() {
            data.progress.entries.extend(self.progress.entries.clone());
            storage::replace(&root.join("progress.tsv"), data.progress.to_text())?;
            self.progress.entries = data.progress.entries;
        }
        if self.backup.paths && !data.paths.is_empty() {
            let mut paths = self.local_paths.clone();
            for path in data.paths {
                if !paths.iter().any(|current| same_user_path(current, &path)) {
                    paths.push(path);
                }
            }
            // Only restore exclusions for newly added sources. A book already
            // visible in the destination must not disappear on restore.
            let mut hidden = self.hidden_local.clone();
            let visible: HashSet<_> = self.mangas.iter().map(|m| m.name.as_str()).collect();
            for path in &paths[self.local_paths.len()..] {
                for title in local::local_path_manga_names(path) {
                    if data.hidden.contains(&title) && !visible.contains(title.as_str()) {
                        hidden.insert(title);
                    }
                }
            }
            if hidden != self.hidden_local {
                storage::replace(&root.join("library_hidden.tsv"), hidden_local_text(&hidden))?;
                self.hidden_local = hidden;
            }
            storage::replace(&root.join("local_paths.tsv"), local_paths_text(&paths))?;
            self.local_paths = paths;
        }
        if self.backup.preferences {
            storage::replace(&root.join("settings.tsv"), data.settings.to_text())?;
            self.reading_mode = reading_mode(&data.settings);
            self.library_sort = library_sort(&data.settings);
            self.fit_width = data.settings.fit_width;
            self.apply_preferences(ctx, data.settings);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::titles::tests::TestApp;
    use super::*;

    fn preview(app: &ReaderApp, path: &Path) -> Snapshot {
        let mut data = Snapshot::open(path).unwrap();
        data.missing_only(app);
        data
    }

    #[test]
    fn restore_merges_missing_records_and_requires_opt_in_for_settings_and_paths() {
        let mut app = TestApp::new("backup-merge");
        let ctx = egui::Context::default();
        app.save_online("One");
        app.save_online("Different source");
        app.progress.set("One", "First", 4, 9);
        app.progress.set("One", "Second", 3, 5);
        app.progress.set("Different source", "First", 3, 5);
        let root = crate::app_paths::data_dir().unwrap();
        let file = root.join("example.mihon-backup");
        app.local_paths.push(root.join("books"));
        app.settings.fit_width = true;
        Snapshot::capture(&app).save(&file).unwrap();
        assert!(Snapshot::capture(&app).save(&file).is_err());
        app.online_library.remove("One");
        app.online_library
            .get_mut("Different source")
            .unwrap()
            .source_id = "new".into();
        app.local_paths.clear();
        app.progress.entries.clear();
        app.progress.set("One", "First", 2, 9);
        app.settings.fit_width = false;
        {
            let data = preview(&app, &file);
            app.restore_backup(&ctx, data)
        }
        .unwrap();
        let saved = Progress::load();
        assert_eq!(saved.get("One", "First").unwrap().page, 2);
        assert_eq!(saved.get("One", "Second").unwrap().page, 3);
        assert!(saved.get("Different source", "First").is_none());
        assert_eq!(load_online_library()["One"].chapter_count, 7);
        assert_eq!(load_online_library()["Different source"].source_id, "new");
        assert!(!app.settings.fit_width);
        assert!(app.local_paths.is_empty());
        app.backup.preferences = true;
        app.backup.paths = true;
        {
            let data = preview(&app, &file);
            app.restore_backup(&ctx, data)
        }
        .unwrap();
        assert!(AppSettings::load().fit_width);
        assert!(app.fit_width);
        assert_eq!(load_local_paths(), vec![root.join("books")]);
        assert_eq!(Progress::load().entries.len(), 2);
    }

    #[test]
    fn online_records_cannot_mark_a_local_namesake_read() {
        let mut app = TestApp::new("backup-local");
        app.save_online("Same");
        let mut data = Snapshot::capture(&app);
        data.progress.set("Same", "One", 3, 4);
        app.online_library.clear();
        fs::create_dir_all(app.library.join("Same")).unwrap();
        app.reload_library(&egui::Context::default());
        assert_eq!(data.missing_only(&app), vec!["Same"]);
        assert!(data.library.is_empty());
        assert!(data.progress.entries.is_empty());
    }

    #[test]
    fn ambiguous_sources_stay_excluded_when_retrying_a_failed_history_write() {
        let mut app = TestApp::new("backup-ambiguous");
        let ctx = egui::Context::default();
        app.save_online("Same");
        app.save_online("Other");
        let mut data = Snapshot::capture(&app);
        for title in ["Same", "Other"] {
            data.history.insert(
                title.into(),
                HistoryManga {
                    source_id: if title == "Same" { "other" } else { "src" }.into(),
                    online_url: format!("/{title}"),
                    author: String::new(),
                    thumbnail: String::new(),
                    description: String::new(),
                    source_label: String::new(),
                },
            );
            data.progress.set(title, "One", 2, 5);
        }
        app.online_library.clear();
        let file = history_meta_path().unwrap();
        fs::create_dir_all(&file).unwrap();
        let archive = file.with_file_name("history.mihon-backup");
        data.save(&archive).unwrap();
        assert_eq!(data.missing_only(&app), vec!["Same"]);
        assert!(app.restore_backup(&ctx, data).is_err());
        assert!(app.online_library.contains_key("Other"));
        assert!(!app.online_library.contains_key("Same"));
        fs::remove_dir(file).unwrap();
        let mut retry = Snapshot::open(&archive).unwrap();
        assert_eq!(retry.missing_only(&app), vec!["Same"]);
        app.restore_backup(&ctx, retry).unwrap();
        assert!(Progress::load().get("Other", "One").is_some());
        assert!(Progress::load().get("Same", "One").is_none());
    }

    #[test]
    fn restored_sources_keep_exclusions_without_hiding_existing_titles() {
        let mut app = TestApp::new("backup-hidden");
        let ctx = egui::Context::default();
        fs::create_dir_all(app.library.join("Keep")).unwrap();
        app.reload_library(&ctx);
        let root = crate::app_paths::data_dir().unwrap();
        fs::create_dir_all(&root).unwrap();
        let mut data = Snapshot::capture(&app);
        for title in ["Hide", "Keep"] {
            let path = root.join(format!("{title}.cbz"));
            fs::write(&path, b"").unwrap();
            data.paths.push(path);
            data.hidden.insert(title.to_owned());
        }
        let archive = root.join("hidden.mihon-backup");
        data.save(&archive).unwrap();
        app.backup.paths = true;
        let data = preview(&app, &archive);
        app.restore_backup(&ctx, data).unwrap();
        assert_eq!(load_hidden_local(), HashSet::from(["Hide".to_string()]));
        assert_eq!(load_local_paths().len(), 2);
    }

    #[test]
    fn unrepresentable_paths_fail_before_creating_a_backup() {
        let app = TestApp::new("backup-path");
        let mut data = Snapshot::capture(&app);
        let root = crate::app_paths::data_dir().unwrap();
        fs::create_dir_all(&root).unwrap();
        let file = root.join("test.mihon-backup");
        data.paths.push(root.join("one\ttwo"));
        assert!(data.save(&file).is_err());
        assert!(!file.exists());
    }

    #[test]
    fn incomplete_archives_and_invalid_reading_positions_are_rejected() {
        let mut app = TestApp::new("backup-invalid");
        app.progress.set("Book", "One", 8, 3);
        let file = crate::app_paths::data_dir()
            .unwrap()
            .join("invalid.mihon-backup");
        Snapshot::capture(&app).save(&file).unwrap();
        assert!(Snapshot::open(&file).is_err());
        fs::write(&file, b"PK").unwrap();
        assert!(Snapshot::open(&file).is_err());
    }

    #[test]
    fn failed_progress_write_can_be_retried_after_partial_restore() {
        let mut app = TestApp::new("backup-retry");
        let ctx = egui::Context::default();
        app.save_online("Book");
        let mut data = Snapshot::capture(&app);
        data.progress.set("Book", "A", 1, 9);
        app.online_library.clear();
        let file = progress_path().unwrap();
        fs::create_dir_all(&file).unwrap();
        let archive = file.with_file_name("retry.mihon-backup");
        data.save(&archive).unwrap();
        assert!(app.restore_backup(&ctx, data).is_err());
        assert!(app.online_library.contains_key("Book"));
        assert!(app.progress.get("Book", "A").is_none());
        fs::remove_dir(&file).unwrap();
        {
            let data = preview(&app, &archive);
            app.restore_backup(&ctx, data)
        }
        .unwrap();
        assert_eq!(Progress::load().get("Book", "A").unwrap().page, 1);
        assert_eq!(load_online_library().len(), 1);
    }
}
