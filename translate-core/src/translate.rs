//! Translation backends: free Google Translate (gtx) and OpenAI-compatible APIs.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;

const GOOGLE_BATCH_URL: &str = "https://clients5.google.com/translate_a/t";
const GOOGLE_SINGLE_URL: &str = "https://translate.googleapis.com/translate_a/single";
/// How often waiting code looks at the cancel flag.
pub(crate) const CANCEL_POLL: Duration = Duration::from_millis(50);

/// Why a translation request failed.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Failure {
    /// The service is unreachable or refuses further requests (HTTP 429), or
    /// the job was cancelled: more requests for this page cannot help.
    Stop(String),
    /// This request failed; a smaller one may still work.
    Request(String),
}

impl Failure {
    fn message(self) -> String {
        match self {
            Failure::Stop(message) | Failure::Request(message) => message,
        }
    }
}

impl From<ureq::Error> for Failure {
    fn from(error: ureq::Error) -> Self {
        // The error's own text contains the whole URL, page text included.
        match error {
            ureq::Error::Status(429, _) => Failure::Stop("HTTP 429 (too many requests)".into()),
            ureq::Error::Status(code, _) => Failure::Request(format!("HTTP {code}")),
            ureq::Error::Transport(transport) => Failure::Stop(match transport.message() {
                Some(message) => format!("{}: {message}", transport.kind()),
                None => transport.kind().to_string(),
            }),
        }
    }
}

pub(crate) fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    Ok(())
}

fn pause(ms: u64, cancel: &AtomicBool) -> Result<(), Failure> {
    let until = std::time::Instant::now() + Duration::from_millis(ms);
    loop {
        check_cancel(cancel).map_err(Failure::Stop)?;
        let left = until.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(CANCEL_POLL));
    }
}

/// Runs one blocking request on its own thread so that cancelling returns at
/// once; an abandoned request ends by itself at its timeout.
fn send(
    cancel: &AtomicBool,
    request: impl FnOnce() -> Result<ureq::Response, ureq::Error> + Send + 'static,
) -> Result<String, Failure> {
    check_cancel(cancel).map_err(Failure::Stop)?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let body = request().map_err(Failure::from).and_then(|response| {
            response
                .into_string()
                .map_err(|e| Failure::Stop(e.to_string()))
        });
        let _ = tx.send(body);
    });
    loop {
        match rx.recv_timeout(CANCEL_POLL) {
            Ok(body) => return body,
            Err(RecvTimeoutError::Timeout) => check_cancel(cancel).map_err(Failure::Stop)?,
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Failure::Stop("request thread stopped".into()))
            }
        }
    }
}

/// GETs `url` and hands the JSON reply to `parse`, trying up to three times.
fn get_with_retries<T>(
    url: &str,
    timeout: Duration,
    backoff_ms: u64,
    cancel: &AtomicBool,
    parse: impl Fn(&Value) -> Option<T>,
) -> Result<T, Failure> {
    let mut last = Failure::Request("no attempt made".into());
    for attempt in 0..3 {
        if attempt > 0 {
            pause(backoff_ms * attempt, cancel)?;
        }
        let request = ureq::get(url).set("User-Agent", "Mozilla/5.0").timeout(timeout);
        last = match send(cancel, move || request.call()) {
            Ok(body) => match serde_json::from_str(&body).ok().as_ref().and_then(&parse) {
                Some(value) => return Ok(value),
                None => Failure::Request("unexpected response".into()),
            },
            Err(failure) => failure,
        };
    }
    check_cancel(cancel).map_err(Failure::Stop)?;
    Err(last)
}

/// Map a human language name (as used by Comic Translate's UI) to a code.
pub fn lang_code(name: &str) -> String {
    let table: &[(&str, &str)] = &[
        ("auto", "auto"),
        ("japanese", "ja"),
        ("korean", "ko"),
        ("chinese", "zh-CN"),
        ("simplified chinese", "zh-CN"),
        ("traditional chinese", "zh-TW"),
        ("english", "en"),
        ("french", "fr"),
        ("russian", "ru"),
        ("german", "de"),
        ("dutch", "nl"),
        ("spanish", "es"),
        ("italian", "it"),
        ("portuguese", "pt"),
        ("brazilian portuguese", "pt"),
        ("turkish", "tr"),
        ("polish", "pl"),
        ("thai", "th"),
        ("vietnamese", "vi"),
        ("hungarian", "hu"),
        ("indonesian", "id"),
        ("finnish", "fi"),
        ("arabic", "ar"),
        ("hebrew", "he"),
        ("czech", "cs"),
        ("croatian", "hr"),
        ("persian", "fa"),
        ("romanian", "ro"),
        ("mongolian", "mn"),
        ("ukrainian", "uk"),
        ("greek", "el"),
        ("danish", "da"),
        ("swedish", "sv"),
        ("norwegian", "no"),
    ];
    let n = name.trim().to_ascii_lowercase();
    for (k, v) in table {
        if *k == n {
            return (*v).to_string();
        }
    }
    // Substring matching only for reasonably long names, so short codes like
    // "or" cannot accidentally match "korean".
    if n.len() >= 4 {
        for (k, v) in table {
            if k.contains(&n) || n.contains(*k) {
                return (*v).to_string();
            }
        }
    }
    let bytes = n.as_bytes();
    if bytes.len() == 2 && bytes.iter().all(|b| b.is_ascii_alphabetic()) {
        return n;
    }
    "en".to_string()
}

