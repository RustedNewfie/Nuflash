//! Nuflash native desktop entrypoint (Rust / eframe).
//! Run `cargo run -p nuflash-app` to launch the native flasher.

use eframe::egui;
use nuflash_catalog::{
    build_flash_plan_with_options, firmware_entries, reader_profiles, FirmwareEntry,
    FlashPlanOptions, LayoutMode, ReaderProfile,
};
use nuflash_core::image::{
    verify_esp_image_integrity, verify_image_chip, verify_merged_flash_image,
};
#[cfg(feature = "espflash-backend")]
use nuflash_core::sha256_hex;
use nuflash_core::{validate_flash_plan, BaudRate, ChipFamily, APP_VERSION};
#[cfg(feature = "espflash-backend")]
use nuflash_esp::{
    backup_device_readonly, identify_device, spawn_flash_worker, DeviceIdentity, EspflashTransport,
};
use nuflash_esp::{list_serial_ports, BackupProof, DetectedPort, FlashEvent, FlashStage};
use nuflash_i18n::{
    extra_strings, is_rtl, language_native_name, requires_extended_font_fallback, strings,
    UiStrings, SUPPORTED_LANGUAGES,
};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Flash,
    Backup,
    Devices,
    Firmwares,
    Debug,
    Settings,
    About,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThemeMode {
    PaperLight,
    ObsidianDark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackupScope {
    Full,
    Partitions,
    App0,
}

impl BackupScope {
    fn label(self, t: &UiStrings) -> &str {
        match self {
            BackupScope::Full => t.backup_scope_full,
            BackupScope::Partitions => t.backup_scope_partitions,
            BackupScope::App0 => t.backup_scope_app0,
        }
    }

    fn range(self, flash_size_mb: u32) -> (u32, u32) {
        let total = flash_size_mb.saturating_mul(1024 * 1024);
        match self {
            BackupScope::Full => (0, total),
            BackupScope::Partitions => (0, total.min(0x10000)),
            BackupScope::App0 => {
                let start = 0x10000u32;
                let max_len = total.saturating_sub(start);
                (start, max_len.min(0x60_0000))
            }
        }
    }
}

/// Standard 16 MB ESP-IDF reference partition layout shown in Debug & Repair.
const REFERENCE_PARTITION_MAP: [(&str, &str, &str, &str, &str); 7] = [
    (
        "bootloader",
        "boot",
        "0x000000",
        "28 KB",
        "ESP32-C3 / S3 / S31 2nd-stage loader",
    ),
    (
        "partitions",
        "data",
        "0x008000",
        "4 KB",
        "Primary partition table header",
    ),
    (
        "nvs",
        "data",
        "0x009000",
        "20 KB",
        "Wi-Fi, font, and device preferences",
    ),
    (
        "otadata",
        "data",
        "0x00E000",
        "8 KB",
        "Active boot slot selector (app0 / app1)",
    ),
    (
        "app0",
        "app",
        "0x010000",
        "6 MB",
        "Primary reader firmware slot",
    ),
    (
        "app1 / ota",
        "app",
        "0x610000",
        "6 MB",
        "Secondary slot for rollback / OTA",
    ),
    (
        "storage",
        "fs",
        "0xC10000",
        "3.9 MB",
        "LittleFS / fonts / caches on 16 MB chips",
    ),
];

type IdentityResult = Result<(String, Option<BackupProof>), String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProgressOwner {
    Flash,
    Backup,
}

#[derive(Debug)]
struct NuflashApp {
    tab: ActiveTab,
    theme: ThemeMode,
    applied_theme: Option<ThemeMode>,
    fonts_configured: bool,
    fallback_font_loaded: bool,
    language_code: &'static str,
    selected_device_idx: usize,
    selected_firmware_idx: usize,
    selected_port_idx: usize,
    ports: Vec<DetectedPort>,
    selected_bin_path: Option<PathBuf>,
    selected_backup_path: Option<PathBuf>,
    backup_scope: BackupScope,
    baud_rate: BaudRate,
    erase_before_write: bool,
    verify_after_write: bool,
    repair_partitions: bool,
    verify_only: bool,
    accepted_risk: bool,
    devices_query: String,
    devices_chip_filter: Option<ChipFamily>,
    firmwares_query: String,
    firmwares_chip_filter: Option<ChipFamily>,
    status_line: String,
    active_rx: Option<Receiver<FlashEvent>>,
    active_validation_rx: Option<Receiver<Result<String, String>>>,
    identity_rx: Option<Receiver<IdentityResult>>,
    identity_text: Option<String>,
    backup_proof: Option<BackupProof>,
    confirm_flash_open: bool,
    active_cancel: Option<Arc<AtomicBool>>,
    progress_owner: Option<ProgressOwner>,
    progress_percent: u8,
    progress_stage: FlashStage,
}

impl Default for NuflashApp {
    fn default() -> Self {
        Self {
            tab: ActiveTab::Flash,
            theme: ThemeMode::PaperLight,
            applied_theme: None,
            fonts_configured: false,
            fallback_font_loaded: false,
            language_code: "en",
            selected_device_idx: 0,
            selected_firmware_idx: 0,
            selected_port_idx: 0,
            ports: Vec::new(),
            selected_bin_path: None,
            selected_backup_path: None,
            backup_scope: BackupScope::Full,
            baud_rate: BaudRate::B921600,
            erase_before_write: false,
            verify_after_write: true,
            repair_partitions: false,
            verify_only: false,
            accepted_risk: false,
            devices_query: String::new(),
            devices_chip_filter: None,
            firmwares_query: String::new(),
            firmwares_chip_filter: None,
            status_line: format!(
                "Nuflash v{APP_VERSION} ready. Select a reader and back up first."
            ),
            active_rx: None,
            active_validation_rx: None,
            identity_rx: None,
            identity_text: None,
            backup_proof: None,
            confirm_flash_open: false,
            active_cancel: None,
            progress_owner: None,
            progress_percent: 0,
            progress_stage: FlashStage::Idle,
        }
    }
}

impl Drop for NuflashApp {
    fn drop(&mut self) {
        if let Some(cancel) = &self.active_cancel {
            cancel.store(true, Ordering::Release);
        }
    }
}

impl NuflashApp {
    fn current_reader(&self) -> Option<&'static nuflash_catalog::ReaderProfile> {
        reader_profiles().get(self.selected_device_idx)
    }

    fn current_firmware(&self) -> Option<&'static nuflash_catalog::FirmwareEntry> {
        firmware_entries().get(self.selected_firmware_idx)
    }

    fn is_busy(&self) -> bool {
        self.active_rx.is_some()
            || self.active_validation_rx.is_some()
            || self.identity_rx.is_some()
    }

    fn can_initiate_flash(&self) -> bool {
        let (Some(device), Some(fw)) = (self.current_reader(), self.current_firmware()) else {
            return false;
        };
        self.accepted_risk
            && !self.is_busy()
            && self.selected_bin_path.is_some()
            && self.backup_proof.is_some()
            && self.ports.get(self.selected_port_idx).is_some()
            && fw.supported_chips.contains(&device.chip)
            && fw.layout_mode == LayoutMode::Merged0x0
    }

    fn flash_prerequisite_hint(&self) -> Option<&'static str> {
        let (Some(device), Some(fw)) = (self.current_reader(), self.current_firmware()) else {
            return Some("Select a valid reader and firmware profile.");
        };
        if !fw.supported_chips.contains(&device.chip) {
            return Some("Selected firmware does not support this chip family.");
        }
        if fw.layout_mode != LayoutMode::Merged0x0 {
            return Some(
                "Split-segment presets are not flashable from the native UI yet;                  select a merged 0x0 image preset.",
            );
        }
        // No backup proof: rendered as the localized backup-required note.
        self.backup_proof.as_ref()?;
        if self.selected_bin_path.is_none() {
            return Some("Select a local firmware .bin file to enable flashing.");
        }
        if self.ports.get(self.selected_port_idx).is_none() {
            return Some("Refresh and select a detected serial port.");
        }
        if !self.accepted_risk {
            return Some("Acknowledge the bricking-risk checkbox to continue.");
        }
        None
    }

    fn prefs_path() -> Option<PathBuf> {
        if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME") {
            return Some(PathBuf::from(dir).join("nuflash").join("prefs.cfg"));
        }
        #[cfg(target_os = "macos")]
        {
            if let Some(home) = std::env::var_os("HOME") {
                return Some(
                    PathBuf::from(home)
                        .join("Library")
                        .join("Application Support")
                        .join("nuflash")
                        .join("prefs.cfg"),
                );
            }
        }
        if let Some(dir) = std::env::var_os("APPDATA") {
            return Some(PathBuf::from(dir).join("nuflash").join("prefs.cfg"));
        }
        std::env::var_os("HOME").map(|h| {
            PathBuf::from(h)
                .join(".config")
                .join("nuflash")
                .join("prefs.cfg")
        })
    }

    fn load_prefs(&mut self) {
        let Some(path) = Self::prefs_path() else {
            return;
        };
        if let Ok(content) = fs::read_to_string(path) {
            self.apply_serialized_prefs(&content);
        }
    }

    fn save_prefs(&mut self) {
        let Some(path) = Self::prefs_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                log::warn!("failed to create prefs directory: {err}");
                self.status_line = format!("Could not save preferences: {err}");
                return;
            }
        }
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let tmp = path.with_file_name(format!(".prefs.{pid}.{nanos}.tmp"));
        let payload = self.serialize_prefs();
        let write_result = (|| -> std::io::Result<()> {
            let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
            file.write_all(payload.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, &path)
        })();
        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp);
            log::warn!("failed to persist preferences: {err}");
            self.status_line = format!("Could not save preferences: {err}");
        }
    }

    fn serialize_prefs(&self) -> String {
        let theme = match self.theme {
            ThemeMode::PaperLight => "paper-light",
            ThemeMode::ObsidianDark => "obsidian-dark",
        };
        format!(
            "theme={theme}\nlanguage={}\nbaud={}\nverify_after_write={}\n",
            self.language_code,
            self.baud_rate.as_u32(),
            self.verify_after_write
        )
    }

    fn apply_serialized_prefs(&mut self, text: &str) {
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            match k.trim() {
                "theme" => {
                    self.theme = if v.trim() == "obsidian-dark" {
                        ThemeMode::ObsidianDark
                    } else {
                        ThemeMode::PaperLight
                    };
                }
                "language" => {
                    let trimmed = v.trim();
                    if let Some(&matched) = SUPPORTED_LANGUAGES
                        .iter()
                        .find(|c| c.eq_ignore_ascii_case(trimmed))
                    {
                        self.language_code = matched;
                    }
                }
                "baud" => match v.trim() {
                    "115200" => self.baud_rate = BaudRate::B115200,
                    "460800" => self.baud_rate = BaudRate::B460800,
                    "921600" => self.baud_rate = BaudRate::B921600,
                    _ => {}
                },
                "verify_after_write" => {
                    self.verify_after_write = v.trim() != "false";
                }
                _ => {}
            }
        }
    }

    /// Apply Nuflash semantic egui visuals only on startup or when `self.theme` changes.
    fn apply_theme_if_needed(&mut self, ctx: &egui::Context) {
        if !self.fonts_configured {
            self.fallback_font_loaded = install_os_fallback_fonts(ctx);
            self.fonts_configured = true;
        }
        if self.applied_theme == Some(self.theme) {
            return;
        }
        ctx.set_visuals(nuflash_visuals(self.theme));
        self.applied_theme = Some(self.theme);
    }

    fn refresh_ports(&mut self) {
        match list_serial_ports() {
            Ok(list) => {
                self.ports = list;
                if self.ports.is_empty() || self.selected_port_idx >= self.ports.len() {
                    self.selected_port_idx = 0;
                }
                self.status_line = format!("Detected {} serial port(s).", self.ports.len());
            }
            Err(err) => {
                self.ports.clear();
                self.selected_port_idx = 0;
                self.status_line = format!("Serial port scan failed: {err}");
            }
        }
    }

    fn validate_file_full(
        path: &std::path::Path,
        reader: &ReaderProfile,
        fw: &FirmwareEntry,
        baud_rate: BaudRate,
        opts: FlashPlanOptions,
    ) -> Result<String, String> {
        let mut file =
            File::open(path).map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
        let file_len = file
            .metadata()
            .map_err(|e| format!("Cannot stat {}: {e}", path.display()))?
            .len();
        let file_len_u32 = u32::try_from(file_len)
            .map_err(|_| format!("File size {file_len} bytes exceeds u32 flash range"))?;
        let flash_ceiling = reader.flash_size_mb.saturating_mul(1024 * 1024);
        if file_len_u32 > flash_ceiling {
            return Err(format!(
                "Image size ({file_len_u32} B) exceeds {} flash capacity ({flash_ceiling} B).",
                reader.name
            ));
        }

        let mut bytes = Vec::with_capacity(file_len_u32 as usize);
        file.read_to_end(&mut bytes)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;

        if fw.layout_mode == LayoutMode::Merged0x0 {
            verify_merged_flash_image(&bytes, reader.chip, flash_ceiling)
                .map_err(|e| format!("Merged image verification failed: {e}"))?;
        } else {
            verify_image_chip(&bytes, reader.chip)
                .map_err(|e| format!("Image header check failed: {e}"))?;
            verify_esp_image_integrity(&bytes)
                .map_err(|e| format!("Image integrity check failed: {e}"))?;
        }

        if fw.layout_mode == LayoutMode::SplitEspIdf && fw.default_segments.len() > 1 {
            return Ok(format!(
                "Full integrity verified for {} ({file_len_u32} B). Split preset '{}' expects {} individual segment files (bootloader/partitions/app0) before live espflash write.",
                path.display(),
                fw.name,
                fw.default_segments.len()
            ));
        }

        let plan = build_flash_plan_with_options(reader, fw, baud_rate, &[file_len_u32], opts)
            .map_err(|e| e.to_string())?;
        validate_flash_plan(&plan).map_err(|e| e.to_string())?;
        Ok(format!(
            "Validated merged {} ({file_len_u32} B) -> {} @ {} baud.",
            path.display(),
            reader.name,
            baud_rate.as_u32()
        ))
    }

    #[cfg(test)]
    fn validate_selected_file_plan(
        &self,
        reader: &ReaderProfile,
        fw: &FirmwareEntry,
    ) -> Result<String, String> {
        let Some(path) = &self.selected_bin_path else {
            return Err("Select a local firmware .bin file before validating flash.".to_string());
        };
        Self::validate_file_full(
            path,
            reader,
            fw,
            self.baud_rate,
            FlashPlanOptions {
                erase_before_write: self.erase_before_write,
                verify_after_write: self.verify_after_write,
                repair_partitions: self.repair_partitions,
                user_accepted_risk: self.accepted_risk,
                verify_only: self.verify_only,
                flash_mode: None,
                flash_freq: None,
            },
        )
    }

    fn start_async_validation(
        &mut self,
        reader: &'static ReaderProfile,
        fw: &'static FirmwareEntry,
    ) {
        let Some(path) = self.selected_bin_path.clone() else {
            self.status_line =
                "Validation blocked flash: Select a local firmware .bin file before validating flash."
                    .to_string();
            return;
        };
        let baud_rate = self.baud_rate;
        let opts = FlashPlanOptions {
            erase_before_write: self.erase_before_write,
            verify_after_write: self.verify_after_write,
            repair_partitions: self.repair_partitions,
            user_accepted_risk: self.accepted_risk,
            verify_only: self.verify_only,
            flash_mode: None,
            flash_freq: None,
        };
        let (tx, rx) = mpsc::channel();
        self.active_validation_rx = Some(rx);
        self.progress_owner = Some(ProgressOwner::Flash);
        self.status_line = format!("Validating {}...", path.display());
        thread::spawn(move || {
            let res = Self::validate_file_full(&path, reader, fw, baud_rate, opts);
            let _ = tx.send(res);
        });
    }

    #[cfg_attr(not(feature = "espflash-backend"), allow(dead_code))]
    fn selected_port_name(&self) -> Option<String> {
        self.ports
            .get(self.selected_port_idx)
            .map(|p| p.name.clone())
    }

    #[cfg(feature = "espflash-backend")]
    fn start_identify(&mut self) {
        let Some(port) = self.selected_port_name() else {
            self.status_line = "Refresh and select a detected serial port first.".to_string();
            return;
        };
        let baud = self.baud_rate;
        let (tx, rx) = mpsc::channel();
        self.identity_rx = Some(rx);
        self.status_line = format!("Identifying device on {port} (read-only)...");
        thread::spawn(move || {
            let res = identify_device(&port, baud)
                .map(|identity| (format_identity(&identity), None))
                .map_err(|err| err.to_string());
            let _ = tx.send(res);
        });
    }

    #[cfg(not(feature = "espflash-backend"))]
    fn start_identify(&mut self) {
        self.status_line =
            "Live hardware transport is disabled in this build (espflash-backend feature off)."
                .to_string();
    }

    #[cfg(feature = "espflash-backend")]
    fn start_backup(&mut self, out_path: PathBuf) {
        let Some(port) = self.selected_port_name() else {
            self.status_line = "Refresh and select a detected serial port first.".to_string();
            return;
        };
        let (start_offset, length) = match self.backup_scope {
            BackupScope::Full => (0, None),
            BackupScope::Partitions => (0, Some(0x1_0000)),
            BackupScope::App0 => (0x1_0000, Some(0x60_0000)),
        };
        let baud = self.baud_rate;
        let device_id = self
            .current_reader()
            .map(|r| r.id.to_string())
            .unwrap_or_else(|| "unknown-reader".to_string());
        let (progress_tx, progress_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_rx = Some(progress_rx);
        self.identity_rx = Some(result_rx);
        self.active_cancel = Some(cancel.clone());
        self.progress_owner = Some(ProgressOwner::Backup);
        self.progress_percent = 0;
        self.selected_backup_path = Some(out_path.clone());
        self.status_line = format!("Backing up {port} (read-only)...");
        thread::spawn(move || {
            let mut transport = EspflashTransport::new();
            let res = backup_device_readonly(
                &mut transport,
                &port,
                baud,
                &device_id,
                start_offset,
                length,
                &out_path,
                Some(progress_tx),
                &cancel,
            )
            .map(|(probe, manifest)| {
                let proof = if start_offset == 0 && length.is_none() {
                    Some(BackupProof {
                        manifest: manifest.clone(),
                        path: out_path.clone(),
                    })
                } else {
                    None
                };
                (
                    format!(
                        "Backup complete: {} ({} bytes, SHA-256 {}) from {} ({} MB flash). Manifest written alongside.",
                        out_path.display(),
                        manifest.length_bytes,
                        manifest.sha256,
                        probe.chip.as_str(),
                        probe.flash_size_bytes / (1024 * 1024)
                    ),
                    proof,
                )
            })
            .map_err(|err| err.to_string());
            let _ = result_tx.send(res);
        });
    }

    #[cfg(not(feature = "espflash-backend"))]
    fn start_backup(&mut self, out_path: PathBuf) {
        self.selected_backup_path = Some(out_path);
        self.status_line =
            "Live hardware transport is disabled in this build (espflash-backend feature off)."
                .to_string();
    }

    fn select_existing_backup(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Nuflash Backup", &["bin"])
            .pick_file()
        {
            match BackupProof::load(&path) {
                Ok(proof) => {
                    self.status_line = format!(
                        "Backup proof loaded: {} ({} , {} bytes, SHA-256 {}).                          It is re-verified against the device before flashing.",
                        path.display(),
                        proof.manifest.chip.as_str(),
                        proof.manifest.length_bytes,
                        proof.manifest.sha256
                    );
                    self.selected_backup_path = Some(path);
                    self.backup_proof = Some(proof);
                }
                Err(err) => self.status_line = err.to_string(),
            }
        }
    }

    #[cfg(feature = "espflash-backend")]
    fn start_flash(&mut self, reader: &'static ReaderProfile, fw: &'static FirmwareEntry) {
        let (Some(port), Some(path), Some(proof)) = (
            self.selected_port_name(),
            self.selected_bin_path.clone(),
            self.backup_proof.clone(),
        ) else {
            self.status_line =
                "Flash requires a port, a firmware .bin and a verified full backup.".to_string();
            return;
        };
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) => {
                self.status_line = format!("Cannot read {}: {err}", path.display());
                return;
            }
        };
        let opts = FlashPlanOptions {
            erase_before_write: false,
            verify_after_write: true,
            repair_partitions: false,
            user_accepted_risk: self.accepted_risk,
            verify_only: false,
            flash_mode: None,
            flash_freq: None,
        };
        // Re-validate the exact bytes being flashed (merged image
        // integrity + chip) before spawning the worker; the guarded
        // state machine repeats every check against the probed device.
        if let Err(err) = Self::validate_file_full(&path, reader, fw, self.baud_rate, opts) {
            self.status_line = format!("Validation blocked flash: {err}");
            return;
        }
        let Ok(file_len) = u32::try_from(bytes.len()) else {
            self.status_line = "Firmware image exceeds u32 flash range.".to_string();
            return;
        };
        let plan =
            match build_flash_plan_with_options(reader, fw, self.baud_rate, &[file_len], opts) {
                Ok(plan) => plan,
                Err(err) => {
                    self.status_line = err.to_string();
                    return;
                }
            };
        let expected_sha256 = sha256_hex(&bytes);
        let (progress_tx, progress_rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_rx = Some(progress_rx);
        self.active_cancel = Some(cancel.clone());
        self.progress_owner = Some(ProgressOwner::Flash);
        self.progress_percent = 0;
        self.status_line = format!(
            "Flashing {} to {} on {port} (backup-guarded, verify-after-write)...",
            fw.name, reader.name
        );
        let segment = plan.segments[0].clone();
        spawn_flash_worker(
            EspflashTransport::new(),
            port,
            plan,
            vec![(segment, bytes, Some(expected_sha256))],
            Some(proof),
            progress_tx,
            cancel,
        );
    }

    #[cfg(not(feature = "espflash-backend"))]
    fn start_flash(&mut self, _reader: &'static ReaderProfile, _fw: &'static FirmwareEntry) {
        self.status_line =
            "Live hardware transport is disabled in this build (espflash-backend feature off);              flashing is simulated only."
                .to_string();
    }

    fn poll_worker(&mut self, ctx: &egui::Context) {
        let mut finished = false;
        if let Some(rx) = &self.active_rx {
            while let Ok(evt) = rx.try_recv() {
                self.progress_stage = evt.stage;
                self.progress_percent = evt.progress_percent;
                self.status_line = evt.message;
                if matches!(
                    evt.stage,
                    FlashStage::Done | FlashStage::Cancelled | FlashStage::Failed
                ) {
                    finished = true;
                }
            }
        }
        if finished {
            self.active_rx = None;
            self.active_cancel = None;
        }

        let mut val_done = false;
        if let Some(vrx) = &self.active_validation_rx {
            if let Ok(res) = vrx.try_recv() {
                match res {
                    Ok(msg) => self.status_line = msg,
                    Err(msg) => self.status_line = format!("Validation blocked flash: {msg}"),
                }
                val_done = true;
            }
        }
        if val_done {
            self.active_validation_rx = None;
        }

        let mut identity_done = false;
        if let Some(irx) = &self.identity_rx {
            while let Ok(res) = irx.try_recv() {
                match res {
                    Ok((msg, proof)) => {
                        self.identity_text = Some(msg.clone());
                        self.status_line = msg;
                        if proof.is_some() {
                            self.backup_proof = proof;
                        }
                    }
                    Err(msg) => self.status_line = msg,
                }
                identity_done = true;
            }
        }
        if identity_done {
            self.identity_rx = None;
            self.active_cancel = None;
        }

        if self.is_busy() {
            // Keep UI repainting while background serial/validation work runs without pointer input.
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}

impl eframe::App for NuflashApp {
    fn ui(&mut self, ui_root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui_root.ctx().clone();
        self.apply_theme_if_needed(ctx);
        self.poll_worker(ctx);
        let t = strings(self.language_code);
        let extra = extra_strings(self.language_code);
        let rtl = is_rtl(self.language_code);

        let sidebar = if rtl {
            egui::Panel::right("nuflash_sidebar")
        } else {
            egui::Panel::left("nuflash_sidebar")
        };
        sidebar.resizable(false).show(ui_root, |ui| {
            ui.heading("Nuflash");
            ui.label(format!("v{APP_VERSION} (Beta)"));
            ui.separator();

            ui.selectable_value(&mut self.tab, ActiveTab::Flash, t.nav_flash);
            ui.selectable_value(&mut self.tab, ActiveTab::Backup, t.nav_backup);
            ui.selectable_value(&mut self.tab, ActiveTab::Devices, t.nav_devices);
            ui.selectable_value(&mut self.tab, ActiveTab::Firmwares, t.nav_firmwares);
            ui.selectable_value(&mut self.tab, ActiveTab::Debug, t.nav_debug);
            ui.selectable_value(&mut self.tab, ActiveTab::Settings, t.nav_settings);
            ui.selectable_value(&mut self.tab, ActiveTab::About, t.nav_about);
        });

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if let Some(cancel) = &self.active_cancel {
                cancel.store(true, Ordering::Release);
            }
        }

        egui::CentralPanel::default().show(ui_root, |ui| {
            let align = if rtl {
                egui::Align::Max
            } else {
                egui::Align::Min
            };
            let busy = self.is_busy();
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.with_layout(egui::Layout::top_down(align), |ui| match self.tab {
                    ActiveTab::Flash => {
                        ui.colored_label(accent_color(self.theme), t.warning_title);
                        ui.label(t.warning_body);
                        ui.separator();

                        let readers = reader_profiles();
                        let Some(current_reader) = self.current_reader() else {
                            ui.label("No reader profiles available.");
                            return;
                        };
                        let firmwares = firmware_entries();
                        let Some(current_fw) = self.current_firmware() else {
                            ui.label("No firmware entries available.");
                            return;
                        };

                        ui.add_enabled_ui(!busy, |ui| {
                            let prev_device = self.selected_device_idx;
                            egui::ComboBox::from_label(t.label_device)
                                .selected_text(current_reader.name)
                                .show_ui(ui, |ui| {
                                    for (idx, r) in readers.iter().enumerate() {
                                        ui.selectable_value(
                                            &mut self.selected_device_idx,
                                            idx,
                                            r.name,
                                        );
                                    }
                                })
                                .response
                                .on_hover_text(t.tip_device);
                            if self.selected_device_idx != prev_device {
                                self.accepted_risk = false;
                                self.status_line =
                                    "Target reader changed; please re-acknowledge bricking risk."
                                        .to_string();
                            }

                            let prev_fw = self.selected_firmware_idx;
                            egui::ComboBox::from_label(t.label_firmware)
                                .selected_text(current_fw.name)
                                .show_ui(ui, |ui| {
                                    for (idx, fw) in firmwares.iter().enumerate() {
                                        ui.selectable_value(
                                            &mut self.selected_firmware_idx,
                                            idx,
                                            fw.name,
                                        );
                                    }
                                })
                                .response
                                .on_hover_text(t.tip_firmware);
                            if self.selected_firmware_idx != prev_fw {
                                self.accepted_risk = false;
                                self.status_line =
                                    "Firmware preset changed; please re-acknowledge bricking risk."
                                        .to_string();
                            }

                            ui.horizontal(|ui| {
                                let selected_port_label = self
                                    .ports
                                    .get(self.selected_port_idx)
                                    .map(|p| p.name.as_str())
                                    .unwrap_or("—");
                                egui::ComboBox::from_label(t.label_serial_port)
                                    .selected_text(selected_port_label)
                                    .show_ui(ui, |ui| {
                                        for (idx, p) in self.ports.iter().enumerate() {
                                            ui.selectable_value(
                                                &mut self.selected_port_idx,
                                                idx,
                                                format!("{} ({})", p.name, p.product),
                                            );
                                        }
                                    });
                                if ui.button(t.action_refresh_ports).clicked() {
                                    self.refresh_ports();
                                }
                                if ui.button(t.action_choose_file).clicked() {
                                    if let Some(path) = rfd::FileDialog::new()
                                        .add_filter("ESP32 Firmware", &["bin"])
                                        .pick_file()
                                    {
                                        self.status_line =
                                            format!("Selected image: {}", path.display());
                                        self.selected_bin_path = Some(path);
                                        self.start_async_validation(current_reader, current_fw);
                                    }
                                }
                            });
                            if let Some(path) = &self.selected_bin_path {
                                ui.small(format!("Local image: {}", path.display()));
                            }

                            if egui::ComboBox::from_label(t.label_baud_rate)
                                .selected_text(self.baud_rate.as_u32().to_string())
                                .show_ui(ui, |ui| {
                                    let mut changed = false;
                                    for rate in
                                        [BaudRate::B921600, BaudRate::B460800, BaudRate::B115200]
                                    {
                                        changed |= ui
                                            .selectable_value(
                                                &mut self.baud_rate,
                                                rate,
                                                rate.as_u32().to_string(),
                                            )
                                            .changed();
                                    }
                                    changed
                                })
                                .inner
                                .unwrap_or(false)
                            {
                                self.save_prefs();
                            }

                            if ui
                                .checkbox(&mut self.verify_only, t.label_verify_only)
                                .changed()
                                && self.verify_only
                            {
                                self.erase_before_write = false;
                                self.repair_partitions = false;
                            }
                            // Full erase / partition repair stay refused
                            // in this phase; verify-after-write is
                            // mandatory. Show the controls disabled so
                            // the state is explicit, not hidden.
                            self.erase_before_write = false;
                            self.repair_partitions = false;
                            self.verify_after_write = true;
                            ui.add_enabled(
                                false,
                                egui::Checkbox::new(
                                    &mut self.erase_before_write,
                                    t.label_erase_all,
                                ),
                            );
                            ui.add_enabled(
                                false,
                                egui::Checkbox::new(
                                    &mut self.verify_after_write,
                                    t.label_verify_after_write,
                                ),
                            );
                            ui.add_enabled(
                                false,
                                egui::Checkbox::new(
                                    &mut self.repair_partitions,
                                    t.label_repair_partitions,
                                ),
                            );

                            ui.checkbox(&mut self.accepted_risk, t.risk_acknowledge)
                                .on_hover_text(t.tip_risk);
                        });

                        ui.separator();
                        ui.small(extra.segment_offset_preview);
                        egui::Grid::new("flash_segment_map")
                            .striped(true)
                            .min_col_width(88.0)
                            .show(ui, |ui| {
                                ui.strong(extra.col_segment);
                                ui.strong(extra.col_offset);
                                ui.strong(extra.col_file);
                                ui.end_row();
                                for seg in current_fw.default_segments {
                                    ui.label(seg.label);
                                    ui.monospace(format!("{:#08X}", seg.offset));
                                    ui.monospace(seg.filename);
                                    ui.end_row();
                                }
                            });

                        ui.colored_label(error_color(self.theme), t.flash_unverified_note);
                        if self.backup_proof.is_none() {
                            ui.small(t.flash_backup_required);
                        } else if let Some(hint) = self.flash_prerequisite_hint() {
                            ui.small(hint);
                        }
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(!busy, egui::Button::new(t.action_select_backup))
                                .clicked()
                            {
                                self.select_existing_backup();
                            }
                            if let Some(proof) = &self.backup_proof {
                                ui.small(format!(
                                    "Backup: {} (SHA-256 {}…)",
                                    proof.path.display(),
                                    &proof.manifest.sha256[..12.min(proof.manifest.sha256.len())]
                                ));
                            }
                        });

                        let enabled = self.can_initiate_flash();
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(enabled, egui::Button::new(t.action_flash))
                                .clicked()
                            {
                                self.confirm_flash_open = true;
                            }
                            if let Some(cancel) = &self.active_cancel {
                                if ui.button(t.action_cancel).clicked() {
                                    cancel.store(true, Ordering::Release);
                                }
                            }
                        });

                        if self.progress_owner == Some(ProgressOwner::Flash)
                            && self.progress_percent > 0
                        {
                            ui.add(
                                egui::ProgressBar::new(f32::from(self.progress_percent) / 100.0)
                                    .text(format!(
                                        "{} ({}%)",
                                        format_stage(self.progress_stage),
                                        self.progress_percent
                                    )),
                            );
                        }

                        if self.confirm_flash_open {
                            let mut open = true;
                            let mut confirmed = false;
                            let mut cancelled = false;
                            egui::Window::new(t.flash_confirm_title)
                                .collapsible(false)
                                .resizable(false)
                                .open(&mut open)
                                .show(ctx, |ui| {
                                    ui.colored_label(error_color(self.theme), t.warning_title);
                                    ui.label(t.warning_body);
                                    ui.label(t.flash_unverified_note);
                                    ui.separator();
                                    ui.monospace(format!(
                                        "{} ({}, {} MB) @ {}",
                                        current_reader.name,
                                        current_reader.chip.as_str(),
                                        current_reader.flash_size_mb,
                                        self.ports
                                            .get(self.selected_port_idx)
                                            .map(|p| p.name.as_str())
                                            .unwrap_or("—")
                                    ));
                                    ui.monospace(format!(
                                        "{} -> merged @ 0x00000000, {} baud, verify-after-write",
                                        current_fw.name,
                                        self.baud_rate.as_u32()
                                    ));
                                    if let Some(path) = &self.selected_bin_path {
                                        ui.monospace(format!("Image: {}", path.display()));
                                    }
                                    if let Some(proof) = &self.backup_proof {
                                        ui.monospace(format!(
                                            "Backup: {} (SHA-256 {})",
                                            proof.path.display(),
                                            proof.manifest.sha256
                                        ));
                                    }
                                    ui.horizontal(|ui| {
                                        if ui.button(t.action_flash).clicked() {
                                            confirmed = true;
                                        }
                                        if ui.button(t.action_cancel).clicked() {
                                            cancelled = true;
                                        }
                                    });
                                });
                            if confirmed {
                                self.confirm_flash_open = false;
                                self.start_flash(current_reader, current_fw);
                            } else if !open || cancelled {
                                self.confirm_flash_open = false;
                            }
                        }

                        ui.separator();
                        ui.label(&self.status_line);
                    }
                    ActiveTab::Backup => {
                        ui.heading(t.nav_backup);
                        ui.label(t.backup_desc);
                        ui.add_enabled_ui(!busy, |ui| {
                            egui::ComboBox::from_label(t.backup_scope_label)
                                .selected_text(self.backup_scope.label(t))
                                .show_ui(ui, |ui| {
                                    for scope in [
                                        BackupScope::Full,
                                        BackupScope::Partitions,
                                        BackupScope::App0,
                                    ] {
                                        ui.selectable_value(
                                            &mut self.backup_scope,
                                            scope,
                                            scope.label(t),
                                        );
                                    }
                                });
                        });
                        if let Some(reader) = self.current_reader() {
                            let (start, len) = self.backup_scope.range(reader.flash_size_mb);
                            ui.small(format!(
                                "Range: {start:#08x} ({len} bytes) for {} ({} MB)",
                                reader.name, reader.flash_size_mb
                            ));
                        }
                        ui.small(t.backup_readonly_note);
                        ui.horizontal(|ui| {
                            let selected_port_label = self
                                .ports
                                .get(self.selected_port_idx)
                                .map(|p| p.name.as_str())
                                .unwrap_or("—");
                            egui::ComboBox::from_label(t.label_serial_port)
                                .selected_text(selected_port_label)
                                .show_ui(ui, |ui| {
                                    for (idx, p) in self.ports.iter().enumerate() {
                                        ui.selectable_value(
                                            &mut self.selected_port_idx,
                                            idx,
                                            format!("{} ({})", p.name, p.product),
                                        );
                                    }
                                });
                            if ui
                                .add_enabled(!busy, egui::Button::new(t.action_refresh_ports))
                                .clicked()
                            {
                                self.refresh_ports();
                            }
                            if ui
                                .add_enabled(!busy, egui::Button::new(t.action_identify))
                                .clicked()
                            {
                                self.start_identify();
                            }
                        });
                        if let Some(identity) = &self.identity_text {
                            ui.monospace(identity);
                        }
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(!busy, egui::Button::new(t.action_backup))
                                .clicked()
                            {
                                if let Some(path) = rfd::FileDialog::new()
                                    .set_file_name("nuflash-backup.bin")
                                    .save_file()
                                {
                                    self.start_backup(path);
                                }
                            }
                            if let Some(cancel) = &self.active_cancel {
                                if ui.button(t.action_cancel).clicked() {
                                    cancel.store(true, Ordering::Release);
                                }
                            }
                        });
                        if self.progress_owner == Some(ProgressOwner::Backup)
                            && self.progress_percent > 0
                        {
                            ui.add(
                                egui::ProgressBar::new(f32::from(self.progress_percent) / 100.0)
                                    .text(format!(
                                        "{} ({}%)",
                                        format_stage(self.progress_stage),
                                        self.progress_percent
                                    )),
                            );
                        }
                        if let Some(path) = &self.selected_backup_path {
                            ui.small(format!("Backup target: {}", path.display()));
                        }
                        ui.label(&self.status_line);
                    }
                    ActiveTab::Devices => {
                        ui.heading(t.nav_devices);
                        ui.horizontal_wrapped(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.devices_query)
                                    .hint_text(t.filter_placeholder),
                            );
                            ui.selectable_value(
                                &mut self.devices_chip_filter,
                                None,
                                t.filter_all_chips,
                            );
                            for chip in [
                                ChipFamily::Esp32C3,
                                ChipFamily::Esp32S3,
                                ChipFamily::Esp32S31,
                            ] {
                                ui.selectable_value(
                                    &mut self.devices_chip_filter,
                                    Some(chip),
                                    chip.as_str(),
                                );
                            }
                        });
                        ui.separator();
                        let q = self.devices_query.trim().to_ascii_lowercase();
                        let mut matches = 0usize;
                        for (idx, reader) in reader_profiles().iter().enumerate() {
                            if let Some(chip) = self.devices_chip_filter {
                                if reader.chip != chip {
                                    continue;
                                }
                            }
                            if !q.is_empty() && !reader.name.to_ascii_lowercase().contains(&q) {
                                continue;
                            }
                            matches += 1;
                            ui.horizontal_wrapped(|ui| {
                                ui.label(format!(
                                    "{} — {} ({} MB)",
                                    reader.name,
                                    reader.chip.as_str(),
                                    reader.flash_size_mb
                                ));
                                if ui.small_button(t.action_select_in_flash).clicked() {
                                    self.selected_device_idx = idx;
                                    self.accepted_risk = false;
                                    self.tab = ActiveTab::Flash;
                                }
                            });
                        }
                        if matches == 0 {
                            ui.label(extra.no_matches);
                            if ui.button(extra.clear_filters).clicked() {
                                self.devices_query.clear();
                                self.devices_chip_filter = None;
                            }
                        }
                    }
                    ActiveTab::Firmwares => {
                        ui.heading(t.nav_firmwares);
                        ui.horizontal_wrapped(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.firmwares_query)
                                    .hint_text(t.filter_placeholder),
                            );
                            ui.selectable_value(
                                &mut self.firmwares_chip_filter,
                                None,
                                t.filter_all_chips,
                            );
                            for chip in [
                                ChipFamily::Esp32C3,
                                ChipFamily::Esp32S3,
                                ChipFamily::Esp32S31,
                            ] {
                                ui.selectable_value(
                                    &mut self.firmwares_chip_filter,
                                    Some(chip),
                                    chip.as_str(),
                                );
                            }
                        });
                        ui.separator();
                        let q = self.firmwares_query.trim().to_ascii_lowercase();
                        let mut matches = 0usize;
                        for (idx, fw) in firmware_entries().iter().enumerate() {
                            if let Some(chip) = self.firmwares_chip_filter {
                                if !fw.supported_chips.contains(&chip) {
                                    continue;
                                }
                            }
                            if !q.is_empty()
                                && !fw.name.to_ascii_lowercase().contains(&q)
                                && !fw.repo_url.to_ascii_lowercase().contains(&q)
                            {
                                continue;
                            }
                            matches += 1;
                            ui.horizontal_wrapped(|ui| {
                                ui.label(format!("{} — {}", fw.name, fw.repo_url));
                                if ui.small_button(t.action_select_in_flash).clicked() {
                                    self.selected_firmware_idx = idx;
                                    self.accepted_risk = false;
                                    self.tab = ActiveTab::Flash;
                                }
                            });
                        }
                        if matches == 0 {
                            ui.label(extra.no_matches);
                            if ui.button(extra.clear_filters).clicked() {
                                self.firmwares_query.clear();
                                self.firmwares_chip_filter = None;
                            }
                        }
                    }
                    ActiveTab::Debug => {
                        ui.heading(t.nav_debug);
                        ui.label(t.debug_desc);
                        ui.separator();
                        ui.strong(extra.reference_partition_map);
                        egui::Grid::new("debug_partition_map")
                            .striped(true)
                            .min_col_width(72.0)
                            .show(ui, |ui| {
                                ui.strong(extra.col_partition);
                                ui.strong(extra.col_type);
                                ui.strong(extra.col_offset);
                                ui.strong(extra.col_size);
                                ui.strong(extra.col_purpose);
                                ui.end_row();
                                for (name, kind, offset, size, purpose) in REFERENCE_PARTITION_MAP {
                                    ui.label(name);
                                    ui.label(kind);
                                    ui.monospace(offset);
                                    ui.monospace(size);
                                    ui.label(purpose);
                                    ui.end_row();
                                }
                            });
                        ui.separator();
                        if ui.button(t.action_refresh_ports).clicked() {
                            self.refresh_ports();
                        }
                        for port in &self.ports {
                            ui.label(format!(
                                "{} — {}{}",
                                port.name,
                                port.product,
                                if port.likely_esp { " [ESP]" } else { "" }
                            ));
                        }
                    }
                    ActiveTab::Settings => {
                        ui.heading(t.nav_settings);
                        ui.horizontal(|ui| {
                            let changed_light = ui
                                .selectable_value(
                                    &mut self.theme,
                                    ThemeMode::PaperLight,
                                    t.theme_light,
                                )
                                .changed();
                            let changed_dark = ui
                                .selectable_value(
                                    &mut self.theme,
                                    ThemeMode::ObsidianDark,
                                    t.theme_dark,
                                )
                                .changed();
                            if changed_light || changed_dark {
                                self.save_prefs();
                            }
                        });
                        if egui::ComboBox::from_label(t.label_language)
                            .selected_text(language_native_name(self.language_code))
                            .show_ui(ui, |ui| {
                                let mut changed = false;
                                for code in SUPPORTED_LANGUAGES {
                                    changed |= ui
                                        .selectable_value(
                                            &mut self.language_code,
                                            code,
                                            language_native_name(code),
                                        )
                                        .changed();
                                }
                                changed
                            })
                            .inner
                            .unwrap_or(false)
                        {
                            self.save_prefs();
                        }
                        if requires_extended_font_fallback(self.language_code)
                            && !self.fallback_font_loaded
                        {
                            ui.label(extra.note_extended_fonts);
                        }
                    }
                    ActiveTab::About => {
                        ui.heading(format!(
                            "Nuflash - E-Ink Reader Firmware Flasher v{APP_VERSION} (Beta)"
                        ));
                        ui.label("RustedNewfie Suite");
                        ui.label("Companion projects: Nuflow · Nufolio · Nuframe");
                        ui.separator();
                        ui.colored_label(accent_color(self.theme), t.warning_title);
                        ui.label(t.about_disclaimer);
                        ui.separator();
                        ui.label("License: MIT");
                        ui.label("Repository: https://github.com/RustedNewfie/Nuflash");
                    }
                });
            });
        });
    }
}

