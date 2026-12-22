use mihon_rs::chapter_recognition::{parse_chapter_numbers, ChapterInput};
use mihon_rs::extensions::{self, AvailableExtension, ExtensionStore};
use mihon_rs::local;
use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
mihon-rs — desktop manga reader (port of Mihon's local reader core)

USAGE:
  mihon-rs [LIBRARY_DIR]                       Open the desktop window (default library dir: library)
  mihon-rs open [LIBRARY_DIR] [PATH...]        Same as above; extra CBZ/CBR/CB7/CBT/EPUB/image files or
                                               folders are added to local sources (or pass a file directly)
  mihon-rs library <LIBRARY_DIR>               List local manga and chapter counts
  mihon-rs chapters <MANGA_DIR|FILE>           List chapters with recognized volume/number
  mihon-rs pages <CHAPTER_PATH>                List the pages of a folder, .cbz/.cbr/.cb7/.cbt/.zip/.rar/.7z/.tar/.epub
  mihon-rs export <CHAPTER_PATH> <OUT_DIR>     Extract a chapter's pages to a folder
  mihon-rs identify <MANGA_TITLE> <NAME>...    Recognize volume/chapter numbers for chapter names
                                               (names from most to least recent)
  mihon-rs missing <NUMBER>...                 Count missing whole chapters

EXTENSIONS:
  mihon-rs ext repo list                       List configured extension repositories
  mihon-rs ext repo add <URL>                  Add a repository (index.json / index.min.json / index.pb)
  mihon-rs ext repo remove <URL>               Remove a repository
  mihon-rs ext list [--nsfw] [FILTER]          Fetch repositories and list available extensions
  mihon-rs ext installed                       List installed extension APKs
  mihon-rs ext install <PKG>                   Download an extension APK from the configured repos
  mihon-rs ext uninstall <PKG>                 Remove an installed extension

SCRIPT EXTENSIONS (native, run on PC):
  mihon-rs ext scripts list                    List installed script extensions
  mihon-rs ext scripts new <id> <name> <url>   Create a script extension scaffold to edit
  mihon-rs ext scripts install <dir|zip|url>   Install a script extension
  mihon-rs ext scripts remove <id>             Remove a script extension
  mihon-rs ext scripts search <id> <query>     Search manga with a script extension
  mihon-rs ext scripts chapters <id> <url>     List chapters of a manga
  mihon-rs ext scripts pages <id> <url>        List page image URLs of a chapter

READER KEYS:
  Space / PgDn / PgUp                          Turn pages
  Left / Right                                 Previous / next chapter (can be changed)
  Home / End                                   First / last page
  F                                            Toggle fit width / fit height
  F11                                          Toggle fullscreen (Esc leaves it)
";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(command) = args.first().map(String::as_str) else {
        return finish(cmd_open(&[]));
    };
    let result = match command {
        "open" => cmd_open(&args[1..]),
        "library" => cmd_library(&args[1..]),
        "chapters" => cmd_chapters(&args[1..]),
        "pages" => cmd_pages(&args[1..]),
        "export" => cmd_export(&args[1..]),
        "identify" => cmd_identify(&args[1..]),
        "missing" => cmd_missing(&args[1..]),
        "ext" | "extensions" => cmd_ext(&args[1..]),
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            Ok(())
        }
        other if other.starts_with('-') => Err(format!("unknown option '{other}'\n\n{USAGE}")),
        _ => cmd_open(&args),
    };
    finish(result)
}

