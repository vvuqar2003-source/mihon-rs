# DEVAM.md — mikeyomi devir teslim notu

Tarih: 19 Aralık 2026 · Durum: çalışan prototip (yerel kütüphane + online kaynaklar + Keiyoushi APK/JAR eklentileri; kalıcı JVM worker; captcha; öneriler, CBZ indirmeler, LTR/RTL/Webtoon okuma + ölçekleme, dil menüsü, Göz At genel arama, toplu indirme/iptal/silme)

Bu dosya projeyi başka bir bilgisayarda sürdürecek kişi (veya ajan) için yazıldı: ne yapıldı, nasıl çalışıyor,
yeni makinede nasıl kurulur, neler test edildi, neler eksik.

---

## 0. En son durum (19 Ara 2026, sabaha karşı)

### 0.1 Etkileşimli Cloudflare Turnstile captcha artık uçtan uca çalışıyor
Gölge Bahçesi 1.6.4 `Bölüm 1` sayfa listesi (170 sayfa) **mikeyomi penceresi içinde** çözülüyor; ek pencere/uygulama açılmıyor.

- **Neden CEF yetmedi:** Gömülü kcef WebView'i penceresiz/offscreen bir Chromium; UA'sı Chrome dese de client-hint markaları yalnız `Chromium`
  (Google Chrome yok) ve ortam headless gibi skorlanıyor. Turnstile etkileşimli kutucuk gösteriyor, tıklama hep `600010` ("Challenge not solved")
  veriyor. Aynı makinede/aynı ağda gerçek bir Chromium tarayıcı (Brave/Edge/Chrome) aynı sitekey'i otomatik geçiyor.
