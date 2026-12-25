use super::*;
use desktop::tr;
use downloads::location;
use std::io::{self, Read, Write};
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

/// Native file picker used for selecting `.tachibk` / `.json` backup files.
pub(super) fn pick_file_blocking() -> Result<Option<PathBuf>, String> {
    use std::process::Command;
    #[cfg(target_os = "windows")]
    let picker = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-STA",
            "-Command",
            "Add-Type -AssemblyName System.Windows.Forms; $f=New-Object System.Windows.Forms.OpenFileDialog; $f.Filter='Backup files (*.tachibk;*.json)|*.tachibk;*.json|All files (*.*)|*.*'; if($f.ShowDialog() -eq 'OK'){[Console]::OutputEncoding=[Text.Encoding]::UTF8; $f.FileName}",
        ])
        .output();
    #[cfg(target_os = "macos")]
    let picker = Command::new("osascript")
        .args(["-e", "POSIX path of (choose file)"])
        .output();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let picker = Command::new("kdialog")
        .args([
            "--getopenfilename",
            ".",
            "Backup files (*.tachibk *.json)|*.tachibk *.json",
        ])
        .output()
        .or_else(|error| {
            if error.kind() != io::ErrorKind::NotFound {
                return Err(error);
            }
            Command::new("zenity")
                .args([
                    "--file-selection",
                    "--file-filter=Backup files | *.tachibk *.json",
                ])
                .output()
        });
    let result = picker.map_err(|error| format!("Cannot start file picker: {error}"))?;
    if result.status.code() == Some(1) {
        return Ok(None);
    }
    if !result.status.success() {
        return Err(String::from_utf8_lossy(&result.stderr).into_owned());
    }
    let path = String::from_utf8(result.stdout).map_err(|error| error.to_string())?;
    let path = path.trim();
    Ok((!path.is_empty()).then(|| PathBuf::from(path)))
}

/// Returns true when `path` looks like a Mihon/Tachiyomi `.tachibk` backup (gzip or extension).
fn is_tachibk_path(path: &Path) -> bool {
    if let Ok(mut file) = fs::File::open(path) {
        let mut magic = [0u8; 2];
        if file.read_exact(&mut magic).is_ok() {
            return magic == [0x1f, 0x8b];
        }
    }
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("tachibk"))
}

fn normalize_backup_timestamp(value: i64) -> u64 {
    if value <= 0 {
        0
    } else if value < 10_000_000_000 {
        (value as u64) * 1000
    } else {
        value as u64
    }
}

fn tachibk_path(dir: &Path) -> PathBuf {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let mut path = dir.join(format!("mikeyomi-tachiyomi-{stamp}.tachibk"));
    let mut counter = 1u32;
    while path.exists() {
        path = dir.join(format!(
            "mikeyomi-tachiyomi-{stamp}-{counter}.tachibk"
        ));
        counter += 1;
    }
    path
}

fn tachibk_chapter_number(manga: &str, chapter: &str) -> f32 {
    let input = crate::chapter_recognition::ChapterInput {
        name: chapter.to_string(),
        number: None,
        volume: None,
    };
    crate::chapter_recognition::parse_chapter_numbers(manga, &[input])
        .first()
        .and_then(|number| number.chapter.as_deref())
        .map(crate::chapter_recognition::to_double)
        .unwrap_or(0.0) as f32
}

fn tachibk_tracking_status(
    service: crate::tracking::TrackerService,
    status: i32,
) -> crate::tracking::TrackStatus {
    use crate::tracking::{TrackStatus, TrackerService};
    match (service, status) {
        (_, 2) => TrackStatus::Completed,
        (_, 3) => TrackStatus::Paused,
        (_, 4) => TrackStatus::Dropped,
        (TrackerService::MyAnimeList, 6) | (TrackerService::AniList, 5) => TrackStatus::Planning,
        (TrackerService::AniList, 6) | (TrackerService::MyAnimeList, 7) => TrackStatus::Reading,
        _ => TrackStatus::Reading,
    }
}

