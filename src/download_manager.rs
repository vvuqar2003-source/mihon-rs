//! Segmented (multi-connection) HTTP download manager.
//!
//! Files are split into N byte ranges using HTTP `Range: bytes=start-end` requests, downloaded in
//! parallel over separate connections and merged in order. Completed chunks are persisted under
//! `%LOCALAPPDATA%\mikeyomi\download_parts\<url-hash>\` so a cancelled or interrupted download
//! resumes from the chunks that already finished. Servers without Range support (or a single
//! connection setting) transparently fall back to a normal GET.

use crate::extensions;
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// Smallest chunk size when splitting; tiny images still get a few parallel ranges.
const MIN_SEGMENT_SIZE: u64 = 8 * 1024;
const RETRY_ATTEMPTS: usize = 3;

fn fnv1a_hex(text: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn parts_root() -> PathBuf {
    crate::app_paths::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("download_parts")
}

pub(crate) fn parts_dir(url: &str) -> PathBuf {
    parts_root().join(fnv1a_hex(url))
}

fn chunk_path(dir: &Path, index: usize) -> PathBuf {
    dir.join(format!("part-{index:03}.bin"))
}

#[derive(Clone, Debug)]
struct Segment {
    index: usize,
    start: u64,
    end: u64,
}

impl Segment {
    fn len(&self) -> u64 {
        self.end.saturating_sub(self.start) + 1
    }
}

/// Splits `total` bytes into at most `connections` contiguous range segments.
fn build_segments(total: u64, connections: usize) -> Vec<Segment> {
    if total == 0 {
        return Vec::new();
    }
    let wanted = connections.max(1) as u64;
    let by_size = ((total + MIN_SEGMENT_SIZE - 1) / MIN_SEGMENT_SIZE).max(1);
    let count = wanted.min(by_size).max(1);
    let chunk = (total + count - 1) / count;
    let mut segments = Vec::new();
    let mut start = 0u64;
    let mut index = 0usize;
    while start < total {
        let end = (start + chunk - 1).min(total - 1);
        segments.push(Segment { index, start, end });
        index += 1;
        start = end + 1;
    }
    segments
}

fn parse_content_range_total(value: &str) -> Option<u64> {
    let (_, total) = value.rsplit_once('/')?;
    let total = total.trim();
    if total == "*" {
        return None;
    }
    total.parse::<u64>().ok()
}

fn range_request(agent: &ureq::Agent, url: &str, start: u64, end: u64) -> Result<ureq::Response, ureq::Error> {
    agent
        .get(url)
        .set("Range", &format!("bytes={start}-{end}"))
        .set("Accept-Encoding", "identity")
        .call()
}

fn fetch_full(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
    let mut last_error = String::new();
    for attempt in 1..=RETRY_ATTEMPTS {
        match agent
            .get(url)
            .set("Accept-Encoding", "identity")
            .call()
        {
            Ok(response) => {
                let mut bytes = Vec::new();
                response
                    .into_reader()
                    .read_to_end(&mut bytes)
                    .map_err(|e| crate::trf!("yanıt okunamadı ({url}): {e}", "could not read response ({url}): {e}"))?;
                return Ok(bytes);
            }
            Err(ureq::Error::Status(code, _)) => {
                return Err(format!("HTTP {code}: {url}"));
            }
            Err(ureq::Error::Transport(error)) => {
                last_error = crate::trf!("ağ hatası ({url}): {error}", "network error ({url}): {error}");
                if attempt < RETRY_ATTEMPTS {
                    std::thread::sleep(Duration::from_millis(300 * attempt as u64));
                }
            }
            Err(error) => return Err(crate::trf!("ağ hatası ({url}): {error}", "network error ({url}): {error}")),
        }
    }
    Err(last_error)
}

enum Probe {
    /// Server answered 206 to a 1-byte range probe and reported the full size.
    Range { total: u64, validator: String },
    /// Server ignored Range (200) and already returned the complete body.
    Full(Vec<u8>),
}

fn probe(agent: &ureq::Agent, url: &str) -> Result<Probe, String> {
    let mut last_error = String::new();
    for attempt in 1..=RETRY_ATTEMPTS {
        match range_request(agent, url, 0, 0) {
            Ok(response) => {
                let status = response.status();
                if status == 206 {
                    let total = response
                        .header("Content-Range")
                        .and_then(parse_content_range_total);
                    let validator = response
                        .header("ETag")
                        .or_else(|| response.header("Last-Modified"))
                        .unwrap_or("")
                        .to_string();
                    // Drain the tiny probe body so the connection can be reused.
                    let mut sink = Vec::new();
                    let _ = response.into_reader().read_to_end(&mut sink);
                    if let Some(total) = total {
                        if total > 0 {
                            return Ok(Probe::Range { total, validator });
                        }
                    }
                    return fetch_full(agent, url).map(Probe::Full);
                }
                if status == 200 {
                    let mut bytes = Vec::new();
                    response
                        .into_reader()
                        .read_to_end(&mut bytes)
                        .map_err(|e| crate::trf!("yanıt okunamadı ({url}): {e}", "could not read response ({url}): {e}"))?;
                    return Ok(Probe::Full(bytes));
                }
                return fetch_full(agent, url).map(Probe::Full);
            }
            Err(ureq::Error::Status(_, _)) => {
                // Odd servers reject the probe range; a normal GET is the safest fallback.
                return fetch_full(agent, url).map(Probe::Full);
            }
            Err(ureq::Error::Transport(error)) => {
                last_error = crate::trf!("ağ hatası ({url}): {error}", "network error ({url}): {error}");
                if attempt < RETRY_ATTEMPTS {
                    std::thread::sleep(Duration::from_millis(300 * attempt as u64));
                }
            }
            Err(error) => {
                last_error = crate::trf!("ağ hatası ({url}): {error}", "network error ({url}): {error}");
                break;
            }
        }
    }
    Err(last_error)
}

fn meta_text(url: &str, total: u64, segments: usize, validator: &str) -> String {
    json!({
        "url": url,
        "total": total,
        "segments": segments,
        "validator": validator,
    })
    .to_string()
}

fn meta_matches(dir: &Path, url: &str, total: u64, segments: usize, validator: &str) -> bool {
    let Ok(text) = fs::read_to_string(dir.join("meta.json")) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return false;
    };
    value.get("url").and_then(Value::as_str) == Some(url)
        && value.get("total").and_then(Value::as_u64) == Some(total)
        && value.get("segments").and_then(Value::as_u64) == Some(segments as u64)
        && value.get("validator").and_then(Value::as_str) == Some(validator)
}

