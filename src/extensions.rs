//! Rust port of Mikeyomi's extension repository and extension catalog layer:
//! `ExtensionStoreService.kt`, `NetworkExtensionStore.kt`, `NetworkLegacyExtension.kt`,
//! `NetworkLegacyExtensionRepo.kt` and the persistence parts of `ExtensionStoreRepositoryImpl.kt`.
//! Adapted from @@UPSTREAM_MIKEYOMI_URL@@ (Apache-2.0).

use crate::saved_file;
use serde_json::Value;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DEFAULT_REPO_URL: &str =
    "https://raw.githubusercontent.com/keiyoushi/extensions/repo/index.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentWarning {
    Safe,
    Mixed,
    Nsfw,
}

impl ContentWarning {
    pub fn label(self) -> &'static str {
        match self {
            ContentWarning::Safe => "safe",
            ContentWarning::Mixed => "mixed",
            ContentWarning::Nsfw => "NSFW",
        }
    }

    pub fn is_nsfw(self) -> bool {
        matches!(self, ContentWarning::Nsfw)
    }
}

#[derive(Debug, Clone)]
pub struct AvailableSource {
    pub id: i64,
    pub name: String,
    pub lang: String,
    pub base_url: String,
}

/// Port of `Extension.Available` (the catalog entry shown for install/update).
#[derive(Debug, Clone)]
pub struct AvailableExtension {
    pub name: String,
    pub pkg_name: String,
    pub apk_url: String,
    /// Plain JVM jar artifact (same extension classes); used by the PC bridge to actually run it.
    pub jar_url: Option<String>,
    pub icon_url: Option<String>,
    pub lib_version: f64,
    pub version_code: i64,
    pub version_name: String,
    pub lang: String,
    pub content_warning: ContentWarning,
    pub sources: Vec<AvailableSource>,
    pub store_name: String,
}

impl AvailableExtension {
    /// Repository entries can group several language-specific sources under "all".
    pub fn languages(&self) -> impl Iterator<Item = &str> {
        self.sources.iter().map(|source| source.lang.trim())
            .filter(|lang| !lang.is_empty())
            .chain(self.sources.is_empty().then_some(self.lang.trim()))
    }

    pub fn supports_language(&self, code: &str) -> bool {
        self.languages().any(|lang| lang.eq_ignore_ascii_case(code))
    }
}

/// Port of the domain `ExtensionStore`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionStore {
    pub index_url: String,
    pub name: String,
    pub badge_label: String,
    pub signing_key: String,
    pub contact_website: String,
    pub contact_discord: Option<String>,
    pub is_legacy: bool,
    pub extension_list_url: Option<String>,
    pub icon_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct InstalledExtension {
    pub pkg_name: String,
    pub version_code: i64,
    pub version_name: String,
    pub name: String,
    pub apk_path: PathBuf,
    pub installed_at: u64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn config_dir() -> PathBuf {
    crate::app_paths::data_dir().unwrap_or_else(|| PathBuf::from("."))
}

pub fn extensions_dir() -> PathBuf {
    config_dir().join("extensions")
}

fn repos_file() -> PathBuf {
    config_dir().join("repos.tsv")
}

fn clean_field(value: &str) -> String {
    value.replace(['\t', '\n', '\r'], " ")
}

/// Trims the URL, adds https:// when the scheme is missing and points `index.pb` URLs at the
/// repository root so the JSON index can be resolved.
pub fn normalize_repo_url(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let with_scheme = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    // GitHub's /raw/ URLs redirect to raw.githubusercontent.com; fetch the raw host directly.
    if let Some(rest) = with_scheme.strip_prefix("https://github.com/") {
        let parts: Vec<&str> = rest.splitn(5, '/').collect();
        if parts.len() == 5 && parts[2] == "raw" {
            return format!(
                "https://raw.githubusercontent.com/{}/{}/{}/{}",
                parts[0], parts[1], parts[3], parts[4]
            );
        }
    }
    with_scheme
}

pub(crate) fn agent() -> Result<ureq::Agent, String> {
    // One shared agent keeps TLS connections alive (and avoids repeated handshakes per request).
    // ureq's native-tls feature is opt-in: it uses the OS certificate store (SChannel on Windows).
    static AGENT: std::sync::OnceLock<Result<ureq::Agent, String>> = std::sync::OnceLock::new();
    AGENT
        .get_or_init(|| {
            // ureq's native-tls feature is opt-in: it uses the OS certificate store (SChannel on Windows).
            let builder = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(12));
            #[cfg(windows)]
            let builder = {
                let tls = ureq::native_tls::TlsConnector::new()
                    .map_err(|e| format!("TLS init failed: {e}"))?;
                builder.tls_connector(std::sync::Arc::new(tls))
            };
            Ok(builder
                .timeout(Duration::from_secs(120))
                .max_idle_connections(40)
                .max_idle_connections_per_host(16)
                .user_agent(concat!("mikeyomi/", env!("CARGO_PKG_VERSION")))
                .build())
        })
        .clone()
}

