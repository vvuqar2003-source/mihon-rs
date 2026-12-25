//! Yerel köprü: Brave/DeepL uzantısını çeviri arka ucu olarak kullanır.
//!
//! Uzantı (bridge.html) `GET /next` ile iş ister, metni bir DeepL sekmesinde
//! çevirir ve `POST /result` ile geri gönderir. `--endpoint deepl-browser://`
//! (isteğe bağlı `deepl-browser://127.0.0.1:9000`) bu köprüyü seçer.

use serde_json::{json, Value};
use crate::translate::{check_cancel, CANCEL_POLL};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const DEFAULT_PORT: u16 = 8765;
const SCHEME: &str = "deepl-browser://";
/// İki sonuç arasında uzantıya tanınan en fazla süre (sayfa toplamı için değil).
const JOB_TIMEOUT: Duration = Duration::from_secs(240);
/// Uzantı bu süre içinde iş istediyse "bağlı" sayılır.
const WORKER_WINDOW: Duration = Duration::from_secs(15);

pub fn is_bridge_endpoint(endpoint: &str) -> bool {
    endpoint.trim().to_ascii_lowercase().starts_with(SCHEME)
}

/// `deepl-browser://[host:]port/` -> port (varsayılan 8765).
pub fn parse_port(endpoint: &str) -> u16 {
    let rest = endpoint
        .trim()
        .trim_start_matches(SCHEME)
        .trim_end_matches('/');
    rest.rsplit(':')
        .next()
        .and_then(|p| p.parse().ok())
        .unwrap_or(DEFAULT_PORT)
}

struct Job {
    id: String,
    text: String,
    from: String,
    to: String,
}

struct Bridge {
    queue: Mutex<VecDeque<Job>>,
    /// Beklenen işler; uzantı yanıtlayınca `Some` olur. Sayfalar paralel
    /// çevrildiği için her çağrı yalnızca kendi sonuçlarını alır.
    results: Mutex<HashMap<String, Option<Result<String, String>>>>,
    seen: Mutex<Instant>,
    next_id: AtomicU64,
}

impl Bridge {
    fn mark_seen(&self) {
        *self.seen.lock().unwrap() = Instant::now();
    }

    fn worker_connected(&self) -> bool {
        self.seen.lock().unwrap().elapsed() < WORKER_WINDOW
    }

    /// Uzantı yakın zamanda (varsayılan 5 dk) görüldüyse işi hemen kuyruğa al:
    /// DeepL yazarken uzantı bir süre yoklama yapmayabilir; bu, isteği
    /// göndermeden önce boşuna beklememek için yeterli bir göstergedir.
    fn worker_recent(&self, window: Duration) -> bool {
        self.seen.lock().unwrap().elapsed() < window
    }
}

static BRIDGE: OnceLock<Result<Arc<Bridge>, String>> = OnceLock::new();
/// Uzantı hiç bağlanmıyorsa her sayfada 10 sn beklememek için son hatanın zamanı.
static LAST_FAIL: Mutex<Option<Instant>> = Mutex::new(None);

fn not_connected(port: u16) -> String {
    format!(
        "köprü bağlı değil (127.0.0.1:{port}). Brave'de uzantının 'Comic Translate Köprüsü' \
         sayfasını açıp Başlat'a bas."
    )
}

/// Uzantı yoklamaya başlayana kadar kısa süre bekler (60 sn içinde zaten
/// başarısız olduysa hemen hata döner, toplu çeviride sayfa başına beklemez).
fn wait_for_worker(bridge: &Bridge, port: u16, cancel: &AtomicBool) -> Result<(), String> {
    // Uzantı şu an bağlıysa geçmiş hatayı yok say (sonradan açılmış olabilir).
    if bridge.worker_connected() {
        return Ok(());
    }
    // Yakın zamanda bağlıydı: işi beklemeden kuyruğa al, uzantı boşalınca alır.
    // (Bölüm çevirisinde DeepL yazarken yoklama gecikebilir; burada beklemek
    // her sayfaya 10 sn ekliyordu.)
    if bridge.worker_recent(Duration::from_secs(300)) {
        return Ok(());
    }
    if let Some(t) = *LAST_FAIL.lock().unwrap() {
        if t.elapsed() < Duration::from_secs(60) {
            return Err(not_connected(port));
        }
    }
    let started = Instant::now();
    while !bridge.worker_connected() {
        if started.elapsed() >= Duration::from_secs(10) {
            *LAST_FAIL.lock().unwrap() = Some(Instant::now());
            return Err(not_connected(port));
        }
        check_cancel(cancel)?;
        std::thread::sleep(CANCEL_POLL);
    }
    *LAST_FAIL.lock().unwrap() = None;
    Ok(())
}

