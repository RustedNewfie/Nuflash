# Nuflash - E-Ink Reader Firmware Flasher — User Guide

**Version:** `v0.0.3-beta`

> **Beta status — please read first:** In `v0.0.3-beta` the native app can **identify, back up, flash and restore a physical reader** via the `espflash` adapter, but this is **not yet verified on real devices**. Flashing requires a verified full backup first and always read-back verifies; full erase and partition repair are not enabled. Treat the first flash as a test. The Web Preview remains a simulation.

> **Important Safety Notice:** Flashing firmware modifies low-level bootloaders, partition tables, and application storage on your e-reader. Interrupted transfers, mismatched firmware images, or poor-quality USB cables can leave your device unbootable ("bricked"). Always make a full backup first. You proceed entirely at your own responsibility.

---

## 1. Installing and Before You Begin

The latest published prerelease is [**v0.0.2-beta**](https://github.com/RustedNewfie/Nuflash/releases/tag/v0.0.2-beta). Assets are the same 15-file set as the companion apps: 7 binaries (macOS DMGs universal / Apple Silicon / Intel, Windows x64 setup + portable zip, Linux x86_64/aarch64 AppImages), a per-file `*.sha256` for each, and `SHA256SUMS.txt`.

- **macOS (recommended — Homebrew):** run `brew install --cask rustednewfie/tap/nuflash`. This installs **Nuflash.app** into **Applications** and launches without a Gatekeeper prompt. Builds are ad-hoc signed and not notarized; the cask strips the macOS quarantine flag (`com.apple.quarantine`) from the installed app, which is why no **Open Anyway** step is needed. Only install from this tap if you trust this repository's releases — Homebrew verifies the download against the cask's pinned SHA-256 checksum.
- **macOS (alternative — DMG):** open the `.dmg` and drag **Nuflash.app** into **Applications**. Builds are ad-hoc signed and not notarized, so Gatekeeper blocks first launch: macOS 15+ → **System Settings → Privacy & Security → Open Anyway**; older macOS → **Control-click → Open**. If the app only bounces in the Dock, run `xattr -dr com.apple.quarantine /Applications/Nuflash.app`.
- **Windows:** run the `-setup.exe` installer or unzip the portable archive and run `nuflash.exe`. Unsigned builds may trigger SmartScreen (**More info → Run anyway** only for downloads from this repository with a matching checksum).
- **Linux:** `chmod +x` the AppImage and run it.

Before any backup or flashing:

1. **Use a data-capable USB-C cable.** Charging-only cables do not expose the serial port (`ttyACM0`, `ttyUSB0`, `cu.usbmodem*`, or `COMx`).
2. **Charge your e-reader above 50%** before flashing or backing up.
3. **Linux users:** if the port is denied, run:
   ```bash
   sudo setfacl -m u:$USER:rw /dev/ttyACM0
   ```
   (or add your user to the `dialout` / `uucp` group and log back in).
4. **Enter bootloader/download mode** when needed: use your model's exact button combination (typically hold **Reset** + **Home/Power** or **BOOT** while connecting USB-C).

---

## 2. Identifying and Backing Up Your Current Firmware (read-only)

> Identify/backup are read-only: Nuflash never writes to the reader during them and does not reset the board afterwards. The flow below is implemented against real hardware via `espflash` but is **not yet verified on physical devices** — treat the first run on your reader as a test and report what the app shows. A completed **full** backup in this session (or an existing backup selected in the Flash tab) becomes the proof the flash guardrail requires.

1. Connect the reader with a data-capable USB cable and put it in download mode if it does not appear (typically hold **BOOT** while connecting USB or pressing **RESET**; exact buttons vary by model — unverified per device).
2. Open the **Backup** tab. Inside **Backup Reader Firmware**, use the three-column selector row to pick your **Target Reader**, **Backup Scope**, and **Serial Port** (click the square **Refresh** icon if needed), then click **Identify Device**. The probed chip, flash size, revision, MAC address, and partition table appear in the **Saved Backup & Device Status** card below. If identification fails, close other serial tools, retry at 115200 baud (Flash tab baud selector), and check port permissions (Linux `dialout` group).
3. Choose the backup scope (the monospace preview box underneath updates with the exact range and `espflash read-flash` command):
   - **Full Flash Backup** (`0x0` to full chip size — recommended before switching firmware families).
   - **Partition Table & Boot Region** (fast recovery snapshot).
   - **Application Slot Only** (`app0` at `0x10000`; up to 6 MiB, clamped by the probed flash size — e.g. max length `0x3F0000` on a 4 MiB device because the slot starts at `0x10000`).
4. Click **Start Backup** and choose the destination file (the save dialog asks before overwriting an existing file). Full-backup length comes from the probed flash size, not the catalog profile. Nuflash streams the selected range (showing monotonic **Reading backup** progress with a live progress bar, byte counter, **Cancel** button / `Escape` shortcut, and cancellation-responsive automatic retries for transient USB-UART errors) into a collision-free temporary sibling file (`0o600` on Unix), computes an inline **SHA-256 checksum**, stages and syncs the sibling `.manifest.json` file first, and then atomically replaces the target `.bin` alongside its manifest—automatically rolling back any pre-existing `.bin` if the manifest rename fails (including probed flash size, JEDEC ID, and MAC address when available; the recorded MAC/flash size/reader profile must match the identified reader before that backup can authorise flashing or restore; legacy backups without MAC/flash-size binding no longer authorise either — take a fresh backup. A full backup contains device secrets (Wi-Fi/NVS data and MAC address): store it privately. The manifest is unauthenticated: a loaded backup proves integrity and recorded identity, not provenance). Once verified, the backup file, full path, size, and SHA-256 digest appear in **Saved Backup & Device Status**. Controls lock while a backup runs to prevent conflicting changes. In the Web Preview, backup history retains the latest 50 entries and provides per-row delete and clear-history buttons, with checksums clearly labeled as **Preview Digest (simulated)**.

---

## 3. Flashing New Firmware (native app; Web Preview simulates)

> **Guardrails (enforced in code):** flashing is refused unless a verified full-flash backup of the identified device exists — completed earlier in this session, or selected via **Select Existing Backup** (its `.manifest.json` sidecar must sit beside the `.bin`). The backup is re-hashed and matched to the probed chip/flash size immediately before writing; there is no override. Verify-after-write is mandatory, full erase and partition repair are disabled in this phase, and the native UI flashes local merged `0x000000` `.bin` images directly. Note the chip compatibility check: for Metalio E-INK4 Plus (ESP32-S31) use an S31 `.bin` build; a chip-mismatched image is refused.
>
> **First-flash checklist:** 1) Identify the reader and confirm chip/flash size/partitions. 2) Full backup; keep the `.bin` + `.manifest.json`. 3) Select the merged firmware `.bin`, acknowledge the risk, click **Flash Firmware** and review the confirmation dialog (device, chip, port, backup hash). 4) Do not unplug during write/verify. 3b) In the confirmation dialog verify image size, SHA-256, coverage % and backup identity (device/date/MAC); bytes beyond the image end keep their previous flash content. 5) Confirm the reader boots the new firmware before deleting the backup. If anything fails, keep the reader in download mode and use **Backup tab → Restore backup**, or externally: `espflash write-bin --port <PORT> --baud 115200 0x0 <backup.bin>` (or `esptool.py --port <PORT> --baud 115200 write_flash 0x0 <backup.bin>`), then reset. Only complete merged images (bootloader + partition table + app) are accepted; trimmed/partial images are refused. Devices reporting secure boot, flash encryption or secure download mode are refused for plain flashing/restore.

