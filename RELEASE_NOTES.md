# Mikeyomi v0.3.2 - Release Notes / Sürüm Notları

## English

### What's new in v0.3.2

- **Backup & restore (Classic and Desktop):** open **Settings → Backup**, choose a backup folder
  (default `Documents\Mikeyomi Yedekleri`) and press **Create backup**. Mikeyomi writes a portable
  timestamped `mikeyomi-backup-*.json` file containing your settings, library and online-library
  entries, hidden-library records, reading progress, history metadata, local source paths,
  extension repositories and tracking links/tokens. Downloads, installed extensions and translation
  caches are intentionally excluded so backups stay small and portable. Restore any listed backup
  (or a typed file path) after a confirmation prompt; settings, library, history and tracking are
  reloaded immediately. Unknown file names in a backup are ignored.
- **AniList and MyAnimeList tracking:** connect an account with an API access token in
  **Settings → Tracking** (Classic) or **Settings → Tracking** tab (Desktop). Open any manga's
  detail page, press **Track**, search the selected service and link the matching entry. The Track
  dialog lets you edit status (Reading, Completed, Paused, Dropped, Planning), chapters read and a
  0–10 score, trigger **Sync now**, or untrack. Completing a chapter advances linked progress
  automatically (never backwards) and syncs it in the background; reaching a known chapter total
  marks a Reading entry as Completed. Tokens and links are stored locally in `tracking.json`.
  Note: MyAnimeList API access tokens must be renewed periodically by MyAnimeList; if sync stops,
  reconnect with a fresh token.
- **Distraction-free reader:** click/tap the center of the page (paged and Webtoon modes) or press
  **H** to hide the reader's top and bottom bars; repeat to show them again. Bars reset to visible
  whenever the reader is opened or closed.
- **Open in WebView workaround for APK sources:** APK sources that fail to open now show a globe
  button in the source header and an **Open in WebView** button next to **Retry**. The source opens
  in a standalone Chromium/Edge/Chrome window; after signing in or clearing a challenge, close the
  window and Mikeyomi syncs the session cookies and User-Agent and reloads the source. WebView
  sessions survive the worker's idle timeout. **Settings → Cookies** clears one source's session
  and browser profile or all sessions. The Java bridge was rebuilt with the new WebView classes.
- **Tests:** `cargo test --locked` — 102 passed. The Java `WebViewRestartTest` passed (live reload,
  restart, cookie path filtering, matching User-Agent, HTTP 401/403 retries and clearing).

### Previous v0.3.1 highlights included in this release

- **In-app page translation on Windows and Linux** for downloaded chapters (embedded
  `comic-translate-core`, bundled ONNX models, DirectML GPU/CPU on Windows, CPU ONNX Runtime on
  Linux, saved translation cache, cancel/delete, batch chapter translation, circular progress).
- **Linux translation requirements:** glibc 2.35+ and libstdc++6; bundled `models/` folder next to
  `mikeyomi`; embedded Noto Sans fallback font.
- **About screen:** thank-you note for Nyxalium's PR contributions and current-version labels.

### Previous v0.3.0 highlights included in this release

- Optional **Desktop layout** (sidebar navigation, responsive grids, resume carousel, grouped
  history, dedicated reader tools and settings pages) while keeping the default Classic layout.
- **Reading languages**, **custom download folder** with verified moves, and **Forget series** /
  history / download cleanup including saved translation caches.
- Extension catalog install/update/remove, cached icons and cover fallbacks, page picker in the
  reader, and performance work.

### Installation

**Windows x64**
1. Download `mikeyomi-windows-x64-0.3.2.zip` and extract the whole archive (keep `mikeyomi.exe`,
   `run.cmd`, `bridge/`, `models/`, the DLLs next to the exe and `library/` together).
2. Run `run.cmd` (or `mikeyomi.exe`). If SmartScreen warns, choose **More info → Run anyway**.
3. Requirements: Windows 10/11 x64. Edge, Chrome, Chromium or Brave is needed for captcha solving
   and the Open in WebView workaround.

