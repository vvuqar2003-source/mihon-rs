# Mikeyomi v0.3.3 - Release Notes / Sürüm Notları

## English

### What's new in v0.3.3

- **Direct phone backup import (Mihon / Tachiyomi / Tachimanga `.tachibk`):** open
  **Settings → Backup → Restore / import phone backup**, pick a `.tachibk` file (via the file
  picker, path field or recent-backups list) and confirm. Mikeyomi reads the gzip-compressed
  protobuf backup and merges it into your existing profile without deleting your current library or
  settings:
  - Library manga entries (title, source, URL, author/artist, description, cover, chapter count).
  - Per-chapter reading state: fully read chapters become completed; partially read chapters keep
    their last page.
  - Reading history dates (also used for "Continue reading" ordering).
  - Tracking links: AniList (sync id 2) and MyAnimeList (sync id 1) status, chapters read,
    total chapters and scores are converted to Mikeyomi's tracking format. Other trackers are
    counted and reported as skipped.
  - Extension repositories (stores) are added when missing.
  - Imported entries whose Android extension source is not installed yet are kept with a temporary
    `tachi:<numeric source id>` reference and a source label. Install the matching Keiyoushi/Mihon
    extension from **Settings → Extensions**; as soon as its source list loads, the library entries
    are linked automatically (their chapters then load normally).
- **Mihon / Tachiyomi compatible backup export:** in **Settings → Backup → Backup format**, choose
  **Mihon / Tachiyomi (.tachibk)** and create a backup. Mikeyomi writes a gzip-compressed protobuf
  backup using Mihon's current `Backup` schema (online library manga, chapters, history, tracking
  records, numeric APK source IDs, extension stores) that Mihon, Tachiyomi forks and Tachimanga
  can import. Device-local library files are not portable and stay in the Mikeyomi JSON backup.
  Chapter URLs remembered from fetched chapter lists and imported phone backups are stored in
  `remote_chapters.tsv`, so exported chapters keep real URLs and reading state. Choose
  **Mikeyomi (.json)** to keep the full profile backup (settings + library + repositories +
  tracking) as before.
- **Backup UI improvements:** file picker for selecting `.json` / `.tachibk` files, format
  descriptions, clear confirmation dialogs for both JSON restore (replaces current data) and
  `.tachibk` import (merges into current library), and recent-backup lists that include phone
  backups.
- **Token pages and browser OAuth for AniList / MyAnimeList:** **Settings → Tracking** (and the
  Track dialog) now has:
  - **Open AniList / MyAnimeList token / API page** button that opens the official page directly:
    `https://anilist.co/settings/developer` or `https://myanimelist.net/apiconfig`.
  - **Copy redirect URL** button for `http://localhost:53682/callback`, plus Client ID and optional
    Client Secret fields for your own free API application.
  - **Connect with browser** button: opens AniList's implicit OAuth page (the local callback page
    forwards the URL-fragment token to the app) or MyAnimeList's OAuth2 + PKCE (plain) flow
    (authorization code exchanged automatically for access and refresh tokens), verifies the
    account and connects it. MyAnimeList refresh tokens are stored locally and used to renew
    sessions automatically before they expire. Manual token pasting still works as a fallback.
- **Fixed Windows HTTPS/TLS (`Unknown Scheme: cannot make HTTPS request because no TLS backend is
  configured`):** the Windows build now enables ureq's rustls backend alongside native-tls and
  explicitly configures the OS certificate store for tracking requests. AniList/MyAnimeList login,
  search, token exchange/refresh and sync now work over HTTPS on Windows; the same feature also
  restores HTTPS for embedded translation requests on Windows.
- **Verification:** `cargo test --locked` — 108 passed (including `.tachibk` roundtrip, OAuth PKCE
  URL/token parsing and local OAuth callback listener tests). A real Tachimanga `.tachibk` sample
  (13 library manga, 1,793 chapter progress entries, 6 sources) was imported end-to-end and
  exported back through the new `.tachibk` writer and reader. AniList and MyAnimeList HTTPS
  endpoints were checked against invalid tokens (they now return API auth errors instead of a
  missing TLS backend error).