fn finish(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_open(args: &[String]) -> Result<(), String> {
    let mut default_library = PathBuf::from("library");
    if !default_library.is_dir() {
        // Double-clicking target/<profile>/mihon-rs.exe runs with that folder as the
        // working directory, so resolve the repo-root `library` folder next to it.
        if let Ok(exe) = std::env::current_exe() {
            let in_target_profile = exe
                .parent()
                .and_then(|dir| dir.file_name())
                .is_some_and(|name| name == "debug" || name == "release");
            if let Some(repo_root) = exe
                .parent()
                .and_then(|dir| dir.parent())
                .and_then(|dir| dir.parent())
            {
                let candidate = repo_root.join("library");
                if candidate.is_dir() || in_target_profile {
                    default_library = candidate;
                }
            }
        }
    }
    let mut library = default_library.clone();
    let mut extra: Vec<PathBuf> = Vec::new();
    if let Some(first_arg) = args.first() {
        let first = PathBuf::from(first_arg);
        if first.is_dir() {
            library = first;
            extra.extend(args[1..].iter().map(PathBuf::from));
        } else {
            extra.extend(args.iter().map(PathBuf::from));
        }
    }
    if !library.is_dir() {
        if library == default_library {
            std::fs::create_dir_all(&library).map_err(|e| {
                format!(
                    "cannot create library directory '{}': {e}",
                    library.display()
                )
            })?;
        } else {
            return Err(format!(
                "library directory '{}' does not exist (create it and add manga folders, or pass another path)",
                library.display()
            ));
        }
    }
    for path in &extra {
        if !path.exists() {
            return Err(format!("path '{}' does not exist", path.display()));
        }
        if path.is_file() && !local::is_supported_local_file(path) {
            return Err(format!("unsupported file type: {}", path.display()));
        }
    }
    local::scan_library(&library).map_err(|e| format!("cannot read library: {e}"))?;
    mihon_rs::gui::run_with_local(library, extra)
}

fn cmd_library(args: &[String]) -> Result<(), String> {
    let dir = require_dir(args.first(), "library directory")?;
    let mangas =
        local::scan_library_with_paths(dir, &[]).map_err(|e| format!("cannot read library: {e}"))?;
    if mangas.is_empty() {
        println!("(no manga found in {})", dir.display());
    }
    for manga in mangas {
        match local::list_chapters(&manga.path) {
            Ok(chapters) => println!("{:>4} chapters  {}", chapters.len(), manga.name),
            Err(e) => println!("        error  {} ({e})", manga.name),
        }
    }
    Ok(())
}

fn cmd_chapters(args: &[String]) -> Result<(), String> {
    let path = require_path(args.first(), "manga path")?;
    let chapters = local::list_chapters(path).map_err(|e| format!("cannot list chapters: {e}"))?;
    if chapters.is_empty() {
        println!("(no supported chapters)");
    }
    for chapter in chapters {
        let volume = chapter
            .volume
            .as_deref()
            .map_or("-".to_string(), |v| format!("v{v}"));
        let number = chapter
            .number
            .as_deref()
            .map_or("?".to_string(), |n| format!("ch.{n}"));
        let pages = local::list_pages(&chapter.path)
            .map(|p| format!("{:>4} pages", p.len()))
            .unwrap_or_else(|e| format!("unreadable ({e})"));
        println!("{volume:>5} {number:<9} {pages}  {}", chapter.name);
    }
    Ok(())
}

fn cmd_pages(args: &[String]) -> Result<(), String> {
    let path = require_path(args.first(), "chapter path")?;
    let pages = local::list_pages(path)?;
    for (i, page) in pages.iter().enumerate() {
        println!("{:>4}. {page}", i + 1);
    }
    if pages.is_empty() {
        println!("(no readable pages)");
    }
    Ok(())
}

fn cmd_export(args: &[String]) -> Result<(), String> {
    let path = require_path(args.first(), "chapter path")?;
    let out = require_path(args.get(1), "output directory")?;
    let count = local::export_chapter(path, out)?;
    println!("exported {count} pages to {}", out.display());
    Ok(())
}

fn cmd_identify(args: &[String]) -> Result<(), String> {
    let title = args.first().ok_or("missing manga title")?;
    let names = &args[1..];
    if names.is_empty() {
        return Err("give at least one chapter name".to_string());
    }
    let chapters: Vec<ChapterInput> = names
        .iter()
        .map(|name| ChapterInput {
            name: name.clone(),
            number: None,
            volume: None,
        })
        .collect();
    for (name, numbers) in names.iter().zip(parse_chapter_numbers(title, &chapters)) {
        let volume = numbers.volume.as_deref().map_or("-", |v| v);
        let chapter = numbers.chapter.as_deref().map_or("?", |c| c);
        println!("vol {volume:<4} ch {chapter:<8} {name}");
    }
    Ok(())
}

fn cmd_missing(args: &[String]) -> Result<(), String> {
    let numbers: Vec<f64> = args
        .iter()
        .map(|a| a.parse::<f64>().map_err(|_| format!("not a number: {a}")))
        .collect::<Result<_, _>>()?;
    println!(
        "{}",
        mihon_rs::chapter_recognition::missing_chapters_count(&numbers)
    );
    Ok(())
}

fn cmd_ext(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("repo") => cmd_ext_repo(&args[1..]),
        Some("list") => cmd_ext_list(&args[1..]),
        Some("install") => cmd_ext_install(args.get(1)),
        Some("uninstall") | Some("remove") => cmd_ext_uninstall(args.get(1)),
        Some("installed") => cmd_ext_installed(),
        Some("scripts") | Some("script") => cmd_ext_scripts(&args[1..]),
        Some("apk") => cmd_ext_apk(&args[1..]),
        _ => Err("usage: mihon-rs ext <repo add URL | repo list | repo remove URL | list [--nsfw] [FILTER] | installed | install PKG | uninstall PKG>".to_string()),
    }
}

