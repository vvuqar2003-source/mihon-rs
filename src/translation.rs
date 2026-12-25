//! In-process translation service for downloaded chapters (Windows and Linux).
//!
//! Wraps the embedded `comic-translate-core` crate (RT-DETR-v2 detection, PP-OCR
//! recognition, Google/OpenAI/DeepL-bridge translation, AOT-GAN inpainting and
//! outlined text rendering) behind a single background worker thread. Models are
//! loaded lazily on the first translation request, so the normal reader keeps
//! its small idle footprint when translation is not used.

use comic_translate_core::{pipeline::untranslated, Config, Device, Pipeline, TextBlock};
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

/// Identifies one translated page for a given language pair.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TranslationKey {
    pub chapter_path: PathBuf,
    pub page_name: String,
    /// Source language code understood by `comic_translate_core::translate::lang_code`.
    pub source: String,
    /// Target language code.
    pub target: String,
}

pub struct TranslatedPage {
    pub image: image::RgbImage,
}

/// JPEG quality used for persisted translated pages (keeps chapter caches compact).
const TRANSLATION_JPEG_QUALITY: u8 = 90;

/// Flat cache filename for one page inside a chapter translation directory.
pub fn page_cache_filename(page_name: &str) -> String {
    format!("{}.jpg", crate::downloads::encode_name(page_name))
}

fn cache_root_in(data_dir: &Path) -> PathBuf {
    data_dir.join("translations").join("v1")
}

fn cache_root() -> Option<PathBuf> {
    Some(cache_root_in(&crate::app_paths::data_dir()?))
}

fn normalized_root(root: &Path) -> String {
    if cfg!(windows) {
        let mut text = root.to_string_lossy().replace('/', "\\");
        while text.len() > 3 && text.ends_with('\\') {
            text.pop();
        }
        text.to_lowercase()
    } else {
        let mut text = root.to_string_lossy().into_owned();
        while text.len() > 1 && text.ends_with('/') {
            text.pop();
        }
        text
    }
}

/// Stable short identifier for a downloads root so equally named chapters in
/// different folders never share cached translations.
fn root_cache_key(root: &Path) -> String {
    let text = normalized_root(root);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn chapter_cache_dir_in(
    base: &Path,
    chapter_path: &Path,
    source: &str,
    target: &str,
) -> Option<PathBuf> {
    let parent_dir = chapter_path.parent()?;
    let root = parent_dir.parent()?;
    let parent = parent_dir.file_name()?.to_string_lossy();
    let stem = chapter_path.file_stem()?.to_string_lossy();
    let languages = format!(
        "{}-{}",
        crate::downloads::encode_name(source),
        crate::downloads::encode_name(target)
    );
    Some(
        base.join(languages)
            .join(root_cache_key(root))
            .join(parent.as_ref())
            .join(stem.as_ref()),
    )
}

/// Directory holding translated pages for one downloaded chapter and language pair.
pub fn chapter_translation_dir(
    chapter_path: &Path,
    source: &str,
    target: &str,
) -> Option<PathBuf> {
    let base = cache_root()?;
    chapter_cache_dir_in(&base, chapter_path, source, target)
}

pub fn translation_cache_path(key: &TranslationKey) -> Option<PathBuf> {
    Some(
        chapter_translation_dir(&key.chapter_path, &key.source, &key.target)?
            .join(page_cache_filename(&key.page_name)),
    )
}

pub fn load_cached_translated_page(key: &TranslationKey) -> Option<image::RgbImage> {
    let path = translation_cache_path(key)?;
    let bytes = std::fs::read(path).ok()?;
    image::load_from_memory(&bytes)
        .ok()
        .map(|image| image.to_rgb8())
}

/// Persists a translated page as JPEG, writing a temporary file first so the
/// chapter progress scan never sees a partial page as completed.
pub fn save_cached_translated_page(
    key: &TranslationKey,
    image: &image::RgbImage,
) -> Result<(), String> {
    let path = translation_cache_path(key).ok_or_else(|| {
        crate::trf!(
            "Çeviri önbellek yolu oluşturulamadı.",
            "Could not resolve the translation cache path."
        )
        .to_string()
    })?;
    let parent = path.parent().ok_or_else(|| {
        crate::trf!(
            "Çeviri klasörü oluşturulamadı.",
            "Could not resolve the translation folder."
        )
        .to_string()
    })?;
    std::fs::create_dir_all(parent).map_err(|error| {
        crate::trf!(
            "Çeviri klasörü oluşturulamadı: {error}",
            "Could not create the translation folder: {error}"
        )
    })?;
    let temp = path.with_extension("jpg.tmp");
    let encode = (|| -> Result<(), String> {
        let file = std::fs::File::create(&temp).map_err(|error| {
            crate::trf!(
                "Çeviri dosyası yazılamadı: {error}",
                "Could not write the translated page: {error}"
            )
        })?;
        let mut writer = std::io::BufWriter::new(file);
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
            &mut writer,
            TRANSLATION_JPEG_QUALITY,
        );
        encoder
            .encode(
                image.as_raw(),
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgb8,
            )
            .map_err(|error| {
                crate::trf!(
                    "Çeviri görseli kodlanamadı: {error}",
                    "Could not encode the translated page: {error}"
                )
            })?;
        use std::io::Write;
        writer.flush().map_err(|error| {
            crate::trf!(
                "Çeviri dosyası yazılamadı: {error}",
                "Could not write the translated page: {error}"
            )
        })
    })();
    if let Err(error) = encode {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    if path.exists() {
        if let Err(error) = std::fs::remove_file(&path) {
            let _ = std::fs::remove_file(&temp);
            return Err(crate::trf!(
                "Eski çeviri dosyası güncellenemedi: {error}",
                "Could not replace the previous translated page: {error}"
            ));
        }
    }
    std::fs::rename(&temp, &path).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        crate::trf!(
            "Çeviri dosyası kaydedilemedi: {error}",
            "Could not save the translated page: {error}"
        )
    })
}