### Previous v0.3.2 highlights included in this release

- **Backup & restore** for Mikeyomi JSON backups (settings, library, hidden records, progress,
  history, local paths, repositories, tracking links/tokens).
- **AniList and MyAnimeList tracking:** token connection, manga search/link, status/chapters/score
  editing, manual sync and automatic sync when a chapter is completed.
- **Distraction-free reader:** center tap or **H** hides/shows the reader top and bottom bars.
- **Open in WebView workaround** for failing APK sources, with cookie/User-Agent sync and
  per-source/all session clearing in **Settings → Cookies**.

### Previous v0.3.1 / v0.3.0 highlights included in this release

- In-app page translation on Windows (DirectML GPU/CPU) and Linux (CPU ONNX Runtime), with
  bundled ONNX models, translation cache, cancel/delete and batch chapter translation; Linux
  needs glibc 2.35+, libstdc++6 and embedded Noto Sans fallback.
- Optional Desktop layout, reading languages, custom download folder with verified moves,
  Forget series / history / download cleanup, extension catalog management, page picker and
  performance improvements.

### Installation

**Windows x64**
1. Download `mikeyomi-windows-x64-0.3.3.zip` and extract the whole archive (keep `mikeyomi.exe`,
   `run.cmd`, `bridge/`, `models/`, the DLLs next to the exe and `library/` together).
2. Run `run.cmd` (or `mikeyomi.exe`). If SmartScreen warns, choose **More info → Run anyway**.
3. Requirements: Windows 10/11 x64. Edge, Chrome, Chromium or Brave is needed for captcha solving
   and the Open in WebView workaround.

**Linux x64**
1. Download `mikeyomi-linux-x64-0.3.3.tar.gz` and extract it (keep `models/` next to `mikeyomi`).
2. Run `chmod +x run.sh mikeyomi bridge/jre/bin/java && ./run.sh`.
3. Requirements: desktop Linux x64 (Ubuntu 22.04+ / Debian 12+ or newer, glibc 2.35+) with
   OpenGL and X11/Wayland. Translation is included and runs on CPU.

### Notes

- Phone backups are merged, not wiped: keep your current library when importing. For a clean
  profile use a fresh data folder before importing.
- Backup files and `tachibk` exports can contain private library data, history and tracking
  tokens; keep them private.
- No third-party manga extensions, user data, personal accounts, tokens or OAuth client secrets
  are included in the source or release archives. Tracking uses your own API client ID or access
  token.
- See `README.md`, `KURULUM.en.md`, `KURULUM.md`, `THIRD_PARTY_NOTICES.md` for details and licenses.

## Türkçe

### v0.3.3'te yenilikler

- **Telefon yedeğini doğrudan içe aktarma (Mihon / Tachiyomi / Tachimanga `.tachibk`):**
  **Ayarlar → Yedekleme → Geri yükle / Telefon yedeğini içe aktar** bölümünü açın, bir `.tachibk`
  dosyası seçin (dosya seçici, yol alanı veya son yedekler listesiyle) ve onaylayın. Mikeyomi
  gzip'li protobuf yedeğini okur ve mevcut kitaplığınızı ya da ayarlarınızı silmeden profilinize
  birleştirir:
  - Kitaplık manga kayıtları (başlık, kaynak, adres, yazar/çizer, açıklama, kapak, bölüm sayısı).
  - Bölüm başına okuma durumu: tamamen okunan bölümler tamamlandı olur; kısmen okunan bölümler
    son sayfasını korur.
  - Okuma geçmişi tarihleri ("Okumaya devam et" sıralaması için de kullanılır).
  - Takip bağlantıları: AniList (eşitleme kimliği 2) ve MyAnimeList (eşitleme kimliği 1) durumu,
    okunan bölüm, toplam bölüm ve puanlar Mikeyomi takip biçimine dönüştürülür. Diğer takip
    servisleri sayılır ve atlandı olarak bildirilir.
  - Uzantı depoları eksikse eklenir.
  - Android uzantı kaynağı henüz kurulu olmayan yedek kayıtları, geçici `tachi:<sayısal kaynak
    kimliği>` başvurusu ve kaynak etiketiyle saklanır. **Ayarlar → Uzantılar** bölümünden eşleşen
    Keiyoushi/Mihon uzantısını kurun; kaynak listesi yüklenir yüklenmez kitaplık kayıtları otomatik
    eşleşir ve bölümler normal şekilde yüklenir.