fn cmd_ext_repo(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("list") | None => {
            let repos = extensions::load_repos();
            if repos.is_empty() {
                println!("(no repositories; add one with: mihon-rs ext repo add <URL>)");
            }
            for repo in repos {
                println!(
                    "{:<16} [{}] {:<8} {}",
                    repo.name,
                    repo.badge_label,
                    if repo.is_legacy { "legacy" } else { "v2" },
                    repo.index_url
                );
            }
            Ok(())
        }
        Some("add") => {
            let raw = args.get(1).ok_or("usage: mihon-rs ext repo add <URL>")?;
            let store = extensions::fetch_store(raw)?;
            let mut repos = extensions::load_repos();
            match repos
                .iter_mut()
                .find(|repo| repo.index_url == store.index_url)
            {
                Some(existing) => *existing = store.clone(),
                None => repos.push(store.clone()),
            }
            extensions::save_repos(&repos)?;
            println!("Added repository '{}' ({})", store.name, store.index_url);
            match extensions::fetch_extensions(&store) {
                Ok(list) => println!("  {} extensions available", list.len()),
                Err(e) => println!("  warning: could not fetch extensions yet: {e}"),
            }
            Ok(())
        }
        Some("remove") => {
            let raw = args.get(1).ok_or("usage: mihon-rs ext repo remove <URL>")?;
            let normalized = extensions::normalize_repo_url(raw);
            let mut repos = extensions::load_repos();
            let before = repos.len();
            repos.retain(|repo| repo.index_url != normalized && repo.index_url != raw.trim());
            if repos.len() == before {
                return Err(format!("repository not found: {raw}"));
            }
            extensions::save_repos(&repos)?;
            println!("Removed repository {raw}");
            Ok(())
        }
        Some(other) => Err(format!("unknown repo command '{other}'")),
    }
}

fn fetch_all_catalogs(repos: &[ExtensionStore]) -> Vec<(ExtensionStore, Vec<AvailableExtension>)> {
    let mut catalogs = Vec::new();
    for repo in repos {
        match extensions::fetch_extensions(repo) {
            Ok(list) => catalogs.push((repo.clone(), list)),
            Err(e) => eprintln!("warning: {}: {e}", repo.name),
        }
    }
    catalogs
}

