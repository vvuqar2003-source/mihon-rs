use super::*;
use desktop::tr;
use downloads::location;
use std::io::{self, Write};
use ui_theme::m3_button;

pub(super) fn replace(path: &Path, contents: &str) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing profile directory"))?;
    fs::create_dir_all(parent)?;
    let temp = path.with_extension(format!("tmp-{}-{}", std::process::id(), now_ms()));
    let mut f = fs::File::create_new(&temp)?;
    let result = (|| {
        f.write_all(contents.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))
}

enum Outcome {
    Chosen(Option<PathBuf>),
    Updated(PathBuf, Option<String>),
}
#[derive(Default)]
pub(super) struct Folder {
    pending: Option<PathBuf>,
    worker: Option<Receiver<Result<Outcome, String>>>,
    pub(super) notice: Option<String>,
    pub(super) unavailable: bool,
}

pub(super) fn pick_folder_blocking() -> Result<Option<PathBuf>, String> {
    match request("pick", Path::new(""), None)? {
        Outcome::Chosen(path) => Ok(path),
        _ => Ok(None),
    }
}

fn config() -> PathBuf {
    downloads::downloads_root().with_file_name("download-folder.txt")
}

pub(super) fn load() -> (PathBuf, Folder) {
    let mut folder = Folder::default();
    let mut root = downloads::downloads_root();
    match fs::read_to_string(config()) {
        Ok(s) if !s.is_empty() && Path::new(&s).is_absolute() => root = s.into(),
        Ok(s) if s.is_empty() => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        _ => folder.unavailable = true,
    }
    if root != downloads::downloads_root() && !root.is_dir() {
        folder.unavailable = true;
    }
    (root, folder)
}

fn request(verb: &str, old: &Path, new: Option<PathBuf>) -> Result<Outcome, String> {
    if verb == "default" {
        return Ok(Outcome::Chosen(Some(downloads::downloads_root())));
    }
    if verb == "pick" {
        use std::process::Command;
        #[cfg(target_os="windows")]
        let picker=Command::new("powershell.exe").args(["-NoProfile","-STA","-Command","Add-Type -AssemblyName System.Windows.Forms; $f=New-Object System.Windows.Forms.FolderBrowserDialog; if($f.ShowDialog() -eq 'OK'){[Console]::OutputEncoding=[Text.Encoding]::UTF8; $f.SelectedPath}"]).output();
        #[cfg(target_os = "macos")]
        let picker = Command::new("osascript")
            .args(["-e", "POSIX path of (choose folder)"])
            .output();
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        let picker = Command::new("kdialog")
            .arg("--getexistingdirectory")
            .arg(old)
            .output()
            .or_else(|e| {
                if e.kind() != io::ErrorKind::NotFound {
                    return Err(e);
                }
                Command::new("zenity")
                    .args(["--file-selection", "--directory"])
                    .output()
            });
        let result = picker.map_err(|e| format!("Cannot start folder picker: {e}"))?;
        if result.status.code() == Some(1) {
            return Ok(Outcome::Chosen(None));
        }
        if !result.status.success() {
            return Err(String::from_utf8_lossy(&result.stderr).into_owned());
        }
        let path = String::from_utf8(result.stdout).map_err(|e| e.to_string())?;
        return Ok(Outcome::Chosen(
            (!path.trim().is_empty()).then(|| PathBuf::from(path.trim_end_matches(['\r', '\n']))),
        ));
    }
    let new = new.ok_or("Choose a folder first")?;
    let default = downloads::downloads_root();
    if new == default || old == default {
        fs::create_dir_all(&default).map_err(|e| e.to_string())?;
    }
    let source = fs::canonicalize(old).map_err(|e| e.to_string())?;
    let destination = fs::canonicalize(&new).map_err(|e| e.to_string())?;
    if destination.starts_with(&source) || source.starts_with(&destination) {
        return Err("Choose a separate folder".into());
    }
    let mut committed = false;
    let result = location::change(old, &new, || {
        replace(
            &config(),
            if new == default {
                ""
            } else {
                new.to_str()
                    .ok_or_else(|| io::Error::other("Invalid folder name"))?
            },
        )?;
        committed = true;
        Ok(())
    });
    if !committed {
        result.as_ref().map_err(|e| e.to_string())?;
    }
    Ok(Outcome::Updated(
        new,
        result
            .err()
            .map(|e| format!("Folder changed, but some originals may remain: {e}")),
    ))
}