1. Open the **Flash** tab. The top banner includes a **Backup First** button if you need to capture a full backup before flashing.
2. Select your **Target Device** (e.g., Xteink X4 Pro, Xteink X3, Seeed reTerminal Sticky, Metalio E-INK4 Plus). The right-hand card displays the device's chip, capacity, boot-mode hint, and memory map; the selected **Serial Port** stays synchronized between the **Flash** and **Backup** tabs.
3. Choose your local merged **`.bin` Firmware Image** (written at `0x000000`). Empty, corrupted, unknown-chip, or chip-mismatched files are rejected automatically after inspecting the ESP-IDF header. (In the Web Preview, a placeholder merged `0x000000` preview is shown until you attach a local `.bin`.)
4. Review the **Flash Memory Map** and the inverted **Flash Output** console (preview command, progress bar, status log, and safety/ready notice) and verify the image fits inside your device's SPI flash capacity. Segments are written in deterministic ascending offset order with byte-weighted progress. Nuflash validates standalone and merged ESP-IDF images (including embedded apps and `otadata` CRCs), chip IDs, `flash_mode`/`flash_size`/`flash_freq` header codes, zero-padding, XOR checksums, partition table MD5 digests, flash-capacity bounds, `>= 0x9000` partition offsets, sector-aligned partition sizes, erased trailing sector bytes, valid UTF-8 labels without trailing garbage, bootloader/app-slot guards (rejecting wrong bootloader offsets and unmatched apps), non-empty unique labels/filenames, and `otadata` (8 KB erased or valid state + CRC) before erasing or writing a single byte. In the native desktop app, selected `.bin` files run full bounded integrity validation on a background thread so the window stays responsive.
5. **Erase full flash**, **Repair partition table** and disabling **Verify SHA-256 after write** are shown disabled in the native app in this phase: segment writes erase only the sectors they overwrite, repair is a later phase, and read-back verification is mandatory.
6. Read the warning banner and check **"I understand flashing may brick my device and I accept full responsibility."** Changing the device or local file resets this acknowledgement for safety in both the Web Preview and native desktop app. The **Flash Output** footer distinguishes **Blocked by safety check**, **Awaiting risk confirmation**, and **Plan passes bounds & chip guards**.
7. Click **Flash Firmware** and do **not** unplug the USB cable until verification completes. Controls lock while active, and Writes proceed in 256 KiB chunks: **Cancel** (or `Escape`) takes effect **between chunks**, never inside one — do not unplug, close Nuflash (a normal window close is refused while writing), or power off the reader. A cancelled/failed write can leave a partial image; restore the verified backup or re-flash. Nuflash computes a per-chunk time budget from size/baud and warns when a chunk exceeds it, but the enforced timeouts are espflash's internal per-command timeouts (3 s sync default). Default baud is `460800`, with automatic pre-write fallback to `115200` on sync/probe failure; `921600` is selectable but unverified. If an error or cancellation occurs mid-write, keep the reader in ROM download mode and follow the recovery message shown alongside the stopped progress percentage.
8. Perform a hardware reset once prompted.