fn is_transport_error(error: &ureq::Error) -> bool {
    matches!(error, ureq::Error::Transport(_))
}

/// Plain HTTP GET used by extension repositories and script extensions.
/// Transient connection resets are retried twice.
pub fn http_get(url: &str) -> Result<Vec<u8>, String> {
    let agent = agent()?;
    let mut attempt = 0;
    loop {
        attempt += 1;
        match agent.get(url).call() {
            Ok(response) => {
                let mut bytes = Vec::new();
                response
                    .into_reader()
                    .read_to_end(&mut bytes)
                    .map_err(|e| format!("cannot read response from {url}: {e}"))?;
                return Ok(bytes);
            }
            Err(ureq::Error::Status(code, _)) => return Err(format!("HTTP {code} for {url}")),
            Err(error) if is_transport_error(&error) && attempt < 3 => {
                std::thread::sleep(Duration::from_millis(350 * attempt as u64));
            }
            Err(ureq::Error::Transport(error)) => {
                return Err(format!("network error for {url}: {error}"))
            }
            Err(error) => return Err(format!("network error for {url}: {error}")),
        }
    }
}

/// Plain HTTP POST with a body, used by script extensions.
pub fn http_post(url: &str, body: &str, content_type: &str) -> Result<Vec<u8>, String> {
    let agent = agent()?;
    let response = match agent
        .post(url)
        .set("Content-Type", content_type)
        .send_string(body)
    {
        Ok(response) => response,
        Err(ureq::Error::Status(code, _)) => return Err(format!("HTTP {code} for {url}")),
        Err(ureq::Error::Transport(error)) => {
            return Err(format!("network error for {url}: {error}"))
        }
    };
    let mut bytes = Vec::new();
    response
        .into_reader()
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read response from {url}: {e}"))?;
    Ok(bytes)
}

fn decompress_if_gzipped(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    if bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b {
        let mut decoder = flate2::read::GzDecoder::new(&bytes[..]);
        let mut out = Vec::new();
        decoder
            .read_to_end(&mut out)
            .map_err(|e| format!("cannot decompress gzip response: {e}"))?;
        Ok(out)
    } else {
        Ok(bytes)
    }
}

fn first_significant_byte(bytes: &[u8]) -> Option<u8> {
    bytes.iter().copied().find(|b| !b.is_ascii_whitespace())
}

/// Fetches and recognizes a repository index (v2 `index.json`, legacy `repo.json` with
/// `index_v2`, or a legacy `index.min.json` array), mirroring `ExtensionStoreService.fetch`.
pub fn fetch_store(index_url: &str) -> Result<ExtensionStore, String> {
    let url = normalize_repo_url(index_url);
    if url.is_empty() {
        return Err("repository URL is empty".to_string());
    }
    let bytes = decompress_if_gzipped(http_get(&url)?)?;
    match first_significant_byte(&bytes) {
        None => return Err(format!("empty response from {url}")),
        Some(b'[') | Some(b'{') => {}
        Some(_) => {
            // Protobuf index (e.g. Keiyoushi's index.pb): the JSON sibling is the repo's index.json.
            if url.ends_with(".pb") {
                let json_url = format!("{}.json", url.trim_end_matches(".pb"));
                let json_bytes = decompress_if_gzipped(http_get(&json_url)?)?;
                return parse_store_body(&json_url, &json_bytes);
            }
            return Err(format!(
                "repository returned a binary index (protobuf); use the repository's JSON index instead of {url}"
            ));
        }
    }
    parse_store_body(&url, &bytes)
}

fn parse_store_body(index_url: &str, bytes: &[u8]) -> Result<ExtensionStore, String> {
    let value: Value = serde_json::from_slice(bytes).map_err(|e| format!("invalid JSON: {e}"))?;
    if let Some(store) = parse_v2_store(index_url, &value) {
        return Ok(store);
    }
    if value.get("meta").is_some() {
        let (index_v2, store) = parse_legacy_repo(index_url, &value)?;
        if let Some(index_v2) = index_v2 {
            return fetch_store(&index_v2);
        }
        return Ok(store);
    }
    if value.is_array() {
        if !index_url.ends_with("/index.min.json") {
            return Err("Provided legacy store url is not valid".to_string());
        }
        let updated_index_url = index_url.replace("/index.min.json", "/repo.json");
        return match http_get(&updated_index_url)
            .and_then(decompress_if_gzipped)
            .and_then(|body| parse_store_body(&updated_index_url, &body))
        {
            Ok(store) => Ok(store),
            Err(_) => Ok(synthetic_legacy_store(&updated_index_url)),
        };
    }
    Err("unrecognized repository index format".to_string())
}

