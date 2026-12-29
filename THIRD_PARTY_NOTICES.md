# Third-Party Notices & Attributions

This repository (`shimeji-asuna-rust`) is an **unofficial, independent Rust reimplementation** of a desktop mascot application inspired by **Shimeji** and **Shimeji-ee**. It is **not affiliated with, endorsed by, or officially connected to** the original Shimeji / Shimeji-ee authors, *Sword Art Online*, *MiSide*, or their respective copyright and trademark holders.

---

## 1. Original Shimeji (Group Finity / Yuki Yamada)

The core desktop mascot concept and XML behavior/action conventions (`actions.xml`, `behaviors.xml`) were originally created by **Yuki Yamada (Group Finity)** under the zlib/libpng-style license. This Rust rewrite does not redistribute the original Java source code or JAR binaries.

---

## 2. Shimeji-ee (Shimeji-ee Group / Kilkakon / TigerHix)

This project supports Shimeji-ee-compatible configuration files (`conf/Mascot.xsd`, `conf/schema*.properties`, `conf/language*.properties`, and mascot XML conventions). Per the original `licence.txt` distributed with Shimeji-ee:

### Shimeji-ee Group (BSD 2-Clause License)

```text
Copyright (c) Shimeji-ee Group
All rights reserved.

Redistribution and use in source and binary forms, with or without modification, are permitted provided that the following conditions are met:

Redistributions of source code must retain the above copyright notice, this list of conditions and the following disclaimer.

Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the following disclaimer in the documentation and/or other materials provided with the distribution.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### Kilkakon & TigerHix

- **Kilkakon** (`https://kilkakon.com`) — Shimeji-ee enhancements and maintenance.
- **TigerHix** — earlier community improvements referenced by Shimeji-ee.

---

## 3. Java-Only Components NOT Included in This Rewrite

The original Java `licence.txt` also listed two Java-specific dependencies that are **not used, linked, or redistributed** in `shimeji-asuna-rust`:

- **NimROD Look And Feel** (Nilo J. González — LGPL-3.0): replaced by a native Rust `tiny-skia` + `ab_glyph` menu renderer and `eframe`/`egui` Settings Studio. Only theme color keys remain compatible with `.properties` config files.
- **Java i18n classes** (John O'Conner — MIT): replaced by a clean-room Rust `.properties` and TOML locale loader in `asuna-core`.

---

## 4. Character Assets & Disclaimer

The mascot, sprites, and icons (including `img/` and `asuna.ico`) depict an **original AI-generated character** created using the designs of Asuna (*Sword Art Online*) and Mita (*MiSide*) solely as visual reference and inspiration. The character is **not** Asuna from *Sword Art Online* nor Mita from *MiSide*, and this project has **no affiliation** with *Sword Art Online*, *MiSide*, or their respective copyright and trademark holders.

These character assets and sprites are **excluded from the repository's MIT License**, which covers strictly the Rust source code (`crates/`), build scripts, and project documentation.