---

## 4. Debug & Partition Repair

- **Validate Repair Plan & Reference Map:** click **Validate Repair Plan** to verify the 16 MB reference layout (`bootloader`, `partitions`, `nvs`, `otadata`, `app0`, `app1 / ota`, and `storage`) for 4 KB sector alignment, non-overlapping ranges, and flash bounds (hardware partition repair writes remain disabled in this beta).
- **Detected Serial Ports:** refresh detected USB-UART ports (likely ESP32 ports are ranked first and tagged `[ESP]`). There is no live UART monitor in this beta. **Copy diagnostics** copies recent entries from the local flash/restore/backup journal (`journal.log` next to preferences) — review before sharing, it may contain paths, hashes and MAC addresses. If the previous flash/restore did not finish, Nuflash shows an interrupted-session notice on startup: keep the reader in download mode and restore your verified backup or re-flash.

---

## 5. Themes, Languages & Tooltips

Open **Settings** with the button at the top-right of the header (it opens as a separate window/dialog; **About** sits next to it and shows version/MIT license info, project/companion links, a compact safety notice, a Star-on-GitHub button, and **Close**) to:
- Switch between the sibling monochrome E-Ink themes **Paper Light** (white/black) and **Obsidian Dark** (black/white) — same tokens as Nuflow/Nufolio/Nuframe: zero corner rounding, 1px hairline borders, inverted selection and primary buttons, Bitter Pro typography with DejaVu Sans glyph fallback, and Lucide icons in both the native Rust app and the Web Preview.
- Choose any of **44 fully translated languages** by native name across all menus, tooltips, table headers, and status prompts (Arabic, Hebrew, and Persian automatically switch layout to right-to-left while isolating commands, ports, offsets, and hashes in LTR). The native build embeds Bitter Pro Regular/Bold and DejaVu Sans (44-language glyph fallback) exactly like the companion apps; the Web Preview loads the same fonts from `public/fonts/`.
- Toggle **Hover Tooltips** to see plain-language explanations for offsets, baud rates, chip families, and safety toggles (tooltips wait briefly on hover, open immediately on keyboard focus or tap, flip downward near the top edge, and dismiss with outside click or `Escape`; the Settings/About dialogs trap keyboard focus and close with `Escape` or backdrop tap).
- Adjust default baud rate (`460800` default, `115200` recommended for recovery, `921600` fast but unverified) and verification options (mandatory read-back verification is shown checked and locked on native hardware builds). Use **Apply** to update the current session, **Save as default** to persist to `localStorage` / `prefs.cfg`, **Reset defaults** to restore defaults, or **Close** to dismiss.

---

## 6. Web Preview vs. Native Rust App

This repository's browser interface (`src/`) is an **interactive Web Preview** that simulates serial flashing, backups, preview digests, shell-quoted `esptool` commands (including `verify_flash`), and 28-case corpus validation (runnable on demand in the Corpus tab) safely with no risk to hardware. The native Rust binary (`crates/nuflash-app`) runs the `espflash` adapter for identify/backup and backup-guarded flashing of local merged `0x000000` `.bin` images; it is not yet verified on physical readers. The native app already runs bounded full-file background validation on selected `.bin` files, keeps progress visible per operation (`Flash` vs `Backup`), exposes flash/backup option controls, cancels active workers on `Escape` (window close is refused while writing), and persists user preferences locally (`prefs.cfg` on Linux, macOS, and Windows).

> **Beta Status Notice:** In `v0.0.3-beta`, the `espflash 4.7` live transport (`espflash-backend` feature, on by default in the native app) implements detect, identify, backup and guarded flashing, and still requires verification with physical readers. Full erase and partition repair remain disabled.