fn cmd_ext_list(args: &[String]) -> Result<(), String> {
    let mut show_nsfw = false;
    let mut filter = String::new();
    for arg in args {
        if arg == "--nsfw" {
            show_nsfw = true;
        } else if filter.is_empty() {
            filter = arg.to_lowercase();
        }
    }
    let repos = extensions::load_repos();
    if repos.is_empty() {
        return Err(
            "no repositories configured; add one with: mihon-rs ext repo add <URL>".to_string(),
        );
    }
    let catalogs = fetch_all_catalogs(&repos);
    let installed = extensions::load_installed();
    let mut rows: Vec<&AvailableExtension> = Vec::new();
    let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (_, list) in &catalogs {
        for extension in list {
            if !show_nsfw && extension.content_warning.is_nsfw() {
                continue;
            }
            if !filter.is_empty()
                && !extension.name.to_lowercase().contains(&filter)
                && !extension.pkg_name.to_lowercase().contains(&filter)
            {
                continue;
            }
            match seen.get(extension.pkg_name.as_str()) {
                Some(&index) if rows[index].version_code >= extension.version_code => {}
                Some(&index) => {
                    rows[index] = extension;
                }
                None => {
                    seen.insert(extension.pkg_name.as_str(), rows.len());
                    rows.push(extension);
                }
            }
        }
    }
    rows.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.pkg_name.cmp(&b.pkg_name))
    });
    for extension in &rows {
        let state = match installed.iter().find(|i| i.pkg_name == extension.pkg_name) {
            Some(entry) if entry.version_code < extension.version_code => "update",
            Some(_) => "installed",
            None => "available",
        };
        println!(
            "{:<9} {:<28} v{:<10} {:<6} {:<8} {}",
            state,
            truncate(&extension.name, 28),
            truncate(&extension.version_name, 10),
            extension.lang,
            extension.content_warning.label(),
            extension.pkg_name
        );
    }
    println!(
        "{} extensions listed ({} installed)",
        rows.len(),
        installed.len()
    );
    Ok(())
}

fn truncate(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        value.to_string()
    } else {
        let mut out: String = value.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('~');
        out
    }
}

fn cmd_ext_install(pkg: Option<&String>) -> Result<(), String> {
    let pkg = pkg.ok_or("usage: mihon-rs ext install <PKG>")?;
    let repos = extensions::load_repos();
    if repos.is_empty() {
        return Err(
            "no repositories configured; add one with: mihon-rs ext repo add <URL>".to_string(),
        );
    }
    let catalogs = fetch_all_catalogs(&repos);
    let (extension, _store) = extensions::find_extension(&catalogs, pkg)
        .ok_or_else(|| format!("extension not found in the configured repositories: {pkg}"))?;
    println!(
        "Downloading {} v{} from {} ...",
        extension.name, extension.version_name, extension.apk_url
    );
    let entry = extensions::install_extension(extension)?;
    let jar = extensions::installed_jar_path(&entry);
    println!(
        "Installed {} v{} -> {}",
        entry.name,
        entry.version_name,
        entry.apk_path.display()
    );
    if jar.is_file() {
        println!("  runnable jar: {}", jar.display());
    } else {
        println!(
            "  note: this repository has no jarUrl artifact, so the extension cannot be run on PC"
        );
    }
    Ok(())
}

fn cmd_ext_uninstall(pkg: Option<&String>) -> Result<(), String> {
    let pkg = pkg.ok_or("usage: mihon-rs ext uninstall <PKG>")?;
    extensions::uninstall_extension(pkg)?;
    println!("Removed {pkg}");
    Ok(())
}

fn cmd_ext_installed() -> Result<(), String> {
    let installed = extensions::load_installed();
    if installed.is_empty() {
        println!("(no installed extensions)");
    }
    for entry in installed {
        println!(
            "{:<24} v{:<10} {:<40} {}",
            entry.name,
            entry.version_name,
            entry.pkg_name,
            entry.apk_path.display()
        );
    }
    Ok(())
}

