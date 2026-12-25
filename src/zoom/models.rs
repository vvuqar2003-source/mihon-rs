use eframe::egui;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};

/// Default GitHub Releases URL hosting the zoom ONNX models.
/// Override via the "Model release URL" setting in Speech Bubble / Panel Zooming
/// or the `MIKEYOMI_ZOOM_MODELS_URL` environment variable.
pub const DEFAULT_BASE_URL: &str =
    "https://github.com/vvuqar2003-source/mikeyomi/releases/download/zoom-models-v1";

pub struct ModelSpec {
    pub file: &'static str,
    pub label_en: &'static str,
    pub label_tr: &'static str,
    pub role_en: &'static str,
    pub role_tr: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
}

pub const MODELS: &[ModelSpec] = &[
    ModelSpec {
        file: "chika.onnx",
        label_en: "Panel Detector (chika)",
        label_tr: "Panel Algılayıcı (chika)",
        role_en: "Panel zoom + reading order context (640px)",
        role_tr: "Panel yakınlaştırma + okuma sırası (640px)",
        size_bytes: 9_754_240,
        sha256: "8c4c0b4cff7be110ef9369b4053014b3267ec2417444ef6df6ac1605f1bc1c65",
    },
    ModelSpec {
        file: "manga109.onnx",
        label_en: "Bubble Cutout (manga109)",
        label_tr: "Balon Kesim (manga109)",
        role_en: "Exact bubble silhouette masks (1600px)",
        role_tr: "Hassas balon silüet maskeleri (1600px)",
        size_bytes: 12_509_314,
        sha256: "760146a01c3e9f547bc271751bedacd30ae973bfa043dd7761069be7ae0b1336",
    },
    ModelSpec {
        file: "ogkalu.onnx",
        label_en: "Bubble Card (ogkalu)",
        label_tr: "Balon Kart (ogkalu)",
        role_en: "Cross-style bubble bounding boxes (1024px)",
        role_tr: "Stil bağımsız balon kutuları (1024px)",
        size_bytes: 103_861_919,
        sha256: "e34477d3aa65a0b115faf753f080a602f02bcabd89d67d6acbc2ca3042ca29b7",
    },
];

pub fn resolve_base_url(custom: &str) -> String {
    let trimmed = custom.trim();
    if !trimmed.is_empty() {
        return trimmed.trim_end_matches('/').to_string();
    }
    if let Ok(env_url) = std::env::var("MIKEYOMI_ZOOM_MODELS_URL") {
        let env_trimmed = env_url.trim();
        if !env_trimmed.is_empty() {
            return env_trimmed.trim_end_matches('/').to_string();
        }
    }
    DEFAULT_BASE_URL.to_string()
}

pub fn model_url(base_url: &str, file: &str) -> String {
    format!("{}/{file}", resolve_base_url(base_url))
}

/// Directory where in-app downloaded zoom models are stored.
pub fn storage_dir() -> Option<PathBuf> {
    crate::app_paths::data_dir().map(|dir| dir.join("models").join("zoom"))
}

/// Finds an installed zoom model, checking:
/// 1. `MIKEYOMI_ZOOM_MODELS/<file>`
/// 2. `<exe>/models/zoom/<file>` (local/bundled override)
/// 3. `<data_dir>/models/zoom/<file>` (in-app GitHub downloads)
pub fn find_model(file: &str) -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("MIKEYOMI_ZOOM_MODELS") {
        let candidate = PathBuf::from(dir).join(file);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let candidate = exe.with_file_name("models").join("zoom").join(file);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    storage_dir()
        .map(|dir| dir.join(file))
        .filter(|path| path.is_file())
}

/// Returns true if the file exists in the user-managed download folder (deletable in UI).
pub fn is_downloaded(file: &str) -> bool {
    storage_dir()
        .map(|dir| dir.join(file).is_file())
        .unwrap_or(false)
}