pub struct TranslationResponse {
    pub id: u64,
    pub key: TranslationKey,
    /// `Ok(None)` means the job was cancelled before a page was saved.
    pub result: Result<Option<TranslatedPage>, String>,
}

struct Job {
    id: u64,
    key: TranslationKey,
    cancel: Arc<AtomicBool>,
}

/// Handle owned by the UI. Dropping it stops the worker after the current page.
pub struct TranslationService {
    jobs: Sender<Job>,
    results: Receiver<TranslationResponse>,
}

/// Languages the bundled OCR models can read. Thai and Vietnamese are missing
/// because the Latin dictionary lacks their letters.
pub const SOURCE_LANGS: &[&str] = &[
    "ja", "ko", "zh-CN", "en", "tr", "es", "fr", "de", "pt", "ru", "id",
];
pub const TARGET_LANGS: &[&str] = &[
    "tr", "en", "ja", "ko", "zh-CN", "es", "fr", "de", "pt", "ru", "ar", "vi", "th", "id",
];

pub fn is_source_lang(code: &str) -> bool {
    SOURCE_LANGS.iter().any(|c| c.eq_ignore_ascii_case(code))
}

pub fn is_target_lang(code: &str) -> bool {
    TARGET_LANGS.iter().any(|c| c.eq_ignore_ascii_case(code))
}

pub fn language_label(code: &str) -> &'static str {
    let en = crate::i18n::is_english();
    match code.to_ascii_lowercase().as_str() {
        "ja" => if en { "Japanese" } else { "Japonca" },
        "ko" => if en { "Korean" } else { "Korece" },
        "zh-cn" | "zh" => if en { "Chinese (Simplified)" } else { "Çince (Basitleştirilmiş)" },
        "zh-tw" => if en { "Chinese (Traditional)" } else { "Çince (Geleneksel)" },
        "en" => if en { "English" } else { "İngilizce" },
        "tr" => if en { "Turkish" } else { "Türkçe" },
        "es" => if en { "Spanish" } else { "İspanyolca" },
        "fr" => if en { "French" } else { "Fransızca" },
        "de" => if en { "German" } else { "Almanca" },
        "pt" => if en { "Portuguese" } else { "Portekizce" },
        "ru" => if en { "Russian" } else { "Rusça" },
        "ar" => if en { "Arabic" } else { "Arapça" },
        "vi" => if en { "Vietnamese" } else { "Vietnamca" },
        "th" => if en { "Thai" } else { "Tayca" },
        "id" => if en { "Indonesian" } else { "Endonezce" },
        _ => "—",
    }
}