- **Mihon / Tachiyomi uyumlu yedek oluşturma:** **Ayarlar → Yedekleme → Yedek biçimi** bölümünde
  **Mihon / Tachiyomi (.tachibk)** seçeneğini seçip yedek oluşturun. Mikeyomi, Mihon'un güncel
  `Backup` şemasıyla (çevrimiçi kitaplık mangaları, bölümler, geçmiş, takip kayıtları, sayısal APK
  kaynak kimlikleri, uzantı depoları) gzip'li protobuf yedeği yazar; Mihon, Tachiyomi türevleri ve
  Tachimanga bu dosyayı içe aktarabilir. Cihaza özel yerel kitaplık dosyaları taşınamaz ve Mikeyomi
  JSON yedeğinde kalır. Çekilen bölüm listelerinden ve içe aktarılan telefon yedeklerinden
  hatırlanan bölüm adresleri `remote_chapters.tsv` dosyasında saklanır; böylece dışa aktarılan
  bölümler gerçek adreslerini ve okuma durumunu korur. Tam profil yedeği (ayarlar + kitaplık +
  depolar + takip) için eskisi gibi **Mikeyomi (.json)** seçeneğini kullanın.
- **Yedekleme arayüzü iyileştirmeleri:** `.json` / `.tachibk` dosyalarını seçmek için dosya seçici,
  biçim açıklamaları, JSON geri yükleme (mevcut verileri değiştirir) ve `.tachibk` içe aktarma
  (mevcut kitaplığa ekler) için ayrı onay pencereleri ve telefon yedeklerini de gösteren son
  yedekler listesi.
- **AniList / MyAnimeList için token sayfaları ve tarayıcı OAuth girişi:** **Ayarlar → Takip**
  (ve Takip penceresi) artık şunları içerir:
  - **AniList / MyAnimeList token / API sayfasını aç** düğmesi doğrudan resmi sayfayı açar:
    `https://anilist.co/settings/developer` veya `https://myanimelist.net/apiconfig`.
  - **Bağlantı adresini kopyala** düğmesi (`http://localhost:53682/callback`) ve kendi ücretsiz API
    uygulamanız için Client ID ile isteğe bağlı Client Secret alanları.
  - **Tarayıcı ile bağlan** düğmesi: AniList implicit OAuth sayfasını açar (yerel geri dönüş
    sayfası URL fragment'indeki token'ı uygulamaya iletir) veya MyAnimeList OAuth2 + PKCE (plain)
    akışını çalıştırır (yetkilendirme kodu otomatik olarak erişim ve yenileme anahtarlarıyla
    değiştirilir), hesabı doğrular ve bağlar. MyAnimeList yenileme anahtarları yerel olarak
    saklanır ve süresi dolmadan oturumu otomatik yeniler. Elle token yapıştırma yedeği korunur.
- **Windows HTTPS/TLS hatası düzeltildi (`Unknown Scheme: cannot make HTTPS request because no TLS
  backend is configured`):** Windows derlemesi artık native-tls yanında ureq'nun rustls arka ucunu
  da etkinleştiriyor ve takip isteklerinde işletim sistemi sertifika deposunu açıkça kullanıyor.
  AniList/MyAnimeList giriş, arama, token değişimi/yenileme ve eşitleme Windows'ta HTTPS üzerinden
  çalışıyor; aynı özellik Windows'ta gömülü çeviri isteklerinin HTTPS bağlantısını da düzeltiyor.
- **Doğrulama:** `cargo test --locked` — 108 test geçti (`.tachibk` gidiş-dönüş, OAuth PKCE
  adres/token ayrıştırma ve yerel OAuth geri dönüş dinleyicisi testleri dahil). Gerçek bir
  Tachimanga `.tachibk` örneği (13 kitaplık mangası, 1.793 bölüm ilerlemesi, 6 kaynak) uçtan uca
  içe aktarıldı ve yeni `.tachibk` yazıcısı/okuyucusuyla geri dışa aktarıldı. AniList ve
  MyAnimeList HTTPS uç noktaları geçersiz token ile denendi; eksik TLS hatası yerine API kimlik
  doğrulama hatası döndürdüler.