fn synthetic_legacy_store(index_url: &str) -> ExtensionStore {
    let name = index_url
        .split("://")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .unwrap_or("Extension repo")
        .to_string();
    ExtensionStore {
        index_url: index_url.to_string(),
        badge_label: name.clone(),
        name,
        signing_key: "NO_SIGNING_KEY".to_string(),
        contact_website: index_url.to_string(),
        contact_discord: None,
        is_legacy: true,
        extension_list_url: None,
        icon_url: None,
    }
}

fn str_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn opt_str_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// `NetworkExtensionStore.toExtensionStore`.
fn parse_v2_store(index_url: &str, value: &Value) -> Option<ExtensionStore> {
    let name = str_field(value, "name")?;
    let contact = value.get("contact")?;
    if value.get("meta").is_some() {
        return None;
    }
    Some(ExtensionStore {
        index_url: index_url.to_string(),
        badge_label: str_field(value, "badgeLabel").unwrap_or_else(|| name.clone()),
        signing_key: str_field(value, "signingKey").unwrap_or_else(|| "NO_SIGNING_KEY".to_string()),
        contact_website: str_field(contact, "website").unwrap_or_default(),
        contact_discord: opt_str_field(contact, "discord"),
        is_legacy: false,
        extension_list_url: opt_str_field(value, "extensionListUrl"),
        icon_url: opt_str_field(value, "iconUrl"),
        name,
    })
}

/// `NetworkLegacyExtensionRepo`: `{ "index_v2": "...", "meta": { ... } }`.
fn parse_legacy_repo(
    index_url: &str,
    value: &Value,
) -> Result<(Option<String>, ExtensionStore), String> {
    let meta = value
        .get("meta")
        .ok_or("legacy repository is missing meta")?;
    let name = str_field(meta, "name").unwrap_or_else(|| "Extension repo".to_string());
    let short_name = opt_str_field(meta, "shortName");
    let index_v2 = opt_str_field(value, "index_v2").filter(|url| !url.is_empty());
    let store = ExtensionStore {
        index_url: index_url.to_string(),
        badge_label: short_name.clone().unwrap_or_else(|| name.clone()),
        name,
        signing_key: str_field(meta, "signingKeyFingerprint")
            .unwrap_or_else(|| "NO_SIGNING_KEY".to_string()),
        contact_website: str_field(meta, "website").unwrap_or_else(|| index_url.to_string()),
        contact_discord: None,
        is_legacy: true,
        extension_list_url: None,
        icon_url: None,
    };
    Ok((index_v2, store))
}

fn legacy_lang_of(language: &str) -> String {
    match language {
        "mul" => "all".to_string(),
        "und" => "other".to_string(),
        other => other.to_string(),
    }
}

fn value_as_i64(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

fn warning_of(name: &str) -> ContentWarning {
    let normalized = name.to_ascii_uppercase();
    if normalized.contains("NSFW") {
        ContentWarning::Nsfw
    } else if normalized.contains("MIXED") {
        ContentWarning::Mixed
    } else {
        ContentWarning::Safe
    }
}

/// `ExtensionList.toAvailableExtensions` / `NetworkExtensionStore.Extension`.
fn parse_v2_extension(extension: &Value, store: &ExtensionStore) -> AvailableExtension {
    let resources = extension.get("resources");
    let mut sources = Vec::new();
    if let Some(items) = extension.get("sources").and_then(Value::as_array) {
        for source in items {
            let language = str_field(source, "language").unwrap_or_default();
            sources.push(AvailableSource {
                id: value_as_i64(source.get("id")),
                name: str_field(source, "name").unwrap_or_default(),
                lang: legacy_lang_of(&language),
                base_url: str_field(source, "homeUrl").unwrap_or_default(),
            });
        }
    }
    let mut langs: Vec<String> = sources.iter().map(|s| s.lang.clone()).collect();
    langs.sort();
    langs.dedup();
    let lang = if langs.len() == 1 {
        langs[0].clone()
    } else {
        "all".to_string()
    };
    let lib_version = str_field(extension, "extensionLib")
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0);
    AvailableExtension {
        name: str_field(extension, "name").unwrap_or_default(),
        pkg_name: str_field(extension, "packageName").unwrap_or_default(),
        apk_url: resources
            .and_then(|r| str_field(r, "apkUrl"))
            .unwrap_or_default(),
        jar_url: resources.and_then(|r| opt_str_field(r, "jarUrl")),
        icon_url: resources.and_then(|r| opt_str_field(r, "iconUrl")),
        lib_version,
        version_code: value_as_i64(extension.get("versionCode")),
        version_name: match extension.get("versionName") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        },
        lang,
        content_warning: warning_of(&str_field(extension, "contentWarning").unwrap_or_default()),
        sources,
        store_name: store.badge_label.clone(),
    }
}