/// Name expected by `comic_translate_core::translate::lang_code` for a UI code.
pub fn core_lang_name(code: &str) -> &'static str {
    match code.trim().to_ascii_lowercase().as_str() {
        "ja" => "Japanese",
        "ko" => "Korean",
        "zh-cn" | "zh" | "ch" => "Chinese",
        "zh-tw" => "Traditional Chinese",
        "en" => "English",
        "tr" => "Turkish",
        "es" => "Spanish",
        "fr" => "French",
        "de" => "German",
        "pt" => "Portuguese",
        "ru" => "Russian",
        "ar" => "Arabic",
        "vi" => "Vietnamese",
        "th" => "Thai",
        "id" => "Indonesian",
        _ => "English",
    }
}

/// OCR model + dictionary paths (relative to the bundled `models/` directory)
/// for a source language code or name.
pub fn ocr_rel_paths(source: &str) -> (&'static str, &'static str) {
    let raw = source.trim().to_ascii_lowercase();
    let code = match raw.as_str() {
        "ja" | "ko" | "zh-cn" | "zh-tw" | "zh" | "ch" | "en" | "ru" | "uk" | "be"
        | "bg" | "sr" | "mk" | "tr" | "es" | "fr" | "de" | "pt" | "vi" | "th" | "id"
        | "ar" => raw,
        _ => comic_translate_core::translate::lang_code(source).to_ascii_lowercase(),
    };
    match code.as_str() {
        "en" => (
            "ocr/ppocr-v5-onnx/en_PP-OCRv5_rec_mobile_infer.onnx",
            "ocr/ppocr-v5-onnx/ppocrv5_en_dict.txt",
        ),
        "ko" => (
            "ocr/ppocr-v5-onnx/korean_PP-OCRv5_rec_mobile_infer.onnx",
            "ocr/ppocr-v5-onnx/ppocrv5_korean_dict.txt",
        ),
        "ru" | "uk" | "be" | "bg" | "sr" | "mk" => (
            "ocr/ppocr-v5-onnx/eslav_PP-OCRv5_rec_mobile_infer.onnx",
            "ocr/ppocr-v5-onnx/ppocrv5_eslav_dict.txt",
        ),
        "ja" | "zh-cn" | "zh-tw" | "zh" | "ch" => (
            "ocr/ppocr-v6-onnx/PP-OCRv6_small_rec.onnx",
            "ocr/ppocr-v6-onnx/PP-OCRv6_small_rec.txt",
        ),
        _ => (
            "ocr/ppocr-v5-onnx/latin_PP-OCRv5_rec_mobile_infer.onnx",
            "ocr/ppocr-v5-onnx/ppocrv5_latin_dict.txt",
        ),
    }
}

fn has_models(dir: &Path) -> bool {
    dir.join("detection/detector-v4-s_int8.onnx").is_file()
        && dir.join("inpainting/aot.onnx").is_file()
}