impl ReaderApp {
    pub(super) fn rescan_downloads(&mut self) {
        match downloads::try_scan(&self.download_root) {
            Ok(items) => {
                self.downloaded = items
                    .into_iter()
                    .map(|i| ((i.manga, i.chapter), i.path))
                    .collect();
                self.folder.unavailable = false;
            }
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    && self.download_root == downloads::downloads_root()
                    && !self.download_root.exists() =>
            {
                self.downloaded.clear();
                self.folder.unavailable = false;
            }
            Err(e) => {
                self.folder.unavailable = true;
                self.folder.notice = Some(e.to_string());
            }
        }
    }

    pub(super) fn poll_folder(&mut self, ctx: &egui::Context) {
        let Some(worker) = &self.folder.worker else {
            return;
        };
        let result = match worker.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(e) => Err(e.to_string()),
        };
        self.folder.worker = None;
        match result {
            Err(e) => self.folder.notice = Some(e),
            Ok(Outcome::Chosen(path)) => {
                if path.as_ref() == Some(&self.download_root) && !self.folder.unavailable {
                    self.folder.notice = Some(
                        tr(
                            "Bu klasör zaten kullanılıyor.",
                            "This folder is already selected.",
                        )
                        .into(),
                    );
                    return;
                }
                if path.is_some() {
                    self.rescan_downloads();
                }
                self.folder.pending = path;
            }
            Ok(Outcome::Updated(path, warning)) => {
                #[cfg(translation)]
                let warning = {
                    let old_root = self.download_root.clone();
                    self.reset_translation_for_root_change(ctx);
                    let migration = crate::translation::migrate_root_cache(&old_root, &path)
                        .err()
                        .map(|error| {
                            crate::trf!(
                                "Çeviriler taşınamadı: {error}",
                                "Translations could not be moved: {error}"
                            )
                            .to_string()
                        });
                    match (warning, migration) {
                        (Some(a), Some(b)) => Some(format!("{a} {b}")),
                        (a, b) => a.or(b),
                    }
                };
                #[cfg(not(translation))]
                let _ = ctx;
                self.download_root = path;
                self.folder = Folder {
                    notice: warning,
                    ..Default::default()
                };
                self.rescan_downloads();
                self.reload_library();
            }
        }
    }

    pub(super) fn folder_controls(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let label = self.download_root.display().to_string();
        let downloading = !self.download_active.is_empty() || !self.download_queue.is_empty();
        #[cfg(translation)]
        let translating = self.translation_busy();
        #[cfg(not(translation))]
        let translating = false;
        let active = downloading || translating;
        ui.add(
            egui::Label::new(
                egui::RichText::new(&label)
                    .font(ui_theme::font_regular(14.))
                    .color(p.on_surface_variant),
            )
            .wrap()
            .selectable(true),
        );
        ui.add_space(8.);
        if self.folder.unavailable {
            ui.colored_label(p.error,tr("Klasör kullanılamıyor.","Reconnect the current download drive and reopen Mikeyomi before changing folders."));
        }
        if let Some(note) = &self.folder.notice {
            ui.colored_label(p.error, note);
        }
        if self.folder.worker.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr(
                    "Bekleyin…",
                    "Waiting for folder selection or file transfer…",
                ));
            });
            return;
        }
        if active {
            let message = match (downloading, translating) {
                (true, true) => tr(
                    "Önce indirmeleri ve çevirileri bitirin.",
                    "Finish or cancel queued downloads and translations to change folders.",
                ),
                (false, true) => tr(
                    "Önce çevirileri bitirin veya iptal edin.",
                    "Finish or cancel active translations to change folders.",
                ),
                _ => tr(
                    "Önce indirmeleri bitirin.",
                    "Finish or cancel queued downloads to change folders.",
                ),
            };
            ui.label(message);
        }
        let mut action = None;
        if let Some(path) = &self.folder.pending {
            ui.label(tr("Yeni klasör", "New folder"));
            ui.label(
                egui::RichText::new(path.display().to_string())
                    .font(ui_theme::font_medium(15.))
                    .color(p.primary),
            );
            let count = self.downloaded.len();
            if !self.folder.unavailable {
                let hint = match count {
                    0 => tr("Taşınacak bölüm yok. Yeni klasördeki bölümler eklenecek.", "No chapters to move. Mikeyomi will scan the new folder for existing downloads.").to_string(),
                    1 => tr("İndirilen bölüm yeni klasöre taşınacak. Kopya doğrulandıktan sonra asıl dosya silinecek.", "Move the downloaded chapter here? Mikeyomi will verify the copy before deleting the original.").to_string(),
                    _ => crate::trf!("İndirilen {count} bölüm buraya taşınsın mı? Kopyalar doğrulandıktan sonra asıl dosyalar silinecek.", "Move all {count} downloaded chapters here? Mikeyomi will verify the copies before deleting the originals."),
                };
                ui.add_space(5.);
                ui.label(
                    egui::RichText::new(hint)
                        .font(ui_theme::font_regular(14.))
                        .color(p.on_surface),
                );
            }
            ui.add_space(9.);
            ui.horizontal_wrapped(|ui| {
                let apply = if count > 0 {
                    tr("Bölümleri taşı", "Move downloads")
                } else {
                    tr("Klasörü kullan", "Use folder")
                };
                if m3_button(
                    ui,
                    p,
                    ButtonKind::Filled,
                    apply,
                    Some(Icon::Check),
                    !active && !self.folder.unavailable,
                )
                .clicked()
                {
                    action = Some("move");
                }
                if m3_button(
                    ui,
                    p,
                    ButtonKind::Text,
                    crate::i18n::t("Vazgeç"),
                    None,
                    true,
                )
                .clicked()
                {
                    self.folder.pending = None;
                    self.folder.notice = None;
                }
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                if m3_button(
                    ui,
                    p,
                    ButtonKind::Tonal,
                    tr("Klasörü değiştir", "Change folder"),
                    Some(Icon::Folder),
                    !active && !self.folder.unavailable,
                )
                .clicked()
                {
                    action = Some("pick");
                }
                if m3_button(
                    ui,
                    p,
                    ButtonKind::Text,
                    tr("Yeniden tara", "Rescan"),
                    Some(Icon::Refresh),
                    !active,
                )
                .clicked()
                {
                    self.folder.notice = None;
                    self.rescan_downloads();
                }
                if self.download_root != downloads::downloads_root() && !self.folder.unavailable {
                    if m3_button(
                        ui,
                        p,
                        ButtonKind::Text,
                        tr("Varsayılana dön", "Restore default"),
                        None,
                        !active,
                    )
                    .clicked()
                    {
                        action = Some("default");
                    }
                }
            });
        }
        if let Some(verb) = action {
            let (tx, rx) = mpsc::channel();
            self.folder.worker = Some(rx);
            self.folder.notice = None;
            let old = self.download_root.clone();
            let new = self.folder.pending.clone();
            let ctx = ui.ctx().clone();
            thread::spawn(move || {
                let _ = tx.send(request(verb, &old, new));
                ctx.request_repaint();
            });
        }
    }
    pub(super) fn changing_folder(&self) -> bool {
        self.folder.worker.is_some() && self.folder.pending.is_some()
    }

    pub(super) fn backup_settings(
        &mut self,
        ui: &mut egui::Ui,
        _ctx: &egui::Context,
        p: &Palette,
    ) {
        ui.add(
            egui::Label::new(
                egui::RichText::new(tr(
                    "Kitaplık, okuma geçmişi, ayarlar, kaynak depoları ve takip bağlantıları tek bir JSON dosyasına yedeklenir. İndirilen dosyalar, uzantılar ve çeviri önbelleği yedeklenmez.",
                    "Library, reading history, settings, source repositories and tracking links are saved into a single JSON file. Downloads, extensions and translation caches are not included.",
                ))
                .font(ui_theme::font_regular(12.))
                .color(p.on_surface_variant),
            )
            .wrap(),
        );
        ui.add_space(10.);
        ui.label(
            egui::RichText::new(tr("Yedek klasörü", "Backup folder"))
                .font(ui_theme::font_medium(13.5))
                .color(p.on_surface),
        );
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            let edit_w = (ui.available_width() - 132.).max(160.);
            ui.add_sized(
                [edit_w, 32.],
                egui::TextEdit::singleline(&mut self.backup_dir)
                    .font(ui_theme::font_regular(13.))
                    .text_color(p.on_surface)
                    .hint_text(tr("Yedek klasörü yolu", "Backup folder path")),
            );
            if ui_theme::m3_button(
                ui,
                p,
                ButtonKind::Tonal,
                tr("Klasör seç", "Choose folder"),
                Some(Icon::Folder),
                true,
            )
            .clicked()
            {
                match pick_folder_blocking() {
                    Ok(Some(path)) => {
                        self.backup_dir = path.to_string_lossy().into_owned();
                        self.backup_error = None;
                    }
                    Ok(None) => {}
                    Err(error) => self.backup_error = Some(error),
                }
            }
        });
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            if ui_theme::m3_button(
                ui,
                p,
                ButtonKind::Filled,
                tr("Yedek oluştur", "Create backup"),
                Some(Icon::Download),
                true,
            )
            .clicked()
            {
                self.backup_message = None;
                self.backup_error = None;
                self.backup_confirm = None;
                self.backup_request = Some(BackupRequest::Create);
            }
            if ui_theme::m3_button(
                ui,
                p,
                ButtonKind::Text,
                tr("Varsayılan klasör", "Default folder"),
                Some(Icon::Refresh),
                true,
            )
            .clicked()
            {
                self.backup_dir = default_backup_dir().to_string_lossy().into_owned();
            }
        });
        ui.add_space(12.);
        ui_theme::divider(ui, p);
        ui.add_space(10.);
        ui.label(
            egui::RichText::new(tr("Yedekten geri yükle", "Restore from backup"))
                .font(ui_theme::font_medium(13.5))
                .color(p.on_surface),
        );
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            let edit_w = (ui.available_width() - 132.).max(160.);
            ui.add_sized(
                [edit_w, 32.],
                egui::TextEdit::singleline(&mut self.backup_file)
                    .font(ui_theme::font_regular(13.))
                    .text_color(p.on_surface)
                    .hint_text(tr("Yedek dosyası yolu", "Backup file path")),
            );
            let can_restore = !self.backup_file.trim().is_empty();
            if ui
                .add_enabled_ui(can_restore, |ui| {
                    ui_theme::m3_button(
                        ui,
                        p,
                        ButtonKind::Tonal,
                        tr("Geri yükle", "Restore"),
                        Some(Icon::Refresh),
                        true,
                    )
                })
                .inner
                .clicked()
            {
                self.backup_confirm = Some(PathBuf::from(self.backup_file.trim()));
                self.backup_message = None;
                self.backup_error = None;
            }
        });
        let dir = PathBuf::from(self.backup_dir.trim());
        let backups = if dir.as_os_str().is_empty() {
            Vec::new()
        } else {
            crate::backup::list_backups(&dir, 8)
        };
        if !backups.is_empty() {
            ui.add_space(10.);
            ui.label(
                egui::RichText::new(tr(
                    "Bu klasördeki yedekler",
                    "Backups in this folder",
                ))
                .font(ui_theme::font_medium(13.))
                .color(p.on_surface),
            );
            ui.add_space(4.);
            for path in backups {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let mut detail = name;
                if let Ok(metadata) = fs::metadata(&path) {
                    let size_kb = metadata.len() as f64 / 1024.;
                    if let Ok(modified) = metadata.modified() {
                        let date = chrono::DateTime::<chrono::Local>::from(modified)
                            .format("%Y-%m-%d %H:%M")
                            .to_string();
                        detail = format!("{detail}  •  {date}  •  {size_kb:.1} KB");
                    }
                }
                ui.horizontal(|ui| {
                    let button_w = 118.;
                    let label_w = (ui.available_width() - button_w).max(100.);
                    let font = ui_theme::font_regular(12.5);
                    let short = ui_theme::ellipsize(ui.ctx(), &detail, &font, label_w);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(short)
                                .font(font)
                                .color(p.on_surface_variant),
                        )
                        .truncate(),
                    )
                    .on_hover_text(path.display().to_string());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui_theme::m3_button(
                            ui,
                            p,
                            ButtonKind::Text,
                            tr("Geri yükle", "Restore"),
                            None,
                            true,
                        )
                        .clicked()
                        {
                            self.backup_file = path.to_string_lossy().into_owned();
                            self.backup_confirm = Some(path.clone());
                            self.backup_message = None;
                            self.backup_error = None;
                        }
                    });
                });
            }
        }
        if let Some(path) = self.backup_confirm.clone() {
            ui.add_space(10.);
            egui::Frame::none()
                .fill(Palette::alpha(p.error_container, 90))
                .rounding(egui::Rounding::same(10.))
                .inner_margin(egui::Margin::same(12.))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(tr(
                                "Bu işlem mevcut ayarları, kitaplığı, okuma geçmişini ve takip bağlantılarını bu yedekle değiştirecek:",
                                "This will replace your current settings, library, reading history and tracking links with this backup:",
                            ))
                            .font(ui_theme::font_medium(13.))
                            .color(p.on_surface),
                        )
                        .wrap(),
                    );
                    ui.add_space(4.);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(path.display().to_string())
                                .font(ui_theme::font_regular(12.))
                                .color(p.on_surface_variant),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.);
                    ui.horizontal_wrapped(|ui| {
                        if ui_theme::m3_button(
                            ui,
                            p,
                            ButtonKind::Filled,
                            tr("Evet, geri yükle", "Yes, restore"),
                            Some(Icon::Check),
                            true,
                        )
                        .clicked()
                        {
                            self.backup_message = None;
                            self.backup_error = None;
                            self.backup_request = Some(BackupRequest::Restore(path.clone()));
                            self.backup_confirm = None;
                        }
                        if ui_theme::m3_button(
                            ui,
                            p,
                            ButtonKind::Text,
                            tr("Vazgeç", "Cancel"),
                            None,
                            true,
                        )
                        .clicked()
                        {
                            self.backup_confirm = None;
                        }
                    });
                });
        }
        if let Some(message) = &self.backup_message {
            ui.add_space(8.);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(message)
                        .font(ui_theme::font_medium(12.5))
                        .color(p.primary),
                )
                .wrap(),
            );
        }
        if let Some(error) = &self.backup_error {
            ui.add_space(8.);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(error)
                        .font(ui_theme::font_regular(12.5))
                        .color(p.error),
                )
                .wrap(),
            );
        }
    }

    fn apply_restored_state(&mut self, ctx: &egui::Context) {
        self.settings = crate::settings::AppSettings::load();
        crate::i18n::set_language(self.settings.language);
        self.show_nsfw = self.settings.show_nsfw;
        self.dark_theme = self.settings.dark_theme;
        self.fit_width = self.settings.fit_width;
        self.reading_mode = match self.settings.reader_mode {
            crate::settings::ReaderModeSetting::Ltr => ReadingMode::Ltr,
            crate::settings::ReaderModeSetting::Rtl => ReadingMode::Rtl,
            crate::settings::ReaderModeSetting::Webtoon => ReadingMode::Webtoon,
        };
        self.library_sort = match self.settings.library_sort {
            crate::settings::LibrarySortSetting::Alphabetical => LibrarySort::Alphabetical,
            crate::settings::LibrarySortSetting::Chapters => LibrarySort::Chapters,
            crate::settings::LibrarySortSetting::Recent => LibrarySort::Recent,
        };
        ui_theme::set_cover_corner_scale(self.settings.cover_corners.scale());
        ui_theme::apply_visuals(ctx, &self.pal());
        ctx.set_zoom_factor(self.settings.ui_scale_percent as f32 / 100.0);
        self.local_paths = load_local_paths();
        self.online_library = load_online_library();
        self.hidden_local = load_hidden_local();
        self.progress = Progress::load();
        self.history_meta = load_history_meta();
        self.repos = extensions::load_repos();
        self.catalogs.clear();
        self.repo_errors.clear();
        self.repo_loading.clear();
        self.tracking = crate::tracking::TrackingStore::load();
        self.tracking_token_input = self.tracking.token(self.tracking_service).to_string();
        self.tracking_dialog_manga = None;
        self.tracking_query.clear();
        self.tracking_results.clear();
        self.tracking_error = None;
        self.tracking_message = None;
        self.reader_open = false;
        self.page_picker_open = false;
        self.selected_chapter = None;
        self.batch_dialog = None;
        self.selected_manga = None;
        self.desktop = desktop::Desktop::default();
        self.reload_library();
        ctx.request_repaint();
    }

    pub(super) fn process_backup_request(&mut self, ctx: &egui::Context) {
        let Some(request) = self.backup_request.take() else {
            return;
        };
        let Some(data_dir) = crate::app_paths::data_dir() else {
            self.backup_error = Some(
                tr(
                    "Uygulama veri klasörü bulunamadı.",
                    "Application data folder is unavailable.",
                )
                .into(),
            );
            return;
        };
        match request {
            BackupRequest::Create => {
                let dir = PathBuf::from(self.backup_dir.trim());
                match crate::backup::create_backup(&data_dir, &dir) {
                    Ok(path) => {
                        self.backup_file = path.to_string_lossy().into_owned();
                        self.backup_message = Some(crate::trf!(
                            "Yedek oluşturuldu: {}",
                            "Backup created: {}",
                            path.display()
                        ));
                        self.backup_error = None;
                    }
                    Err(error) => {
                        self.backup_message = None;
                        self.backup_error = Some(error);
                    }
                }
            }
            BackupRequest::Restore(path) => {
                match crate::backup::restore_backup(&data_dir, &path) {
                    Ok(files) => {
                        self.apply_restored_state(ctx);
                        self.backup_message = Some(crate::trf!(
                            "Yedek geri yüklendi ({files} dosya). Ayarlar, kitaplık ve geçmiş yenilendi.",
                            "Backup restored ({files} files). Settings, library and history reloaded."
                        ));
                        self.backup_error = None;
                    }
                    Err(error) => {
                        self.backup_message = None;
                        self.backup_error = Some(error);
                    }
                }
            }
        }
        ctx.request_repaint();
    }
}