fn bridge(port: u16) -> Result<&'static Arc<Bridge>, String> {
    match BRIDGE.get_or_init(|| init(port)) {
        Ok(b) => Ok(b),
        Err(e) => Err(e.clone()),
    }
}

fn init(port: u16) -> Result<Arc<Bridge>, String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("127.0.0.1:{port} dinlenemedi: {e}"))?;
    let bridge = Arc::new(Bridge {
        queue: Mutex::new(VecDeque::new()),
        results: Mutex::new(HashMap::new()),
        seen: Mutex::new(Instant::now() - WORKER_WINDOW),
        next_id: AtomicU64::new(1),
    });
    let worker = bridge.clone();
    std::thread::spawn(move || serve(listener, worker));
    Ok(bridge)
}

fn serve(listener: TcpListener, bridge: Arc<Bridge>) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let bridge = bridge.clone();
        std::thread::spawn(move || {
            let _ = handle(stream, &bridge);
        });
    }
}

fn handle(mut stream: TcpStream, bridge: &Bridge) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(40)))?;

    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(());
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_ascii_uppercase();
    let target = parts.next().unwrap_or("/");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let path = path.to_string();

    let mut content_length = 0usize;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 {
            break;
        }
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((k, v)) = header.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body)?;
    }

    if method == "OPTIONS" {
        return respond(&mut stream, 204, "");
    }

    match (method.as_str(), path.as_str()) {
        ("GET", "/health") => {
            bridge.mark_seen();
            respond(&mut stream, 200, &json!({ "ok": true, "product": "comic-translate-rs" }).to_string())
        }
        ("GET", "/status") => {
            bridge.mark_seen();
            respond(
                &mut stream,
                200,
                &json!({ "ok": true, "worker": bridge.worker_connected() }).to_string(),
            )
        }
        ("GET", "/next") => next_job(&mut stream, bridge, query),
        ("POST", "/result") => post_result(&mut stream, bridge, &body),
        _ => respond(&mut stream, 404, "{\"error\":\"not found\"}"),
    }
}

fn next_job(stream: &mut TcpStream, bridge: &Bridge, query: &str) -> std::io::Result<()> {
    let wait = query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == "wait")
        .and_then(|(_, v)| v.parse::<u64>().ok())
        .unwrap_or(20)
        .min(30);
    let deadline = Instant::now() + Duration::from_secs(wait);
    loop {
        bridge.mark_seen();
        if let Some(job) = bridge.queue.lock().unwrap().pop_front() {
            let body = json!({
                "id": job.id,
                "text": job.text,
                "from": job.from,
                "to": job.to,
            })
            .to_string();
            return respond(stream, 200, &body);
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    respond(stream, 200, "{\"id\":null}")
}

fn post_result(stream: &mut TcpStream, bridge: &Bridge, body: &[u8]) -> std::io::Result<()> {
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("");
    if id.is_empty() {
        return respond(stream, 400, "{\"error\":\"id missing\"}");
    }
    let result = match v.get("error").and_then(|x| x.as_str()) {
        Some(e) => Err(e.to_string()),
        None => Ok(v
            .get("text")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string()),
    };
    // Artık beklenmeyen (süresi geçmiş ya da iptal edilmiş) işlerin sonucu atılır.
    if let Some(slot) = bridge.results.lock().unwrap().get_mut(id) {
        *slot = Some(result);
    }
    respond(stream, 200, "{\"ok\":true}")
}

fn respond(stream: &mut TcpStream, status: u16, body: &str) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        404 => "Not Found",
        _ => "OK",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: application/json; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
         Access-Control-Allow-Headers: Content-Type\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    if !body.is_empty() {
        stream.write_all(body.as_bytes())?;
    }
    stream.flush()
}

