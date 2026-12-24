use super::*;
use desktop::tr;
use downloads::location;
use std::io;
use ui_theme::m3_button;

pub(super) use crate::saved_file::replace;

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
                self.adopt_old_downloads();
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

    /// Matches downloads saved under the shortened names of older versions to known titles and the
    /// chapter lists loaded so far.
    pub(super) fn adopt_old_downloads(&mut self) {
        let online = || self.mangas.iter().filter(|m| m.online_source.is_some());
        let mut titles: Vec<&str> = online().map(|m| m.name.as_str()).collect();
        titles.extend(self.online_library.keys().map(String::as_str));
        titles.extend(self.history_meta.keys().map(String::as_str));
        let listings: Vec<_> = online()
            .filter_map(|m| Some((m.name.as_str(), m.chapters.as_ref()?)))
            .map(|(name, list)| (name, list.iter().map(|c| c.name.as_str()).collect()))
            .collect();
        downloads::adopt_old_names(&mut self.downloaded, &titles, &listings);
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
}