pub struct GoogleTranslator {
    pub sl: String,
    pub tl: String,
    batch_url: String,
    single_url: String,
}

impl GoogleTranslator {
    pub fn new(sl: &str, tl: &str) -> Self {
        Self {
            sl: lang_code(sl),
            tl: lang_code(tl),
            batch_url: GOOGLE_BATCH_URL.into(),
            single_url: GOOGLE_SINGLE_URL.into(),
        }
    }

    /// Batch-translate several strings, chunking the request to stay within
    /// URL limits. Falls back to per-item requests when a batch is rejected;
    /// items that still fail stay empty. An unreachable or rate-limiting
    /// service and a cancelled job end the whole batch with an error.
    pub fn translate_batch(
        &self,
        texts: &[String],
        cancel: &AtomicBool,
    ) -> Result<Vec<String>, String> {
        let mut out = vec![String::new(); texts.len()];
        let mut start = 0;
        while start < texts.len() {
            let mut end = start;
            let mut len = 0usize;
            while end < texts.len() && (len + texts[end].len() < 2500 || end == start) {
                len += texts[end].len() + 7;
                end += 1;
            }
            let chunk = &texts[start..end];
            match self.batch_once(chunk, cancel) {
                Ok(v) if v.len() == chunk.len() => {
                    for (i, s) in v.into_iter().enumerate() {
                        out[start + i] = s;
                    }
                }
                Err(Failure::Stop(message)) => return Err(message),
                _ => {
                    for (i, t) in chunk.iter().enumerate() {
                        match self.translate(t, cancel) {
                            Ok(s) => out[start + i] = s,
                            Err(Failure::Stop(message)) => return Err(message),
                            Err(Failure::Request(message)) => {
                                eprintln!("[translate] google error: {message}")
                            }
                        }
                    }
                }
            }
            start = end;
            pause(150, cancel).map_err(Failure::message)?;
        }
        Ok(out)
    }

    fn batch_once(&self, texts: &[String], cancel: &AtomicBool) -> Result<Vec<String>, Failure> {
        let mut url = format!(
            "{}?client=dict-chrome-ex&sl={}&tl={}",
            self.batch_url,
            urlencode(&self.sl),
            urlencode(&self.tl)
        );
        for t in texts {
            url.push_str("&q=");
            url.push_str(&urlencode(t));
        }
        get_with_retries(&url, Duration::from_secs(30), 700, cancel, |v| {
            let mut res = Vec::new();
            for item in v.as_array()? {
                if let Some(s) = item.as_str() {
                    res.push(s.to_string());
                } else if let Some(inner) = item.as_array() {
                    let mut joined = String::new();
                    for seg in inner {
                        if let Some(s) = seg.get(0).and_then(|x| x.as_str()) {
                            joined.push_str(s);
                        }
                    }
                    res.push(joined);
                }
            }
            (!res.is_empty()).then_some(res)
        })
    }

    fn translate(&self, text: &str, cancel: &AtomicBool) -> Result<String, Failure> {
        if text.trim().is_empty() {
            return Ok(String::new());
        }
        let url = format!(
            "{}?client=gtx&dt=t&sl={}&tl={}&q={}",
            self.single_url,
            urlencode(&self.sl),
            urlencode(&self.tl),
            urlencode(text)
        );
        get_with_retries(&url, Duration::from_secs(20), 400, cancel, |v| {
            let mut out = String::new();
            for seg in v.get(0)?.as_array()? {
                if let Some(s) = seg.get(0).and_then(|s| s.as_str()) {
                    out.push_str(s);
                }
            }
            Some(out)
        })
    }
}