/// Finds the `models/` folder: environment override, next to the executable,
/// project root next to a Cargo `target/<profile>` tree, working directory, or
/// the source manifest directory (development copy).
pub fn models_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for var in ["MIKEYOMI_MODELS_DIR", "MIKEYOMI_TRANSLATE_MODELS"] {
        if let Some(value) = std::env::var_os(var) {
            if !value.is_empty() {
                candidates.push(PathBuf::from(value));
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("models"));
            // target/debug/mikeyomi.exe or target/release/mikeyomi.exe -> repo/models
            if let Some(root) = dir.parent().and_then(Path::parent) {
                candidates.push(root.join("models"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("models"));
    }
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("models"));
    candidates.into_iter().find(|dir| has_models(dir))
}

pub fn build_config(source: &str, target: &str) -> Result<Config, String> {
    let models = models_dir().ok_or_else(|| {
        "Çeviri modelleri bulunamadı (models/ klasörü uygulamanın yanında olmalı).".to_string()
    })?;
    let detector = models.join("detection/detector-v4-s_int8.onnx");
    let inpainting = models.join("inpainting/aot.onnx");
    if !detector.is_file() || !inpainting.is_file() {
        return Err(format!(
            "Çeviri modelleri eksik: {}",
            models.display()
        ));
    }
    let (ocr_rel, dict_rel) = ocr_rel_paths(source);
    let ocr_model = models.join(ocr_rel);
    let ocr_dict = models.join(dict_rel);
    if !ocr_model.is_file() || !ocr_dict.is_file() {
        return Err(format!(
            "OCR modeli bulunamadı ({}): {}",
            language_label(source),
            ocr_model.display()
        ));
    }
    let device = std::env::var("MIKEYOMI_TRANSLATE_DEVICE")
        .map(|value| Device::parse(&value))
        .unwrap_or(Device::Auto);
    Ok(Config {
        detector_model: detector.to_string_lossy().into_owned(),
        inpainting_model: inpainting.to_string_lossy().into_owned(),
        ocr_model: ocr_model.to_string_lossy().into_owned(),
        ocr_dict: ocr_dict.to_string_lossy().into_owned(),
        source_lang: core_lang_name(source).to_string(),
        target_lang: core_lang_name(target).to_string(),
        endpoint: std::env::var("MIKEYOMI_TRANSLATE_ENDPOINT")
            .ok()
            .filter(|value| !value.trim().is_empty()),
        api_key: std::env::var("MIKEYOMI_TRANSLATE_API_KEY").unwrap_or_default(),
        model: std::env::var("MIKEYOMI_TRANSLATE_MODEL")
            .unwrap_or_else(|_| "google-translate".to_string()),
        min_font: 9.0,
        max_font: 40.0,
        outline: true,
        inpaint: true,
        device,
        // Pages are translated individually; the webtoon flag only controls
        // detector slicing inside the core pipeline.
        webtoon: false,
        verbose: std::env::var_os("MIKEYOMI_TRANSLATE_VERBOSE").is_some(),
        progress: None,
    })
}

fn remove_chapter_cache_in(base: &Path, chapter_path: &Path) -> Result<(), String> {
    let Ok(languages) = std::fs::read_dir(base) else {
        return Ok(());
    };
    let Some(parent_dir) = chapter_path.parent() else {
        return Ok(());
    };
    let Some(root) = parent_dir.parent() else {
        return Ok(());
    };
    let Some(parent) = parent_dir.file_name() else {
        return Ok(());
    };
    let Some(stem) = chapter_path.file_stem() else {
        return Ok(());
    };
    let root_key = root_cache_key(root);
    for language in languages.flatten() {
        let dir = language.path().join(&root_key).join(parent).join(stem);
        if dir.is_dir() {
            std::fs::remove_dir_all(&dir).map_err(|error| {
                crate::trf!(
                    "Çeviri silinemedi: {error}",
                    "Could not delete translations: {error}"
                )
            })?;
        }
    }
    Ok(())
}

/// Remove cached translations for a chapter across all language pairs.
pub fn remove_chapter_cache(chapter_path: &Path) -> Result<(), String> {
    let Some(base) = cache_root() else {
        return Ok(());
    };
    remove_chapter_cache_in(&base, chapter_path)
}

fn remove_series_cache_in(base: &Path, root: &Path, manga: &str) -> Result<(), String> {
    let Ok(languages) = std::fs::read_dir(base) else {
        return Ok(());
    };
    let root_key = root_cache_key(root);
    let manga_dir = crate::downloads::encode_name(manga);
    for language in languages.flatten() {
        let dir = language.path().join(&root_key).join(&manga_dir);
        if dir.is_dir() {
            std::fs::remove_dir_all(&dir).map_err(|error| {
                crate::trf!(
                    "Çeviri silinemedi: {error}",
                    "Could not delete translations: {error}"
                )
            })?;
        }
    }
    Ok(())
}

/// Remove cached translations for every chapter of a manga in one downloads folder.
pub fn remove_series_cache(root: &Path, manga: &str) -> Result<(), String> {
    let Some(base) = cache_root() else {
        return Ok(());
    };
    remove_series_cache_in(&base, root, manga)
}

fn merge_move_dir(src: &Path, dst: &Path) -> Result<(), String> {
    if src == dst {
        return Ok(());
    }
    if !dst.exists() {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        if std::fs::rename(src, dst).is_ok() {
            return Ok(());
        }
    }
    if !src.is_dir() {
        return Ok(());
    }
    let entries = std::fs::read_dir(src).map_err(|error| error.to_string())?;
    for entry in entries.flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let is_dir = entry
            .file_type()
            .map(|kind| kind.is_dir())
            .unwrap_or(false);
        if is_dir {
            merge_move_dir(&from, &to)?;
        } else if !to.exists() {
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            if std::fs::rename(&from, &to).is_err() {
                std::fs::copy(&from, &to).map_err(|error| error.to_string())?;
                let _ = std::fs::remove_file(&from);
            }
        } else {
            // Destination already holds a valid translation for the same chapter page.
            let _ = std::fs::remove_file(&from);
        }
    }
    let _ = std::fs::remove_dir(src);
    Ok(())
}

