---
name: nuflash-development
description: Engineering, safety, flashing specification, localization, and release conventions for Nuflash (Rust ESP32 E-Ink Firmware Flasher).
version: 0.0.1-beta
---

# Nuflash SKILL.md

Guidelines for maintaining and extending **Nuflash**, part of the RustedNewfie Rust desktop suite (`Nuflow`, `Nufolio`, `Nuframe`, `Nuflash`).

## 1. Core Safety Rules

1. **Never bypass the responsibility warning.** Flashing actions in both the native Rust UI (`crates/nuflash-app`) and the interactive Web Preview (`src/`) must require explicit user confirmation that flashing can brick the hardware.
2. **Validate image bounds, alignment, payloads, and filenames before writing.** Use `checked_add` (`IntegerOverflow`), enforce `offset % 0x1000 == 0` (`MisalignedOffset`), validate `SUPPORTED_FLASH_SIZES`, reject blank/whitespace labels (`EmptyLabel`), traversal components, control bytes (`< 0x20`, `0x7F`), `< > " | ? *`, trailing dots, and Windows reserved names (`InvalidFilename` — while allowing valid multi-dot names like `firmware..v2.bin`), reject duplicate normalized labels/filenames (`DuplicateSegment`), wrong bootloader offsets and conflicting `verify_only` flags (`ConflictingOptions`), dispatch `validate_flash_payloads` by both offset and `ESP_IMAGE_MAGIC` (requiring `otadata == 0x2000` with `ota_state` in `0..=4 | u32::MAX`, `0xFF` tail, and CRC validation) before erasing, always enforce `validate_bootloader_partition_guard` / `validate_app_slot_fit` (rejecting unmatched app segments), and verify non-overlapping segments. Always invoke `nuflash_core::validate_flash_plan` on plans produced by `nuflash-catalog::build_flash_plan_with_options`.
3. **Verify real binary headers & gate unverified targets.** Parse standalone ESP-IDF images via `verify_esp_image_integrity` (`0xE9` magic, `segment_count` `1..=16`, valid `flash_mode`/`flash_size_code`/`flash_freq_code`, chip ID, zero-padded alignment, XOR checksum, `0xFF`-only tail, `bytes[23]` in `0..=1`, optional appended SHA-256 footer), merged/full images at `0x0000` via single-pass `verify_merged_flash_image` (including embedded app integrity and `otadata` CRCs), and partition tables via `parse_partition_entries_for_flash` (`0xAA 0x50`, `>= 0x9000` offsets, sector-aligned sizes, `end <= flash_size_bytes`, erased trailing sector bytes, valid UTF-8 labels with no trailing garbage, case-insensitive unique non-empty labels, 32-byte alignment, stack-buffered MD5 entry, overlap). In the Web Preview, inspect the first 24 bytes of custom `.bin` uploads via `parseEspImageHeader`. Keep `ESP32-S31` hardware flashing gated until `espflash` support is verified on real hardware.
4. **Always offer atomic backup first.** Surface a direct shortcut to full-flash backup (`0x0..flash_size`) emitting throttled monotonic `FlashStage::Reading` progress events with cancellation-responsive bounded transient-read retries (rejecting `chunk_size == 0`, skipping retries on fatal disconnects), streamed to a collision-free `create_new(true)` temp sibling file (`0o600` on Unix) with inline `StreamingSha256` hashing, `sync_all()`, pre-staged sibling `.manifest.json` temp file (`OsString` stems), parent-directory fsync (Unix), Windows `PermissionDenied` rename retries, and rollback of any pre-existing `.bin` if manifest rename fails (recording `flash_size_bytes` and `jedec_id`). Clamp 4 MB `app0` backups to `0x3F0000` and cap Web Preview history at `MAX_BACKUP_RECORDS = 50`.

## 2. Flashing Specifications Reference

| Chip Family | Bootloader Offset | Partition Table | OTA Data | App0 Offset | Default Full Flash |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `ESP32-C3` | `0x0000` | `0x8000` | `0xE000` | `0x10000` | `16 MB (0x1000000)` |
| `ESP32-S3` | `0x0000` | `0x8000` | `0xE000` | `0x10000` | `16 MB (0x1000000)` |
| `ESP32-S31` | `0x0000` | `0x8000` | `0xE000` | `0x10000` | `16 MB (0x1000000)` |
| Legacy ESP32 | `0x1000` | `0x8000` | `0xE000` | `0x10000` | `4–16 MB` |

- **Merged binary / full backup restore**: always write at `0x0`.
- **Supported baud rates**: `115200` (safest recovery), `460800` (balanced), `921600` (default USB-C).
- **Linux permissions**: remind users to add themselves to `dialout`/`uucp` or run `sudo setfacl -m u:$USER:rw /dev/ttyACM0`.

## 3. Repository Discipline