fn parse_extension_list_value(
    list: &Value,
    store: &ExtensionStore,
) -> Result<Vec<AvailableExtension>, String> {
    let items = list
        .get("extensions")
        .and_then(Value::as_array)
        .ok_or("extension list is missing 'extensions'")?;
    Ok(items
        .iter()
        .map(|item| parse_v2_extension(item, store))
        .filter(|extension| !extension.pkg_name.is_empty())
        .collect())
}

/// `NetworkLegacyExtension.toAvailableExtension`.
fn parse_legacy_extension(
    extension: &Value,
    store: &ExtensionStore,
    store_base_url: &str,
) -> Option<AvailableExtension> {
    let raw_name = str_field(extension, "name")?;
    let pkg = str_field(extension, "pkg")?;
    let lang = str_field(extension, "lang").unwrap_or_default();
    let version = str_field(extension, "version").unwrap_or_default();
    let lib_version = version
        .rsplit_once('.')
        .and_then(|(major, _)| major.parse::<f64>().ok())
        .unwrap_or(0.0);
    let name = raw_name
        .split_once("Tachiyomi: ")
        .map_or(raw_name.clone(), |(_, rest)| rest.to_string());
    let mut sources: Vec<AvailableSource> = extension
        .get("sources")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|source| AvailableSource {
                    id: value_as_i64(source.get("id")),
                    name: str_field(source, "name").unwrap_or_default(),
                    lang: str_field(source, "lang").unwrap_or_default(),
                    base_url: str_field(source, "baseUrl").unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();
    if sources.is_empty() {
        sources.push(AvailableSource {
            id: 0,
            name: raw_name,
            lang: lang.clone(),
            base_url: String::new(),
        });
    }
    let apk = str_field(extension, "apk").unwrap_or_default();
    Some(AvailableExtension {
        name,
        pkg_name: pkg.clone(),
        apk_url: format!("{store_base_url}/apk/{apk}"),
        jar_url: None,
        icon_url: Some(format!("{store_base_url}/icon/{pkg}.png")),
        lib_version,
        version_code: value_as_i64(extension.get("code")),
        version_name: version,
        lang,
        content_warning: if value_as_i64(extension.get("nsfw")) == 1 {
            ContentWarning::Nsfw
        } else {
            ContentWarning::Safe
        },
        sources,
        store_name: store.badge_label.clone(),
    })
}

fn parse_legacy_extensions_value(
    value: &Value,
    store: &ExtensionStore,
) -> Result<Vec<AvailableExtension>, String> {
    let items = value
        .as_array()
        .ok_or("legacy extension index is not an array")?;
    let store_base_url = store
        .index_url
        .trim_end_matches("/repo.json")
        .trim_end_matches('/');
    Ok(items
        .iter()
        .filter_map(|item| parse_legacy_extension(item, store, store_base_url))
        .collect())
}

/// Port of `ExtensionStoreService.getExtensions`.
pub fn fetch_extensions(store: &ExtensionStore) -> Result<Vec<AvailableExtension>, String> {
    if let Some(list_url) = &store.extension_list_url {
        let bytes = decompress_if_gzipped(http_get(list_url)?)?;
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|e| format!("invalid JSON: {e}"))?;
        if value.is_array() {
            return parse_legacy_extensions_value(&value, store);
        }
        return parse_extension_list_value(&value, store);
    }
    if !store.is_legacy {
        let bytes = decompress_if_gzipped(http_get(&store.index_url)?)?;
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|e| format!("invalid JSON: {e}"))?;
        if let Some(list) = value.get("extensionList") {
            return parse_extension_list_value(list, store);
        }
        return parse_extension_list_value(&value, store);
    }
    let base = store
        .index_url
        .trim_end_matches("/repo.json")
        .trim_end_matches('/');
    let url = format!("{base}/index.min.json");
    let bytes = decompress_if_gzipped(http_get(&url)?)?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|e| format!("invalid JSON: {e}"))?;
    parse_legacy_extensions_value(&value, store)
}

/// Fetches the repository's index.json (used as a fallback when the store was created from a
/// legacy index.min.json URL and the inline extension list is missing).
pub fn fetch_v2_extensions_from_index(
    index_url: &str,
    store: &ExtensionStore,
) -> Result<Vec<AvailableExtension>, String> {
    let bytes = decompress_if_gzipped(http_get(index_url)?)?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|e| format!("invalid JSON: {e}"))?;
    parse_extension_list_value(&value, store)
}

