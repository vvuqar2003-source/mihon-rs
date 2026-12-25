# Mikeyomi

## English

**Mikeyomi** is a native Windows and Linux desktop manga library, chapter recognizer, reader and
Android extension app, built with Rust and egui.

### Download & run

**Windows x64** (Windows 10/11):
1. Download `mikeyomi-windows-x64-0.3.3.zip` from [Releases](https://github.com/vvuqar2003-source/mikeyomi/releases).
2. Extract the **whole** ZIP (`mikeyomi.exe`, `run.cmd`, `bridge/`, `models/`, the DLLs next to the exe and `library/` together) and run `run.cmd`.
   If SmartScreen warns, choose **More info → Run anyway** (unsigned build).

**Linux x64** (Ubuntu 22.04+/Debian 12+ or similar desktop):
1. Download `mikeyomi-linux-x64-0.3.3.tar.gz` from [Releases](https://github.com/vvuqar2003-source/mikeyomi/releases).
2. Extract and run (keep the bundled `models/` folder next to `mikeyomi`):
   ```bash
   tar -xzf mikeyomi-linux-x64-0.3.3.tar.gz
   cd mikeyomi-linux-x64
   chmod +x run.sh mikeyomi bridge/jre/bin/java
   ./run.sh
   ```
   Needs a desktop with OpenGL and X11/Wayland (`libgl1 libegl1 libxkbcommon0 libxkbcommon-x11-0 libx11-6`
   on Debian/Ubuntu, glibc 2.35+ and libstdc++6; details in [KURULUM.en.md](KURULUM.en.md)). Keep the
   bundled `models/` folder next to `mikeyomi`; translation is included on Linux and runs on CPU.

Java and Rust are not required on either platform. For Cloudflare/Turnstile-protected sources,
Edge, Chrome, Chromium or Brave must be installed (launched hidden/off-screen only when needed).

### First start

- The app opens with an **empty library** and **empty extension catalog**; no third-party extensions are bundled.
- To add extensions: **Browse → Extensions** (top-right icon) → paste a repository URL and click
  **Add repository**. Example Keiyoushi URL:
  `https://raw.githubusercontent.com/keiyoushi/extensions/repo/index.json`
- Local manga: open **Library → +** (file) or the folder button, drag and drop files/folders onto the
  window, pass paths (`mikeyomi.exe "D:\Manga\One Piece.cbz"` / `./mikeyomi "/path/manga"`), or put
  manga folders/CBZ files in `library/`. Supported: folders of images, **CBZ/ZIP, CBR/RAR, CB7/7Z,
  CBT/TAR, EPUB** and single image files (JPG, PNG, WebP, GIF, BMP, TIFF, ICO, TGA, QOI, PNM).
  Added files/folders are remembered and appear in the Library with automatically extracted covers.
- User data: `%LOCALAPPDATA%\mikeyomi` on Windows; `~/.local/share/mikeyomi` (or `$XDG_DATA_HOME/mikeyomi`) on Linux.

### Features

- Local folders, CBZ/ZIP, CBR/RAR, CB7/7Z, CBT/TAR, EPUB and image files with Mikeyomi-style chapter recognition.
- Appearance settings: dark/light theme, **accent colors** (blue, purple, green, orange, pink, teal),
  **OLED black** mode, **cover corner rounding** and **interface scale** (90–130%).
- **Optional Desktop layout:** switch between Classic (default) and Desktop in **Settings → Appearance → Layout**
  (sidebar navigation, responsive grids, resume carousel, grouped history, separate extension views, reader tools).
- **Reading languages**, **custom download folder** with verified moves, and **Forget series** cleanup in Settings.
- Android APK/JAR extensions via embedded Suwayomi/AndroidCompat bridge and bundled JRE (Windows and Linux).
- Browse/search across sources, catalog install/update/remove, cached extension icons and cover fallbacks.
- LTR, RTL and continuous Webtoon reader; zoom, fit width, keyboard shortcuts, reading progress.
- **Page jump:** clicking the page counter in the Classic reader top bar or the Desktop page chip opens a page
  picker (slider, page number field, First/Last/Go). Works in paged and Webtoon modes; Webtoon loads missing
  pages up to the chosen page and scrolls to it.
- **Distraction-free reader:** center tap or **H** hides and restores the reader's top and bottom bars in
  paged and Webtoon modes; bars reset when the reader is reopened.
- **Backup & restore / phone import-export:** **Settings → Backup** creates a portable Mikeyomi
  `.json` backup or a **Mihon / Tachiyomi compatible `.tachibk`** backup and restores either with
  confirmation. Import a `.tachibk` backup from Mihon, Tachiyomi or Tachimanga directly into your
  library (manga, chapter progress, history, tracking links and repositories are merged; existing
  library entries and settings are kept). Mikeyomi JSON includes settings, library entries, reading
  progress/history, local sources, repositories and tracking links; downloads, extensions and
  translation caches are excluded from backups.
- **AniList & MyAnimeList tracking:** connect in **Settings → Tracking** or from the **Track**
  dialog on a manga detail page. **Open AniList/MyAnimeList token page** buttons jump straight to
  the official developer/API pages; paste a token manually or use the built-in browser login
  (AniList implicit OAuth / MyAnimeList OAuth2 + PKCE with redirect
  `http://localhost:53682/callback`, using your own free API client ID; the redirect URL has a copy
  button). MyAnimeList refresh tokens renew expired sessions automatically. Search and link manga,
  edit status/chapters/score, sync on demand and automatically sync progress when a chapter is
  completed. Tokens stay in the local data folder.
- **Open in WebView:** APK sources that fail to open can be opened in a standalone Chromium/Edge/Chrome
  window from the source header or the Retry area. After signing in or completing a challenge, closing the
  window syncs cookies and User-Agent and reloads the source; **Settings → Cookies** clears one source or all
  WebView sessions/profiles.
- **In-app translation (Windows and Linux, downloaded chapters only):** embedded Rust translation core
  (`comic-translate-core`) with bundled ONNX detection/OCR/inpainting models; no separate translation
  app. Works on Windows (DirectML GPU with CPU fallback) and Linux (CPU ONNX Runtime), for CBZ chapters in
  the active downloads folder (Windows default `%LOCALAPPDATA%\mikeyomi\downloads`, Linux default
  `~/.local/share/mikeyomi/downloads`; customizable in **Settings → Downloads**). Page translation in paged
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

- **Windows:** `cargo build --release`, `.\test.cmd`, `.\package_release.ps1 -Version 0.3.3` (ZIP + SHA-256).
- **Linux:** run `bridge/build_bridge.sh` and `bridge/build_suwayomi.sh`, then `cargo build --release --locked`;
  the packaging steps are in `packaging/linux-release.yml` (which also fetches `models/` from the Windows
  release; move it to `.github/workflows/` to run it in CI).
- **Cross-compiling from Windows to Linux:** `cargo zigbuild --release --target x86_64-unknown-linux-gnu.2.35`
  (needs the `ziglang` and `cargo-zigbuild` packages); see `packaging/package_linux.py` for assembling the archive.
  Translation models are required (`package_linux.py` bundles local `models/`); cross builds also need a
  Linux `libstdc++.so` at `target/linux-syslibs/libstdc++.so` (or `MIKEYOMI_LINUX_LIBSTDCXX`).

More details: [README.en.md](README.en.md) · [KURULUM.en.md](KURULUM.en.md) · [PAYLASIM.md](PAYLASIM.md) ·
[RELEASE_NOTES.md](RELEASE_NOTES.md) · [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)

### License

Project code: **Apache License 2.0** ([LICENSE](LICENSE)). Third-party components and upstream
attribution: see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

---

## Türkçe

**Mikeyomi**, yerel manga kütüphanesi, bölüm tanıma, okuyucu, indirme ve Android eklenti desteğini
Rust ve egui ile tek masaüstü uygulamasında birleştiren Windows ve Linux uygulamasıdır.

### İndirme ve çalıştırma

**Windows x64** (Windows 10/11):
1. [Releases](https://github.com/vvuqar2003-source/mikeyomi/releases) sayfasından `mikeyomi-windows-x64-0.3.3.zip` indir.
2. ZIP'i **tamamen** bir klasöre çıkar (`mikeyomi.exe`, `run.cmd`, `bridge/`, `models/`, exe yanındaki DLL'ler ve `library/` birlikte kalsın) ve
   `run.cmd` dosyasını çalıştır. SmartScreen uyarısında **Daha fazla bilgi → Yine de çalıştır** seç.

**Linux x64** (Ubuntu 22.04+/Debian 12+ or similar desktop):
1. [Releases](https://github.com/vvuqar2003-source/mikeyomi/releases) sayfasından `mikeyomi-linux-x64-0.3.3.tar.gz` indir.
2. Çıkar ve çalıştır (`models/` klasörü `mikeyomi` yanında kalsın):
   ```bash
   tar -xzf mikeyomi-linux-x64-0.3.3.tar.gz
   cd mikeyomi-linux-x64
   chmod +x run.sh mikeyomi bridge/jre/bin/java
   ./run.sh
   ```
   OpenGL ve X11/Wayland destekli masaüstü gerekir (Ubuntu 22.04+ / Debian 12+ veya daha yeni, glibc 2.35+
   ve libstdc++6; Debian/Ubuntu'da `libgl1 libegl1 libxkbcommon0 libxkbcommon-x11-0 libx11-6`;
   ayrıntılar [KURULUM.en.md](KURULUM.en.md) ve `KURULUM.md` içinde). `models/` klasörünü `mikeyomi`
   yanında tutun; çeviri Linux'ta CPU üzerinde dahil gelir.

Java ve Rust gerekmez. Cloudflare/Turnstile korumalı kaynaklar için Edge, Chrome, Chromium veya Brave
kurulu olmalıdır (gerektiğinde görünmez/ekran dışı açılır).

### İlk açılış

- Uygulama **boş kütüphane** ve **boş uzantı kataloğuyla** açılır; üçüncü taraf eklenti paketlenmez.
- Eklenti eklemek için: **Göz At → Extensions** (sağ üst simge) → depo adresini yazıp **Add repository**
  düğmesine bas. Örnek Keiyoushi adresi:
  `https://raw.githubusercontent.com/keiyoushi/extensions/repo/index.json`
- Yerel manga için **Kütüphane → +** (dosya) veya klasör düğmesini kullan, dosya/klasörleri pencereye
  sürükleyip bırak, yol ver (`mikeyomi.exe "D:\Manga\One Piece.cbz"` / `./mikeyomi "/path/manga"`) ya da
  manga klasörlerini/CBZ dosyalarını `library/` içine koy. Desteklenenler: resim klasörleri,
  **CBZ/ZIP, CBR/RAR, CB7/7Z, CBT/TAR, EPUB** ve tek resim dosyaları (JPG, PNG, WebP, GIF, BMP, TIFF,
  ICO, TGA, QOI, PNM). Eklenen dosya/klasörler hatırlanır ve kapakları otomatik çıkarılarak kütüphanede görünür.
- Kullanıcı verileri: Windows'ta `%LOCALAPPDATA%\mikeyomi`; Linux'ta `~/.local/share/mikeyomi`
  (veya `$XDG_DATA_HOME/mikeyomi`).

### Özellikler

- Klasörler, CBZ/ZIP, CBR/RAR, CB7/7Z, CBT/TAR, EPUB ve resim dosyaları; akıllı bölüm tanıma.
- Görünüm ayarları: koyu/açık tema, **vurgu renkleri** (mavi, mor, yeşil, turuncu, pembe, turkuaz),
  **OLED siyah** modu, **kapak köşe yuvarlaklığı** ve **arayüz ölçeği** (%90–130).
- **İsteğe bağlı Masaüstü düzeni:** **Ayarlar → Görünüm → Düzen** bölümünden Klasik (varsayılan) ve
  Masaüstü arasında geçiş (kenar çubuğu, uyumlu ızgaralar, okumaya devam et karuseli, gruplu geçmiş,
  ayrı uzantı görünümleri, okuyucu araçları).
- **Okuma dilleri**, doğrulamalı taşıma ile **özel indirme klasörü** ve **Seriyi unut** temizliği Ayarlar'da.
- Gömülü Suwayomi/AndroidCompat köprüsü ve JRE ile Android APK/JAR eklentileri (Windows ve Linux).
- Kaynaklarda arama, katalogdan kurulum/güncelleme/kaldırma, önbellekli eklenti ikonları ve kapak yedekleri.
- LTR, RTL ve kesintisiz Webtoon okuyucu; yakınlaştırma, genişliğe sığdırma, klavye kısayolları, okuma ilerlemesi.
- **Sayfaya atlama:** Klasik okuyucu üst çubuğundaki sayfa sayacına veya Masaüstü sayfa rozetine tıklayınca
  kaydırıcı, sayfa numarası kutusu, İlk/Son ve Git düğmeleri olan sayfa seçici açılır. Sayfa ve Webtoon
  modlarında çalışır; Webtoon'da hedefe kadarki eksik sayfalar yüklenip görünüm hedef sayfaya kaydırılır.
- **Dikkat dağıtmayan okuyucu:** ortaya dokunmak veya **H** tuşu okuyucunun üst ve alt çubuklarını gizler;
  sayfa ve Webtoon modlarında çalışır. Okuyucu yeniden açıldığında çubuklar geri gelir.
- **Yedekleme, geri yükleme ve telefon yedeği:** **Ayarlar → Yedekleme** taşınabilir bir Mikeyomi
  `.json` yedeği veya **Mihon / Tachiyomi uyumlu `.tachibk`** yedeği oluşturur; ikisi de onay isteyerek
  geri yüklenir. Mihon, Tachiyomi veya Tachimanga'dan alınan `.tachibk` yedeğini doğrudan
  kitaplığınıza aktarın (manga, bölüm ilerlemesi, geçmiş, takip bağlantıları ve depolar birleştirilir;
  mevcut kitaplık ve ayarlar korunur). Mikeyomi JSON yedeği ayarlar, kitaplık, okuma ilerlemesi/geçmişi,
  yerel kaynaklar, depolar ve takip bağlantılarını içerir; indirilen dosyalar, uzantılar ve çeviri
  önbelleği yedeklere dahil edilmez.
- **AniList ve MyAnimeList takibi:** **Ayarlar → Takip** bölümünde veya manga detayındaki **Takip**
  penceresinde bağlanın. **AniList/MyAnimeList token sayfasını aç** düğmeleri resmi geliştirici/API
  sayfasına götürür; token'ı elle yapıştırın veya uygulama içi tarayıcı girişini kullanın (AniList
  implicit OAuth / MyAnimeList OAuth2 + PKCE, yönlendirme `http://localhost:53682/callback`,
  kendi ücretsiz API Client ID'nizle; yönlendirme adresini kopyalama düğmesi vardır). MyAnimeList
  yenileme anahtarları süresi dolan oturumları otomatik yeniler. Manga arayıp bağlayın,
  durum/bölüm/puan düzenleyin, istendiğinde eşitleyin; bir bölüm tamamlandığında ilerleme otomatik
  eşitlenir. Erişim anahtarları yerel veri klasöründe kalır.
- **WebView ile aç:** açılamayan APK kaynakları, kaynak başlığındaki dünya simgesi veya Tekrar dene alanındaki
  düğmeyle ayrı bir Chromium/Edge/Chrome penceresinde açılabilir. Giriş yapıp doğrulamayı tamamladıktan sonra
  pencereyi kapatın; çerezler ve User-Agent eşitlenip kaynak yenilenir. **Ayarlar → Çerezler** tek kaynağın
  veya tüm WebView oturumlarının çerezlerini/profillerini temizler.
- **Uygulama içi çeviri (Windows ve Linux, yalnızca indirilmiş bölümler):** gömülü Rust çeviri çekirdeği
  (`comic-translate-core`) ve paketlenmiş ONNX tespit/OCR/inpainting modelleri; ayrı çeviri uygulaması
  gerekmez. Windows'ta DirectML GPU (gerekirse CPU), Linux'ta CPU ONNX Runtime ile etkin indirme
  klasöründeki CBZ bölümlerinde çalışır (Windows varsayılanı `%LOCALAPPDATA%\mikeyomi\downloads`, Linux
  varsayılanı `~/.local/share/mikeyomi/downloads`; **Ayarlar → İndirilenler** bölümünden değiştirilebilir).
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

- **Windows:** `cargo build --release`, `.\test.cmd`, `.\package_release.ps1 -Version 0.3.3` (ZIP + SHA-256).
- **Linux:** `bridge/build_bridge.sh` ve `bridge/build_suwayomi.sh` çalıştır, ardından `cargo build --release --locked`;
  paketleme adımları `packaging/linux-release.yml` içindedir (Windows sürümünden `models/` klasörünü de indirir;
  CI'da çalıştırmak için `.github/workflows/` altına taşı).
- **Windows'tan Linux'a çapraz derleme:** `cargo zigbuild --release --target x86_64-unknown-linux-gnu.2.35`
  (`ziglang` ve `cargo-zigbuild` gerekir); arşivi oluşturmak için `packaging/package_linux.py` betiğine bak.
  Çeviri modelleri için yerel `models/` klasörü gerekir; çapraz derlemede ayrıca `target/linux-syslibs/libstdc++.so`
  (veya `MIKEYOMI_LINUX_LIBSTDCXX`) bulunmalıdır.

Ayrıntılar: [README.en.md](README.en.md) · [KURULUM.en.md](KURULUM.en.md) · [PAYLASIM.md](PAYLASIM.md) ·
[RELEASE_NOTES.md](RELEASE_NOTES.md) · [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)

### Lisans

Proje kodu: **Apache License 2.0** ([LICENSE](LICENSE)). Üçüncü taraf bileşenler ve kaynak atıfları:
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
