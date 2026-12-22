# mihon-rs — English README

A native Windows and Linux desktop port of Mihon's local library, chapter recognition, reader and Android
extension workflow, written in Rust with egui/eframe.

## Features

- Local manga library: image folders, **CBZ/ZIP, CBR/RAR, CB7/7Z, CBT/TAR, EPUB** and single image
  files with Mihon chapter recognition. Open files/folders from the Library toolbar or the built-in
  file/folder picker, drag and drop them onto the window, or pass paths on the command line.
  Added sources are persisted and covers are extracted automatically from the archive's first page.
- Online sources through Android APK/JAR extensions via an embedded Suwayomi/AndroidCompat Java
  bridge (bundled JRE).
- **Optional Desktop layout:** switch between the default Classic layout and a new Desktop layout
  in **Settings → Appearance → Layout** (sidebar navigation, responsive library/source grids,
  resume carousel, grouped history by title or local date, separate extension views with package
  filtering, dedicated reader header/tools and its own settings pages).
- **Reading languages:** sidebar, search and catalog language filters are selectable in
  **Settings → Languages** and remembered across restarts.
- **Custom download folder:** change, move, rescan or restore the downloads folder in
  **Settings → Downloads**. Moves ask for confirmation and verify copied chapters before deleting
  originals; active downloads or translations block folder changes.
- **History and download cleanup:** clear a chapter's progress, clear all history, or **Forget
  series** (removes history, library entry, downloads and saved translations). Deleting downloads
  also removes their saved translation caches.
- Extension repository management (Keiyoushi or any compatible `index.json` / `index.pb` repository)
  with install/update/remove, extension icons, cover and detail-page fallback extraction.
- MangaDex, Webtoon Hattı and other sources with masquerade/Cloudflare handling in an invisible
  helper browser when needed.
- Reader: left-to-right, right-to-left and continuous Webtoon modes, fit width/height, zoom,
  keyboard shortcuts, reading progress and completed-only markers.
- **Page jump:** click the page counter in the reader top bar to open a page picker with slider,
  numeric input, First/Last and Go buttons. Works in paged and Webtoon modes.
- **On-device translation (Windows and Linux, downloaded chapters only):** OCR + translation +
  inpainting with the embedded `comic-translate-core` crate and bundled ONNX models; no separate
  translation app. Works on Windows (DirectML GPU with CPU fallback) and Linux (CPU ONNX Runtime);
  models are bundled in both release archives. Works for CBZ chapters in the active downloads folder
  (Windows default `%LOCALAPPDATA%\mihon-rs\downloads`, Linux default
  `~/.local/share/mihon-rs/downloads`; customizable in **Settings → Downloads**).
  - Translate button in the reader header (Classic and Desktop; paged + Webtoon) and batch
    translation from the chapter list of downloaded chapters without opening the reader. Circular
    progress ring shows percentage; rows and the reader header show `translated / total` and
    remaining pages.
  - Cancel from the chapter list or reader; delete saved translations with confirmation; translated
    pages are cached on disk per downloads folder and automatically shown again when the chapter/app
    is reopened. Changing the downloads folder moves cached translations along; changing the
    source/target language cancels old in-flight jobs.
  - Two parallel translation workers, read-ahead for paged reading and parallel batch pages; Google
    Translate is used for the text (internet required). Source/target languages are configurable in
    **Settings → Translation** (Classic) or **Settings → Languages → Translation** (Desktop; default
    Japanese → Turkish).
- Real update tracking for online library entries with update badges on cards and navigation.
- Performance: visible-only cover loading with pass-aware cache eviction, worker-thread page
  preparation with direct RGB/grayscale paths, borrowed chapter lists and cached sort keys, plus
  ZIP/EPUB export that reuses a single archive reader per chapter.
- Parallel chapter downloads (configurable concurrency) with segmented HTTP Range downloads,
  resume, CBZ output, delete/cancel controls.
- Persistent settings: Turkish/English interface, Classic/Desktop layout, appearance (dark/light
  theme, six accent colors, OLED black mode, cover corner rounding, 90%–130% interface scale),
  reading languages, NSFW visibility, reader mode, fit width, library sort, download
  concurrency/connections, translation languages and keyboard bindings.
- History, downloaded chapters screen, batch download confirmation and many UI refinements.

## Requirements

- Windows 10/11 x64, or a Linux x64 desktop with OpenGL and X11/Wayland (Ubuntu 22.04+ / Debian 12+
  or similar, glibc 2.35+ and libstdc++6; required for the CPU ONNX Runtime translation engine).
- For Cloudflare/Turnstile-protected sources, one of Microsoft Edge, Google Chrome, Chromium or Brave
  must be installed (the app opens it hidden off-screen only when a challenge needs solving).
- End users do **not** need Java or Rust: the release archives bundle the JRE and Java bridge.
  See `KURULUM.en.md` for detailed Linux library and first-run instructions.

## Install (release archive)