/// Translate a page's blocks through an OpenAI-compatible `/v1/chat/completions`.
pub fn translate_openai(
    endpoint: &str,
    api_key: &str,
    model: &str,
    items: &[(String, String)],
    sl: &str,
    tl: &str,
    cancel: &AtomicBool,
) -> Result<HashMap<String, String>, String> {
    let map: serde_json::Map<String, Value> = items
        .iter()
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect();
    let user = format!(
        "Make the translation sound as natural as possible.\nTranslate this:\n{}",
        serde_json::to_string_pretty(&Value::Object(map)).unwrap()
    );
    let system = format!(
        "You are an expert translator who translates {} to {}. You pay attention to style, formality, idioms, slang etc. DO NOT give explanations.",
        sl, tl
    );
    let body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ],
        "temperature": 0.3,
    });
    let url = format!("{}/v1/chat/completions", endpoint.trim_end_matches('/'));
    let mut req = ureq::post(&url).set("Content-Type", "application/json");
    if !api_key.is_empty() {
        req = req.set("Authorization", &format!("Bearer {api_key}"));
    }
    let req = req.timeout(Duration::from_secs(180));
    let text = send(cancel, move || req.send_string(&body.to_string())).map_err(Failure::message)?;
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let content = v["choices"][0]["message"]["content"]
        .as_str()
        .ok_or_else(|| "no content in response".to_string())?;
    let start = content.find('{').ok_or("no JSON in response")?;
    let end = content.rfind('}').ok_or("no JSON in response")?;
    let parsed: HashMap<String, Value> =
        serde_json::from_str(&content[start..=end]).map_err(|e| e.to_string())?;
    let mut out = HashMap::new();
    for (k, val) in parsed {
        out.insert(k, val.as_str().map(|s| s.to_string()).unwrap_or_default());
    }
    Ok(out)
}

pub fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;
    use std::time::Instant;

    /// Serves `reply(path)` to every request and counts them. `None` never answers.
    fn stub(reply: fn(&str) -> Option<(u16, &'static str)>) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = hits.clone();
        std::thread::spawn(move || {
            let mut unanswered = Vec::new();
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                request.read_line(&mut first).unwrap();
                let mut header = String::new();
                while request.read_line(&mut header).unwrap() > 2 {
                    header.clear();
                }
                counter.fetch_add(1, Ordering::SeqCst);
                match reply(&first) {
                    Some((status, body)) => {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                    }
                    None => unanswered.push(stream),
                }
            }
        });
        (url, hits)
    }

    fn google(url: &str) -> GoogleTranslator {
        GoogleTranslator {
            batch_url: format!("{url}/batch"),
            single_url: format!("{url}/single"),
            ..GoogleTranslator::new("ja", "en")
        }
    }

    fn texts() -> Vec<String> {
        vec!["一".into(), "二".into()]
    }

    #[test]
    fn rate_limits_and_dead_connections_skip_the_per_block_fallback() {
        let (url, hits) = stub(|_| Some((429, "")));
        let error = google(&url).translate_batch(&texts(), &AtomicBool::new(false)).unwrap_err();
        assert!(error.contains("429"), "{error}");
        assert_eq!(hits.load(Ordering::SeqCst), 3, "only the batch request is retried");

        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut translator = google(&format!("http://{closed}"));
        let (url, hits) = stub(|_| Some((200, "[[[\"x\"]]]")));
        translator.single_url = url;
        assert!(translator.translate_batch(&texts(), &AtomicBool::new(false)).is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_rejected_batch_still_falls_back_to_single_blocks() {
        let (url, _) = stub(|request| {
            Some(if request.contains("/batch") { (400, "") } else { (200, "[[[\"one\"]]]") })
        });
        let out = google(&url).translate_batch(&texts(), &AtomicBool::new(false)).unwrap();
        assert_eq!(out, ["one", "one"]);
    }

    #[test]
    fn cancelling_ends_an_unanswered_request_at_once() {
        let (url, hits) = stub(|_| None);
        let cancel = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let google_job = scope.spawn(|| google(&url).translate_batch(&texts(), &cancel));
            let openai_job = scope.spawn(|| {
                let items = [("0".to_string(), "一".to_string())];
                translate_openai(&url, "", "m", &items, "Japanese", "English", &cancel)
            });
            while hits.load(Ordering::SeqCst) < 2 {
                std::thread::yield_now();
            }
            let started = Instant::now();
            cancel.store(true, Ordering::SeqCst);
            assert!(google_job.join().unwrap().is_err());
            assert!(openai_job.join().unwrap().is_err());
            assert!(started.elapsed() < Duration::from_secs(5));
        });
        assert!(google(&url).translate_batch(&texts(), &cancel).is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 2, "a cancelled job sends nothing");
    }
}
