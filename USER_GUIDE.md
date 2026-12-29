# Nuflash - E-Ink Reader Firmware Flasher — User Guide

**Version:** `v0.0.1-beta`

> **Beta status — please read first:** In `v0.0.1-beta` the native app can **identify and back up a physical reader read-only** via the `espflash` adapter (not yet verified on real devices), but it **cannot flash, erase or repair yet** — write paths are disabled in this build. The Web Preview remains a simulation. For real flashing today, use your reader vendor's or firmware project's own tool, and back up first.

> **Important Safety Notice:** Flashing firmware modifies low-level bootloaders, partition tables, and application storage on your e-reader. Interrupted transfers, mismatched firmware images, or poor-quality USB cables can leave your device unbootable ("bricked"). Always make a full backup first. You proceed entirely at your own responsibility.

---

## 1. Installing and Before You Begin

No public release has been published yet; when the first one lands, assets will be the macOS DMGs (universal / Apple Silicon / Intel), Windows x64 setup + portable zip (plus ARM64 portable zip), and Linux AppImages/tarballs listed in the README download table, with `SHA256SUMS.txt` for verification.

- **macOS:** open the `.dmg`, drag **Nuflash.app** to **Applications**. Builds are ad-hoc signed and not notarized, so Gatekeeper blocks first launch: macOS 15+ → **System Settings → Privacy & Security → Open Anyway**; older macOS → **Control-click → Open**. If the app only bounces in the Dock, run `xattr -dr com.apple.quarantine /Applications/Nuflash.app`.
- **Windows:** run the `-setup.exe` installer or unzip the portable archive and run `nuflash.exe`. Unsigned builds may trigger SmartScreen (**More info → Run anyway** only for downloads from this repository with a matching checksum).
- **Linux:** `chmod +x` the AppImage and run it, or extract the tarball and run `./nuflash`.

Before any backup (and, in a future release, flashing):

1. **Use a data-capable USB-C cable.** Charging-only cables do not expose the serial port (`ttyACM0`, `ttyUSB0`, `cu.usbmodem*`, or `COMx`).
2. **Charge your e-reader above 50%** before flashing or backing up.
3. **Linux users:** if the port is denied, run:
   ```bash
   sudo setfacl -m u:$USER:rw /dev/ttyACM0
   ```
   (or add your user to the `dialout` / `uucp` group and log back in).
4. **Enter bootloader/download mode** when needed: check the **Devices** tab inside Nuflash for your model's exact button combination (typically hold **Reset** + **Home/Power** or **BOOT** while connecting USB-C).

---

## 2. Identifying and Backing Up Your Current Firmware (read-only)

> Identify/backup are read-only: Nuflash never writes to the reader in this phase. The flow below is implemented against real hardware via `espflash` but is **not yet verified on physical devices** — treat the first run on your reader as a test and report what the app shows.

1. Connect the reader with a data-capable USB cable and put it in download mode if it does not appear (typically hold **BOOT** while connecting USB or pressing **RESET**; exact buttons vary by model — unverified per device).
2. Open the **Backup** tab, click **Refresh Ports**, select the reader's serial port, then **Identify Device**. Nuflash shows the probed chip, flash size, revision, MAC address and partition table. If identification fails, close other serial tools, retry at 115200 baud (Flash tab baud selector), and check port permissions (Linux `dialout` group).
3. Choose the backup scope:
   - **Full Flash Backup** (`0x0` to full chip size — recommended before switching firmware families).
   - **Partition Table & Boot Region** (fast recovery snapshot).
   - **Application Slot Only** (`app0` at `0x10000`; automatically clamped to `0x3F0000` on 4 MB flash devices).
4. Click **Start Backup** and choose the destination file (the save dialog asks before overwriting an existing file). Full-backup length comes from the probed flash size, not the catalog profile. Nuflash streams the selected range (showing monotonic **Reading backup** progress with a live progress bar, byte counter, **Cancel** button / `Escape` shortcut, and cancellation-responsive automatic retries for transient USB-UART errors) into a collision-free temporary sibling file (`0o600` on Unix), computes an inline **SHA-256 checksum**, stages and syncs the sibling `.manifest.json` file first, and then atomically replaces the target `.bin` alongside its manifest—automatically rolling back any pre-existing `.bin` if the manifest rename fails (including probed flash size and JEDEC ID when available). Controls lock while a backup runs to prevent conflicting changes. In the Web Preview, backup history retains the latest 50 entries and provides per-row delete and clear-history buttons, with checksums clearly labeled as **Preview Digest (simulated)**.

---

## 3. Flashing New Firmware (simulated in this beta)

1. Open the **Flash** tab.
2. Select your **Target Device** (e.g., Xteink X4 Pro, Xteink X3, Seeed reTerminal Sticky, Metalio E-INK4 Plus). The selected **Serial Port** stays synchronized between the **Flash** and **Backup** tabs.
3. Choose either:
   - A **Firmware Preset** from the 12-repo catalog (using **Use Preset** on the Firmwares tab selects it directly in Flash), or
   - A **Local `.bin` / Merged Image** (`0x0` for full images, or split bootloader / partition table / app offsets). Empty, corrupted, unknown-chip, or chip-mismatched files are rejected automatically after inspecting the ESP-IDF header.