fn valid_chunk(path: &Path, expected: u64) -> bool {
    fs::metadata(path)
        .map(|meta| meta.is_file() && meta.len() == expected)
        .unwrap_or(false)
}

fn download_segment(
    agent: &ureq::Agent,
    url: &str,
    segment: &Segment,
    dir: &Path,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let expected = segment.len();
    let final_path = chunk_path(dir, segment.index);
    let tmp_path = dir.join(format!("part-{:03}.tmp", segment.index));
    let mut last_error = String::new();
    for attempt in 1..=RETRY_ATTEMPTS {
        if cancel.load(Ordering::Relaxed) {
            return Err(crate::i18n::t("indirme iptal edildi").to_string());
        }
        let outcome: Result<(), String> = (|| {
            let response = range_request(agent, url, segment.start, segment.end)
                .map_err(|error| match error {
                    ureq::Error::Status(code, _) => format!("HTTP {code}"),
                    ureq::Error::Transport(error) => crate::trf!("ağ hatası: {error}", "network error: {error}"),
                    other => crate::trf!("ağ hatası: {other}", "network error: {other}"),
                })?;
            if response.status() != 206 {
                return Err(format!("RANGE_UNSUPPORTED: HTTP {}", response.status()));
            }
            if let Some(content_range) = response.header("Content-Range") {
                let prefix = format!("bytes {}-{}", segment.start, segment.end);
                if !content_range.starts_with(&prefix) {
                    return Err(crate::trf!("beklenmeyen Content-Range: {content_range} (beklenen {prefix})", "unexpected Content-Range: {content_range} (expected {prefix})"));
                }
            }
            let mut file = File::create(&tmp_path)
                .map_err(|e| crate::trf!("parça dosyası açılamadı: {e}", "could not open part file: {e}"))?;
            let mut reader = response.into_reader();
            let mut buffer = [0u8; 64 * 1024];
            let mut written = 0u64;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    drop(file);
                    let _ = fs::remove_file(&tmp_path);
                    return Err(crate::i18n::t("indirme iptal edildi").to_string());
                }
                let read = reader
                    .read(&mut buffer)
                    .map_err(|e| crate::trf!("parça okunamadı: {e}", "could not read part: {e}"))?;
                if read == 0 {
                    break;
                }
                file.write_all(&buffer[..read])
                    .map_err(|e| crate::trf!("parça yazılamadı: {e}", "could not write part: {e}"))?;
                written += read as u64;
            }
            if written != expected {
                drop(file);
                let _ = fs::remove_file(&tmp_path);
                return Err(crate::trf!("eksik parça: {written}/{expected} bayt", "incomplete part: {written}/{expected} bytes"));
            }
            let _ = file.sync_all();
            drop(file);
            if final_path.exists() {
                let _ = fs::remove_file(&final_path);
            }
            fs::rename(&tmp_path, &final_path)
                .map_err(|e| crate::trf!("parça kaydedilemedi: {e}", "could not save part: {e}"))?;
            Ok(())
        })();
        match outcome {
            Ok(()) => return Ok(()),
            Err(error) => {
                if cancel.load(Ordering::Relaxed) || error.starts_with("RANGE_UNSUPPORTED") {
                    let _ = fs::remove_file(&tmp_path);
                    return Err(error);
                }
                last_error = error;
                if attempt < RETRY_ATTEMPTS {
                    std::thread::sleep(Duration::from_millis(250 * attempt as u64));
                }
            }
        }
    }
    let _ = fs::remove_file(&tmp_path);
    Err(last_error)
}