fn accent_color(theme: ThemeMode) -> egui::Color32 {
    match theme {
        ThemeMode::PaperLight => egui::Color32::from_rgb(0xB4, 0x53, 0x09),
        ThemeMode::ObsidianDark => egui::Color32::from_rgb(0xE2, 0x84, 0x30),
    }
}

fn error_color(theme: ThemeMode) -> egui::Color32 {
    match theme {
        ThemeMode::PaperLight => egui::Color32::from_rgb(0x99, 0x1B, 0x1B),
        ThemeMode::ObsidianDark => egui::Color32::from_rgb(0xFC, 0xA5, 0xA5),
    }
}

fn nuflash_visuals(theme: ThemeMode) -> egui::Visuals {
    let mut visuals = match theme {
        ThemeMode::PaperLight => {
            let mut v = egui::Visuals::light();
            let fg = egui::Color32::from_rgb(0x17, 0x1B, 0x21);
            v.panel_fill = egui::Color32::from_rgb(0xF6, 0xF5, 0xF1);
            v.window_fill = egui::Color32::from_rgb(0xFF, 0xFF, 0xFF);
            v.extreme_bg_color = egui::Color32::from_rgb(0xFC, 0xFB, 0xF8);
            v.faint_bg_color = egui::Color32::from_rgb(0xFA, 0xF9, 0xF5);
            v.widgets.noninteractive.fg_stroke.color = fg;
            v.widgets.inactive.bg_fill = egui::Color32::from_rgb(0xEA, 0xE7, 0xDF);
            v.widgets.inactive.fg_stroke.color = fg;
            v.widgets.hovered.bg_fill = egui::Color32::from_rgb(0xDF, 0xDA, 0xCF);
            v.widgets.hovered.fg_stroke.color = fg;
            v.widgets.active.bg_fill = egui::Color32::from_rgb(0xD4, 0xCE, 0xC1);
            v.widgets.active.fg_stroke.color = fg;
            v.hyperlink_color = accent_color(theme);
            v.selection.bg_fill = egui::Color32::from_rgb(0xB4, 0x53, 0x09);
            v.selection.stroke = egui::Stroke::new(1.0_f32, egui::Color32::WHITE);
            v
        }
        ThemeMode::ObsidianDark => {
            let mut v = egui::Visuals::dark();
            let fg = egui::Color32::from_rgb(0xED, 0xF0, 0xF5);
            v.panel_fill = egui::Color32::from_rgb(0x0D, 0x10, 0x16);
            v.window_fill = egui::Color32::from_rgb(0x15, 0x1A, 0x23);
            v.extreme_bg_color = egui::Color32::from_rgb(0x11, 0x15, 0x1D);
            v.faint_bg_color = egui::Color32::from_rgb(0x10, 0x14, 0x1C);
            v.widgets.noninteractive.fg_stroke.color = fg;
            v.widgets.inactive.bg_fill = egui::Color32::from_rgb(0x1F, 0x26, 0x33);
            v.widgets.inactive.fg_stroke.color = fg;
            v.widgets.hovered.bg_fill = egui::Color32::from_rgb(0x2A, 0x33, 0x44);
            v.widgets.hovered.fg_stroke.color = fg;
            v.widgets.active.bg_fill = egui::Color32::from_rgb(0x35, 0x40, 0x54);
            v.widgets.active.fg_stroke.color = fg;
            v.hyperlink_color = accent_color(theme);
            v.selection.bg_fill = egui::Color32::from_rgb(0xE2, 0x84, 0x30);
            v.selection.stroke =
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(0x11, 0x15, 0x1D));
            v
        }
    };
    visuals.widgets.active.bg_stroke.color = accent_color(theme);
    visuals
}

