//! Native script extension engine for mikeyomi.
//!
//! Mikeyomi's Android extensions are JVM/APK code and cannot run on a PC without a full JVM/Android
//! bridge. Script extensions are the native PC counterpart: a folder under
//! `%LOCALAPPDATA%\mikeyomi\scripts\<id>` holding an `extension.json` manifest and a `main.rhai`
//! script that implements `search(query)`, `chapters(manga_url)` and `pages(chapter_url)`.

use crate::extensions;
use rhai::{Array, Dynamic, Engine, EvalAltResult, ImmutableString, Map, Position, Scope};
use serde_json::Value;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct ScriptManifest {
    pub id: String,
    pub name: String,
    pub lang: String,
    pub version: String,
    pub nsfw: bool,
    pub base_url: String,
    pub description: String,
}

#[derive(Debug, Clone)]
pub struct ScriptExtension {
    pub manifest: ScriptManifest,
    pub dir: PathBuf,
    pub script_path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub thumbnail: String,
    pub author: String,
}

#[derive(Debug, Clone)]
pub struct ScriptChapter {
    pub name: String,
    pub url: String,
    pub number: Option<String>,
    pub volume: Option<String>,
    /// Extra JSON ("memo") used by KeiSource/Madara extensions when resolving chapter pages.
    pub memo: String,
}

pub const DEFAULT_TEMPLATE: &str = r#"// mikeyomi native script extension.
// Implement search(query), chapters(manga_url) and pages(chapter_url).
//
// Host functions:
//   base_url()                       -> manifest baseUrl
//   http_get(url)                    -> response body
//   http_post(url, body, mime)       -> response body
//   json_parse(text)                 -> Rhai map/array/value (data.field, data[0].id)
//   url(base, href)                  -> absolute URL
//   regex(pattern, text)             -> first capture group (or whole match), "" if none
//   regex_all(pattern, text)         -> array of matches (group 1 when the pattern has one)
//   regex_groups(pattern, text)      -> [whole, group1, group2, ...] of the first match
//   replace_all(text, pattern, repl) -> regex replace all ($1 for groups)
//   html_unescape(text), url_encode(text), trim(text)

fn search(query) {
    let html = http_get(base_url() + "/search?q=" + url_encode(query));
    let results = [];
    // Example: <a class="comic-item" href="/manga/one" data-title="One">One</a>
    for href in regex_all("<a class=\"comic-item\" href=\"([^\"]+)\"", html) {
        results.push(#{
            title: html_unescape(regex("class=\"comic-item\" href=\"" + href + "\"[^>]*data-title=\"([^\"]+)\"", html)),
            url: url(base_url(), href),
            author: "",
            thumbnail: ""
        });
    }
    results
}

fn chapters(manga_url) {
    let html = http_get(manga_url);
    let chapters = [];
    // Example: <a class="chapter" href="/chapter/1">Chapter 1</a>
    for href in regex_all("<a class=\"chapter\" href=\"([^\"]+)\"", html) {
        chapters.push(#{
            name: trim(html_unescape(regex("href=\"" + href + "\"[^>]*>([^<]+)<", html))),
            url: url(manga_url, href)
        });
    }
    chapters
}

fn pages(chapter_url) {
    let html = http_get(chapter_url);
    let images = [];
    // Example: <img class="page" src="/img/1.jpg">
    for src in regex_all("<img[^>]+src=\"([^\"]+)\"", html) {
        images.push(url(chapter_url, src));
    }
    images
}
"#;

pub fn scripts_root() -> PathBuf {
    extensions::config_dir().join("scripts")
}

fn rhai_err(message: impl Into<String>) -> Box<EvalAltResult> {
    Box::new(EvalAltResult::ErrorRuntime(
        Dynamic::from(message.into()),
        Position::NONE,
    ))
}

