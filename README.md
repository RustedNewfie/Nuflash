# Nuflash - E-Ink Reader Firmware Flasher

<p align="center">
  <img src="assets/banner.png" alt="Nuflash - E-Ink Reader Firmware Flasher banner" width="100%">
</p>

**E-Ink Reader Firmware Flasher & Backup Utility — Built in Rust**

<p align="center">
  <a href="https://github.com/RustedNewfie/Nuflash/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/RustedNewfie/Nuflash/ci.yml?style=flat-square&label=CI&color=black" alt="CI"></a> <a href="https://github.com/RustedNewfie/Nuflash/releases/latest"><img src="https://img.shields.io/github/v/release/RustedNewfie/Nuflash?style=flat-square&label=release&color=black" alt="Latest release"></a> <a href="https://github.com/RustedNewfie/Nuflash/releases"><img src="https://img.shields.io/github/downloads/RustedNewfie/Nuflash/total?style=flat-square&label=downloads&color=grey" alt="Downloads"></a> <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-black?style=flat-square" alt="License: MIT"></a> <img src="https://img.shields.io/badge/Rust-1.95%2B-black?style=flat-square" alt="Rust"> <img src="https://img.shields.io/badge/macOS%20%7C%20Windows%20%7C%20Linux-grey?style=flat-square" alt="macOS, Windows, Linux"> <img src="https://img.shields.io/badge/i18n-44_languages-black?style=flat-square" alt="44 languages">
</p>

