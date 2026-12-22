# mihon-rs

## English

**mihon-rs** is a native Windows and Linux desktop port of Mihon's local library, chapter
recognition, reader and Android extension workflow, built with Rust and egui.

### Download & run

**Windows x64** (Windows 10/11):
1. Download `mihon-rs-windows-x64-0.3.1.zip` from [Releases](https://github.com/vvuqar2003-source/mihon-rs/releases).
2. Extract the **whole** ZIP (`mihon-rs.exe`, `run.cmd`, `bridge/`, `models/`, the DLLs next to the exe and `library/` together) and run `run.cmd`.
   If SmartScreen warns, choose **More info → Run anyway** (unsigned build).

**Linux x64** (Ubuntu 22.04+/Debian 12+ or similar desktop):
1. Download `mihon-rs-linux-x64-0.3.1.tar.gz` from [Releases](https://github.com/vvuqar2003-source/mihon-rs/releases).
2. Extract and run (keep the bundled `models/` folder next to `mihon-rs`):
   ```bash
   tar -xzf mihon-rs-linux-x64-0.3.1.tar.gz
   cd mihon-rs-linux-x64
   chmod +x run.sh mihon-rs bridge/jre/bin/java
   ./run.sh
   ```
   Needs a desktop with OpenGL and X11/Wayland (`libgl1 libegl1 libxkbcommon0 libxkbcommon-x11-0 libx11-6`
   on Debian/Ubuntu, glibc 2.35+ and libstdc++6; details in [KURULUM.en.md](KURULUM.en.md)). Keep the
   bundled `models/` folder next to `mihon-rs`; translation is included on Linux and runs on CPU.

Java and Rust are not required on either platform. For Cloudflare/Turnstile-protected sources,
Edge, Chrome, Chromium or Brave must be installed (launched hidden/off-screen only when needed).

### First start

- The app opens with an **empty library** and **empty extension catalog**; no third-party extensions are bundled.
- To add extensions: **Browse → Extensions** (top-right icon) → paste a repository URL and click
  **Add repository**. Example Keiyoushi URL:
  `https://raw.githubusercontent.com/keiyoushi/extensions/repo/index.json`
- Local manga: open **Library → +** (file) or the folder button, drag and drop files/folders onto the
  window, pass paths (`mihon-rs.exe "D:\Manga\One Piece.cbz"` / `./mihon-rs "/path/manga"`), or put
  manga folders/CBZ files in `library/`. Supported: folders of images, **CBZ/ZIP, CBR/RAR, CB7/7Z,
  CBT/TAR, EPUB** and single image files (JPG, PNG, WebP, GIF, BMP, TIFF, ICO, TGA, QOI, PNM).
  Added files/folders are remembered and appear in the Library with automatically extracted covers.
- User data: `%LOCALAPPDATA%\mihon-rs` on Windows; `~/.local/share/mihon-rs` (or `$XDG_DATA_HOME/mihon-rs`) on Linux.

### Features

- Local folders, CBZ/ZIP, CBR/RAR, CB7/7Z, CBT/TAR, EPUB and image files with Mihon-style chapter recognition.
- Appearance settings: dark/light theme, **accent colors** (blue, purple, green, orange, pink, teal),
  **OLED black** mode, **cover corner rounding** and **interface scale** (90–130%).
- **Optional Desktop layout:** switch between Classic (default) and Desktop in **Settings → Appearance → Layout**
  (sidebar navigation, responsive grids, resume carousel, grouped history, separate extension views, reader tools).
- **Reading languages**, **custom download folder** with verified moves, and **Forget series** cleanup in Settings.
- Android APK/JAR extensions via embedded Suwayomi/AndroidCompat bridge and bundled JRE (Windows and Linux).
- Browse/search across sources, catalog install/update/remove, cached extension icons and cover fallbacks.
- Create and restore library backups in Settings. See [Library backups](README.en.md#library-backups) for details.
- LTR, RTL and continuous Webtoon reader; fullscreen (F11), zoom, fit width, keyboard shortcuts, reading progress.
- **Page jump:** clicking the page counter in the Classic reader top bar or the Desktop page chip opens a page
  picker (slider, page number field, First/Last/Go). Works in paged and Webtoon modes; Webtoon opens the
  chosen page directly.
- **In-app translation (Windows and Linux, downloaded chapters only):** embedded Rust translation core
  (`comic-translate-core`) with bundled ONNX detection/OCR/inpainting models; no separate translation
  app. Works on Windows (DirectML GPU with CPU fallback) and Linux (CPU ONNX Runtime), for CBZ chapters in
  the active downloads folder (Windows default `%LOCALAPPDATA%\mihon-rs\downloads`, Linux default
  `~/.local/share/mihon-rs/downloads`; customizable in **Settings → Downloads**). Page translation in paged
  and Webtoon modes plus batch chapter translation from the chapter list in both Classic and Desktop
  layouts. Circular progress shows translated/remaining pages and percentage; cancel from chapter list or
  reader; delete saved translations with confirmation. Translated pages are stored as JPEG under
  `<data folder>/translations/v1/` (scoped per downloads folder, moved with the folder) and reloaded
  automatically when a chapter/app is reopened. Two parallel workers + paged read-ahead. Source/target
  languages are in **Settings → Translation** (Classic) or **Settings → Languages → Translation** (Desktop;
  internet required for Google Translate; default Japanese → Turkish).
- Online update tracking with badges, parallel chapter downloads with segmented HTTP Range resume.
- Performance: visible-only cover loading with a pass-aware cache, worker-thread page preparation
  (direct RGB/grayscale fast paths), zero-copy chapter lists and cached library sort keys.
- Turkish/English UI, persistent reader/download/sort settings.

### Build from source

Requires Rust (`rustup`), the `bridge/` runtime (JRE + `Suwayomi-Server` JAR + compiled bridge classes;
included in the release archives, excluded from Git) and Java 17+ to compile the bridge.

- **Windows:** `cargo build --release`, `.\test.cmd`, `.\package_release.ps1 -Version 0.3.1` (ZIP + SHA-256).
- **Linux:** run `bridge/build_bridge.sh` and `bridge/build_suwayomi.sh`, then `cargo build --release --locked`;
  the packaging steps are in `packaging/linux-release.yml` (which also fetches `models/` from the Windows
  release; move it to `.github/workflows/` to run it in CI).
- **Cross-compiling from Windows to Linux:** `cargo zigbuild --release --target x86_64-unknown-linux-gnu.2.35`
  (needs the `ziglang` and `cargo-zigbuild` packages); see `packaging/package_linux.py` for assembling the archive.
  Translation models are required (`package_linux.py` bundles local `models/`); cross builds also need a
  Linux `libstdc++.so` at `target/linux-syslibs/libstdc++.so` (or `MIHON_LINUX_LIBSTDCXX`).

More details: [README.en.md](README.en.md) · [KURULUM.en.md](KURULUM.en.md) · [PAYLASIM.md](PAYLASIM.md) ·
[RELEASE_NOTES.md](RELEASE_NOTES.md) · [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)

### License

Project code: **Apache License 2.0** ([LICENSE](LICENSE)). Third-party components:
Mihon/Tachiyomi (Apache-2.0), Suwayomi-Server/AndroidCompat (MPL-2.0), bundled Java runtimes
(BellSoft Liberica JRE 21 on Windows; Suwayomi-bundled JRE 25 on Linux, GPLv2 with Classpath Exception)
and Rust crates. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

---

## Türkçe

**mihon-rs**, Mihon'un yerel kütüphane, bölüm tanıma, okuyucu ve Android eklenti altyapısının Rust ve
egui ile yazılmış Windows ve Linux masaüstü portudur.

### İndirme ve çalıştırma

**Windows x64** (Windows 10/11):
1. [Releases](https://github.com/vvuqar2003-source/mihon-rs/releases) sayfasından `mihon-rs-windows-x64-0.3.1.zip` indir.
2. ZIP'i **tamamen** bir klasöre çıkar (`mihon-rs.exe`, `run.cmd`, `bridge/`, `models/`, exe yanındaki DLL'ler ve `library/` birlikte kalsın) ve
   `run.cmd` dosyasını çalıştır. SmartScreen uyarısında **Daha fazla bilgi → Yine de çalıştır** seç.

**Linux x64** (Ubuntu 22.04+/Debian 12+ or similar desktop):
1. [Releases](https://github.com/vvuqar2003-source/mihon-rs/releases) sayfasından `mihon-rs-linux-x64-0.3.1.tar.gz` indir.
2. Çıkar ve çalıştır (`models/` klasörü `mihon-rs` yanında kalsın):
   ```bash
   tar -xzf mihon-rs-linux-x64-0.3.1.tar.gz
   cd mihon-rs-linux-x64
   chmod +x run.sh mihon-rs bridge/jre/bin/java
   ./run.sh
   ```
   OpenGL ve X11/Wayland destekli masaüstü gerekir (Ubuntu 22.04+ / Debian 12+ veya daha yeni, glibc 2.35+
   ve libstdc++6; Debian/Ubuntu'da `libgl1 libegl1 libxkbcommon0 libxkbcommon-x11-0 libx11-6`;
   ayrıntılar [KURULUM.en.md](KURULUM.en.md) ve `KURULUM.md` içinde). `models/` klasörünü `mihon-rs`
   yanında tutun; çeviri Linux'ta CPU üzerinde dahil gelir.

Java ve Rust gerekmez. Cloudflare/Turnstile korumalı kaynaklar için Edge, Chrome, Chromium veya Brave
kurulu olmalıdır (gerektiğinde görünmez/ekran dışı açılır).

### İlk açılış

- Uygulama **boş kütüphane** ve **boş uzantı kataloğuyla** açılır; üçüncü taraf eklenti paketlenmez.
- Eklenti eklemek için: **Göz At → Extensions** (sağ üst simge) → depo adresini yazıp **Add repository**
  düğmesine bas. Örnek Keiyoushi adresi:
  `https://raw.githubusercontent.com/keiyoushi/extensions/repo/index.json`
- Yerel manga için **Kütüphane → +** (dosya) veya klasör düğmesini kullan, dosya/klasörleri pencereye
  sürükleyip bırak, yol ver (`mihon-rs.exe "D:\Manga\One Piece.cbz"` / `./mihon-rs "/path/manga"`) ya da
  manga klasörlerini/CBZ dosyalarını `library/` içine koy. Desteklenenler: resim klasörleri,
  **CBZ/ZIP, CBR/RAR, CB7/7Z, CBT/TAR, EPUB** ve tek resim dosyaları (JPG, PNG, WebP, GIF, BMP, TIFF,
  ICO, TGA, QOI, PNM). Eklenen dosya/klasörler hatırlanır ve kapakları otomatik çıkarılarak kütüphanede görünür.
- Kullanıcı verileri: Windows'ta `%LOCALAPPDATA%\mihon-rs`; Linux'ta `~/.local/share/mihon-rs`
  (veya `$XDG_DATA_HOME/mihon-rs`).

### Özellikler

- Klasörler, CBZ/ZIP, CBR/RAR, CB7/7Z, CBT/TAR, EPUB ve resim dosyaları; Mihon tarzı bölüm tanıma.
- Görünüm ayarları: koyu/açık tema, **vurgu renkleri** (mavi, mor, yeşil, turuncu, pembe, turkuaz),
  **OLED siyah** modu, **kapak köşe yuvarlaklığı** ve **arayüz ölçeği** (%90–130).
- **İsteğe bağlı Masaüstü düzeni:** **Ayarlar → Görünüm → Düzen** bölümünden Klasik (varsayılan) ve
  Masaüstü arasında geçiş (kenar çubuğu, uyumlu ızgaralar, okumaya devam et karuseli, gruplu geçmiş,
  ayrı uzantı görünümleri, okuyucu araçları).
- **Okuma dilleri**, doğrulamalı taşıma ile **özel indirme klasörü** ve **Seriyi unut** temizliği Ayarlar'da.
- Gömülü Suwayomi/AndroidCompat köprüsü ve JRE ile Android APK/JAR eklentileri (Windows ve Linux).
- Kaynaklarda arama, katalogdan kurulum/güncelleme/kaldırma, önbellekli eklenti ikonları ve kapak yedekleri.
- Ayarlardan kitaplık yedeği oluşturun ve eksik kayıtları geri yükleyin.
- LTR, RTL ve kesintisiz Webtoon okuyucu; yakınlaştırma, genişliğe sığdırma, klavye kısayolları, okuma ilerlemesi.
- **Sayfaya atlama:** Klasik okuyucu üst çubuğundaki sayfa sayacına veya Masaüstü sayfa rozetine tıklayınca
  kaydırıcı, sayfa numarası kutusu, İlk/Son ve Git düğmeleri olan sayfa seçici açılır. Sayfa ve Webtoon
  modlarında çalışır; Webtoon'da seçilen sayfa doğrudan açılır.
- **Uygulama içi çeviri (Windows ve Linux, yalnızca indirilmiş bölümler):** gömülü Rust çeviri çekirdeği
  (`comic-translate-core`) ve paketlenmiş ONNX tespit/OCR/inpainting modelleri; ayrı çeviri uygulaması
  gerekmez. Windows'ta DirectML GPU (gerekirse CPU), Linux'ta CPU ONNX Runtime ile etkin indirme
  klasöründeki CBZ bölümlerinde çalışır (Windows varsayılanı `%LOCALAPPDATA%\mihon-rs\downloads`, Linux
  varsayılanı `~/.local/share/mihon-rs/downloads`; **Ayarlar → İndirilenler** bölümünden değiştirilebilir).
  Sayfa ve Webtoon modunda sayfa çevirisi, hem Klasik hem Masaüstü düzeninde bölüm listesinden toplu bölüm
  çevirisi. Dairesel ilerleme göstergesi yüzdeyi, satır ve okuyucu üst çubuğu çevrilen/kalan sayfaları
  gösterir; bölüm listesinden veya okuyucudan iptal, onaylı silme vardır. Çevrilen sayfalar
  `<veri klasörü>/translations/v1/` altında JPEG olarak saklanır (indirme klasörüne göre ayrılır ve
  klasörle birlikte taşınır) ve bölüm/uygulama yeniden açıldığında otomatik yüklenir. İki paralel işçi ve
  sayfa modunda ön-okuma. Kaynak/hedef dil **Ayarlar → Çeviri** (Klasik) veya **Ayarlar → Diller → Çeviri**
  (Masaüstü) bölümündedir (Google Translate için internet gerekir; varsayılan Japonca → Türkçe).
- Güncelleme takibi ve rozetler, paralel bölüm indirme, parçalı HTTP Range ile kaldığı yerden devam.
- Performans: yalnızca görünen kapakların yüklenmesi ve akıllı kapak önbelleği, sayfa görüntülerinin
  arka planda hazırlanması (RGB/gri için doğrudan hızlı yol), bölüm listelerinin kopyalanmaması ve
  önbelleğe alınmış kütüphane sıralama anahtarları.
- Türkçe/İngilizce arayüz, kalıcı okuyucu/indirme/sıralama ayarları.

### Kaynaktan derleme

Rust (`rustup`), `bridge/` çalışma zamanı (JRE + `Suwayomi-Server` JAR'ı + derlenmiş köprü sınıfları;
Release arşivlerinde gelir, Git deposunda yer almaz) ve köprüyü derlemek için Java 17+ gerekir.
Çeviri özelliği için `package_release.ps1` ayrıca yerel `models/` klasörünü (tespit, inpainting, OCR ONNX
modelleri ve sözlükleri) ve Windows'ta exe yanına kopyalanan `translate-runtime/` DLL'lerini
(`DirectML.dll`, `dxcompiler.dll`, `dxil.dll`, `webgpu_dawn.dll`) ister; `packaging/package_linux.py` ise
aynı `models/` klasörünü Linux arşivine ekler (Linux'ta CPU ONNX Runtime kullanılır, Windows DLL'leri
gerekmez). Bunlar Git dışında tutulur.

- **Windows:** `cargo build --release`, `.\test.cmd`, `.\package_release.ps1 -Version 0.3.1` (ZIP + SHA-256).
- **Linux:** `bridge/build_bridge.sh` ve `bridge/build_suwayomi.sh` çalıştır, ardından `cargo build --release --locked`;
  paketleme adımları `packaging/linux-release.yml` içindedir (Windows sürümünden `models/` klasörünü de indirir;
  CI'da çalıştırmak için `.github/workflows/` altına taşı).
- **Windows'tan Linux'a çapraz derleme:** `cargo zigbuild --release --target x86_64-unknown-linux-gnu.2.35`
  (`ziglang` ve `cargo-zigbuild` gerekir); arşivi oluşturmak için `packaging/package_linux.py` betiğine bak.
  Çeviri modelleri için yerel `models/` klasörü gerekir; çapraz derlemede ayrıca `target/linux-syslibs/libstdc++.so`
  (veya `MIHON_LINUX_LIBSTDCXX`) bulunmalıdır.

Ayrıntılar: [README.en.md](README.en.md) · [KURULUM.en.md](KURULUM.en.md) · [PAYLASIM.md](PAYLASIM.md) ·
[RELEASE_NOTES.md](RELEASE_NOTES.md) · [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)

### Lisans

Proje kodu: **Apache License 2.0** ([LICENSE](LICENSE)). Üçüncü taraf bileşenler:
Mihon/Tachiyomi (Apache-2.0), Suwayomi-Server/AndroidCompat (MPL-2.0), paketlenmiş Java çalışma zamanları
(Windows'ta BellSoft Liberica JRE 21; Linux'ta Suwayomi ile gelen JRE 25, GPLv2 + Classpath Exception)
ve Rust crate'leri. Ayrıntılar: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