#[cfg(feature = "espflash-backend")]
fn format_identity(identity: &DeviceIdentity) -> String {
    let probe = &identity.probe;
    let mut out = format!(
        "{} · {} MB flash",
        probe.chip.as_str(),
        probe.flash_size_bytes / (1024 * 1024)
    );
    if let Some((major, minor)) = probe.chip_revision {
        out.push_str(&format!(" · rev v{major}.{minor}"));
    }
    if let Some(mac) = &probe.mac_address {
        out.push_str(&format!(" · MAC {mac}"));
    }
    if let Some(err) = &identity.partition_error {
        out.push_str(&format!("\n{err}"));
    } else {
        for part in &identity.partitions {
            out.push_str(&format!(
                "\n{} @ {:#08x} ({} KB)",
                part.label,
                part.offset,
                part.size / 1024
            ));
        }
    }
    out
}

fn format_stage(stage: FlashStage) -> &'static str {
    match stage {
        FlashStage::Idle => "Idle",
        FlashStage::Connecting => "Connecting",
        FlashStage::Probing => "Probing flash",
        FlashStage::Erasing => "Erasing sectors",
        FlashStage::RepairingPartitions => "Repairing partitions",
        FlashStage::Writing => "Writing image",
        FlashStage::Reading => "Reading backup",
        FlashStage::Verifying => "Verifying digest",
        FlashStage::Resetting => "Resetting device",
        FlashStage::Done => "Complete",
        FlashStage::Cancelled => "Cancelled",
        FlashStage::Failed => "Failed",
    }
}