**Linux x64**
1. Download `mikeyomi-linux-x64-0.3.2.tar.gz` and extract it (keep `models/` next to `mikeyomi`).
2. Run `chmod +x run.sh mikeyomi bridge/jre/bin/java && ./run.sh`.
3. Requirements: desktop Linux x64 (Ubuntu 22.04+ / Debian 12+ or newer, glibc 2.35+) with
   OpenGL and X11/Wayland. Translation is included and runs on CPU.

### Notes

- Backup files contain settings, history and tracking tokens; keep them private. WebView session
  files and browser profiles under the data folder also contain private session data.
- Verify the Windows ZIP and Linux archive with the attached `-SHA256SUMS.txt` files.
- No third-party manga extensions or user data are included.
- See `README.md`, `KURULUM.en.md`, `KURULUM.md`, `THIRD_PARTY_NOTICES.md` for details and licenses.

## Türkçe

### v0.3.2'de yenilikler

- **Yedekleme ve geri yükleme (Klasik ve Masaüstü):** **Ayarlar → Yedekleme** bölümünü açın, bir
  yedek klasörü seçin (varsayılan `Belgeler\Mikeyomi Yedekleri`) ve **Yedek oluştur** düğmesine basın.
  Mikeyomi; ayarlarınızı, kitaplık ve çevrimiçi kitaplık kayıtlarınızı, gizli kitaplık kayıtlarını,
  okuma ilerlemesini, geçmiş üst verilerini, yerel kaynak yollarını, uzantı depolarını ve takip
  bağlantıları/erişim anahtarlarını içeren taşınabilir zaman damgalı bir `mikeyomi-backup-*.json`
  dosyası yazar. İndirilen dosyalar, kurulu uzantılar ve çeviri önbelleği yedeklerin küçük ve
  taşınabilir kalması için bilinçli olarak hariç tutulur. Listedeki bir yedeği (veya yazdığınız dosya
  yolunu) onay verdikten sonra geri yükleyin; ayarlar, kitaplık, geçmiş ve takip hemen yeniden
  yüklenir. Yedekteki bilinmeyen dosya adları dikkate alınmaz.
- **AniList ve MyAnimeList takibi:** **Ayarlar → Takip** (Klasik) veya **Ayarlar → Takip** sekmesi
  (Masaüstü) bölümünden API erişim anahtarıyla hesap bağlayın. Bir manganın detay sayfasını açıp
  **Takip et** düğmesine basın, seçili serviste arayın ve eşleşen kaydı bağlayın. Takip penceresinde
  durum (Okunuyor, Tamamlandı, Duraklatıldı, Bırakıldı, Planlandı), okunan bölüm ve 0–10 puan
  düzenlenebilir, **Şimdi eşitle** çalıştırılabilir veya takip kaldırılabilir. Bir bölüm
  tamamlandığında bağlı ilerleme otomatik olarak ilerler (asla geri gitmez) ve arka planda eşitlenir;
  bilinen toplam bölüm sayısına ulaşan Okunuyor kaydı Tamamlandı olur. Erişim anahtarları ve
  bağlantılar yerel `tracking.json` dosyasında saklanır. Not: MyAnimeList API erişim anahtarları
  MyAnimeList tarafından düzenli olarak yenilenmelidir; eşitleme durursa yeni anahtarla yeniden bağlanın.
- **Dikkat dağıtmayan okuyucu:** sayfanın ortasına tıklayın/dokunun (sayfa ve Webtoon modları) veya
  **H** tuşuna basın; okuyucunun üst ve alt çubukları gizlenir, tekrarında geri gelir. Okuyucu her
  açılıp kapatıldığında çubuklar görünür duruma döner.
- **APK kaynakları için WebView'da açma çözümü:** açılamayan APK kaynaklarında kaynak başlığında bir
  dünya simgesi ve **Tekrar dene** yanında **WebView'da aç** düğmesi görünür. Kaynak ayrı bir
  Chromium/Edge/Chrome penceresinde açılır; giriş yapıp doğrulamayı tamamladıktan sonra pencereyi
  kapatın, Mikeyomi oturum çerezlerini ve User-Agent'ı eşitleyip kaynağı yeniler. WebView oturumları
  işçi sürecinin boşta kalma zaman aşımından sonra da korunur. **Ayarlar → Çerezler** tek bir kaynağın
  oturumunu ve tarayıcı profilini ya da tüm oturumları temizler. Java köprüsü yeni WebView sınıflarıyla
  yeniden derlendi.