fn migrate_root_cache_in(base: &Path, old_root: &Path, new_root: &Path) -> Result<(), String> {
    let old_key = root_cache_key(old_root);
    let new_key = root_cache_key(new_root);
    if old_key == new_key {
        return Ok(());
    }
    let Ok(languages) = std::fs::read_dir(base) else {
        return Ok(());
    };
    for language in languages.flatten() {
        let old_dir = language.path().join(&old_key);
        if old_dir.is_dir() {
            merge_move_dir(&old_dir, &language.path().join(&new_key))?;
        }
    }
    Ok(())
}

/// Re-homes cached translations after the downloads folder was moved so saved
/// pages follow their chapters into the new folder.
pub fn migrate_root_cache(old_root: &Path, new_root: &Path) -> Result<(), String> {
    let Some(base) = cache_root() else {
        return Ok(());
    };
    migrate_root_cache_in(&base, old_root, new_root)
}

/// Opaque page pixels. Transparent areas become white, as the reader shows them.
fn flatten_page(decoded: image::DynamicImage) -> image::RgbImage {
    if !decoded.color().has_alpha() {
        return decoded.into_rgb8();
    }
    let rgba = decoded.into_rgba8();
    image::RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, alpha] = rgba.get_pixel(x, y).0;
        let alpha = u32::from(alpha);
        let flatten =
            |channel: u8| ((u32::from(channel) * alpha + 255 * (255 - alpha)) / 255) as u8;
        image::Rgb([flatten(r), flatten(g), flatten(b)])
    })
}

/// The original text is already erased, so a page with a missing translation
/// would keep an empty bubble if it were saved.
fn check_translated(blocks: &[TextBlock]) -> Result<(), String> {
    match untranslated(blocks) {
        0 => Ok(()),
        missing => Err(crate::trf!(
            "Sayfadaki {missing} metin için çeviri alınamadı. Tekrar deneyin.",
            "No translation was returned for {missing} text(s) on this page. Try again."
        )),
    }
}