/// Probe standard OS font locations for broad Unicode fallback glyphs (zero bundled assets).
fn install_os_fallback_fonts(ctx: &egui::Context) -> bool {
    const CANDIDATES: &[&str] = &[
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansArabic-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
        "/System/Library/Fonts/SFNS.ttf",
        "C:\\Windows\\Fonts\\segoeui.ttf",
        "C:\\Windows\\Fonts\\arial.ttf",
    ];
    let mut defs = egui::FontDefinitions::default();
    let mut loaded = 0usize;
    for path in CANDIDATES {
        if let Ok(bytes) = fs::read(path) {
            let key = format!("os_fallback_{loaded}");
            defs.font_data
                .insert(key.clone(), Arc::new(egui::FontData::from_owned(bytes)));
            if let Some(prop) = defs.families.get_mut(&egui::FontFamily::Proportional) {
                prop.push(key);
            }
            loaded += 1;
            if loaded >= 3 {
                break;
            }
        }
    }
    if loaded > 0 {
        ctx.set_fonts(defs);
        true
    } else {
        false
    }
}

const APP_ICON_BYTES: &[u8] = include_bytes!("../../../assets/icon.png");

fn load_app_icon_data() -> std::sync::Arc<egui::IconData> {
    let decoded = image::load_from_memory(APP_ICON_BYTES)
        .expect("bundled app icon PNG must decode")
        .to_rgba8();
    let (width, height) = decoded.dimensions();
    std::sync::Arc::new(egui::IconData {
        rgba: decoded.into_raw(),
        width,
        height,
    })
}