fn cmd_ext_scripts(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("list") | None => {
            let scripts = mihon_rs::script::load_script_extensions();
            if scripts.is_empty() {
                println!(
                    "(no script extensions; create one with: mihon-rs ext scripts new <id> <name> <base_url>)"
                );
            }
            for ext in scripts {
                println!(
                    "{:<20} v{:<8} {:<4} {:<24} {}",
                    ext.manifest.id,
                    ext.manifest.version,
                    ext.manifest.lang,
                    ext.manifest.name,
                    ext.dir.display()
                );
            }
            Ok(())
        }
        Some("install") => {
            let input = args
                .get(1)
                .ok_or("usage: mihon-rs ext scripts install <folder|zip|url>")?;
            let ext = mihon_rs::script::install_script(input)?;
            println!(
                "Installed script extension '{}' ({}) v{} -> {}",
                ext.manifest.name,
                ext.manifest.id,
                ext.manifest.version,
                ext.dir.display()
            );
            Ok(())
        }
        Some("remove") | Some("uninstall") => {
            let id = args
                .get(1)
                .ok_or("usage: mihon-rs ext scripts remove <id>")?;
            mihon_rs::script::remove_script(id)?;
            println!("Removed script extension {id}");
            Ok(())
        }
        Some("new") => {
            let id = args
                .get(1)
                .ok_or("usage: mihon-rs ext scripts new <id> <name> <base_url>")?;
            let name = args.get(2).ok_or("missing <name>")?;
            let base = args.get(3).map(String::as_str).unwrap_or("");
            let ext = mihon_rs::script::new_script(id, name, base)?;
            println!(
                "Created script scaffold at {}\nEdit main.rhai, then test with: mihon-rs ext scripts search {id} <query>",
                ext.dir.display()
            );
            Ok(())
        }
        Some("search") => {
            let (ext, rest) = find_script_arg(args)?;
            let query = rest.join(" ");
            if query.trim().is_empty() {
                return Err("usage: mihon-rs ext scripts search <id> <query>".to_string());
            }
            let results = mihon_rs::script::script_search(&ext, &query)?;
            if results.is_empty() {
                println!("(no results)");
            }
            for (i, result) in results.iter().enumerate() {
                println!(
                    "{:>3}. {}  [{}]  {}",
                    i + 1,
                    result.title,
                    result.author,
                    result.url
                );
            }
            Ok(())
        }
        Some("chapters") => {
            let (ext, rest) = find_script_arg(args)?;
            let url = rest
                .first()
                .ok_or("usage: mihon-rs ext scripts chapters <id> <manga_url>")?;
            let chapters = mihon_rs::script::script_chapters(&ext, url)?;
            if chapters.is_empty() {
                println!("(no chapters)");
            }
            for chapter in chapters {
                println!("{}  ({})", chapter.name, chapter.url);
            }
            Ok(())
        }
        Some("pages") => {
            let (ext, rest) = find_script_arg(args)?;
            let url = rest
                .first()
                .ok_or("usage: mihon-rs ext scripts pages <id> <chapter_url>")?;
            let pages = mihon_rs::script::script_pages(&ext, url)?;
            if pages.is_empty() {
                println!("(no pages)");
            }
            for (i, page) in pages.iter().enumerate() {
                println!("{:>3}. {}", i + 1, page);
            }
            Ok(())
        }
        Some(other) => Err(format!("unknown scripts command '{other}'")),
    }
}

fn resolve_apk_jar(arg: Option<&String>) -> Result<std::path::PathBuf, String> {
    let value = arg.ok_or("missing extension jar path or package name")?;
    let path = std::path::PathBuf::from(value);
    if path.is_file() {
        return Ok(path);
    }
    if let Some(entry) = mihon_rs::extensions::load_installed()
        .into_iter()
        .find(|entry| entry.pkg_name == *value || entry.name.eq_ignore_ascii_case(value))
    {
        let jar = mihon_rs::extensions::installed_jar_path(&entry);
        if jar.is_file() {
            return Ok(jar);
        }
        return Err(format!(
            "{} is installed but has no runnable jar (legacy repository without jarUrl?)",
            entry.name
        ));
    }
    Err(format!(
        "not a jar file or installed extension package: {value}"
    ))
}