pub fn missing_message(file: &str) -> String {
    if crate::i18n::is_english() {
        format!(
            "Missing zoom model: {file}. Open Settings -> Speech Bubble / Panel Zooming to download from GitHub."
        )
    } else {
        format!(
            "Yakınlaştırma modeli eksik: {file}. İndirmek için Ayarlar -> Konuşma Balonu / Panel Yakınlaştırma bölümünü açın."
        )
    }
}

pub fn format_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn download_one(
    ctx: &egui::Context,
    url: &str,
    spec: &'static ModelSpec,
    dest_dir: &PathBuf,
    verify_sha256: bool,
    downloaded: &AtomicU64,
    total: &AtomicU64,
    cancel: &AtomicBool,
) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(format!("Unsupported model URL: {url}"));
    }
    fs::create_dir_all(dest_dir)
        .map_err(|e| format!("Could not create {}: {e}", dest_dir.display()))?;
    let final_path = dest_dir.join(spec.file);
    let part_path = dest_dir.join(format!("{}.part", spec.file));

    let agent = crate::extensions::agent()?;
    let response = match agent.get(url).call() {
        Ok(resp) => resp,
        Err(ureq::Error::Status(code, _)) => {
            return Err(format!("HTTP {code} while downloading {}", spec.file));
        }
        Err(ureq::Error::Transport(err)) => {
            return Err(format!("Network error downloading {}: {err}", spec.file));
        }
    };
    let content_len = response
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(spec.size_bytes);
    total.store(content_len, Ordering::Relaxed);
    downloaded.store(0, Ordering::Relaxed);

    let mut reader = response.into_reader();
    let mut file = File::create(&part_path)
        .map_err(|e| format!("Could not write {}: {e}", part_path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut written: u64 = 0;
    let mut since_repaint: u64 = 0;

    let copy_result: Result<(), String> = loop {
        if cancel.load(Ordering::Relaxed) {
            break Err("Download cancelled.".to_string());
        }
        match reader.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                if let Err(e) = file.write_all(&buf[..n]) {
                    break Err(format!("Write failed for {}: {e}", spec.file));
                }
                hasher.update(&buf[..n]);
                written += n as u64;
                since_repaint += n as u64;
                downloaded.store(written, Ordering::Relaxed);
                if since_repaint >= 128 * 1024 {
                    since_repaint = 0;
                    ctx.request_repaint();
                }
            }
            Err(e) => break Err(format!("Read failed for {}: {e}", spec.file)),
        }
    };

    if let Err(err) = copy_result {
        drop(file);
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }
    if let Err(e) = file.flush() {
        drop(file);
        let _ = fs::remove_file(&part_path);
        return Err(format!("Flush failed for {}: {e}", spec.file));
    }
    drop(file);

    if written < 1024 {
        let _ = fs::remove_file(&part_path);
        return Err(format!("Downloaded file for {} is unexpectedly small.", spec.file));
    }
    if verify_sha256 {
        let digest = hex_encode(&hasher.finalize());
        if digest != spec.sha256 {
            let _ = fs::remove_file(&part_path);
            return Err(format!(
                "Checksum mismatch for {} (expected {}..., got {}...).",
                spec.file,
                &spec.sha256[..8],
                &digest[..8]
            ));
        }
    }

    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&part_path, &final_path).map_err(|e| {
        let _ = fs::remove_file(&part_path);
        format!("Could not save {}: {e}", final_path.display())
    })?;
    ctx.request_repaint();
    Ok(())
}

struct ActiveJob {
    current_file: Arc<std::sync::Mutex<String>>,
    downloaded: Arc<AtomicU64>,
    total: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<Result<usize, String>>,
}

#[derive(Default)]
pub(crate) struct Downloader {
    job: Option<ActiveJob>,
    pub status: Option<String>,
    pub is_error: bool,
}

impl Downloader {
    pub fn is_downloading(&self) -> bool {
        self.job.is_some()
    }

    pub fn current_progress(&self) -> Option<(String, u64, u64)> {
        let job = self.job.as_ref()?;
        let file = job.current_file.lock().ok()?.clone();
        let done = job.downloaded.load(Ordering::Relaxed);
        let total = job.total.load(Ordering::Relaxed);
        Some((file, done, total))
    }

