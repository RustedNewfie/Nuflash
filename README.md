# Nuflash - E-Ink Reader Firmware Flasher

<p align="center">
  <img src="assets/banner.png" alt="Nuflash - E-Ink Reader Firmware Flasher banner" width="100%">
</p>

<p align="center">
  <a href="#features">Features</a> · <a href="#download-and-install">Download</a> · <a href="#requirements-and-building-on-macos-windows--linux">Build</a> · <a href="#documentation">Documentation</a>
</p>

<p align="center">
  <a href="https://github.com/RustedNewfie/Nuflash/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/RustedNewfie/Nuflash/ci.yml?style=flat-square&label=CI&color=black" alt="CI"></a> <a href="https://github.com/RustedNewfie/Nuflash/releases/latest"><img src="https://img.shields.io/github/v/release/RustedNewfie/Nuflash?style=flat-square&label=release&color=black" alt="Latest release"></a> <a href="https://github.com/RustedNewfie/Nuflash/releases"><img src="https://img.shields.io/github/downloads/RustedNewfie/Nuflash/total?style=flat-square&label=downloads&color=grey" alt="Downloads"></a> <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-black?style=flat-square" alt="License: MIT"></a> <img src="https://img.shields.io/badge/Rust-1.95%2B-black?style=flat-square" alt="Rust"> <img src="https://img.shields.io/badge/macOS%20%7C%20Windows%20%7C%20Linux-grey?style=flat-square" alt="macOS, Windows, Linux"> <img src="https://img.shields.io/badge/i18n-44_languages-black?style=flat-square" alt="44 languages">
</p>