fn cmd_ext_apk(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("list") => {
            let jar = resolve_apk_jar(args.get(1))?;
            for source in mihon_rs::apk_bridge::list_sources(&jar)? {
                println!(
                    "{:>3}. {:<24} {:<6} {:<40} {}",
                    source.index, source.name, source.lang, source.base_url, source.id
                );
            }
            Ok(())
        }
        Some("search") => {
            let jar = resolve_apk_jar(args.get(1))?;
            let index: usize = args
                .get(2)
                .ok_or("usage: mihon-rs ext apk search <jar|pkg> <sourceIndex> <query>")?
                .parse()
                .map_err(|_| "source index must be a number")?;
            let query = args[3..].join(" ");
            if query.trim().is_empty() {
                return Err("missing search query".to_string());
            }
            for (i, result) in mihon_rs::apk_bridge::search(&jar, index, &query)?
                .iter()
                .enumerate()
            {
                println!(
                    "{:>3}. {}  [{}]  {}",
                    i + 1,
                    result.title,
                    result.author,
                    result.url
                );
            }
            Ok(())
        }
        Some("chapters") => {
            let jar = resolve_apk_jar(args.get(1))?;
            let index: usize = args
                .get(2)
                .ok_or(
                    "usage: mihon-rs ext apk chapters <jar|pkg> <sourceIndex> <mangaUrl> [title]",
                )?
                .parse()
                .map_err(|_| "source index must be a number")?;
            let manga_url = args.get(3).ok_or("missing manga url")?;
            let title = args.get(4).map(String::as_str).unwrap_or("");
            let result = mihon_rs::apk_bridge::chapters(&jar, index, manga_url, title)?;
            println!(
                "manga: {} | author: {} | chapters: {}",
                result.manga.title,
                result.manga.author,
                result.chapters.len()
            );
            for chapter in &result.chapters {
                println!("{}  ({})", chapter.name, chapter.url);
            }
            Ok(())
        }
        Some("pages") => {
            let jar = resolve_apk_jar(args.get(1))?;
            let index: usize = args
                .get(2)
                .ok_or("usage: mihon-rs ext apk pages <jar|pkg> <sourceIndex> <chapterUrl> [name]")?
                .parse()
                .map_err(|_| "source index must be a number")?;
            let chapter_url = args.get(3).ok_or("missing chapter url")?;
            let name = args.get(4).map(String::as_str).unwrap_or("");
            for (i, page) in mihon_rs::apk_bridge::pages(&jar, index, chapter_url, name, "")?
                .iter()
                .enumerate()
            {
                println!("{:>3}. {}", i + 1, page);
            }
            Ok(())
        }
        Some("image") => {
            let jar = resolve_apk_jar(args.get(1))?;
            let index: usize = args
                .get(2)
                .ok_or(
                    "usage: mihon-rs ext apk image <jar|pkg> <sourceIndex> <chapterUrl> <chapterName> <pageNumber> <outFile>",
                )?
                .parse()
                .map_err(|_| "source index must be a number")?;
            let chapter_url = args.get(3).ok_or("missing chapter url")?;
            let chapter_name = args.get(4).map(String::as_str).unwrap_or("");
            let page_number: usize = args
                .get(5)
                .ok_or("missing 1-based page number")?
                .parse()
                .map_err(|_| "page number must be a number")?;
            let out = args.get(6).ok_or("missing output file")?;
            if page_number == 0 {
                return Err("page number is 1-based".to_string());
            }
            let image = mihon_rs::apk_bridge::fetch_image(
                &jar,
                index,
                chapter_url,
                chapter_name,
                page_number - 1,
                "",
            )?;
            std::fs::write(out, &image.bytes).map_err(|e| format!("cannot write {out}: {e}"))?;
            println!(
                "page {page_number}: {} bytes ({}) {} -> {out}",
                image.bytes.len(),
                image.content_type,
                image.url
            );
            Ok(())
        }
        _ => Err("usage: mihon-rs ext apk <list|search|chapters|pages|image> <jar|pkg> ...".to_string()),
    }
}

fn find_script_arg(
    args: &[String],
) -> Result<(mihon_rs::script::ScriptExtension, Vec<String>), String> {
    let id = args.get(1).ok_or("missing script extension id")?;
    let ext = mihon_rs::script::load_script_extensions()
        .into_iter()
        .find(|ext| &ext.manifest.id == id)
        .ok_or_else(|| format!("script extension not found: {id}"))?;
    Ok((ext, args[2..].to_vec()))
}

fn require_path<'a>(arg: Option<&'a String>, what: &str) -> Result<&'a Path, String> {
    let value = arg.ok_or_else(|| format!("missing {what}"))?;
    let path = Path::new(value);
    if !path.exists() {
        return Err(format!("{what} '{}' does not exist", path.display()));
    }
    Ok(path)
}

fn require_dir<'a>(arg: Option<&'a String>, what: &str) -> Result<&'a Path, String> {
    let path = require_path(arg, what)?;
    if !path.is_dir() {
        return Err(format!("{what} '{}' is not a directory", path.display()));
    }
    Ok(path)
}