/// DeepL web arayüzü istek başına ~5000 karakter kabul eder; işaretler dahil
/// toplam 5000 karakteri geçmeyecek şekilde bölüyoruz.
const MAX_CHUNK_CHARS: usize = 5000;

#[derive(Default)]
struct Chunk {
    /// `texts` içindeki özgün indeksler.
    indices: Vec<usize>,
    text: String,
}

/// Blok metinlerini, aralarında `[[0]]`, `[[1]]` ... işaretleri olacak şekilde
/// DeepL'in tek istekte kaldırabileceği parçalara böler.
fn build_chunks(texts: &[String]) -> Vec<Chunk> {
    let mut chunks: Vec<Chunk> = Vec::new();
    let mut cur = Chunk::default();
    let mut chars = 0usize;
    for (i, text) in texts.iter().enumerate() {
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let added = format!("[[{}]]
", cur.indices.len()).chars().count()
            + text.chars().count()
            + 2;
        if !cur.indices.is_empty() && chars + added > MAX_CHUNK_CHARS {
            chunks.push(std::mem::take(&mut cur));
            chars = 0;
        }
        cur.text.push_str(&format!("[[{}]]
", cur.indices.len()));
        cur.text.push_str(text);
        cur.text.push_str("

");
        chars += added;
        cur.indices.push(i);
    }
    if !cur.indices.is_empty() {
        chunks.push(cur);
    }
    chunks
}

struct Marker {
    num: usize,
    start: usize,
    end: usize,
}

/// DeepL'in araya boşluk koyabileceği `[[0]]` işaretlerini toleranslı bulur.
fn find_markers(s: &str) -> Vec<Marker> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 3 < b.len() {
        if b[i] != b'[' {
            i += 1;
            continue;
        }
        let start = i;
        let mut j = i + 1;
        while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
            j += 1;
        }
        if j >= b.len() || b[j] != b'[' {
            i += 1;
            continue;
        }
        j += 1;
        while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
            j += 1;
        }
        let num_start = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j == num_start {
            i += 1;
            continue;
        }
        let Ok(num) = s[num_start..j].parse::<usize>() else {
            i += 1;
            continue;
        };
        while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
            j += 1;
        }
        if j >= b.len() || b[j] != b']' {
            i += 1;
            continue;
        }
        j += 1;
        while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
            j += 1;
        }
        if j >= b.len() || b[j] != b']' {
            i += 1;
            continue;
        }
        out.push(Marker { num, start, end: j + 1 });
        i = j + 1;
    }
    out
}

