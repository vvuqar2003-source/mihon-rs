# Mikeyomi Installation / Kurulum (English)

## Windows x64

1. Download `mikeyomi-windows-x64-<version>.zip` from GitHub Releases.
2. Extract the **whole** archive to a folder (`mikeyomi.exe`, `run.cmd`, `bridge/`, `models/`, the
   DLLs next to the exe and `library/` together).
3. Run `run.cmd`. If SmartScreen warns, choose **More info → Run anyway** (unsigned build).
4. No Java or Rust is required; the release bundles the runtime. Edge/Chrome/Brave is needed only for
   Cloudflare/Turnstile-protected sources (opened hidden off-screen when needed).

### In-app translation (Windows and Linux)

The Windows ZIP bundles the translation models (`models/`) and GPU runtime DLLs (`DirectML.dll`,
`dxcompiler.dll`, `dxil.dll`, `webgpu_dawn.dll`) next to `mikeyomi.exe`; keep them together. The Linux
TAR.GZ bundles the same `models/` folder next to `mikeyomi` and uses CPU ONNX Runtime (no Windows
DLLs are needed).

- Translation works **only for already-downloaded chapters** (CBZ files in the active downloads
  folder; Windows default `%LOCALAPPDATA%\mikeyomi\downloads`, Linux default
  `~/.local/share/mikeyomi/downloads`; changeable in **Settings → Downloads**).
  Online pages, non-downloaded chapters and local-library folders are not translated.
- Open a downloaded chapter, then press **Translate** in the reader header (Classic and Desktop
  layouts; paged and Webtoon modes are supported). Or, in a downloaded chapter row of the manga
  details screen, press the circular progress button to translate the whole chapter in the
  background without opening the reader.
- The circular ring shows the translated percentage; the row subtitle and reader header show
  `translated / total` and remaining pages. Press the ring while it is running (or the **Cancel**
  button in the reader) to cancel; translated pages already completed are kept. Use the trash icon
  (with confirmation) to delete all saved translations for that chapter. Deleting downloaded
  chapters and **Forget series** also remove their saved translations.
- Translated pages are stored under `<data folder>/translations/v1/`
  (`%LOCALAPPDATA%\mikeyomi\translations\v1\` on Windows,
  `~/.local/share/mikeyomi/translations/v1/` on Linux; scoped per downloads folder, so equally named
  chapters in different folders do not collide) and are loaded automatically when you reopen the
  chapter or restart the app. Moving the downloads folder carries saved translations along.
- Choose source/target languages in **Settings → Translation** (Classic) or **Settings → Languages
  → Translation** (Desktop; default Japanese → Turkish). The text translation uses Google Translate,
  so an internet connection is required; detection/OCR/inpainting run locally with ONNX Runtime
  (Windows: DirectML GPU with CPU fallback; Linux: CPU). The first translation loads the models
  (a few seconds).

## Linux x64

Requirements: a desktop Linux x64 distribution with OpenGL/X11 or Wayland (Ubuntu 22.04+ / Debian 12+
or similar, glibc 2.35+ and libstdc++6; needed for the CPU ONNX Runtime translation engine). No Java
or Rust is required; the release bundles the JRE and Java bridge.

1. Download `mikeyomi-linux-x64-<version>.tar.gz` from GitHub Releases.
2. Extract and run:
   ```bash
   tar -xzf mikeyomi-linux-x64-<version>.tar.gz
   cd mikeyomi-linux-x64
   chmod +x run.sh mikeyomi bridge/jre/bin/java
   ./run.sh
   ```
   Keep the bundled `models/` folder next to `mikeyomi` for in-app translation. If your archive
   manager preserves permissions, `chmod` is not needed.
3. On Ubuntu/Debian, if OpenGL/X11 libraries are missing:
   ```bash
   sudo apt-get install -y libgl1 libegl1 libxkbcommon0 libxkbcommon-x11-0 libx11-6 libxcursor1 libxi6 libxrandr2
   ```
4. For Cloudflare/Turnstile-protected sources, install Google Chrome, Chromium, Microsoft Edge or Brave
   (`google-chrome`, `chromium`, `chromium-browser`, `microsoft-edge` or `brave-browser` on `PATH` or
   `/usr/bin`). The app launches it hidden/offscreen only when solving a challenge.
5. First start is empty: open **Browse → Extensions** (top-right icon), add a repository URL such as
   `https://raw.githubusercontent.com/keiyoushi/extensions/repo/index.json`, then install extensions.

User data on Linux is stored in `~/.local/share/mikeyomi` or `$XDG_DATA_HOME/mikeyomi`
(`%LOCALAPPDATA%\mikeyomi` on Windows). Downloaded chapters live in the active downloads folder
(Windows default `%LOCALAPPDATA%\mikeyomi\downloads`, Linux default
`~/.local/share/mikeyomi/downloads`; configurable in **Settings → Downloads**). The translation
cache is under `<data folder>/translations/v1/` on both platforms.

## Adding extensions (all platforms)

1. Open **Browse** and click the extension manager icon (**Extensions**).
2. Enter a repository URL (example Keiyoushi URL above) and click **Add repository**.
3. Install extensions from the catalog. No third-party extensions are bundled with the app.

## Local library

**Supported formats:** folders of images, **CBZ/ZIP, CBR/RAR, CB7/7Z, CBT/TAR, EPUB** and single image
files (JPG/JPEG, PNG, WebP, GIF, BMP, TIFF, ICO, TGA, QOI, PNM). A CBZ/CBR/CB7/CBT/EPUB file can be
opened directly as a standalone manga, or placed inside a manga folder as one chapter; folders can
contain chapter folders, archive files or a single set of loose images.

Ways to add local manga:

- In **Library**, click **+** to pick files or the folder button to pick a folder, then choose
  **Add selected file/folder**. You can also click **Add this folder** to add the folder you are
  currently browsing.
- **Drag and drop** files or folders from your file manager anywhere onto the app window.
- Put manga folders/archives directly in the bundled `library/` folder.
- Pass paths on the command line (files and folders are added to your local sources):

```bash
./mikeyomi "/path/to/manga.cbz" "/path/to/manga/folder"   # Linux
mikeyomi.exe "D:\Manga\One Piece.cbz" "D:\Manga"          # Windows
```

Added files/folders are saved in `local_paths.tsv` under the user data folder and can be removed in
**Settings → Library → Added local sources**. Covers are extracted automatically from the cover image
or the first page. Manga that are containers of several manga folders (e.g. a folder with
`Series A/Chapter 1.cbz` and `Series B.cbz`) show every series separately. To remove a single local
manga from the library without touching the disk, use **Remove from library** in its details page.

Other useful commands:

```bash
./mikeyomi chapters "/path/to/file.cbz"   # list chapters (file or folder)
./mikeyomi pages "/path/to/file.cbz"      # list pages inside any supported archive
./mikeyomi export "/path/to/file.cbz" out # extract pages to a folder
```

## Appearance

Open **Settings → Appearance** to change the layout (**Classic** or **Desktop**), dark/light theme,
**accent color** (blue, purple, green, orange, pink, teal), **OLED black** background (pure black
surfaces in dark mode), **corner rounding** of covers and the **interface scale** (90%–130%).
**Reset appearance defaults** restores the standard look without affecting your library or
extensions. Reading languages and translation languages live in the Languages page (Desktop) or
Settings sections (Classic); the download folder is in **Settings → Downloads**.

## License

Project code: Apache-2.0 (`LICENSE`). Third-party notices: `THIRD_PARTY_NOTICES.md`.