### Bu sürüme dahil önceki v0.3.2 yenilikleri

- **Mikeyomi JSON yedekleme ve geri yükleme** (ayarlar, kitaplık, gizli kayıtlar, ilerleme,
  geçmiş, yerel yollar, depolar, takip bağlantıları/anahtarları).
- **AniList ve MyAnimeList takibi:** erişim anahtarıyla bağlanma, manga arama/bağlama,
  durum/bölüm/puan düzenleme, elle eşitleme ve bölüm tamamlanınca otomatik eşitleme.
- **Dikkat dağıtmayan okuyucu:** ortaya tıklama veya **H** tuşu okuyucunun üst ve alt çubuklarını
  gizler/gösterir.
- **Açılamayan APK kaynakları için WebView çözümü:** çerez/User-Agent eşitleme ve
  **Ayarlar → Çerezler** bölümünde kaynak başına/tüm oturumları temizleme.

### Bu sürüme dahil önceki v0.3.1 / v0.3.0 yenilikleri

- Windows'ta (DirectML GPU/CPU) ve Linux'ta (CPU ONNX Runtime) uygulama içi sayfa çevirisi;
  paketlenmiş ONNX modelleri, çeviri önbelleği, iptal/silme ve toplu bölüm çevirisi; Linux için
  glibc 2.35+, libstdc++6 ve gömülü Noto Sans yedek yazı tipi.
- İsteğe bağlı Masaüstü düzeni, okuma dilleri, doğrulamalı taşımayla özel indirme klasörü,
  Seriyi unut / geçmiş / indirme temizliği, uzantı kataloğu yönetimi, sayfa seçici ve performans
  iyileştirmeleri.

### Kurulum

**Windows x64**
1. `mikeyomi-windows-x64-0.3.3.zip` dosyasını indirip arşivin tamamını çıkarın (`mikeyomi.exe`,
   `run.cmd`, `bridge/`, `models/`, exe yanındaki DLL'ler ve `library/` birlikte kalsın).
2. `run.cmd` (veya `mikeyomi.exe`) dosyasını çalıştırın. SmartScreen uyarısında **Daha fazla bilgi →
   Yine de çalıştır** seçin.
3. Gereksinimler: Windows 10/11 x64. Captcha çözümü ve WebView'da açma çözümü için Edge, Chrome,
   Chromium veya Brave gerekir.

**Linux x64**
1. `mikeyomi-linux-x64-0.3.3.tar.gz` dosyasını indirip çıkarın (`models/` klasörü `mikeyomi`
   yanında kalsın).
2. `chmod +x run.sh mikeyomi bridge/jre/bin/java && ./run.sh` komutunu çalıştırın.
3. Gereksinimler: masaüstü Linux x64 (Ubuntu 22.04+ / Debian 12+ veya daha yeni, glibc 2.35+) ve
   OpenGL ile X11/Wayland. Çeviri dahildir ve CPU üzerinde çalışır.

### Notlar

- Telefon yedekleri birleştirilir, silinmez: içe aktarırken mevcut kitaplığınız korunur. Tamamen
  temiz bir profil için içe aktarmadan önce yeni bir veri klasörü kullanın.
- Yedek dosyaları ve `tachibk` çıktıları özel kitaplık verisi, geçmiş ve takip anahtarları
  içerebilir; gizli tutun.
- Sürüm arşivlerinde ve kaynak kodda üçüncü taraf manga uzantıları, kullanıcı verileri, kişisel
  hesaplar, token'lar veya OAuth client secret'ları bulunmaz. Takip için kendi API Client ID'niz
  veya erişim token'ınız kullanılır.
- Ayrıntılar ve lisanslar için `README.md`, `KURULUM.en.md`, `KURULUM.md`,
  `THIRD_PARTY_NOTICES.md` dosyalarına bakın.