pub fn load_repos() -> Vec<ExtensionStore> {
    saved_file::read_lines(&repos_file(), |line| {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 9 || parts[0].is_empty() {
            return None;
        }
        let opt = |index: usize| {
            let value = parts.get(index).copied().unwrap_or("");
            (!value.is_empty()).then(|| value.to_string())
        };
        Some(ExtensionStore {
            index_url: parts[0].to_string(),
            name: parts[1].to_string(),
            badge_label: parts[2].to_string(),
            signing_key: parts[3].to_string(),
            contact_website: parts[4].to_string(),
            contact_discord: opt(5),
            is_legacy: parts[6] == "1",
            extension_list_url: opt(7),
            icon_url: opt(8),
        })
    })
}

pub fn save_repos(repos: &[ExtensionStore]) -> Result<(), String> {
    let mut out = String::new();
    for repo in repos {
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            clean_field(&repo.index_url),
            clean_field(&repo.name),
            clean_field(&repo.badge_label),
            clean_field(&repo.signing_key),
            clean_field(&repo.contact_website),
            clean_field(repo.contact_discord.as_deref().unwrap_or("")),
            if repo.is_legacy { "1" } else { "0" },
            clean_field(repo.extension_list_url.as_deref().unwrap_or("")),
            clean_field(repo.icon_url.as_deref().unwrap_or("")),
        ));
    }
    saved_file::replace(&repos_file(), out).map_err(|e| format!("cannot save repositories: {e}"))
}

pub fn load_installed() -> Vec<InstalledExtension> {
    load_installed_in(&config_dir())
}

fn load_installed_in(config: &Path) -> Vec<InstalledExtension> {
    let dir = config.join("extensions");
    saved_file::read_lines(&config.join("installed.tsv"), |line| {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 6 || parts[0].is_empty() {
            return None;
        }
        Some(InstalledExtension {
            pkg_name: parts[0].to_string(),
            version_code: parts[1].parse().unwrap_or(0),
            version_name: parts[2].to_string(),
            name: parts[3].to_string(),
            apk_path: dir.join(parts[4]),
            installed_at: parts[5].parse().unwrap_or(0),
        })
    })
}

fn save_installed(config: &Path, installed: &[InstalledExtension]) -> Result<(), String> {
    let mut out = String::new();
    for entry in installed {
        let file_name = entry
            .apk_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\n",
            clean_field(&entry.pkg_name),
            entry.version_code,
            clean_field(&entry.version_name),
            clean_field(&entry.name),
            clean_field(&file_name),
            entry.installed_at,
        ));
    }
    saved_file::replace(&config.join("installed.tsv"), out)
        .map_err(|e| format!("cannot save installed extensions: {e}"))
}

fn safe_file_stem(pkg_name: &str) -> String {
    pkg_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Downloads the extension's APK (and its plain JVM `jarUrl` artifact when the repository
/// provides one) into the local extensions directory and records it as installed.
/// The jar is what the PC bridge executes; the APK is kept for compatibility/update tracking.
pub fn install_extension(extension: &AvailableExtension) -> Result<InstalledExtension, String> {
    if extension.apk_url.is_empty() {
        return Err(format!(
            "{} has no APK URL in the repository index",
            extension.name
        ));
    }
    let bytes = decompress_if_gzipped(http_get(&extension.apk_url)?)?;
    if bytes.len() < 4 || &bytes[0..2] != b"PK" {
        return Err(format!(
            "{}: downloaded file is not an APK (missing ZIP header)",
            extension.name
        ));
    }
    let jar_bytes = match &extension.jar_url {
        Some(jar_url) if !jar_url.is_empty() => {
            let jar = decompress_if_gzipped(http_get(jar_url)?)?;
            if jar.len() < 4 || &jar[0..2] != b"PK" {
                return Err(format!(
                    "{}: downloaded jar is not a JAR/ZIP file",
                    extension.name
                ));
            }
            Some(jar)
        }
        _ => None,
    };
    record_install(&config_dir(), extension, &bytes, jar_bytes.as_deref())
}

/// Installs run in parallel; the list and its files change together, one extension at a time.
static INSTALL_LOCK: Mutex<()> = Mutex::new(());

/// Stores the downloaded files of an extension under `config` and lists it as installed.
fn record_install(
    config: &Path,
    extension: &AvailableExtension,
    apk: &[u8],
    jar: Option<&[u8]>,
) -> Result<InstalledExtension, String> {
    let _guard = INSTALL_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut installed = load_installed_in(config);
    let dir = config.join("extensions");
    let stem = safe_file_stem(&extension.pkg_name);
    let apk_path = dir.join(format!("{stem}.apk"));
    let jar_path = dir.join(format!("{stem}.jar"));
    match jar {
        Some(jar) => change_jar(|| saved_file::replace(&jar_path, jar))
            .map_err(|e| format!("cannot write {e}"))?,
        // Without a new jar the old one would keep running under the new version's number.
        None if jar_path.is_file() => {
            match installed.iter().find(|entry| entry.pkg_name == extension.pkg_name) {
                Some(entry) if entry.version_code != extension.version_code => {
                    return Err(crate::trf!(
                        "{} {} için çalıştırılabilir dosya yok, {} sürümü korundu",
                        "{} {} has no runnable file, so version {} was kept",
                        extension.name,
                        extension.version_name,
                        entry.version_name
                    ))
                }
                Some(_) => {}
                None => {
                    // Fails when the list could not be read, so its jars are not taken for leftovers.
                    save_installed(config, &installed)?;
                    remove_jar(&jar_path)?;
                }
            }
        }
        None => {}
    }
    saved_file::replace(&apk_path, apk).map_err(|e| format!("cannot write {e}"))?;

    installed.retain(|entry| entry.pkg_name != extension.pkg_name);
    let entry = InstalledExtension {
        pkg_name: extension.pkg_name.clone(),
        version_code: extension.version_code,
        version_name: extension.version_name.clone(),
        name: extension.name.clone(),
        apk_path,
        installed_at: now_ms(),
    };
    installed.push(entry.clone());
    save_installed(config, &installed)?;
    Ok(entry)
}

/// Windows refuses to replace or delete a jar while the Java worker has it open.
fn change_jar(change: impl Fn() -> io::Result<()>) -> io::Result<()> {
    match change() {
        Err(_) if cfg!(windows) => crate::apk_bridge::with_worker_stopped(change),
        result => result,
    }
}

fn remove_jar(path: &Path) -> Result<(), String> {
    change_jar(|| match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    })
    .map_err(|e| format!("cannot remove {}: {e}", path.display()))
}