/// Toplu çeviri yanıtını işaretlere göre bloklara ayırır. İşaretler eksik,
/// sırasız ya da bozuksa `None` döner (çağıran tek tek çevirmeye düşer).
fn parse_chunk(translated: &str, count: usize) -> Option<Vec<String>> {
    let markers = find_markers(translated);
    if markers.len() != count {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for (k, marker) in markers.iter().enumerate() {
        if marker.num != k {
            return None;
        }
        let end = markers.get(k + 1).map(|m| m.start).unwrap_or(translated.len());
        if marker.end > end {
            return None;
        }
        out.push(translated[marker.end..end].trim().to_string());
    }
    Some(out)
}

fn enqueue(bridge: &Bridge, text: &str, from: &str, to: &str) -> String {
    let id = bridge.next_id.fetch_add(1, Ordering::Relaxed).to_string();
    bridge.results.lock().unwrap().insert(id.clone(), None);
    bridge.queue.lock().unwrap().push_back(Job {
        id: id.clone(),
        text: text.to_string(),
        from: from.to_string(),
        to: to.to_string(),
    });
    id
}

/// İşleri bekler; süresi geçenleri ve iptal edilenleri kuyruktan çıkarır.
/// Dönen haritada olmayan id'ler zaman aşımına uğramıştır.
fn wait_results(
    bridge: &Bridge,
    ids: &[String],
    cancel: &AtomicBool,
) -> Result<HashMap<String, Result<String, String>>, String> {
    let mut got: HashMap<String, Result<String, String>> = HashMap::new();
    let mut deadline = Instant::now() + JOB_TIMEOUT;
    let mut cancelled = Ok(());
    while got.len() < ids.len() && Instant::now() < deadline {
        cancelled = check_cancel(cancel);
        if cancelled.is_err() {
            break;
        }
        let before = got.len();
        {
            let mut results = bridge.results.lock().unwrap();
            for id in ids {
                if let Some(Some(_)) = results.get(id) {
                    got.insert(id.clone(), results.remove(id).flatten().unwrap());
                }
            }
        }
        if got.len() > before {
            // ilerleme var: süre her sonuçta yeniden başlar
            deadline = Instant::now() + JOB_TIMEOUT;
        } else {
            std::thread::sleep(CANCEL_POLL);
        }
    }
    if got.len() < ids.len() {
        // uzantı boşuna çevirmesin
        bridge.queue.lock().unwrap().retain(|job| !ids.contains(&job.id));
        bridge.results.lock().unwrap().retain(|id, _| !ids.contains(id));
    }
    cancelled.map(|()| got)
}

/// Metinleri uzantıya çevirtir. Girdi sırasıyla aynı uzunlukta sonuç döner;
/// çevrilemeyen öğeler boş string olur.
///
/// Bloklar tek tek değil, `[[n]]` işaretleriyle birleştirilip 4500 karakterlik
/// DeepL istekleri hâlinde gönderilir. Yanıt ayrıştırılamazsa o bloklar tek tek
/// yeniden denenir.
pub fn translate(
    texts: &[String],
    from: &str,
    to: &str,
    port: u16,
    cancel: &AtomicBool,
) -> Result<Vec<String>, String> {
    let bridge = bridge(port)?;
    wait_for_worker(bridge, port, cancel)?;

    let chunks = build_chunks(texts);
    if chunks.is_empty() {
        return Ok(vec![String::new(); texts.len()]);
    }

    // 1) Toplu istekler
    let ids: Vec<String> = chunks.iter().map(|c| enqueue(bridge, &c.text, from, to)).collect();
    let mut got = wait_results(bridge, &ids, cancel)?;

    let mut out = vec![String::new(); texts.len()];
    let mut failed: Vec<usize> = Vec::new();
    for (chunk, id) in chunks.iter().zip(ids.iter()) {
        match got.remove(id) {
            Some(Ok(translated)) => match parse_chunk(&translated, chunk.indices.len()) {
                Some(parts) => {
                    for (k, &index) in chunk.indices.iter().enumerate() {
                        out[index] = parts[k].clone();
                    }
                }
                None => {
                    eprintln!("[deepl-browser] toplu yanıt ayrıştırılamadı, tek tek deneniyor");
                    failed.extend(chunk.indices.iter().copied());
                }
            },
            Some(Err(e)) => {
                // DeepL'in kendisi hata verdiyse tek tek denemek aynı hatayı
                // tekrarlar; yalnızca işaret ayrıştırma sorununda yedeğe düş.
                eprintln!("[deepl-browser] toplu çeviri hatası: {e}");
            }
            None => {}
        }
    }

    // 2) Ayrıştırılamayan / hata veren bloklar için tek tek yedek
    if !failed.is_empty() {
        let ids: Vec<String> = failed
            .iter()
            .map(|&i| enqueue(bridge, texts[i].trim(), from, to))
            .collect();
        let mut got = wait_results(bridge, &ids, cancel)?;
        for (k, id) in ids.iter().enumerate() {
            match got.remove(id) {
                Some(Ok(text)) => out[failed[k]] = text.trim().to_string(),
                Some(Err(e)) => eprintln!("[deepl-browser] çeviri hatası: {e}"),
                None => {}
            }
        }
    }

    let nonempty = texts.iter().filter(|t| !t.trim().is_empty()).count();
    let translated = out.iter().filter(|t| !t.trim().is_empty()).count();
    if translated == 0 && nonempty > 0 {
        return Err("hiçbir metin çevrilemedi (DeepL sekmesi kapalı ya da limit/captcha)".into());
    }
    if translated < nonempty {
        eprintln!("[deepl-browser] {}/{} metin çevrilemedi", nonempty - translated, nonempty);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;

    const CRLF: &str = "\r\n";

    fn http(port: u16, method: &str, path: &str, body: Option<&str>) -> Option<String> {
        let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        let body = body.unwrap_or("");
        write!(
            s,
            "{method} {path} HTTP/1.1{CRLF}Host: 127.0.0.1{CRLF}Content-Length: {}{CRLF}Connection: close{CRLF}{CRLF}{body}",
            body.len()
        )
        .ok()?;
        let mut r = String::new();
        s.read_to_string(&mut r).ok()?;
        let sep = format!("{CRLF}{CRLF}");
        r.split_once(&sep).map(|(_, b)| b.to_string())
    }

    /// DeepL gibi davranır: toplu metni işaretleriyle birlikte aynen döndürür;
    /// "FALLBACK" içeren toplu metinde işaretleri bozar (tek tek yedek testi).
    fn fake_worker(port: u16, stop: Arc<AtomicBool>) {
        while !stop.load(Ordering::Relaxed) {
            let Some(body) = http(port, "GET", "/next?wait=1", None) else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            let Ok(v) = serde_json::from_str::<Value>(&body) else {
                continue;
            };
            let Some(id) = v["id"].as_str() else {
                continue;
            };
            let text = v["text"].as_str().unwrap_or("");
            let result = if text.trim_start().starts_with("[[") {
                if text.contains("FALLBACK") {
                    "bozuk yanıt".to_string()
                } else {
                    text.to_string()
                }
            } else {
                format!("TR:{text}")
            };
            let payload = json!({ "id": id, "text": result }).to_string();
            let _ = http(port, "POST", "/result", Some(&payload));
        }
    }

    /// Tek test: `bridge()` süreç genelinde tek portu kilitler.
    #[test]
    fn batching_roundtrip_and_fallback() {
        let port = 18765;
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let stop = stop.clone();
            std::thread::spawn(move || fake_worker(port, stop))
        };

        let go = AtomicBool::new(false);
        let texts = vec!["hello".to_string(), "world".to_string()];
        assert_eq!(translate(&texts, "ja", "tr", port, &go).unwrap(), vec!["hello", "world"]);

        let long = vec!["A".repeat(3000), "B".repeat(3000), "C".repeat(3000)];
        let out = translate(&long, "en", "tr", port, &go).unwrap();
        assert_eq!(out, long);

        let fallback = vec!["FALLBACK-one".to_string(), "FALLBACK-two".to_string()];
        assert_eq!(
            translate(&fallback, "en", "tr", port, &go).unwrap(),
            vec!["TR:FALLBACK-one", "TR:FALLBACK-two"]
        );

        // İki sayfa aynı anda çevrilirken birbirinin sonucunu almaz.
        std::thread::scope(|scope| {
            for page in 0..4 {
                let go = &go;
                scope.spawn(move || {
                    let texts = vec![format!("page {page}")];
                    assert_eq!(translate(&texts, "en", "tr", port, go).unwrap(), texts);
                });
            }
        });

        stop.store(true, Ordering::Relaxed);
        worker.join().unwrap();

        // Uzantı yanıt vermezken iptal beklemeyi bitirir ve kuyruğu boşaltır.
        std::thread::scope(|scope| {
            let job = scope.spawn(|| translate(&texts, "en", "tr", port, &go));
            let bridge = bridge(port).unwrap();
            while bridge.queue.lock().unwrap().is_empty() {
                std::thread::yield_now();
            }
            let started = Instant::now();
            go.store(true, Ordering::Relaxed);
            assert!(job.join().unwrap().is_err());
            assert!(started.elapsed() < Duration::from_secs(5));
            assert!(bridge.queue.lock().unwrap().is_empty());
            assert!(bridge.results.lock().unwrap().is_empty());
        });
    }
}