fn tachibk_status_code(
    service: crate::tracking::TrackerService,
    status: crate::tracking::TrackStatus,
) -> i32 {
    use crate::tracking::{TrackStatus, TrackerService};
    match (service, status) {
        (_, TrackStatus::Reading) => 1,
        (_, TrackStatus::Completed) => 2,
        (_, TrackStatus::Paused) => 3,
        (_, TrackStatus::Dropped) => 4,
        (TrackerService::MyAnimeList, TrackStatus::Planning) => 6,
        (TrackerService::AniList, TrackStatus::Planning) => 5,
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
        let mut create_now = false;
        let mut pick_folder = false;
        let mut reset_folder = false;
        let mut pick_file = false;
        let mut open_path: Option<PathBuf> = None;

        ui.add(
            egui::Label::new(
                egui::RichText::new(tr(
                    "Ayarlarınızı, kitaplığınızı, okuma geçmişinizi ve takip bağlantılarınızı yedekleyin. Mikeyomi (.json) biçimi kendi cihazınız için tüm verileri taşır; Mihon / Tachiyomi (.tachibk) biçimi telefon uygulamalarına aktarılabilir. İndirilen dosyalar, uzantılar ve çeviri önbelleği yedeklenmez.",
                    "Back up your settings, library, reading history and tracking links. Mikeyomi (.json) carries everything for your own device; Mihon / Tachiyomi (.tachibk) can be imported by phone apps. Downloads, extensions and translation caches are not included.",
                ))
                .font(ui_theme::font_regular(12.))
                .color(p.on_surface_variant),
            )
            .wrap(),
        );
        ui.add_space(10.);
        ui.label(
            egui::RichText::new(tr("Yedek biçimi", "Backup format"))
                .font(ui_theme::font_medium(13.5))
                .color(p.on_surface),
        );
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            if ui_theme::chip(
                ui,
                p,
                "Mikeyomi (.json)",
                self.backup_format == BackupFormat::Mikeyomi,
            )
            .clicked()
            {
                self.backup_format = BackupFormat::Mikeyomi;
            }
            ui.add_space(4.);
            if ui_theme::chip(
                ui,
                p,
                "Mihon / Tachiyomi (.tachibk)",
                self.backup_format == BackupFormat::Tachibk,
            )
            .clicked()
            {
                self.backup_format = BackupFormat::Tachibk;
            }
        });
        ui.add_space(4.);
        let format_note = match self.backup_format {
            BackupFormat::Mikeyomi => tr(
                "Mikeyomi (.json): ayarlar, kitaplık, ilerleme, geçmiş, takip bağlantıları ve kaynak depoları dahil tam yedek. Geri yüklerken mevcut veriler değiştirilir.",
                "Mikeyomi (.json): complete backup including settings, library, progress, history, tracking links and repositories. Restoring replaces current data.",
            ),
            BackupFormat::Tachibk => tr(
                "Mihon / Tachiyomi (.tachibk): Kitaplık, bölüm ilerlemesi, geçmiş, takip bağlantıları ve depolar Mihon, Tachiyomi veya Tachimanga tarafından okunabilen gzip'li protobuf yedeğine yazılır.",
                "Mihon / Tachiyomi (.tachibk): writes library, chapter progress, history, tracking links and repositories to a gzip-compressed protobuf backup readable by Mihon, Tachiyomi or Tachimanga.",
            ),
        };
        ui.add(
            egui::Label::new(
                egui::RichText::new(format_note)
                    .font(ui_theme::font_regular(11.5))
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
                pick_folder = true;
            }
        });
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            let create_label = match self.backup_format {
                BackupFormat::Mikeyomi => tr("Yedek oluştur", "Create backup"),
                BackupFormat::Tachibk => {
                    tr("Mihon/Tachiyomi yedeği oluştur", "Create Mihon/Tachiyomi backup")
                }
            };
            if ui_theme::m3_button(
                ui,
                p,
                ButtonKind::Filled,
                create_label,
                Some(Icon::Download),
                true,
            )
            .clicked()
            {
                create_now = true;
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
                reset_folder = true;
            }
        });
        if reset_folder {
            self.backup_dir = default_backup_dir().to_string_lossy().into_owned();
        }
        if pick_folder {
            match pick_folder_blocking() {
                Ok(Some(path)) => {
                    self.backup_dir = path.to_string_lossy().into_owned();
                    self.backup_error = None;
                }
                Ok(None) => {}
                Err(error) => self.backup_error = Some(error),
            }
        }
        if create_now {
            self.backup_message = None;
            self.backup_error = None;
            self.backup_confirm = None;
            self.backup_request = Some(match self.backup_format {
                BackupFormat::Mikeyomi => BackupRequest::Create,
                BackupFormat::Tachibk => BackupRequest::CreateTachibk,
            });
        }

        ui.add_space(12.);
        ui_theme::divider(ui, p);
        ui.add_space(10.);
        ui.label(
            egui::RichText::new(tr(
                "Geri yükle / Telefon yedeğini içe aktar",
                "Restore / import phone backup",
            ))
            .font(ui_theme::font_medium(13.5))
            .color(p.on_surface),
        );
        ui.add_space(3.);
        ui.add(
            egui::Label::new(
                egui::RichText::new(tr(
                    ".json: Mikeyomi yedeğini geri yükler (mevcut veriler değişir). .tachibk: Mihon, Tachiyomi veya Tachimanga telefon yedeğini mevcut kitaplığa ekler; mevcut kitaplığınız silinmez.",
                    ".json: restores a Mikeyomi backup (replaces current data). .tachibk: imports a Mihon, Tachiyomi or Tachimanga phone backup into your library without deleting existing entries.",
                ))
                .font(ui_theme::font_regular(12.))
                .color(p.on_surface_variant),
            )
            .wrap(),
        );
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            let edit_w = (ui.available_width() - 122.).max(140.);
            ui.add_sized(
                [edit_w, 32.],
                egui::TextEdit::singleline(&mut self.backup_file)
                    .font(ui_theme::font_regular(13.))
                    .text_color(p.on_surface)
                    .hint_text(tr(
                        "Yedek dosyası yolu (.json veya .tachibk)",
                        "Backup file path (.json or .tachibk)",
                    )),
            );
            if ui_theme::m3_button(
                ui,
                p,
                ButtonKind::Tonal,
                tr("Dosya seç", "Choose file"),
                Some(Icon::File),
                true,
            )
            .clicked()
            {
                pick_file = true;
            }
        });
        ui.add_space(6.);
        if ui_theme::m3_button(
            ui,
            p,
            ButtonKind::Tonal,
            tr(
                "Seçili dosyayı geri yükle / içe aktar",
                "Restore / import selected file",
            ),
            Some(Icon::Refresh),
            true,
        )
        .clicked()
        {
            let raw = self.backup_file.trim().to_string();
            if raw.is_empty() {
                self.backup_error =
                    Some(tr("Bir yedek dosyası seçin.", "Choose a backup file.").into());
                self.backup_message = None;
            } else {
                open_path = Some(PathBuf::from(raw));
            }
        }
        if pick_file {
            match pick_file_blocking() {
                Ok(Some(path)) => self.prepare_backup_from_path(path),
                Ok(None) => {}
                Err(error) => self.backup_error = Some(error),
            }
        }
        if let Some(path) = open_path {
            self.prepare_backup_from_path(path);
        }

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
            let mut selected_from_list: Option<PathBuf> = None;
            for path in backups {
                let is_phone = is_tachibk_path(&path);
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
                if is_phone {
                    detail.push_str(&tr("  •  Telefon yedeği", "  •  Phone backup"));
                }
                ui.horizontal(|ui| {
                    let button_w = if is_phone { 134. } else { 118. };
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
                        let label = if is_phone {
                            tr("İçe aktar", "Import")
                        } else {
                            tr("Geri yükle", "Restore")
                        };
                        if ui_theme::m3_button(
                            ui,
                            p,
                            ButtonKind::Text,
                            label,
                            None,
                            true,
                        )
                        .clicked()
                        {
                            selected_from_list = Some(path.clone());
                        }
                    });
                });
            }
            if let Some(path) = selected_from_list {
                self.backup_file = path.to_string_lossy().into_owned();
                self.backup_message = None;
                self.backup_error = None;
                self.backup_confirm = Some(if is_tachibk_path(&path) {
                    BackupConfirm::ImportTachibk(path)
                } else {
                    BackupConfirm::RestoreMikeyomi(path)
                });
            }
        }

        if let Some(confirm) = self.backup_confirm.clone() {
            let path = match &confirm {
                BackupConfirm::RestoreMikeyomi(path) => path.clone(),
                BackupConfirm::ImportTachibk(path) => path.clone(),
            };
            let (title, detail, yes_label) = match &confirm {
                BackupConfirm::RestoreMikeyomi(_) => (
                    tr(
                        "Bu işlem mevcut ayarları, kitaplığı, okuma geçmişini ve takip bağlantılarını bu yedekle değiştirecek:",
                        "This will replace your current settings, library, reading history and tracking links with this backup:",
                    ),
                    tr(
                        "Bu işlem geri alınamaz. Devam edilsin mi?",
                        "This cannot be undone. Continue?",
                    ),
                    tr("Evet, geri yükle", "Yes, restore"),
                ),
                BackupConfirm::ImportTachibk(_) => (
                    tr(
                        "Telefon yedeği içe aktarılacak. Mevcut kitaplığınız ve ayarlarınız korunur; yedekteki manga, okuma ilerlemesi, geçmiş, takip bağlantıları ve depolar eklenir:",
                        "Phone backup will be imported. Your existing library and settings are kept; manga, reading progress, history, tracking links and repositories from the backup are added:",
                    ),
                    tr(
                        "Mevcut bir kaydın üzerine daha yeni yedek bilgileri yazılabilir. Devam edilsin mi?",
                        "Newer backup information may overwrite matching existing entries. Continue?",
                    ),
                    tr("Evet, içe aktar", "Yes, import"),
                ),
            };
            ui.add_space(10.);
            let mut yes = false;
            let mut no = false;
            egui::Frame::none()
                .fill(Palette::alpha(p.error_container, 90))
                .rounding(egui::Rounding::same(10.))
                .inner_margin(egui::Margin::same(12.))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(title)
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
                    ui.add_space(4.);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(detail)
                                .font(ui_theme::font_regular(11.5))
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
                            yes_label,
                            Some(Icon::Check),
                            true,
                        )
                        .clicked()
                        {
                            yes = true;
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
                            no = true;
                        }
                    });
                });
            if no {
                self.backup_confirm = None;
            }
            if yes {
                self.backup_confirm = None;
                self.backup_message = None;
                self.backup_error = None;
                self.backup_request = Some(match confirm {
                    BackupConfirm::RestoreMikeyomi(path) => BackupRequest::Restore(path),
                    BackupConfirm::ImportTachibk(path) => BackupRequest::ImportTachibk(path),
                });
            }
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

    fn prepare_backup_from_path(&mut self, path: PathBuf) {
        if path.as_os_str().is_empty() {
            self.backup_error =
                Some(tr("Bir yedek dosyası seçin.", "Choose a backup file.").into());
            self.backup_message = None;
            return;
        }
        if !path.is_file() {
            self.backup_error = Some(
                crate::trf!(
                    "Dosya bulunamadı: {}",
                    "File not found: {}",
                    path.display()
                )
                .to_string(),
            );
            self.backup_message = None;
            return;
        }
        self.backup_file = path.to_string_lossy().into_owned();
        self.backup_message = None;
        self.backup_error = None;
        self.backup_confirm = Some(if is_tachibk_path(&path) {
            BackupConfirm::ImportTachibk(path)
        } else {
            BackupConfirm::RestoreMikeyomi(path)
        });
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
        self.remote_chapters = load_remote_chapters();
        self.repos = extensions::load_repos();
        self.catalogs.clear();
        self.repo_errors.clear();
        self.repo_loading.clear();
        self.tracking = crate::tracking::TrackingStore::load();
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

    fn build_tachibk_backup(&self) -> crate::tachibk::TachiyomiBackup {
        use crate::tachibk::{
            TachiyomiBackup, TachiyomiChapter, TachiyomiExtensionStore, TachiyomiHistory,
            TachiyomiManga, TachiyomiTracking,
        };
        let mut backup = TachiyomiBackup::default();
        let now = now_ms() as i64;

        // Online library entries.
        let reverse_sources: HashMap<&str, i64> = self
            .apk_source_num_to_online
            .iter()
            .map(|(number, id)| (id.as_str(), *number))
            .collect();
        let mut names: Vec<String> = self.online_library.keys().cloned().collect();
        names.sort();
        for name in names {
            let Some(entry) = self.online_library.get(&name) else {
                continue;
            };
            if entry.online_url.trim().is_empty() {
                continue;
            }
            let online_source = self
                .online_sources
                .iter()
                .find(|source| source.id == entry.source_id);
            let source_number = reverse_sources
                .get(entry.source_id.as_str())
                .copied()
                .or_else(|| {
                    entry
                        .source_id
                        .strip_prefix("tachi:")
                        .and_then(|value| value.parse::<i64>().ok())
                })
                .unwrap_or(0);
            let source_name = online_source
                .map(|source| source.name.clone())
                .unwrap_or_else(|| entry.source_label.clone());
            let source_lang = online_source.map(|source| source.lang.as_str()).unwrap_or("");
            push_tachiyomi_source(&mut backup.sources, source_number, &source_name, source_lang);

            let loaded = self
                .mangas
                .iter()
                .find(|manga| {
                    manga.name == name
                        && manga
                            .chapters
                            .as_ref()
                            .is_some_and(|chapters| !chapters.is_empty())
                })
                .and_then(|manga| manga.chapters.as_ref());
            let mut chapters = Vec::new();
            if let Some(list) = loaded {
                for (order, chapter) in list.iter().enumerate() {
                    let progress = self.progress.get(&name, &chapter.name);
                    let complete = progress.is_some_and(progress_is_completed);
                    let last = progress
                        .filter(|item| !progress_is_completed(item))
                        .map_or(0, |item| item.page as i64);
                    let date_fetch = progress.map_or(0, |item| item.at as i64);
                    chapters.push(TachiyomiChapter {
                        url: chapter.online_url.clone().unwrap_or_else(|| {
                            format!(
                                "{}#{}",
                                entry.online_url.trim_end_matches('/'),
                                chapter.name
                            )
                        }),
                        name: chapter.name.clone(),
                        read: complete,
                        last_page_read: last,
                        date_fetch,
                        chapter_number: chapter.number_value as f32,
                        source_order: order as i64,
                        volume: chapter.volume.clone(),
                        number: chapter.number.clone(),
                        ..Default::default()
                    });
                }
            } else if let Some(cached) = self.remote_chapters.get(&name) {
                for (order, chapter) in cached.iter().enumerate() {
                    let progress = self.progress.get(&name, &chapter.name);
                    let complete = progress.is_some_and(progress_is_completed);
                    let last = progress
                        .filter(|item| !progress_is_completed(item))
                        .map_or(0, |item| item.page as i64);
                    let date_fetch = progress.map_or(0, |item| item.at as i64);
                    let chapter_number = if chapter.number_value > 0.0 {
                        chapter.number_value as f32
                    } else {
                        tachibk_chapter_number(&name, &chapter.name)
                    };
                    chapters.push(TachiyomiChapter {
                        url: chapter.url.clone(),
                        name: chapter.name.clone(),
                        read: complete,
                        last_page_read: last,
                        date_fetch,
                        chapter_number,
                        source_order: order as i64,
                        volume: chapter.volume.clone(),
                        number: chapter.number.clone(),
                        ..Default::default()
                    });
                }
            } else {
                let mut progress_list: Vec<(&String, &ProgressEntry)> = self
                    .progress
                    .entries
                    .iter()
                    .filter(|((title, _), _)| title == &name)
                    .map(|((_, chapter), entry)| (chapter, entry))
                    .collect();
                progress_list.sort_by_key(|(_, entry)| entry.at);
                for (order, (chapter, item)) in progress_list.into_iter().enumerate() {
                    let complete = progress_is_completed(item);
                    chapters.push(TachiyomiChapter {
                        url: format!(
                            "{}#{}",
                            entry.online_url.trim_end_matches('/'),
                            chapter
                        ),
                        name: chapter.clone(),
                        read: complete,
                        last_page_read: if complete { 0 } else { item.page as i64 },
                        date_fetch: item.at as i64,
                        chapter_number: tachibk_chapter_number(&name, chapter),
                        source_order: order as i64,
                        ..Default::default()
                    });
                }
            }
            let latest = self
                .progress
                .entries
                .iter()
                .filter(|((title, _), _)| title == &name)
                .max_by_key(|(_, entry)| entry.at);
            let history = latest
                .map(|((_, chapter), progress_entry)| {
                    vec![TachiyomiHistory {
                        url: chapters
                            .iter()
                            .find(|item| &item.name == chapter)
                            .map(|item| item.url.clone())
                            .unwrap_or_else(|| {
                                format!(
                                    "{}#{}",
                                    entry.online_url.trim_end_matches('/'),
                                    chapter
                                )
                            }),
                        last_read: progress_entry.at as i64,
                        read_duration: 0,
                    }]
                })
                .unwrap_or_default();
            let tracking = self
                .tracking
                .links
                .get(&name)
                .map(|link| {
                    let service = link.service;
                    let sync_id = match service {
                        crate::tracking::TrackerService::MyAnimeList => 1,
                        crate::tracking::TrackerService::AniList => 2,
                    };
                    let remote_id = link.remote_id.parse::<i64>().unwrap_or(0);
                    let media_id_int = if remote_id > 0 && remote_id <= i64::from(i32::MAX) {
                        remote_id as i32
                    } else {
                        0
                    };
                    let score = match service {
                        crate::tracking::TrackerService::AniList => link.score as f32 * 10.0,
                        crate::tracking::TrackerService::MyAnimeList => link.score as f32,
                    };
                    vec![TachiyomiTracking {
                        sync_id,
                        library_id: 0,
                        media_id_int,
                        tracking_url: String::new(),
                        title: link.title.clone(),
                        last_chapter_read: link.progress as f32,
                        total_chapters: link
                            .total
                            .unwrap_or(0)
                            .min(i32::MAX as u32) as i32,
                        score,
                        status: tachibk_status_code(service, link.status),
                        started_reading_date: 0,
                        finished_reading_date: 0,
                        private: false,
                        media_id: remote_id,
                    }]
                })
                .unwrap_or_default();
            backup.mangas.push(TachiyomiManga {
                source: source_number,
                url: entry.online_url.clone(),
                title: name,
                author: entry.author.clone(),
                description: entry.description.clone(),
                thumbnail_url: entry.thumbnail.clone(),
                date_added: now,
                chapters,
                tracking,
                favorite: true,
                history,
                ..Default::default()
            });
        }

        for repo in &self.repos {
            backup.extension_stores.push(TachiyomiExtensionStore {
                index_url: repo.index_url.clone(),
                name: repo.name.clone(),
                badge_label: (!repo.badge_label.is_empty()).then(|| repo.badge_label.clone()),
                contact_website: repo.contact_website.clone(),
                signing_key: repo.signing_key.clone(),
                contact_discord: repo.contact_discord.clone(),
                is_legacy: Some(repo.is_legacy),
                extension_list_url: repo.extension_list_url.clone(),
                icon_url: repo.icon_url.clone(),
            });
        }
        backup
    }

    pub(super) fn write_tachibk_backup(&self) -> Result<PathBuf, String> {
        let dir = PathBuf::from(self.backup_dir.trim());
        if dir.to_string_lossy().trim().is_empty() {
            return Err(
                crate::trf!("Yedek klasörü seçin.", "Choose a backup folder.").to_string(),
            );
        }
        let backup = self.build_tachibk_backup();
        let bytes = crate::tachibk::encode(&backup)?;
        fs::create_dir_all(&dir).map_err(|error| {
            crate::trf!(
                "Yedek klasörü oluşturulamadı: {error}",
                "Could not create backup folder: {error}"
            )
            .to_string()
        })?;
        let path = tachibk_path(&dir);
        crate::backup::write_bytes_atomic(&path, &bytes).map_err(|error| {
            crate::trf!(
                "Mihon/Tachiyomi yedeği kaydedilemedi: {error}",
                "Could not save Mihon/Tachiyomi backup: {error}"
            )
            .to_string()
        })?;
        Ok(path)
    }

    pub(super) fn import_tachibk_backup(
        &mut self,
        _ctx: &egui::Context,
        path: &Path,
    ) -> Result<String, String> {
        let bytes = fs::read(path).map_err(|error| {
            crate::trf!(
                "Telefon yedeği okunamadı: {error}",
                "Could not read phone backup: {error}"
            )
            .to_string()
        })?;
        let backup = crate::tachibk::decode(&bytes)?;
        let backup_sources: HashMap<i64, (String, String)> = backup
            .sources
            .iter()
            .map(|source| {
                (
                    source.source_id,
                    (source.name.clone(), source.language.clone()),
                )
            })
            .collect();
        let now = now_ms();
        let mut imported_mangas = 0usize;
        let mut progress_count = 0usize;
        let mut tracking_count = 0usize;
        let mut skipped_tracking = 0usize;
        let mut repo_count = 0usize;
        let mut unresolved = 0usize;
        let mut unresolved_titles: HashSet<String> = HashSet::new();

        for manga in &backup.mangas {
            let title = manga.title.trim().to_string();
            if title.is_empty() || manga.source == 0 {
                // Source 0 is Tachiyomi's device-local source; those files/paths do not exist on
                // this desktop and must not collide with the user's local library entries.
                continue;
            }
            let url = manga.url.trim().to_string();
            let backup_source = backup_sources.get(&manga.source).cloned();
            let resolved = self.apk_source_num_to_online.get(&manga.source).cloned();
            let mut unresolved_source = false;
            let source_id = if let Some(online_id) = resolved {
                online_id
            } else {
                unresolved_source = true;
                format!("tachi:{}", manga.source)
            };
            let installed = self
                .online_sources
                .iter()
                .find(|source| source.id == source_id)
                .map(|source| source.name.clone());
            let source_label = installed.unwrap_or_else(|| {
                backup_source
                    .as_ref()
                    .map(|(name, _)| name.clone())
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| format!("Mihon kaynağı {}", manga.source))
            });
            let author = if !manga.author.trim().is_empty() {
                manga.author.trim().to_string()
            } else {
                manga.artist.trim().to_string()
            };
            let in_library = manga.favorite && !url.is_empty();
            if in_library {
                imported_mangas += 1;
                if unresolved_source && unresolved_titles.insert(title.clone()) {
                    unresolved += 1;
                }
                let latest = manga
                    .chapters
                    .iter()
                    .max_by(|a, b| {
                        a.chapter_number
                            .partial_cmp(&b.chapter_number)
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then_with(|| a.source_order.cmp(&b.source_order))
                    })
                    .map(|chapter| chapter.name.clone())
                    .unwrap_or_default();
                self.online_library.insert(
                    title.clone(),
                    LibraryManga {
                        source_id: source_id.clone(),
                        online_url: url.clone(),
                        author: author.clone(),
                        thumbnail: manga.thumbnail_url.clone(),
                        description: manga.description.clone(),
                        source_label: source_label.clone(),
                        chapter_count: manga.chapters.len(),
                        latest_chapter_seen: latest,
                        new_chapters: Vec::new(),
                    },
                );
            }
            if !url.is_empty() {
                self.history_meta.insert(
                    title.clone(),
                    HistoryManga {
                        source_id: source_id.clone(),
                        online_url: url.clone(),
                        author: author.clone(),
                        thumbnail: manga.thumbnail_url.clone(),
                        description: manga.description.clone(),
                        source_label: source_label.clone(),
                    },
                );
                let cached: Vec<RemoteChapter> = manga
                    .chapters
                    .iter()
                    .filter_map(|chapter| {
                        let name = chapter.name.trim();
                        if name.is_empty() {
                            return None;
                        }
                        let chapter_url = if chapter.url.trim().is_empty() {
                            format!("{}#{}", url.trim_end_matches('/'), name)
                        } else {
                            chapter.url.trim().to_string()
                        };
                        let number_value = if chapter.chapter_number > 0.0 {
                            chapter.chapter_number as f64
                        } else {
                            tachibk_chapter_number(&title, name) as f64
                        };
                        Some(RemoteChapter {
                            url: chapter_url,
                            name: name.to_string(),
                            volume: chapter.volume.clone(),
                            number: chapter.number.clone(),
                            number_value,
                        })
                    })
                    .collect();
                if !cached.is_empty() {
                    self.remote_chapters.insert(title.clone(), cached);
                }
            }

            let history_by_url: HashMap<&str, u64> = manga
                .history
                .iter()
                .filter_map(|item| {
                    let at = normalize_backup_timestamp(item.last_read);
                    (at > 0).then_some((item.url.as_str(), at))
                })
                .collect();
            for chapter in &manga.chapters {
                let name = chapter.name.trim();
                if name.is_empty() {
                    continue;
                }
                let incoming = if chapter.read {
                    Some((0usize, 1usize))
                } else if chapter.last_page_read > 0 {
                    let page = (chapter.last_page_read as usize).min(1_000_000);
                    let total = page.saturating_add(2).max(2);
                    Some((page, total))
                } else {
                    None
                };
                let Some((page, total)) = incoming else {
                    continue;
                };
                let at = history_by_url
                    .get(chapter.url.as_str())
                    .copied()
                    .or_else(|| {
                        let value = normalize_backup_timestamp(chapter.date_fetch);
                        (value > 0).then_some(value)
                    })
                    .unwrap_or(now);
                let entry = ProgressEntry { page, total, at };
                let key = (title.clone(), name.to_string());
                let replace = match self.progress.entries.get(&key) {
                    None => true,
                    Some(old) if progress_is_completed(old) => false,
                    Some(_) if progress_is_completed(&entry) => true,
                    Some(old) => page > old.page || (page == old.page && at > old.at),
                };
                if replace {
                    self.progress.entries.insert(key, entry);
                    progress_count += 1;
                }
            }

            for track in &manga.tracking {
                let service = match track.sync_id {
                    1 => crate::tracking::TrackerService::MyAnimeList,
                    2 => crate::tracking::TrackerService::AniList,
                    _ => {
                        skipped_tracking += 1;
                        continue;
                    }
                };
                let remote_number = if track.media_id != 0 {
                    track.media_id
                } else {
                    i64::from(track.media_id_int)
                };
                if remote_number <= 0 {
                    skipped_tracking += 1;
                    continue;
                }
                let total = if track.total_chapters > 0 {
                    Some(track.total_chapters as u32)
                } else {
                    None
                };
                let progress = track.last_chapter_read.max(0.0).min(u32::MAX as f32) as u32;
                let status = tachibk_tracking_status(service, track.status);
                let score = match service {
                    crate::tracking::TrackerService::AniList => {
                        (track.score / 10.0).round().clamp(0.0, 10.0) as u8
                    }
                    crate::tracking::TrackerService::MyAnimeList => {
                        track.score.round().clamp(0.0, 10.0) as u8
                    }
                };
                self.tracking.links.insert(
                    title.clone(),
                    crate::tracking::TrackLink {
                        service,
                        remote_id: remote_number.to_string(),
                        title: track.title.clone(),
                        total,
                        status,
                        progress,
                        score,
                    },
                );
                tracking_count += 1;
            }
        }

        for store in &backup.extension_stores {
            let index_url = store.index_url.trim();
            if index_url.is_empty()
                || self
                    .repos
                    .iter()
                    .any(|repo| repo.index_url == index_url)
            {
                continue;
            }
            self.repos.push(extensions::ExtensionStore {
                index_url: index_url.to_string(),
                name: if store.name.trim().is_empty() {
                    "Repository".to_string()
                } else {
                    store.name.trim().to_string()
                },
                badge_label: store.badge_label.clone().unwrap_or_default(),
                signing_key: store.signing_key.clone(),
                contact_website: store.contact_website.clone(),
                contact_discord: store.contact_discord.clone(),
                is_legacy: store.is_legacy.unwrap_or(false),
                extension_list_url: store.extension_list_url.clone(),
                icon_url: store.icon_url.clone(),
            });
            repo_count += 1;
        }

        save_online_library(&self.online_library);
        save_history_meta(&self.history_meta);
        save_remote_chapters(&self.remote_chapters);
        if let Some(progress_path) = &self.progress.path {
            if let Err(error) = replace(progress_path, &self.progress.to_text()) {
                return Err(crate::trf!(
                    "Okuma ilerlemesi kaydedilemedi: {error}",
                    "Could not save reading progress: {error}"
                )
                .to_string());
            }
        }
        self.tracking.save();
        if repo_count > 0 {
            extensions::save_repos(&self.repos)?;
            self.catalogs.clear();
            self.repo_errors.clear();
            self.repo_loading.clear();
        }
        self.reader_open = false;
        self.selected_manga = None;
        self.selected_chapter = None;
        self.tracking_dialog_manga = None;
        self.reload_library();

        let mut message = crate::trf!(
            "Telefon yedeği içe aktarıldı: {imported_mangas} manga, {progress_count} bölüm ilerlemesi, {tracking_count} takip bağlantısı, {repo_count} depo eklendi.",
            "Phone backup imported: {imported_mangas} manga, {progress_count} chapter progress entries, {tracking_count} tracking links and {repo_count} repositories added."
        );
        if unresolved > 0 {
            message.push(' ');
            message.push_str(
                &crate::trf!(
                    "Kaynağı yüklü olmayan {unresolved} manga için Ayarlar > Uzantılar bölümünden ilgili eklentiyi kurun; eklenti kurulunca kaynak otomatik eşleşir.",
                    "Install the matching extensions in Settings > Extensions for {unresolved} manga whose sources are not installed; they link automatically once installed."
                ),
            );
        }
        if skipped_tracking > 0 {
            message.push(' ');
            message.push_str(
                &crate::trf!(
                    "Desteklenmeyen {skipped_tracking} takip kaydı atlandı (yalnızca AniList ve MyAnimeList desteklenir).",
                    "Skipped {skipped_tracking} unsupported tracking records (only AniList and MyAnimeList are supported)."
                ),
            );
        }
        Ok(message)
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
            BackupRequest::CreateTachibk => match self.write_tachibk_backup() {
                Ok(path) => {
                    self.backup_file = path.to_string_lossy().into_owned();
                    self.backup_message = Some(crate::trf!(
                        "Mihon/Tachiyomi yedeği oluşturuldu: {}",
                        "Mihon/Tachiyomi backup created: {}",
                        path.display()
                    ));
                    self.backup_error = None;
                }
                Err(error) => {
                    self.backup_message = None;
                    self.backup_error = Some(error);
                }
            },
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
            BackupRequest::ImportTachibk(path) => {
                match self.import_tachibk_backup(ctx, &path) {
                    Ok(message) => {
                        self.backup_message = Some(message);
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

fn push_tachiyomi_source(
    list: &mut Vec<crate::tachibk::TachiyomiSource>,
    id: i64,
    name: &str,
    lang: &str,
) {
    if list.iter().any(|source| source.source_id == id) {
        return;
    }
    let name = if id == 0 {
        "Local source".to_string()
    } else {
        name.trim_end_matches(" [APK]").trim().to_string()
    };
    list.push(crate::tachibk::TachiyomiSource {
        name: if name.is_empty() {
            format!("Source {id}")
        } else {
            name
        },
        source_id: id,
        language: if lang.trim().is_empty() {
            "all".to_string()
        } else {
            lang.trim().to_string()
        },
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tachibk_helpers_map_services_and_timestamps() {
        use crate::tracking::{TrackStatus, TrackerService};
        assert_eq!(
            tachibk_tracking_status(TrackerService::AniList, 5),
            TrackStatus::Planning
        );
        assert_eq!(
            tachibk_tracking_status(TrackerService::MyAnimeList, 6),
            TrackStatus::Planning
        );
        assert_eq!(
            tachibk_tracking_status(TrackerService::AniList, 6),
            TrackStatus::Reading
        );
        assert_eq!(tachibk_tracking_status(TrackerService::MyAnimeList, 3), TrackStatus::Paused);
        assert_eq!(tachibk_status_code(TrackerService::AniList, TrackStatus::Planning), 5);
        assert_eq!(tachibk_status_code(TrackerService::MyAnimeList, TrackStatus::Planning), 6);
        assert_eq!(normalize_backup_timestamp(1_790_856_907), 1_790_856_907_000);
        assert_eq!(normalize_backup_timestamp(1_790_856_907_000), 1_790_856_907_000);
        assert_eq!(normalize_backup_timestamp(0), 0);
        assert_eq!(normalize_backup_timestamp(-5), 0);
        assert_eq!(tachibk_chapter_number("Horimiya", "40. Bölüm"), 40.0);
    }
}