A native **macOS, Windows 11/10 & Linux** desktop GUI written in Rust (`eframe`/`egui`), designed as a companion to [Nuflow](https://github.com/RustedNewfie/Nuflow), [Nufolio](https://github.com/RustedNewfie/Nufolio) and [Nuframe](https://github.com/RustedNewfie/Nuframe) — see also the [RustedNewfie website](https://rustednewfie.github.io/). Nuflash is built to back up, flash, repair and verify firmware on ESP32-C3, ESP32-S3 and ESP32-S31 pocket e-ink readers (Xteink X3/X4 family, Metalio E-INK4 / E-INK4 Plus, Seeed reTerminal Sticky, M5PaperMono, BOOX Picco, Murphy M4 and generic ESP32-C3/S3 boards), with a catalog of 12 community firmwares and a 44-language E-Ink GUI. An interactive browser **Web Preview** (`src/`, React + Vite) mirrors the workflows without hardware.

> **Status — v0.0.1-beta, read this first:** the native app now talks to real hardware **read-only** (phase 1 of `RS-02`): it can detect serial ports, identify a connected reader (chip, flash size, MAC, partition table) and create a full/partial flash backup with SHA-256 manifest via the `espflash` 4.7 adapter. **It cannot flash, erase or repair yet** — write paths are not enabled in this build, and the read-only path is **not yet verified on physical devices** (first target: Metalio E-INK4 Plus). The Web Preview remains a simulation. For real writes, use your reader vendor's or firmware project's own flashing tool — and always make a full backup first.

> **Warning — flashing is risky:** Writing firmware to an ESP32 reader can cause data loss, boot loops, corrupted partition tables or a permanently bricked device. Always create a **full flash backup** (`0x0` to full chip size) before writing anything, use a data-capable USB-C cable, and proceed entirely at your own responsibility.

## Features

**Working today**

- **Device & firmware catalogs** — 12 reader profiles (Xteink X3, X4, X4 Pro, X4 Classic (v2), Seeed reTerminal Sticky, M5PaperMono, BOOX Picco, EEGO A4, Metalio E-INK4, Metalio E-INK4 Plus, Murphy M4, generic ESP32-C3/S3) and 12 firmwares ([CrossPoint Reader](https://github.com/crosspoint-reader/crosspoint-reader), [CrossInk](https://github.com/uxjulia/CrossInk), [Papyrix Reader](https://github.com/bigbag/papyrix-reader), [Newt](https://github.com/VargasDevelopment/newt), [CrossInk X-Ray](https://github.com/glaucon1984/crossink-xray), [Inx-Pro](https://github.com/obijuankenobiii/inx-pro), [Monoleaf](https://github.com/dochoithuvi/Monoleaf), [dpReader31](https://github.com/dephia31/dpReader31), [Kaft CrossPoint](https://github.com/maxvoltar/kaft-crosspoint), [Metalio E-INK4 Plus](https://github.com/CloudZao/Metalio-E-INK4-Plus), [Biscuit](https://github.com/yattsu/biscuit), [Witchhunt Reader](https://github.com/jpirnay/witchhunt-reader)), searchable/filterable by chip family in both UIs.
- **Firmware image validation** — standalone and merged ESP-IDF images are fully checked before any write is planned: `0xE9` header, chip ID, `flash_mode`/`flash_size`/`flash_freq` codes, segment bounds, XOR checksum, `0xFF` tail, appended SHA-256, embedded app and `otadata` CRCs, partition-table MD5, label rules and flash-capacity bounds. The native app validates selected `.bin` files on a background thread; the Web Preview inspects uploads in-browser and shows the equivalent shell-quoted `esptool` command.
- **Flash planning & partition repair planning** — merged (`0x0`) and split ESP-IDF layouts (bootloader, `0x8000` partition table, `0xE000` otadata, `0x10000` app) with deterministic ascending-offset segment order, bootloader/app-slot guards, and partition-layout repair rules aligned with [`crosspointreader.com/debug`](https://crosspointreader.com/debug) (`>= 0x9000` offsets, sector-aligned sizes, unique labels).
- **Read-only hardware detect/identify/backup (native app)** — real serial-port discovery, chip/flash-size/MAC/revision identification, partition-table readout, and streaming backup (progress, cancellation, transient-read retries, SHA-256, atomic `.bin` + `.manifest.json` with rollback) through the `espflash` 4.7 adapter (`EspflashTransport`, on by default; `--no-default-features` builds mock-only). Backup length comes from the probed flash size, and ESP32-S31 may be identified/backed up read-only while its writes stay gated. Not yet hardware-verified.
- **Simulated flash flows** — the complete `FlashTransport` flash state machine exercised end-to-end against `MockTransport` in tests and rehearsable in both UIs, including the explicit brick-risk acknowledgement gate.
- **44-language UI, RTL & themes** — complete 44-locale registry in the native crate and Web Preview, RTL layout for Arabic/Hebrew/Persian with LTR isolation for technical strings, Paper Light / Obsidian Dark themes, persisted preferences, accessible tooltips.
- **Tests** — 74 Rust unit/corpus tests plus 16 Web Preview tests, including the shared 28-case flashing corpus (`tests/corpus/firmware_corpus.json`).

**Pending (not working yet)**

- **Hardware writes (`RS-02` phases 2–4)** — flash, verify-after-write and partition repair over the live adapter, after read-only verification on physical readers (starting with Metalio E-INK4 Plus). `ESP32-S31` writes stay gated until verified.
- Native `egui` BiDi text shaping (`RS-21`) and native-speaker review of the 44 locales.

## Download and install

No public release has been published yet (`v0.0.1-beta` is the in-development version). The release workflow produces the assets below; this table will link the first published release when it exists. Verify downloads against `SHA256SUMS.txt` from the same release.

| Platform | Asset |
| :--- | :--- |
| macOS (Apple Silicon + Intel) | `nuflash-0.0.1-beta-universal-apple-darwin.dmg` |
| macOS (Apple Silicon) | `nuflash-0.0.1-beta-aarch64-apple-darwin.dmg` |
| macOS (Intel) | `nuflash-0.0.1-beta-x86_64-apple-darwin.dmg` |
| Windows 11/10 (x64, installer) | `nuflash-0.0.1-beta-x86_64-pc-windows-msvc-setup.exe` |
| Windows 11/10 (x64, portable) | `nuflash-0.0.1-beta-x86_64-pc-windows-msvc.zip` |
| Windows (ARM64, portable) | `nuflash-0.0.1-beta-aarch64-pc-windows-msvc.zip` |
| Linux (x86_64, AppImage) | `nuflash-0.0.1-beta-x86_64-unknown-linux-gnu.AppImage` |
| Linux (x86_64, tarball) | `nuflash-0.0.1-beta-x86_64-unknown-linux-gnu.tar.gz` |
| Linux (aarch64, AppImage) | `nuflash-0.0.1-beta-aarch64-unknown-linux-gnu.AppImage` |
| Linux (aarch64, tarball) | `nuflash-0.0.1-beta-aarch64-unknown-linux-gnu.tar.gz` |
| Checksums | `SHA256SUMS.txt` |

### macOS

Open the `.dmg` and drag **Nuflash.app** to **Applications**. Builds are ad-hoc signed and **not notarized**, so Gatekeeper blocks the first launch: on macOS 15+, open **System Settings → Privacy & Security**, scroll to the message about `Nuflash.app` being blocked, click **Open Anyway** and confirm. On older macOS, **Control-click** (right-click) `Nuflash.app` in Finder, choose **Open**, and confirm. If the app only bounces in the Dock without any dialog, clear the quarantine flag in Terminal: `xattr -dr com.apple.quarantine /Applications/Nuflash.app`.

### Windows

Run the `-setup.exe` installer (Inno Setup) or unzip the portable archive anywhere and run `nuflash.exe`. Builds are unsigned, so SmartScreen may warn on first launch: choose **More info → Run anyway** only if you downloaded the file from this repository's releases and the checksum matches.

### Linux

AppImage: `chmod +x nuflash-*.AppImage && ./nuflash-*.AppImage` (needs FUSE or `--appimage-extract-and-run`). Tarball: extract and run `./nuflash`. For serial-port access once hardware support lands, add your user to the `dialout`/`uucp` group or grant the device node with `sudo setfacl -m u:$USER:rw /dev/ttyACM0`.

## Requirements and building on macOS, Windows & Linux

- **Rust toolchain:** [https://rustup.rs](https://rustup.rs) (1.95+, per `rust-version` in `Cargo.toml`; `espflash` 4.7 requires exactly 1.95). `Cargo.lock` is committed; CI builds with `--locked`.
- **Web Preview:** [Bun](https://bun.sh) with the committed `bun.lock` (`bun install --frozen-lockfile`).

```sh
git clone https://github.com/RustedNewfie/Nuflash.git
cd Nuflash
cargo run --release -p nuflash-app
```

### macOS packaging

```sh
bash scripts/build-universal.sh   # universal + apple-silicon + intel DMGs in dist/
```

DMGs are ad-hoc signed with the styled background (`assets/dmg_background.png`) and drag-to-Applications layout, matching Nuflow/Nufolio/Nuframe; Developer ID signing/notarization hooks activate when the corresponding secrets/environment are configured (`scripts/build-macos-dmg.sh`). Single-arch: `bash scripts/build-macos-dmg.sh arm64|x86_64|universal [--skip-build]`.

### Windows packaging

- **Inno Setup 6:** `choco install innosetup` (or from [jrsoftware.org](https://jrsoftware.org/isinfo.php))

```powershell
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/build-windows.ps1 -RequireInstaller
```

Produces the portable `dist\nuflash-0.0.1-beta-x86_64-pc-windows-msvc.zip` and the installer `dist\nuflash-0.0.1-beta-x86_64-pc-windows-msvc-setup.exe` (via `installer/windows/nuflash.iss`).

### Linux packaging

- **System development libraries:** `libgtk-3-dev`, `libxkbcommon-dev`, `libudev-dev`, `pkg-config` (plus Wayland/X11/GL dev packages as in CI)

```sh
bash scripts/build-appimage.sh   # dist/nuflash-0.0.1-beta-<arch>-unknown-linux-gnu.AppImage
```

Uses the Freedesktop entry `installer/linux/io.github.rustednewfie.nuflash.desktop` and AppStream metadata `installer/linux/io.github.rustednewfie.nuflash.metainfo.xml`, with a SHA-256-pinned `appimagetool` (same pins as the companions).

### Web Preview

```sh
bun install --frozen-lockfile
npm test
npm run lint
npm run build
```

## Unit and regression tests

```sh
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check -p nuflash-esp --features espflash-backend --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
bash scripts/check-version-sync.sh
```

GitHub Actions (`.github/workflows/ci.yml`) runs the macOS/Windows/Linux (x86_64/aarch64) Rust jobs, Web Preview, Security Audit and MSRV (Rust 1.95) checks; Dependabot proposes weekly cargo/bun/GitHub Actions updates (patch auto-merge after green CI). A nightly macOS-only build (`.github/workflows/nightly-macos.yml`, 02:30 UTC) stores the three DMGs as non-public artifacts for 30 days. Releases are cut only from `v<version>` tags via `.github/workflows/release.yml`.

## Safety and known limitations

- **No live hardware writes yet** — see Status above. The read-only adapter never calls a write/erase API, so identify/backup cannot brick a reader; the risk-acknowledgement gate is already in place for the future write phases.
- `ESP32-S31` support is catalogued but gated until verified on hardware.
- Upstream references for memory maps and recovery flows: [`crosspoint-reader/crosspoint-tools`](https://github.com/crosspoint-reader/crosspoint-tools), [`crosspoint-reader/xteink-flasher`](https://github.com/crosspoint-reader/xteink-flasher), [`crosspointreader.com/debug`](https://crosspointreader.com/debug), [`crosspointreader.com/install`](https://crosspointreader.com/install), [`freeink.org/#software`](https://freeink.org/#software).

## Repository structure

```text
Nuflash/
├── .github/
│   ├── dependabot.yml             # Weekly cargo/bun/GitHub Actions updates
│   └── workflows/                 # ci.yml, nightly-macos.yml, dependabot-auto-merge.yml, release.yml
├── assets/                        # banner.png, icon.png/.ico, dmg_background.png
├── crates/
│   ├── nuflash-core/              # Types, validation, safety guards, corpus tests
│   ├── nuflash-esp/               # FlashTransport state machine + read-only EspflashTransport
│   ├── nuflash-catalog/           # 12 firmwares & ESP32 reader profiles
│   ├── nuflash-i18n/              # 44-language registry & tooltip lookup
│   └── nuflash-app/               # Native Rust desktop UI
├── installer/
│   ├── linux/                     # .desktop entry + AppStream metainfo (AppImage)
│   └── windows/                   # Inno Setup script (nuflash.iss)
├── public/icon.png                # Web Preview favicon/app icon (512x512)
├── scripts/                       # get-version, check-version-sync, build-universal/-macos-dmg/-appimage/-windows, generate-icns, build-all-targets
├── src/                           # Interactive Web Preview (React + Vite)
├── tests/corpus/                  # Shared flashing corpus fixtures
├── Cargo.toml                     # Rust workspace manifest (v0.0.1-beta, MSRV 1.95)
├── Cargo.lock / bun.lock          # Committed lockfiles (CI: --locked / --frozen-lockfile)
├── README.md
├── USER_GUIDE.md
├── CHANGELOG.md
├── SKILL.md
└── LICENSE
```

## Documentation

- [USER_GUIDE.md](USER_GUIDE.md) — usage guide (including what is simulated vs. live today)
- [CHANGELOG.md](CHANGELOG.md) — release notes
- [SKILL.md](SKILL.md) — engineering/safety conventions and handoff notes
- Companions: [Nuflow](https://github.com/RustedNewfie/Nuflow) · [Nufolio](https://github.com/RustedNewfie/Nufolio) · [Nuframe](https://github.com/RustedNewfie/Nuframe) · [RustedNewfie.github.io](https://rustednewfie.github.io/)

## License

**Nuflash** is licensed under the [MIT License](LICENSE).

## Author

Made by [RustedNewfie](https://github.com/RustedNewfie).