**Windows x64**
1. Download `mihon-rs-windows-x64-<version>.zip` from GitHub Releases.
2. Extract the **whole** archive to a folder (keep `mihon-rs.exe`, `bridge/`, `models/`, the DLLs
   next to the exe and `library/` together).
3. Run `run.cmd` (or `mihon-rs.exe`).
4. If Windows SmartScreen warns about the unsigned executable, choose **More info → Run anyway**.

**Linux x64**
1. Download `mihon-rs-linux-x64-<version>.tar.gz` from GitHub Releases.
2. Extract it (keep `models/` next to `mihon-rs`) and run
   `chmod +x run.sh mihon-rs bridge/jre/bin/java && ./run.sh`.

Both platforms start with an empty library and empty extension catalog.

### Adding extensions

1. Open **Browse** (Göz At) and click the extension manager icon at the top right (**Extensions**).
2. Paste a repository URL, for example:
   `https://raw.githubusercontent.com/keiyoushi/extensions/repo/index.json`
3. Click **Add repository**, then install extensions from the catalog.
   No third-party extensions are bundled with this project.

### Local library

Pass a folder to the executable, for example `mihon-rs.exe "D:\Manga"`, or put manga folders inside
the bundled `library` folder next to `run.cmd`:

```text
library/
  My Manga/
    Chapter 1/001.jpg ...   (folder chapter)
    Chapter 2.cbz           (ZIP/CBZ chapter)
```

### Library backups

Open **Settings → Files → Library backup** on Desktop or scroll to **Library backup** in
Classic settings. Choose **Create backup** and select a folder. Keep the resulting
`.mihon-backup` file private. It is an unencrypted ZIP containing online library entries,
reading history, progress, settings and added local paths. Copy books and downloads
separately and reinstall any required extensions on the destination device.

Choose **Restore backup** to review the file before importing. Only open backups you trust.
Existing titles and chapter positions take priority. The preview flags titles with conflicting
sources and excludes them from the import. Replacing settings and adding local
paths are separate, optional choices. If storage fails partway through, fix the error and
open the same backup again to import the remaining records.

### Data location

User data is stored in `%LOCALAPPDATA%\mihon-rs` on Windows and in `~/.local/share/mihon-rs` (or
`$XDG_DATA_HOME/mihon-rs`) on Linux: settings, library records, progress, icons and cached
thumbnails. Downloaded chapters are stored in the active downloads folder (Windows default
`%LOCALAPPDATA%\mihon-rs\downloads`, Linux default `~/.local/share/mihon-rs/downloads`; changeable in
Settings → Downloads). Translation caches live under `<data folder>/translations/v1/`. Delete the user
data folder to reset the app. Never publish this folder.

## Build from source

Prerequisites: Windows x64 or Linux x64, Rust toolchain (`rustup`), Java 17+ to compile the bridge, and
the `bridge` runtime directory (`bridge/jre`, `bridge/classes`, `bridge/libs`,
`bridge/suwayomi-classes`, `bridge/suwayomi-overlay-classes`,
`bridge/suwayomi/Suwayomi-Server-v2.4.2373.jar`). The prebuilt runtime is distributed in the release
archives; large runtime files are intentionally excluded from Git. On Linux use `bridge/build_bridge.sh`
and `bridge/build_suwayomi.sh`; on Windows use `bridge\build_bridge.cmd` and
`bridge\build_suwayomi.cmd`. See `KURULUM.en.md` and `packaging/linux-release.yml` for Linux details.

For translation, `package_release.ps1` requires the local `models/` folder (`detection`, `inpainting`,
`ocr` ONNX models and dictionaries) plus `translate-runtime/` DLLs (`DirectML.dll`, `dxcompiler.dll`,
`dxil.dll`, `webgpu_dawn.dll`); they are excluded from Git and copied next to the executable into the
Windows ZIP. `packaging/package_linux.py` bundles the same `models/` folder into the Linux archive
(CPU ONNX Runtime; no Windows DLLs are included).

```powershell
cargo build --release
.\run.cmd
```

Tests:

```powershell
.\test.cmd
```

Release packaging (creates ZIP + SHA-256 in `dist/`):

```powershell
powershell -ExecutionPolicy Bypass -File .\package_release.ps1 -Version 0.3.1
```

## Documentation

- [KURULUM.md](KURULUM.md) — Turkish end-user installation guide.
- [PAYLASIM.md](PAYLASIM.md) — GitHub publishing and release packaging guide.
- [RELEASE_NOTES.md](RELEASE_NOTES.md) — bilingual release notes.
- [README.md](README.md) — detailed Turkish development notes.
- [DEVAM.md](DEVAM.md) — full engineering/change log.

## License and third-party notices

- Project code: Apache License 2.0 (`LICENSE`).
- Mihon / Tachiyomi, Suwayomi-Server / AndroidCompat (MPL 2.0), bundled Java runtimes (GPLv2 with
  Classpath Exception) and Rust crates: see `THIRD_PARTY_NOTICES.md`.

No third-party manga extensions or user data are included in the source repository or release archives.