fn json_to_dynamic(value: &Value) -> Dynamic {
    match value {
        Value::Null => Dynamic::UNIT,
        Value::Bool(flag) => Dynamic::from(*flag),
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                Dynamic::from(int)
            } else {
                Dynamic::from(number.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(text) => Dynamic::from(text.clone()),
        Value::Array(items) => {
            let array: Array = items.iter().map(json_to_dynamic).collect();
            Dynamic::from(array)
        }
        Value::Object(object) => {
            let mut map = Map::new();
            for (key, item) in object {
                map.insert(key.clone().into(), json_to_dynamic(item));
            }
            Dynamic::from_map(map)
        }
    }
}

fn html_unescape_impl(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let Some(end) = after.find(';').filter(|&end| end <= 10) else {
            out.push('&');
            rest = &after[1..];
            continue;
        };
        let entity = &after[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            other => {
                if let Some(hex) = other
                    .strip_prefix("#x")
                    .or_else(|| other.strip_prefix("#X"))
                {
                    u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                } else if let Some(dec) = other.strip_prefix('#') {
                    dec.parse::<u32>().ok().and_then(char::from_u32)
                } else {
                    None
                }
            }
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &after[end + 1..];
            }
            None => {
                out.push('&');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn url_encode_impl(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '~') {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn build_engine(base_url: &str) -> Engine {
    let mut engine = Engine::new();
    // Long string concatenations in scripts parse into deep expression trees; allow generous depth.
    engine.set_max_expr_depths(128, 128);

    let base = base_url.to_string();
    engine.register_fn("base_url", move || base.clone());

    engine.register_fn(
        "http_get",
        |url: &str| -> Result<String, Box<EvalAltResult>> {
            let bytes = extensions::http_get(url).map_err(rhai_err)?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        },
    );
    engine.register_fn(
        "http_post",
        |url: &str, body: &str, content_type: &str| -> Result<String, Box<EvalAltResult>> {
            let bytes = extensions::http_post(url, body, content_type).map_err(rhai_err)?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        },
    );
    engine.register_fn(
        "json_parse",
        |text: &str| -> Result<Dynamic, Box<EvalAltResult>> {
            let value: Value =
                serde_json::from_str(text).map_err(|e| rhai_err(format!("json_parse: {e}")))?;
            Ok(json_to_dynamic(&value))
        },
    );
    engine.register_fn("url", |base: &str, href: &str| -> String {
        url::Url::parse(base)
            .and_then(|base_url| base_url.join(href))
            .map(|joined| joined.to_string())
            .unwrap_or_else(|_| href.to_string())
    });
    engine.register_fn(
        "regex",
        |pattern: &str, text: &str| -> Result<String, Box<EvalAltResult>> {
            let regex = regex::Regex::new(pattern).map_err(|e| rhai_err(format!("regex: {e}")))?;
            Ok(regex
                .captures(text)
                .and_then(|caps| caps.get(1).or_else(|| caps.get(0)))
                .map(|m| m.as_str().to_string())
                .unwrap_or_default())
        },
    );
    engine.register_fn(
        "regex_all",
        |pattern: &str, text: &str| -> Result<Array, Box<EvalAltResult>> {
            let regex =
                regex::Regex::new(pattern).map_err(|e| rhai_err(format!("regex_all: {e}")))?;
            let matches = regex
                .captures_iter(text)
                .map(|caps| {
                    let text = caps
                        .get(1)
                        .or_else(|| caps.get(0))
                        .map(|m| m.as_str().to_string())
                        .unwrap_or_default();
                    Dynamic::from(text)
                })
                .collect();
            Ok(matches)
        },
    );
    engine.register_fn(
        "regex_groups",
        |pattern: &str, text: &str| -> Result<Array, Box<EvalAltResult>> {
            let regex =
                regex::Regex::new(pattern).map_err(|e| rhai_err(format!("regex_groups: {e}")))?;
            let groups = match regex.captures(text) {
                Some(caps) => (0..caps.len())
                    .map(|i| {
                        Dynamic::from(
                            caps.get(i)
                                .map(|m| m.as_str().to_string())
                                .unwrap_or_default(),
                        )
                    })
                    .collect(),
                None => Array::new(),
            };
            Ok(groups)
        },
    );
    engine.register_fn(
        "replace_all",
        |text: &str, pattern: &str, replacement: &str| -> Result<String, Box<EvalAltResult>> {
            let regex =
                regex::Regex::new(pattern).map_err(|e| rhai_err(format!("replace_all: {e}")))?;
            Ok(regex.replace_all(text, replacement).into_owned())
        },
    );
    engine.register_fn("html_unescape", |text: &str| html_unescape_impl(text));
    engine.register_fn("url_encode", |text: &str| url_encode_impl(text));
    engine.register_fn("trim", |text: &str| text.trim().to_string());

    engine
}

fn run_script1(
    script_path: &Path,
    base_url: &str,
    function: &str,
    arg: &str,
) -> Result<Dynamic, String> {
    let source = fs::read_to_string(script_path)
        .map_err(|e| format!("cannot read script {}: {e}", script_path.display()))?;
    let engine = build_engine(base_url);
    let ast = engine
        .compile(&source)
        .map_err(|e| format!("script compile error: {e}"))?;
    let mut scope = Scope::new();
    // Evaluate top-level statements so global constants (e.g. `const API = "..."`) are in scope.
    engine
        .run_ast_with_scope(&mut scope, &ast)
        .map_err(|e| format!("script init failed: {e}"))?;
    engine
        .call_fn::<Dynamic>(
            &mut scope,
            &ast,
            function,
            (Dynamic::from(arg.to_string()),),
        )
        .map_err(|e| format!("{function}() failed: {e}"))
}

fn dynamic_string(value: &Dynamic) -> Option<String> {
    if let Some(text) = value.clone().try_cast::<String>() {
        return Some(text);
    }
    if let Some(text) = value.clone().try_cast::<ImmutableString>() {
        return Some(text.to_string());
    }
    if let Ok(int) = value.as_int() {
        return Some(int.to_string());
    }
    if let Ok(float) = value.as_float() {
        return Some(float.to_string());
    }
    None
}

fn map_string(map: &Map, key: &str) -> Option<String> {
    map.get(key)
        .and_then(dynamic_string)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Resolves relative asset/manga URLs against a base URL (scripts may omit `url()` calls).
fn resolve_url(base: &str, raw: &str) -> String {
    let value = raw.trim();
    if value.is_empty()
        || value.starts_with("http://")
        || value.starts_with("https://")
        || value.starts_with("data:")
    {
        return value.to_string();
    }
    if let Some(rest) = value.strip_prefix("//") {
        return format!("https://{rest}");
    }
    url::Url::parse(base)
        .and_then(|parsed| parsed.join(value))
        .map(|joined| joined.to_string())
        .unwrap_or_else(|_| value.to_string())
}

/// Calls the script's `search(query)` and reads `#{ title, url, author?, thumbnail? }` items.
pub fn script_search(ext: &ScriptExtension, query: &str) -> Result<Vec<SearchResult>, String> {
    let value = run_script1(&ext.script_path, &ext.manifest.base_url, "search", query)?;
    let array = value
        .try_cast::<Array>()
        .ok_or("search() must return an array of maps")?;
    let mut results = Vec::new();
    for (index, item) in array.into_iter().enumerate() {
        let map = item
            .try_cast::<Map>()
            .ok_or_else(|| format!("search() result #{index} is not a map"))?;
        let title = map_string(&map, "title")
            .ok_or_else(|| format!("search() result #{index} is missing 'title'"))?;
        let raw_url = map_string(&map, "url")
            .ok_or_else(|| format!("search() result #{index} is missing 'url'"))?;
        let base = &ext.manifest.base_url;
        results.push(SearchResult {
            title,
            url: resolve_url(base, &raw_url),
            thumbnail: resolve_url(base, &map_string(&map, "thumbnail").unwrap_or_default()),
            author: map_string(&map, "author").unwrap_or_default(),
        });
    }
    Ok(results)
}

/// Calls the script's `chapters(manga_url)` and reads `#{ name, url, number?, volume? }` items.
pub fn script_chapters(
    ext: &ScriptExtension,
    manga_url: &str,
) -> Result<Vec<ScriptChapter>, String> {
    let value = run_script1(
        &ext.script_path,
        &ext.manifest.base_url,
        "chapters",
        manga_url,
    )?;
    let array = value
        .try_cast::<Array>()
        .ok_or("chapters() must return an array of maps")?;
    let mut chapters = Vec::new();
    for (index, item) in array.into_iter().enumerate() {
        let map = item
            .try_cast::<Map>()
            .ok_or_else(|| format!("chapters() result #{index} is not a map"))?;
        let name = map_string(&map, "name")
            .ok_or_else(|| format!("chapters() result #{index} is missing 'name'"))?;
        let raw_url = map_string(&map, "url")
            .ok_or_else(|| format!("chapters() result #{index} is missing 'url'"))?;
        chapters.push(ScriptChapter {
            name,
            url: resolve_url(&ext.manifest.base_url, &raw_url),
            number: map_string(&map, "number"),
            volume: map_string(&map, "volume"),
            memo: String::new(),
        });
    }
    Ok(chapters)
}

/// Calls the script's `pages(chapter_url)` and reads an array of image URLs.
pub fn script_pages(ext: &ScriptExtension, chapter_url: &str) -> Result<Vec<String>, String> {
    let value = run_script1(
        &ext.script_path,
        &ext.manifest.base_url,
        "pages",
        chapter_url,
    )?;
    let array = value
        .try_cast::<Array>()
        .ok_or("pages() must return an array of image URL strings")?;
    let mut pages = Vec::new();
    let base = if chapter_url.starts_with("http://") || chapter_url.starts_with("https://") {
        chapter_url.to_string()
    } else {
        resolve_url(&ext.manifest.base_url, chapter_url)
    };
    for (index, item) in array.into_iter().enumerate() {
        let raw = dynamic_string(&item)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("pages() item #{index} is not a URL string"))?;
        pages.push(resolve_url(&base, &raw));
    }
    Ok(pages)
}

pub fn parse_manifest(text: &str) -> Result<ScriptManifest, String> {
    let value: Value =
        serde_json::from_str(text).map_err(|e| format!("invalid extension.json: {e}"))?;
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if id.is_empty()
        || id == "."
        || id == ".."
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(
            "extension.json: 'id' is required and may only use a-z, 0-9, '.', '_' and '-'"
                .to_string(),
        );
    }
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or("extension.json: 'name' is required")?
        .to_string();
    let lang = value
        .get("lang")
        .and_then(Value::as_str)
        .unwrap_or("en")
        .to_string();
    let version = match value.get("version") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => "0.1.0".to_string(),
    };
    let nsfw = match value.get("nsfw") {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_i64().unwrap_or(0) != 0,
        _ => false,
    };
    let base_url = value
        .get("baseUrl")
        .or_else(|| value.get("base_url"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches('/')
        .to_string();
    let description = value
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Ok(ScriptManifest {
        id,
        name,
        lang,
        version,
        nsfw,
        base_url,
        description,
    })
}

pub fn load_script_extensions() -> Vec<ScriptExtension> {
    let root = scripts_root();
    let Ok(entries) = fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut list = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Ok(text) = fs::read_to_string(dir.join("extension.json")) else {
            continue;
        };
        let Ok(manifest) = parse_manifest(&text) else {
            continue;
        };
        list.push(ScriptExtension {
            manifest,
            script_path: dir.join("main.rhai"),
            dir,
        });
    }
    list.sort_by(|a, b| {
        a.manifest
            .name
            .to_lowercase()
            .cmp(&b.manifest.name.to_lowercase())
    });
    list
}

fn write_script_files(
    manifest: &ScriptManifest,
    manifest_text: &str,
    script_bytes: &[u8],
) -> Result<ScriptExtension, String> {
    let dir = scripts_root().join(&manifest.id);
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| format!("cannot replace {}: {e}", dir.display()))?;
    }
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let manifest_path = dir.join("extension.json");
    let script_path = dir.join("main.rhai");
    fs::write(&manifest_path, manifest_text).map_err(|e| format!("cannot write manifest: {e}"))?;
    fs::write(&script_path, script_bytes).map_err(|e| format!("cannot write script: {e}"))?;
    Ok(ScriptExtension {
        manifest: manifest.clone(),
        dir,
        script_path,
    })
}

fn read_zip_entry(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    name: &str,
) -> Result<Vec<u8>, String> {
    let mut file = archive
        .by_name(name)
        .map_err(|e| format!("cannot read {name} from zip: {e}"))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {name} from zip: {e}"))?;
    Ok(bytes)
}

fn install_from_zip_bytes(bytes: &[u8]) -> Result<ScriptExtension, String> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("invalid zip: {e}"))?;
    let mut names = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        if let Ok(file) = archive.by_index(index) {
            names.push(file.name().to_string());
        }
    }
    let manifest_name = names
        .iter()
        .filter(|name| *name == "extension.json" || name.ends_with("/extension.json"))
        .min_by_key(|name| name.matches('/').count())
        .cloned()
        .ok_or("zip does not contain extension.json")?;
    let prefix = manifest_name.trim_end_matches("extension.json");
    let script_name = format!("{prefix}main.rhai");
    if !names.iter().any(|name| name == &script_name) {
        return Err(format!("zip is missing {script_name}"));
    }
    let manifest_bytes = read_zip_entry(&mut archive, &manifest_name)?;
    let manifest_text = String::from_utf8_lossy(&manifest_bytes).into_owned();
    let manifest = parse_manifest(&manifest_text)?;
    let script_bytes = read_zip_entry(&mut archive, &script_name)?;
    write_script_files(&manifest, &manifest_text, &script_bytes)
}