fn translate_page(
    pipeline: &mut Option<(String, String, Pipeline)>,
    key: &TranslationKey,
    cancel: &AtomicBool,
) -> Result<Option<TranslatedPage>, String> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    if let Some(image) = load_cached_translated_page(key) {
        return Ok(Some(TranslatedPage { image }));
    }
    let same_pair = matches!(
        pipeline,
        Some((source, target, _)) if source == &key.source && target == &key.target
    );
    if !same_pair {
        let cfg = build_config(&key.source, &key.target)?;
        match Pipeline::new(cfg) {
            Ok(pipe) => {
                *pipeline = Some((key.source.clone(), key.target.clone(), pipe));
            }
            Err(error) => {
                *pipeline = None;
                return Err(format!("Çeviri motoru yüklenemedi: {error}"));
            }
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let bytes = crate::local::read_page(&key.chapter_path, &key.page_name)?;
    let decoded = image::load_from_memory(&bytes)
        .map_err(|error| crate::trf!("Sayfa görseli çözülemedi: {error}", "Could not decode page image: {error}"))?;
    let rgb = flatten_page(decoded);
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let (_, _, pipe) = pipeline.as_mut().expect("pipeline initialized");
    let out = pipe.analyze(rgb, cancel);
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let out = out.map_err(|error| {
        crate::trf!(
            "Sayfa çevrilemedi: {error}",
            "Could not translate the page: {error}"
        )
    })?;
    check_translated(&out.blocks)?;
    let text_found = out.blocks.iter().any(|block| !block.text.trim().is_empty());
    let image = if text_found {
        pipe.render(&out.background, &out.blocks)
    } else {
        out.background
    };
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    save_cached_translated_page(key, &image)?;
    Ok(Some(TranslatedPage { image }))
}

impl TranslationService {
    /// Starts the lazy translation workers. No model is loaded until `submit`.
    /// Two workers let read-ahead pages and batch chapters use the GPU in parallel.
    pub fn new(ctx: egui::Context) -> Self {
        const WORKERS: usize = 2;
        let (job_tx, job_rx) = mpsc::channel::<Job>();
        let (result_tx, result_rx) = mpsc::channel::<TranslationResponse>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        for _ in 0..WORKERS {
            let job_rx = Arc::clone(&job_rx);
            let result_tx = result_tx.clone();
            let ctx = ctx.clone();
            thread::spawn(move || {
                let mut pipeline: Option<(String, String, Pipeline)> = None;
                loop {
                    // The receiver lock is held only while taking the next job, so
                    // both workers can translate different pages concurrently.
                    let job = match job_rx.lock() {
                        Ok(receiver) => receiver.recv(),
                        Err(_) => break,
                    };
                    let Ok(job) = job else { break };
                    let result = translate_page(&mut pipeline, &job.key, &job.cancel);
                    let _ = result_tx.send(TranslationResponse {
                        id: job.id,
                        key: job.key,
                        result,
                    });
                    ctx.request_repaint();
                }
            });
        }
        Self {
            jobs: job_tx,
            results: result_rx,
        }
    }

    /// Queues a page for translation. Returns a cancellation flag, or `None`
    /// if the worker pool stopped.
    pub fn submit(&self, id: u64, key: TranslationKey) -> Option<Arc<AtomicBool>> {
        let cancel = Arc::new(AtomicBool::new(false));
        self.jobs
            .send(Job {
                id,
                key,
                cancel: cancel.clone(),
            })
            .ok()?;
        Some(cancel)
    }

    pub fn try_recv(&self) -> Option<TranslationResponse> {
        self.results.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_source_languages_to_ocr_models() {
        assert!(ocr_rel_paths("ja").0.contains("PP-OCRv6"));
        assert!(ocr_rel_paths("Japanese").0.contains("PP-OCRv6"));
        assert!(ocr_rel_paths("zh-CN").0.contains("PP-OCRv6"));
        assert!(ocr_rel_paths("en").0.contains("en_PP-OCRv5"));
        assert!(ocr_rel_paths("ko").0.contains("korean_PP-OCRv5"));
        for cyr in ["ru", "uk", "bg", "sr"] {
            assert!(ocr_rel_paths(cyr).0.contains("eslav_PP-OCRv5"));
        }
        assert!(ocr_rel_paths("tr").0.contains("latin_PP-OCRv5"));
        assert!(ocr_rel_paths("es").0.contains("latin_PP-OCRv5"));
        assert_eq!(core_lang_name("tr"), "Turkish");
        assert_eq!(core_lang_name("zh-CN"), "Chinese");
    }

    #[test]
    fn language_lists_and_labels_cover_defaults() {
        assert!(is_source_lang("ja"));
        assert!(is_source_lang("tr"));
        assert!(!is_source_lang("xx"));
        for unreadable in ["th", "vi"] {
            assert!(!is_source_lang(unreadable));
            assert!(is_target_lang(unreadable));
        }
        assert!(is_target_lang("tr"));
        assert!(is_target_lang("en"));
        assert!(!is_target_lang("xx"));
        assert!(!language_label("ja").is_empty());
    }

    #[test]
    fn saved_unreadable_source_languages_fall_back_to_the_default() {
        for (saved, expected) in [("th", "ja"), ("vi", "ja"), ("ko", "ko"), ("zh-CN", "zh-CN")] {
            let settings = crate::settings::AppSettings::from_text(&format!(
                "translate_source={saved}\ntranslate_target=th\n"
            ));
            assert_eq!(settings.translation_source, expected);
            assert_eq!(settings.translation_target, "th");
        }
    }

    #[test]
    fn pages_with_an_untranslated_block_are_rejected() {
        use comic_translate_core::types::TextClass;
        let mut blocks = vec![TextBlock::new([0, 0, 9, 9], TextClass::TextFree, None); 2];
        for block in &mut blocks {
            block.text = "text".into();
        }
        blocks[0].translation = "metin".into();
        assert!(check_translated(&blocks).unwrap_err().contains('1'));
        blocks[1].translation = "metin".into();
        assert_eq!(check_translated(&blocks), Ok(()));
    }

    #[test]
    fn transparent_pages_are_flattened_onto_white() {
        let page = image::RgbaImage::from_fn(3, 1, |x, _| {
            image::Rgba([0, 0, 0, [0, 128, 255][x as usize]])
        });
        let flat = flatten_page(image::DynamicImage::ImageRgba8(page));
        assert_eq!(flat.as_raw(), &[255, 255, 255, 127, 127, 127, 0, 0, 0]);
    }

    #[test]
    fn cache_filenames_are_flat_and_use_jpeg() {
        let name = page_cache_filename("folder/sub/001.webp");
        assert!(!name.contains('/') && !name.contains('\\'));
        assert!(name.ends_with(".jpg"));
    }

    #[test]
    fn cache_directories_are_scoped_per_download_root() {
        let base = std::env::temp_dir().join(format!(
            "mikeyomi-translation-roots-{}",
            std::process::id()
        ));
        let root_a = Path::new("books-a").join("Shelf");
        let root_b = Path::new("books-b").join("Shelf");
        let a = root_a.join("Manga").join("Ch 1.cbz");
        let b = root_b.join("Manga").join("Ch 1.cbz");
        let dir_a = chapter_cache_dir_in(&base, &a, "ja", "tr").unwrap();
        let dir_b = chapter_cache_dir_in(&base, &b, "ja", "tr").unwrap();
        assert_ne!(dir_a, dir_b);
        assert!(dir_a.starts_with(&base));
        assert_eq!(dir_a.file_name().unwrap(), "Ch 1");
        assert_eq!(dir_a.parent().unwrap().file_name().unwrap(), "Manga");
        let same = root_a.join("Manga").join("Ch 1.cbz");
        assert_eq!(chapter_cache_dir_in(&base, &same, "ja", "tr").unwrap(), dir_a);
        #[cfg(windows)]
        {
            let c = Path::new("BOOKS-A").join("shelf").join("Manga").join("Ch 1.cbz");
            assert_eq!(chapter_cache_dir_in(&base, &c, "ja", "tr").unwrap(), dir_a);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn removes_chapter_series_and_migrates_root_caches() {
        let base = std::env::temp_dir().join(format!(
            "mikeyomi-translation-cache-{}",
            std::process::id()
        ));
        let old_root = Path::new("manga-root");
        let new_root = Path::new("library-root");
        let chapter = old_root.join("Title").join("Ch 1.cbz");
        let other = Path::new("other-root").join("Title").join("Ch 1.cbz");
        let dir_a = chapter_cache_dir_in(&base, &chapter, "ja", "tr").unwrap();
        let dir_b = chapter_cache_dir_in(&base, &other, "ja", "tr").unwrap();
        let dir_series =
            chapter_cache_dir_in(&base, &old_root.join("Title").join("Ch 2.cbz"), "ja", "tr")
                .unwrap();
        for dir in [&dir_a, &dir_b, &dir_series] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("001.jpg"), b"page").unwrap();
        }
        migrate_root_cache_in(&base, old_root, new_root).unwrap();
        assert!(!dir_a.exists());
        assert!(!dir_series.exists());
        assert!(dir_b.join("001.jpg").is_file());
        let moved = chapter_cache_dir_in(
            &base,
            &new_root.join("Title").join("Ch 1.cbz"),
            "ja",
            "tr",
        )
        .unwrap();
        assert_eq!(std::fs::read(moved.join("001.jpg")).unwrap(), b"page");
        let extra_old = chapter_cache_dir_in(
            &base,
            &old_root.join("Title").join("Ch 3.cbz"),
            "ja",
            "tr",
        )
        .unwrap();
        std::fs::create_dir_all(&extra_old).unwrap();
        std::fs::write(extra_old.join("002.jpg"), b"new").unwrap();
        let existing = chapter_cache_dir_in(
            &base,
            &new_root.join("Title").join("Ch 3.cbz"),
            "ja",
            "tr",
        )
        .unwrap();
        std::fs::create_dir_all(&existing).unwrap();
        std::fs::write(existing.join("001.jpg"), b"keep").unwrap();
        migrate_root_cache_in(&base, old_root, new_root).unwrap();
        assert_eq!(std::fs::read(existing.join("001.jpg")).unwrap(), b"keep");
        assert_eq!(std::fs::read(existing.join("002.jpg")).unwrap(), b"new");
        remove_chapter_cache_in(&base, &new_root.join("Title").join("Ch 1.cbz")).unwrap();
        assert!(!moved.exists());
        assert_eq!(std::fs::read(existing.join("002.jpg")).unwrap(), b"new");
        remove_series_cache_in(&base, new_root, "Title").unwrap();
        assert!(!existing.exists());
        assert!(dir_b.join("001.jpg").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }
}