fn main() -> eframe::Result<()> {
    let _ = env_logger::try_init();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("io.github.rustednewfie.nuflash")
            .with_inner_size([1080.0, 720.0])
            .with_min_inner_size([760.0, 520.0])
            .with_icon(load_app_icon_data()),
        ..Default::default()
    };
    eframe::run_native(
        "Nuflash - E-Ink Reader Firmware Flasher",
        options,
        Box::new(|_cc| {
            let mut app = NuflashApp::default();
            app.load_prefs();
            app.refresh_ports();
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flash_button_requires_risk_backup_file_port_and_merged_preset() {
        let mut app = NuflashApp::default();
        assert!(!app.can_initiate_flash());

        app.accepted_risk = true;
        // Missing selected .bin file and serial port must still keep Flash disabled.
        assert!(!app.can_initiate_flash());

        app.selected_bin_path = Some(PathBuf::from("firmware.bin"));
        // No backup proof yet: still disabled (default preset is split
        // CrossPoint too).
        assert!(!app.can_initiate_flash());
        app.backup_proof = Some(BackupProof {
            manifest: nuflash_core::BackupManifest {
                device_id: "x4".into(),
                chip: ChipFamily::Esp32C3,
                start_offset: 0,
                length_bytes: 16 * 1024 * 1024,
                sha256: "0".repeat(64),
                created_at_utc: "2026-12-29T00:00:00Z".parse().unwrap(),
                nuflash_version: APP_VERSION.into(),
                flash_size_bytes: Some(16 * 1024 * 1024),
                jedec_id: None,
            },
            path: PathBuf::from("backup.bin"),
        });
        app.ports.push(DetectedPort {
            name: "/dev/ttyACM0".into(),
            product: "ESP32-C3".into(),
            vid_pid: Some((0x303A, 0x1001)),
            likely_esp: true,
        });
        // Split preset cannot flash from the UI yet.
        assert!(!app.can_initiate_flash());
        let crossink_idx = firmware_entries()
            .iter()
            .position(|f| f.id == "crossink")
            .unwrap();
        app.selected_firmware_idx = crossink_idx;
        assert!(app.can_initiate_flash());

        let s31_idx = reader_profiles()
            .iter()
            .position(|r| r.id == "metalio-eink4-plus")
            .unwrap();
        let s31_fw = firmware_entries()
            .iter()
            .position(|f| f.id == "metalio-eink4-plus")
            .unwrap();
        app.selected_device_idx = s31_idx;
        app.selected_firmware_idx = s31_fw;
        // ESP32-S31 is no longer gated; backup guardrail protects it.
        assert!(app.can_initiate_flash());
    }

    #[test]
    fn out_of_bounds_indices_do_not_panic() {
        let mut app = NuflashApp::default();
        app.selected_device_idx = 999;
        app.selected_firmware_idx = 999;
        app.accepted_risk = true;
        assert!(app.current_reader().is_none());
        assert!(app.current_firmware().is_none());
        assert!(!app.can_initiate_flash());
    }

    #[test]
    fn stage_labels_are_human_readable_and_visuals_apply_palette() {
        assert_eq!(
            format_stage(FlashStage::RepairingPartitions),
            "Repairing partitions"
        );
        assert_eq!(format_stage(FlashStage::Reading), "Reading backup");
        assert_eq!(format_stage(FlashStage::Done), "Complete");
        let light = nuflash_visuals(ThemeMode::PaperLight);
        let dark = nuflash_visuals(ThemeMode::ObsidianDark);
        assert_eq!(light.panel_fill, egui::Color32::from_rgb(0xF6, 0xF5, 0xF1));
        assert_eq!(dark.panel_fill, egui::Color32::from_rgb(0x0D, 0x10, 0x16));
        assert!(light.override_text_color.is_none());
        assert!(dark.override_text_color.is_none());
        assert_ne!(
            error_color(ThemeMode::PaperLight),
            error_color(ThemeMode::ObsidianDark)
        );
    }

    #[test]
    fn validation_requires_selected_bin_and_backup_scopes_clamp_4mb() {
        let app = NuflashApp::default();
        let reader = app.current_reader().unwrap();
        let fw = app.current_firmware().unwrap();
        assert!(app.validate_selected_file_plan(reader, fw).is_err());
        assert_eq!(BackupScope::App0.range(4), (0x10000, 0x3F_0000));
        assert_eq!(BackupScope::Partitions.range(16), (0, 0x10000));
        assert_eq!(BackupScope::Full.range(16), (0, 16 * 1024 * 1024));
    }

    #[test]
    fn prefs_round_trip_and_ignore_unknown_values() {
        let mut app = NuflashApp::default();
        app.theme = ThemeMode::ObsidianDark;
        app.language_code = "ar";
        app.baud_rate = BaudRate::B115200;
        app.verify_after_write = false;
        let saved = app.serialize_prefs();

        let mut restored = NuflashApp::default();
        restored.apply_serialized_prefs(&saved);
        assert_eq!(restored.theme, ThemeMode::ObsidianDark);
        assert_eq!(restored.language_code, "ar");
        assert_eq!(restored.baud_rate, BaudRate::B115200);
        assert!(!restored.verify_after_write);

        restored.apply_serialized_prefs("language=invalid\nbaud=999\n");
        assert_eq!(restored.language_code, "ar");
        assert_eq!(restored.baud_rate, BaudRate::B115200);

        restored.apply_serialized_prefs("language=ZH-TW\n");
        assert_eq!(restored.language_code, "zh-TW");
    }

    #[test]
    fn prerequisite_hints_and_independent_tab_filters_work() {
        let mut app = NuflashApp::default();
        assert!(app.flash_prerequisite_hint().is_some());
        app.devices_query = "xteink".into();
        app.firmwares_query = "crosspoint".into();
        assert_ne!(app.devices_query, app.firmwares_query);
        app.devices_chip_filter = Some(ChipFamily::Esp32C3);
        app.firmwares_chip_filter = Some(ChipFamily::Esp32S3);
        assert_ne!(app.devices_chip_filter, app.firmwares_chip_filter);
    }

    #[test]
    fn poll_worker_clears_active_rx_on_terminal_stage_and_preserves_progress() {
        let mut app = NuflashApp::default();
        let (tx, rx) = mpsc::channel();
        app.active_rx = Some(rx);
        app.progress_owner = Some(ProgressOwner::Backup);
        tx.send(FlashEvent {
            stage: FlashStage::Done,
            progress_percent: 100,
            message: "Backup complete".into(),
        })
        .unwrap();
        let ctx = egui::Context::default();
        app.poll_worker(&ctx);
        assert!(app.active_rx.is_none());
        assert_eq!(app.progress_owner, Some(ProgressOwner::Backup));
        assert_eq!(app.progress_percent, 100);
        assert_eq!(app.status_line, "Backup complete");
    }
}