    pub fn cancel(&mut self) {
        if let Some(job) = &self.job {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Polls background download completion. Returns `true` when models changed on disk.
    pub fn poll(&mut self) -> bool {
        let Some(job) = &self.job else {
            return false;
        };
        match job.rx.try_recv() {
            Ok(Ok(count)) => {
                self.job = None;
                self.is_error = false;
                self.status = Some(if crate::i18n::is_english() {
                    format!("Downloaded {count} model(s).")
                } else {
                    format!("{count} model indirildi.")
                });
                true
            }
            Ok(Err(err)) => {
                self.job = None;
                self.is_error = true;
                self.status = Some(err);
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.job = None;
                self.is_error = true;
                self.status = Some("Download worker stopped unexpectedly.".to_string());
                false
            }
        }
    }

    pub fn start(
        &mut self,
        ctx: &egui::Context,
        base_url: &str,
        specs: Vec<&'static ModelSpec>,
    ) {
        if self.job.is_some() || specs.is_empty() {
            return;
        }
        let Some(dest_dir) = storage_dir() else {
            self.is_error = true;
            self.status = Some("Could not determine local app data directory.".to_string());
            return;
        };
        let resolved_base = resolve_base_url(base_url);
        let verify_sha256 = resolved_base == DEFAULT_BASE_URL;
        let current_file = Arc::new(std::sync::Mutex::new(specs[0].file.to_string()));
        let downloaded = Arc::new(AtomicU64::new(0));
        let total = Arc::new(AtomicU64::new(specs[0].size_bytes));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();

        let thread_file = current_file.clone();
        let thread_done = downloaded.clone();
        let thread_total = total.clone();
        let thread_cancel = cancel.clone();
        let thread_ctx = ctx.clone();

        self.status = None;
        self.is_error = false;
        self.job = Some(ActiveJob {
            current_file,
            downloaded,
            total,
            cancel,
            rx,
        });

        std::thread::spawn(move || {
            let mut count = 0usize;
            for spec in specs {
                if let Ok(mut name) = thread_file.lock() {
                    *name = spec.file.to_string();
                }
                let url = model_url(&resolved_base, spec.file);
                if let Err(err) = download_one(
                    &thread_ctx,
                    &url,
                    spec,
                    &dest_dir,
                    verify_sha256,
                    &thread_done,
                    &thread_total,
                    &thread_cancel,
                ) {
                    let _ = tx.send(Err(err));
                    thread_ctx.request_repaint();
                    return;
                }
                count += 1;
            }
            let _ = tx.send(Ok(count));
            thread_ctx.request_repaint();
        });
    }

    pub fn delete(&mut self, spec: &ModelSpec) -> bool {
        let Some(dir) = storage_dir() else {
            return false;
        };
        let path = dir.join(spec.file);
        if !path.is_file() {
            return false;
        }
        match fs::remove_file(&path) {
            Ok(()) => {
                self.is_error = false;
                self.status = Some(if crate::i18n::is_english() {
                    format!("Removed {}.", spec.file)
                } else {
                    format!("{} silindi.", spec.file)
                });
                true
            }
            Err(e) => {
                self.is_error = true;
                self.status = Some(format!("Could not remove {}: {e}", spec.file));
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_url_trims_trailing_slash() {
        assert_eq!(
            model_url("https://example.com/releases/", "chika.onnx"),
            "https://example.com/releases/chika.onnx"
        );
        assert_eq!(
            resolve_base_url("   "),
            std::env::var("MIKEYOMI_ZOOM_MODELS_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.trim().trim_end_matches('/').to_string())
                .unwrap_or_else(|| DEFAULT_BASE_URL.to_string())
        );
    }

    #[test]
    fn sha256_hex_matches_known_vector() {
        let mut h = Sha256::new();
        h.update(b"abc");
        assert_eq!(
            hex_encode(&h.finalize()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
