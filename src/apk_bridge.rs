//! Runs Android/JVM extension jars (the repository's `jarUrl` artifact, plain JVM class files)
//! through the Java bridge in `bridge/`: `mikeyomibridge.Main --server` is kept alive as a single
//! worker process and answers line-based JSON requests, so the JVM is started once per app run
//! instead of once per call. Extension jars and source instances are cached inside the worker
//! (see `bridge/src/mikeyomibridge/Main.java`).

use crate::script::{ScriptChapter, SearchResult};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct ApkSource {
    pub index: usize,
    pub name: String,
    pub lang: String,
    pub base_url: String,
    pub id: i64,
}

#[derive(Debug, Clone, Default)]
pub struct MangaMeta {
    pub title: String,
    pub author: String,
    pub artist: String,
    pub description: String,
    pub thumbnail: String,
    pub status: i32,
}

#[derive(Debug, Clone)]
pub struct ChaptersResult {
    pub manga: MangaMeta,
    pub chapters: Vec<ScriptChapter>,
}

/// Result of downloading one page image through the extension's own OkHttp request.
#[derive(Debug, Clone)]
pub struct FetchedImage {
    pub bytes: Vec<u8>,
    pub url: String,
    pub content_type: String,
}

fn find_bridge_dir() -> Result<PathBuf, String> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("bridge"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("bridge"));
        candidates.push(cwd.join("..").join("bridge"));
    }
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("bridge"));
    for candidate in &candidates {
        if candidate.join("classes").is_dir() && candidate.join("libs").is_dir() {
            return Ok(candidate.clone());
        }
    }
    Err(
        "Java bridge not found (expected bridge/classes and bridge/libs next to the app)"
            .to_string(),
    )
}

fn java_exe_name() -> &'static str {
    if cfg!(windows) {
        "java.exe"
    } else {
        "java"
    }
}

fn find_java(bridge_dir: &Path) -> Result<PathBuf, String> {
    let bundled = bridge_dir
        .join("jre")
        .join("bin")
        .join(java_exe_name());
    if bundled.is_file() {
        return Ok(bundled);
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let dev = PathBuf::from(&local)
            .join("mikeyomi-tools")
            .join("jre")
            .join("jre-21.0.5")
            .join("bin")
            .join(java_exe_name());
        if dev.is_file() {
            return Ok(dev);
        }
    }
    if let Ok(java_home) = std::env::var("JAVA_HOME") {
        let java = PathBuf::from(java_home)
            .join("bin")
            .join(java_exe_name());
        if java.is_file() {
            return Ok(java);
        }
    }
    Ok(PathBuf::from(java_exe_name()))
}

fn jar_path(jar: &Path) -> Result<String, String> {
    if !jar.is_file() {
        return Err(format!(
            "extension jar is not installed: {} (reinstall the extension from the repository)",
            jar.display()
        ));
    }
    Ok(jar.to_string_lossy().into_owned())
}

// ---------------------------------------------------------------- persistent Java worker

