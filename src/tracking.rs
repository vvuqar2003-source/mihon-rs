//! Tracker integration (AniList and MyAnimeList) with local link persistence.
//!
//! Authentication uses user-supplied API access tokens stored locally in `tracking.json`.
//! Linked manga sync automatically when reading progress reaches a new completed chapter.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TrackerService {
    AniList,
    MyAnimeList,
}

impl TrackerService {
    pub const ALL: [TrackerService; 2] = [TrackerService::AniList, TrackerService::MyAnimeList];

    pub fn id(self) -> &'static str {
        match self {
            TrackerService::AniList => "anilist",
            TrackerService::MyAnimeList => "mal",
        }
    }

    pub fn from_id(value: &str) -> Option<Self> {
        match value {
            "anilist" => Some(TrackerService::AniList),
            "mal" => Some(TrackerService::MyAnimeList),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TrackerService::AniList => "AniList",
            TrackerService::MyAnimeList => "MyAnimeList",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TrackStatus {
    Reading,
    Completed,
    Paused,
    Dropped,
    Planning,
}

impl TrackStatus {
    pub const ALL: [TrackStatus; 5] = [
        TrackStatus::Reading,
        TrackStatus::Completed,
        TrackStatus::Paused,
        TrackStatus::Dropped,
        TrackStatus::Planning,
    ];

    pub fn id(self) -> &'static str {
        match self {
            TrackStatus::Reading => "reading",
            TrackStatus::Completed => "completed",
            TrackStatus::Paused => "paused",
            TrackStatus::Dropped => "dropped",
            TrackStatus::Planning => "planning",
        }
    }

    pub fn from_id(value: &str) -> Self {
        match value {
            "completed" => TrackStatus::Completed,
            "paused" => TrackStatus::Paused,
            "dropped" => TrackStatus::Dropped,
            "planning" => TrackStatus::Planning,
            _ => TrackStatus::Reading,
        }
    }

    pub fn label(self) -> &'static str {
        if crate::i18n::is_english() {
            match self {
                TrackStatus::Reading => "Reading",
                TrackStatus::Completed => "Completed",
                TrackStatus::Paused => "Paused",
                TrackStatus::Dropped => "Dropped",
                TrackStatus::Planning => "Planning",
            }
        } else {
            match self {
                TrackStatus::Reading => "Okunuyor",
                TrackStatus::Completed => "Tamamlandı",
                TrackStatus::Paused => "Duraklatıldı",
                TrackStatus::Dropped => "Bırakıldı",
                TrackStatus::Planning => "Planlandı",
            }
        }
    }

    fn anilist(self) -> &'static str {
        match self {
            TrackStatus::Reading => "CURRENT",
            TrackStatus::Completed => "COMPLETED",
            TrackStatus::Paused => "PAUSED",
            TrackStatus::Dropped => "DROPPED",
            TrackStatus::Planning => "PLANNING",
        }
    }

    fn mal(self) -> &'static str {
        match self {
            TrackStatus::Reading => "reading",
            TrackStatus::Completed => "completed",
            TrackStatus::Paused => "on_hold",
            TrackStatus::Dropped => "dropped",
            TrackStatus::Planning => "plan_to_read",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrackLink {
    pub service: TrackerService,
    pub remote_id: String,
    pub title: String,
    pub total: Option<u32>,
    pub status: TrackStatus,
    pub progress: u32,
    /// User score 0..=10 (0 = unset).
    pub score: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrackSearchResult {
    pub service: TrackerService,
    pub remote_id: String,
    pub title: String,
    pub chapters: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct TrackingStore {
    pub tokens: HashMap<String, String>,
    pub accounts: HashMap<String, String>,
    pub links: HashMap<String, TrackLink>,
    /// MyAnimeList OAuth refresh tokens, access-token expiry (unix ms) and the user's own
    /// registered OAuth client credentials (optional helper for browser login).
    pub refresh_tokens: HashMap<String, String>,
    pub expires_at_ms: HashMap<String, u64>,
    pub client_ids: HashMap<String, String>,
    pub client_secrets: HashMap<String, String>,
}

fn tracking_path() -> Option<PathBuf> {
    Some(crate::app_paths::data_dir()?.join("tracking.json"))
}

impl TrackingStore {
    pub fn load() -> Self {
        let Some(path) = tracking_path() else {
            return Self::default();
        };
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        Self::from_json(&text).unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = tracking_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let temp = path.with_extension("json.tmp");
        let _ = fs::write(&temp, self.to_json());
        let _ = fs::rename(temp, path);
    }

    pub fn token(&self, service: TrackerService) -> &str {
        self.tokens.get(service.id()).map_or("", String::as_str)
    }

    pub fn account(&self, service: TrackerService) -> &str {
        self.accounts.get(service.id()).map_or("", String::as_str)
    }

    pub fn to_json(&self) -> String {
        let mut links = serde_json::Map::new();
        for (manga, link) in &self.links {
            links.insert(
                manga.clone(),
                json!({
                    "service": link.service.id(),
                    "remote_id": link.remote_id,
                    "title": link.title,
                    "total": link.total,
                    "status": link.status.id(),
                    "progress": link.progress,
                    "score": link.score,
                }),
            );
        }
        serde_json::to_string_pretty(&json!({
            "format": "mikeyomi.tracking.v1",
            "tokens": self.tokens,
            "accounts": self.accounts,
            "refresh_tokens": self.refresh_tokens,
            "expires_at_ms": self.expires_at_ms,
            "client_ids": self.client_ids,
            "client_secrets": self.client_secrets,
            "links": Value::Object(links),
        }))
        .unwrap_or_default()
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let value: Value =
            serde_json::from_str(text).map_err(|error| format!("tracking.json: {error}"))?;
        let string_map = |key: &str| -> HashMap<String, String> {
            value
                .get(key)
                .and_then(Value::as_object)
                .map(|obj| {
                    obj.iter()
                        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut links = HashMap::new();
        if let Some(obj) = value.get("links").and_then(Value::as_object) {
            for (manga, raw) in obj {
                let Some(service) = raw
                    .get("service")
                    .and_then(Value::as_str)
                    .and_then(TrackerService::from_id)
                else {
                    continue;
                };
                let Some(remote_id) = raw.get("remote_id").and_then(Value::as_str) else {
                    continue;
                };
                links.insert(
                    manga.clone(),
                    TrackLink {
                        service,
                        remote_id: remote_id.to_string(),
                        title: raw
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        total: raw
                            .get("total")
                            .and_then(Value::as_u64)
                            .map(|v| v as u32),
                        status: raw
                            .get("status")
                            .and_then(Value::as_str)
                            .map(TrackStatus::from_id)
                            .unwrap_or(TrackStatus::Reading),
                        progress: raw
                            .get("progress")
                            .and_then(Value::as_u64)
                            .unwrap_or(0) as u32,
                        score: raw
                            .get("score")
                            .and_then(Value::as_u64)
                            .unwrap_or(0)
                            .min(10) as u8,
                    },
                );
            }
        }
        let number_map = |key: &str| -> HashMap<String, u64> {
            value
                .get(key)
                .and_then(Value::as_object)
                .map(|obj| {
                    obj.iter()
                        .filter_map(|(k, v)| v.as_u64().map(|n| (k.clone(), n)))
                        .collect()
                })
                .unwrap_or_default()
        };
        Ok(Self {
            tokens: string_map("tokens"),
            accounts: string_map("accounts"),
            links,
            refresh_tokens: string_map("refresh_tokens"),
            expires_at_ms: number_map("expires_at_ms"),
            client_ids: string_map("client_ids"),
            client_secrets: string_map("client_secrets"),
        })
    }
}

fn http_agent() -> ureq::Agent {
    let builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout(Duration::from_secs(25));
    // On Windows ureq's default TLS engine is only configured when the `tls` feature is on.
    // We enable both features and prefer the OS certificate store via native-tls here; if it
    // fails to initialise, the builder keeps rustls as a working fallback.
    #[cfg(windows)]
    let builder = match ureq::native_tls::TlsConnector::new() {
        Ok(tls) => builder.tls_connector(std::sync::Arc::new(tls)),
        Err(_) => builder,
    };
    builder.build()
}

fn http_error(error: ureq::Error) -> String {
    match error {
        ureq::Error::Status(code, response) => {
            let body = response.into_string().unwrap_or_default();
            let parsed = serde_json::from_str::<Value>(&body).ok();
            let message = parsed
                .as_ref()
                .and_then(|v| {
                    v.get("message")
                        .and_then(Value::as_str)
                        .or_else(|| v.pointer("/errors/0/message").and_then(Value::as_str))
                        .or_else(|| v.get("error").and_then(Value::as_str))
                })
                .map(str::to_string)
                .unwrap_or_else(|| body.trim().chars().take(180).collect());
            if message.is_empty() {
                format!("HTTP {code}")
            } else {
                format!("HTTP {code}: {message}")
            }
        }
        ureq::Error::Transport(transport) => transport.to_string(),
    }
}

fn urlencode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn bearer(token: &str) -> String {
    format!("Bearer {}", token.trim())
}

pub fn verify(service: TrackerService, token: &str) -> Result<String, String> {
    let token = token.trim();
    if token.is_empty() {
        return Err(crate::trf!("Erişim anahtarı boş.", "Access token is empty.").to_string());
    }
    match service {
        TrackerService::AniList => {
            let payload = json!({ "query": "query { Viewer { id name } }" }).to_string();
            let response = http_agent()
                .post("https://graphql.anilist.co")
                .set("Authorization", &bearer(token))
                .set("Content-Type", "application/json")
                .set("Accept", "application/json")
                .send_string(&payload)
                .map_err(http_error)?;
            let value: Value = serde_json::from_str(
                &response.into_string().map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            value
                .pointer("/data/Viewer/name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| crate::trf!("AniList kullanıcısı alınamadı.", "Could not read AniList user.").to_string())
        }
        TrackerService::MyAnimeList => {
            let response = http_agent()
                .get("https://api.myanimelist.net/v2/users/@me")
                .set("Authorization", &bearer(token))
                .set("Accept", "application/json")
                .call()
                .map_err(http_error)?;
            let value: Value = serde_json::from_str(
                &response.into_string().map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            value
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| crate::trf!("MyAnimeList kullanıcısı alınamadı.", "Could not read MyAnimeList user.").to_string())
        }
    }
}

pub fn search(
    service: TrackerService,
    token: &str,
    query: &str,
) -> Result<Vec<TrackSearchResult>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let token = token.trim();
    if token.is_empty() {
        return Err(crate::trf!("Önce takip servisine bağlanın.", "Connect to the tracking service first.").to_string());
    }
    let mut results = Vec::new();
    match service {
        TrackerService::AniList => {
            let gql = r#"
                query ($search: String) {
                  Page(perPage: 15) {
                    media(search: $search, type: MANGA) {
                      id
                      title { romaji english native }
                      chapters
                    }
                  }
                }
            "#;
            let payload = json!({ "query": gql, "variables": { "search": query } }).to_string();
            let response = http_agent()
                .post("https://graphql.anilist.co")
                .set("Authorization", &bearer(token))
                .set("Content-Type", "application/json")
                .set("Accept", "application/json")
                .send_string(&payload)
                .map_err(http_error)?;
            let value: Value = serde_json::from_str(
                &response.into_string().map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            let media = value
                .pointer("/data/Page/media")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for item in media {
                let Some(id) = item.get("id").and_then(Value::as_u64) else {
                    continue;
                };
                let title = item
                    .pointer("/title/english")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| item.pointer("/title/romaji").and_then(Value::as_str))
                    .or_else(|| item.pointer("/title/native").and_then(Value::as_str))
                    .unwrap_or("?")
                    .to_string();
                results.push(TrackSearchResult {
                    service,
                    remote_id: id.to_string(),
                    title,
                    chapters: item
                        .get("chapters")
                        .and_then(Value::as_u64)
                        .map(|v| v as u32),
                });
            }
        }
        TrackerService::MyAnimeList => {
            let url = format!(
                "https://api.myanimelist.net/v2/manga?q={}&limit=15&fields=id,title,num_chapters,main_picture",
                urlencode(query)
            );
            let response = http_agent()
                .get(&url)
                .set("Authorization", &bearer(token))
                .set("Accept", "application/json")
                .call()
                .map_err(http_error)?;
            let value: Value = serde_json::from_str(
                &response.into_string().map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            for item in value
                .get("data")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let Some(node) = item.get("node") else {
                    continue;
                };
                let Some(id) = node.get("id").and_then(Value::as_u64) else {
                    continue;
                };
                results.push(TrackSearchResult {
                    service,
                    remote_id: id.to_string(),
                    title: node
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("?")
                        .to_string(),
                    chapters: node
                        .get("num_chapters")
                        .and_then(Value::as_u64)
                        .map(|v| v as u32),
                });
            }
        }
    }
    Ok(results)
}

pub fn update(service: TrackerService, token: &str, link: &TrackLink) -> Result<(), String> {
    let token = token.trim();
    if token.is_empty() {
        return Err(crate::trf!("Bu servis için erişim anahtarı yok.", "No access token for this service.").to_string());
    }
    match service {
        TrackerService::AniList => {
            let remote_id: i64 = link
                .remote_id
                .parse()
                .map_err(|_| "invalid AniList id".to_string())?;
            let score = (link.score as u32 * 10).min(100);
            let (query, variables) = if score > 0 {
                (
                    "mutation ($id: Int, $progress: Int, $status: MediaListStatus, $scoreRaw: Int) { SaveMediaListEntry(mediaId: $id, progress: $progress, status: $status, scoreRaw: $scoreRaw) { id progress status } }",
                    json!({
                        "id": remote_id,
                        "progress": link.progress,
                        "status": link.status.anilist(),
                        "scoreRaw": score,
                    }),
                )
            } else {
                (
                    "mutation ($id: Int, $progress: Int, $status: MediaListStatus) { SaveMediaListEntry(mediaId: $id, progress: $progress, status: $status) { id progress status } }",
                    json!({
                        "id": remote_id,
                        "progress": link.progress,
                        "status": link.status.anilist(),
                    }),
                )
            };
            let payload = json!({ "query": query, "variables": variables }).to_string();
            let response = http_agent()
                .post("https://graphql.anilist.co")
                .set("Authorization", &bearer(token))
                .set("Content-Type", "application/json")
                .set("Accept", "application/json")
                .send_string(&payload)
                .map_err(http_error)?;
            let value: Value = serde_json::from_str(
                &response.into_string().map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            if let Some(errors) = value.get("errors") {
                let message = errors
                    .pointer("/0/message")
                    .and_then(Value::as_str)
                    .unwrap_or("AniList error");
                return Err(format!("AniList: {message}"));
            }
            Ok(())
        }
        TrackerService::MyAnimeList => {
            let url = format!(
                "https://api.myanimelist.net/v2/manga/{}/my_list_status",
                urlencode(&link.remote_id)
            );
            let score = link.score.min(10);
            let mut form = vec![
                ("status".to_string(), link.status.mal().to_string()),
                ("num_chapters_read".to_string(), link.progress.to_string()),
            ];
            if score > 0 {
                form.push(("score".to_string(), score.to_string()));
            }
            let body = form
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("&");
            let response = http_agent()
                .request("PATCH", &url)
                .set("Authorization", &bearer(token))
                .set("Content-Type", "application/x-www-form-urlencoded")
                .set("Accept", "application/json")
                .send_string(&body)
                .map_err(http_error)?;
            let _ = response.into_string();
            Ok(())
        }
    }
}

pub const OAUTH_PORT: u16 = 53682;
/// Redirect URI users must register in their AniList / MyAnimeList OAuth application.
pub const OAUTH_REDIRECT_URI: &str = "http://localhost:53682/callback";

/// Built-in OAuth client ids compiled into Mikeyomi so normal users just click Connect.
/// AniList id is the application already registered with redirect `OAUTH_REDIRECT_URI`.
/// MyAnimeList id can be supplied at build/test time via `MIKEYOMI_MAL_CLIENT_ID` or assigned
/// below once the Mikeyomi MAL application is registered.
const PRESET_ANILIST_CLIENT_ID: &str = "";
const PRESET_MAL_CLIENT_ID: &str = "";

fn preset_client_id_env(service: TrackerService) -> String {
    let key = match service {
        TrackerService::AniList => "MIKEYOMI_ANILIST_CLIENT_ID",
        TrackerService::MyAnimeList => "MIKEYOMI_MAL_CLIENT_ID",
    };
    std::env::var(key)
        .map(|value| value.trim().to_string())
        .unwrap_or_default()
}

/// Returns the embedded OAuth client id for `service`, or an empty string when none is
/// compiled in. Runtime environment overrides exist only for local testing; no personal
/// account credentials are shipped in the source or release binaries.
pub fn preset_client_id(service: TrackerService) -> String {
    let from_env = preset_client_id_env(service);
    if !from_env.is_empty() {
        return from_env;
    }
    match service {
        TrackerService::AniList => PRESET_ANILIST_CLIENT_ID.to_string(),
        TrackerService::MyAnimeList => PRESET_MAL_CLIENT_ID.to_string(),
    }
}

/// Optional runtime client secret override for local testing. Public builds compile no secret.
pub fn preset_client_secret(service: TrackerService) -> String {
    if service != TrackerService::MyAnimeList {
        return String::new();
    }
    std::env::var("MIKEYOMI_MAL_CLIENT_SECRET")
        .map(|value| value.trim().to_string())
        .unwrap_or_default()
}

pub fn has_preset_client(service: TrackerService) -> bool {
    !preset_client_id(service).is_empty()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OAuthFlow {
    /// AniList implicit grant: the token arrives in the URL fragment; our callback page forwards
    /// it to the local listener.
    AniListImplicit,
    /// MyAnimeList authorization code + PKCE (plain), exchanged for tokens.
    MyAnimeListCode,
}

#[derive(Clone, Debug, Default)]
pub struct OAuthCallback {
    pub code: Option<String>,
    pub access_token: Option<String>,
    pub expires_in: Option<u64>,
    pub state: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct MalTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: Option<u64>,
}

fn mal_form_request(form: &[(&str, &str)]) -> Result<MalTokens, String> {
    let body = form
        .iter()
        .map(|(key, value)| format!("{}={}", urlencode(key), urlencode(value)))
        .collect::<Vec<_>>()
        .join("&");
    let response = http_agent()
        .post("https://myanimelist.net/v1/oauth2/token")
        .set("Content-Type", "application/x-www-form-urlencoded")
        .set("Accept", "application/json")
        .send_string(&body)
        .map_err(http_error)?;
    let text = response.into_string().map_err(|error| error.to_string())?;
    parse_mal_token_json(&text)
}

fn parse_mal_token_json(text: &str) -> Result<MalTokens, String> {
    let value: Value = serde_json::from_str(text)
        .map_err(|error| format!("MyAnimeList token JSON error: {error}"))?;
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        let description = value
            .get("error_description")
            .and_then(Value::as_str)
            .or_else(|| value.get("message").and_then(Value::as_str))
            .unwrap_or("");
        return Err(if description.is_empty() {
            error.to_string()
        } else {
            format!("{error}: {description}")
        });
    }
    let access_token = value
        .get("access_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .ok_or_else(|| "MyAnimeList access_token missing in response".to_string())?;
    Ok(MalTokens {
        access_token,
        refresh_token: value
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .map(str::to_string),
        expires_in: value.get("expires_in").and_then(Value::as_u64),
    })
}

/// Exchanges a MyAnimeList authorization code (PKCE plain verifier) for access/refresh tokens.
pub fn exchange_mal_code(
    client_id: &str,
    client_secret: &str,
    code: &str,
    code_verifier: &str,
    redirect_uri: &str,
) -> Result<MalTokens, String> {
    let client_id = client_id.trim();
    if client_id.is_empty() {
        return Err(crate::trf!("MyAnimeList Client ID boş.", "MyAnimeList Client ID is empty.").to_string());
    }
    let mut form: Vec<(&str, &str)> = vec![
        ("client_id", client_id),
        ("grant_type", "authorization_code"),
        ("code", code.trim()),
        ("redirect_uri", redirect_uri),
        ("code_verifier", code_verifier),
    ];
    let secret = client_secret.trim();
    if !secret.is_empty() {
        form.push(("client_secret", secret));
    }
    mal_form_request(&form)
}

/// Refreshes an expired MyAnimeList access token using its refresh token.
pub fn refresh_mal_token(
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
) -> Result<MalTokens, String> {
    let client_id = client_id.trim();
    if client_id.is_empty() || refresh_token.trim().is_empty() {
        return Err(crate::trf!(
            "MyAnimeList yenileme bilgileri eksik; yeniden bağlanın.",
            "MyAnimeList refresh credentials are missing; connect again."
        )
        .to_string());
    }
    let mut form: Vec<(&str, &str)> = vec![
        ("client_id", client_id),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token.trim()),
    ];
    let secret = client_secret.trim();
    if !secret.is_empty() {
        form.push(("client_secret", secret));
    }
    mal_form_request(&form)
}

static OAUTH_NONCE: AtomicU64 = AtomicU64::new(1);

fn random_hex(bytes: usize) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut out = String::new();
    let mut counter = 0u64;
    while out.len() < bytes * 2 {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos() as u64);
        let seed = now
            ^ (u64::from(std::process::id()) << 32)
            ^ OAUTH_NONCE.fetch_add(1, Ordering::Relaxed)
            ^ counter;
        let mut hasher = DefaultHasher::new();
        seed.hash(&mut hasher);
        out.hash(&mut hasher);
        counter.hash(&mut hasher);
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{:016x}", hasher.finish());
        counter = counter.wrapping_add(1);
    }
    out.truncate(bytes * 2);
    out
}

/// PKCE code verifier for MyAnimeList (43–128 chars; plain challenge is supported by MAL).
pub fn pkce_verifier() -> String {
    random_hex(32)
}

pub fn oauth_state() -> String {
    random_hex(16)
}

pub fn mal_authorize_url(
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
) -> String {
    format!(
        "https://myanimelist.net/v1/oauth2/authorize?response_type=code&client_id={}&state={}&redirect_uri={}&code_challenge={}&code_challenge_method=plain",
        urlencode(client_id.trim()),
        urlencode(state),
        urlencode(redirect_uri),
        urlencode(code_challenge),
    )
}

/// AniList takes the redirect target from the application's registered Redirect URL; its
/// implicit-grant docs do not send a `redirect_uri` parameter (and sending one can make the
/// authorization fail with an OAuth grant error after login).
pub fn anilist_authorize_url(client_id: &str, _redirect_uri: &str) -> String {
    format!(
        "https://anilist.co/api/v2/oauth/authorize?client_id={}&response_type=token",
        urlencode(client_id.trim()),
    )
}

/// Binds the fixed loopback port used as OAuth redirect target.
pub fn bind_oauth_listener() -> Result<TcpListener, String> {
    let listener = TcpListener::bind(("127.0.0.1", OAUTH_PORT)).map_err(|error| {
        crate::trf!(
            "Yerel giriş portu ({OAUTH_PORT}) kullanılamıyor: {error}. Bu portu kullanan uygulamayı kapatıp tekrar deneyin.",
            "Local login port ({OAUTH_PORT}) is unavailable: {error}. Close the app using it and try again."
        )
        .to_string()
    })?;
    listener
        .set_nonblocking(true)
        .map_err(|error| error.to_string())?;
    Ok(listener)
}

const OAUTH_DONE_HTML: &str = r#"<!doctype html>
<html lang="tr"><meta charset="utf-8"><title>Mikeyomi</title>
<body style="font-family:sans-serif;text-align:center;padding:48px;background:#101014;color:#e8e8ee">
<h2>Mikeyomi</h2>
<p>Giriş tamamlandı. Mikeyomi'ye dönüp bu sekmeyi kapatabilirsiniz.</p>
<p style="color:#9aa">Login complete. You can return to Mikeyomi and close this tab.</p>
</body></html>"#;

const ANILIST_CALLBACK_HTML: &str = r#"<!doctype html>
<html lang="tr"><meta charset="utf-8"><title>Mikeyomi</title>
<body style="font-family:sans-serif;text-align:center;padding:48px;background:#101014;color:#e8e8ee">
<h2>Mikeyomi</h2><p>AniList oturumu aktarılıyor...</p>
<script>
var p = new URLSearchParams(location.hash.substring(1));
var token = p.get('access_token');
if (token) {
  location.replace('/finish?access_token=' + encodeURIComponent(token) + '&expires_in=' + encodeURIComponent(p.get('expires_in') || ''));
} else {
  location.replace('/finish?error=' + encodeURIComponent(p.get('error_description') || p.get('error') || 'AniList yetkilendirmesi tamamlanmadı'));
}
</script>
</body></html>"#;

fn write_http(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                if let (Some(high), Some(low)) =
                    (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
                {
                    out.push((high << 4) | low);
                    index += 3;
                } else {
                    out.push(bytes[index]);
                    index += 1;
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query(query: &str) -> HashMap<String, String> {
    query
        .split('&')
        .filter(|part| !part.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(key), percent_decode(value))
        })
        .collect()
}

/// Waits for the browser OAuth redirect on the loopback listener. AniList's callback page first
/// loads `/callback` and then forwards the URL-fragment token to `/finish`; MyAnimeList returns
/// the authorization code directly to `/callback`.
pub fn wait_for_oauth(
    listener: TcpListener,
    flow: OAuthFlow,
    expected_state: &str,
    timeout: Duration,
) -> Result<OAuthCallback, String> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
                let mut buffer = [0u8; 16384];
                let count = match stream.read(&mut buffer) {
                    Ok(count) => count,
                    Err(_) => continue,
                };
                if count == 0 {
                    continue;
                }
                let request = String::from_utf8_lossy(&buffer[..count]);
                let target = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (path, query) = target.split_once('?').unwrap_or((target, ""));
                if path == "/favicon.ico" {
                    write_http(&mut stream, "204 No Content", "text/plain", "");
                    continue;
                }
                let params = parse_query(query);
                match flow {
                    OAuthFlow::AniListImplicit => {
                        if path == "/callback" {
                            write_http(&mut stream, "200 OK", "text/html; charset=utf-8", ANILIST_CALLBACK_HTML);
                            continue;
                        }
                        if path == "/finish" {
                            write_http(&mut stream, "200 OK", "text/html; charset=utf-8", OAUTH_DONE_HTML);
                            let error = params
                                .get("error")
                                .filter(|value| !value.trim().is_empty())
                                .cloned();
                            let access_token = params
                                .get("access_token")
                                .filter(|value| !value.trim().is_empty())
                                .cloned();
                            if error.is_some() || access_token.is_some() {
                                return Ok(OAuthCallback {
                                    access_token,
                                    expires_in: params
                                        .get("expires_in")
                                        .and_then(|value| value.parse::<u64>().ok()),
                                    error,
                                    ..Default::default()
                                });
                            }
                        }
                    }
                    OAuthFlow::MyAnimeListCode => {
                        if path == "/callback" {
                            write_http(&mut stream, "200 OK", "text/html; charset=utf-8", OAUTH_DONE_HTML);
                            if let Some(error) = params
                                .get("error")
                                .filter(|value| !value.trim().is_empty())
                                .cloned()
                            {
                                return Ok(OAuthCallback {
                                    error: Some(error),
                                    ..Default::default()
                                });
                            }
                            let state = params.get("state").cloned();
                            if !expected_state.is_empty()
                                && state.as_deref() != Some(expected_state)
                            {
                                return Err(crate::trf!(
                                    "OAuth state doğrulaması başarısız; güvenlik için giriş iptal edildi.",
                                    "OAuth state verification failed; login was cancelled for safety."
                                )
                                .to_string());
                            }
                            if let Some(code) = params
                                .get("code")
                                .filter(|value| !value.trim().is_empty())
                                .cloned()
                            {
                                return Ok(OAuthCallback {
                                    code: Some(code),
                                    state,
                                    ..Default::default()
                                });
                            }
                        }
                    }
                }
                write_http(&mut stream, "404 Not Found", "text/plain; charset=utf-8", "Not found");
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(error) => {
                return Err(crate::trf!(
                    "Yerel giriş dinleyicisi hata verdi: {error}",
                    "Local login listener failed: {error}"
                )
                .to_string())
            }
        }
    }
    Err(crate::trf!(
        "Tarayıcı girişi zaman aşımına uğradı. Pencereyi kapatıp tekrar deneyin.",
        "Browser login timed out. Close the window and try again."
    )
    .to_string())
}

/// Advances a link's read progress without ever moving backwards. A `Reading` entry that reaches
/// the known total chapter count becomes `Completed`; other user-chosen statuses are preserved.
pub fn advance_progress(link: &mut TrackLink, read: u32) -> bool {
    let mut changed = false;
    if read > link.progress {
        link.progress = read;
        changed = true;
    }
    if let Some(total) = link.total {
        if total > 0 && link.progress >= total && link.status == TrackStatus::Reading {
            link.status = TrackStatus::Completed;
            changed = true;
        }
    }
    changed
}

static TRACK_JOB_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_job_id() -> u64 {
    TRACK_JOB_ID.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracking_store_roundtrip_and_status_maps() {
        let mut store = TrackingStore::default();
        store.tokens.insert("anilist".into(), "token".into());
        store.accounts.insert("anilist".into(), "reader".into());
        store.links.insert(
            "Manga".into(),
            TrackLink {
                service: TrackerService::AniList,
                remote_id: "123".into(),
                title: "Remote".into(),
                total: Some(50),
                status: TrackStatus::Paused,
                progress: 12,
                score: 8,
            },
        );
        let json = store.to_json();
        let loaded = TrackingStore::from_json(&json).unwrap();
        assert_eq!(loaded.tokens.get("anilist").map(String::as_str), Some("token"));
        assert_eq!(loaded.accounts.get("anilist").map(String::as_str), Some("reader"));
        let link = loaded.links.get("Manga").unwrap();
        assert_eq!(link.status, TrackStatus::Paused);
        assert_eq!((link.progress, link.score, link.total), (12, 8, Some(50)));
        assert_eq!(TrackStatus::Reading.anilist(), "CURRENT");
        assert_eq!(TrackStatus::Paused.mal(), "on_hold");
        assert_eq!(TrackerService::from_id("mal"), Some(TrackerService::MyAnimeList));
        assert_eq!(urlencode("one piece"), "one%20piece");
    }

    #[test]
    fn progress_only_moves_forward_and_completes_reading_entries() {
        let mut link = TrackLink {
            service: TrackerService::AniList,
            remote_id: "1".into(),
            title: "Test".into(),
            total: Some(3),
            status: TrackStatus::Reading,
            progress: 1,
            score: 0,
        };
        assert!(!advance_progress(&mut link, 1));
        assert!(advance_progress(&mut link, 2));
        assert_eq!(link.progress, 2);
        assert!(!advance_progress(&mut link, 1));
        assert_eq!(link.progress, 2);
        assert!(advance_progress(&mut link, 3));
        assert_eq!((link.progress, link.status), (3, TrackStatus::Completed));

        let mut paused = TrackLink {
            status: TrackStatus::Paused,
            progress: 0,
            total: Some(2),
            ..link
        };
        assert!(advance_progress(&mut paused, 2));
        assert_eq!((paused.progress, paused.status), (2, TrackStatus::Paused));
    }

    #[test]
    fn oauth_helpers_generate_valid_pkce_urls_and_parse_tokens() {
        let verifier = pkce_verifier();
        assert_eq!(verifier.len(), 64);
        assert!(verifier.chars().all(|c| c.is_ascii_hexdigit()));
        let state = oauth_state();
        assert_eq!(state.len(), 32);
        let mal = mal_authorize_url("12345", OAUTH_REDIRECT_URI, &state, &verifier);
        assert!(mal.starts_with("https://myanimelist.net/v1/oauth2/authorize?"));
        assert!(mal.contains("code_challenge_method=plain"));
        assert!(mal.contains("redirect_uri=http%3A%2F%2Flocalhost%3A53682%2Fcallback"));
        let anilist = anilist_authorize_url("67890", OAUTH_REDIRECT_URI);
        assert!(anilist.contains("client_id=67890"));
        assert!(anilist.contains("response_type=token"));
        let tokens = parse_mal_token_json(
            r#"{"access_token":"access","refresh_token":"refresh","expires_in":3600}"#,
        )
        .unwrap();
        assert_eq!(tokens.access_token, "access");
        assert_eq!(tokens.refresh_token.as_deref(), Some("refresh"));
        assert_eq!(tokens.expires_in, Some(3600));
        assert!(parse_mal_token_json(r#"{"error":"invalid_client","message":"bad"}"#).is_err());

        let mut store = TrackingStore::default();
        store.refresh_tokens.insert("mal".into(), "refresh".into());
        store.expires_at_ms.insert("mal".into(), 123456);
        store.client_ids.insert("mal".into(), "client".into());
        store.client_secrets.insert("mal".into(), "secret".into());
        let loaded = TrackingStore::from_json(&store.to_json()).unwrap();
        assert_eq!(loaded.refresh_tokens.get("mal").map(String::as_str), Some("refresh"));
        assert_eq!(loaded.expires_at_ms.get("mal"), Some(&123456));
        assert_eq!(loaded.client_ids.get("mal").map(String::as_str), Some("client"));
        assert_eq!(loaded.client_secrets.get("mal").map(String::as_str), Some("secret"));
    }

    #[test]
    fn oauth_listener_handles_anilist_fragment_forwarding() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            for (path, expect_script) in [
                ("/callback", true),
                ("/finish?access_token=token123&expires_in=3600", false),
            ] {
                let mut stream = TcpStream::connect(addr).unwrap();
                let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
                stream.write_all(request.as_bytes()).unwrap();
                let mut response = String::new();
                stream.read_to_string(&mut response).unwrap();
                assert!(response.starts_with("HTTP/1.1 200"));
                assert_eq!(response.contains("location.replace('/finish"), expect_script);
            }
        });
        let callback = wait_for_oauth(
            listener,
            OAuthFlow::AniListImplicit,
            "",
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(callback.access_token.as_deref(), Some("token123"));
        assert_eq!(callback.expires_in, Some(3600));
        assert!(callback.error.is_none());
        client.join().unwrap();
    }

    #[test]
    fn oauth_listener_handles_mal_code_callback() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            stream
                .write_all(b"GET /callback?code=code123&state=state456 HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            assert!(response.starts_with("HTTP/1.1 200"));
        });
        let callback = wait_for_oauth(
            listener,
            OAuthFlow::MyAnimeListCode,
            "state456",
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(callback.code.as_deref(), Some("code123"));
        assert_eq!(callback.state.as_deref(), Some("state456"));
        assert!(callback.error.is_none());
        client.join().unwrap();
    }
}
