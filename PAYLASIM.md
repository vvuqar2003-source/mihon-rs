# GitHub'da Paylaşma Rehberi

Bu depo kaynak kodu için hazırlanmıştır; büyük çalışma zamanı dosyaları (JRE ve Suwayomi JAR'ı)
`.gitignore` ile hariç tutulur ve kullanıcılar için **GitHub Releases** üzerinden ZIP olarak yayınlanır.

## 1. İlk kez GitHub'a yükleme

Git ve bir GitHub hesabı gerekir. Proje klasöründe PowerShell açın:

```powershell
git init
git add .
git status
git commit -m "Mikeyomi v0.3.3"
git branch -M main
git remote add origin https://github.com/KULLANICI/mikeyomi.git
git push -u origin main
```

- `git status` çıktısında `target/`, `*.exe`, `bridge/jre/` veya
  `bridge/suwayomi/Suwayomi-Server-v2.4.2373.jar` görünmemelidir (`.gitignore` engeller).
- GitHub'da yeni bir **public** depo oluşturup yukarıdaki adresi ona göre değiştirin.
- Depo lisansı otomatik olarak `LICENSE` dosyasından (Apache-2.0) algılanır.

## 2. Release ZIP'ini oluşturma

Gerekenler yerel olarak mevcut olmalıdır:

- `bridge/jre/` (BellSoft Liberica JRE 21)
- `bridge/suwayomi/Suwayomi-Server-v2.4.2373.jar`
- Derlenmiş köprü sınıfları: `bridge/classes/`, `bridge/libs/`, `bridge/suwayomi-classes/`,
  `bridge/suwayomi-overlay-classes/`
- Windows çeviri özelliği için: `models/` klasörü (tespit/inpainting/OCR ONNX modelleri ve sözlükleri) ile
  `translate-runtime/` içindeki `DirectML.dll`, `dxcompiler.dll`, `dxil.dll`, `webgpu_dawn.dll` dosyaları
- Linux arşivi için aynı `models/` klasörü (`packaging/package_linux.py` tarafından eklenir; Windows DLL'leri
  Linux arşivine girmez, ONNX Runtime CPU üzerinde statik çalışır)

Paketi üretmek için:

```powershell
powershell -ExecutionPolicy Bypass -File .\package_release.ps1
```

- Varsayılan sürüm `0.3.3`'dir; farklı sürüm için: `-Version 0.3.4`
- Sadece yeniden paketlemek (derlemeden): `-SkipBuild`
- Sonuçlar `dist/` klasörüne yazılır:
  - `dist\mikeyomi-windows-x64-0.3.3.zip` (~350-400 MB)
  - `dist\mikeyomi-windows-x64-0.3.3-SHA256SUMS.txt`
- Script derleme için `cargo build --release` çalıştırır; kuruluysa GNU/MinGW araç zincirini, değilse
  varsayılan (ör. MSVC) toolchain'i kullanır. `target/release/mikeyomi.exe` pakete girer.

ZIP içeriği:

```text
mikeyomi-windows-x64/
  mikeyomi.exe
  DirectML.dll
  dxcompiler.dll
  dxil.dll
  webgpu_dawn.dll
  run.cmd
  README.md
  README.en.md
  RELEASE_NOTES.md
  KURULUM.md
  KURULUM.en.md
  LICENSE
  THIRD_PARTY_NOTICES.md
  PAYLASIM.md
  VERSION.txt
  models/
    detection/ inpainting/ ocr/
  library/
    OKUBENI.txt
  bridge/
    classes/
    libs/
    jre/
    suwayomi-classes/
    suwayomi-overlay-classes/
    suwayomi/
      Suwayomi-Server-v2.4.2373.jar
      libs/
```

Linux arşivi (`dist/mikeyomi-linux-x64-0.3.3.tar.gz`) `packaging/package_linux.py` ile üretilir;
çeviri modelleri (`models/`) Linux arşivine de eklenir; Windows DLL'leri Linux arşivine girmez.

Kullanıcı verileri (`%LOCALAPPDATA%\mikeyomi`), `library/`, indirilenler veya eklenti APK/JAR'ları
ZIP'e ve repoya **girmez**.

## 3. GitHub Release yayınlama

1. GitHub depo sayfasında **Releases → Draft a new release** seçin.
2. **Choose a tag**: `v0.3.3` yazıp yeni etiket oluşturun.
3. **Release title**: `Mikeyomi v0.3.3 - Windows & Linux x64`
4. **Describe this release** alanına kısa bir açıklama ekleyin (örnek aşağıda).
5. `dist` klasöründeki `.zip` ve `-SHA256SUMS.txt` dosyalarını sürükleyip bırakın.
6. **Publish release** deyin.

Örnek açıklama:

```markdown
Windows 10/11 x64 için taşınabilir paket. Java veya Rust kurmanız gerekmez.

1. ZIP'i bir klasöre tamamen çıkarın.
2. `run.cmd` dosyasını çalıştırın (SmartScreen uyarısında "Daha fazla bilgi → Yine de çalıştır").
3. Uzantılar için: Göz At → uzantı yönetimi → Extensions → depo URL'si ekleyin.

Ayrıntılar: `KURULUM.md` • Değişiklikler: `README.md` / `DEVAM.md`
```

## 4. Sonraki sürümler

1. Değişiklikleri commit edip `git push` yapın.
2. Sürüm numarasını `Cargo.toml` içinde güncelleyin (isteğe bağlı).
3. `.\package_release.ps1 -Version 0.3.3` çalıştırın.
4. Yeni tag (`v0.3.3`) ile Release oluşturup yeni ZIP ve SHA256 dosyasını yükleyin.
   Eski release'leri silmeyin; kullanıcılar geri dönmek isteyebilir.

## 5. Yasal / lisans kontrol listesi

- `LICENSE` (Apache-2.0) repoda ve ZIP'te kalmalı.
- `THIRD_PARTY_NOTICES.md` repoda ve ZIP'te kalmalı.
- `bridge/suwayomi-src/` ve `bridge/suwayomi-overlay-src/` kaynakları repoda kalmalı (MPL 2.0 değiştirilmiş
  dosyalar); `bridge/suwayomi/...jar` yalnızca Release ZIP'inde dağıtılır.
- JRE'nin `bridge/jre/legal/` klasörü ZIP'te korunur; JRE GPLv2 + Classpath Exception ile dağıtılır.
- Üçüncü taraf manga eklentileri paketlenmez; kullanıcılar kendi depolarını ekler.
- Exe imzasız olduğu için SmartScreen uyarısı normaldir; ileride kod imzalama sertifikası alırsanız
  `mikeyomi.exe` dosyasını imzalayıp sonra ZIP'i yeniden üretin.

## English quick guide

1. Create an empty public GitHub repository, then run:

   ```powershell
   git init
   git add .
   git commit -m "Mikeyomi v0.3.3"
   git branch -M main
   git remote add origin https://github.com/YOUR_USER/mikeyomi.git
   git push -u origin main
   ```

2. Build/package the Windows release locally:

   ```powershell
   powershell -ExecutionPolicy Bypass -File .\package_release.ps1 -Version 0.3.3
   ```

3. On GitHub open **Releases → Draft a new release**, create tag `v0.3.3`, and upload both files
   from `dist/` (`mikeyomi-windows-x64-0.3.3.zip` and `-SHA256SUMS.txt`). Use `RELEASE_NOTES.md` as
   the release description (English + Turkish notes are included).

The repository contains source code and license/notice files only. The release ZIP contains the
executable, docs and the runtime under `bridge/`. Never commit `target/`, `*.exe`, `dist/`,
`bridge/jre/`, the Suwayomi runtime JAR, or `%LOCALAPPDATA%\mikeyomi` user data.
