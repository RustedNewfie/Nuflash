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

A native **macOS, Windows 11/10 & Linux** desktop GUI written in Rust (`eframe`/`egui`), designed as a companion to [Nuflow](https://github.com/RustedNewfie/Nuflow), [Nufolio](https://github.com/RustedNewfie/Nufolio) and [Nuframe](https://github.com/RustedNewfie/Nuframe) — see also the [RustedNewfie website](https://rustednewfie.github.io/). Nuflash is built to back up, flash, restore and verify firmware (full erase and partition repair are not enabled) on ESP32-C3, ESP32-S3 and ESP32-S31 pocket e-ink readers (Xteink X3/X4 family, Metalio E-INK4 / E-INK4 Plus, Seeed reTerminal Sticky, M5PaperMono, BOOX Picco, Murphy M4 and generic ESP32-C3/S3 boards), with a catalog of 12 community firmwares and a 44-language E-Ink GUI. An interactive browser **Web Preview** (`src/`, React + Vite) mirrors the workflows without hardware.

> **Status — v0.0.4-beta in development (latest published prerelease: v0.0.3-beta, 2027-01-02), read this first:** the native app talks to real hardware via the `espflash` 4.7 adapter (`RS-02`): detect/identify/backup (phase 1), **guarded firmware flashing** (phase 2) and **guarded in-app backup restore** are implemented. Flashing requires proof of a verified full backup bound to the identified device (chip, flash size, MAC, reader profile), writes only a complete selected merged image (bootloader + partition table + app) in 256 KiB chunks, and always read-back verifies. Devices reporting secure boot, flash encryption or secure download mode are refused for plain flashing/restore. **None of this is verified on physical devices yet** (first target: Metalio E-INK4 Plus) — the first real flash is a test: complete identify + full backup first, keep the backup file, and only then flash. Full erase and partition repair are **not** enabled. The Web Preview remains a simulation.

> **Warning — flashing is risky:** Writing firmware to an ESP32 reader can cause data loss, boot loops, corrupted partition tables or a permanently bricked device. Always create a **full flash backup** (`0x0` to full chip size) before writing anything, use a data-capable USB-C cable, and proceed entirely at your own responsibility.

## Features

**Working today**

- **Device & firmware catalogs** — 12 reader profiles (Xteink X3, X4, X4 Pro, X4 Classic (v2), Seeed reTerminal Sticky, M5PaperMono, BOOX Picco, EEGO A4, Metalio E-INK4, Metalio E-INK4 Plus, Murphy M4, generic ESP32-C3/S3) and 12 community firmwares retained in `nuflash-catalog` ([CrossPoint Reader](https://github.com/crosspoint-reader/crosspoint-reader), [CrossInk](https://github.com/uxjulia/CrossInk), [Papyrix Reader](https://github.com/bigbag/papyrix-reader), [Newt](https://github.com/VargasDevelopment/newt), [CrossInk X-Ray](https://github.com/glaucon1984/crossink-xray), [Inx-Pro](https://github.com/obijuankenobiii/inx-pro), [Monoleaf](https://github.com/dochoithuvi/Monoleaf), [dpReader31](https://github.com/dephia31/dpReader31), [Kaft CrossPoint](https://github.com/maxvoltar/kaft-crosspoint), [Metalio E-INK4 Plus](https://github.com/CloudZao/Metalio-E-INK4-Plus), [Biscuit](https://github.com/yattsu/biscuit), [Witchhunt Reader](https://github.com/jpirnay/witchhunt-reader)). The Flash tab selects the target reader and local merged `.bin` image directly (the redundant Firmware Image preset picker was removed).
- **Sibling E-Ink interface** — Paper Light / Obsidian Dark themes, Bitter Pro + DejaVu Sans, Lucide icons, top header with Flash/Backup/Debug & Repair tabs and Settings/About windows at the top-right (no sidebar; matching two-column Flash tab with warning banner + Backup First shortcut, device/boot-mode/memory-map card, and inverted Flash Output console; matching centered two-card Backup tab with 3-column Target Reader / Backup Scope / Serial Port row, command preview box, and Saved Backup & Device Status card; matching Debug & Repair tab with Validate Repair Plan check, reference partition map, detected serial ports; Nufolio-parity Settings and About dialogs), in both the native app and Web Preview.
- **Firmware image validation** — standalone and merged ESP-IDF images are fully checked before any write is planned: `0xE9` header, chip ID, `flash_mode`/`flash_size`/`flash_freq` codes, segment bounds, XOR checksum, `0xFF` tail, appended SHA-256, embedded app and `otadata` CRCs, partition-table MD5, label rules and flash-capacity bounds. The native app validates selected `.bin` files on a background thread; the Web Preview inspects uploads in-browser and shows the equivalent shell-quoted `esptool` command.
- **Flash planning & partition repair planning** — merged (`0x0`) and split ESP-IDF layouts (bootloader, `0x8000` partition table, `0xE000` otadata, `0x10000` app) with deterministic ascending-offset segment order, bootloader/app-slot guards, and partition-layout repair rules aligned with [`crosspointreader.com/debug`](https://crosspointreader.com/debug) (`>= 0x9000` offsets, sector-aligned sizes, unique labels).
- **Read-only hardware detect/identify/backup (native app)** — real serial-port discovery, chip/flash-size/MAC/revision identification, partition-table readout, and streaming backup (progress, cancellation, transient-read retries, SHA-256, atomic `.bin` + `.manifest.json` with rollback) through the `espflash` 4.7 adapter (`EspflashTransport`, on by default; `--no-default-features` builds mock-only). Backup length comes from the probed flash size. Not yet hardware-verified.
- **Guarded hardware flashing (native app, merged images)** — `execute_flash_guarded` enforces, in code rather than only in the UI: device identified this session and matching the plan (chip + flash size), image integrity/chip-ID and expected SHA-256 checks, complete merged images whose embedded partition table/app are validated (split app/data segments, when used, must fit the plan/device partition table), and proof of a full-flash backup of that device re-hashed immediately before writing (no override). Writes go through espflash `write_bin_to_flash` with its MD5 verify on and skip-identical off; Nuflash then read-back verifies every segment byte-for-byte. Full erase and partition repair plans are refused in this phase. ESP32-S31 is enabled (ROM chip ID 32 per espflash) under the same guardrails. Not yet hardware-verified.
- **Simulated flash flows** — the Web Preview rehearses the full flow as a labelled simulation; the state machine is exercised end-to-end against `MockTransport` in tests.
- **44-language UI, RTL & themes** — complete 44-locale registry in the native crate and Web Preview, RTL layout for Arabic/Hebrew/Persian with LTR isolation for technical strings, sibling monochrome E-Ink Paper Light / Obsidian Dark themes (zero rounding, hairline borders, inverted selection), Bitter Pro Regular/Bold + DejaVu Sans fallback typography, Lucide icons, persisted preferences, accessible tooltips.
- **Tests** — all Rust unit/corpus test suites live in `tests/` (`tests/nuflash_*.rs`, incl. seeded parser-mutation and fault-injection transport tests) plus Web Preview tests, including the shared 28-case flashing corpus (`tests/corpus/firmware_corpus.json`).

**Pending (not working yet)**

- **Hardware verification + repair (`RS-02` phases 3–4)** — verify identify/backup/flash on physical readers (starting with Metalio E-INK4 Plus), split-segment flashing from the native UI, then full erase / partition repair over the live adapter.
- Native `egui` BiDi text shaping (`RS-21`) and native-speaker review of the 44 locales.

## Download and install

Latest published prerelease: [**v0.0.3-beta**](https://github.com/RustedNewfie/Nuflash/releases/tag/v0.0.3-beta) — 15 files, same build set as the companion apps (7 binaries, per-file `*.sha256` checksums, and `SHA256SUMS.txt`). Verify downloads against the per-file `*.sha256` or `SHA256SUMS.txt` from the same release.

| Platform | Asset |
| :--- | :--- |
| macOS (Apple Silicon + Intel) | [Nuflash-0.0.3-beta-universal.dmg](https://github.com/RustedNewfie/Nuflash/releases/download/v0.0.3-beta/Nuflash-0.0.3-beta-universal.dmg) |
| macOS (Apple Silicon) | [Nuflash-0.0.3-beta-apple-silicon.dmg](https://github.com/RustedNewfie/Nuflash/releases/download/v0.0.3-beta/Nuflash-0.0.3-beta-apple-silicon.dmg) |
| macOS (Intel) | [Nuflash-0.0.3-beta-intel.dmg](https://github.com/RustedNewfie/Nuflash/releases/download/v0.0.3-beta/Nuflash-0.0.3-beta-intel.dmg) |
| Windows 11/10 (x64, installer) | [Nuflash-0.0.3-beta-windows-x64-setup.exe](https://github.com/RustedNewfie/Nuflash/releases/download/v0.0.3-beta/Nuflash-0.0.3-beta-windows-x64-setup.exe) |
| Windows 11/10 (x64, portable) | [Nuflash-0.0.3-beta-windows-x64-portable.zip](https://github.com/RustedNewfie/Nuflash/releases/download/v0.0.3-beta/Nuflash-0.0.3-beta-windows-x64-portable.zip) |
| Linux (x86_64, AppImage) | [Nuflash-0.0.3-beta-linux-x86_64.AppImage](https://github.com/RustedNewfie/Nuflash/releases/download/v0.0.3-beta/Nuflash-0.0.3-beta-linux-x86_64.AppImage) |
| Linux (aarch64, AppImage) | [Nuflash-0.0.3-beta-linux-aarch64.AppImage](https://github.com/RustedNewfie/Nuflash/releases/download/v0.0.3-beta/Nuflash-0.0.3-beta-linux-aarch64.AppImage) |
| Checksums | [SHA256SUMS.txt](https://github.com/RustedNewfie/Nuflash/releases/download/v0.0.3-beta/SHA256SUMS.txt) |

### macOS

**Recommended — Homebrew:**

```bash
brew install --cask rustednewfie/tap/nuflash
```

This installs **Nuflash.app** into **Applications** and launches without a Gatekeeper prompt. Builds are ad-hoc signed and **not notarized**; the cask strips the macOS quarantine flag (`com.apple.quarantine`) from the installed app, which is why no **Open Anyway** step is needed. Only install from this tap if you trust this repository's releases — Homebrew verifies the download against the cask's pinned SHA-256 checksum.

**Alternative — DMG:** open the `.dmg` from the table above and drag **Nuflash.app** to **Applications**. Because the build is ad-hoc signed and **not notarized**, Gatekeeper blocks the first launch: on macOS 15+, open **System Settings → Privacy & Security**, scroll to the message about `Nuflash.app` being blocked, click **Open Anyway** and confirm. On older macOS, **Control-click** (right-click) `Nuflash.app` in Finder, choose **Open**, and confirm. If the app only bounces in the Dock without any dialog, clear the quarantine flag in Terminal: `xattr -dr com.apple.quarantine /Applications/Nuflash.app`.

### Windows

Run the `-setup.exe` installer (Inno Setup) or unzip the portable archive anywhere and run `nuflash.exe`. Builds are unsigned, so SmartScreen may warn on first launch: choose **More info → Run anyway** only if you downloaded the file from this repository's releases and the checksum matches.

### Linux

AppImage: `chmod +x Nuflash-*.AppImage && ./Nuflash-*.AppImage` (needs FUSE or `--appimage-extract-and-run`). For serial-port access once hardware support lands, add your user to the `dialout`/`uucp` group or grant the device node with `sudo setfacl -m u:$USER:rw /dev/ttyACM0`.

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

DMGs are ad-hoc signed with the styled 2× Retina background (`assets/dmg_background.png`, `1320×880` @ 144 DPI / `660×440 pt`) and centered drag-to-Applications layout, matching Nuflow/Nufolio/Nuframe; Developer ID signing/notarization hooks activate when the corresponding secrets/environment are configured (`scripts/build-macos-dmg.sh`). Single-arch: `bash scripts/build-macos-dmg.sh arm64|x86_64|universal [--skip-build]`. Logging is hybrid: arch/signing, per-crate `Compiling` lines, plus one path/size/SHA-256 line per DMG by default (tool chatter and `hdiutil` deprecation warnings suppressed); prefix with `VERBOSE=1` for full tool output.

### Windows packaging

- **Inno Setup 6:** `choco install innosetup` (or from [jrsoftware.org](https://jrsoftware.org/isinfo.php))

```powershell
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/build-windows.ps1 -RequireInstaller
```

Produces the portable `dist\Nuflash-0.0.4-beta-windows-x64-portable.zip` and the installer `dist\Nuflash-0.0.4-beta-windows-x64-setup.exe` (via `installer/windows/nuflash.iss`).

### Linux packaging

- **System development libraries:** `libgtk-3-dev`, `libxkbcommon-dev`, `libudev-dev`, `pkg-config` (plus Wayland/X11/GL dev packages as in CI)

```sh
bash scripts/build-appimage.sh   # dist/Nuflash-0.0.4-beta-linux-<arch>.AppImage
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
cargo test -p nuflash-esp --features espflash-backend --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy -p nuflash-esp --all-targets --features espflash-backend --locked -- -D warnings
bash scripts/check-version-sync.sh
```

GitHub Actions (`.github/workflows/ci.yml`) runs the macOS/Windows/Linux (x86_64/aarch64) Rust jobs, Web Preview, Security Audit and MSRV (Rust 1.95) checks; Dependabot proposes weekly cargo/bun/GitHub Actions updates (patch auto-merge after green CI). A nightly macOS-only build (`.github/workflows/nightly-macos.yml`, 02:30 UTC) stores the three DMGs as non-public artifacts for 30 days. Releases are cut only from `v<version>` tags via `.github/workflows/release.yml`.

## Safety and known limitations

- **Flashing is implemented but hardware-unverified** — see Status above. Identify/backup never write; flashing is backup-guarded and read-back verified, but the first flash on each reader family is a test. Keep the verified full backup until the reader boots the new firmware.
- **Recovery:** if a flash fails or the reader does not boot, keep it in ROM download mode and use **Backup tab → Restore backup** (chunked write of the verified full backup + read-back verify + reset). External fallback with explicit port/baud: `espflash write-bin --port <PORT> --baud 115200 0x0 <backup.bin>` (or `esptool.py --port <PORT> --baud 115200 write_flash 0x0 <backup.bin>`), then reset. Restore writes the backup verbatim: a blank/corrupt backup restores that state.
- Writes are chunked (256 KiB): cancelling takes effect between chunks, never inside one. Do not unplug or close Nuflash while writing (the app refuses a normal window close during writing); a cancelled/failed write can leave a partial image — restore the verified backup or re-flash.
- Default baud is 460800 with automatic pre-write fallback to 115200 on sync/probe failure (921600 remains selectable, unverified). The image SHA-256 is bound at validation/confirmation (optional `.sha256` sidecar checked) and re-verified on the bytes actually written; bytes beyond the image end keep their previous flash content (coverage shown before flashing).
- A full backup contains device secrets (Wi-Fi/NVS data and MAC address) — store it privately. Backups made before MAC/flash-size binding (legacy manifests) no longer authorize flashing/restore; take a fresh backup.
- Upstream references for memory maps and recovery flows: [`crosspoint-reader/crosspoint-tools`](https://github.com/crosspoint-reader/crosspoint-tools), [`crosspoint-reader/xteink-flasher`](https://github.com/crosspoint-reader/xteink-flasher), [`crosspointreader.com/debug`](https://crosspointreader.com/debug), [`crosspointreader.com/install`](https://crosspointreader.com/install), [`freeink.org/#software`](https://freeink.org/#software).

## Repository structure

```text
Nuflash/
├── .github/
│   ├── dependabot.yml             # Weekly cargo/bun/GitHub Actions updates
│   └── workflows/                 # ci.yml, nightly-macos.yml, dependabot-auto-merge.yml, release.yml
├── assets/                        # banner.png, icon.png/.ico, dmg_background.png
├── crates/
│   ├── nuflash-core/              # Types, validation, safety guards
│   ├── nuflash-esp/               # FlashTransport state machine + EspflashTransport (identify/backup/flash)
│   ├── nuflash-catalog/           # 12 firmwares & ESP32 reader profiles
│   ├── nuflash-i18n/              # 44-language registry & tooltip lookup
│   └── nuflash-app/               # Native Rust desktop UI
├── installer/
│   ├── linux/                     # .desktop entry + AppStream metainfo (AppImage)
│   └── windows/                   # Inno Setup script (nuflash.iss)
├── public/icon.png                # Web Preview favicon/app icon (512x512)
├── scripts/                       # get-version, check-version-sync, build-universal/-macos-dmg/-appimage/-windows, generate-icns, build-all-targets
├── src/                           # Interactive Web Preview (React + Vite)
├── tests/                         # Rust unit/corpus suites (nuflash_*.rs) + corpus/ fixtures
├── Cargo.toml                     # Rust workspace manifest (v0.0.4-beta, MSRV 1.95)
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
