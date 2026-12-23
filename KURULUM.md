# Mikeyomi Kurulumu / Installation (Windows & Linux)

## Linux x64

1. `mikeyomi-linux-x64-<sürüm>.tar.gz` dosyasını indirip çıkarın (`models/` klasörü `mikeyomi` yanında kalsın).
2. `chmod +x run.sh mikeyomi bridge/jre/bin/java` ve ardından `./run.sh` çalıştırın.
3. Gereksinim: OpenGL ve X11/Wayland destekli Linux x64 masaüstü (Ubuntu 22.04+ / Debian 12+ veya daha yeni,
   glibc 2.35+ ve libstdc++6; CPU ONNX Runtime çeviri motoru için gerekir).
   Debian/Ubuntu'da eksik kütüphaneler için:
   `sudo apt-get install -y libgl1 libegl1 libxkbcommon0 libxkbcommon-x11-0 libx11-6 libxcursor1 libxi6 libxrandr2`
4. Bulut doğrulaması (Cloudflare/Turnstile) için **Google Chrome, Chromium, Microsoft Edge veya Brave**
   kurulu olmalıdır. Java veya Rust kurmanız gerekmez.
5. Verileriniz `~/.local/share/mikeyomi` (veya `$XDG_DATA_HOME/mikeyomi`) altında tutulur.
   Yerel kütüphane yolu: `./mikeyomi "/path/to/library"`.

Ayrıntılı İngilizce kurulum: `KURULUM.en.md`.

## Windows x64

### Gereksinimler / Requirements

- Windows 10 veya Windows 11 (64-bit / x64)
- Java veya Rust kurmanız gerekmez; gerekli JRE ve köprü `bridge/` klasörüyle birlikte gelir.
- Bulut doğrulaması (Cloudflare/Turnstile) gereken eklentiler için makinede **Edge, Chrome veya Brave**
  tarayıcılarından biri kurulu olmalıdır. Program bu tarayıcıyı gerektiğinde görünmez/offscreen açar.

## Kurulum / Install

1. `mikeyomi-windows-x64-<sürüm>.zip` dosyasını indirip **tamamen** bir klasöre çıkarın.
   Sadece `mikeyomi.exe` dosyasını taşımayın; `bridge/` klasörü, `models/` klasörü ve exe yanındaki
   DLL'ler (`DirectML.dll`, `dxcompiler.dll`, `dxil.dll`, `webgpu_dawn.dll`) exe ile aynı klasörde kalmalıdır.
2. `run.cmd` dosyasına çift tıklayın (veya `mikeyomi.exe` dosyasını açın).
   `run.cmd` kütüphane klasörü olarak yanındaki `library/` klasörünü kullanır; yoksa oluşturulur.
3. Windows SmartScreen "Windows korumalı bilgisayarınızı korudu" derse **Daha fazla bilgi → Yine de çalıştır**
   seçin (dosya imzasızdır).
4. Program ilk açılışta boş bir kütüphane ve boş bir uzantı kataloğuyla gelir.

### Uygulama içi çeviri (Windows ve Linux)

