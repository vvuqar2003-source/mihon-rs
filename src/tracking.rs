//! Tracker integration (AniList and MyAnimeList) with local link persistence.
//!
//! Authentication uses user-supplied API access tokens stored locally in `tracking.json`.
//! Linked manga sync automatically when reading progress reaches a new completed chapter.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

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
        Ok(Self {
            tokens: string_map("tokens"),
            accounts: string_map("accounts"),
            links,
        })
    }
}

fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout(Duration::from_secs(25))
        .build()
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
}