/// Installs a script extension from a local folder, a zip file, or a zip URL.
pub fn install_script(input: &str) -> Result<ScriptExtension, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("give a folder, a zip file or a URL".to_string());
    }
    if input.starts_with("http://") || input.starts_with("https://") {
        let bytes = extensions::http_get(input)?;
        return install_from_zip_bytes(&bytes);
    }
    let path = Path::new(input);
    if path.is_dir() {
        let manifest_path = path.join("extension.json");
        let script_path = path.join("main.rhai");
        let manifest_text = fs::read_to_string(&manifest_path)
            .map_err(|e| format!("cannot read {}: {e}", manifest_path.display()))?;
        let manifest = parse_manifest(&manifest_text)?;
        let script_bytes = fs::read(&script_path)
            .map_err(|e| format!("cannot read {}: {e}", script_path.display()))?;
        return write_script_files(&manifest, &manifest_text, &script_bytes);
    }
    if path.is_file() {
        let bytes = fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        return install_from_zip_bytes(&bytes);
    }
    Err(format!("path not found: {input}"))
}

pub fn remove_script(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id == "."
        || id == ".."
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(format!("invalid script extension id: {id}"));
    }
    let dir = scripts_root().join(id);
    if !dir.is_dir() {
        return Err(format!("script extension not found: {id}"));
    }
    fs::remove_dir_all(&dir).map_err(|e| format!("cannot remove {}: {e}", dir.display()))
}