> **Version:** `v0.0.1-beta` (Beta Preview)
> **Part of the RustedNewfie Suite:** [Nuflow](https://github.com/RustedNewfie/Nuflow) · [Nufolio](https://github.com/RustedNewfie/Nufolio) · [Nuframe](https://github.com/RustedNewfie/Nuframe)

> **Warning — Read Before Flashing:** Flashing custom or stock firmware directly to an ESP32-based e-ink reader carries an inherent risk of data loss, boot loops, corrupted partition tables, or permanently bricking your device. Always create a **full flash backup** (`0x0` to full chip size) before writing anything. You use Nuflash entirely at your own responsibility.

---

## Overview

Nuflash is a **Rust-only native desktop application** (with an interactive browser-based **Web Preview** in `src/` for inspecting workflows without hardware) designed for backing up, flashing, repairing, and verifying firmware on ESP32-C3, ESP32-S3, and ESP32-S31 pocket e-ink readers.

### Key Capabilities

- **Full & Partial Flash Backups** — Dump complete 4 MB / 8 MB / 16 MB SPI flash images (`0x0..size`) or targeted regions (bootloader, partition table, NVS, otadata, app0/app1) with `FlashStage::Reading` progress events, cancellation-responsive bounded transient read retries (`read_region_chunked_with_cancel`, rejecting `chunk_size == 0` and skipping retries on fatal disconnects), streaming SHA-256 checksums, `0o600` Unix temp files, Windows `PermissionDenied` rename retries, pre-staged sibling `.manifest.json` metadata (`OsString` stems, `serde_json` round-trip tests), automatic rollback of any pre-existing `.bin` if manifest rename fails, live progress bar + cancel controls, and automatic 4 MB `app0` range clamping (`0x3F0000`).
- **Firmware Flashing** — Flash single merged binaries (`0x0`, validated in a single pass via `verify_merged_flash_image` with checked bounds, embedded app verification, and embedded `otadata` CRC checks) or split ESP-IDF images (`0x0`/`0x1000` bootloader, `0x8000` partition table bounded to `flash_size_bytes`, `0xE000` `otadata` 8 KB + state/erased-tail/CRC check, `0x10000` application) in deterministic ascending offset order with byte-weighted monotonic, 100 ms-throttled write/verify progress (single-pass byte comparison), baud/size-scaled write timeouts (with 50 ms/sector erase allowance), erase-before-write, offset + `ESP_IMAGE_MAGIC` payload dispatch, bootloader/app-slot guards (rejecting wrong bootloader offsets and unmatched apps), full pre-erase integrity verification (`0xE9` header, `flash_mode`/`flash_size`/`flash_freq`, `bytes[23] < 2`, segment bounds, zero-padding, XOR checksum, `0xFF` tail, appended SHA-256), and cancellable short-circuiting read-back verification plus pre-reset cancellation. In the Web Preview, `verify_flash` and flag annotations are accurately reflected in the `esptool` command preview alongside a 3-state safety status footer.
- **Partition Layout Repair** — Recover and realign partition tables and boot regions based on specifications from `crosspointreader.com/debug`, enforcing `>= 0x9000` offsets, sector-aligned partition sizes, `flash_size_bytes` bounds, erased trailing sector bytes, valid UTF-8 labels without trailing garbage, and case-insensitive unique non-empty labels (with reference partition grids and deduplicated upstream spec links in both native and Web Preview).
- **Supported ESP32 E-Readers** — Xteink X3, Xteink X4, Xteink X4 Pro, Xteink X4 Classic (v2), Seeed reTerminal Sticky, M5PaperMono, BOOX Picco, EEGO A4, Metalio E-INK4, Metalio E-INK4 Plus, Murphy M4, and Generic ESP32-C3/S3 E-Ink boards — searchable and filterable by chip family with empty states and `"Select in Flash"` quick actions in both native and Web Preview.
- **12-Firmware Ecosystem Catalog**:
  - [CrossPoint Reader](https://github.com/crosspoint-reader/crosspoint-reader)
  - [CrossInk](https://github.com/uxjulia/CrossInk)
  - [Papyrix Reader](https://github.com/bigbag/papyrix-reader)
  - [Newt](https://github.com/VargasDevelopment/newt)
  - [CrossInk X-Ray](https://github.com/glaucon1984/crossink-xray)
  - [Inx-Pro](https://github.com/obijuankenobiii/inx-pro)
  - [Monoleaf](https://github.com/dochoithuvi/Monoleaf)
  - [dpReader31](https://github.com/dephia31/dpReader31)
  - [Kaft CrossPoint](https://github.com/maxvoltar/kaft-crosspoint)
  - [Metalio E-INK4 Plus](https://github.com/CloudZao/Metalio-E-INK4-Plus)
  - [Biscuit](https://github.com/yattsu/biscuit)
  - [Witchhunt Reader](https://github.com/jpirnay/witchhunt-reader)
- **Dual Themes, Persistence & Semantic Tokens** — Paper Light (warm e-ink neutral canvas) and Obsidian Dark (low-glare workbench canvas) with centralized `@theme` color/motion tokens, WCAG AA-verified amber accents (`#B45309` light, `#11151D` on `#E28430` dark), high-clarity disabled primary buttons (`.nf-btn-primary:disabled`), 12px minimum typography floor, matching native Rust `egui::Visuals`, std-only native `prefs.cfg` + Web Preview `localStorage` preference persistence, and reduced-motion-safe microinteractions.
- **44-Language UI, RTL Bidi Isolation & Accessible Tooltips** — Complete 100%-translated 44-locale registry across both the native Rust crate (`UiStrings` + `ExtraUiStrings` with zero `..EN` fallbacks) and the Web Preview (`src/i18n/locales/*`), with `.bidi-ltr` technical-string isolation (`$ esptool`, `/dev/ttyACM0`, hex offsets, versions, crate names), `dir="ltr" lang="en"` fallback tagging via `isFallbackKey` for unknown tags, mobile drawer language switcher with Tab focus trap and scroll lock, skip-to-content link, unnested checkbox/tooltip labels, `300ms` hover-intent tooltips (warm handoff, `aria-describedby`, `Escape`, vertical flip, outside-click dismissal, enlarged touch target), `aria-live` status regions, OS fallback font probing in native Rust, and automatic RTL layout for Arabic, Hebrew, and Persian.
- **Unit & Corpus Tests** — Rust `cargo test` unit/corpus suites plus fast TypeScript `node:test` verification for the Web Preview logic, image header parsing, shell quoting, `verify_flash` command formatting, i18n fallback detection, and the 28-case shared flashing corpus (`tests/corpus/firmware_corpus.json`).

---

## Upstream Flashing Specifications

Nuflash aligns its flashing memory maps, partition repair helpers, and recovery workflows with:

- [`crosspoint-reader/crosspoint-tools`](https://github.com/crosspoint-reader/crosspoint-tools)
- [`crosspoint-reader/xteink-flasher`](https://github.com/crosspoint-reader/xteink-flasher)
- [`uxjulia/inky-self-hosted`](https://github.com/uxjulia/inky-self-hosted)
- [`freeink.org/#software`](https://freeink.org/#software)
- [`crosspointreader.com/debug`](https://crosspointreader.com/debug)
- [`crosspointreader.com/install`](https://crosspointreader.com/install)
- [`inky.crossink.dev/#flash-tools`](https://inky.crossink.dev/#flash-tools)

---

## Repository Layout

```text
Nuflash/
├── Cargo.toml                     # Rust workspace manifest (v0.0.1-beta)
├── crates/
│   ├── nuflash-core/              # Types, validation, safety guards, corpus tests
│   ├── nuflash-esp/               # ESP32 serial protocol, backup, flash, repair
│   ├── nuflash-catalog/           # 12 firmwares & ESP32 reader profiles
│   ├── nuflash-i18n/              # 44-language registry & tooltip lookup
│   └── nuflash-app/               # Native Rust desktop UI & CLI entrypoint
├── tests/
│   └── corpus/                    # Deterministic partition & image corpus fixtures
├── scripts/
│   ├── get-version.sh             # Shared Cargo.toml semver extractor & validator
│   ├── build-all-targets.sh       # Cross-platform release matrix script
│   ├── build-macos-dmg.sh         # macOS arm64/x86_64 .dmg packager (--skip-build, signed .dmg, notarization, XML-escaped plist)
│   └── generate-icns.sh           # macOS sips (PNG-converted) + iconutil .icns builder (with tool preflight)
├── .github/
│
│   ├── dependabot.yml             # Weekly cargo/npm/GitHub Actions updates
│
│   └── workflows/                 # ci.yml (PR/main checks), nightly-macos.yml, dependabot-auto-merge.yml, release.yml (tag publish)
├── assets/                        # Banner, app icon (512x512 + 7-resolution .ico), DMG background
├── public/icon.png                # Web Preview favicon/app icon (512x512)
├── src/                           # Interactive Web Preview (React + Vite)
│   ├── assets/media.ts            # Vite ES static asset imports (keeps catalog.ts Node-testable)
│   └── i18n/locales/              # Modular 100%-complete 44-language UI string packs
├── README.md
├── CHANGELOG.md
├── LICENSE
├── SKILL.md
└── USER_GUIDE.md
```

---

## Building & Packaging

### Rust Native Build

```bash
# Cargo.lock is committed; CI builds with --locked (MSRV: Rust 1.95)

# Run unit & corpus tests
cargo test --workspace

# Build native release binary
cargo build --release -p nuflash-app

# Generate macOS .icns icon (requires macOS sips & iconutil)
./scripts/generate-icns.sh

# Build macOS .dmg installer (requires macOS with hdiutil; append --skip-build to reuse a prebuilt binary)
./scripts/build-macos-dmg.sh arm64
./scripts/build-macos-dmg.sh x86_64 --skip-build

# List or build configured release targets
./scripts/build-all-targets.sh --list
./scripts/build-all-targets.sh --build
```

### Supported Release Targets

All release artifacts use unified versioned naming (`nuflash-<version>-<target>.<ext>`):

| Target Triple | Platform | CI Artifact |
| :--- | :--- | :--- |
| `aarch64-apple-darwin` | macOS (Apple Silicon) | `nuflash-0.0.1-beta-aarch64-apple-darwin.dmg` + `SHA256SUMS.txt` |
| `x86_64-apple-darwin` | macOS (Intel) | `nuflash-0.0.1-beta-x86_64-apple-darwin.dmg` + `SHA256SUMS.txt` |
| `x86_64-unknown-linux-gnu` | Linux (x64) | `nuflash-0.0.1-beta-x86_64-unknown-linux-gnu.tar.gz` + `SHA256SUMS.txt` |
| `aarch64-unknown-linux-gnu` | Linux (ARM64) | `nuflash-0.0.1-beta-aarch64-unknown-linux-gnu.tar.gz` + `SHA256SUMS.txt` |
| `x86_64-pc-windows-msvc` | Windows (x64) | `nuflash-0.0.1-beta-x86_64-pc-windows-msvc.zip` + `SHA256SUMS.txt` |
| `aarch64-pc-windows-msvc` | Windows (ARM64) | `nuflash-0.0.1-beta-aarch64-pc-windows-msvc.zip` + `SHA256SUMS.txt` |

### Web Preview & Verification

```bash
bun install --frozen-lockfile
npm test
npm run lint
npm run build
```

---

## Current Beta Limitations

- **Live `espflash` hardware transport (`RS-02`):** `nuflash-esp` defines and tests the full `FlashTransport` state machine via `MockTransport`, with `espflash` gated behind the optional `espflash-backend` feature (`cargo check -p nuflash-esp --features espflash-backend` added in CI) until the concrete `espflash 4.7` adapter is compiled and verified against physical ESP32 readers.
- **`ESP32-S31` crate check (`RS-01`, partially resolved):** `Cargo.lock` is committed, CI builds with `--locked`, and the MSRV job checks Rust `1.95.0`; `ESP32-S31` support must still be verified with a Rust toolchain on physical hardware.
- **Native BiDi text shaping (`RS-21`):** All 44 UI locales now have 100% complete translations across both Rust (`nuflash-i18n` + `ExtraUiStrings`) and the Web Preview, though native `egui` complex BiDi text shaping remains unconfigured alongside optional native-speaker phrasing review.
- **Companion repositories:** Because `github.com/RustedNewfie/{Nuflow,Nufolio,Nuframe}` were not publicly reachable during generation, Nuflash maintains a cohesive RustedNewfie suite layout, dual-theme e-ink palette, typography (`Plus Jakarta Sans` + `JetBrains Mono`), Lucide icon set, Newfoundland dog app icon, multi-target build parity, and documentation structure ready to drop alongside your existing repos.

---

## License

**Nuflash** is licensed under the [MIT License](LICENSE).