struct Worker {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

enum CallError {
    /// The worker answered with an error (e.g. extension threw); do not retry.
    Command(String),
    /// The worker process died or a pipe broke; a fresh worker may be started and retried.
    Transport(String),
}

/// Keep the interactive browser independent of the serialized worker pipe and idle timer.
pub fn webview(action: &str, source: &str, url: &str) -> Result<(), String> {
    let bridge = find_bridge_dir()?;
    let classes = bridge.join("suwayomi-classes");
    let jar = bridge.join("suwayomi/Suwayomi-Server-v2.4.2373.jar");
    if !classes.is_dir() || !jar.is_file() {
        return Err("Open in WebView requires the Suwayomi bridge".into());
    }
    let data = crate::app_paths::data_dir().ok_or("Missing application data directory")?;
    let classpath = std::env::join_paths([classes, jar]).map_err(|e| e.to_string())?;
    let mut command = Command::new(find_java(&bridge)?);
    command
        .env("MIKEYOMI_DATA_DIR", data)
        .arg("-Dfile.encoding=UTF-8")
        .arg("-cp")
        .arg(classpath)
        .arg("mikeyomibridge.WebViewSession")
        .arg(action);
    if action != "clear-all" {
        command.arg(source);
    }
    if action == "open" {
        command.arg(url);
    }
    let seed = if action == "open" {
        let mut slot = worker_slot()
            .lock()
            .map_err(|_| "Java bridge lock poisoned")?;
        slot.as_mut()
            .and_then(|worker| worker.call("webview-seed", json!({"url": url})).ok())
    } else {
        None
    };
    let mut helper = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(seed) = seed {
        if let Some(mut stdin) = helper.stdin.take() {
            serde_json::to_writer(&mut stdin, &seed).map_err(|e| e.to_string())?;
        }
    }
    let output = helper.wait_with_output().map_err(|e| e.to_string())?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if std::env::var_os("MIKEYOMI_BRIDGE_LOG").is_some() {
        eprint!("{stderr}");
    }
    if !output.status.success() {
        return Err(stderr
            .lines()
            .find(|line| line.contains("Exception"))
            .unwrap_or("WebView operation failed")
            .to_owned());
    }
    let mut slot = worker_slot()
        .lock()
        .map_err(|_| "Java bridge lock poisoned")?;
    if let Some(worker) = slot.as_mut() {
        if let Err(error) = worker.call("reload-webview", json!({})) {
            *slot = None;
            if let CallError::Command(message) = error {
                return Err(message);
            }
            // A dead worker will load the new snapshot on the next request.
        }
    }
    Ok(())
}

impl Worker {
    fn spawn() -> Result<Self, String> {
        let bridge_dir = find_bridge_dir()?;
        let java = find_java(&bridge_dir)?;
        // Embedded Suwayomi runtime (AndroidCompat + source-api) runs directly inside our worker
        // JVM; no Suwayomi server or other app is started. Falls back to the legacy hand-written
        // bridge shim if the Suwayomi runtime files are absent.
        let suwayomi_classes = bridge_dir.join("suwayomi-classes");
        let suwayomi_jar = bridge_dir
            .join("suwayomi")
            .join("Suwayomi-Server-v2.4.2373.jar");
        let classpath_sep = if cfg!(windows) { ";" } else { ":" };
        let (classpath, main_class) = if suwayomi_classes.is_dir() && suwayomi_jar.is_file() {
            (
                format!(
                    "{}{}{}",
                    suwayomi_classes.display(),
                    classpath_sep,
                    suwayomi_jar.display()
                ),
                "mikeyomibridge.SuwayomiMain",
            )
        } else {
            (
                format!(
                    "{}{}{}",
                    bridge_dir.join("classes").display(),
                    classpath_sep,
                    bridge_dir.join("libs").join("*").display()
                ),
                "mikeyomibridge.Main",
            )
        };
        let mut command = Command::new(&java);
        if let Some(data) = crate::app_paths::data_dir() {
            command.env("MIKEYOMI_DATA_DIR", data);
        }
        // Lean JVM settings: the Suwayomi runtime + extensions do not need a big heap, and the
        // default ergonomics committed 300+ MB of private memory. Serial GC, a small fixed heap,
        // C1-only JIT and small code cache/metaspace keep the worker around 50-80 MB.
        for arg in [
            "-Xms4m",
            "-Xmx40m",
            "-Xmn8m",
            "-Xss320k",
            "-XX:+UseSerialGC",
            "-XX:MaxMetaspaceSize=56m",
            "-XX:CompressedClassSpaceSize=16m",
            "-XX:ReservedCodeCacheSize=12m",
            "-XX:TieredStopAtLevel=1",
            "-XX:CICompilerCount=1",
            "-XX:MaxHeapFreeRatio=35",
            "-XX:MinHeapFreeRatio=5",
            "-XX:-UsePerfData",
        ] {
            command.arg(arg);
        }
        command
            .arg("-Dfile.encoding=UTF-8")
            .arg("-cp")
            .arg(&classpath)
            .arg(main_class)
            .arg("--server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // When the GUI window is running it listens for the worker's captcha overlay stream;
        // CLI runs have no listener, so the worker keeps failing interactive captchas fast.
        if let Some(port) = crate::captcha::port() {
            command.env("MIKEYOMI_CAPTCHA_PORT", port.to_string());
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("cannot start Java bridge ({}): {e}", java.display()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or("Java bridge stdin was not piped")?;
        let stdout = child
            .stdout
            .take()
            .ok_or("Java bridge stdout was not piped")?;
        if let Some(stderr) = child.stderr.take() {
            let verbose = std::env::var_os("MIKEYOMI_BRIDGE_LOG").is_some();
            thread::spawn(move || {
                // Drain stderr so extension logging can never block the worker on a full pipe.
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    if verbose && !line.trim().is_empty() {
                        eprintln!("[bridge] {line}");
                    }
                }
            });
        }
        Ok(Worker {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            next_id: 1,
        })
    }

    fn call(&mut self, cmd: &str, params: Value) -> Result<Value, CallError> {
        let id = self.next_id;
        self.next_id += 1;
        let mut request = match params {
            Value::Object(map) => map,
            _ => serde_json::Map::new(),
        };
        request.insert("id".to_string(), json!(id));
        request.insert("cmd".to_string(), json!(cmd));
        let mut line = serde_json::to_string(&Value::Object(request))
            .map_err(|e| CallError::Command(format!("cannot encode bridge request: {e}")))?;
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| CallError::Transport(format!("Java bridge stdin closed: {e}")))?;
        loop {
            let mut response = String::new();
            let read = self
                .stdout
                .read_line(&mut response)
                .map_err(|e| CallError::Transport(format!("Java bridge stdout failed: {e}")))?;
            if read == 0 {
                let status = self
                    .child
                    .try_wait()
                    .ok()
                    .flatten()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "still running".to_string());
                return Err(CallError::Transport(format!(
                    "Java bridge exited unexpectedly ({status})"
                )));
            }
            let trimmed = response.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(mut value) = serde_json::from_str::<Value>(trimmed) else {
                // Not protocol JSON (unexpected noise on stdout); ignore and keep reading.
                continue;
            };
            if value.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if value.get("ok").and_then(Value::as_bool) == Some(true) {
                return Ok(value.get_mut("result").map(Value::take).unwrap_or(Value::Null));
            }
            let message = value
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown bridge error")
                .to_string();
            return Err(CallError::Command(message));
        }
    }
}

fn worker_slot() -> &'static Mutex<Option<Worker>> {
    static SLOT: OnceLock<Mutex<Option<Worker>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

static LAST_ACTIVITY_MS: AtomicU64 = AtomicU64::new(0);
static IDLE_MONITOR: OnceLock<()> = OnceLock::new();

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn touch_worker_activity() {
    LAST_ACTIVITY_MS.store(epoch_ms(), Ordering::Relaxed);
}

/// The Java worker keeps ~50-90 MB resident while it runs; after a period without online
/// requests it is shut down again so the app returns to its Rust-only memory footprint. The next
/// online request transparently starts a fresh worker. `MIKEYOMI_BRIDGE_IDLE_SECS` overrides the
/// timeout (0 disables the idle shutdown).
fn worker_idle_timeout() -> Option<Duration> {
    let secs = std::env::var("MIKEYOMI_BRIDGE_IDLE_SECS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(30);
    if secs == 0 {
        None
    } else {
        Some(Duration::from_secs(secs))
    }
}

#[cfg(windows)]
fn trim_process_working_set(handle: *mut core::ffi::c_void) {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetProcessWorkingSetSize(
            process: *mut core::ffi::c_void,
            minimum: usize,
            maximum: usize,
        ) -> i32;
    }
    unsafe {
        SetProcessWorkingSetSize(handle, usize::MAX, usize::MAX);
    }
}

fn start_idle_monitor() {
    IDLE_MONITOR.get_or_init(|| {
        thread::spawn(|| loop {
            thread::sleep(Duration::from_secs(3));
            let Some(timeout) = worker_idle_timeout() else {
                continue;
            };
            let last = LAST_ACTIVITY_MS.load(Ordering::Relaxed);
            if last == 0 {
                continue;
            }
            let idle_ms = epoch_ms().saturating_sub(last);
            if idle_ms >= timeout.as_millis() as u64 {
                let Ok(mut guard) = worker_slot().try_lock() else {
                    continue; // a request is currently running
                };
                let Some(mut worker) = guard.take() else {
                    continue;
                };
                // Ask the worker to exit cleanly first, then drop it (Drop kills if still alive).
                let _ = worker
                    .stdin
                    .write_all(b"{\"id\":0,\"cmd\":\"shutdown\"}\n");
                let _ = worker.stdin.flush();
                let start = Instant::now();
                while start.elapsed() < Duration::from_millis(500) {
                    if let Ok(Some(_)) = worker.child.try_wait() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                drop(worker);
            } else if idle_ms >= 6_000 {
                // Keep the JVM warm for follow-up requests but release its resident pages while
                // it is idle (they fault back in on the next call).
                #[cfg(windows)]
                if let Ok(mut guard) = worker_slot().try_lock() {
                    if let Some(worker) = guard.as_mut() {
                        use std::os::windows::io::AsRawHandle;
                        trim_process_working_set(
                            worker.child.as_raw_handle() as *mut core::ffi::c_void,
                        );
                    }
                }
            }
        });
    });
}

/// Sends one request to the persistent Java bridge worker, starting it on first use and
/// restarting it once if the process died in the middle of a request.
fn bridge_call(cmd: &str, params: Value) -> Result<Value, String> {
    start_idle_monitor();
    touch_worker_activity();
    let slot = worker_slot();
    let mut guard = slot
        .lock()
        .map_err(|_| "Java bridge lock poisoned".to_string())?;
    let mut last_error = String::new();
    for attempt in 0..2 {
        if guard.is_none() {
            *guard = Some(Worker::spawn()?);
        }
        let worker = guard.as_mut().expect("worker was just ensured");
        match worker.call(cmd, params.clone()) {
            Ok(value) => {
                touch_worker_activity();
                return Ok(value);
            }
            Err(CallError::Command(message)) => {
                touch_worker_activity();
                return Err(message);
            }
            Err(CallError::Transport(message)) => {
                *guard = None;
                last_error = message;
                touch_worker_activity();
                if attempt == 1 {
                    break;
                }
            }
        }
    }
    Err(last_error)
}

/// Runs `change` while no Java worker holds extension jars open, after any running request. The next
/// request starts a new worker.
pub(crate) fn with_worker_stopped<T>(change: impl FnOnce() -> T) -> T {
    let mut slot = worker_slot().lock().unwrap_or_else(|e| e.into_inner());
    *slot = None;
    change()
}

/// Asks the Java worker for a full GC so the serial GC releases unused heap back to the OS.
fn trim_worker_heap() {
    let _ = bridge_call("gc", json!({}));
}

// ---------------------------------------------------------------- public API

/// Lists the sources an extension jar provides (`keiyoushi.source.Generated.createSources()`).
pub fn list_sources(jar: &Path) -> Result<Vec<ApkSource>, String> {
    let jar = jar_path(jar)?;
    let value = bridge_call("list", json!({ "jar": jar }))?;
    trim_worker_heap();
    let items = value
        .as_array()
        .ok_or("bridge list did not return an array")?;
    let mut sources = Vec::new();
    for item in items {
        let index = item.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            continue;
        }
        sources.push(ApkSource {
            index,
            name,
            lang: item
                .get("lang")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            base_url: item
                .get("baseUrl")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            id: item.get("id").and_then(Value::as_i64).unwrap_or(0),
        });
    }
    Ok(sources)
}

pub fn search(jar: &Path, source_index: usize, query: &str) -> Result<Vec<SearchResult>, String> {
    let jar = jar_path(jar)?;
    let value = bridge_call(
        "search",
        json!({ "jar": jar, "index": source_index, "query": query }),
    )?;
    trim_worker_heap();
    parse_manga_list(&value, "search")
}

/// Popular manga page from the source (`CatalogueSource.getPopularManga(page)`).
pub fn popular(jar: &Path, source_index: usize, page: usize) -> Result<Vec<SearchResult>, String> {
    let jar = jar_path(jar)?;
    let value = bridge_call(
        "popular",
        json!({ "jar": jar, "index": source_index, "page": page.max(1) }),
    )?;
    trim_worker_heap();
    parse_manga_list(&value, "popular")
}

/// Latest updates page from the source (`CatalogueSource.getLatestUpdates(page)`).
pub fn latest(jar: &Path, source_index: usize, page: usize) -> Result<Vec<SearchResult>, String> {
    let jar = jar_path(jar)?;
    let value = bridge_call(
        "latest",
        json!({ "jar": jar, "index": source_index, "page": page.max(1) }),
    )?;
    trim_worker_heap();
    parse_manga_list(&value, "latest")
}

fn parse_manga_list(value: &Value, command: &str) -> Result<Vec<SearchResult>, String> {
    let items = value
        .as_array()
        .ok_or_else(|| format!("bridge {command} did not return an array"))?;
    let mut results = Vec::new();
    for item in items {
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let url = item
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if title.is_empty() || url.is_empty() {
            continue;
        }
        results.push(SearchResult {
            title,
            url,
            author: item
                .get("author")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            thumbnail: normalize_cover_url(
                item.get("thumbnail")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            ),
        });
    }
    Ok(results)
}

pub fn chapters(
    jar: &Path,
    source_index: usize,
    manga_url: &str,
    title: &str,
) -> Result<ChaptersResult, String> {
    let jar = jar_path(jar)?;
    let value = bridge_call(
        "chapters",
        json!({ "jar": jar, "index": source_index, "url": manga_url, "title": title }),
    )?;
    trim_worker_heap();
    let value = &value;
    let manga_value = value.get("manga");
    let manga = MangaMeta {
        title: manga_value
            .and_then(|m| m.get("title"))
            .and_then(Value::as_str)
            .unwrap_or(title)
            .to_string(),
        author: manga_value
            .and_then(|m| m.get("author"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        artist: manga_value
            .and_then(|m| m.get("artist"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        description: manga_value
            .and_then(|m| m.get("description"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        thumbnail: normalize_cover_url(
            manga_value
                .and_then(|m| m.get("thumbnail"))
                .and_then(Value::as_str)
                .unwrap_or(""),
        ),
        status: manga_value
            .and_then(|m| m.get("status"))
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32,
    };
    let mut chapters = Vec::new();
    if let Some(items) = value.get("chapters").and_then(Value::as_array) {
        for item in items {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let url = item
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if name.is_empty() || url.is_empty() {
                continue;
            }
            let number = item
                .get("number")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let volume = item
                .get("volume")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let memo = item
                .get("memo")
                .map(|value| {
                    if let Some(text) = value.as_str() {
                        text.to_string()
                    } else if value.is_null() {
                        String::new()
                    } else {
                        value.to_string()
                    }
                })
                .unwrap_or_default();
            chapters.push(ScriptChapter {
                name,
                url,
                number,
                volume,
                memo,
            });
        }
    }
    Ok(ChaptersResult { manga, chapters })
}

pub fn pages(
    jar: &Path,
    source_index: usize,
    chapter_url: &str,
    chapter_name: &str,
    chapter_memo: &str,
) -> Result<Vec<String>, String> {
    let jar = jar_path(jar)?;
    let value = bridge_call(
        "pages",
        json!({
            "jar": jar,
            "index": source_index,
            "url": chapter_url,
            "name": chapter_name,
            "memo": chapter_memo,
        }),
    )?;
    trim_worker_heap();
    let items = value
        .as_array()
        .ok_or("bridge pages did not return an array")?;
    Ok(items
        .iter()
        .filter_map(|item| item.as_str().map(str::to_string))
        .filter(|url| !url.is_empty())
        .collect())
}

/// Resolves protocol-relative cover URLs returned by some extensions/sites.
pub fn normalize_cover_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        trimmed.to_string()
    }
}

/// Extracts a missing manga cover from the source's detail page (og:image / cover selectors).
pub fn manga_cover(jar: &Path, source_index: usize, manga_url: &str) -> Result<String, String> {
    let jar = jar_path(jar)?;
    let value = bridge_call(
        "manga-cover",
        json!({ "jar": jar, "index": source_index, "url": manga_url }),
    )?;
    Ok(normalize_cover_url(
        value
            .get("thumbnail")
            .and_then(Value::as_str)
            .unwrap_or(""),
    ))
}

/// Fetches an arbitrary asset URL (cover thumbnails etc.) through the worker's shared OkHttp
/// client so extension/site cookies, User-Agent and Cloudflare challenges are handled.
pub fn fetch_url(url: &str) -> Result<Vec<u8>, String> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join("mikeyomi");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create temp dir: {e}"))?;
    let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
    let out = dir.join(format!("bridge-url-{}-{unique}.bin", std::process::id()));
    let result = bridge_call(
        "fetch-url",
        json!({
            "url": url,
            "outFile": out.to_string_lossy(),
        }),
    );
    match result {
        Ok(_) => {
            let bytes = std::fs::read(&out)
                .map_err(|e| format!("bridge did not write fetched asset: {e}"));
            let _ = std::fs::remove_file(&out);
            bytes
        }
        Err(error) => {
            let _ = std::fs::remove_file(&out);
            Err(error)
        }
    }
}

/// Downloads page `page_index` (0-based) of a chapter through the source's `imageRequest(page)`,
/// so mirror selection, Referer/User-Agent headers and cookies configured by the extension apply.
pub fn fetch_image(
    jar: &Path,
    source_index: usize,
    chapter_url: &str,
    chapter_name: &str,
    page_index: usize,
    chapter_memo: &str,
) -> Result<FetchedImage, String> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let jar = jar_path(jar)?;
    let dir = std::env::temp_dir().join("mikeyomi");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create temp dir: {e}"))?;
    let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
    let out = dir.join(format!("bridge-image-{}-{unique}.bin", std::process::id()));
    let result = bridge_call(
        "fetch-image",
        json!({
            "jar": jar,
            "index": source_index,
            "url": chapter_url,
            "name": chapter_name,
            "page": page_index,
            "outFile": out.to_string_lossy(),
            "memo": chapter_memo,
        }),
    );
    let value = match result {
        Ok(value) => value,
        Err(error) => {
            let _ = std::fs::remove_file(&out);
            return Err(error);
        }
    };
    let bytes =
        std::fs::read(&out).map_err(|e| format!("bridge did not write the page image: {e}"));
    let _ = std::fs::remove_file(&out);
    Ok(FetchedImage {
        bytes: bytes?,
        url: value
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        content_type: value
            .get("contentType")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    })
}



// ---------------------------------------------------------------- source-list cache
// Listing the sources of an installed extension jar starts the JVM and loads every extension's
// classes. The result is cached per package/version so the source list (and language menu) is
// available immediately on later launches without starting Java at all; Java starts lazily only
// when an online operation (search, chapters, pages, downloads) actually needs the worker.

fn source_cache_dir() -> Option<PathBuf> {
    Some(crate::app_paths::data_dir()?.join("source_cache"))
}

fn cache_file_name(pkg: &str) -> String {
    let safe: String = pkg
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{safe}.tsv")
}

fn clean_cache_field(value: &str) -> String {
    value.replace(['\t', '\n', '\r'], " ")
}

/// Loads cached extension source lists: package -> (extension version_code, sources).
pub fn load_source_cache() -> HashMap<String, (i64, Vec<ApkSource>)> {
    let mut out = HashMap::new();
    let Some(dir) = source_cache_dir() else {
        return out;
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("tsv") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let mut lines = text.lines();
        let Some(header) = lines.next() else {
            continue;
        };
        let meta: Vec<&str> = header.split('\t').collect();
        if meta.len() < 2 {
            continue;
        }
        let pkg = meta[0].to_string();
        let Ok(version_code) = meta[1].parse::<i64>() else {
            continue;
        };
        let mut sources = Vec::new();
        for line in lines {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() < 6 {
                continue;
            }
            let (Ok(index), Ok(id)) = (parts[1].parse::<usize>(), parts[5].parse::<i64>()) else {
                continue;
            };
            sources.push(ApkSource {
                index,
                name: parts[2].to_string(),
                lang: parts[3].to_string(),
                base_url: parts[4].to_string(),
                id,
            });
        }
        if !sources.is_empty() {
            out.insert(pkg, (version_code, sources));
        }
    }
    out
}

/// Saves/updates the cached source list of one installed extension.
pub fn save_source_cache_entry(pkg: &str, version_code: i64, sources: &[ApkSource]) {
    let Some(dir) = source_cache_dir() else {
        return;
    };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let mut out = String::new();
    out.push_str(&format!("{}\t{}\n", clean_cache_field(pkg), version_code));
    for source in sources {
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\n",
            clean_cache_field(pkg),
            source.index,
            clean_cache_field(&source.name),
            clean_cache_field(&source.lang),
            clean_cache_field(&source.base_url),
            source.id
        ));
    }
    let _ = std::fs::write(dir.join(cache_file_name(pkg)), out);
}

/// Removes the cached source list of an uninstalled extension.
pub fn remove_source_cache_entry(pkg: &str) {
    if let Some(dir) = source_cache_dir() {
        let _ = std::fs::remove_file(dir.join(cache_file_name(pkg)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn persistent_worker_reuses_the_jvm_and_restarts_after_a_crash() {
        let first = bridge_call("ping", json!({})).expect("first ping starts the Java worker");
        assert_eq!(first.get("pong").and_then(Value::as_bool), Some(true));

        // A second request must reuse the already running JVM (no JVM startup).
        let started = Instant::now();
        let second = bridge_call("ping", json!({})).expect("second ping reuses the Java worker");
        assert_eq!(second.get("pong").and_then(Value::as_bool), Some(true));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "cached ping took too long: {:?}",
            started.elapsed()
        );

        // If the worker process dies, the next call must transparently start a new one.
        {
            let mut guard = worker_slot().lock().expect("worker slot lock");
            let worker = guard.as_mut().expect("worker is running after ping");
            let _ = worker.child.kill();
            let _ = worker.child.wait();
        }
        let revived = bridge_call("ping", json!({})).expect("worker is restarted after dying");
        assert_eq!(revived.get("pong").and_then(Value::as_bool), Some(true));
    }
}