- **Rust workspace** holds the real desktop app (`Cargo.toml` + `crates/*`).
- **`src/`** holds the Vite **Web Preview** only — never replace the native Rust crates with web-only backend logic. Keep static `.jpg` ES imports in `src/assets/media.ts` so `src/data/catalog.ts` remains pure and runnable under `tsx --test`. Quote all shell-displayed `esptool` arguments via `quoteShellArg`.
- **44-language parity**: keep all 44 locale codes, native names, and RTL detection synchronized between `crates/nuflash-i18n/src/lib.rs` (42 `UiStrings` + 12 `ExtraUiStrings`, zero `..EN` fallbacks) and `src/i18n/languages.ts` (`Record<string, UiStrings>` packs under `src/i18n/locales/` with zero missing keys).
- **Design tokens, WCAG AA contrast, RTL bidi & microinteractions**: use `@theme` semantic color/motion tokens in `src/index.css` (keep normal text contrast `>= 4.5:1`, minimum font size `12px` / `text-xs`, semantic `.nf-btn-primary:disabled`, no raw inline hex clutter or unnecessary `backdrop-blur`), isolate LTR technical strings in RTL locales with `.bidi-ltr`, mark English fallback copy via `isFallbackKey()` (`dir="ltr" lang="en"`), use logical table alignment (`text-start`/`text-end`, `px-2.5 first:ps-0 last:pe-0`), keep `<InfoTooltip>` unnested from checkbox `<label>` elements with concise `ariaLabel`, vertical flip, outside-click dismissal, `300ms` hover-intent delay + warm handoff, `aria-describedby`, and `Escape`, include skip-to-content + mobile drawer focus trap + language switcher, and use native `<progress>` with reduced-motion-safe easing. Keep `crates/nuflash-app` `egui::Visuals`, std-only `prefs.cfg` persistence, `Drop` worker cancellation, `50 ms` repaint polling, OS font fallback probing, and ascending-offset monotonic progress aligned with the Web Preview.
- **Portable packaging scripts**: reuse `scripts/get-version.sh` (strict semver validation) for version extraction, `sips -s format png` + tool preflight checks for macOS `.icns`, temp-directory staging for `.app` bundles outside `dist/`, optional `--skip-build` reuse in `scripts/build-macos-dmg.sh`, XML-escaped `Info.plist`, verified `codesign` (including `.dmg`)/`stapler`/`spctl`, keychain-profile/API-key notarization preference, per-target `SHA256SUMS-<target>.txt` merged into `release-files/SHA256SUMS.txt`, and portable `shasum -a 256` / `sha256sum` over regular files only.
- **Repository parity**: weekly Dependabot (cargo/bun/github-actions, `.github/dependabot.yml`; `@types/node` held to Node 22) and the companion README badge row are in place. Workflow parity has landed: `ci.yml` (macOS/Windows/Linux x86_64/aarch64, Preview App (Web), Security Audit (Cargo), MSRV (Rust 1.95)), `nightly-macos.yml`, `dependabot-auto-merge.yml` (patch-only), and a SHA-pinned tag/dispatch-only `release.yml`; all actions are pinned to immutable commit SHAs and cargo runs with `--locked`. Workflow files cannot be pushed through the GitHub connector (403) — edit them via browser upload/edit. Script executable bits likewise cannot be pushed through the connector; CI invokes scripts via `bash`. First Dependabot round merged 2026-12-29: `sha2` 0.11.3, `esbuild` 0.28.2, `lucide-react` 1.96.0 (all required CI green). `bun.lock` is committed and CI installs with `bun install --frozen-lockfile`; Dependabot uses the `bun` ecosystem so it maintains `bun.lock` alongside `package.json`. License is MIT (`LICENSE`, matching Nuflow/Nufolio/Nuframe).
- **Documentation parity**: whenever features, supported devices, firmwares, or versions change, update `README.md`, `CHANGELOG.md`, `SKILL.md`, and `USER_GUIDE.md` together.

## 4. Verification & Release Checklist

1. `Cargo.lock` is committed — regenerate it after manifest changes (`cargo generate-lockfile`) and run `cargo audit`. Current key deps: `eframe`/`egui` 0.38 (companion parity), `espflash` 4.7 (requires Rust 1.95, the MSRV), `rfd` 0.18; audit is clean of vulnerabilities (4 unmaintained warnings) with no ignore file.
2. Run Rust format, lint, unit, feature-check, MSRV `1.95.0`, and corpus checks: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo check -p nuflash-esp --features espflash-backend`, and `cargo test --workspace`.
3. Install with `bun install --frozen-lockfile` and run Web Preview unit + 28-case corpus tests: `npm test`.
4. Build Web Preview: `npm run lint` and `npm run build`.
5. Verify dual themes (Paper Light + Obsidian Dark) and RTL/CJK locales have zero contrast or layout regressions (including native `egui::Panel::right` RTL mirroring).
6. Tag releases as `vX.Y.Z[-beta]` so `.github/workflows/release.yml` builds all 6 versioned desktop targets (`nuflash-<version>-<target>.<ext>`) and publishes GitHub Release assets.