- **Testler:** `cargo test --locked` — 102 test geçti. Java `WebViewRestartTest` geçti (canlı yeniden
  yükleme, yeniden başlatma, çerez yolu filtreleme, eşleşen User-Agent, HTTP 401/403 yeniden denemeleri
  ve temizleme).

### Bu sürüme dahil önceki v0.3.1 yenilikleri

- **Windows ve Linux'ta uygulama içi sayfa çevirisi** (indirilmiş bölümler; gömülü
  `comic-translate-core`, paketlenmiş ONNX modelleri, Windows'ta DirectML GPU/CPU, Linux'ta CPU ONNX
  Runtime, kayıtlı çeviri önbelleği, iptal/silme, bölüm listesinden toplu çeviri, dairesel ilerleme).
- **Linux çeviri gereksinimleri:** glibc 2.35+ ve libstdc++6; `mikeyomi` yanında paketlenmiş `models/`
  klasörü; gömülü Noto Sans yedek yazı tipi.
- **Hakkında ekranı:** Nyxalium'un PR katkıları için teşekkür notu ve güncel sürüm etiketleri.

### Bu sürüme dahil önceki v0.3.0 yenilikleri

- İsteğe bağlı **Masaüstü düzeni** (kenar çubuğu gezinmesi, uyumlu ızgaralar, okumaya devam et
  karuseli, gruplu geçmiş, kendine ait okuyucu araçları ve ayar sayfaları); varsayılan Klasik düzen
  korunur.
- **Okuma dilleri**, doğrulamalı taşımayla **özel indirme klasörü** ve kayıtlı çeviri önbelleklerini
  de temizleyen **Seriyi unut** / geçmiş / indirme temizliği.
- Uzantı kataloğunda kurulum/güncelleme/kaldırma, önbellekli ikonlar ve kapak yedekleri, okuyucuda
  sayfa seçici ve performans iyileştirmeleri.

### Kurulum

**Windows x64**
1. `mikeyomi-windows-x64-0.3.2.zip` dosyasını indirip arşivin tamamını çıkarın (`mikeyomi.exe`,
   `run.cmd`, `bridge/`, `models/`, exe yanındaki DLL'ler ve `library/` birlikte kalsın).
2. `run.cmd` (veya `mikeyomi.exe`) dosyasını çalıştırın. SmartScreen uyarısında **Daha fazla bilgi →
   Yine de çalıştır** seçin.
3. Gereksinimler: Windows 10/11 x64. Captcha çözümü ve WebView'da açma çözümü için Edge, Chrome,
   Chromium veya Brave gerekir.

**Linux x64**
1. `mikeyomi-linux-x64-0.3.2.tar.gz` dosyasını indirip çıkarın (`models/` klasörü `mikeyomi`
   yanında kalsın).
2. `chmod +x run.sh mikeyomi bridge/jre/bin/java && ./run.sh` komutunu çalıştırın.
3. Gereksinimler: masaüstü Linux x64 (Ubuntu 22.04+ / Debian 12+ veya daha yeni, glibc 2.35+) ve
   OpenGL ile X11/Wayland. Çeviri dahildir ve CPU üzerinde çalışır.

### Notlar

- Yedek dosyaları ayarları, geçmişi ve takip erişim anahtarlarını içerir; gizli tutun. Veri klasöründeki
  WebView oturum dosyaları ve tarayıcı profilleri de özel oturum verisi içerir.
- Windows ZIP ve Linux arşivini ekli `-SHA256SUMS.txt` dosyalarıyla doğrulayın.
- Üçüncü taraf manga uzantıları veya kullanıcı verileri paketlenmez.
- Ayrıntılar ve lisanslar için `README.md`, `KURULUM.en.md`, `KURULUM.md`,
  `THIRD_PARTY_NOTICES.md` dosyalarına bakın.