pub fn uninstall_extension(pkg_name: &str) -> Result<(), String> {
    let config = config_dir();
    let _guard = INSTALL_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut installed = load_installed_in(&config);
    if let Some(entry) = installed.iter().find(|e| e.pkg_name == pkg_name) {
        remove_jar(&installed_jar_path(entry))?;
        let _ = fs::remove_file(&entry.apk_path);
    }
    installed.retain(|entry| entry.pkg_name != pkg_name);
    save_installed(&config, &installed)
}

/// Path of the runnable JVM jar (`<pkg>.jar`) that the bridge executes for an installed extension.
pub fn installed_jar_path(entry: &InstalledExtension) -> PathBuf {
    extensions_dir().join(format!("{}.jar", safe_file_stem(&entry.pkg_name)))
}

/// Picks an entry from the catalog across all stores, preferring the newest version code.
pub fn find_extension<'a>(
    catalogs: &'a [(ExtensionStore, Vec<AvailableExtension>)],
    pkg_name: &str,
) -> Option<(&'a AvailableExtension, &'a ExtensionStore)> {
    let mut best: Option<(&AvailableExtension, &ExtensionStore)> = None;
    for (store, extensions) in catalogs {
        for extension in extensions {
            if extension.pkg_name == pkg_name
                && best.is_none_or(|(current, _)| extension.version_code > current.version_code)
            {
                best = Some((extension, store));
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    const V2_STORE: &str = r#"{
      "name": "Keiyoushi",
      "badgeLabel": "KEI",
      "signingKey": "abc123",
      "contact": { "website": "https://keiyoushi.github.io", "discord": "https://discord.gg/x" },
      "iconUrl": "https://example.org/icon.png",
      "extensionList": {
        "extensions": [
          {
            "name": "AchyManga",
            "packageName": "eu.kanade.tachiyomi.extension.all.achymanga",
            "resources": { "apkUrl": "https://example.org/a.apk", "iconUrl": "https://example.org/i.png" },
            "extensionLib": "1.6",
            "versionCode": "106001",
            "versionName": "1.6.1",
            "contentWarning": "CONTENT_WARNING_MIXED",
            "sources": [
              { "id": "9124545289113350724", "name": "AchyManga", "language": "es", "homeUrl": "https://achymanga.online" },
              { "id": 2311891545723109443, "name": "AchyManga", "language": "en", "homeUrl": "https://achymanga.online" }
            ]
          },
          {
            "name": "Solo Source",
            "packageName": "eu.kanade.tachiyomi.extension.tr.solo",
            "resources": { "apkUrl": "https://example.org/solo.apk" },
            "extensionLib": "1.5",
            "versionCode": 42,
            "versionName": "1.4.2",
            "contentWarning": "CONTENT_WARNING_NSFW",
            "sources": [ { "id": 1, "name": "Solo", "language": "tr", "homeUrl": "https://solo.example" } ]
          }
        ]
      }
    }"#;

    #[test]
    fn parses_v2_store_and_extensions() {
        let value: Value = serde_json::from_str(V2_STORE).unwrap();
        let store = parse_v2_store("https://example.org/index.json", &value).expect("v2 store");
        assert_eq!(store.name, "Keiyoushi");
        assert_eq!(store.badge_label, "KEI");
        assert_eq!(store.contact_website, "https://keiyoushi.github.io");
        assert_eq!(
            store.contact_discord.as_deref(),
            Some("https://discord.gg/x")
        );
        assert!(!store.is_legacy);

        let extensions = parse_extension_list_value(&value["extensionList"], &store).unwrap();
        assert_eq!(extensions.len(), 2);
        let first = &extensions[0];
        assert_eq!(first.name, "AchyManga");
        assert_eq!(
            first.pkg_name,
            "eu.kanade.tachiyomi.extension.all.achymanga"
        );
        assert_eq!(first.apk_url, "https://example.org/a.apk");
        assert_eq!(first.lib_version, 1.6);
        assert_eq!(first.version_code, 106001);
        assert_eq!(first.version_name, "1.6.1");
        assert_eq!(first.lang, "all");
        assert!(first.supports_language("en"));
        assert!(first.supports_language("ES"));
        assert!(!first.supports_language("tr"));
        assert_eq!(first.content_warning, ContentWarning::Mixed);
        assert_eq!(first.sources.len(), 2);
        assert_eq!(first.sources[1].id, 2311891545723109443);
        assert_eq!(first.store_name, "KEI");

        let second = &extensions[1];
        assert_eq!(second.lang, "tr");
        assert_eq!(second.content_warning, ContentWarning::Nsfw);
        assert!(second.icon_url.is_none());
    }

    #[test]
    fn parses_legacy_repo_with_v2_pointer() {
        let value: Value = serde_json::from_str(
            r#"{ "index_v2": "https://example.org/index.json", "meta": { "name": "Keiyoushi", "shortName": "KEI", "website": "https://keiyoushi.github.io", "signingKeyFingerprint": "fp" } }"#,
        )
        .unwrap();
        let (index_v2, store) = parse_legacy_repo("https://example.org/repo.json", &value).unwrap();
        assert_eq!(index_v2.as_deref(), Some("https://example.org/index.json"));
        assert_eq!(store.name, "Keiyoushi");
        assert_eq!(store.badge_label, "KEI");
        assert_eq!(store.signing_key, "fp");
        assert!(store.is_legacy);
        assert_eq!(store.index_url, "https://example.org/repo.json");
    }

    #[test]
    fn parses_legacy_extension_array() {
        let store = ExtensionStore {
            index_url: "https://example.org/repo/index.min.json".to_string(),
            name: "Legacy".to_string(),
            badge_label: "LEG".to_string(),
            signing_key: "NO_SIGNING_KEY".to_string(),
            contact_website: String::new(),
            contact_discord: None,
            is_legacy: true,
            extension_list_url: None,
            icon_url: None,
        };
        let base = store.index_url.replace("/index.min.json", "/repo.json");
        let store = ExtensionStore {
            index_url: base,
            ..store
        };
        let value: Value = serde_json::from_str(
            r#"[
              { "name": "Tachiyomi: MangaDex", "pkg": "eu.kanade.tachiyomi.extension.all.mangadex", "apk": "mangadex-v1.5.20.apk", "lang": "all", "code": 10, "version": "1.5.20", "nsfw": 0, "sources": null },
              { "name": "Tachiyomi: NsfwSite", "pkg": "eu.kanade.tachiyomi.extension.en.nsfw", "apk": "nsfw-v2.1.0.apk", "lang": "en", "code": 21, "version": "2.1.0", "nsfw": 1,
                "sources": [ { "id": 77, "lang": "en", "name": "NsfwSite", "baseUrl": "https://nsfw.example" } ] }
            ]"#,
        )
        .unwrap();
        let extensions = parse_legacy_extensions_value(&value, &store).unwrap();
        assert_eq!(extensions.len(), 2);
        let first = &extensions[0];
        assert_eq!(first.name, "MangaDex");
        assert_eq!(
            first.apk_url,
            "https://example.org/repo/apk/mangadex-v1.5.20.apk"
        );
        assert_eq!(
            first.icon_url.as_deref(),
            Some("https://example.org/repo/icon/eu.kanade.tachiyomi.extension.all.mangadex.png")
        );
        assert_eq!(first.lib_version, 1.5);
        assert_eq!(first.version_code, 10);
        assert_eq!(first.content_warning, ContentWarning::Safe);
        assert_eq!(first.sources.len(), 1);
        assert_eq!(first.sources[0].name, "Tachiyomi: MangaDex");
        assert_eq!(first.sources[0].base_url, "");
        let second = &extensions[1];
        assert_eq!(second.name, "NsfwSite");
        assert_eq!(second.content_warning, ContentWarning::Nsfw);
        assert_eq!(second.sources[0].base_url, "https://nsfw.example");
    }

    #[test]
    fn legacy_language_mapping() {
        assert_eq!(legacy_lang_of("mul"), "all");
        assert_eq!(legacy_lang_of("und"), "other");
        assert_eq!(legacy_lang_of("tr"), "tr");
    }

    #[test]
    fn normalizes_repo_urls() {
        assert_eq!(
            normalize_repo_url("  example.org/index.json "),
            "https://example.org/index.json"
        );
        assert_eq!(
            normalize_repo_url("http://example.org/index.json"),
            "http://example.org/index.json"
        );
        assert_eq!(normalize_repo_url(""), "");
    }

    #[test]
    fn file_stems_are_sanitized() {
        assert_eq!(
            safe_file_stem("eu.kanade.tachiyomi.extension.all.mangadex"),
            "eu.kanade.tachiyomi.extension.all.mangadex"
        );
        assert_eq!(safe_file_stem("../evil/pkg"), ".._evil_pkg");
    }

    fn available(pkg: &str, name: &str, code: i64) -> AvailableExtension {
        AvailableExtension {
            name: name.to_string(),
            pkg_name: pkg.to_string(),
            apk_url: String::new(),
            jar_url: None,
            icon_url: None,
            lib_version: 1.0,
            version_code: code,
            version_name: "1.0".to_string(),
            lang: "en".to_string(),
            content_warning: ContentWarning::Safe,
            sources: Vec::new(),
            store_name: String::new(),
        }
    }

    #[test]
    fn parallel_installs_are_all_listed() {
        let dir = std::env::temp_dir().join(format!("mihon-installs-{}", std::process::id()));
        std::thread::scope(|scope| {
            for index in 0..24 {
                let dir = &dir;
                scope.spawn(move || {
                    let extension = available(&format!("pkg.n{index}"), "One", 1);
                    record_install(dir, &extension, b"PK apk", Some(b"PK jar")).unwrap();
                });
            }
        });
        assert_eq!(load_installed_in(&dir).len(), 24);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn updates_never_run_an_old_jar_as_the_new_version() {
        let dir = std::env::temp_dir().join(format!("mihon-update-{}", std::process::id()));
        let jar = dir.join("extensions").join("pkg.one.jar");
        record_install(&dir, &available("pkg.one", "One", 1), b"apk 1", Some(b"jar 1")).unwrap();
        // The Java worker may still be reading the jar that an update replaces.
        #[cfg(unix)]
        let mut open = fs::File::open(&jar).unwrap();
        record_install(&dir, &available("pkg.one", "One", 2), b"apk 2", Some(b"jar 2")).unwrap();
        #[cfg(unix)]
        {
            let mut text = String::new();
            open.read_to_string(&mut text).unwrap();
            assert_eq!(text, "jar 1");
        }
        assert_eq!(fs::read(&jar).unwrap(), b"jar 2");

        assert!(record_install(&dir, &available("pkg.one", "One", 3), b"apk 3", None).is_err());
        assert_eq!(load_installed_in(&dir)[0].version_code, 2);
        assert_eq!(fs::read(&jar).unwrap(), b"jar 2");
        assert_eq!(fs::read(dir.join("extensions").join("pkg.one.apk")).unwrap(), b"apk 2");

        // With the list unreadable, nothing counts as left behind.
        let list = dir.join("installed.tsv");
        fs::rename(&list, dir.join("list")).unwrap();
        fs::create_dir(&list).unwrap();
        assert!(record_install(&dir, &available("pkg.one", "One", 3), b"apk 3", None).is_err());
        assert!(jar.exists());
        fs::remove_dir(&list).unwrap();
        fs::rename(dir.join("list"), &list).unwrap();
        assert_eq!(load_installed_in(&dir).len(), 1);

        // A jar left behind by an extension that is no longer installed is not picked up either.
        save_installed(&dir, &[]).unwrap();
        record_install(&dir, &available("pkg.one", "One", 3), b"apk 3", None).unwrap();
        assert!(!jar.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn picks_newest_extension_across_stores() {
        let store_a = synthetic_legacy_store("https://a.example/repo.json");
        let store_b = synthetic_legacy_store("https://b.example/repo.json");
        let make = |name: &str, code: i64| available("pkg.one", name, code);
        let catalogs = vec![
            (store_a, vec![make("old", 1)]),
            (store_b.clone(), vec![make("new", 2)]),
        ];
        let (found, store) = find_extension(&catalogs, "pkg.one").unwrap();
        assert_eq!(found.name, "new");
        assert_eq!(store.index_url, "https://b.example/repo.json");
        assert!(find_extension(&catalogs, "missing").is_none());
    }
}