/// Creates a new script extension scaffold under the scripts directory.
pub fn new_script(id: &str, name: &str, base_url: &str) -> Result<ScriptExtension, String> {
    let base_url = base_url.trim_end_matches('/');
    let manifest_json = serde_json::json!({
        "id": id,
        "name": name,
        "lang": "en",
        "version": "0.1.0",
        "nsfw": false,
        "baseUrl": base_url,
        "description": "Generated scaffold - implement search(), chapters() and pages() in main.rhai"
    });
    let manifest_text = serde_json::to_string_pretty(&manifest_json).map_err(|e| e.to_string())?;
    let manifest = parse_manifest(&manifest_text)?;
    let dir = scripts_root().join(&manifest.id);
    if dir.exists() {
        return Err(format!("script extension '{}' already exists", manifest.id));
    }
    write_script_files(&manifest, &manifest_text, DEFAULT_TEMPLATE.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_extension(id: &str, script: &str) -> ScriptExtension {
        let dir =
            std::env::temp_dir().join(format!("mikeyomi-script-test-{}-{id}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let script_path = dir.join("main.rhai");
        fs::write(&script_path, script).unwrap();
        ScriptExtension {
            manifest: ScriptManifest {
                id: id.to_string(),
                name: "Test".to_string(),
                lang: "en".to_string(),
                version: "1.0.0".to_string(),
                nsfw: false,
                base_url: "https://example.org".to_string(),
                description: String::new(),
            },
            dir,
            script_path,
        }
    }

    #[test]
    fn template_compiles() {
        let engine = build_engine("https://example.org");
        engine
            .compile(DEFAULT_TEMPLATE)
            .expect("template must compile");
    }

    #[test]
    fn host_helpers_work_inside_scripts() {
        let ext = temp_extension(
            "helpers",
            r#"
            const BASE = "https://example.org/a/";
            fn search(query) {
                let data = json_parse("{\"items\":[{\"id\":7,\"name\":\"A &amp; B\"}]}");
                let text = replace_all("Page 12 of 30", "([0-9]+)", "[$1]");
                [#{
                    title: data.items[0].name,
                    url: url(BASE, "b?q=" + url_encode(query)),
                    author: text + "|" + html_unescape("&lt;x&gt;") + "|" + regex("id=([0-9]+)", "id=42&x") + "|" + trim("  ok  "),
                    thumbnail: json_parse("[1,2]")[1].to_string()
                }]
            }
            fn chapters(manga_url) {
                let groups = regex_groups("(\\d+)-(\\d+)", manga_url);
                [#{ name: "Ch. " + groups[1], url: manga_url, number: groups[2], volume: "2" }]
            }
            fn pages(chapter_url) {
                ["https://example.org/" + chapter_url, "2.jpg"]
            }
            "#,
        );

        let results = script_search(&ext, "one piece").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "A &amp; B");
        assert_eq!(results[0].url, "https://example.org/a/b?q=one%20piece");
        assert_eq!(results[0].author, "Page [12] of [30]|<x>|42|ok");

        let chapters = script_chapters(&ext, "10-25").unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters[0].name, "Ch. 10");
        assert_eq!(chapters[0].number.as_deref(), Some("25"));
        assert_eq!(chapters[0].volume.as_deref(), Some("2"));

        let pages = script_pages(&ext, "abc").unwrap();
        assert_eq!(
            pages,
            vec!["https://example.org/abc", "https://example.org/2.jpg"]
        );

        let _ = fs::remove_dir_all(&ext.dir);
    }

    #[test]
    fn missing_or_wrongly_typed_results_are_reported() {
        let ext = temp_extension("wrong", "fn search(q) { [#{ title: \"only title\" }] }");
        let error = script_search(&ext, "x").unwrap_err();
        assert!(error.contains("missing 'url'"), "{error}");
        let _ = fs::remove_dir_all(&ext.dir);
    }

    #[test]
    fn unescape_and_encode() {
        assert_eq!(
            html_unescape_impl("A &amp; B &lt;3 &#65; &#x42; &unknown;"),
            "A & B <3 A B &unknown;"
        );
        assert_eq!(url_encode_impl("a b/ç?x=1"), "a%20b%2F%C3%A7%3Fx%3D1");
    }

    #[test]
    fn manifest_validation() {
        let manifest = parse_manifest(
            r#"{ "id": "demo.source", "name": "Demo", "baseUrl": "https://example.org/", "nsfw": 1, "version": 2 }"#,
        )
        .unwrap();
        assert_eq!(manifest.id, "demo.source");
        assert_eq!(manifest.base_url, "https://example.org");
        assert!(manifest.nsfw);
        assert_eq!(manifest.version, "2");
        assert!(parse_manifest(r#"{ "id": "../evil", "name": "X" }"#).is_err());
        assert!(parse_manifest(r#"{ "id": "ok" }"#).is_err());
    }
}