/// Downloads `url` with `connections` parallel range connections (1 = normal single GET) and
/// returns the complete body. Cancellation is cooperative through `cancel`; completed chunks are
/// kept on disk so the next call resumes.
pub fn download(url: &str, connections: usize, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    let agent = extensions::agent()?;
    let connections = connections.clamp(1, crate::settings::MAX_DOWNLOAD_CONNECTIONS);
    if connections <= 1 {
        return fetch_full(&agent, url);
    }
    let (total, validator) = match probe(&agent, url)? {
        Probe::Full(bytes) => return Ok(bytes),
        Probe::Range { total, validator } => (total, validator),
    };
    let segments = build_segments(total, connections);
    if segments.len() <= 1 {
        return fetch_full(&agent, url);
    }
    let dir = parts_dir(url);
    if dir.exists() && !meta_matches(&dir, url, total, segments.len(), &validator) {
        let _ = fs::remove_dir_all(&dir);
    }
    fs::create_dir_all(&dir).map_err(|e| crate::trf!("indirme klasörü oluşturulamadı: {e}", "could not create download folder: {e}"))?;
    let meta_path = dir.join("meta.json");
    if !meta_path.is_file() {
        fs::write(&meta_path, meta_text(url, total, segments.len(), &validator))
            .map_err(|e| crate::trf!("indirme bilgisi yazılamadı: {e}", "could not write download info: {e}"))?;
    }
    let mut pending: Vec<usize> = Vec::new();
    for segment in &segments {
        let path = chunk_path(&dir, segment.index);
        if !valid_chunk(&path, segment.len()) {
            let _ = fs::remove_file(&path);
            pending.push(segment.index);
        }
    }
    if !pending.is_empty() {
        let next = AtomicUsize::new(0);
        let error: Mutex<Option<String>> = Mutex::new(None);
        let workers = connections.min(pending.len()).max(1);
        let agent_ref = &agent;
        let pending_ref = &pending;
        let segments_ref = &segments;
        let dir_ref = &dir;
        let next_ref = &next;
        let error_ref = &error;
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(move || loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    if error_ref.lock().map(|guard| guard.is_some()).unwrap_or(true) {
                        break;
                    }
                    let slot = next_ref.fetch_add(1, Ordering::Relaxed);
                    let Some(&segment_index) = pending_ref.get(slot) else {
                        break;
                    };
                    let Some(segment) = segments_ref.get(segment_index) else {
                        continue;
                    };
                    if let Err(failure) =
                        download_segment(agent_ref, url, segment, dir_ref, cancel)
                    {
                        if let Ok(mut guard) = error_ref.lock() {
                            if guard.is_none() {
                                *guard = Some(failure);
                            }
                        }
                        break;
                    }
                });
            }
        });
        if cancel.load(Ordering::Relaxed) {
            return Err(crate::i18n::t("indirme iptal edildi").to_string());
        }
        if let Some(failure) = error.into_inner().ok().flatten() {
            if failure.starts_with("RANGE_UNSUPPORTED") {
                let _ = fs::remove_dir_all(&dir);
                return fetch_full(&agent, url);
            }
            return Err(failure);
        }
    }
    // Merge the chunks in byte order.
    let mut output = Vec::with_capacity(total as usize);
    for segment in &segments {
        let path = chunk_path(&dir, segment.index);
        let mut file =
            File::open(&path).map_err(|e| crate::trf!("parça açılamadı ({}): {e}", "could not open part ({}): {e}", path.display()))?;
        file.read_to_end(&mut output)
            .map_err(|e| crate::trf!("parça okunamadı: {e}", "could not read part: {e}"))?;
    }
    if output.len() as u64 != total {
        return Err(crate::trf!("birleştirilen dosya boyutu tutmuyor: {} / {}", "merged file size mismatch: {} / {}", output.len(),
            total
        ));
    }
    let _ = fs::remove_dir_all(&dir);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;

    struct TestServer {
        base_url: String,
        stop: Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
        range_requests: Arc<AtomicUsize>,
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn start_server(payload: Vec<u8>, support_ranges: bool) -> TestServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let range_requests = Arc::new(AtomicUsize::new(0));
        let range_counter = range_requests.clone();
        let payload = Arc::new(payload);
        let handle = std::thread::spawn(move || {
            while !stop_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let payload = payload.clone();
                        let range_counter = range_counter.clone();
                        std::thread::spawn(move || {
                            serve_connection(stream, &payload, support_ranges, &range_counter);
                        });
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(3));
                    }
                    Err(_) => break,
                }
            }
        });
        TestServer {
            base_url: format!("http://{addr}"),
            stop,
            handle: Some(handle),
            range_requests,
        }
    }

    fn serve_connection(
        mut stream: TcpStream,
        payload: &[u8],
        support_ranges: bool,
        range_requests: &AtomicUsize,
    ) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let clone = match stream.try_clone() {
            Ok(clone) => clone,
            Err(_) => return,
        };
        let mut reader = BufReader::new(clone);
        let mut request_line = String::new();
        if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
            return;
        }
        let mut range: Option<(u64, u64)> = None;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            let trimmed = line.trim_end();
            if trimmed.is_empty() {
                break;
            }
            if let Some((name, value)) = trimmed.split_once(':') {
                if name.eq_ignore_ascii_case("range") {
                    if let Some(spec) = value.trim().strip_prefix("bytes=") {
                        if let Some((start, end)) = spec.split_once('-') {
                            if let (Ok(start), Ok(end)) =
                                (start.trim().parse::<u64>(), end.trim().parse::<u64>())
                            {
                                range = Some((start, end));
                            }
                        }
                    }
                }
            }
        }
        let total = payload.len() as u64;
        if support_ranges {
            if let Some((start, end)) = range {
                range_requests.fetch_add(1, Ordering::Relaxed);
                let end = end.min(total.saturating_sub(1));
                if start > end || start >= total {
                    let _ = stream.write_all(
                        b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    return;
                }
                let body = &payload[start as usize..=end as usize];
                let headers = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{total}\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(headers.as_bytes());
                let _ = stream.write_all(body);
                return;
            }
        }
        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        let _ = stream.write_all(headers.as_bytes());
        let _ = stream.write_all(payload);
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| ((i * 31 + 7) % 251) as u8).collect()
    }

    #[test]
    fn segmented_download_uses_ranges_and_merges_in_order() {
        let payload = pattern(300_000);
        let server = start_server(payload.clone(), true);
        let url = format!("{}/image.bin", server.base_url);
        let cancel = AtomicBool::new(false);
        let bytes = download(&url, 8, &cancel).unwrap();
        assert_eq!(bytes, payload);
        // Probe (bytes=0-0) + up to 8 chunk requests, never a single full GET.
        let requests = server.range_requests.load(Ordering::Relaxed);
        assert!(requests >= 3, "expected parallel range requests, got {requests}");
        assert!(!parts_dir(&url).exists(), "parts dir must be removed after merge");
    }

    #[test]
    fn completed_chunks_are_reused_for_resume() {
        let payload = pattern(160_000);
        let server = start_server(payload.clone(), true);
        let url = format!("{}/resume.bin", server.base_url);
        let total = payload.len() as u64;
        let segments = build_segments(total, 8);
        assert!(segments.len() >= 4);
        let dir = parts_dir(&url);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("meta.json"), meta_text(&url, total, segments.len(), "")).unwrap();
        let first = &segments[0];
        fs::write(
            chunk_path(&dir, first.index),
            &payload[first.start as usize..=first.end as usize],
        )
        .unwrap();
        let cancel = AtomicBool::new(false);
        let bytes = download(&url, 8, &cancel).unwrap();
        assert_eq!(bytes, payload);
        // 1 probe + every segment except the pre-existing first one.
        let requests = server.range_requests.load(Ordering::Relaxed);
        assert_eq!(requests, segments.len());
        assert!(!dir.exists());
    }

    #[test]
    fn server_without_range_support_falls_back_to_full_body() {
        let payload = pattern(90_000);
        let server = start_server(payload.clone(), false);
        let url = format!("{}/plain.bin", server.base_url);
        let cancel = AtomicBool::new(false);
        let bytes = download(&url, 8, &cancel).unwrap();
        assert_eq!(bytes, payload);
        assert_eq!(server.range_requests.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn single_connection_uses_one_plain_get() {
        let payload = pattern(50_000);
        let server = start_server(payload.clone(), true);
        let url = format!("{}/single.bin", server.base_url);
        let cancel = AtomicBool::new(false);
        let bytes = download(&url, 1, &cancel).unwrap();
        assert_eq!(bytes, payload);
        assert_eq!(server.range_requests.load(Ordering::Relaxed), 0);
    }
}