4. Review the **Flash Memory Map** and verify the offsets fit inside your device's SPI flash capacity. Segments are written in deterministic ascending offset order with byte-weighted progress. Nuflash validates standalone and merged ESP-IDF images (including embedded apps and `otadata` CRCs), chip IDs, `flash_mode`/`flash_size`/`flash_freq` header codes, zero-padding, XOR checksums, partition table MD5 digests, flash-capacity bounds, `>= 0x9000` partition offsets, sector-aligned partition sizes, erased trailing sector bytes, valid UTF-8 labels without trailing garbage, bootloader/app-slot guards (rejecting wrong bootloader offsets and unmatched apps), non-empty unique labels/filenames, and `otadata` (8 KB erased or valid state + CRC) before erasing or writing a single byte. In the native desktop app, selected `.bin` files run full bounded integrity validation on a background thread so the window stays responsive.
5. (Optional) Enable **Repair Partition Layout** if migrating from restricted stock layouts or recovering boot-looping storage (`crosspointreader.com/debug` spec). Note that **Verify Only** (`verify_flash`) cannot be combined with **Erase Before Write** or **Repair Partition Layout**.
6. Read the warning banner and check **"I understand flashing may brick my device and I accept full responsibility."** Changing the device, preset, or local file resets this acknowledgement for safety in both the Web Preview and native desktop app. The **Flash Output** footer distinguishes **Blocked by safety check**, **Awaiting risk confirmation**, and **Plan passes bounds & chip guards**.
7. Click **Flash Firmware** and do **not** unplug the USB cable until verification completes. Controls lock while active, and **Cancel** (or pressing `Escape` in the native desktop app) stops the operation cleanly during writing, retry waits, read-back verification, or before final hardware reset. Write timeouts automatically scale for image size and baud rate (including a per-sector erase allowance and slow `115200` baud dumps). If an error or cancellation occurs mid-write, keep the reader in ROM download mode and follow the recovery message shown alongside the stopped progress percentage.
8. Perform a hardware reset once prompted.

---

## 4. Debug & Partition Repair

- **Repair Partition Layout:** inspects and rebuilds `bootloader`, `partitions`, and `otadata` headers without touching user files on the microSD card.
- **Serial Crash Log Inspection:** refresh detected USB-UART ports (likely ESP32 ports are ranked first) and monitor live UART output at `115200` baud.

---

## 5. Themes, Languages & Tooltips

Open **Settings** (or the quick switcher in the desktop header / mobile navigation drawer) to:
- Switch between high-contrast **Paper Light** and **Obsidian Dark** themes (WCAG AA-verified amber accents and crisp disabled buttons on both Web Preview and native Rust app).
- Choose any of **44 fully translated languages** by native name across all menus, tooltips, table headers, and status prompts (Arabic, Hebrew, and Persian automatically switch layout to right-to-left while isolating commands, ports, offsets, and hashes in LTR). Extended scripts (Arabic, Hebrew, Persian, Devanagari, Bengali, Thai, CJK) probe OS fallback fonts automatically in the native desktop build.
- Toggle **Hover Tooltips** to see plain-language explanations for offsets, baud rates, chip families, and safety toggles (tooltips wait briefly on hover, open immediately on keyboard focus or tap, flip downward near the top edge, and dismiss with outside click or `Escape`; the mobile navigation drawer traps keyboard focus and closes with `Escape` or backdrop tap).
- Adjust default baud rate (`115200` recommended for recovery, `921600` for fast USB-C transfers) and verification options. Preferences persist across reloads in both the Web Preview (`localStorage`) and native desktop app (`prefs.cfg`).

---

## 6. Web Preview vs. Native Rust App

This repository's browser interface (`src/`) is an **interactive Web Preview** that simulates serial flashing, backups, preview digests, shell-quoted `esptool` commands (including `verify_flash`), searchable catalogs with empty states, and 28-case corpus validation (runnable on demand in the Corpus tab) safely with no risk to hardware. The native Rust binary (`crates/nuflash-app`) runs the read-only `espflash` adapter for identify/backup; physical USB serial flashing arrives in a later phase. The native app already runs bounded full-file background validation on selected `.bin` files, uses independent Devices/Firmwares catalog filters, keeps progress visible per operation (`Flash` vs `Backup`), exposes flash/backup option controls, cancels active workers on `Escape` or close, and persists user preferences locally (`prefs.cfg` on Linux, macOS, and Windows).

> **Beta Status Notice:** In `v0.0.1-beta`, the `espflash 4.7` live transport (`espflash-backend` feature, on by default in the native app) is read-only — detect, identify and backup — and still requires verification with physical readers. `ESP32-S31` hardware writes remain conservatively gated; read-only identify/backup is allowed.
