# Third-Party Notices / Üçüncü Taraf Bildirimleri

`Mikeyomi` is licensed under the Apache License, Version 2.0 (see `LICENSE`).
`Mikeyomi` kendi kodu Apache License 2.0 ile lisanslanmıştır (`LICENSE` dosyası).

This project ports, bundles or links against the following third-party works. Their licenses
continue to apply to their respective code and binaries. / Bu proje aşağıdaki üçüncü taraf
çalışmaları port eder, paketler veya bağlar; ilgili lisanslar kendi kod ve ikili dosyaları için
geçerlidir.

## Mihon / Tachiyomi

- **Project:** https://github.com/mihonapp/mihon
- **License:** Apache License 2.0
- Parts of the Rust implementation (`src/chapter_recognition.rs`, `src/local.rs`,
  `src/extensions.rs`, UI theme colors and several domain models) are ports/adaptations of
  Mihon / Tachiyomi Kotlin code. Copyright belongs to the Mihon/Tachiyomi contributors.

## Suwayomi-Server v2.4.2373 and AndroidCompat

- **Projects:** https://github.com/Suwayomi/Suwayomi-Server and https://github.com/Suwayomi/AndroidCompat
- **License:** Mozilla Public License 2.0 (MPL-2.0)
- The embedded Java worker uses `Suwayomi-Server-v2.4.2373.jar` and modified/added Java sources
  under `bridge/suwayomi-src/` and `bridge/suwayomi-overlay-src/`. The source of those modified
  files and the build scripts (`bridge/build_suwayomi.cmd`, `bridge/build_suwayomi.sh`) are included
  in this repository. The prebuilt runtime JAR is distributed in the release archives (ZIP/TAR.GZ),
  not in the git repository.
- MPL-2.0 metinleri ve değiştirilmiş dosyaların kaynak kodu bu depodadır.

## Bundled Java runtimes

- **Windows x64:** BellSoft Liberica JRE 21.0.5+11-LTS (https://bell-sw.com/liberica-jdk/), bundled
  under `bridge/jre/`.
- **Linux x64:** the OpenJDK runtime (JAVA_VERSION 25.0.5.1) shipped with the official
  `Suwayomi-Server-v2.4.2373-linux-x64.tar.gz` distribution from
  https://github.com/Suwayomi/Suwayomi-Server/releases/tag/v2.4.2373, bundled under `bridge/jre/`.
- **License:** GPLv2 with Classpath Exception (GPL-2.0-with-classpath-exception). The runtimes are
  bundled so end users do not need to install Java. License notices are included in
  `bridge/jre/legal/`; source code is available from the respective vendors and the OpenJDK project.

## Rust crates

The executable is built from Rust crates listed with exact versions in `Cargo.lock`.
Direct dependencies (check the linked crates for their transitive dependencies):

| Crate | License |
|---|---|
| eframe / egui 0.29 | MIT OR Apache-2.0 |
| image 0.25 | MIT OR Apache-2.0 |
| regex 1 | MIT OR Apache-2.0 |
| zip 2 | MIT |
| ureq 2 | MIT OR Apache-2.0 |
| tar 0.4 | MIT OR Apache-2.0 |
| rar-reader 0.1 | BSD-2-Clause (port of libarchive RAR readers; see its NOTICE/LICENSE) |
| sevenz-rust2 0.28 | Apache-2.0 |
| serde_json 1 | MIT OR Apache-2.0 |
| flate2 1 | MIT OR Apache-2.0 |
| rhai 1 | MIT OR Apache-2.0 |
| url 2 | MIT OR Apache-2.0 |
| chrono 0.4 | MIT OR Apache-2.0 |
| native-tls / schannel (via ureq, Windows) | MIT OR Apache-2.0 |
| rustls / webpki-roots (via ureq, Linux) | MIT OR Apache-2.0 |
| x11-dl / wayland-client / glutin (via eframe, Linux) | MIT |
| ort 2.0.0-rc.10 (ONNX Runtime bindings, translation) | MIT OR Apache-2.0 |
| ndarray 0.16 (via ort, translation) | MIT OR Apache-2.0 |
| imageproc 0.25 (translation) | MIT |
| ab_glyph 0.2 (translation) | MIT OR Apache-2.0 |
| ar-reshaper 1.5 (translation) | MIT |
| unicode-bidi 0.3 (translation) | MIT OR Apache-2.0 |

## Translation core, models and runtime DLLs (Windows and Linux)

- **comic-translate-core / translate-core:** Rust source under `translate-core/` derived from the
  Comic Translate Rust core (on-device RT-DETR-v2 text/bubble detection, PP-OCRv5/v6 recognition,
  AOT-GAN inpainting, outlined text rendering, Google/OpenAI/DeepL bridge). It is part of this
  project's Apache-2.0 source tree; the upstream Comic Translate project is
  https://github.com/ogkalu2/comic-translate.
- **ONNX Runtime:** https://github.com/microsoft/onnxruntime (MIT License). Linked into the Windows
  executable via the `ort` crate with the DirectML execution provider; linked statically into the
  Linux executable from ort's prebuilt CPU ONNX Runtime library (requires the system `libstdc++6`
  and glibc 2.35+ at runtime).
- **ONNX models:** bundled in the Windows ZIP and Linux TAR.GZ under `models/` (detection
  `detector-v4-s_int8.onnx`, inpainting `aot.onnx`, OCR PP-OCRv5/PP-OCRv6 recognition models and
  dictionaries). They are inference weights used with ONNX Runtime; their upstream licenses/terms
  apply. They are excluded from the git repository.
- **Runtime DLLs (Windows only):** `DirectML.dll`, `dxcompiler.dll`, `dxil.dll` (Microsoft DirectML /
  DirectX Shader Compiler redistributables) and `webgpu_dawn.dll` (Dawn, BSD-3-Clause) are placed
  next to `mikeyomi.exe` in the Windows ZIP for GPU inference. They are excluded from the git
  repository. The Linux archive uses CPU ONNX Runtime and contains no Windows DLLs.
- **Translation text:** the default backend sends OCR-extracted text to Google Translate over HTTPS;
  an internet connection is required. No API key is bundled.
- **Translation cache:** saved pages live under `<data folder>/translations/v1/`
  (`%LOCALAPPDATA%\mikeyomi\translations\v1\` on Windows, `~/.local/share/mikeyomi/translations/v1/`
  or `$XDG_DATA_HOME/mikeyomi/translations/v1/` on Linux) and are scoped per downloads folder so
  folders with equally named chapters do not share translations.
- **Bundled fallback font:** `translate-core/assets/NotoSans-Regular.ttf` (Noto Sans, Copyright
  2018 The Noto Project Authors, SIL Open Font License 1.1; full license text in
  `translate-core/assets/NotoSans-LICENSE.txt`) is embedded as the fallback rendering font when no
  suitable system font is found (notably on minimal Linux systems).

## Android extensions

No third-party manga extension APKs/JARs are bundled in this repository or in the release archives.
Users choose and install their own extensions from repositories they configure at runtime.
Third-party extensions are not covered by this project's license.

## Language flags

The desktop interface uses a rasterized subset of [flag-icons 7.3.2](https://github.com/lipis/flag-icons).

The MIT License (MIT)

Copyright (c) 2013 Panayiotis Lipiridis

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies
of the Software, and to permit persons to whom the Software is furnished to do
so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