- **Çözüm (`RealBrowserCaptcha.java` + `CaptchaOverlay.java`):** `keiyoushi.c.a` "show" dediğinde Java worker makinede kurulu bir Chromium tabanlı
  tarayıcıyı (sırayla Edge → Chrome → Brave → Chromium; `MIKEYOMI_CAPTCHA_BROWSER` ile ezilebilir) **görünmez yardımcı** olarak başlatır:
  - Geçici profil (`%TEMP%\mikeyomi-captcha-browser-*`), sabit bir boş `--remote-debugging-port=<port>` (önemli: `port=0`/DevToolsActivePort
    modu Turnstile'ı bozuyordu), offscreen `--window-position=-2400,-2400`, `--disable-backgrounding-occluded-windows`,
    `--disable-renderer-backgrounding`, `--disable-features=CalculateNativeWinOcclusion`.
  - JNA `User32` ile pencere `WS_EX_TOOLWINDOW` yapılır (görev çubuğu/Alt-Tab'da görünmez), ekran dışında tutulur.
  - Başlangıç URL'si gerçek bölüm sayfası değil, aynı origin'de hafif `…/robots.txt`'tir: gerçek sayfa tam yüklenince site scriptleri
    Turnstile'ın görünmez challenge'ını bozuyor; robots.txt origin'i korur, site JS'ini çalıştırmaz.
  - CDP ile sayfaya TachiyomiX'in kendi captcha HTML'i enjekte edilir (köprü için `turnstileBridge` shim'i eklenir); `Runtime.evaluate`
    durumu izler, `Page.captureScreenshot` (gerektiğinde, yalnız etkileşim istenirse) JPEG kareleri Rust'a yollar, `Input.dispatchMouseEvent`
    tıklamaları iletir.
  - Token (veya hata kodu) alınınca tarayıcı süreç ağacı öldürülür + profil silinir; sonuç CEF sayfasındaki `window.turnstileBridge.postMessage('token:…')`
    çağrısıyla TachiyomiX'in mevcut akışına verilir → `/api/chapters/challenge` (POST, 200) → `/manifest` (200) → sayfa URL'leri.
  - Kullanıcı İptal/Esc derse `cancel` komutu `cancelHook`'u tetikler, tarayıcı temizlenir; Java kapanış hook'u da artık süreç+profili temizler.
- **İlgili dosyalar:** `src/captcha.rs` (Rust overlay; artık Mikeyomi M3 görünümünde, otomatik çözüm sırasında "Doğrulama hazırlanıyor..." gösterir),
  `bridge/suwayomi-src/mikeyomibridge/RealBrowserCaptcha.java`, `CaptchaOverlay.java`, `ExtensionClassLoader.java`,
  `bridge/suwayomi-overlay-src/keiyoushi/c/a.java`, `bridge/suwayomi-patch/JarPatch.java`.
- **Sınıf yükleme notu:** TachiyomiX'in overlay denetleyicisinin gerçek adı `keiyoushi.c.a`'dır (CFR bunu `a_0` diye göstermişti).
  `ExtensionClassLoader` jar'dan `a_0`yı tanımlamadan (ASM ile bytecode API'sine bakarak) `keiyoushi.c.a` isteğini ayrı bir
  `URLClassLoader` ile `bridge/suwayomi-overlay-classes` altındaki kopyaya yönlendirir; kopya sistem classpath'inde tutulmaz
  (Windows'ta büyük/küçük harf duyarsız dosya sistemi yüzünden `a.class` jar'daki `A.class` ile çakışıp "wrong name" veriyordu).
- **CEF yaması:** `KcefWebViewProvider.stopLoading()` jar'da `browser` null iken NPE atıp TachiyomiX'in `finally` bloğundaki asıl hatayı
  maskeliyordu; `build_suwayomi.cmd` bunu `JarPatch` (ASM) ile `suwayomi-classes` altına no-op shadow olarak yazar.
- **Doğrulama:** Köprü build ✅; `test.cmd` **34/34** ✅; `/chapters/challenge` 200 → `/manifest` 200 → 47 KB sayfa JSON ✅.
  GUI (release `mikeyomi.exe`) ile Göz At → Gölge Bahçesi → "solo" → Yalnız Yükseliş: Ragnarok → Bölüm 1 → captcha overlay pencerede göründü,
  otomatik çözüldü, 1/170 sayfa yüklendi ✅. Çıkış sonrası `java`, `cef_server`, `jcef_helper`, test `brave` süreci ve geçici profil **0**.
  Not: Başarılı challenge sonrası Suwayomi'nin `%LOCALAPPDATA%\Tachidesk\settings\cookie_store.xml` içindeki `golgebahcesi.com` çerezleri
  bir süre manifest'i doğrudan 200 döndürebilir (testte bu çerezler silinerek challenge yeniden tetiklendi).

### 0.2 GUI, Mikeyomi (Tachiyomi) Material 3 tasarımına taşındı
- **Tema/renkler:** Mikeyomi'un varsayılan `TachiyomiColorScheme` koyu **ve** açık şemaları (`src/ui_theme.rs`); Ayarlar → "Koyu tema"
  anahtarı canlı değiştirir. Yazı tipi Segoe UI (Windows), elle çizilmiş Material ikonları, M3 buton/çip/switch/arama alanı/badge'ler.
- **Gezinme:** Alt M3 navigasyon çubuğu — Kütüphane, Güncellemeler, Geçmiş, Göz At, Daha Fazla (seçili öğede pill gösterge; detay/okuyucu/alt sayfalarda gizlenir).
- **Kütüphane:** Top app bar (arama/sıralama/yenile), arama alanı, uyarlanabilir kapak ızgarası (2:3 kapak, yuvarlatılmış köşe, bölüm sayısı badge'i,
  başlık 2 satır); `cover.jpg/png/webp` varsa gerçek kapak, yoksa başlığa göre renkli degrade + baş harf + kitap ikonu placeholder.
  Sıralama: Alfabetik → Bölüm sayısı → Son okunan.
- **Manga detayı:** Geri oku + başlık; kapak, yazar/kaynak/etiketler (Yerel, bölüm sayısı vb.), açıklama/klasör yolu; "Okumaya başla/devam et"
  (filled) ve ilerleme varsa "Baştan başla" (tonal); Bölümler listesi (okundu/ilerleme ikonları, sayfa sayısı/ilerleme, hover, tıklayınca okuyucu).
  Online mangalarda kapak URL'si arka planda indirilir, bölümler yüklenirken durum gösterilir.
- **Okuyucu:** Tam ekran koyu zemin; üst çubuk (geri, bölüm + manga adı, sayfa sayacı, kapat), alt çubuk (Önceki bölüm / Ekran-Genişlik (F) /
  Sonraki bölüm), sayfa ortalanmış; kenar tıklamaları ve tuşlar (←/→, PgUp/PgDn/Space, P/N, Home/End, F, Esc çıkış) korunur.
- **Güncellemeler:** Mikeyomi tarzı boş durum ("Güncelleme yok") + kitaplığı yenile; çevrimiçi takip henüz yok.
- **Geçmiş:** `progress.tsv` kayıtlarından son okunanlar (kapak, manga, bölüm, sayfa x/y, "az önce / dk önce / dün"), tıklayınca detay.
- **Göz At:** Kaynak listesi (APK/Script rozetleri, dil dairesi, NSFW etiketi, hover, yenile) → kaynak ekranı (geri, arama alanı + "Ara",
  Enter ile arama, kapak ızgarası sonuçları, yükleniyor/hata/boş durumlar) → online manga detayı.
- **Daha Fazla:** Mikeyomi logo kartı + Uzantılar, Kaynaklar, Ayarlar, Hakkında. **Uzantılar** artık iki panelli: solda depolar (kaldır/ekle/Keiyoushi)
  ve script uzantıları (kur/kaldır/yenile), sağda canlı arama + NSFW switch'i + katalog (Yükle/Güncelle/Kaldır). **Ayarlar:** koyu/açık tema,
  NSFW kaynakları, kitaplık klasörü + yeniden tarama. **Hakkında:** sürüm, açıklama, lisans/atıf listesi.
- **Pencere:** Varsayılan 1000×600 mantıksal nokta, (20,10) konumu, min 760×480; 125% DPI ekranlarda da tam sığar.
- **Eski `Library > Local/Online` ve sol panel kaldırıldı**; yerel kitaplık Kütüphane'de, online arama Göz At'ta, eklenti yönetimi Daha Fazla > Uzantılar'dadır.
- **Testler:** `cargo build`/`build.cmd` ✅ (release `mikeyomi.exe` 12.228.608 bayt, 05:42), `test.cmd` **34/34** ✅. GUI ekranları gerçek fare
  tıklamaları + `PrintWindow` ekran görüntüleriyle tek tek doğrulandı (Kütüphane, detay, okuyucu, Geçmiş, Güncellemeler, Göz At, kaynak arama,
  online detay, Daha Fazla, Uzantılar, Ayarlar koyu/açık, Hakkında). Release exe ile Göz At → Gölge → "solo" → Ragnarok → Bölüm 1 → captcha → 1/170 sayfa uçtan uca doğrulandı.

### 0.3 Bilinen sınırlar / sonraki adımlar
- Captcha çözümü makinede kurulu Chromium tabanlı bir tarayıcıya (Edge/Chrome/Brave; bu makinede Brave) ihtiyaç duyar; `MIKEYOMI_CAPTCHA_BROWSER`
  ile yol verilebilir. Tarayıcı yoksa TachiyomiX'e `unsupported` hatası iletilir.
- Turnstile bu ortamda görünmez challenge'ı otomatik geçiyor; yine de etkileşim isterse overlay kareleri gösterir ve CDP fare tıklaması iletir.
- Güncellemeler sekmesi yalnızca boş durum gösterir (online mangalar kitaplığa kalıcı eklenmiyor); yedekleme, takip, EPUB, rar/7z yok. Çevrimdışı indirme yöneticisi 0.4'te eklendi.
- Tema seçimi oturumlar arasında kalıcı değil (varsayılan koyu); NSFW anahtarı, dil filtresi seçimleri ve okuma modu da oturumluk.
- Arayüz metinleri Türkçe'dir; eski README'deki İngilizce/`Library > Online` tarifleri tarihseldir, güncel akış yukarıdaki gibidir.

### 0.4 Önerilenler, indirmeler, okuma modları ve dil filtreleri (19 Ara 2026)

- **Önerilenler / Son Güncellemeler (Göz At):**
  - `bridge/suwayomi-src/mikeyomibridge/SuwayomiMain.java`: `CatalogueSource.getPopularManga(page, cont)` ve `getLatestUpdates(page, cont)`
    `runSuspend` + `withLoader` ile çağrılıp `mangasPageJson` ile JSON'a çevrilir; CLI `popular`/`latest` ve `--server` RPC komutları eklendi.
  - `src/apk_bridge.rs`: `popular(jar, index, page)` / `latest(jar, index, page)` (ortak `parse_manga_list`).
  - `src/gui.rs`: bir kaynağa girilince **Önerilenler** (sayfa 1) otomatik yüklenir; **Önerilenler** / **Son Güncellemeler** çipleri, arama yapılınca
    **Arama: …** çipi; üst çubuktaki yenile düğmesi aktif sekmeyi tazeler. Sayfa sonunda **Daha fazla** düğmesi sayfa 2, 3… diye ekler
    (URL'e göre tekilleştirme; kaynak aynı sayfayı döndürürse veya script kaynağıysa "Listenin sonu"). Yükleniyor / boş / hata + **Tekrar dene**
    durumları. Script kaynakları (Rhai) öneri için sayfa 1'de boş sorgu araması kullanır (tek sayfa; `Daha fazla` gösterilmez).
- **Dil seçimi:**
  - **Göz At:** kaynak listesinin üstünde yatay kaydırılabilir dil çipleri (`Tümü 67`, `TR 4`, `EN 3`, `ALL 1`, …; TR/EN/ALL önce, sonra alfabetik).
    Seçilen dil `browse_lang` ile listeyi ve "Kaynaklar • TR • 4" özetini filtreler. MangaDex'in 62 dil kaynağının tamamı listelenir
    (`MangaDex (TR) [APK]` gibi dil etiketli adlarla); kaynak listesi TR → EN → ALL → diğer diller sırasına dizilir. Uzun dil kodları
    (`PT-BR`, `ES-419`, `ZH-HANS`) rozet ve çiplerde tam görünür (rozet yazı tipi küçülür).
  - **Uzantılar:** sağ panelde arama alanının altında "Dil" çipleri (`Tümü N`, `TR N`, `EN N`, `ALL N`, …) yüklenen katalogdan sayılır
    (NSFW kapalıyken NSFW uzantılar sayılmaz), `ext_lang` katalog filtresine ve özet satırına yansır; seçili dil katalogdan kaybolursa sıfırlanır.
    Çipler yatay kaydırılabilir; katalog özetiyle liste arasına boşluk eklendi.
- **İndirmeler (`src/downloads.rs` + `src/gui.rs`):**
  - Yeni modül `src/downloads.rs` (`lib.rs`'e eklendi): `downloads_root()` = `%LOCALAPPDATA%\mikeyomi\downloads`; Windows'ta dosya adında yasak
    karakterler (`<>:"/\|?*%`, kontrol karakterleri) `encode_name` ile `%XX` kodlanır, `decode_name` geri çevirir; `chapter_path` =
    `downloads\<manga>\<bölüm>.cbz`; `write_cbz` sayfaları sıralı `001.jpg/png/webp/gif` olarak `.cbz.part` → atomik rename ile yazar;
    `scan` açılışta indirilenleri bulur; `remove_download` dosyayı ve boşalan manga klasörünü siler; 2 birim testi (`test.cmd` 36/36).
  - Manga detayı: her online bölüm satırının sağında indirme simgesi — `İndir` (tıklayınca kuyruğa), `sırada` (saat ikonu), `x/y` sayfa sayacı,
    yeşil onay (indirildi), kırmızı X (başarısız; tıklayınca yeniden dener). Üst çubukta **tüm bölümleri indir** simgesi (indirilmiş/kuyruktakiler atlanır).
  - Sıralı kuyruk arka plan iş parçacığında çalışır; sayfa URL'leri biliniyorsa (bölüm daha önce açıldıysa) yeniden istenmez; ilerleme
    `DownloadProgress` / `DownloadDone` mesajlarıyla arayüze akar.
  - **Daha Fazla → İndirilenler** ekranı: aktif indirme kartı (manga • bölüm, `x / y sayfa`, ilerleme çubuğu, "Sayfa listesi alınıyor..."),
    "Sırada N bölüm var", indirilen bölüm satırları (manga, bölüm • boyut; tıklayınca çevrimdışı okuyucu açılır; çöp kutusu dosyayı siler),
    **Başarısız indirmeler** bölümü (kırmızı X ikonu, `bölüm • hata metni`, çöp kutusu hatayı temizler). Başarısızlar bellekte tutulur
    (yeniden başlatınca kaybolur); indirilen dosyalar kalıcıdır.
  - Online detaydan indirilmiş bir bölüm açılınca `open_chapter` CBZ'yi `local::list_pages`/`read_page` ile doğrudan yerel sayfalara çevirir;
    ağa çıkılmaz. Yeniden başlatma sonrası detayda indirilen bölümler yeşil onayla görünür.
- **Okuma modları (okuyucu):** `ReadingMode::{Ltr, Rtl, Webtoon}`; alt çubukta **Sol → Sağ**, **Sağ → Sol**, **Webtoon** çipleri.
  - RTL: sol/sağ tıklama bölgeleri ve ←/→, PgUp/PgDn, Boşluk yönleri ters; `F` sığdırma çalışır.
  - Webtoon: dikey `ScrollArea` içinde görseller tam genişlikte alt alta; sayfa başına `webtoon_textures` önbelleği, `webtoon_pending` ile
    sıralı tembel yükleme (viewport + 900 px ilerideki sayfa istenir), hata olursa dokununca tekrar dener; üst çubukta "N sayfa", ilerleme
    yüklenen sayfayla güncellenir; `F` devre dışı; `P`/`N` ve Önceki/Sonraki bölüm çalışır (yeni bölümde önbellek sıfırlanır).
  - Mod değişince önbellek temizlenir ve mevcut sayfa yeniden yüklenir (Webtoon'a geçerken 1. sayfadan başlar).
- **Çeviri / rötuş:** kullanıcıya görünen başlıca İngilizce hata/uyarı metinleri Türkçeleştirildi ("Bu bölümde okunabilir sayfa yok.",
  "Depo eklenemedi/Kurulum başarısız/…", "Arama için bir manga adı yazın.", "Görsel çözülemedi" vb.).
- **Doğrulama:**
  - `bridge\build_suwayomi.cmd` ✅; `cargo build` ✅; `test.cmd` **36/36** ✅ (2 yeni `downloads` testi); `build.cmd` ✅ →
    `mikeyomi.exe` **12.644.864 bayt** (19.12.2026 11:49:28).
  - Debug + release exe ile gerçek tıklamalarla (PrintWindow ekran görüntüleri):
    - Göz At: dil çipleri (Tümü 67 / TR 4 …) → TR filtresi 4 kaynak; Gölge Bahçesi açılınca **Önerilenler** otomatik geldi (kapaklar dahil);
      **Son Güncellemeler** farklı liste; **Daha fazla** tıklanınca "Yükleniyor..." → sayfa 2 sonuçları eklendi; "solo" araması → sonuç → online detay
      → geri dönünce arama sonuçları korundu; MangaDex (TR) Önerilenler ("Sousou no Frieren: Betsutan") ve Son Güncellemeler (Türkçe başlıklar);
      Rhai MangaDex script kaynağı Önerilenler (boş sorgu araması) çalıştı.
    - İndirmeler: Yalnız Yükseliş: Ragnarok Bölüm 76 (136 sayfa, 20.0 MB) ve Bölüm 75 (99 sayfa, 14.7 MB) indirildi (yeşil onay);
      Mutlak Geri Dönüş Bölüm 131 (21.3 MB) indirildi; Bölüm 130 kuyruğa alınınca saat ikonu, aktif indirme kartı "İndiriliyor • 2 / 124 sayfa"
      ve ilerleme çubuğu gözlendi; Holdingin En Küçük Oğlu Bölüm 239 (sayfa döndürmeyen bölüm) → kırmızı X ve İndirilenler'de
      "Başarısız indirmeler • 1 / Bölüm 239 • Bu bölümde sayfa bulunamadı" satırı, çöp kutusuyla temizlendi. Uygulama yeniden başlatılınca
      indirilenler tarandı (4 kayıt), çöp kutusuyla Bölüm 130 silinince dosyası da kaldırıldı. İndirilenler ekranından ve online detaydan
      (yeşil onaylı Bölüm 76) çevrimdışı CBZ okuma 2/136 ile açıldı.
    - Okuyucu: RTL çipi + sol bölge tıklaması → 2/99; Webtoon çipi → dikey kesintisiz sayfa, tekerlekle kaydırınca sonraki sayfalar tembel yüklendi,
      ilerleme güncellendi (3/99); Webtoon'da Ekran (F) pasif.
    - Uzantılar: Dil çipleri (Tümü 1734 / TR 98 / EN 482 / ALL 192 / AR 62 …), TR seçilince "TR • 98 uzantı • 5 yüklü" ve Türkçe uzantılar.
    - Release exe ile Göz At → TR → Gölge Bahçesi → Önerilenler otomatik yükleme ayrıca doğrulandı.
  - Test sonrası uygulama kapatıldı; `mikeyomi`, `java`, `cef_server`, `jcef_helper` süreçleri **0**, captcha profil klasörü yok. Test indirmeleri
    `%LOCALAPPDATA%\mikeyomi\downloads` altında bırakıldı (Yalnız Yükseliş Bölüm 75/76, Mutlak Geri Dönüş Bölüm 131; arayüzden silinebilir).
  - Otomasyon notu: OpenCode penceresi öne gelince test penceresini örtüyor/küçültüyordu; `%TEMP%\mikeyomi-gui\click2.ps1` pencereyi önce
    `ShowWindow(SW_RESTORE)` + `HWND_TOPMOST` yapıp tıklıyor. Aynı piksele ~1 sn içinde ikinci tıklama çift tık sayılabildiğinden ardışık
    geri tıklamalarında koordinat hafif değiştirilmeli.


### 0.5 Dil menüsü, Göz At genel arama, webtoon ölçeği, toplu indirme/iptal/silme (19 Ara 2026, öğle)

- **Dil seçici menü (`language_select`):** Göz At ve Uzantılar'daki yatay çip satırı kaldırıldı; yerine açılır menü geldi. Buton dil rozeti +
  Türkçe dil adı + kayıt sayısı + aşağı ok gösterir; tıklanınca `Order::Foreground` popup açılır ve `ScrollArea` içinde Tümü / Türkçe / İngilizce /
  Çoklu Dil (öncelikli) + diğer diller Türkçe adlarına göre alfabetik listelenir (60+ dil kaydırılabilir). Popup her açılışta en başa döner
  (`lang_menu_gen` veri sayacı; ScrollArea id'si buna bağlı), dışarı tıklama/Esc kapatır, seçim anında uygulanır. `language_display_name` ~70 kod
  için Türkçe ad verir (İngilizce, Almanca, Japonca, Çince (Basitleştirilmiş), Portekizce (Brezilya), İspanyolca (Latin Amerika)…); bilinmeyen kod
  büyük harf koduyla gösterilir. Kaynak listesi alt yazıları artık "Türkçe • v1.6.7 • APK eklentisi" gibi dil adını gösterir.
- **Göz At genel arama:** Üstte "Tüm kaynaklarda manga ara..." alanı + Ara düğmesi (Enter de çalışır: `(lost_focus || has_focus) && Enter`).
  Seçili dilin tüm kaynaklarında eşzamanlı arama yapar; "Tümü" seçiliyken her script kaynağı + her APK eklentisinden tek kaynak (all > tr > en >
  ilk) taranır (`global_search_source_indices`; MangaDex'in 62 dil kaynağı aynı sorguyu 62 kez çalıştırmaz). Arama, Suwayomi `Search.kt`
  `sourceSearch` ile aynı yolu kullanır: eklentinin `getSearchManga(1, terim, filtreler)` çağrısı mevcut `runSuspend` + `withLoader` köprüsü
  (`search` RPC) üzerinden; script kaynaklarında `search(query)`.
  - Sonuç ekranı: "Kaynaklara dön" + `"sorgu" için sonuçlar` + özet (`Dil • taranan/kaynak • sonuç` + hata sayısı); her kaynak için başlık
    (`Gölge Bahçesi • 6 sonuç`) ve kapak ızgarası; taranırken kaynak adları "aranıyor..." olarak listelenir; hata veren kaynak kırmızı satırda
    hatasıyla görünür; hiç sonuç yoksa boş durum. Sonuca tıklayınca detay açılır; `open_from_global` `online_source`'i temizlediği için geri
    dönünce genel sonuçlara (korunan kaydırma konumuyla) dönülür. Sonuç ekranındayken dil değiştirilirse sorgu otomatik yeniden çalışır.
    Yeni arama/eski sonuçlar `global_gen` ile ayıklanır.
  - Test: TR seçili "solo" → 6 kaynak (MangaDex (TR), Gölge Bahçesi, Webtoon Hatti, TrManga, Hayalistic, Kairatoon) → 49 sonuç, 1 hata;
    Almanca → MangaDex (DE) 20 sonuç; Tümü → 8 kaynak → 61 sonuç, 1 hata (~25 sn); sonuç → detay → geri → genel sonuçlar doğrulandı.
- **Webtoon manuel ölçekleme:** `webtoon_zoom` varsayılan %80, sınır %30–%100, adım %5. Webtoon modunda alt çubukta `Ekran (F)` yerine
  `-  %80  +` düğmeleri görünür; sayfalar `tam_genişlik * zoom` genişliğinde ortalanır, yükseklik ona göre hesaplanır, tembel yükleme sırası
  korunur. `+`/`-` tuşları ve Ctrl+tekerlek (`zoom_delta`) da ölçekler. `webtoon_session` her bölüm/mode girişinde artırılır ve ScrollArea
  id'sine katılır; böylece yeni bölüm/moda geçişte kaydırma başa döner (eskiden konum kalıyordu). %80/%70/%85 ekran görüntüleriyle doğrulandı.
- **Toplu indirme diyaloğu:** Detay üst çubuğundaki indirme simgesi artık doğrudan başlatmaz; ortalanmış modal (`batch_dialog`) açar:
  "İndirilebilecek N bölüm var. Kaç bölüm indirilsin?" + `İlk 5 bölüm (min(5,N))`, `İlk 10 bölüm (min(10,N))`, `Tüm bölümler (N)` ve `İptal`.
  `downloadable_chapter_indices` listedeki sıraya göre (en yeni üstte) indirilmemiş/kuyrukta olmayan bölümleri seçer; `enqueue_batch_downloads`
  limit kadarını sıraya ekler (eski `enqueue_all_downloads` kaldırıldı). N=0 ise seçenekler pasiftir. Dışarı tıklama/Esc/İptal kapatır.
- **İndirme iptali:** İndirilenler ekranındaki aktif kartta `İptal` düğmesi; `cancel_downloads` `AtomicBool` bayrağını kaldırır ve kuyruğu
  temizler. `run_download_job` artık `DownloadOutcome::{Done, Canceled}` döndürür; sayfa listesi sonrası, her sayfa öncesi ve CBZ yazımı öncesi
  bayrağı kontrol eder; iptalde hata kaydı oluşmaz, CBZ yazılmaz (geç kalan dosya olursa `DownloadDone` canceled dalı siler). Kuyruk satırındaki
  `İptal et` de kuyruğu temizler. Test: 5 bölümlük toplu indirmede aktif iş tamamlandı, sonraki iş iptal edildi; kalan bölümler için dosya
  oluşmadı, hata yazılmadı, kuyruk boşaldı.
- **İndirilenleri silme:** Satır çöp kutusu onay diyaloğu açar ("İndirilen bölümü sil" / `Vazgeç` / kırmızı `Sil`); üst çubuktaki çöp kutusu
  "Tüm indirilenleri sil" onayı verir (kayıt sayısı + tüm CBZ'ler diskten kaldırılır, hata kayıtları temizlenir). Başarısız satırların çöp
  kutusu yalnız hata kaydını temizler. Test: Ragnarok Bölüm 74 silme onayıyla diskten silindi (liste 5→4); "Tümünü sil" diyaloğunda Vazgeç
  dosyalara dokunmadı.
- **Arka plan test altyapısı (kullanıcının ekranını rahatsız etmeden):** `MIKEYOMI_TEST_OFFSCREEN` ortam değişkeni pencereyi `(-3000,-3000)`
  konumunda, aktif olmadan ve görev çubuğunda görünmeden açar (normal çalıştırmada etkisizdir).
  `%TEMP%\mikeyomi-gui\bgclick.ps1`, `bgtype.ps1`, `bgkey.ps1`, `bgwheel.ps1`: UI thread'i yalnızca birkaç mikrosaniye askıya alıp `PostMessage`
  ile move+down+up / WM_KEYDOWN+WM_CHAR+WM_KEYUP / wheel mesajlarını kuyruğa koyar; gerçek imleç hareket etmez, ön plan penceresi değişmez.
  (Gerçek imleç pencerede olmadığından winit'in `WM_MOUSELEAVE`'i araya girmesin diye askıya alma şart; aynı koordinata ardışık tıklamada
  küçük rastgele jitter kullanılır.) Ekran görüntüleri `capture_window2.ps1` (PrintWindow) ile alındı; `SetCursorPos`/`mouse_event`/
  `SetForegroundWindow` kullanılmadı.
- **Doğrulama:** `test.cmd` **38/38** ✅ (yeni: `gui::tests::language_display_names_and_codes`,
  `gui::tests::global_search_selection_by_language_and_all`); `build.cmd` ✅ → `mikeyomi.exe` **12.758.016 bayt** (19.12.2026 12:36:54).
  Görünmez/offscreen release exe ile doğrulananlar: dil menüsü açma, kaydırma, Almanca seçme (liste 1 kaynağa filtreledi), TR seçili
  "solo" aramasını Enter ile başlatma, Tümü genel arama, sonuç → detay → geri, toplu indirme diyaloğu ve `İptal`, 5'li toplu indirme (önceki
  turda), aktif kart `İptal`, silme onayı / dosya silme / Vazgeç, Webtoon %80→%70→%85. Yanlışlıkla başlayan Gölgelerdeki Hükümdar toplu
  indirmesi uygulama kapatılıp geçici CBZ'ler silinerek temizlendi; `%LOCALAPPDATA%\mikeyomi\downloads` altında yalnızca önceki 4 dosya
  kaldı (Görünüşçülük Bölüm 1, Mutlak Geri Dönüş Bölüm 131, Yalnız Yükseliş Bölüm 75/76). Çıkış sonrası `mikeyomi`/`java`/`cef_server`/
  `jcef_helper` süreçleri 0, captcha profili yok.
- **Not:** MangaDex örnek Rhai script'inin `pages()` çağrısı "Solo-Dun" bölümünde boş liste döndürdü; indirme "Bu bölümde sayfa bulunamadı"
  hatasıyla başarısız listesine düştü (manga detayında da bölüm yoktu); örnek scriptin güncel MangaDex API'sine uyarlanması ayrı iş.


### 0.6 Logo değişimi + bellek optimizasyonları (19 Ara 2026, öğleden sonra)

- **Logo:** `assets/logo.png` (512×512), `assets/icon.png` (256×256), `assets/logo.ico` (16/24/32/48/64/128/256). Tasarım: mavi degrade yuvarlatılmış
  kare, beyaz kalın "M" (açık kitap hissi), altında turuncu yer imi. Pencere ikonu `gui::run()` içinde `ViewportBuilder::with_icon` +
  `include_bytes!("../assets/icon.png")`; exe dosya ikonu `assets/app.rc` + `build.rs` (Windows SDK `rc.exe` bulunup `/fo OUT_DIR/app_icon.res`
  üretilir, `cargo:rustc-link-arg-bins` ile bağlanır; GNU için `windres` yolu var). Debug exe'de `ExtractAssociatedIcon` 32×32 ikon doğruladı.
  Daha Fazla kartı ve Hakkında ekranı `MenuBook` dairesi yerine `app_logo()` (tembel çözülen `TextureHandle`) kullanır; Daha Fazla başlığı
  "mikeyomi" oldu, Hakkında metin ve lisanslardan CEF/KCEF satırı çıkarıldı. Offscreen ekran görüntüsünde başlık çubuğu ikonu ve kart logosu doğrulandı.
- **CEF tamamen kaldırıldı (captcha):**
  - Yeni `bridge/suwayomi-src/mikeyomibridge/LightWebViewProvider.java`: `WebViewProvider` için `java.lang.reflect.Proxy`; `init` / `getSettings`
    (`KcefWebSettings`) / `addJavascriptInterface` / `removeJavascriptInterface` / `loadDataWithBaseURL` / `loadData` / `loadUrl` /
    `setWebViewClient` / `setWebChromeClient` / `evaluateJavaScript` (callback'e null) destekler, kalan metodlara güvenli varsayılan döner.
    `loadDataWithBaseURL`: HTML'i `urlHttpMapping`'e yazar; içinde `turnstile` + `sitekey` varsa `CaptchaOverlay.setProvider(this)` ve
    (`enabled()` ise) `CaptchaOverlay.show()`, değilse `deliverBridgeMessage("error:200500")` çağırır.
  - `SuwayomiMain.ensureRuntime`: `AndroidCompatInitializer.init()` sonrası `WebView.setProviderFactory(view -> LightWebViewProvider.create(view))`
    ile Suwayomi'nin Kcef fabrikası ezilir. `pagesOf` içindeki `ensureCef()` çağrısı kaldırıldı → `CEFManager.init()` hiç çalışmaz, `jcef_helper` /
    `cef_server` oluşmaz.
  - `CaptchaOverlay`: overlay soketine **tembel bağlanır** (`ensureConnected()` yalnız `sendFrame` çağrıldığında veya iptal komutu gerektiğinde;
    `runOverlay` doğrudan `readParams()` + `RealBrowserCaptcha` başlatır; `solver.run(() -> running.get())`). `injectBridgeMessage`: sağlayıcı
    `LightWebViewProvider` ise `deliverBridgeMessage(message)` ile kayıtlı `turnstileBridge` nesnesinin `postMessage(String)` metodu yansımayla
    çağrılır (eski CEF `cefEvaluate` yolu yalnız geriye dönük yedek). `lightwebview` select `urlHttpMapping` alanı `readParams` tarafından
    yansımayla okunur. Otomatik çözülen captcha'da hiç kare akmadığı için Rust overlay'i hiç görünmez; etkileşim gerekirse kareler gelince
    socket bağlanır, aynı akış/İptal çalışır.
  - `keiyoushi.c.a` kurucusu `CaptchaOverlay.setCancelHook` kaydını hemen yapar (JS 'show' olayı artık tetiklenmediğinden iptal kancası kaybolmasın).
  - Doğrulama: `LightCaptchaProbe` (temp harness) Cloudflare test sitekey `1x00000000000000000000AA` ile sahte Origin `https://example.com`:
    `LightWebViewProvider.loadDataWithBaseURL` → `CaptchaOverlay.show()` → gizli Brave → token 3,7 sn'de `FakeBridge.postMessage("token:XXXX.DUMMY.TOKEN.XXXX")`
    ile iletildi; `jcef_helper` sayısı değişmedi (3 adet kullanıcının eski açık örneğine ait), geçici tarayıcı profili kalmadı. Yeni sürümde
    MangaDex/Gölge normal sayfa çağrıları captcha tetiklemeden çalıştı.
- **JVM bellek optimizasyonları:**
  - `apk_bridge::Worker::spawn` JVM argümanları: `-Xms4m -Xmx48m -Xmn12m -Xss384k -XX:+UseSerialGC -XX:MaxMetaspaceSize=64m
    -XX:CompressedClassSpaceSize=20m -XX:ReservedCodeCacheSize=16m -XX:TieredStopAtLevel=1 -XX:MaxHeapFreeRatio=35 -XX:MinHeapFreeRatio=5
    -XX:-UsePerfData`. `jvmtest.ps1` ölçümü: varsayılan JVM boşta 51 MB WS / 348 MB private → liste+arama sonrası 100-106 MB WS / 370-375 MB private;
    yalın argümanlarla boşta 45 MB WS / 36 MB private → liste 67-68 MB WS / 53-66 MB commit → arama 78-82 MB WS / 65-76 MB commit. `-Xmx32m`
    denemesi yalnız 1-2 MB daha düşürdü, OOM riski için `-Xmx48m` seçildi.
  - `SuwayomiMain` `--server` protokolüne `gc` komutu eklendi (`System.gc()` + 20 ms); `apk_bridge::trim_worker_heap()` liste/arama/popüler/son
    güncellemeler/bölümler/sayfalar yanıtlarından sonra çağrılır (sayfa görseli indirmede çağrılmaz).
  - **Kaynak listesi önbelleği:** `%LOCALAPPDATA%\mikeyomi\source_cache\<paket>.tsv` (ilk satır `paket\tversion_code`, sonraki satırlar
    `paket\tindex\tname\tlang\tbase_url\tid`; alanlardaki sekme/satır sonu boşluğa çevrilir). `apk_bridge::load_source_cache/save_source_cache_entry/
    remove_source_cache_entry`. `ReaderApp::new` sürüm kodu eşleşen kayıtları `apk_sources`'a yükler, `refresh_apk_sources` çağrılmaz; Göz At
    ekranı açılınca yalnız önbellekte olmayan paketler için `refresh_apk_sources(ctx)` çalışır (önbellek varsa JVM başlamaz). `ApkListed` başarılı
    sonucu önbelleğe yazar; `Uninstalled` önbellekten siler; `Installed` paketin eski kaydını silip yeniden listeler; Göz At yenile düğmesi
    `apk_sources`'ı temizleyip JVM'den tazeler. Test: ilk açılışta 10 eklenti listelenip 10 önbellek dosyası oluştu; ikinci açılışta Göz At 72
    kaynağı gösterdi ve `java.exe` hiç başlamadı (memtree yalnız mikeyomi + conhost).
  - **Boşta JVM kapatma:** `bridge_call` her çağrıda `LAST_ACTIVITY_MS` günceller ve `start_idle_monitor()` (3 sn'de bir kontrol) başlatır; son
    çağrıdan itibaren `MIKEYOMI_BRIDGE_IDLE_SECS` (varsayılan 90 sn, 0 = kapalı) geçince `worker_slot().try_lock()` ile istek yokken worker'a
    `shutdown` gönderilip 500 ms içinde çıkmazsa `Drop` ile öldürülür. Test (`MIKEYOMI_BRIDGE_IDLE_SECS=4`): MangaDex (TR) açılınca Java başladı
    (Rust WS 95.5/Private 154 MB + Java WS 103.6/Private 92 MB), 8 sn boşta kalınca Java çıktı (yalnız Rust kaldı), ardından Gölge Bahçesi'ne
    girince worker şeffafça yeniden başlayıp önerileri yükledi.
- **Rust bellek optimizasyonları:**
  - `eframe` `default_fonts` özelliği kapatıldı; `ui_theme::install_fonts` yalnız Segoe UI regular/semibold/bold ailelerini kurar (eksik
    NotoEmoji/emoji referansları kaldırıldı; Monospace'e de regular eklendi). Ekran görüntülerinde Türkçe/simge çizimi sorunsuz.
  - Release profili: `opt-level="s"`, `lto="thin"`, `codegen-units=1`, `strip="symbols"` → exe 12.758.016 → 8.658.944 bayt.
  - Kapak önbelleği: `CoverLoaded` görseli `thumbnail(240, 360)` ile küçültüp yükler; `cover_order: VecDeque<String>` FIFO'su ile en fazla
    `COVER_CACHE_LIMIT = 96` doku tutulur, eskiler `cover_textures`'tan çıkarılır.
  - Webtoon doku önbelleği: `webtoon_sizes` tüm bilinen sayfa boyutlarını tutar; `webtoon_textures` en fazla `WEBTOON_TEXTURE_LIMIT = 6` doku
    tutar (`webtoon_store_texture` odak sayfasından en uzak olanı, eşitlikte geride kalanı atar). Çizim döngüsü artık ardışık doku yerine
    `webtoon_sizes` üzerinden ilerler: dokusu atılmış sayfa aynı yükseklikte koyu yer tutucu + "Sayfa N" olarak çizilir, görünür olunca
    `webtoon_request_page` ile yeniden çözülür; ilerleme (`self.page`, `progress.tsv`) eski sayfa yeniden yüklenirken geri gitmez (yalnız
    `page >= self.page` iken güncellenir). `reader_open == false` olunca `update()` başındaki temizlik `current`, `webtoon_textures/sizes/pending/
    error` alanlarını boşaltır. Bölüm/mode değişimlerinde `webtoon_sizes` + `webtoon_focus` de sıfırlanır.
  - Test: indirilen Ragnarok Bölüm 75 Webtoon'da açıldı; ~180 tekerlek adımı ilerledikçe 6 sayfa sınırına rağmen Rust commit 181.8 → 195.4 MB
    (+13 MB) arttı, ekran görüntüsünde sayfa doğru çizildi; -140 adım geri dönünce baş sayfa yeniden çözülüp doğru görüntülendi; okuyucu
    kapatılınca commit 178 MB'a indi.
- **Ölçülen bellek (release):** Boşta Kütüphane (önbellekli açılış): Rust WS 91.4 MB (paylaşımlı NVIDIA sürücü modülleri dahil), **WS - Private
  61.7 MB**, commit 147 MB; conhost private WS ~1 MB; Java yok. Göz At (önbellek): Rust WS 95.6 MB, Java yok. Çevrimiçi (MangaDex TR/Gölge
  önerileri): Java WS 103-106 MB, private WS 84-86 MB, commit 92-105 MB. Kullanıcının eski açık örneği (PID 17504, eski exe): WS 385 MB /
  private WS 349 MB + Java 115 MB private WS / 271 MB commit + 3 `jcef_helper`. Not: RTSS (MSI Afterburner) overlay'i offscreen yakalamada
  sol üstte FPS satırı çizebiliyor; uygulamanın kendi arayüzü değil.
- **Build notu:** Kullanıcının çalışan `mikeyomi.exe`'si (PID 17504) kök exe'yi kilitlediği için `build.cmd` başarısız kopyalamada yeni derlemeyi
  `mikeyomi.new.exe` olarak yazar (build.cmd güncellendi); eski süreç kapatılınca `mikeyomi.new.exe` → `mikeyomi.exe` yapılabilir veya
  `build.cmd` yeniden çalıştırılabilir. Çalışan kullanıcı süreçlerine dokunulmadı.
- **Testler:** `test.cmd` 38/38 ✅. Release `target\release\mikeyomi.exe` / `mikeyomi.new.exe` 8.658.944 bayt (13:26:51).


### 0.7 Webtoon boşluksuz okuma, Geçmiş devam/silme, hızlı thumbnailler, Göz At'ta eklenti ekleme, ek bellek optimizasyonları (19 Ara 2026)

- **Webtoon aralardaki boşluk kaldırıldı:** `reader_pages_ui` webtoon döngüsünde `ui.spacing_mut().item_spacing = (0,0)`; sayfa yüksekliği
  `(h * width / w).ceil()`; görsel `row_rect`'in 0,6 px üstüne/altına taşırılarak çizilir. Asıl sebep kaynak görsellerdi: ör. Gölge Bölüm 75
  `001.png` (1062×687 RGBA) üstte 13, altta 22 tamamen şeffaf satıra sahipti; koyu okuyucu zemininde siyah "gap" görünüyordu.
  `decode_page_texture` artık tamamen şeffaf üst/alt satırları `crop_imm` ile kırpar ve kalan alfa değerlerini beyaz kâğıda harmanlar
  (`rgb*a + 255*(1-a)`, alpha=255). Doğrulama: r5'te x=200..1000 arasında sayfa 1 ile 2 arasında 10–36 px koyu boşluk varken (merkez x=600:
  içerik 100..524, 561..719) düzeltme sonrası (r8) 450..600 aralığında hiçbir x'te arka plan pikseli (8,8,10) kalmadı; görüntüde sayfalar
  birbirine değiyor.
- **Geçmiş'ten devam etme (bölüm + sayfa):**
  - `Progress::remove/clear` eklendi; `progress.tsv` her sayfa/bölüm değişiminde zaten bölüm+sayfa+toplam+zaman yazıyor.
  - `MangaUi`'ye `online_url: Option<String>` eklendi (local/downloaded için None). `open_online_manga` artık `HistoryManga` kaydını
    `%LOCALAPPDATA%\mikeyomi\history_meta.tsv`'ye yazar: manga adı, `source_id`, manga URL'si, yazar, kapak URL'si, açıklama, kaynak etiketi
    (sekme/satır sonu temizlenir; `load_history_meta/save_history_meta`). `open_online_manga` içindeki bölüm çekme kodu `fetch_online_chapters`
    yardımcısına taşındı.
  - `resume_history_entry(ctx, manga, chapter, page)`: (1) yerel kütüphane mangası (`path` dolu, online değil) → `open_manga` + bölüm adıyla
    `open_chapter(page)`; (2) `downloaded` içinde (manga,bölüm) varsa → `open_downloaded_chapter` (CBZ'den kaydedilen sayfa); (3) oturumda açık
    online manga → bölümler yüklüyse doğrudan, değilse `pending_history_open` + `fetch_online_chapters`; (4) `history_meta` varsa kaynağı
    bulup yeni `MangaUi` oluşturur, `pending_history_open=(idx, chapter, page)` ile bölümleri çeker. `ChaptersDone` başarılı olunca bekleyen
    kayıt için bölüm adı bulunup `open_chapter(ctx, idx, page)` çağrılır (bölüm yoksa `page_error`). Kaynak yüklü değilse `history_error`
    Gösterilir; `HistoryManga` yoksa "kaynak bilgisi yok" mesajı.
  - Geçmiş kapakları: manga `self.mangas`'ta varsa `cover_texture`, yoksa `history_meta.thumbnail` için `url_cover` (thumb disk önbelleği).
    Test: indirilmiş Ragnarok Bölüm 75 kaydı → okuyucu 4/99 ile açıldı. Yeni süreçte (r4) Geçmiş'ten Ragnarok Bölüm 74'e tıklanınca
    `history_meta` + Gölge kaynağı ile bölümler yeniden çekildi (Java worker başladı) ve okuyucu 2/131 ile açıldı.
  - **Geçmiş'ten silme:** Her satırda çöp kutusu (`del_resp`) ve onay diyaloğu `history_confirm_dialog` ("Geçmişten sil"/"Tüm geçmişi sil",
    Vazgeç/kırmızı Sil); `HistoryDelete::{One,All}`. Onayda `Progress::remove/clear`, `prune_history_meta` (kalan kaydı olmayan mangaların
    meta kaydı silinir) ve `save_history_meta`. Satır tıklaması ile çöp kutusu tıklaması aynı karede çakışmasın diye `if del_resp.clicked() ...
    else if response.clicked() ...`; `downloads_screen`'de de `trash_clicked` koruması eklendi. Test: Ragnarok Bölüm 74 satırı silindi,
    `progress.tsv`'de kalmadı; diyalog görüntüsü doğrulandı. Üst çubuk "Tüm geçmişi sil" aynı diyaloğu açar.
- **Hızlı thumbnailler / kapaklar:**
  - `extensions::agent()` havuzu güçlendirildi: `max_idle_connections(32)`, `max_idle_connections_per_host(10)`, bağlantı zaman aşımı 12 sn.
  - `request_cover` artık ağı/disk önbelleğini ve **görsel çözme + 240×360 küçültmeyi arka plan iş parçacığında** yapar; `ExtMsg::CoverLoaded`
    `Result<CoverBitmap { width, height, rgba }, String>` taşır, UI yalnız `ColorImage` + `load_texture` yapar.
  - Disk önbelleği: `%LOCALAPPDATA%\mikeyomi\thumbs\<fnv1a64(key)>.img`; ilk indirmede 240×360 RGBA JPEG olarak yazılır, sonraki isteklerde
    ağa çıkmadan okunur. Yerel `file:` kapaklar önbelleğe yazılmaz. Test: Gölge/MangaDex kapaklarıyla 30 dosya / 856 KB oluştu; Geçmiş
    kapakları da bu yoldan anında geldi.
- **Eklenti ekleme Göz At'ta:** `browse_extensions_open: bool`. Göz At üst çubuğunda `Icon::Extension` (yapboz) düğmesi ve dil satırının
  sağında `m3_button(Tonal, "Eklenti ekle", Icon::Extension)`; ikisi de `browse_extensions_open = true` yapar. `update()` Tab::Browse
  dalında bu bayrak açıksa `extensions_screen` çizilir; `show_bottom_nav` ve dil popup kapatma koşulları buna göre güncellendi.
  `extensions_screen` geri düğmesi Göz At'tan gelindiyse `browse_extensions_open=false` yapar, aksi halde MorePage::Root. Kaynak yoksa
  boş durum düğmesi de Göz At içindeki Uzantılar'ı açar; script kurulunca `browse_extensions_open=false` ile doğrudan kaynağa geçilir.
  Debug ekran görüntüsüyle doğrulandı: "Eklenti ekle" → Uzantılar (alt çubuk yok) → geri → Göz At.
- **Ek bellek optimizasyonları:**
  - JVM argümanları `-Xmx40m -Xmn8m -Xss320k -XX:MaxMetaspaceSize=56m -XX:CompressedClassSpaceSize=16m -XX:ReservedCodeCacheSize=12m
    -XX:TieredStopAtLevel=1 -XX:CICompilerCount=1 -XX:MaxHeapFreeRatio=35 -XX:MinHeapFreeRatio=5 -XX:-UsePerfData` (leanH2 testi: liste 66.7 MB WS /
    53.7 MB commit, arama+gc 78.9 MB WS / 66 MB commit).
  - Boşta kapatma varsayılanı 90 → **30 sn**; `start_idle_monitor` 3 sn'de bir çalışır, boşta 6 sn'yi geçince Java çocuk sürecinin çalışma
    kümesini `SetProcessWorkingSetSize(child.as_raw_handle(), -1, -1)` ile kırpar, 30 sn'de `shutdown` gönderip kapatır.
  - Rust tarafı: `LAST_UI_ACTIVITY_MS` (giriş olayları, poll_extensions mesajları, kapak yüklemeleri dokunur) + `run()` içinde 5 sn'de bir
    kontrol eden iş parçacığı; 12 sn hareketsizlikte `SetProcessWorkingSetSize(GetCurrentProcess(), -1, -1)`. Uygulama yeniden olay alınca
    sayfalar tekrar yüklenir; 12 sn sonra tekrar kırpılır.
  - Ölçüm (release `mikeyomi.exe` 8.744.448 bayt, 13:58:01):
    - Açılış 3,5 sn: Rust WS 91,6 / WS-Private 58,2 / Commit 148,6 MB. 20 sn boşta (trim sonrası): WS 0,6 / WS-Private 0,3 MB, Commit 147,6 MB.
    - Göz At (önbellek) trim sonrası uyanınca: Rust WS 16,7 / WS-Private 11,4 MB. Gölge önerileri (çevrimiçi aktif): Rust WS 33,6 /
      WS-Private 25,4 MB (Commit 175 MB) + Java WS 100,3 / WS-Private 80,8 MB / Commit 85,5 MB → toplam private WS ~106 MB.
    - Çevrimiçi işlemden ~10 sn sonra: Rust WS-Private 0,6 MB, Java WS-Private 0,1 MB (ikisi de kırpıldı; Java hâlâ sıcak). ~30 sn sonra
      Java çıktı (`java gone: True`), Rust WS-Private 0,1 MB, Commit 174 MB; conhost dışında çocuk süreç yok.
    - Not: Görev Yöneticisi'nin ana "Bellek" sütunu etkin çalışma kümesini (private WS) gösterir; Ayrıntılar'daki "Commit size" hâlâ Rust için
      ~150 MB, Java açıkken ~85 MB görünür (commit edilmiş sanal bellek; fiziksel RAM baskısı altında sayfalanır).
- **Diğer:** Release `mikeyomi.exe` kullanıcı eski uygulamayı kapatınca `build.cmd` ile köke kopyalandı (8.744.448 bayt); `mikeyomi.new.exe`
  temizlendi. `test.cmd` **38/38** ✅. Arka plan testleri yine offscreen + `PostMessage` altyapısıyla yapıldı; kullanıcının süreçlerine
  dokunulmadı. Test sırasında oluşturulan Ragnarok Bölüm 74 geçmiş kaydı silme testiyle kaldırıldı; diğer geçmiş kayıtları korundu.


### 0.8 Kütüphaneye ekle/sil, sıralı ve okuma geçmişine göre toplu indirme (19 Ara 2026, öğleden sonra)

- **Kütüphaneye ekle / Kütüphaneden sil düğmeleri (`manga_detail_screen`):**
  - Eylem satırında (`Okumaya devam et` / `Baştan başla` yanında) manga kütüphanede değilse `m3_button(Tonal, "Kütüphaneye ekle",
    Icon::FavoriteBorder)`, kütüphanedeyse `m3_button(Outlined, "Kütüphaneden sil", Icon::Trash)` gösterilir. Düğme yerel klasör
    mangaları, online mangalar, indirilmiş-detay (`İndirilenler`) ve çevrimdışı kütüphane kayıtları için görünür; `in_library` her
    karede `manga_in_library(manga)` ile hesaplanır.
  - Yeni kalıcı veri: `LibraryManga { source_id, online_url, author, thumbnail, description, source_label, chapter_count }`,
    `%LOCALAPPDATA%\mikeyomi\library.tsv` (8 TSV sütunu; `load_online_library/save_online_library`) ve yerel gizleme listesi
    `library_hidden.tsv` (`load_hidden_local/save_hidden_local`). `ReaderApp` alanları: `online_library: HashMap<String, LibraryManga>`,
    `hidden_local: HashSet<String>`, `library_confirm: Option<usize>`.
  - `reload_library()` önce gizlenmemiş yerel klasörleri, ardından `online_library` kayıtlarını (ad sırasıyla, `chapters: None`,
    `online_source: Some(source_id)`, `online_url: Some(url)`, kayıtlı `chapter_count`) `mangas`'a ekler. `library_screen` filtresi
    artık `online_source.is_none()` değil `self.manga_in_library(manga)` kullanır; boş durum metni "Göz At'ta bir manga açıp
    "Kütüphaneye ekle" deyin..." şeklinde güncellendi.
  - `open_manga` online kütüphane kaydı için `ensure_online_chapters` çağırır (kaynak `online_sources` içinde aranır; URL yoksa veya
    kaynak yüklü değilse `page_error` ve boş bölüm listesi). `open_online_manga` aynı `source_id + online_url` ile daha önce açılmış
    `MangaUi`'yi yeniden kullanır (kütüphanede çift kayıt olmaz), `online_library` meta alanlarını tazeler. `ChaptersDone` başarılı
    olunca `online_library` kaydındaki `chapter_count` güncellenip `library.tsv` yazılır.
  - `add_to_library(ctx, manga_idx)`: online mangada `online_library.insert(name, ...)` + `save_online_library`; yerel mangada
    `hidden_local.remove(name)` + `save_hidden_local`. `remove_from_library(manga_idx)`: online (veya çevrimdışı kütüphane)
    kaydında `online_library.remove(name)` + kaydet; yerelde `hidden_local.insert(name)` + kaydet (disk klasörü silinmez).
    `library_remove_dialog` onay penceresi (`lib_confirm_backdrop/card`, "Kütüphaneden sil" / Vazgeç) mesajı online için "İndirilen
    bölümler ve okuma geçmişi silinmez.", yerel için "Disk klasörü silinmez, yalnızca listeden gizlenir." der; detaydan çıkışta
    `library_confirm` temizlenir.
  - **İndirilenler detayından ekleme:** `open_downloaded_chapter` içindeki CBZ→`ChapterUi` dönüşümü `downloaded_chapters_for`
    yardımcısına taşındı. `İndirilenler` detayında da kütüphane düğmesi görünür. `add_to_library` bu durumda `history_meta` kaydını
    ve kaynağın yüklü olmasını kontrol eder; varsa kaydı online `LibraryManga`'ya yükseltir, mevcut `MangaUi`'yi `online_source/url`,
    yazar, kapak, açıklama, kaynak etiketi ile güncelleyip `chapters=None` yaparak `ensure_online_chapters` ile tam bölüm listesini
    çeker. Metadata yoksa `source_id=""`, `online_url=""`, `source_label="İndirilenler"` olan çevrimdışı kütüphane kaydı oluşturulur;
    `reload_library` sonrası bu kayıt `open_manga` içinde `downloaded_chapters_for` ile CBZ bölümlerini yükler. `manga_in_library`
    çevrimdışı kaydı `source_id/online_url` boş olmasıyla tanır; `remove_from_library` bu kaydı da `online_library`'den siler.
  - `resume_history_entry` sırası: yerel kütüphane → oturumdaki online manga (kütüphane kaydı dahil; indirilen bölüm varsa
    `open_chapter` CBZ'den açar) → indirilmiş bölüm (çevrimdışı `open_downloaded_chapter`) → `history_meta` ile yeni online kayıt.
    Böylece kütüphaneye eklenmiş bir manganın Geçmiş'ten açılışı tam bölüm listesiyle çalışır; kütüphanede değilse çevrimdışı CBZ
    yolu korunur.
  - **Test:** `Test Manga` detayı → Kütüphaneden sil → onay → düğme "Kütüphaneye ekle" oldu, `library_hidden.tsv`'ye yazıldı, geri
    dönünce Kütüphane'de yalnız The Gamer kaldı; "Kütüphaneye ekle" → liste 2'ye döndü. Geçmiş'ten Tembel Hükümdarın Günceleri
    (indirilmiş Bölüm 73, 5/158) açıldı → "İndirilenler" detayında "Kütüphaneye ekle" göründü → tıklanınca `history_meta` ile
    Gölge Bahçesi [APK] kaydına yükseldi: yazar Biga, Gölge kapağı, açıklama, 76 bölüm, `library.tsv` yazıldı; geri dönüp Kütüphane'de
    kapak + 76 rozetiyle göründü. Oradan açılıp "Kütüphaneden sil" → onay → düğme "Kütüphaneye ekle" döndü, `library.tsv` boşaldı,
    Kütüphane 2 mangaya (Test Manga, The Gamer) döndü. Yeni oturumda `library.tsv`'den yüklenen kayıt tıklanınca bölümler kaynaktan
    çekildi (önce "Bölümler yükleniyor...", ardından 76 bölüm + indirme ikonları).
- **Toplu indirme sırası ve okuma geçmişi (`downloadable_chapter_indices`, `batch_resume_chapter_index`, `batch_download_plan`):**
  - Eski `downloadable_chapter_indices` `.rev()` ile ekran sırası (en yeni önce: 76,75,…) döndürüyordu; bu yüzden "İlk 10" 76..67
    indiriyordu. Artık `chapters.iter().enumerate()` ile **okuma sırası** (küçükten büyüğe) döner; indirilmiş, kuyrukta bekleyen veya
    aktif indirilen bölümler elenir.
  - `batch_start_from_progress(progress: &[Option<(usize, usize)>]) -> usize` (saf fonksiyon): dizide `total > 0 && page + 1 >= total`
    (bitirilmiş) en yüksek indeksin bir sonrasını döndürür; hiç bitirilmiş yoksa `0`. Kısmen okunan bölüm (`page + 1 < total`) başlangıcı
    değiştirmez (ör. yalnız Bölüm 73'ün 5/158'i okunmuşsa başlangıç Bölüm 1). Tüm bölümler bitmişse `next >= len` olduğundan `0`'a döner.
  - `rotate_batch_plan(available, start_chapter)` (saf fonksiyon): aday listesinde `index >= start_chapter` olan ilk konumu başa alır
    (`rotate_left`), öncesindekileri sona ekler; uygun yoksa baştan başlar. `batch_resume_chapter_index` manga bölümlerinin progress
    kayıtlarını `batch_start_from_progress`'e verir. `batch_download_plan = rotate_batch_plan(downloadable_chapter_indices, resume)`.
  - `enqueue_batch_downloads(manga_idx, limit)` plandan `take(limit)` kadarını sırayla kuyruğa ekler (`Some(5)`, `Some(10)`, `None` =
    tümü). `batch_download_dialog` plan uzunluğunu ("İndirilebilecek N bölüm var"), `starts_after_read` durumunu ve sıradaki ilk
    bölümü hesaplayıp ipucu gösterir: "İlk bölümden başlanır: Bölüm 1" ya da "Okuduğunuz bölümler atlanır; sıradaki ilk bölüm: Bölüm N".
    `pump_downloads` kuyruğu FIFO işlediği için indirmeler de plan sırasında (önce Bölüm 1, 2, …) ilerler.
  - **Test:** yeni birim testi `gui::tests::batch_download_plan_starts_at_first_or_after_finished_chapters` (boş geçmiş → 0; sadece
    kısmi 73 → 0; 1-2 bitmiş + 3 kısmi → 3. bölüm indeksi 2; hepsi bitmiş → 0; `rotate_batch_plan([0,1,4,5], 2) = [4,5,0,1]`,
    `[0,1,2]` start 4 → `[0,1,2]`, boş liste). Arayüzde Tembel Hükümdarın Günceleri (76 bölüm, Bölüm 73 indirilmiş ve kısmen okunmuş)
    toplu indirme diyaloğu: "İndirilebilecek 75 bölüm var", "İlk bölümden başlanır: Bölüm 1", "İlk 5 bölüm (5)", "İlk 10 bölüm (10)",
    "Tüm bölümler (75)". Test sırasında yanlışlıkla tetiklenen "Tüm bölümler" indirmesi de yeni sırayla **Bölüm 1**'i indirdi
    (`downloads/Tembel Hükümdarın Günceleri/Bölüm 1.cbz`, 35.303.942 bayt); bu test dosyası silindi, kuyruk uygulama kapatılınca iptal oldu.
- **Test/derleme ve temizlik:** `test.cmd` **39/39** ✅. Release `build.cmd` ile derlenip köke kopyalandı: `mikeyomi.exe`
  8.803.328 bayt (19.12.2026 14:24:12); release offscreen açılışta Java başlamadı, Test Manga detayında "Kütüphaneden sil" görüldü.
  Test sonrası `library.tsv` ve `library_hidden.tsv` (boş test dosyaları) silindi, `progress.tsv` orijinal içeriğine/timestamp'ine
  döndürüldü, indirmeler 5 orijinal CBZ'de kaldı, açık test süreci bırakılmadı.


### 0.9 İndirilen bölüm silme, segmentli indirme yöneticisi + indirme ayarları, tuş atama (19 Ara 2026, akşamüstü)

- **İndirilen bölüm / tüm bölümler silme:**
  - `DeleteConfirm`'e `Manga(String)` eklendi. `confirm_delete_dialog`: `One` → "İndirilen bölümü sil" (tek CBZ), `All` → "Tüm indirilenleri
    sil" (tüm downloaded + errors), `Manga(manga)` → "İndirilen bölümleri sil" (`"{manga}" için indirilen {count} bölüm ...`) ve onayda
    sadece o mangaya ait anahtarlar `delete_download` ile silinir, `download_errors` o mangaya göre temizlenir.
  - `manga_detail_screen`: eylem satırına `İndirilenleri sil (N)` (`ButtonKind::Outlined`, `Icon::Trash`) düğmesi eklendi
    (`downloaded_for_manga = self.downloaded.keys().filter(manga == name).count()`). `chapter_row` artık `(bool, Option<ChapterRowAction>)`
    döndürüyor; `Done` durumunda ikon tıklanabilir, hover'da çöp kutusu (kırmızı) olur, tıklanınca `ChapterRowAction::Delete` →
    `DeleteConfirm::One`. `İndirilenler` (çevrimdışı) detayında satırlar `downloaded` içindeyse `Done` gösterir. `update()` içindeki
    `download_confirm` temizleme koşulu detay ekranı açıkken de koruyacak şekilde değiştirildi.
  - `downloads_screen`: üst çubuktaki çöp kutusuna ek olarak kayıt sayısı + `Tüm bölümleri sil` tonal düğmesi eklendi; per-row çöp kutusu
    korunuyor. Offscreen doğrulama: İndirilenler'de "5 indirilen bölüm" + "Tüm bölümleri sil" → onay diyaloğu → Esc ile iptal; Tembel
    detayında `İndirilenleri sil (1)` → "İndirilen bölümleri sil" diyaloğu; Bölüm 73 satırındaki ✓ tıklanınca hover çöp kutusu ve
    "İndirilen bölümü sil — Bölüm 73" diyaloğu; hepsi iptal edildi, kullanıcının CBZ'leri silinmedi.
- **Segmentli indirme yöneticisi (`src/download_manager.rs`):**
  - `extensions::agent()` `pub(crate)` yapıldı; havuz 40 boşta / host başına 16 bağlantıya çıkarıldı.
  - `download(url, connections, cancel)`: `connections <= 1` ise tek normal GET (`fetch_full`, 3 denemeli). Çoklu bağlantıda önce
    `Range: bytes=0-0` + `Accept-Encoding: identity` probe'u yapılır; 206 yanıtındaki `Content-Range`'ten toplam boyut ve
    `ETag`/`Last-Modified` doğrulayıcısı alınır. Probe 200 dönerse gövde zaten tüm dosyadır (`Probe::Full`), Range yoksa doğrudan
    dönülür; diğer durumlarda `fetch_full`'a düşülür.
  - `build_segments(total, connections)`: `MIN_SEGMENT_SIZE = 8 KiB`; parça sayısı `min(bağlantı, ceil(total/8KiB))`, dengeli `chunk`
    boyutu ve `[start,end]` aralıkları. Parçalar `%LOCALAPPDATA%\mikeyomi\download_parts\<fnv1a64(url)>\` altında
    `meta.json` (`url,total,segments,validator`) + `part-XXX.bin` olarak tutulur. `meta_matches` + `valid_chunk` ile bitmiş parçalar
    atlanır (resume); eksik/bozuk parçalar silinip yeniden indirilir.
  - `download_segment`: `Range: bytes=start-end` isteği, 206 kontrolü, `Content-Range` başlangıç/bitiş doğrulaması, `.tmp` dosyasına
    akış (64 KiB tampon, her okumada cancel kontrolü), beklenen uzunluk kontrolü, `sync_all` + rename. 3 deneme (250ms artan bekleme),
    `RANGE_UNSUPPORTED` olursa parçalar silinip tam GET'e düşülür.
  - `std::thread::scope` ile `min(connections, pending)` işçi; paylaşılan `AtomicUsize` iş indeksi, `Mutex<Option<String>>` ilk hata,
    `AtomicBool` cancel. Tüm parçalar tamamlanınca sırayla `Vec<u8>`'e birleştirilir, boyut doğrulanır ve parça klasörü silinir.
  - Birim testleri: `segmented_download_uses_ranges_and_merges_in_order` (300 KB, 8 bağlantı, Range istekleri ≥3, sıralı birleştirme),
    `completed_chunks_are_reused_for_resume` (ilk parça önceden yazılır; istek sayısı = probe + kalan parçalar), 
    `server_without_range_support_falls_back_to_full_body`, `single_connection_uses_one_plain_get`; test sunucusu yerel `TcpListener`
    ile 206/200/416 yanıtları verir.
- **Bölüm indirme staging + entegrasyon (`src/downloads.rs`, `src/gui.rs`):**
  - `staging_root()` = `%LOCALAPPDATA%\mikeyomi\download_staging`; `prepare_staging(manga, chapter, pages)` sayfa listesini
    `pages.json` olarak yazar, liste değiştiyse eski staging'i temizler; `save_staged_page` `.tmp` + rename ile atomik yazar;
    `staged_page_valid/staged_page_count` resume için sayılır; `write_cbz_from_staging` her sayfayı diskten açıp ilk 32 bayttan uzantı
    tahmin edip `CompressionMethod::Stored` CBZ'ye akıtır (sayfalar bellekte tutulmaz); `clear_staging` klasörü ve boş üst klasörü siler.
  - `run_download_job(job, root, tx, ctx, cancel, connections)`: sayfa listesini alır, staging hazırlar, `staged_page_count` ile başlangıç
    `done` değerini yollar; dolu sayfaları atlar. `fetch_page_image`: doğrudan `http(s)` URL'de önce `download_manager::download`
    (segmentli, resume), dönen baytlar boş değilse ve `image::guess_format` geçerliyse kullanır; aksi halde APK için
    `apk_bridge::fetch_image`, script için `extensions::http_get`'e düşer. Her sayfa staging'e kaydedilir, `done` artar; sonda CBZ
    yazılır ve staging silinir. Cancel, ağ beklemesi sırasında da `DownloadOutcome::Canceled` dönecek şekilde kontrol edilir.
  - `pump_downloads` `self.settings.download_connections` değerini işe geçirir. Staging sayesinde iptal/başarısızlık sonrası aynı bölüm
    tekrar indirilirse tamamlanmış sayfalar yeniden indirilmez.
  - Testler: `downloads::tests::staging_resumes_saved_pages_and_builds_cbz`; `gui::tests::download_job_resumes_staged_pages_and_builds_cbz`
    (1. sayfa önceden staging'de, kalan 2 sayfa yerel Range sunucusundan 8 bağlantıyla indirilir; progress (1,3) ile başlar, CBZ 3
    girdili olur, staging silinir).
- **Ayarlar ve tuş atama (`src/settings.rs`, `gui.rs`):**
  - `AppSettings { download_connections, key_bindings }`, `settings.tsv` (`download_connections=8`, `key.<eylem>.<yuva>=<Key::name>`)
    ile yüklenir/kaydedilir; aralık 1..=16. `BindAction::{ScrollUp, ScrollDown, PrevChapter, NextChapter}`; `KeyBindings` 4×2 yuva:
    varsayılan `[W, ↑]`, `[S, ↓]`, `[←, P]`, `[→, N]`. `assign` aynı tuşu diğer yuvalardan temizler; `clear` boşaltır; `any_down`
    (basılı tutma) ve `any_pressed_once` (`Event::Key { pressed: true, repeat: false }`) yardımcıları; `key_label` ok/boşluk adlarını
    Türkçeleştirir. Birim testleri: varsayılanlar ve metin roundtrip + çakışma temizleme.
  - `settings_screen`: üstte tuş yakalama modu (`key_capture`) — Esc iptal, Backspace/Delete yuva temizle, diğer ilk tuş atanır ve
    kaydedilir. Yeni **İndirme** bölümü: açıklama, `Kapalı (1) / 4 bağlantı / 8 bağlantı / 16 bağlantı` chip'leri, etkin özet, indirme
    klasörü. Yeni **Klavye kısayolları** bölümü: her eylem için açıklama + iki tuş düğmesi (tıklayınca "Tuş bekleniyor…" / "—"),
    yakalama ipucu ve "Varsayılan tuşlara dön". `update()` Ayarlar'dan çıkınca `key_capture`'ı temizler.
  - Okuyucu: `handle_keys` önce `NextChapter/PrevChapter` (basıldığında bir kez) çağırır; Webtoon'da +/- zoom korunur; paged modda
    bağlı olmayan ok/PageUp/PageDown/Space/Home/End/F tuşları ve fit-width dışında kaydırma tuşları sayfa çevirir (tek basış).
    `reader_pages_ui`: Webtoon ScrollArea ve fit-width sayfa ScrollArea içinde `key_down` ile `direction * 950 px/sn * stable_dt`
    hesaplanıp `ui.scroll_with_delta_animation(vec2(0,-delta), ScrollAnimation::none())` uygulanır, basılıyken `request_repaint`.
    `jump_chapter`: Webtoon ve fit-width'te önceki bölüm de sayfa 0'dan (baştan) açılır; normal paged modda eski davranış (önceki
    bölüm son sayfa) korunur.
  - Offscreen doğrulama (debug): Ayarlar ekranında İndirme ve Klavye kısayolları bölümleri görüldü; `16 bağlantı` chip'i
    `settings.tsv`'ye `download_connections=16` yazdı; W yuvasına tıklayınca "Tuş bekleniyor…" göründü, K tuşu (`VK 0x4B`) atanınca
    `key.0.0=K` kaydedildi. Webtoon'da S tuşu (`bgkeyhold.ps1`, 1400 ms basılı) sayfayı aşağı kaydırdı; Sağ ok (VK 39) Tembel Bölüm
    73'ten Bölüm 74'e, Sol ok (VK 37) Bölüm 73'e döndü. Test sonrası test `settings.tsv` silindi, `progress.tsv` orijinal içeriğine
    (Bölüm 73, sayfa 4/158) döndürüldü; kullanıcının 14:26'da oluşturduğu `library.tsv` (Tembel) ve `library_hidden.tsv`
    (Test Manga, The Gamer) korunarak dokunulmadı; boş `download_parts`/`download_staging` klasörleri temizlendi.
- **Derleme:** `test.cmd` **47/47** ✅; `build.cmd` release `mikeyomi.exe` 8.882.176 bayt (19.12.2026 14:49:32) olarak köke kopyalandı;
  release offscreen açılışta Java başlamadı, kullanıcının kütüphanesi (Tembel Hükümdarın Günceleri, 76) görüntülendi; açık süreç kalmadı.


### 0.10 Webtoon shutter kök nedeni, okundu işareti düzeltmesi, 2/4 bölüm indirme seçenekleri (19 Ara 2026, akşam)

- **Webtoon "shutter" kök nedeni ve düzeltme:**
  - `egui::ScrollArea::show_viewport` içindeki `viewport` içerik koordinatındadır (`0..` kaydırma ofseti), ancak `reader_pages_ui` içinde
    `row_rect.top()/bottom()` ekran koordinatındadır. Eski kod `visible` ve `request_page` koşullarını bu iki farklı koordinatı doğrudan
    karşılaştırarak kuruyordu. Sonuç: `first_visible`/`webtoon_focus` gerçek görünen sayfa yerine ~2×kaydırma ofsetine denk gelen sayfayı
    gösteriyor, `webtoon_store_texture` (limit 6) görünen sayfaların texture'larını atıp yerine ekran dışı sayfaları tutuyor, görünen sayfa
    tekrar tekrar çözülüyor / placeholder'a düşüyordu. Ayrıca döngü görünmeyen tüm sayfalar için de placeholder dikdörtgeni + metin
    çiziyor ve yerel CBZ sayfaları `webtoon_request_page` içinde UI iş parçacığında senkron okunup çözülüyordu (kaydırma sırasında takılma).
  - Düzeltme: döngüde `content_y` imleci tutuluyor; satır görünürlüğü `row_top/row_bottom` (içerik koordinatı) ile `viewport.min.y/max.y`
    karşılaştırılarak hesaplanıyor; placeholder dikdörtgeni/metni ve `painter.image` yalnızca `visible` ise çiziliyor; ön yükleme
    `WEBTOON_PREFETCH_AHEAD = 2000`, `WEBTOON_PREFETCH_BEHIND = 1200`, kare başına en fazla `WEBTOON_PREFETCH_MAX_PER_FRAME = 3`
    eksik sayfa isteğiyle yapılıyor. Placeholder/prect görünürlüğü de `prect_top/prect_bottom` içerik koordinatıyla hesaplanıyor.
  - Sayfa çözme UI'dan çıkarıldı: `decode_page_bitmap(&[u8]) -> Result<PageBitmap, String>` (RGBA + şeffaf üst/alt satır kırpma + beyaz
    kâğıda alfa harmanlama) arka plan iş parçacığında çalışır; `ExtMsg::PageFetched.result` artık `Result<PageBitmap, String>` taşır.
    `spawn_page_fetch` (uzak URL / APK köprüsü) ve `webtoon_request_page` (yerel CBZ) okuma+çözmeyi thread'de yapıp `PageFetched`
    gönderir; UI thread yalnızca `page_texture_from_bitmap` ile `ctx.load_texture` yapar. `load_page` (paged mod) yerel sayfaları da
    asenkron okur; `set_page_image` hazır `PageBitmap` alır. Böylece hızlı kaydırmada kare düşmeleri ve görünen sayfanın atılması biter.
  - Test: `gui::tests::progress_helpers_and_page_decode_flatten_alpha` (saydam satır kırpma + alfa harmanlama). Offscreen test profiliyle
    (`%TEMP%\mikeyomi-r7-profile`, ayrı `LOCALAPPDATA`) Tembel Bölüm 1 CBZ'si Webtoon %80'de S tuşu 1.4 sn basılı tutularak kaydırıldı;
    `r8_wt_mid/after` ekran görüntülerinde sayfa görselleri düzgün göründü, siyah/placeholder alan kalmadı; ilk denemede `visible`
    koordinat hatası nedeniyle oluşan siyah ekran içerik koordinat imleciyle giderildi.
- **Okundu/izlendi işareti düzeltmesi:**
  - `progress_is_completed(&ProgressEntry) -> bool` (`total > 0 && page + 1 >= total`) ve `progress_entry_is_started(page, total)`
    (`total > 0 && (page > 0 || total == 1)`) yardımcıları eklendi. `Progress::load` artık `page == 0 && total > 1` olan eski "bölüme
    tıklandı" kayıtlarını (ör. Bölüm 2 0/181) yüklemez; sonraki kayıtta dosyadan da düşer.
  - İlerleme kaydı bölüm açılırken yazılmaz: `open_chapter` yerel dalındaki `progress.set`, `PagesDone` içindeki `progress.set`,
    `webtoon_request_page` yerel dalındaki ilerleme güncellemesi ve `PageFetched` içindeki ilerleme güncellemesi kaldırıldı. Paged modda
    yalnızca `show_page` (kullanıcı sayfa çevirince) yazar. Webtoon'da `reader_pages_ui` görünür ilk sayfa (`first_visible`) değiştiğinde
    `record_webtoon_progress(focus)` çağırır; bölüm ilk açıldığında odak 0'da kaldığı için kayıt oluşmaz, ön yükleme yapılan sayfalar
    ilerlemeyi ilerletmez.
  - Detay satırında `completed = progress.is_some_and(progress_is_completed)` (artık `chapter.pages` yüklü olmasına bağlı değil);
    `chapter_row`'dan `any_read` parametresi kaldırıldı: `BookmarkFilled` + `pal.primary` ve soluk başlık yalnızca bitirilen bölümlerde;
    kısmen okunan/açılan bölümler `Bookmark` + `pal.on_surface_variant` nötr görünümde kalır (alt satırda "x / y sayfa" bilgisi kalır).
  - Offscreen doğrulama: test profiline Bölüm 2 0/181 kaydı kondu; Tembel açıldı, Bölüm 73 (4/158) satırı gri çerçeve yer imiyle görüldü;
    "Okumaya devam et" ile Bölüm 1 açılıp hiç kaydırılmadan kapatıldığında `progress.tsv` değişmedi (Bölüm 2 yine dosyada ama yüklenmedi);
    Bölüm 76 açılıp kapatıldığında da dosyaya kayıt eklenmedi. Webtoon'da S ile kaydırınca ilerleme gerçek görünür sayfa olarak
    `Bölüm 1 2/228` yazıldı ve dosyadan Bölüm 2 0/181 kaydı düştü.
- **Toplu indirme 2 ve 4 bölüm seçenekleri:** `batch_download_dialog` seçenek listesine `("İlk 2 bölüm", Some(2))` ve
  `("İlk 4 bölüm", Some(4))` eklendi; sıra: İlk 2, İlk 4, İlk 5, İlk 10, Tüm bölümler. Offscreen test profilinde diyalog
  "İlk 2 bölüm (2)", "İlk 4 bölüm (4)", "İlk 5 bölüm (5)", "İlk 10 bölüm (10)", "Tüm bölümler (75)" ve "İlk bölümden başlanır: Bölüm 2"
    (Bölüm 1 indirilmiş olduğu için) gösterdi; Escape ile kapatıldı, indirme başlatılmadı.
- **Derleme / süreç:** `test.cmd` **48/48** ✅. `build.cmd` release derledi (58.56 sn) ancak kullanıcının açık `mikeyomi.exe` süreci
  (PID 2516) kök dosyayı kilitli tuttuğu için yeni sürüm `mikeyomi.new.exe` olarak kaydedildi (8.889.344 bayt, 19.12.2026 15:09:30);
  `run.cmd` `mikeyomi.new.exe` varsa önce onu açacak şekilde güncellendi. Kullanıcı süreçlerine/penceresine müdahale edilmedi; tüm GUI
  doğrulamaları ayrı geçici profille (`%TEMP%\mikeyomi-r7-profile`) offscreen yapıldı ve profil silindi; gerçek `progress.tsv`,
  `downloads`, `library.tsv`, `settings.tsv` bu turda değiştirilmedi (kullanıcının açık uygulaması kendi indirmelerine devam etti).


### 0.11 Aynı anda indirilecek bölüm ayarı (Ayarlar) ve paralel bölüm indirme (19 Ara 2026, akşam)

- **Geri alma / yer düzeltmesi:** Kullanıcı isteğiyle toplu indirme diyaloğundan `("İlk 2 bölüm", Some(2))` ve `("İlk 4 bölüm", Some(4))`
  seçenekleri kaldırıldı; diyalog tekrar `İlk 5 bölüm`, `İlk 10 bölüm`, `Tüm bölümler` (ve ipucu/İptal). Paralellik ayarı Ayarlar'a taşındı.
- **`AppSettings::download_concurrency`:** `DEFAULT_DOWNLOAD_CONCURRENCY = 2`, `MAX_DOWNLOAD_CONCURRENCY = 8`. `download_concurrency=`
  satırı `settings.tsv`'ye yazılır/okunur (1..=8 clamp); satır yoksa (eski dosya) varsayılan 2. `settings::tests` varsayılan 2, eski dosya
  uyumu, 0→1 ve 99→8 clamp, 4 roundtrip kontrolleriyle genişletildi.
- **Ayarlar > İndirme UI:** İlk kartta "Aynı anda indirilecek bölüm sayısı" açıklaması ("Toplu indirmede seçilen toplam bölüm (İlk 5,
  İlk 10, Tüm bölümler) bu sayı kadar paralel indirilir. Varsayılan: 2 bölüm.") ve `1 bölüm / 2 bölüm / 3 bölüm / 4 bölüm / 6 bölüm /
  8 bölüm` chip'leri; altında "Etkin: aynı anda en fazla N bölüm indirilir." özeti. Divider'dan sonra mevcut "Dosya başına bağlantı
  (segmentli indirme)" bölümü (Kapalı 1 / 4 / 8 / 16) korunuyor. İki ayardan biri değişince ikisi birlikte kaydedilir.
- **Paralel indirme (`pump_downloads` / alan değişikliği):**
  - `download_active: Option<(String,String)>` + `download_active_cancel: Option<Arc<AtomicBool>>` yerine
    `download_active: HashMap<(String,String), Arc<AtomicBool>>` kullanılıyor. `DownloadDone` yalnız ilgili anahtarı siler.
  - `pump_downloads`: `limit = self.settings.download_concurrency.clamp(1, MAX)`; `while download_active.len() < limit` kuyruktan iş
    çekip her biri için ayrı `AtomicBool` cancel, `download_progress` (0,0) ve `thread::spawn(run_download_job(..., connections))`
    başlatır. İş bitince `poll_extensions` aktif kaydı siler, aynı karede yerine kuyruktan yeni bölüm başlar. Toplam kuyruk (İlk 5/10/
    Tüm bölümler) ayardan bağımsızdır; aynı anda çalışan iş sayısı ayardaki değerdir (2 varsayılan, 4 seçilirse 4).
  - `enqueue_chapter_download` ve `downloadable_chapter_indices` aktiflik kontrolü `download_active.contains_key(&key)` yapar;
    `cancel_downloads` tüm aktif bayrakları işaretleyip kuyruğu temizler; yeni `cancel_download(&key)` yalnız o bölümün bayrağını
    işaretler.
  - İndirilenler ekranı: `active_keys` alfabetik sıralanır; her aktif bölüm için ayrı ilerleme kartı çizilir. Karttaki "İptal" sadece o
    bölümü `cancel_key_request` → `cancel_download` ile iptal eder; kuyrukta iş varsa veya birden fazla aktif iş varsa "Sırada N bölüm
    var • aynı anda X / limit indiriliyor" satırı ve kuyruk varsa "Tümünü iptal et" düğmesi görünür. Boş durum kontrolü
    `active_keys.is_empty()` kullanır. Detaydaki satır durumları `download_progress` üzerinden her aktif bölüm için çalışmaya devam eder.
- **Doğrulama:** `test.cmd` **48/48** ✅ (yeni `settings` iddiaları dahil). Geçici offscreen test profili (`%TEMP%\mikeyomi-r8-profile`, eski
  `settings.tsv` kopyası): Ayarlar > İndirme'de "2 bölüm" seçili geldi (eski dosya uyumu), "4 bölüm" chip'ine tıklanınca dosyaya
  `download_concurrency=4` yazıldı ve özet "en fazla 4 bölüm" oldu; "Dosya başına bağlantı" 4 bağlantı seçimi korundu. Tembel detayında
  toplu indirme diyaloğu yalnız "İlk 5 bölüm (5)", "İlk 10 bölüm (10)", "Tüm bölümler (76)" gösterdi (2/4 kaldırıldı). Test profili ve
  süreçleri temizlendi; gerçek kullanıcı dosyalarına dokunulmadı.
- **Derleme:** `build.cmd` bu kez kök `mikeyomi.exe`'yi yazabildi (önceki `.new.exe` silindi): 8.905.216 bayt, 19.12.2026 15:37:28.
  `run.cmd` yine `mikeyomi.new.exe` varsa onu, yoksa `mikeyomi.exe`'yi açar.


### 0.12 Webtoon Hattı Cloudflare managed-challenge çözümü, toplu indirme onayı (19 Ara 2026, akşam)

- **Webtoon Hattı 403 nedeni:** Doğrudan `https://webtoonhatti.club/` isteği Cloudflare'den `403 Forbidden`, `Cf-Mitigated: challenge`,
  `cType: 'managed'` HTML ("Just a moment...") döndürüyor. Köprüdeki `bridge/suwayomi-src/eu/kanade/tachiyomi/network/interceptor/
  CloudflareInterceptor.java` Suwayomi/FlareSolverr yerine yalnız `chain.proceed` yapıyordu; bu yüzden extension'ın `getPopularManga`
  isteği `HttpException: HTTP error 403` ile bitiyordu.
- **Yeni çözücü (`mikeyomibridge.CloudflareChallengeSolver.java`):**
  - `CloudflareInterceptor.intercept`: yanıt başarısız ve 403/503/429 ise `cf-mitigated: challenge` veya Cloudflare gövdeli challenge
    kontrolü (`Just a moment`, `_cf_chl_opt`, `challenges.cloudflare.com`, `cf_chl_`) yapar. Normal yanıtlar olduğu gibi geçer; aynı
    istekte `ThreadLocal` yeniden deneme koruması vardır.
  - Çözücü, `RealBrowserCaptcha`'daki gizli tarayıcı yaklaşımını kullanır: makinedeki Chromium tabanlı tarayıcıyı (bu makinede Brave;
    Edge/Chrome/Chromium sırasıyla aranır, `MIKEYOMI_CAPTCHA_BROWSER` ile ezilebilir) geçici `mikeyomi-cf-browser-*` profiliyle,
    `--remote-debugging-port`, `--window-position=-2400,-2400`, `--window-size=640,520`, `--disable-backgrounding-occluded-windows`,
    `--disable-renderer-backgrounding`, `--disable-features=CalculateNativeWinOcclusion` bayraklarıyla offscreen başlatır; JNA
    `WS_EX_TOOLWINDOW` penceresini görev çubuğu/Alt-Tab dışına taşır. CDP WebSocket üzerinden `Runtime.evaluate` ile başlık/URL/
    challenge durumu, `Network.getAllCookies` ile çerezler okunur; challenge 7 sn sürerse Turnstile iframe'inin sol onay kutusuna CDP
    fare tıklaması denenir. Site yüklenince (`cf_clearance` veya challenge'sız yüklü sayfa) `navigator.userAgent` + tüm ilgili alan
    adı çerezleri döndürülür; tarayıcı ağacı ve geçici profil silinir. Çözüm `SOLVE_LOCK` ile serileştirilir.
  - `CloudflareInterceptor`, çerezleri `okhttp3.Cookie` olarak `KoinJavaComponent.get(NetworkHelper.class).getCookieStore().addAll(url,
    cookies)` ile kalıcı depoya yazar, `setUserAgent.invoke(ua)` ve `User-Agent` başlığıyla isteği yeniden dener. Aynı `NetworkHelper`
    istemcisini kullanan tüm Webtoon Hattı istekleri çerezi paylaşır.
  - Doğrulama: test profili (`%TEMP%\mikeyomi-r9-profile`) ile debug uygulamada Webtoon Hattı tıklandı; köprü günlüğü: 403 → solver
    başladı → `Bir dakika lütfen...` → 4885 ms'de challenge çözüldü (`cookies=1`, site başlığı) → `[cloudflare] retried ... -> HTTP 200`.
    Ekran görüntüsünde Önerilenler ızgarası (Martial Peak, Büyü İmparatoru, Tanrılığa Doğru, One Piece...) yüklendi. Test sonrası
    `mikeyomi-cf-browser-*` profili/kalan Brave süreci yoktu.
- **Toplu indirme onayı / tek bölüm davranışı:** Tek bölüm indirme simgesinin yalnız o bölümü kuyruğa aldığı test profilinde doğrulandı
  (Bölüm 73 tıklanınca yalnız `Tembel Hükümdarın Günceleri/Bölüm 73` staging'i oluştu: 158 sayfa, 14 dosya; başka bölüm yok). Toplu
  indirme diyaloğu (`İlk 5 / İlk 10 / Tüm bölümler`) artık seçimden sonra "İndirmeyi onayla" adımı gösterir: `Seçim: N bölüm. Bu N bölüm
  kuyruğa alınacak; aynı anda en fazla X bölüm indirilecek (Ayarlar > Aynı anda indirilecek bölüm sayısı).` + başlangıç ipucu; düğmeler
  Geri / Vazgeç / İndirmeyi başlat. Yeni durum alanı `batch_confirm: Option<(usize, Option<usize>)>`; detaydan çıkışta ve
  `selected_manga.is_none()` olunca temizlenir. Seçim listesi ayrıca "Aynı anda en fazla X bölüm indirilir (Ayarlar'dan değiştirilir)"
  satırını gösterir. Offscreen doğrulama: "İlk 5 bölüm (5)" tıklanınca onay kartı açıldı; Esc ile kapatıldı, indirme başlamadı.
- **Derleme:** `bridge\build_suwayomi.cmd` başarılı (CloudflareChallengeSolver*.class + CloudflareInterceptor.class 18:09:16). `test.cmd`
  **48/48** ✅. `build.cmd` release derledi; kullanıcının açık `mikeyomi.exe` süreci (PID 6600, başlangıç 17:58:56) kök dosyayı
  kilitlediği için yeni sürüm `mikeyomi.new.exe` (8.912.384 bayt, 19.12.2026 18:16:01) olarak yazıldı; `run.cmd` `.new.exe` varsa onu
  açar. Kullanıcı süreçlerine müdahale edilmedi; test profili ve geçici dosyalar silindi.


### 0.13 Webtoon Hattı "java.lang.IllegalStateException: Refresh the chapter list." düzeltmesi (19 Ara 2026, akşam)

- **Kök neden:** Webtoon Hattı'nın kullandığı yeni KeiSource/Madara tabanlı çoklu kaynak sınıfları (`keiyoushi.source.b.a`,
  `eu.kanade.tachiyomi.b.a.m`) bölüm başına `SChapter.memo` içinde `{"mangaPath": "/webtoon/gosu/"}` benzeri JSON saklar. Sayfa
  listesi istenirken `SChapter` tekrar iç modele çevrilirken `e.h()` içindeki `mangaPath` okunur; yoksa veya chapter URL '/' içeriyorsa
  `IllegalStateException("Refresh the chapter list.")` atılır. `SuwayomiMain.chaptersJson` yalnız ad/url/number/volume döndürüyor,
  `memo` alanını atıyordu; Rust da bölüm sayfası çağrılarında bu bilgiyi taşımıyordu. Gosu Bölüm 107/231 açılınca sayfa listesi hiç
  HTTP isteği yapmadan bu istisnayla düşüyordu (ekran görüntüsü: `java.lang.IllegalStateException: Refresh the chapter list.`).
- **Bridge düzeltmesi (`SuwayomiMain.java`):**
  - `chaptersJson`: her bölüm için `JsonObject memo = chapter.getMemo();` alınıp `"memo": <json>` olarak yanıta eklenir; ayrıca
    `CHAPTER_MEMO_CACHE` (LRU 4096, anahtar `jar#index#chapterUrl`) içine yazılır.
  - `pagesJson/fetchImageJson`: istekteki `memo` alanını alan yeni aşırı yüklemeler eklendi; `runServer` `pages` ve `fetch-image`
    komutları `field(request, "memo")` gönderir. `pagesOf(..., chapterMemo)`: memo boşsa `CHAPTER_MEMO_CACHE` yedeği kullanılır,
    `Json.Default.parseToJsonElement` ile `JsonObject`'e çevrilip `chapter.setMemo(...)` yapılır; `PAGE_CACHE` anahtarına memo eklenir.
    Eski CLI çağrıları boş memo ile eski imzaları kullanmaya devam eder.
- **Rust düzeltmesi:**
  - `ScriptChapter` (`script.rs`) ve `apk_bridge` JSON ayrıştırmasına `pub memo: String` eklendi; `chaptersJson` çıktısındaki `memo`
    nesnesi `Value::to_string()` ile taşınır (script bölümlerinde boş).
  - `ChapterUi.online_memo: String` (yerel/indirilen bölümlerde boş), `DownloadJob.chapter_memo: String`.
  - `online_pages(source, url, name, memo)`, `apk_bridge::pages(..., memo)`, `apk_bridge::fetch_image(..., memo)`; `open_chapter`
    (`PagesDone` sayfa listesi), `spawn_page_fetch` (Webtoon/okuyucu sayfa görseli), `enqueue_chapter_download` ve
    `run_download_job`/`fetch_page_image` (toplu/tek indirme) memo'yu köprüye geri gönderir. `main.rs` CLI çağrıları boş memo geçer.
    İndirilen CBZ yolunda memo korunur; sayfa listesi zaten `known_pages` ile gelirse kullanılmaz.
- **Doğrulama:** `bridge\build_suwayomi.cmd` başarılı; `test.cmd` **48/48** ✅. Geçici `mikeyomi-r10-profile` ile debug uygulamada
  Webtoon Hattı → arama "Gosu" → Gosu (232 bölüm) → Bölüm 231 - Final açıldı. Köprü günlüğü:
  `GET /webtoon/gosu/bolum-231-final/` → 200, `POST /wp-admin/admin-ajax.php` → 200, `GET https://c.woku.lol/.../1.jpg` → 200
  (369.693 bayt); okuyucu `1 / 9` ve kapak görselini gösterdi. Hata tamamen kalktı. Test profili/geçici dosyalar ve test süreçleri silindi.
- **Derleme:** Kullanıcının iki eski açık penceresi (PID 6600, 9488) de kök `mikeyomi.exe`'yi (r8, 15:37:28) çalıştırdığı için kök
  kilitliydi. `build.cmd` yeni `.latest.exe` yedeğiyle güncellendi; bu derlemede `mikeyomi.new.exe` yazılabildi: 8.915.456 bayt,
  19.12.2026 18:39:09. `run.cmd` sırasıyla `.latest.exe` → `.new.exe` → `mikeyomi.exe` açar. Kullanıcı eski pencereleri kapatıp
  `run.cmd` ile açınca memo düzeltmesi kalıcı olarak etkin olur; köprü sınıfları zaten güncel olduğundan eski pencere yeni worker'da
  `CHAPTER_MEMO_CACHE` yedeğiyle de çalışabilir.


### 0.14 Global kapak/thumbnail taraması ve düzeltmeleri (19 Ara 2026, akşam)

- **Kapsam:** Kurulu 16 APK eklentisinin tamamı izole `LOCALAPPDATA` profilleriyle `popular`, `latest`, `search` ve
  26 kapak URL'si köprü `fetch-url` üzerinden tarandı. Webtoon Hattı/Gosu memo düzeltmesi regresyona uğramadı.
- **Bulgu 1 — MangaDex kapakları (POWBlock):** `uploads.mangadex.org/covers/...` isteği 302 → `mangadex.org/edge/challenge`
  HTML "MangaDex - Browser verification..." (HTTP 200, `POWBlock`, `#results-inprogress`, `challenge-assets/challenge.js`)
  dönüyordu; eski `CloudflareInterceptor` yalnızca 403/503/429 Cloudflare'i algıladığı için kapak HTML olarak geliyordu.
  - `CloudflareInterceptor.isBrowserVerification(response)` (text/html yanıtlarda 64 KiB peek + POWBlock/başlık
    işaretleri) eklendi; `isChallenge` bunu da true döndürüyor.
  - `CloudflareChallengeSolver`: `pollPage` challenge işaretine `Browser verification` başlığı ve `#results-inprogress`
    eklendi; `findPageWebSocket` yönlendirme sonrası başka origin'e geçen hedef sekmeyi de bulacak şekilde yedek
    aday kullanıyor (uploads.mangadex.org → mangadex.org).
  - CLI doğrulaması: 2.839 ms'de çözüldü, 1 çerez kaydedildi, yeniden deneme HTTP 200 / `image/jpeg` 2.589.233 bayt.
    `popular` 20, MangaDex bölüm listesi 9, `pages` ve `fetch-image` (340.693 bayt) başarılı.
- **Bulgu 2 — Manga Bahçesi (mangaship) boş thumbnail'lar:** Site kart HTML'sinden `data-cover-id` kaldırılmış; eklenti
  (v1.6.2 güncel upstream) `Var15 = data-cover-id` null olduğu için tüm kartlarda thumbnail `""` döndürüyor.
  - Java (`SuwayomiMain`): `coverFromPage(source, pageUrl)` — kaynağın kendi client'ı + başlıklarıyla detay sayfasını
    alır, `meta[property=og:image]`, `twitter:image`, `image_src` ve yaygın kapak `img` seçicilerini Jsoup ile çözer
    (`resolveAssetUrl`). `chaptersJson` içinde `updatedThumbnail` boşsa bu yedek kullanılıyor; `mangaCoverJson` +
    server `"manga-cover"` ve CLI `manga-cover` eklendi.
  - Rust: `apk_bridge::manga_cover`; `gui.rs` katalog satırı için `result_cover` + `ExtMsg::ResultCover` + durum
    alanları `online_cover_resolved` / `online_cover_pending` / `online_cover_failed` (60 sn retry). Sonuç gelince
    `online_results`, `suggest_results`, `global_results`, `mangas`, `online_library` (kaydedilir) ve `history_meta`
    (kaydedilir) güncelleniyor. `online_results_grid` artık `source_idx` alıyor (global aramada bölümün kaynağı).
  - GUI doğrulaması (izole `mikeyomi-r17-profile`): katalogda 12/12 kapak yüklendi (21→33 thumb .img), Boruto detayı
    yazar/açıklama/kapak/119 bölüm gösterdi, Bölüm 119 açıldı (POST `/PartialView/SifreCoz` 200, `000.jpg` 517.382
    bayt, okuyucu 1/34).
- **Bulgu 3 — Göreli URL'ler / kapak dayanıklılığı:**
  - Java `absoluteAssetUrl`: `//` → `https:`, `http(s)`/`data:` korunur, `/...` ve göreli yollar kaynak `baseUrl`'ine
    göre çözülür; `mangasPageJson` + `chaptersJson` kapakları ile `pagesOf`/`imageRequestOf` kullanır.
  - Rust `apk_bridge::normalize_cover_url` (list/detay/manga_cover), `gui.rs` `manga_cover_key`/`url_cover` normalizasyonu;
    `script.rs` `resolve_url` ile script arama `url`/`thumbnail`, `chapters` `url`, `pages` görsel URL'leri taban URL'ye
    göre çözülür (test beklentisi güncellendi).
  - `fetch_remote_cover_bytes`: doğrudan HTTP yalnızca `image::guess_format` geçerliyse kabul; köprü yanıtı da görsel
    doğrulamasından geçiyor, hata mesajları ayrıntılı. `fetchUrlJson` `Accept: image/...` gönderiyor, 2xx dışı yanıtta
    URL origin'ini `Referer` yapıp bir kez yeniden deniyor; `fetch-url` CLI `ensureRuntime()` çağırıyor ve argüman
    kontrolü düzeltildi.
  - Kapak başarısızlığı artık kalıcı değil: `cover_failed` 20 sn sonra yeniden denenir ve `request_cover` kalan süre
    için `request_repaint_after` planlar; eksik detay kapağı 60 sn'de bir yeniden denenir.
- **Uygulama dışı bulgular:** Averis Fansub (`averisfansub.site`) alan adı süresi dolmuş; HTTPS el sıkışma `internal_error`,
  HTTP "Your domain is expired" — eklenti/domain sorunu. JuraTempest (`juratempe.st`) kapanmış; API yolları 200 HTML
  duyuru sayfası dönüyor. Holy Scans misafirlere `locked-cover.png` veriyor (giriş üyeliği gerektiren kapaklar; detay
  OG görseli de site logosu); 8Muses/Holy Scans `latest` desteklemiyor (UnsupportedOperationException).
- **Doğrulama:** `test.cmd` **48/48** ✅; `cargo check` temiz. `build.cmd` kök `mikeyomi.exe`'yi doğrudan yazdı
  (8.951.808 bayt, 19.12.2026 19:13:04; kullanıcı süreçleri kapalı olduğu için kilit yok, `.new.exe` kalmadı). Geçici
  profiller (`mikeyomi-r12-profile`, `mikeyomi-r17-profile`, `mikeyomi-scan-profiles`, `mikeyomi-r11-cli`), test uygulaması/Java
  süreçleri ve tarama sırasında artan gizli `mikeyomi-cf-browser-*` Brave süreç/klasörü temizlendi. Gerçek kullanıcı
  `%LOCALAPPDATA%\mikeyomi` verilerine yazılmadı.


### 0.15 Arayüz dil ayarı: Türkçe / English (19 Ara 2026)

- **Ayar:** `settings.rs` içine `UiLanguage { Turkish, English }` eklendi; `AppSettings.language` varsayılan `Turkish`.
  `settings.tsv` içinde `language=tr` / `language=en` olarak yazılır (`from_text` `tr/tr-tr/turkish/türkçe` ve
  `en/en-us/en-gb/english` değerlerini kabul eder; bilinmeyen/eksik değer Türkçe'ye düşer). Mevcut kullanıcı ayar dosyası
  dil alanı içermediği için Türkçe açılmaya devam eder.
- **Çeviri altyapısı (`src/i18n.rs`):** `ACTIVE_LANGUAGE` atomik durumu, `set_language`, `current_language`, `t(key)` ve
  `translate(lang, key)`; 390'dan fazla anahtarlık Türkçe → İngilizce tablo. Biçimli metinler için `trf!("TR {x}", "EN {x}", ...)`
  makrosu (iki dil sabit format şablonu; `{isim}` yakalamaları ve konumsal argümanlar korunur). `lib.rs`'e `pub mod i18n;`
  eklendi; `ReaderApp::new` ayarı yükleyip `set_language` çağırır.
- **Ayarlar ekranı:** Görünüm kartının altına "Dil / Language" bölümü eklendi: "Arayüz dili / Interface language" başlığı,
  açıklama ve `Türkçe` / `English` çipleri. Seçim değişince `self.settings.language` güncellenir, `i18n::set_language`
  çağrılır, `settings.save()` yazılır ve `ctx.request_repaint()` ile ekran anında yeni dile geçer. `UiLanguage::native_name`
  seçenek etiketlerini her zaman kendi dilinde gösterir ("Türkçe"/"English").
- **Çevrilen yüzeyler:** `gui.rs` (ana sekmeler, Kütüphane/Güncellemeler/Geçmiş, Göz At/kaynak sayfaları, arama, toplu indirme
  onayı/silme onayları, indirme & uzantı ekranları, okuyucu üst/alt çubukları, Ayarlar/Hakkında, boş durumlar, hata/uyarı
  metinleri, göreli zaman, 70+ dil adı), `settings.rs` (`BindAction` etiket/ipuçları, `key_label` "Boşluk" → "Space"),
  `captcha.rs` ("Doğrulama gerekli", hazırlanıyor, iptal), `downloads.rs` ve `download_manager.rs` hata mesajları (CBZ,
  staging, parça, Range, ağ hataları). İç etiketler `"İndirilenler"` / `"Yerel kaynak"` karşılaştırma ve kalıcılık için
  Türkçe kalmaya devam eder; `display_source_label()` yalnızca gösterimde çevirir. `language_display_name` çıktıları
  çevrilir (sıralama İngilizce'de İngilizce adlara göre yapılır).
- **Testler:** `settings.rs` mevcut roundtrip testine `language=en` kalıcılığı, `language=EN`, bilinmeyen değer ve eski
  dosya varsayılanı kontrolleri eklendi; `i18n.rs` tablo testi (`Ayarlar` → `Settings`, bilinmeyen anahtar korunur, biçimli
  metin). `test.cmd` **49/49** ✅.
- **GUI doğrulaması (izole `mikeyomi-i18n-profile`, gerçek veriler kopyalandı; gerçek `%LOCALAPPDATA%` değişmedi):** Türkçe
  açılış; Ayarlar > Dil bölümünde `Türkçe` seçili; `English` tıklanınca tüm ekran anında İngilizce ve `settings.tsv`'ye
  `language=en` yazıldı; uygulama yeniden başlatıldığında İngilizce açıldı. Kütüphane ("Sort: Alphabetical"), Güncellemeler
  ("No updates"), Geçmiş ("Page 3/38 • 17 min ago • continue"), Göz At ("Search across all sources", kaynak listesi),
  Webtoon Hattı ("Popular / Latest updates"), Manga detayı ("Author", "3842 chapters", "Start reading", "Add to library"),
  okuyucu ("Previous chapter / Left → Right / Right → Left / Webtoon / Fit (F) / Next chapter", 1/73), More, Settings,
  Extensions ("Add repository", "Install script", "Search extensions..."), Downloads ve About ekranları İngilizce
  doğrulandı. İlk kontrolde gözden kaçan "Alfabetik" anahtarı "Alphabetical" olarak eklendi. Test profili/süreçleri temizlendi.


### 0.16 Güncelleme takibi, rozetler ve kalıcı tercihler (20 Ara 2026)

- **Veri modeli (`gui.rs` `LibraryManga`):** `chapter_count` yanına `latest_chapter_seen` (kullanıcının gördüğü son bölüm /
  bekleyen güncellemelerin çıpası) ve `new_chapters: Vec<String>` eklendi. `library.tsv` satırı 10 sütuna genişletildi
  (`...<count>\t<latest_seen>\t<new1>\x1f<new2>...`); 8 sütunlu eski satırlar eksik alanları boş yükler. `save_online_library`
  yeni alanları temizleyip yazar. `add_to_library` bölüm listesi yüklüyse çıpayı en son bölüm adına ayarlar; indirilen-only
  kayıtlar ve çevrimdışı kayıtlar boş çıpa ile başlar.
- **Karşılaştırma (`apply_update_listing`):** Taze bölüm adları (ChapterRecognition ile eskiden yeniye sıralı) çıpa ile
  karşılaştırılır: çıpa bulunursa sonrasındaki tüm bölümler yeni; bulunamazsa ve toplam arttıysa `total - chapter_count`
  farkı son bölümler olarak alınır; çıpa yoksa (eski kayıt) yalnız sayı farkı kullanılır ve çıpa yeni bölümlerden önceki
  bölüme >= 0. Çıpa bulunup sonrasında bölüm kalmazsa bekleyen güncellemeler temizlenir; kullanıcı görmeden önce gelen
  ek bölümler mevcut bekleyen listeyi büyütür. Birim testi `update_listing_tracks_new_chapters_and_legacy_entries` bu
  senaryoları ve `ordered_chapter_names` sıralamasını doğrular.
- **Denetim akışı:** `ExtMsg::UpdatesProgress { done, total }`, `ExtMsg::UpdatesDone { results: Vec<UpdateCheck> }`,
  `UpdateCheck { name, source_id, online_url, result: Result<Vec<String>, String> }`. `start_updates_check` çevrimiçi
  kütüphane kayıtlarını kaynaklarıyla eşler; kaynağı yüklü olmayanlar hata listesine düşer; kalanlar tek arka plan iş
  parçacığında sırayla `online_chapters` + `ordered_chapter_names` ile taranır. `UpdatesDone` `apply_update_listing`
  uygular, `updates_last_checked` ayarlar ve gerekirse `library.tsv` yazar. Sekmeye ilk girişte otomatik denetim
  (`updates_auto_started`), üstteki yenile düğmesi ve boş durumdaki "Kaynakları denetle" ile tekrar denenebilir; hata
  özeti ilk 3 kaynak için gösterilir.
- **Güncellemeler ekranı:** Üstte "Son denetim: ..." / "Kaynaklar denetleniyor... (x/y)"; yeni bölümü olanlar
  `updates_scroll` listesinde kapak (kütüphane `cover_texture` veya `url_cover`), başlık, "N yeni" rozeti, en yeni 2
  bölüm adı (+kalan sayısı) ve "Toplam N bölüm" ile listelenir. "Tüm güncellemeleri okundu say" her kaydın çıpasını
  bekleyen son bölüme taşıyıp `new_chapters`'ı temizler. Satıra tıklayınca `mangas[idx].chapters = None` yapılıp
  `open_manga` çağrılır; bu da çıpayı güncelleyen `ChaptersDone` akışını tetikler. `open_manga` ayrıca bekleyen
  güncellemesi olan kütüphane kaydında bölüm listesini otomatik tazeler. `ChaptersDone` başarılı olunca `chapter_count`,
  `latest_chapter_seen` güncellenir ve `new_chapters` temizlenir.
- **Rozetler:** `manga_grid` kütüphane kartında sol üstte `pal.primary` "+N yeni / +N new" rozeti; `bottom_nav_ui`
  Güncellemeler sekmesinde `pending_update_count()` toplamı için `pal.error`/`on_error` sayı rozeti (99+ sınırı).
  `new_chapters_label` / `chapters_total_label` İngilizce tekil/çoğul ("1 new chapter", "1 chapter total") biçimlerini
  düzgün seçer; TR/EN yeni anahtarlar `i18n.rs` tablosuna eklendi (404 anahtar).
- **Tercih kalıcılığı (`settings.rs`):** `AppSettings` alanları: `dark_theme` (varsayılan true), `show_nsfw` (true),
  `reader_mode: ReaderModeSetting { Ltr, Rtl, Webtoon }` (Ltr), `fit_width` (false),
  `library_sort: LibrarySortSetting { Alphabetical, Chapters, Recent }` (Alphabetical). `settings.tsv` yazımı
  `theme=dark|light`, `show_nsfw=1|0`, `reader_mode=ltr|rtl|webtoon`, `fit_width=1|0`,
  `library_sort=alphabetical|chapters|recent`; ayrıştırma büyük/küçük harf duyarsız ve bilinmeyen değerlerde varsayılana düşer.
  `ReaderApp::new` ayarları ilk paletten önce yükler (`saved_dark` açık/koyu palet, `saved_nsfw`, `saved_mode`,
  `saved_fit`, `saved_sort`). Ayarlar ekranındaki tema/NSFW değişiklikleri, `set_reading_mode`, iki `fit_width` toggle'ı
  ve kitaplık sıralama döngüsü anında `settings.save()` çağırır. `settings::tests` yeni alanların roundtrip, eski dosya
  varsayılanları ve hatalı değer davranışını kapsar.
- **Doğrulama:** `cargo check` temiz; `test.cmd` **50/50** ✅. İzole `mikeyomi-upd-profile` gerçek kitaplık kopyasının
  `chapter_count` değeri 75'e çekilerek açıldı: Güncellemeler sekmesine giriş otomatik denetimi başlattı; Gölge Bahçesi
  API'sinden 76 bölüm alındı; ekranda "1 new chapter", "Bölüm 76", "76 chapters total", `+1 new` kart rozeti ve alt
  menüde `1` rozeti görüldü. Kütüphaneden manga açılınca bölüm listesi tazelendi (`76 chapters`), `library.tsv`
  `count=76, seen=Bölüm 76, new=""` olarak yazıldı. Ayarlar'dan açık tema seçilince `settings.tsv` `theme=light`
  (ve `language=en`, `library_sort=alphabetical` vb.) yazıldı; uygulama yeniden başlatıldığında açık tema ve
  Güncellemeler'de otomatik denetim sonrası "No updates" doğrulandı (çıpa sayesinde tekrar bayrak oluşmadı). Test profili,
  uygulama/Java süreçleri temizlendi; gerçek `%LOCALAPPDATA%\mikeyomi` dosyalarına yazılmadı. Release kök `mikeyomi.exe`
  dosyasına yazıldı (9.080.832 bayt, 20.12.2026 03:05:21).


### 0.17 Görsel arayüz iyileştirmeleri (20 Ara 2026)

- **Ambient arka plan (`ui_theme::paint_ambient_background`):** `CentralPanel` içeriği çizilmeden önce tüm alana
  `pal.surface` tabanı + 4 köşeli renkli mesh gradyan (üstte primary, altta tertiary, koyu temada %6.5/%4.5, açık temada
  %4/%2.8) çiziliyor. İlk denemedeki büyük yarı saydam daireler sert kenarlı ve fazla görünür olduğu için kaldırıldı;
  son sürüm yumuşak geçişli. Okuyucu merkezi bilinçli olarak koyu düz renkte bırakıldı.
- **Yuvarlatılmış kapaklar + gölge (`ui_theme::paint_cover`):** İmza `pal: &Palette` alacak şekilde güncellendi
  (5 çağrı: kütüphane kartı, detay kapağı, güncelleme satırı, geçmiş satırı, katalog kartı). Önce 3 katmanlı yumuşak
  siyah gölge (`rect.expand(spread).translate(0, dy)`), arka plan dolgusu, gerçek görsel için
  `egui::Image::new(texture).rounding(radius).fit_to_exact_size(rect.size()).paint_at(ui, rect)` ve ince açık/koyu kenar
  çizgisi çiziliyor. Önceden gerçek kapaklar kare köşeliydi; artık tüm kapaklar yuvarlatılmış.
- **Detay hero gradyanı:** `dominant_cover_tint(width, height, rgba)` örtü/neredeyse siyah/beyaz pikselleri atlayarak
  en fazla ~2048 örnekten ortalama renk çıkarır ve doygunluğu 1.28x artırır. `CoverLoaded` başarılı olduğunda
  `cover_tints` haritasına yazılır, kapak önbelleğinden çıkarılan eski kayıtla birlikte silinir. `manga_cover_tint`
  detay ekranında `paint_hero_backdrop` için tint sağlar; fonksiyon sol üstte renkli, sağ/alt tarafta tamamen şeffaf
  (alpha 0) bir mesh gradyan çizer; böylece uzun açıklamaların ortasında kesik/çizgi oluşmaz. Hero alanı 360 px yüksekliğinde.
- **Kartlar / girişler / chipler:**
  - `more_item`: ikonlar 40x40 `surface_high` (hover'da `secondary_container`) yuvarlak kutucuk içinde `pal.primary`
    renkle; başlık metni 6 px sağa kaydı; chevron hover'da primary.
  - More başlık kartı ve `settings_card`: `surface_low` yerine `surface_container`, 18-22 px köşe ve ince
    `outline_variant` konturu (koyu temada belirginlik arttı).
  - `search_field`: koyu temada `surface_high`, açık temada `surface_container` dolgu; odakta 1.5 px primary, hover'da
    yarı saydam primary, normalde `outline_variant` kontur. `rounded_input` aynı dolgu + kontur mantığını kullanır.
  - `chip`: seçili chip'e ince primary kontur ve hover'da hafif renk karışımı eklendi.
- **Çizgiler / gezinme / okuyucu:** `paint_hairline` yardımcı çizgisi `screen_top_bar` altına, alt gezinme çubuğu üstüne,
  okuyucu üst panosu altına ve alt panosu üstüne çiziliyor. Seçili alt sekme pill'i çevresinde 3 px genişletilmiş
  düşük alfalı primary halo var. `reader_top_bar_ui` sayfa göstergesini (`1 / 73` veya webtoon sayfa sayısı) 28 px
  yüksek, `surface_high` dolgulu, konturlu yuvarlak kapsül içine aldı.
- **Boş durumlar (`empty_state`):** 132 px alan içinde dış primary-alpha halka (r=64), iç `surface_high` daire (r=53)
  ve `outline_variant` ince çember; ikon artık `pal.on_surface_variant` yerine `pal.primary`; alt metin sarılıyor.
- **Doğrulama:** `cargo check` temiz; `test.cmd` **51/51** ✅ (`cover_tint_ignores_transparent_white_and_black_pixels`
  testi eklendi). İzole `mikeyomi-vis-profile` ile koyu temada Kütüphane, More, Settings, Downloads boş durumu ve detay
  hero gradyanı; açık temada Kütüphane ve detay görsel olarak kontrol edildi. Test profili ve süreçleri temizlendi;
  gerçek `%LOCALAPPDATA%\mikeyomi` verilerine yazılmadı. Release kök `mikeyomi.exe` dosyasına yazıldı
  (9.104.384 bayt, 20.12.2026 03:44:27).


### 0.18 Uzantı ikonları (20 Ara 2026)

- **Veri akışı:** `ExtensionsFetched` başarılı olduğunda katalogdaki her `AvailableExtension.icon_url` değeri
  `extension_icon_urls: HashMap<pkg, url>` haritasına yazılır (`apk_bridge::normalize_cover_url` ile). İkon istekleri
  yalnızca görünen satırlar için yapılır.
- **Yükleme/önbellek:** `ReaderApp::extension_icon_texture(ctx, pkg, icon_url)` önce GPU dokusuna bakar; yoksa arka plan
  iş parçacığı başlatır. İş parçacığı önce `%LOCALAPPDATA%\mikeyomi\icons\<fnv1a64(pkg)>.img` dosyasını dener
  (`extension_icon_cache_path`); yoksa `fetch_remote_cover_bytes(url)` ile indirir (doğrudan HTTP → köprü yedeği),
  `decode_icon_bitmap` ile en fazla 128 px'e küçültür (aspect ve alfa korunur, `CoverBitmap` yeniden kullanılır) ve
  ham baytları diske yazar. Sonuç `ExtMsg::ExtensionIconLoaded { pkg, result }` ile UI'ya döner; başarıda
  `extension_icon_textures` + `extension_icon_order` (en fazla 160 doku), hatada `extension_icon_failed` (60 sn retry,
  `request_repaint_after` planlanır) güncellenir. PNG/JPEG/WebP/GIF `image` ile çözülür.
- **Görünüm (`ui_theme::paint_extension_icon`):** 44×44 yuvarlatılmış (r≈11.5) kare, ince gölge + kenar çizgisi; gerçek
  ikon `egui::Image` rounding ile çizilir, yüklenmemiş/URL'siz durumda `surface_high`/`surface_container` dolgu üzerinde
  `Icon::Extension` puzzle simgesi görünür.
- **Ekranlar:**
  - `browse_sources_screen`: `SourceRow` alanlarına `pkg: Option<String>` ve `icon_url: Option<String>` eklendi
    (`OnlineSourceKind::Apk { pkg, .. }` üzerinden); APK kaynak satırında eski dil dairesi yerine
    `self.extension_icon_texture` + `paint_extension_icon` kullanılıyor. Script kaynakları eski dil rozetini koruyor.
  - `catalog_ui` artık `&mut self` + `ctx` alıyor; ödünç çakışmasını önlemek için satırlar sahipli `CatalogRow`
    (pkg, ad, sürüm, özet, icon_url, yüklü sürüm) olarak kopyalanıyor, kurulum/güncelleme tıklaması pkg üzerinden
    `catalogs` içinde aranıp `AvailableExtension` klonlanıyor. Katalog satırına 44×44 ikon + 10 px boşluk eklendi;
    metin/rozet düzeni korunuyor.
- **Test:** `extension_icon_decoder_caps_size_and_keeps_alpha` (256×128 → ≤128 px, alfa korunur, küçük ikon boyutu
  korunur, cache yolları farklı). `test.cmd` **52/52** ✅.
- **GUI doğrulaması:** İzole `mikeyomi-icon-profile` (gerçek veri kopyası, boş `icons` klasörü) ile açıldı: Göz At kaynak
  listesinde MangaDex (TR) logosu, Gölge Bahçesi mor amblemi, Webtoon Hattı ve TrManga ikonları görüldü; 17 kurulu
  eklentinin ikonu önbelleğe yazıldı. Uzantı ekranında katalog satırlarındaki 108Read, 11toon, 1668Manga, 177Manhua,
  18 Porn Comic ikonları yüklendi (toplam 24 `.img`). Koyu temada ekran görüntüleriyle kontrol edildi; profil,
  uygulama ve Java süreçleri temizlendi, gerçek `%LOCALAPPDATA%\mikeyomi` verilerine yazılmadı. Release kök
  `mikeyomi.exe` (9.127.936 bayt, 20.12.2026 04:06:20).


### 0.19 Browse/Extensions sadeleştirmeleri ve deposuz ikon çıkarımı (20 Ara 2026)

- **Browse:** `browse_sources_screen` dil seçici satırındaki `Eklenti ekle` tonal düğmesi ve `lang_open_clicked`
  mantığı kaldırıldı; kapsam ipucu (`Tüm kaynaklarda arama` / dil adı) dil seçicinin sağında düz metin olarak duruyor.
  Üst çubuktaki `Icon::Extension` düğmesi korunuyor, tooltip metni `Uzantıları yönet / Manage extensions` oldu
  (`tr_dict.py` + `i18n.rs` güncellendi).
- **Extensions boş varsayılan:** `extensions_left_ui` içindeki `Keiyoushi ekle` düğmesi kaldırıldı; boş mesaj
  `Henüz depo yok. Aşağıdan bir depo URL'si ekleyin. / No repositories yet. Add a repository URL below.` oldu. Yeni
  profilde `repos.tsv` yoksa ekran tamamen boş gelir. Kullanıcının mevcut `%LOCALAPPDATA%\mikeyomi\repos.tsv` dosyasındaki
  tek Keiyoushi kaydı boşaltıldı (kurulu eklentiler ve kaynaklar korunur; depo URL ile yeniden eklenebilir).
- **Script bölümü kaldırıldı:** `extensions_left_ui` yalnızca depolar bölümü + depo ekleme kartını döndürüyor
  (`(Option<String>, Option<String>)`); Script uzantıları başlığı/listesi/kurulum kutusu/kaldırma ve Yenile düğmeleri
  silindi. Kullanılmayan `script_install_path`, `script_installing`, `ExtMsg::ScriptInstalled`, handler kolu ve
  `install_script_from` da temizlendi; `script` motoru, `script_exts` yüklemesi, CLI komutları ve varsa script
  kaynaklarının Göz At listesinde görünmesi korunuyor.
- **Deposuz ikon çıkarımı:** `installed_extension_icon_bytes(pkg)` kurulu `<pkg>.apk` / `<pkg>.jar` zip'ini açar,
  `res/` altındaki png/webp/jpg girdilerinden en büyüğünü (192×192 launcher ikonu) seçip baytlarını döndürür.
  `extension_icon_texture` artık URL yoksa erken dönmüyor; arka plan iş parçacığı sırayla disk önbelleği → kurulu paket
  ikonu → katalog `iconUrl` (`fetch_remote_cover_bytes`) kaynaklarını deniyor. Böylece Keiyoushi deposu kaldırılsa bile
  Göz At'taki APK kaynakları gerçek ikonlarını gösteriyor; katalogdan yüklenmemiş uzantılar için uzak `iconUrl` kullanılıyor.
- **Doğrulama:** `cargo check` temiz; `test.cmd` **52/52** ✅. İzole boş depo profilinde (`repos.tsv` yok, `icons` boş)
  Göz At açıldı: üst çubukta tek uzantı yönetim simgesi, satırda ekleme düğmesi yok, 78 kaynak listelendi ve
  MangaDex/Gölge Bahçesi/Webtoon Hattı/TrManga ikonları yerel paketlerden çıkarılıp önbelleğe yazıldı (31 ikon dosyası).
  Extensions ekranında sol tarafta yalnız "Repositories / No repositories yet... / URL / Add repository", sağ tarafta
  "0 extensions • 17 installed / Add a repository first to browse the catalog." görüldü; script bölümü yoktu. Test profili
  ve süreçleri temizlendi. Kullanıcının kök `mikeyomi.exe` süreci (PID 14268, 04:07:06) çalıştığından yeni release
  `build.cmd` tarafından `mikeyomi.new.exe` olarak yazıldı (9.107.456 bayt, 20.12.2026 04:15:11); `run.cmd` önce `.new.exe` açar.

---

## 1. Kısa özet

`mikeyomi-main/` altındaki **Mikeyomi** (Android manga okuyucu, Kotlin) kaynak kodunun PC (Windows) karşılığı olarak
`mikeyomi/` adında yeni, bağımsız bir Rust projesi yazıldı. Orijinal kaynağa dokunulmadı; referans olarak duruyor.

Çalışan özellikler:

1. **Yerel kütüphane okuyucu (masaüstü penceresi, egui/eframe):** `library/<Manga>/<Bölüm klasörü veya .cbz/.zip>` yapısını
   tarar, bölüm/cilt numaralarını Mikeyomi'un `ChapterRecognition` mantığıyla isimlerden çıkarır, sayfaları doğal sırayla
   listeler, resimleri gösterir, klavye/fare ile gezinir, ilerlemeyi kaydeder.
2. **Eklenti repoları (Mikeyomi uyumlu):** v2 `index.json`, legacy `repo.json` (+`index_v2` yönlendirmesi) ve legacy
   `index.min.json` okunur; `.pb` (protobuf) URL'si verilirse aynı repodaki `index.json`'a düşülür; GitHub `/raw/`
   URL'leri `raw.githubusercontent.com`'a çevrilir. Keiyoushi repo'su canlı test edildi (1734 eklenti).
3. **Native script eklentileri (Rhai):** `extension.json` + `main.rhai` (`search`, `chapters`, `pages`); klasör, zip veya
   URL'den kurulum; `examples/mangadex` canlı çalışıyor.
4. **Keiyoushi APK/JAR eklentileri (gömülü JVM köprüsü):** Repodan APK ile birlikte aynı eklentinin düz JVM sınıflarından
   oluşan `jarUrl` artifact'i indirilir ve uygulamayla gelen JRE 21 + Java shim (`bridge/`) üzerinde **gerçek Keiyoushi
   eklentisi çalıştırılır**. MangaDex 1.6.7 eklentisiyle canlı doğrulandı: 62 kaynak listelendi, arama 20 sonuç, 763+ bölüm,
   onlarca sayfa. Sayfa görselleri eklentinin kendi `imageRequest(page)` isteğiyle (kaynak client'ı, mirror seçimi,
   header/cookie) indirilir (`fetch-image`). Kullanıcının ayrıca Java kurması gerekmez.
5. **GUI:** Sol panelde `Library | Extensions`; Library altında `Local | Online`. Online'da script ve APK kaynakları
   (`MangaDex [APK]` gibi) listelenir; arama → sonuç → bölüm → sayfa indirme/okuma aynı okuyucuda çalışır. Bu akış
   hem APK hem script kaynağıyla uçtan uca doğrulandı (bkz. §5).
6. **Kalıcı JVM worker (JSON-RPC):** `mikeyomibridge.Main --server` tek süreç olarak stdin/stdout üzerinden satır bazlı JSON
   konuşur; jar başına `URLClassLoader`/kaynak önbelleği ve bölüm başına sayfa listesi önbelleği vardır. JVM her çağrıda
   yeniden başlamaz (ilk APK çağrısında ~0.3 sn başlar); worker ölürse Rust bir sonraki çağrıda şeffafça yenisini başlatır.
7. **Gömülü Suwayomi runtime'ı (aktif worker: `mikeyomibridge.SuwayomiMain`):** 19 Ara 2026 akşamı Suwayomi-Server
   v2.4.2373 jar'ının içindeki **AndroidCompat + `eu.kanade.tachiyomi.source` API'si** kendi worker JVM'imize gömüldü;
   Suwayomi sunucusu, web arayüzü ya da başka bir uygulama **başlatılmaz** (yalnız bizim görünmez worker sürecimiz).
   `SuwayomiMain --server` aynı JSON-RPC protokolünü konuşur; Koin + AndroidCompat'i süreç içinde başlatır, eklentileri
   `ChildFirstURLClassLoader` + `AndroidManifestParser` (`tachiyomi.extension.class/factory`, yoksa
   `keiyoushi.source.Generated`) ile yükler, `Source`/`SourceFactory` ayrımını Suwayomi gibi yapar. MangaDex 1.6.7 ve
   eski tip tek kaynaklı Gölge Bahçesi 1.6.4 bu runtime'da çalışır (arama + bölümler + MangaDex görselleri). Eski
   elle yazılmış shim (`bridge/classes` + `bridge/libs` + `Main.java`) runtime dosyaları yoksa yedek olarak durur.

---

## 2. Klasör yapısı

```
mikeyomi/
├─ Cargo.toml / Cargo.lock        # crate: mikeyomi (bin + lib) — bağımlılıklar
├─ mikeyomi.exe                   # derlenmiş release binary (Windows x64; 19 Ara 2026 MSVC toolchain ile derlendi)
├─ build.cmd / test.cmd / run.cmd # derleme / test / GUI başlatma kısayolları
├─ README.md                      # kullanım + özellik özeti
├─ DEVAM.md                       # bu dosya
├─ library/                       # örnek kütüphane (Test Manga, The Gamer)
├─ examples/mangadex/             # örnek Rhai script eklentisi (MangaDex API)
├─ src/
│  ├─ main.rs                     # CLI: open/serve yok; library, chapters, pages, export, identify, missing, ext ...
│  ├─ lib.rs                      # modüller: apk_bridge, chapter_recognition, extensions, gui, local, script
│  ├─ chapter_recognition.rs      # ChapterRecognition.kt + MissingChapters.kt portu (+ Kotlin testlerinin tamamı)
│  ├─ local.rs                    # LocalSource, Format/Archive, Directory/ArchivePageLoader, ImageUtil portları
│  ├─ extensions.rs               # ExtensionStoreService + Network* modelleri + repo/indirme/kurulum yönetimi
│  ├─ script.rs                   # Rhai tabanlı native script eklenti motoru + storage + şablon
│  ├─ apk_bridge.rs               # Rust tarafı: kalıcı Java worker'ını (Main --server) yönetir, JSON sonuçlarını ayrıştırır
│  └─ gui.rs                      # egui/eframe masaüstü uygulaması (tüm arayüz + online akış + ilerleme)
└─ bridge/                        # APK/JAR eklentilerini çalıştıran JVM köprüsü
   ├─ jre/                        # gömülü JRE 21 (BellSoft Liberica 21.0.5, ~175 MB)
   ├─ libs/                       # Kotlin/OkHttp/kotlinx/jsoup vb. jar'lar (aşağıda liste)
   ├─ src/                        # Java kaynakları (shim + worker)
   ├─ classes/                    # derlenmiş .class dosyaları (çalışan hali)
   ├─ ecj.jar                     # Eclipse Java derleyicisi (yeniden derlemek için)
   ├─ build_bridge.cmd            # eski shim: src → classes derleme betiği
   ├─ suwayomi/                   # GÖMÜLÜ SUWAYOMI RUNTIME: Suwayomi-Server-v2.4.2373.jar (183 MB) + libs/xmlpull-1.1.3.4a.jar
   ├─ suwayomi-src/               # yeni worker (mikeyomibridge/SuwayomiMain.java, InlineMainDispatcherFactory.java),
   │                              #   CloudflareInterceptor shadow'u + AndroidCompat master'dan alınan shadow kaynaklar
   ├─ suwayomi-classes/           # derlenmiş yeni worker + shadow sınıflar + META-INF/services/MainDispatcherFactory
   └─ build_suwayomi.cmd          # suwayomi-src → suwayomi-classes derleme betiği (suwayomi-sources.txt üretir)
```

### bridge/src içeriği (Java shim + worker)

- `mikeyomibridge/Main.java` — worker: tek seferlik `Main <list|search|chapters|pages|fetch-image> <jar> ...` (JSON yazdırır;
  sonunda `System.exit(0)` ile OkHttp'nin non-daemon iş parçacıklarının JVM'i ~60 sn tutmasını engeller) ve kalıcı
  `Main --server` modu (stdin'den satır başına `{"id":N,"cmd":"...",...}`, stdout'a `{"id":N,"ok":true,"result":...}` veya
  `{"id":N,"ok":false,"error":"..."}`; komutlar: `ping`, `list`, `search`, `chapters`, `pages`, `fetch-image`, `shutdown`).
  Jar/kaynak önbelleği (`JAR_CACHE`; jar değişince yeniden yükler), bölüm sayfa önbelleği (`PAGE_CACHE`, son 24 bölüm),
  `fetch-image` (sayfanın `imageRequest(page)` isteğini kaynağın client'ıyla çalıştırıp byte'ları `outFile`'a yazar).
- `mikeyomibridge/BridgeInjekt.java`, `JsonHolder.java` — Injekt bağlamaları (Application/Context, NetworkHelper,
  OkHttpClient, SharedPreferences, kotlinx Json).
- `eu/kanade/tachiyomi/source/...` — Mikeyomi `source-api`'nin Java karşılığı:
  `online/HttpSource` (headers$delegate hilesi, getNetwork/getName/getLang/getBaseUrl/getId, `getClient()`, varsayılan `imageRequest(Page)`),
  `model/Filter` (+Header, Separator, Select, Text, CheckBox, TriState, Group, Sort, Sort.Selection),
  `model/FilterList`, `MangasPage`, `Page`, `SChapter` (+Companion, Thumbnail, Stats, ContentAccess), `SChapterImpl`,
  `SManga` (+Companion, Rating, ExternalLink, ExtraInfo, Stats, ContentRating, ReadingMode, Tracker), `SMangaImpl`,
  `SMangaUpdate`, `UpdateStrategy`; `ConfigurableSource`, `SourceFactory`.
- `eu/kanade/tachiyomi/network/NetworkHelper` (paylaşımlı OkHttpClient + çerez kavanozu), `HttpException`,
  `ProgressListener`, `interceptor/{CloudflareInterceptor, UncaughtExceptionInterceptor, UserAgentInterceptor}`
  — TachiyomiX bunların varlığını sınıf adıyla kontrol ediyor. `NetworkHelper` ayrıca: `MIKEYOMI_BRIDGE_DEBUG=1` iken
  her HTTP isteğini/yanıtını (metot, URL, durum, header, gövde özeti) stderr'e loglar ve 403 + `{"challenge":true,
  "provider":"turnstile"}` yanıtını (eski TachiyomiX eklentilerinin WebView captcha'sı) net bir `IOException` mesajına
  çevirir ("Cloudflare Turnstile dogrulamasi gerekiyor (sitekey: ...); WebView desteklenmiyor").
- `eu/kanade/tachiyomi/AppInfo` — sürüm adı.
- `android/...` ve `androidx/preference/...` — minimal Android/AndroidX stub'ları (Application, Context,
  SharedPreferences, Intent, Uri, Build.VERSION, LocaleList, SystemClock, Bundle, PreferenceManager, TextWatcher,
  Editable, Log, View, EditText, Button, ActivityNotFoundException; Preference, PreferenceScreen, EditTextPreference,
  ListPreference, MultiSelectListPreference, SwitchPreferenceCompat). Eski tip eklentiler için eklenenler:
  `android.util.Base64` (Android imzası: decode/encode/encodeToString + DEFAULT/NO_PADDING/NO_WRAP/CRLF/URL_SAFE),
  `android.content.ContextWrapper` ve gerçek Android hiyerarşisi (`Application` ve `Activity` artık `ContextWrapper`
  üzerinden `Context`'tir — eski TachiyomiX `Activity`'yi `ContextWrapper` bekleyen bytecode'a atar).
- `uy/kohesive/injekt/...` — InjektKt.getInjekt(), InjektFactory/InjektScope, FullTypeReference.

### bridge/libs (sürümler)

kotlin-stdlib 2.4.0 · kotlinx-coroutines-core-jvm 1.10.2 · kotlinx-serialization-{core,json,json-okio,protobuf}-jvm **1.13.0**
(1.7.3 ile `GeneratedSerializer.typeParametersSerializers` AbstractMethodError verdi, bu yüzden 1.13.0'a çıkıldı) ·
okhttp-jvm 5.4.0 · okhttp-brotli 5.4.0 (+ brotli dec 0.1.2) · okhttp-zstd 5.4.0 (+ zstd-kmp-okio-jvm 0.4.0 +
**zstd-kmp-jvm 0.4.0**, Maven Central'dan eklendi 19 Ara 2026: `com.squareup.zstd.Zstd` sınıfı burada; eksikken eski
TachiyomiX eklentilerinin OkHttp zstd decompressor'ı `ClassNotFoundException: com.squareup.zstd.Zstd` veriyordu) ·
okio-jvm 3.17.0 · jsoup 1.22.2.

### Veri dizini (kullanıcı verisi, zip'te YOK)

`%LOCALAPPDATA%\mikeyomi\`:

- `repos.tsv` — eklenen repolar (bu makinede Keiyoushi: `https://raw.githubusercontent.com/keiyoushi/extensions/repo/index.json`)
- `installed.tsv` — kurulu APK eklentileri (bu makinede MangaDex 1.6.7) ve `extensions/<paket>.apk` + `<paket>.jar`
- `scripts/<id>/extension.json` + `main.rhai` — script eklentileri (bu makinede `mangadex`)
- `progress.tsv` — okuma ilerlemesi (manga, bölüm, sayfa, toplam, zaman)

Yeni bilgisayarda bu dosyalar yoktur; birkaç tıkla yeniden oluşturulur (bkz. §3).

---

## 3. Yeni bilgisayarda çalıştırma / kurulum

### Hızlı yol (derlemeden)

1. Zip'i çıkar (`mikeyomi/` klasörü; `bridge/jre` ve `bridge/classes` dahil olduğu için ek kurulum gerekmez).
2. `mikeyomi\run.cmd` (veya `mikeyomi.exe "C:\path\to\library"`) çalıştır → pencere açılır.
3. Eklentileri yeniden kur:
   - **Script eklentisi (MangaDex API):** `.\mikeyomi.exe ext scripts install "examples\mangadex"`
   - **Keiyoushi APK eklentisi:** GUI'de **Extensions** sekmesi → **Add Keiyoushi** → listeden örn. MangaDex yanında **Install**
     (APK + jar iner, kaynaklar birkaç saniye içinde Online listesine düşer). Alternatif CLI:
     `.\mikeyomi.exe ext repo add "https://github.com/keiyoushi/extensions/raw/repo/index.pb"` (`.pb` → otomatik `index.json`)
     `.\mikeyomi.exe ext install eu.kanade.tachiyomi.extension.all.mangadex`
4. **Library → Online** → `MangaDex [APK]` (all/en/tr) veya `MangaDex` (script) → ara → bölüm seç → oku.

### Kaynaktan derleme (Rust)

`build.cmd` / `test.cmd` iki yolu da destekler: `stable-x86_64-pc-windows-gnu` kuruluysa onu (ve varsa
`%LOCALAPPDATA%\mikeyomi-tools\mingw64\bin` dizinini PATH'e ekleyerek) kullanır; değilse varsayılan toolchain ile
düz `cargo build --release` / `cargo test` çalıştırır.

- **Bu makinede (19 Aralık 2026):** MSVC Build Tools 2022 + `stable-x86_64-pc-windows-msvc` (Rust 1.99.1) kurulu;
  GNU toolchain ve MSYS2 binutils yok. `.\build.cmd` ve `.\test.cmd` bu makinede varsayılan (MSVC) yolla çalıştı.
  MSVC Build Tools kurulu bir makinede ek kurulum gerekmez (rustup + Build Tools yeterli).
- **GNU yolu (ilk makine):** `rustup toolchain install stable-x86_64-pc-windows-gnu --component rustfmt --component clippy`
  + MSYS2 binutils: `mingw-w64-x86_64-binutils`, `zstd-1.6.0`, `zlib-1.4`, `libiconv-1.19`, `gettext-runtime`
  paketlerinden gelen `as.exe`, `dlltool.exe`, `ld.exe` ve DLL'ler `%LOCALAPPDATA%\mikeyomi-tools\mingw64\bin` altına konur.
- `.\build.cmd` → release derleme + `mikeyomi.exe` kopyalama (~1-4 dk, crate indirme dahil); `target/` zip'te yok.
- `.\test.cmd` → `cargo test` (**34 test**; `apk_bridge` için kalıcı worker `ping` + JVM yeniden kullanımı + çökünce
  yeniden başlatma testi dahil).

Notlar: `mikeyomi.exe`'yi kopyalarken dosya kilitliyse (Defender taraması) birkaç saniye bekleyip tekrar dene;
çalışan GUI varsa önce kapat. GUI'yi `mikeyomi.exe library` diye çağırma — bu, CLI'daki `library` komutunu çalıştırır;
pencere için `run.cmd`, `mikeyomi.exe open <klasör>` veya doğrudan klasör yolunu kullan.

### Java köprüsünü yeniden derleme (yalnız Java kaynağı değiştirilirse)

`bridge\build_bridge.cmd` (gömülü `bridge\jre\bin\java.exe` + `bridge\ecj.jar` kullanır; kaynakları `src` altında
tarar, `libs\*.jar` sınıf yolunu kurar, `classes` altına derler) — bu **eski/fallback** shim içindir. Yeni kütüphane
eklemek gerekirse `bridge/libs`'e jar at.

**Aktif worker (gömülü Suwayomi runtime'ı):** `bridge\build_suwayomi.cmd`, `bridge\suwayomi-src\*.java` dosyalarını
`bridge\suwayomi\Suwayomi-Server-v2.4.2373.jar` + `bridge\suwayomi\libs\xmlpull-1.1.3.4a.jar` sınıf yoluna karşı
`bridge\ecj.jar` ile derler, `bridge\suwayomi-classes` altına yazar ve
`META-INF\services\kotlinx.coroutines.internal.MainDispatcherFactory` dosyasını oluşturur. Rust (`apk_bridge.rs`)
`bridge\suwayomi-classes` + `Suwayomi-Server-v2.4.2373.jar` varsa `mikeyomibridge.SuwayomiMain --server` başlatır;
yoksa eski `mikeyomibridge.Main --server`'a düşer.

---

## 4. Mimari akışlar

### Yerel kütüphane

- `local::scan_library(base)` → gizli olmayan klasörler (manga).
- `local::list_chapters(manga_dir)` → desteklenen girişler (klasör, epub, zip/cbz/rar/cbr/7z/cb7/tar/cbt; yalnız klasör +
  zip/cbz okunabiliyor). İsimler doğal sıralamayla en yeniden en eskiye verilip `chapter_recognition::parse_chapter_numbers`
  ile cilt/bölüm çıkarılır; okuma sırasına (artan numara, numarasızlar sona) dizilir.
- `local::list_pages` / `read_page` / `export_chapter` → klasörde veya zip/cbz'de görselleri doğal sırayla listeler/okur.
- `gui.rs` → grid/ metin görünümü yerine egui: sol panel, üst araç çubuğu, merkez görüntüleyici. Görsel `image` crate
  (png, jpeg, gif, webp) ile decode edilip `egui::TextureHandle` olarak yüklenir. İlerleme `progress.tsv`.

### Online kaynaklar (ortak akış)

`OnlineSource { id, name, lang, version, nsfw, description, kind }`; `kind`:
- `Script(ScriptExtension)` → `script::script_search/script_chapters/script_pages` (Rhai; her çağrıda script yeniden
  derlenir, host fonksiyonları: `base_url`, `http_get`, `http_post`, `json_parse`, `url`, `regex`, `regex_all`,
  `regex_groups`, `replace_all`, `html_unescape`, `url_encode`, `trim`; üst düzey `const` desteklenir).
- `Apk { jar, pkg, index }` → `apk_bridge::search/chapters/pages` → `bridge/jre/bin/java -cp "bridge/classes;bridge/libs/*"
  mikeyomibridge.Main <cmd> <jar> ...` → JSON → `serde_json`.

Akış: `online_ui` (kaynak seç) → `start_online_search` (thread) → `SearchDone` → `open_online_manga` (MangaUi ekler,
`ChaptersDone` thread) → `open_chapter` (APK/script ise `PagesDone` thread'i ile sayfa URL'leri alınır) → `load_page`
(`PageRef::Remote` ise `PageFetched` thread'i ile görsel indirilir, decode edilir) veya `PageRef::Local`. Tüm sonuçlar
`ExtMsg` kanalıyla ana thread'e döner, `ctx.request_repaint()` çağrılır.

### APK/JAR köprüsü (neden böyle?)

Keiyoushi APK'ları Android/JVM bytecode'udur; saf Rust ile DEX/JVM çalıştırmak gerçekçi değil. Repo indeksindeki
`resources.jarUrl` aynı eklentinin **düz JVM `.class`** halidir (APK'nın dex'lenmemiş hali; TachiyomiX kütüphanesi
`keiyoushi/*` sınıfları jar'ın içinde gelir). Köprü:
- Eklenti jar'ını `URLClassLoader` ile yükler (parent = bridge sınıf yükleyicisi → host shim sınıfları görünür).
- `keiyoushi.source.Generated` örneği oluşturur; `createSources()` varsa çağırır (yeni tip çok kaynaklı jar'lar, kaynak
  listesi). `createSources()` yoksa eski tip **tek kaynaklı** jar'dır (`Generated`'ın kendisi kaynaktır; ör. Gölge
  Bahçesi 1.6.4) → tek elemanlı kaynak listesi olarak kullanılır.
- **Turnstile/WebView sınırı:** Bazı eski TachiyomiX eklentileri sayfa listesini Cloudflare Turnstile captcha ile
  korur (ör. Gölge Bahçesi: `GET api.../manifest` → 403 `{"challenge":true,"provider":"turnstile","sitekey":"..."}`)
  ve eklentinin içindeki TachiyomiX kodu Android `WebView` + dialog açıp kullanıcıya çözdürmeye çalışır. Köprüde
  WebView/Activity UI yoktur; `NetworkHelper` bu yanıtı yakalayıp net bir `IOException` ile erken durdurur
  (`NoSuchMethodError: ContextWrapper.getResources()` karmaşası yerine). Arama ve bölüm listesi bu captcha'dan
  bağımsız çalışır; sayfalar için gerçek çözüm WebView/Chromium tabanlı captcha köprüsüdür (henüz yok, bkz. §7).
- Kaynağın suspend metotlarını (`getSearchManga`, `getMangaUpdate`, `getPageList`, `getImageUrl`, `getFilterList`)
  reflection ile çağırır. Java'dan suspend çağrı: `Continuation` + `CountDownLatch` (bkz. `Main.BlockingContinuation`);
  dönen değer `IntrinsicsKt.getCOROUTINE_SUSPENDED` ise latch beklenir; `Result$Failure` reflection ile çözülür.
- **Kalıcı worker (JSON-RPC):** Rust `apk_bridge.rs`, ilk APK çağrısında `java ... mikeyomibridge.Main --server` sürecini
  bir kez başlatır (JVM ~0.3 sn). İstek stdin'e tek satır JSON (`{"id":1,"cmd":"pages","jar":...,"index":0,"url":...}`),
  yanıt stdout'tan tek satır JSON (`{"id":1,"ok":true,"result":...}` / `{"id":1,"ok":false,"error":"..."}`). Eklentilerin
  `System.out`'a yazdıkları protokolü bozmasın diye worker `System.out`'u stderr'e yönlendirir; Rust stderr'i arka planda
  boşaltır (`MIKEYOMI_BRIDGE_LOG=1` ile konsola basılır). İstekler global mutex ile sıraya girer (worker tek thread).
  Worker ölürse Rust ölü süreci atar, sonraki çağrıda yenisini başlatır ve isteği tekrarlar. Rust çıkınca stdin kapanır,
  worker EOF görüp `System.exit(0)` ile çıkar.
- **Önbellekler (worker içinde):** `JAR_CACHE` jar yoluna göre `URLClassLoader` + `createSources()` kaynaklarını tutar
  (jar dosyası değişirse — güncelleme — eski loader'ı kapatıp yeniden yükler). `PAGE_CACHE` son 24 bölümün filtrelenmiş
  `List<Page>`'ini tutar; `pages` çağrısı doldurur, `fetch-image` aynı nesneleri kullanır (`getPageList` tekrar çalışmaz).
- **Görsel indirme (`fetch-image`):** Eklentinin `imageRequest(Page)` metodu çağrılır (shim `HttpSource`'da varsayılanı
  vardır; MangaDex@Home gibi kaynaklar override eder; göreli `/data/...` yolu ve mirror seçimi orada çözülür), kaynağın
  client'ı (`getClient()`, yoksa paylaşımlı `NetworkHelper` client'ı) ile istek çalıştırılır, gövde worker'ın verdiği
  geçici dosyaya yazılır ve `{"bytes","url","contentType","path"}` döner. Rust byte'ları okuyup dosyayı siler. Böylece
  Referer/UA/cookie ve mirror kuralları eklentinin kendisiyle çalışır. `pages` komutu `imageUrl` göreliyse
  `imageRequest(page).url()` ile mutlak URL'yi yazdırır. GUI'de `PageRef::Remote` için APK kaynakları `fetch_image`,
  script kaynakları Rust `http_get` kullanır.
- **60 sn gecikme düzeltmesi:** OkHttp'nin boşta bekleyen dispatcher/connection-pool iş parçacıkları non-daemon'dır;
  tek seferlik worker komutu bitince JVM ~60 sn daha yaşayıp çıkıyordu (arama/bölüm/sayfa çağrıları 61 sn sürüyordu).
  `Main` artık komut sonunda `System.exit(0)` çağırıyor; kalıcı modda OkHttp bağlantıları sıcak kalıyor.
- TachiyomiX'in beklediği host sözleşmeleri: `HttpSource.headers$delegate` alanına reflector ile kendi Lazy'sini yazar,
  `getNetwork()` çağırır, default client'ta `UserAgentInterceptor`, `UncaughtExceptionInterceptor`,
  `CloudflareInterceptor` sınıflarının varlığını (ve Brotli/IgnoreGzip yokluğunu) kontrol eder, Injekt'ten
  `Application`, `NetworkHelper`, `Json` ister. Hepsi shim'de karşılandı.

---

### Gömülü Suwayomi runtime'ı (aktif worker: `SuwayomiMain`)

Suwayomi-Server v2.4.2373 jar'ı (183 MB) `bridge/suwayomi/` altına kondu; **sunucu olarak çalıştırılmıyor**, sadece
sınıfları kendi worker JVM'imizde kullanılıyor (ek pencere/uygulama/servis açılmaz). `SuwayomiMain` başlarken:
1. `mikeyomi-main-looper` adlı daemon thread'de `Looper.prepareMainLooper(); Looper.loop()` (Android main looper).
2. `ConfigTypeRegistration.registerCustomTypes()` + `GlobalConfigManager.registerModule(ServerConfig.register { ... })`
   (Suwayomi'nin `CloudflareInterceptor`'ı `serverConfig.flareSolverrEnabled` okuyordu; config4k `MutableStateFlow`
   serializer'ı kayıtlı olmadan `Config4kException$UnSupportedType` atıyordu).
3. Koin: `createAppModule(App())` + `androidCompatModule()` + `configManagerModule()` (`DefaultContextExtKt.startKoin`).
4. `AndroidCompatInitializer().init()` + `AndroidCompat().startApp(app)`.
5. `CefHelper.cefApp` flow'una boxed `Result.failure(...)` yazılır (aşağıdaki CEF notu) — yoksa WebView captcha
   yolunda `waitForInit()` sonsuza kadar bekliyordu (thread dump: ana thread `runBlocking` içinde parkta, CEF thread'i yok).

**`bridge/suwayomi-src/` içeriği:**
- `mikeyomibridge/SuwayomiMain.java` — yeni worker: aynı JSON-RPC (`ping/list/search/chapters/pages/fetch-image/shutdown`)
  + tek seferlik CLI modu. Eklenti yükleme: `ChildFirstURLClassLoader(jar, SuwayomiMain.class.getClassLoader())`,
  ana sınıf `AndroidManifestParser.INSTANCE.parse(AndroidManifest.xml)` ile `tachiyomi.extension.class` /
  `tachiyomi.extension.factory` meta-data'sından (`.` ile başlarsa paket adı eklenir; yoksa/başarısızsa
  `keiyoushi.source.Generated`), gerekirse `Generated` fallback'i. Örnek `SourceFactory` → `createSources()`,
  `Source` → tek elemanlı liste (Suwayomi `setupJar` mantığı). Çağrılar `BuildersKt.runBlocking` ile; TCCL her çağrıda
  eklentinin loader'ına set edilir. `JAR_CACHE` (jar değişince yeniden yükler), `PAGE_CACHE` (son 24 bölüm),
  `imageRequest(page)` reflection'ı (protected) + `((HttpSource) source).getClient()` ile görsel indirme.
- `mikeyomibridge/InlineMainDispatcherFactory.java` + `META-INF/services/kotlinx.coroutines.internal.MainDispatcherFactory`
  — Suwayomi jar'ında `Dispatchers.Main` sağlayıcısı yoktu (`Module with the Main dispatcher is missing`);
  `MainCoroutineDispatcher`'ı inline çalıştıran factory (ServiceLoader ile bulunur).
- `eu/kanade/tachiyomi/network/interceptor/CloudflareInterceptor.java` — Suwayomi'nin FlareSolverr isteyen
  `CloudflareInterceptor`'ını **pass-through** ile gölgeler (sınıf dizini jar'dan önce classpath'te). Böylece
  403 + Cloudflare yanıtları Suwayomi'nin "Cloudflare bypass currently disabled" hatasına takılmadan eklentinin
  kendi Turnstile/TachiyomiX akışına ulaşır.
- `android/content/res/{Resources,ResourcesImpl,Configuration,CompatibilityInfo}.java`, `android/util/DisplayMetrics.java`,
  `xyz/nulldev/androidcompat/androidimpl/CustomContext.java` — Suwayomi master `AndroidCompat` kaynaklarından
  (MPL 2.0) alınıp `suwayomi-classes`'a derlendi. Neden: release jar'ında `Resources.getSystem()`,
  `new Configuration()`, `new DisplayMetrics()` **android-jar stub'ı** olarak `RuntimeException("Stub!")` atıyordu ve
  `CustomContext.getResources()` `null` dönüyordu; TachiyomiX captcha akışı `getResources().getConfiguration().uiMode`
  ve `Resources.getSystem().getDisplayMetrics()` çağırıyor → NPE/stub hatası. Shadow'larla gerçek implementasyonlar
  kullanılıyor (`xmlpull` yalnız `Configuration` derlenirken gerekli).
- **CEF/WebView (19 Ara 2026 gece — bağlandı):** Suwayomi'nin KCEF tabanlı offscreen WebView'ı (`KcefWebViewProvider`,
  `KcefWebSettings`, `CefHelper`) çalışır durumda. `SuwayomiMain` Koin'e `KcefWebViewProvider.InitBrowserHandler` ve
  `ApplicationDirs` single'larını ekler (Kotlin reified `Module.single` Java'dan çağrılamadığı için
  `BeanDefinition(ScopeRegistry.rootScopeQualifier, KClass, ..., Kind.Singleton) → SingleInstanceFactory →
  Module.indexPrimaryType` ile; `moduleWithSingles`). `pagesOf` ilk çağrıldığında `CEFManager.INSTANCE.init()` lazy
  çalıştırılır (`CefHelper.requestStart` + `serverConfig.kcefEnabled` aboneliği; ikililer `<dataRoot>/bin/kcef`'te
  yoksa GitHub JetBrainsRuntime release'inden indirilip açılır — bu makinede `%LOCALAPPDATA%\Tachidesk\bin\kcef`
  önceden kurulu: 419 dosya ~546 MB, 09.09.2026 tarihli, bu yüzden indirme gerekmedi). WebView ilk oluşturulduğunda
  CEF offscreen başlar (`--off-screen-rendering-enabled`, `windowless_rendering_enabled=true`, pencere/ek uygulama
  açılmaz; `cef_server.exe`/`jcef_helper.exe` worker'ın alt süreçleri olarak çalışır ve kapanınca ölür), captcha
  HTML'i `loadDataWithBaseURL` ile yüklenir, `addJavascriptInterface("turnstileBridge")` fallback'i çalışır.
- **Turnstile sonucu (Gölge Bahçesi):** offscreen CEF'te Turnstile `before-interactive-callback` → `show` gönderiyor
  (etkileşimli checkbox istiyor). TachiyomiX kütüphanesi bu durumda ön plan Activity/Dialog bekliyor; köprüde
  `android.app.ActivityThread` olmadığı için `keiyoushi.c.q.a()` null dönüyor → "Captcha needs interaction, but the
  app isn't in the foreground". `SuwayomiMain.userMessage()` bunu net mesaja çevirir: "Cloudflare Turnstile
  etkilesimli dogrulama istedi (checkbox). Suwayomi'nin offscreen CEF WebView'i bu dogrulamayi otomatik gecemedi;
  bu eklentinin sayfa listesi su an alinamiyor (arama ve bolum listesi calismaya devam eder)." (~6.4 sn). Yani
  Suwayomi'nin CEF+WebView mekanizması uçtan uca çalışıyor (JS köprüsü `show` mesajını iletiyor); kalan tek parça
  etkileşimli captcha'yı kullanıcıya göstermek (CEF frame'lerini egui penceresine yansıtmak ya da görünür CEF
  penceresi + Activity/Dialog/Window shim'leri — büyük iş). Loglarda `KcefWebViewProvider.onLoadStart`'ın null URL
  ile TachiyomiX `WebViewClient.onPageStarted`'ı çağırmasından kaynaklanan NPE gürültüsü var; Looper yakalayıp
  devam ediyor, akışı durdurmuyor (stderr'e yalnız `MIKEYOMI_BRIDGE_LOG` açıkken yansır).

## 5. Test durumu (19 Aralık 2026, bu makinede doğrulananlar)

- `cargo test` (MSVC toolchain): **34 test geçiyor** (21 chapter/local + 7 extensions + 5 script + 1 `apk_bridge`:
  kalıcı worker `ping`, JVM'in yeniden kullanımı ve worker öldürülünce şeffaf yeniden başlatma).
- `ChapterRecognitionTest.kt`'deki tüm vakalar Rust testi olarak birebir geçiyor (cilt/bölüm, ortak sayı eleme,
  boşluk doldurma, `extra/omake/special`, `Part` harfleri, aralık dışı hacimler vb.).
- Yerel demo kütüphane: `library` / `chapters` / `pages` / `export`; klasör + `.cbz`; sayfa sıralaması (page1,page2,page10).
- Keiyoushi repo ekleme: `.pb` URL'si → `index.json` fallback; 1734 eklenti. MangaDex APK 1.6.7 + `examples/mangadex`
  script eklentisi kuruldu.
- Kalıcı worker (doğrudan `Main --server`, PowerShell üzerinden): ilk `ping` JVM başlangıcıyla ~0.27 sn, sonraki
  `ping` <1 ms; `list` (jar yüklüyken) 4 ms; `pages` ilk çağrı ~1.1 sn (ağ), ikinci çağrı 8 ms (sayfa önbelleği);
  `fetch-image` sıcak bağlantı + önbellekle ~0.17 sn'de 2.2 MB PNG indirdi.
- CLI (tek çağrı = yeni Rust süreci + yeni worker; debug exe):
  - `ext apk search MangaDex 18 "one piece"` → 20 sonuç (~2.1 sn; 60 sn gecikme düzeltmesinden önce 61.4 sn idi).
  - `ext apk chapters MangaDex 0 "/manga/a2c1d849-..." "One Piece (Official Colored)"` → 3050 bölüm (~5.7 sn; önce 64.9 sn).
  - `ext apk chapters MangaDex 0 "/manga/1e51daab-..." "Ohana Moyou no One-Piece"` → 4 bölüm (~2.4 sn).
  - `ext apk pages MangaDex 0 "/chapter/9b730f6a-..." "Vol.76 Ch.763"` → 35 mutlak MangaDex@Home URL'si (~2 sn; önce 61.7 sn).
  - `ext apk image MangaDex 0 "/chapter/9b730f6a-..." "Vol.76 Ch.763" 1 out.png` → 2.204.647 bayt PNG (~2.2 sn).
  - Ohana Vol.1 Ch.1: `pages` 52 URL (~1.9 sn), `image ... 3` → 317.159 bayt JPEG (~1.6 sn).
  - Script: `ext scripts search mangadex "one piece"` ~0.7 sn; `chapters` 763 bölüm ~3.3 sn; `pages` 55 URL ~0.7 sn.
- **GUI online akışı uçtan uca (debug exe, DPI-aware otomasyon + ekran görüntüleriyle) doğrulandı:**
  - APK kaynağı `MangaDex [APK] | all | v1.6.7`: `Online` → kaynak seç → "ohana moyou" ara → tek sonuç
    "Ohana Moyou no One-Piece" → tıkla → 4 bölüm listelendi, Vol.1 Ch.1 otomatik açıldı (`1 / 52`) ve **sayfa görseli
    görüntülendi** → `Sağ ok` ile sayfa 2 (`2 / 52`, arka kapak) yüklendi → `Ch >>` ile Vol.1 Ch.2 (`1 / 46`) sayfa 1
    yüklendi → toolbar'daki `Fit` butonuyla genişliğe sığdırma değişti (görsel yeniden boyutlandı).
  - Script kaynağı `MangaDex | en | v1.0.0`: "one piece" ara → "One Piece (Official Colored)" → 763 bölüm yüklendi,
    `Ch. 1 - ROMANCE DAWN -Dawn of Adventure-` otomatik açıldı (`1 / 55`) ve **kapak görseli görüntülendi**.
  - Yeni release `mikeyomi.exe` ile kısa GUI smoke testi (`MangaDex [APK] | all` → "ohana moyou" → sonuç → tıkla):
    ~6.5 sn'de Vol.1 Ch.1 `1 / 52` kapağı görüntülendi; tek JVM worker süreci çalıştı, uygulama kapanınca worker da çıktı.
- **Gömülü Suwayomi runtime'ı (19 Ara 2026 akşamı) doğrulamaları:**
  - Koin + AndroidCompat bootstrap'ı düz Java probe ile çalıştı (`bootstrap OK`, 62 MangaDex kaynağı, arama 20 sonuç,
    `getMangaUpdate` → `SMangaUpdate`).
  - `SuwayomiMain --server` (PowerShell JSON-RPC harness): `ping` 158 ms; ilk `list` (boot + jar) 1074 ms, önbellekli
    `list` 2 ms; MangaDex `search` 1086 ms; `chapters` ("One Piece (Official Colored)") 2939 ms; `pages` 454 ms
    (mutlak MangaDex@Home URL'leri); `fetch-image` 146 ms (2.204.647 bayt PNG); `shutdown` yanıtı sonrası süreç çıktı.
  - Gölge Bahçesi (aynı worker): `list` 1 kaynak, `search "solo"` 804 ms (6 sonuç), `chapters` 199 ms
    ("Yalnız Yükseliş: Ragnarok", 76 bölüm; Suwayomi runtime'ı Türkçe karakterleri doğru döndürüyor); `pages` 2.2 sn'de
    net CEF/WebView hatası (yukarıdaki mesaj).
  - Release `mikeyomi.exe` (Rust → SuwayomiMain): `ext apk search MangaDex 18 "one piece"` 2.9 sn (soğuk worker + ağ),
    `pages` 3.0 sn, `image` 3.0 sn (2.204.647 bayt PNG); Gölge `list/search/chapters` çalışıyor, `pages` exit=1 +
    CEF mesajı; arka planda Suwayomi worker'ı kalmıyor.
  - `cargo test` (test.cmd): **34/34 geçti** (`persistent_worker_reuses_the_jvm_and_restarts_after_a_crash` artık
    SuwayomiMain worker'ıyla çalışıyor). `build.cmd` release exe'yi üretti (11.893.248 bayt).
  - Not: GUI smoke testi bu turda yapılamadı (kullanıcı bilgisayarı aktif kullanıyordu, pencere öne alınamadı);
    GUI kodu değişmedi ve çağırdığı `apk_bridge::*` fonksiyonları CLI'da release exe ile doğrulandı.
  - **CEF/WebView testleri (19 Ara 2026 gece, `SuwayomiMain pages` Gölge Bahçesi, one-shot):** iki denemede de ~7 sn:
    `CEFManager` mevcut kurulumu doğruladı (`144.0.15-...-b47`), `CefHelper` → `CEF: Initialization state INITIALIZED`
    (~0.5 sn), KcefWebViewProvider captcha HTML'ini yükledi, `turnstileBridge` JS arayüzü kaydedildi, Turnstile
    `show` mesajı iletildi → "Captcha needs interaction, but the app isn't in the foreground" (artık kullanıcıya net
    Türkçe mesajla dönüyor). Çalışma sonrası `cef_server`/`jcef_helper`/worker süreçleri kalmıyor.
  - Release exe CEF'li son durum: MangaDex `search` 3.0 sn, `pages` 3.5 sn, `image` 3.7 sn (2.204.647 bayt PNG);
    Gölge `search`/`chapters` çalışıyor, `pages` 6.4 sn'de net Turnstile-etkileşim mesajı (exit=1).
- MangaDex'ten dönen `number`/`volume` alanları boş olabiliyor (extensionLib 1.6 `KeiChapter` yalnız float
  `chapter_number` taşıyor, MangaDex jar'ı bunu -1 bırakıyor); Rust `parse_chapter_numbers` isimden çıkarıyor
  ("Vol.76 Ch.763 - ..." → cilt 76, bölüm 763) ve sıralıyor.

### Henüz manuel doğrulanması gerekenler

- **Gölge Bahçesi v1.6.4 (eski tip tek kaynaklı jar, `eu.kanade.tachiyomi.extension.tr.golgebahcesi`) — 19 Ara 2026:**
  - `ext apk list "Gölge Bahçesi"` → `0. Gölge Bahçesi tr https://golgebahcesi.com` (tek kaynaklı `Generated` desteği).
  - `ext apk search "Gölge Bahçesi" 0 "solo"` → 6 sonuç (API: `GET https://api.golgebahcesi.com/api/series?page=1&limit=24&search=solo`).
  - `ext apk chapters "Gölge Bahçesi" 0 "holdingin-en-kucuk-oglu" "Holdingin En Küçük Oğlu"` → 240 bölüm
    (`GET .../api/series/holdingin-en-kucuk-oglu/chapters` + `.../api/series/holdingin-en-kucuk-oglu`).
  - `ext apk pages ...` → **çalışmıyor (engelleyici: Cloudflare Turnstile)**: eklenti önce `GET /api/chapters/<id>`,
    `GET /api/devid/nonce`, `POST /api/devid/identify` (proof-of-work) çağırır; ardından
    `GET /api/chapters/holdingin-en-kucuk-oglu/chapter-1/manifest` (X-Client-Check/X-Reader-Pub/X-Devid-Mirror) →
    **403** `{"challenge":true,"provider":"turnstile","sitekey":"0x4AAAAAAD2zH5Fpn5E9wsCA"}`. Eklentinin içindeki
    TachiyomiX kütüphanesi bu challenge için Android WebView captcha arayüzü açar; köprüde WebView olmadığı için
    sayfa listesi alınamaz. CLI/GUI artık net mesaj gösterir: "Cloudflare Turnstile dogrulamasi gerekiyor
    (sitekey: 0x4AAAAAAD2zH5Fpn5E9wsCA). Bu eklenti sayfalari WebView captcha ile aciyor; PC koprusunde WebView
    desteklenmiyor (arama ve bolum listesi calismaya devam eder)."
- Diğer (MangaDex dışı) Keiyoushi eklentileri henüz denenmedi; HTML tabanlı kaynaklarda shim eksikleri çıkabilir
  (`NoSuchMethodError` / `ClassNotFoundException` / `NoClassDefFoundError`). Bir sonraki iş 5-10 farklı eklenti denemek.
- Script eklentilerinde sayfa görselleri hâlâ Rust `http_get` ile iniliyor (Referer/cookie isteyen CDN'lerde sorun olabilir).

---

## 6. Bilinen sorunlar / sınırlamalar

1. **Worker tek thread:** aynı anda tek APK isteği işlenir (Rust tarafı global mutex); uzun bir `chapters` çağrısı
   sırasında sayfa görseli isteği kuyrukta bekler. İlk APK çağrısı JVM başlangıcı (~0.3 sn) + jar yükleme
   (`createSources`, ~0.4-1 sn) öder; sonrakiler önbellekten gelir. Gerekirse ileride istekleri `id` ile eşleyip
   paralelleştirin.
2. **Cloudflare / Turnstile — etkileşimli captcha:** Gömülü Suwayomi runtime'ında `CloudflareInterceptor` pass-through'tur;
   eski TachiyomiX eklentileri sayfa isteklerinde 403 + Turnstile challenge'ı alınca kendi WebView captcha akışını
   başlatır (ör. Gölge Bahçesi `manifest` → 403 turnstile). CEF (offscreen KCEF WebView) artık bağlı ve çalışıyor;
   ancak Turnstile bu kurulumda etkileşimli checkbox istiyor (`before-interactive-callback` → `show`) ve TachiyomiX
   bunu göstermek için ön plan Activity/Dialog bekliyor. Köprüde görünür WebView/Activity olmadığı için sayfalar
   ~6 sn'de net bir mesajla döner. Etkileşimsiz geçen bir Turnstile'da (`token:...` mesajı) akış `/chapters/challenge`
   ve manifest'e devam edecek şekilde hazırdır. Arama/bölüm listesi etkilenmez. (Suwayomi'nin sunucu modunda bu 403'ler
   FlareSolverr'e takılır; offscreen WebView'ı da etkileşim isteyen Turnstile'ı kullanıcıya gösteremez.)
3. **Shim yüzeysel:** yalnız MangaDex jar'ının kullandığı ABI + tahmini 1.7 alanları var. Bu turda `HttpSource.getClient()`
   ve varsayılan `imageRequest(Page)` eklendi; hâlâ eksik olabilecekler: `Source`/`CatalogueSource` arayüzleri,
   `SMangaUpdate.getManga()/getChapters()` çakışan dönüş tipleri (Java'da yazılamıyor; worker public alanları okuyor),
   bazı `Filter` alt sınıflarının sentetik kurucuları, `SChapter.Stats`, `ContentAccess`, `Page` durum akışı
   (`statusFlow`/`progressFlow`) gibi 1.7 API'leri, `RxJava` tabanlı eski (1.4/1.5) eklentiler.
4. **Script eklentilerinde sayfa görselleri Rust `http_get` (native-tls/SChannel) ile indiriliyor**; Referer/cookie
   isteyen CDN'lerde script kaynağı görseli yüklenmez. APK eklentilerinde bu çözüldü (kaynak client'ı + `imageRequest`).
5. **jarUrl yoksa çalışmaz:** legacy repolarda yalnız APK vardır; kurulum "runnable jar yok" notuyla APK'yı saklar.
   APK içindeki `classes.dex`'i JVM'e çevirmek kapsam dışı bırakıldı.
6. **Yerel kütüphane:** rar/cbr/7z/cb7/tar/cbt ve EPUB okunamıyor; AVIF/JXL/HEIF/JP2 görseller decode edilemiyor
   (`image` crate özellikleri kısıtlı). Bölüm tanıma yerel dosyalarda isimlerin doğal sıralamasıyla besleniyor;
   tek başına "Prologue" gibi isimler numaralanamayabiliyor.
7. **Ağ:** yalnız doğrudan bağlantı; sistem proxy'si desteklenmiyor. GitHub `github.com/.../raw/...` URL'leri
   `raw.githubusercontent.com`'a çevriliyor (bazı ağlarda github.com'a SChannel bağlantısı kopabiliyor).
8. **Paketleme:** JRE 175 MB (jlink ile ~40-50 MB'a küçültülebilir); `target/` zip'te yok; exe imzasız.
9. **Kullanıcı verisi zip'te yok:** yeni makinede repo/eklenti yeniden eklenmeli.
10. **CLI tuzağı:** `mikeyomi.exe library` (tek kelime) CLI `library` komutunu çalıştırır ("missing library directory");
    GUI için `run.cmd`, `mikeyomi.exe open <klasör>` veya doğrudan klasör yolu gerekir.

---

## 7. Kalan işler (öncelik sırası)

### A. APK eklenti köprüsü
1. ~~GUI online akışını uçtan uca test et~~ — **tamamlandı (19 Ara 2026):** APK ve script kaynaklarıyla GUI'de arama →
   sonuç → bölüm → sayfa görüntüleme, sayfa çevirme, sonraki bölüm, fit değiştirme doğrulandı (bkz. §5).
2. ~~Kalıcı JVM worker~~ — **tamamlandı:** `Main --server` + Rust `bridge_call`; jar/kaynak ve sayfa önbellekleri,
   çökünce şeffaf yeniden başlatma, `persistent_worker_reuses_the_jvm_and_restarts_after_a_crash` testi.
3. ~~Görselleri kaynak client'ı ile indirme~~ — **tamamlandı:** worker `fetch-image` (kaynağın `imageRequest(page)` isteği),
   `apk_bridge::fetch_image`, GUI `load_page` entegrasyonu, CLI `ext apk image`.
3b. ~~Gömülü Suwayomi runtime'ı (AndroidCompat + source-api)~~ — **tamamlandı (19 Ara 2026 akşamı):** Suwayomi-Server
   v2.4.2373 jar'ı `bridge/suwayomi/` altında; `SuwayomiMain --server` worker'ı Koin + AndroidCompat'i süreç içinde
   başlatır, sunucu/başka uygulama açmaz; Rust `apk_bridge.rs` bu worker'ı kullanır (runtime yoksa eski `Main`'a düşer).
   Shadow'lar: AndroidCompat `Resources/Configuration/DisplayMetrics/ResourcesImpl/CompatibilityInfo/CustomContext`,
   pass-through `CloudflareInterceptor`, `InlineMainDispatcherFactory` (+ META-INF/services). `build_suwayomi.cmd` ile derlenir.
3c. ~~CEF/WebView'ı bağla~~ — **tamamlandı (19 Ara 2026 gece):** Koin'e `InitBrowserHandler` + `ApplicationDirs`,
   `pagesOf` içinde lazy `CEFManager.init()`; CEF offscreen başlıyor, captcha HTML + `turnstileBridge` çalışıyor.
   **Kalan parça:** etkileşimli Turnstile checkbox'ını kullanıcıya göstermek — ya CEF'in offscreen frame'lerini
   (`KcefWebViewProvider` RenderHandler) egui penceresine köprüleyip `a_0` overlay'inin ihtiyaç duyduğu Activity/Dialog/
   Window shim'lerini eklemek ya da görünür bir CEF penceresi açıp (kullanıcı isteği: ek pencere istemiyor) tıklamayı
   iletmek. Alternatif: Turnstile'ın etkileşimsiz geçtiği bir profil/ağ durumu.
   **19 Ara 2026 gece — eklenen altyapı (henüz aktif değil):** `src/captcha.rs` (egui içinde overlay penceresi: worker'ın
   TCP portundan JPEG kareleri alır, tıklamayı `click x y` / `cancel` olarak geri yollar; `apk_bridge` worker'ına
   `MIKEYOMI_CAPTCHA_PORT` env'i geçirilir; `gui.rs` `CaptchaUi` alanını taşır, overlay açıkken tuşları bloklar),
   `bridge/suwayomi-src/mikeyomibridge/CaptchaOverlay.java` (CEF `devToolsClient` ile `Page.captureScreenshot`
   crop 760x520 @ (260,1168) → TCP kareleri; `Input.dispatchMouseEvent` ile tıklama), `ExtensionClassLoader.java`
   (Suwayomi ChildFirst kopyası + `keiyoushi.c.a_0`'yı kendi sürümümüzle değiştirme denemesi), `keiyoushi/c/a_0.java`
   (Dialog'suz overlay denetleyicisi), UI shadow'ları `android/app/{Activity,Dialog}.java`, `android/view/{Window,WindowManager}.java`,
   `android/widget/FrameLayout.java`, `android/graphics/drawable/{Drawable,ColorDrawable}.java`. **Durum:** Tarayıcı
   testinde (PowerShell TCP harness) değiştirme henüz devreye girmedi; orijinal TachiyomiX `a_0` show yolunda stub
   View/WebView çağrılarında patlayıp "Captcha cancelled"a düşüyor (ActivityTracker sahte Activity ile açıkken). Bu yüzden
   `SuwayomiMain` sahte Activity başlatmayı şimdilik kapalı tutuyor; GUI/CLI etkileşimli captcha'da yine hızlı ve net
   "Captcha needs interaction" (Türkçe) mesajı veriyor. Sıradaki adım: `keiyoushi.c.a_0`'nın ExtensionClassLoader'dan
   neden geçmediğini bulup (sınıf yükleme sırası/önbellek) overlay'i aktive etmek ve harness ile tıklama testini bitirmek. Ayrıca jarUrl'siz legacy APK'lar için
   Suwayomi'nin `dex2jar` (de.femtopedia.dex2jar) + manifest meta-data akışı eklenebilir; 183 MB'lık Suwayomi jar'ı
   ileride yalnız gerekli sınıflara indirgenebilir.
4. **Diğer Keiyoushi eklentileri + shim (sıradaki iş):** en az 5-10 farklı Keiyoushi eklentisi kurup `ext apk list` +
   `search` + `chapters` + `pages` + `image` çalıştırmak; eksik shim sınıf/metotlarını eklemek (hata mesajı
   `NoSuchMethodError`/`ClassNotFoundException`/`NoClassDefFoundError` verir). Gölge Bahçesi 1.6.4 ile ilk deneme
   yapıldı (tek kaynaklı eski jar desteği, `zstd-kmp-jvm`, `Base64`, `ContextWrapper`/`Application`/`Activity`
   hiyerarşisi eklendi); arama + bölüm listesi çalışıyor, sayfalar Turnstile WebView captcha'sına takılıyor (bkz. §5).
   Henüz eklenmemiş olası stub'lar: `eu.kanade.tachiyomi.source.Source`, `CatalogueSource`, `SChapter`/`SManga` 1.7
   alanları için eksik metotlar, `Filter.Header/Separator` sentetik kurucuları, `Page` sentetik kurucuları,
   `android.text.Html`, `org.json.*` (Android'in JSON'u).
5. **Dil filtresi + kaynak önbelleği:** şu an çok kaynaklı eklentilerde (ör. MangaDex 62 kaynak) yalnız `all/en/tr`
   gösteriliyor; kullanıcıya dil seçimi veya tümünü gösterme seçeneği ekle. Kaynak listesini diske önbelleğe al
   (şu an her açılışta jar'dan çıkarılır).
6. **Cloudflare / Turnstile WebView:** Gölge Bahçesi gibi eski TachiyomiX eklentilerinin sayfaları için gerçek çözüm
   WebView tabanlı bir captcha köprüsü (ör. gerçek Chromium/Playwright'ı Android WebView shim'i olarak sürmek ya da
   kullanıcının tarayıcıda çözdüğü Turnstile token'ını eklentinin challenge akışına aktarmak) araştırılmalı; bu
   yapılmadan o eklentilerde yalnız arama + bölüm listesi çalışır.
7. **`ext apk` komutlarına `--json` çıktı seçeneği** ve GUI hata gösterimini zenginleştirme; isteğe bağlı olarak worker'ı
   eşzamanlı istekleri `id` ile eşleyerek paralelleştirme (şu an tek thread).

### B. Okuyucu / kütüphane
1. `ChapterSort.kt` (kaynak/numara/tarih/alfabetik sıralama), okundu işaretleme, yerel SQLite (SQLDelight'ın yerine
   rusqlite) ile kütüphane/ilerleme kalıcılığı.
2. Sonraki sayfayı ön yükleme (bellek önbelleği), çift sayfa / webtoon / RTL modları, zoom/pan, fit seçenekleri.
3. Çevrimdışı indirme yöneticisi (bölüm sayfalarını diske indirip yerel gibi okuma).
4. EPUB, tar/7z destekleri; AVIF/JXL/HEIF decode.
5. Yerel bölüm numaralandırmayı iyileştir (dosyaları sıralı/gerçekçi bir düzenle tanıma sok; Prologue vb.).

### C. Paketleme
- JRE'yi jlink ile küçült (`java.base`, `java.logging`, `java.xml`, `jdk.crypto.ec`, `java.net.http` vb. gerekli modüller),
  `bridge/jre` yerine koy.
- `mikeyomi.exe`'yi ikonla/sürüm bilgisiyle derle (windows_subsystem ayarı isteğe bağlı; CLI çıktısı için konsol kalsın).
- Yeni makine için `setup.cmd` (rustup + binutils adımlarını otomatikleştir).

---

## 8. Önemli komutlar (özet)

```powershell
# GUI (varsayılan ./library) veya belirli klasör
.\mikeyomi.exe "C:\path\to\library"
.\run.cmd

# Yerel
.\mikeyomi.exe library "C:\path\to\library"
.\mikeyomi.exe chapters ".\library\Test Manga"
.\mikeyomi.exe pages ".\library\Test Manga\Ch.10.cbz"
.\mikeyomi.exe export ".\library\Test Manga\Ch.10.cbz" "C:\out\ch10"
.\mikeyomi.exe identify "" "Group 2 Chapter 387" "Group 2 Chapter 386" "Group 2 Chapter 385"
.\mikeyomi.exe missing 1 2 4 5 8

# Repolar / APK eklentileri
.\mikeyomi.exe ext repo add "https://github.com/keiyoushi/extensions/raw/repo/index.pb"
.\mikeyomi.exe ext repo list
.\mikeyomi.exe ext list MangaDex          # --nsfw eklenmezse NSFW gizli
.\mikeyomi.exe ext install eu.kanade.tachiyomi.extension.all.mangadex
.\mikeyomi.exe ext installed
.\mikeyomi.exe ext uninstall <pkg>
.\mikeyomi.exe ext apk list MangaDex
.\mikeyomi.exe ext apk search MangaDex 18 "one piece"
.\mikeyomi.exe ext apk chapters MangaDex 18 "/manga/a2c1d849-af05-4bbc-b2a7-866ebb10331f" "One Piece (Official Colored)"
.\mikeyomi.exe ext apk pages MangaDex 18 "/chapter/9b730f6a-8e18-4d9c-a332-f8079cba1c8f" "Vol.76 Ch.763"
.\mikeyomi.exe ext apk image MangaDex 0 "/chapter/9b730f6a-8e18-4d9c-a332-f8079cba1c8f" "Vol.76 Ch.763" 1 out.png
#   (1 tabanlı sayfa numarası; görsel kaynağın imageRequest isteğiyle indirilir)

# Script eklentileri
.\mikeyomi.exe ext scripts install "examples\mangadex"
.\mikeyomi.exe ext scripts new mysite "My Site" "https://example.org"
.\mikeyomi.exe ext scripts list
.\mikeyomi.exe ext scripts search mangadex "one piece"
.\mikeyomi.exe ext scripts chapters mangadex "<manga_url>"
.\mikeyomi.exe ext scripts pages mangadex "<chapter_url>"
.\mikeyomi.exe ext scripts remove mangadex

# Geliştirme
.\test.cmd          # Rust testleri (34 test; GNU toolchain varsa onu, yoksa varsayılan/MSVC toolchain'i kullanır)
.\build.cmd         # release derleme + exe kopyalama
bridge\build_bridge.cmd   # ESKİ/fallback Java shim'ini yeniden derle (bridge/src → bridge/classes)
bridge\build_suwayomi.cmd # AKTİF worker'ı (SuwayomiMain + shadow sınıflar) yeniden derle (suwayomi-src → suwayomi-classes)
# MIKEYOMI_BRIDGE_LOG=1 ile worker'ın stderr'i (eklenti logları) konsola basılır; MIKEYOMI_BRIDGE_DEBUG=1 fazladan
# teşhis satırları yazar.
```

Okuyucu kısayolları: `←/→`, `Boşluk`, `PgUp/PgDn` sayfa; `P/N` bölüm; `Home/End`; `F` genişliğe/yüksekliğe sığdır;
görselin sol/sağ kenarına tıklama sayfa çevirir.

---

## 9. Orijinal kaynak eşlemesi (port referansları)

| Mikeyomi (Kotlin, `mikeyomi-main/`) | Rust/Java karşılığı (`mikeyomi/`) |
|---|---|
| `domain/.../chapter/service/ChapterRecognition.kt` | `src/chapter_recognition.rs` |
| `domain/.../chapter/service/MissingChapters.kt` | `src/chapter_recognition.rs` (alt fonksiyonlar) |
| `source-local/.../LocalSource.kt`, `io/Format.kt`, `io/Archive.kt`, `io/LocalSourceFileSystem.kt` | `src/local.rs` |
| `app/.../reader/loader/DirectoryPageLoader.kt`, `ArchivePageLoader.kt` | `src/local.rs` (`list_pages`, `natural_cmp`) |
| `core/common/.../ImageUtil.kt` (`isImage`, `findImageType`) | `src/local.rs` (`is_image_name`, `sniff_image`) |
| `data/.../extension/service/ExtensionStoreService.kt` | `src/extensions.rs` (`fetch_store`, `fetch_extensions`) |
| `data/.../extension/model/NetworkExtensionStore.kt`, `NetworkLegacyExtension.kt`, `NetworkLegacyExtensionRepo.kt` | `src/extensions.rs` (ayrıştırıcılar) |
| `data/.../extension/repository/ExtensionStoreRepositoryImpl.kt` | `src/extensions.rs` (repos.tsv / installed.tsv) |
| `app/.../extension/util/ExtensionLoader.kt` (yükleme/çalıştırma) | `bridge/` + `src/apk_bridge.rs` (JVM köprüsü) |
| `source-api/.../Source.kt`, `ConfigurableSource.kt`, `SourceFactory.kt`, `online/HttpSource.kt`, `model/*.kt` | `bridge/src/eu/kanade/tachiyomi/source/...` (Java shim) |
| `core/common/.../network/NetworkHelper.kt`, `AppInfo.kt`, `interceptor/*` | `bridge/src/eu/kanade/tachiyomi/network/...`, `AppInfo.java` |
| Compose ekranları / ViewModel'ler | `src/gui.rs` (egui) |
| TachiyomiX `keiyoushi/*` (extension-lib 1.6) | Her eklenti jar'ının içinde gelir; shim onu host gibi karşılar |

Orijinal kaynak bu zip'in yanında `mikeyomi-main.zip` olarak da verildi (açılmış hali olmadan da referans için yeterli).

---

## 10. Zip içeriği ve dışında kalanlar

Zip: `mikeyomi/` (bu dosya dahil; `src`, `bridge` tümüyle [jre, libs, classes, src, ecj.jar, build_bridge.cmd],
`examples`, `library`, `Cargo.toml`, `Cargo.lock`, `README.md`, `DEVAM.md`, `build.cmd`, `test.cmd`, `run.cmd`,
`mikeyomi.exe`) + `mikeyomi-main.zip` (orijinal Mikeyomi kaynağı).

Dışarıda: `mikeyomi/target/` (~3 GB, yeniden derlenir), `%LOCALAPPDATA%\mikeyomi` kullanıcı verileri (repolar, kurulu
eklentiler, script eklentileri, ilerleme).