Windows ZIP'i çeviri modellerini (`models/`) ve GPU çalışma zamanı DLL'lerini exe'nin yanına paketler.
Linux TAR.GZ aynı `models/` klasörünü `mikeyomi` yanına ekler ve CPU ONNX Runtime kullanır (Windows
DLL'leri gerekmez).

- Çeviri **yalnızca önceden indirilmiş bölümlerde** (etkin indirme klasöründeki CBZ dosyaları;
  Windows varsayılanı `%LOCALAPPDATA%\mikeyomi\downloads`, Linux varsayılanı
  `~/.local/share/mikeyomi/downloads`; **Ayarlar → İndirilenler** bölümünden değiştirilebilir)
  kullanılabilir. Çevrimiçi sayfalar, indirilmemiş bölümler ve yerel kütüphane klasörleri kapsam dışıdır.
- İndirilmiş bir bölümü açıp okuyucu üst çubuğundaki **Çevir** düğmesine basın (Klasik ve Masaüstü
  düzenlerinde; sayfa ve Webtoon modları desteklenir). Ya da manga detay ekranında indirilmiş bölüm
  satırındaki dairesel ilerleme düğmesine basarak bölümün tamamını okuyucuyu açmadan arka planda çevirin.
- Daire yüzdeyi, satır alt yazısı ve okuyucu üst çubuğu `çevrilen / toplam` ve kalan sayfa sayısını gösterir.
  Çalışırken daireye veya okuyucudaki **İptal** düğmesine basmak çeviriyi durdurur; tamamlanmış sayfalar korunur.
  Çöp kutusu simgesi (onaydan sonra) o bölümün kayıtlı tüm çevirilerini siler. İndirilen bölümleri silmek ve
  **Seriyi unut** işlemi de o bölümlerin kayıtlı çevirilerini kaldırır.
- Çevrilen sayfalar `<veri klasörü>/translations/v1/` altında saklanır (Windows'ta
  `%LOCALAPPDATA%\mikeyomi\translations\v1\`, Linux'ta `~/.local/share/mikeyomi/translations/v1/`;
  indirme klasörüne göre ayrılır; farklı klasörlerdeki aynı adlı bölümler çakışmaz) ve bölümü veya
  uygulamayı yeniden açtığınızda otomatik yüklenir. İndirme klasörü taşındığında kayıtlı çeviriler de
  birlikte taşınır.
- Kaynak/hedef dili **Ayarlar → Çeviri** (Klasik) veya **Ayarlar → Diller → Çeviri** (Masaüstü; varsayılan
  Japonca → Türkçe) bölümünden seçin. Metin çevirisi Google Translate kullanır, bu yüzden internet gerekir;
  tespit/OCR/inpainting cihazda ONNX Runtime ile çalışır (Windows'ta DirectML GPU, gerekirse CPU'ya düşer;
  Linux'ta CPU). İlk çeviride modeller yüklenir (birkaç saniye).

## Uzantıları ekleme / Adding extensions

1. Üst menüden **Göz At** (Browse) ekranına gidin.
2. Üst sağdaki uzantı yönetim simgesine tıklayın (**Extensions**).
3. **Repository URL (index.json / index.pb)** alanına kullanmak istediğiniz depo adresini yazıp
   **Add repository** düğmesine basın. Örnek Keiyoushi adresi:
   `https://raw.githubusercontent.com/keiyoushi/extensions/repo/index.json`
4. Katalogdan istediğiniz eklentileri **Install** ile kurun; **Göz At** ekranında kaynaklar görünecektir.
5. Dilerseniz depo eklemeden de yerel manga klasörlerinizi kütüphaneye ekleyebilirsiniz:
   `mikeyomi.exe "C:\path\to\library"`.

## Yerel manga ekleme / Adding local manga

**Desteklenen biçimler:** resim klasörleri, **CBZ/ZIP, CBR/RAR, CB7/7Z, CBT/TAR, EPUB** ve tek resim
dosyaları (JPG/JPEG, PNG, WebP, GIF, BMP, TIFF, ICO, TGA, QOI, PNM). Bir CBZ/CBR/CB7/CBT/EPUB dosyası
tek başına manga olarak açılabilir; bir manga klasörünün içine konursa o klasörün bir bölümü olur.

- **Kütüphane** ekranındaki **+** düğmesiyle dosya, klasör simgesiyle klasör seçin; **Seçilen dosyayı
  ekle** / **Seçili klasörü ekle** düğmesine basın. Klasör seçicide **Bu klasörü ekle** o an gezindiğiniz
  klasörü ekler.
- Dosya veya klasörleri dosya yöneticinizden uygulama penceresine **sürükleyip bırakın**.
- Manga klasörlerini/arşivlerini `library/` klasörüne koyun veya komut satırından yol verin:
  `mikeyomi.exe "D:\Manga\One Piece.cbz" "D:\Manga"` / `./mikeyomi "/path/manga.cbz" "/path/manga"`.
- Eklenen kaynaklar kullanıcı veri klasöründeki `local_paths.tsv` dosyasında saklanır; **Ayarlar →
  Kitaplık → Eklenen yerel kaynaklar** bölümünden kaldırılabilir. Kapaklar kapak dosyasından ya da ilk
  sayfadan otomatik çıkarılır. Tek bir mangayı diskten silmeden listeden gizlemek için detay sayfasındaki
  **Kütüphaneden sil** seçeneğini kullanın.

## Görünüm / Appearance

**Daha Fazla → Ayarlar → Görünüm** bölümünden düzen (**Klasik** veya **Masaüstü**), koyu/açık tema,
**vurgu rengi** (mavi, mor, yeşil, turuncu, pembe, turkuaz), **OLED siyah arka plan**, kapaklar için
**köşe yuvarlaklığı** (keskin, standart, yuvarlak) ve **arayüz ölçeği** (%90–130) değiştirilebilir.
**Görünüm varsayılanlarına dön** yalnızca görünüm ayarlarını sıfırlar; kütüphane ve uzantılar etkilenmez.
Okuma dilleri ve çeviri dilleri Diller sayfasında (Masaüstü) veya ilgili Ayarlar bölümlerinde (Klasik),
indirme klasörü **Ayarlar → İndirilenler** bölümündedir.

## Verileriniz / Your data

- Kütüphane, ayarlar, okuma ilerlemesi, indirilen bölümler ve eklentiler kullanıcı profilinde tutulur:
  `%LOCALAPPDATA%\mikeyomi` (Linux'ta `~/.local/share/mikeyomi` veya `$XDG_DATA_HOME/mikeyomi`).
- Programı silmek için uygulamayı kapatıp bu klasörü ve uygulama klasörünü silebilirsiniz.
- İndirilen bölümler etkin indirme klasöründe (Windows varsayılanı `%LOCALAPPDATA%\mikeyomi\downloads`,
  Linux varsayılanı `~/.local/share/mikeyomi/downloads`; **Ayarlar → İndirilenler** bölümünden
  değiştirilebilir) CBZ olarak saklanır.
- Çevrilmiş sayfalar `<veri klasörü>/translations/v1/` altında JPEG olarak saklanır (Windows'ta
  `%LOCALAPPDATA%\mikeyomi\translations\v1\`, Linux'ta `~/.local/share/mikeyomi/translations/v1/`).
- Yedek almak için uygulamayı kapatıp `%LOCALAPPDATA%\mikeyomi` klasörünü kopyalamanız yeterlidir.

## Sorun giderme / Troubleshooting

- **"Java bridge not found"**: `bridge` klasörü `mikeyomi.exe` ile aynı dizinde olmalıdır (yanlışlıkla
  sadece exe kopyalanmış olabilir).
- **Uzantı kataloğu boş**: Henüz depo eklenmemiştir; yukarıdaki adımla bir depo URL'si ekleyin.
- **Ekran kartı / pencere açılmıyor**: Windows sürücülerini güncelleyin; uygulama OpenGL (glow) kullanır.
- **Bazı kaynaklarda doğrulama hatası**: Edge/Chrome/Brave kurulu olduğundan emin olun ve tekrar deneyin.
- **Güvenlik doğrulaması / SHA-256**: İndirdiğiniz ZIP'in özetini yanındaki `SHA256SUMS` dosyasıyla
  karşılaştırabilirsiniz (`Get-FileHash .\mikeyomi-windows-x64-*.zip -Algorithm SHA256`).

## Lisans / License

Ayrıntılar için `LICENSE` ve `THIRD_PARTY_NOTICES.md` dosyalarına bakın. Bu pakette üçüncü taraf
manga eklentisi bulunmaz. / See `LICENSE` and `THIRD_PARTY_NOTICES.md`; no third-party manga extensions
are included in this package.
