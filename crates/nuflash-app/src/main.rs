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
#[cfg(test)]
use nuflash_core::ChipFamily;
use nuflash_core::{validate_flash_plan, BaudRate, APP_VERSION};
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
    Debug,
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
    status_line: String,
    active_rx: Option<Receiver<FlashEvent>>,
    active_validation_rx: Option<Receiver<Result<String, String>>>,
    identity_rx: Option<Receiver<IdentityResult>>,
    identity_text: Option<String>,
    backup_proof: Option<BackupProof>,
    confirm_flash_open: bool,
    show_settings: bool,
    show_about: bool,
    active_cancel: Option<Arc<AtomicBool>>,
    progress_owner: Option<ProgressOwner>,
    progress_percent: u8,
    progress_stage: FlashStage,
    icons: Option<AppIcons>,
    app_icon_texture: Option<egui::TextureHandle>,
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
            status_line: format!(
                "Nuflash v{APP_VERSION} ready. Select a reader and back up first."
            ),
            active_rx: None,
            active_validation_rx: None,
            identity_rx: None,
            identity_text: None,
            backup_proof: None,
            confirm_flash_open: false,
            show_settings: false,
            show_about: false,
            active_cancel: None,
            progress_owner: None,
            progress_percent: 0,
            progress_stage: FlashStage::Idle,
            icons: None,
            app_icon_texture: None,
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
            install_bundled_fonts(ctx);
            self.fallback_font_loaded = true;
            self.icons = Some(AppIcons::load(ctx));
            self.app_icon_texture = Some(load_app_icon_texture(ctx));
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

        // Sibling top header: icon + name + version left, main tabs, and
        // Settings/About buttons at the top-right corner (no sidebar).
        egui::Panel::top("nuflash_header").show(ui_root, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if let Some(handle) = self.app_icon_texture.as_ref() {
                    let sized = egui::load::SizedTexture::new(handle.id(), egui::vec2(26.0, 26.0));
                    ui.add(
                        egui::Image::from_texture(sized)
                            .fit_to_exact_size(egui::vec2(26.0, 26.0))
                            .alt_text("Nuflash"),
                    );
                }
                ui.label(bold_text("Nuflash", 17.0));
                ui.separator();
                ui.small(format!("v{APP_VERSION}"));
                ui.add_space(8.0);
                let icons = self.icons.as_ref();
                nav_item(
                    ui,
                    &mut self.tab,
                    ActiveTab::Flash,
                    icons.map(|i| &i.zap),
                    t.nav_flash,
                );
                nav_item(
                    ui,
                    &mut self.tab,
                    ActiveTab::Backup,
                    icons.map(|i| &i.archive),
                    t.nav_backup,
                );
                nav_item(
                    ui,
                    &mut self.tab,
                    ActiveTab::Debug,
                    icons.map(|i| &i.wrench),
                    t.nav_debug,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let icons = self.icons.as_ref();
                    if ui
                        .add(secondary_icon_button(
                            icons.map(|i| &i.about),
                            t.nav_about,
                            ui,
                            true,
                        ))
                        .clicked()
                    {
                        self.show_about = true;
                    }
                    if ui
                        .add(secondary_icon_button(
                            icons.map(|i| &i.settings),
                            t.nav_settings,
                            ui,
                            true,
                        ))
                        .clicked()
                    {
                        self.show_settings = true;
                    }
                });
            });
            ui.add_space(4.0);
        });

        // Sibling bottom status line.
        egui::Panel::bottom("nuflash_status").show(ui_root, |ui| {
            ui.add_space(2.0);
            ui.label(&self.status_line);
            ui.add_space(2.0);
        });

        if !self.show_settings
            && !self.show_about
            && ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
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
                        eink_card_frame(ui).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                draw_icon(ui, self.icons.as_ref().map(|i| &i.alert), 16.0);
                                ui.label(
                                    bold_text(t.warning_title, 14.0)
                                        .color(warning_color(self.theme)),
                                );
                            });
                            ui.label(t.warning_body);
                        });
                        ui.add_space(6.0);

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
                                if ui
                                    .add(secondary_icon_button(
                                        self.icons.as_ref().map(|i| &i.refresh),
                                        t.action_refresh_ports,
                                        ui,
                                        true,
                                    ))
                                    .clicked()
                                {
                                    self.refresh_ports();
                                }
                                if ui
                                    .add(secondary_icon_button(
                                        self.icons.as_ref().map(|i| &i.folder),
                                        t.action_choose_file,
                                        ui,
                                        true,
                                    ))
                                    .clicked()
                                {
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
                                .add_enabled(
                                    !busy,
                                    secondary_icon_button(
                                        self.icons.as_ref().map(|i| &i.shield),
                                        t.action_select_backup,
                                        ui,
                                        !busy,
                                    ),
                                )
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
                                .add_enabled(
                                    enabled,
                                    primary_icon_button(
                                        self.icons.as_ref().map(|i| &i.zap),
                                        t.action_flash,
                                        ui,
                                        enabled,
                                    ),
                                )
                                .clicked()
                            {
                                self.confirm_flash_open = true;
                            }
                            if let Some(cancel) = &self.active_cancel {
                                if ui
                                    .add(secondary_icon_button(
                                        self.icons.as_ref().map(|i| &i.x),
                                        t.action_cancel,
                                        ui,
                                        true,
                                    ))
                                    .clicked()
                                {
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
                                        if ui
                                            .add(primary_icon_button(
                                                self.icons.as_ref().map(|i| &i.zap),
                                                t.action_flash,
                                                ui,
                                                true,
                                            ))
                                            .clicked()
                                        {
                                            confirmed = true;
                                        }
                                        if ui
                                            .add(secondary_icon_button(
                                                self.icons.as_ref().map(|i| &i.x),
                                                t.action_cancel,
                                                ui,
                                                true,
                                            ))
                                            .clicked()
                                        {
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
                        heading(ui, t.nav_backup);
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
                                .add_enabled(
                                    !busy,
                                    secondary_icon_button(
                                        self.icons.as_ref().map(|i| &i.refresh),
                                        t.action_refresh_ports,
                                        ui,
                                        !busy,
                                    ),
                                )
                                .clicked()
                            {
                                self.refresh_ports();
                            }
                            if ui
                                .add_enabled(
                                    !busy,
                                    secondary_icon_button(
                                        self.icons.as_ref().map(|i| &i.search),
                                        t.action_identify,
                                        ui,
                                        !busy,
                                    ),
                                )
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
                                .add_enabled(
                                    !busy,
                                    primary_icon_button(
                                        self.icons.as_ref().map(|i| &i.archive),
                                        t.action_backup,
                                        ui,
                                        !busy,
                                    ),
                                )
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
                                if ui
                                    .add(secondary_icon_button(
                                        self.icons.as_ref().map(|i| &i.x),
                                        t.action_cancel,
                                        ui,
                                        true,
                                    ))
                                    .clicked()
                                {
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
                    ActiveTab::Debug => {
                        heading(ui, t.nav_debug);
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
                        if ui
                            .add(secondary_icon_button(
                                self.icons.as_ref().map(|i| &i.refresh),
                                t.action_refresh_ports,
                                ui,
                                true,
                            ))
                            .clicked()
                        {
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
                });
            });
        });
        self.render_settings_window(ctx, t, extra);
        self.render_about_window(ctx, t);
    }
}

impl NuflashApp {
    /// Sibling-style Settings window (centered, non-resizable, Esc/X close).
    fn render_settings_window(
        &mut self,
        ctx: &egui::Context,
        t: &UiStrings,
        extra: &nuflash_i18n::ExtraUiStrings,
    ) {
        if !self.show_settings {
            return;
        }
        let mut open = self.show_settings;
        egui::Window::new(t.nav_settings)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_min_width(340.0);
                ui.set_max_width(520.0);
                ui.horizontal(|ui| {
                    let light_active = self.theme == ThemeMode::PaperLight;
                    let dark_active = self.theme == ThemeMode::ObsidianDark;
                    let light_btn = if light_active {
                        primary_icon_button(
                            self.icons.as_ref().map(|i| &i.sun),
                            t.theme_light,
                            ui,
                            true,
                        )
                    } else {
                        secondary_icon_button(
                            self.icons.as_ref().map(|i| &i.sun),
                            t.theme_light,
                            ui,
                            true,
                        )
                    };
                    let dark_btn = if dark_active {
                        primary_icon_button(
                            self.icons.as_ref().map(|i| &i.moon),
                            t.theme_dark,
                            ui,
                            true,
                        )
                    } else {
                        secondary_icon_button(
                            self.icons.as_ref().map(|i| &i.moon),
                            t.theme_dark,
                            ui,
                            true,
                        )
                    };
                    let mut changed = false;
                    if ui.add(light_btn).clicked() && !light_active {
                        self.theme = ThemeMode::PaperLight;
                        changed = true;
                    }
                    if ui.add(dark_btn).clicked() && !dark_active {
                        self.theme = ThemeMode::ObsidianDark;
                        changed = true;
                    }
                    if changed {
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
                if requires_extended_font_fallback(self.language_code) && !self.fallback_font_loaded
                {
                    ui.label(extra.note_extended_fonts);
                }
            });
        let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        self.show_settings = open && !esc;
    }

    /// Sibling-style About window (centered, non-resizable, Esc/X close).
    fn render_about_window(&mut self, ctx: &egui::Context, t: &UiStrings) {
        if !self.show_about {
            return;
        }
        let mut open = self.show_about;
        egui::Window::new(t.nav_about)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_min_width(420.0);
                ui.set_max_width(560.0);
                ui.horizontal(|ui| {
                    if let Some(handle) = self.app_icon_texture.as_ref() {
                        let sized =
                            egui::load::SizedTexture::new(handle.id(), egui::vec2(48.0, 48.0));
                        ui.add(
                            egui::Image::from_texture(sized)
                                .fit_to_exact_size(egui::vec2(48.0, 48.0))
                                .alt_text("Nuflash"),
                        );
                    }
                    ui.vertical(|ui| {
                        heading(ui, "Nuflash - E-Ink Reader Firmware Flasher");
                        ui.small(format!("Version {APP_VERSION} (MIT License)"));
                    });
                });
                ui.add_space(6.0);
                ui.label("RustedNewfie Suite");
                ui.horizontal(|ui| {
                    ui.label("Companion projects:");
                    ui.hyperlink_to("Nuflow", "https://github.com/RustedNewfie/Nuflow");
                    ui.label("·");
                    ui.hyperlink_to("Nufolio", "https://github.com/RustedNewfie/Nufolio");
                    ui.label("·");
                    ui.hyperlink_to("Nuframe", "https://github.com/RustedNewfie/Nuframe");
                });
                ui.separator();
                eink_card_frame(ui).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        draw_icon(ui, self.icons.as_ref().map(|i| &i.alert), 16.0);
                        ui.label(bold_text(t.warning_title, 14.0).color(warning_color(self.theme)));
                    });
                    ui.label(t.about_disclaimer);
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Repository:");
                    ui.hyperlink_to(
                        "github.com/RustedNewfie/Nuflash",
                        "https://github.com/RustedNewfie/Nuflash",
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Icons:");
                    ui.hyperlink_to("Lucide Icons (ISC)", "https://lucide.dev");
                });
            });
        let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        self.show_about = open && !esc;
    }
}
// ---------------------------------------------------------------------------
// Sibling E-Ink theme (Nuflow/Nufolio/Nuframe parity).
// Exact monochrome tokens from the companions' src/app/theme.rs: Paper Light
// is pure white/black, Obsidian Dark is pure black/white, zero corner radius,
// zero shadows, 1px hairline borders, inverted selection. Status colors match
// the companions' console palette. Typography: Bitter Pro Regular (UI) +
// Bitter Pro Bold (headings/primary actions) with DejaVu Sans as the
// 44-language glyph fallback, embedded exactly like the siblings
// (assets/BitterPro-*.ttf, assets/DejaVuSans.ttf, assets/FONT-LICENSE.txt).
// Icons are white-on-transparent Lucide PNGs tinted to the ink color
// (assets/icons/, assets/LUCIDE-LICENSE.txt), same as the siblings.
// ---------------------------------------------------------------------------

struct AppIcons {
    zap: egui::TextureHandle,
    archive: egui::TextureHandle,
    wrench: egui::TextureHandle,
    settings: egui::TextureHandle,
    about: egui::TextureHandle,
    refresh: egui::TextureHandle,
    folder: egui::TextureHandle,
    shield: egui::TextureHandle,
    alert: egui::TextureHandle,
    search: egui::TextureHandle,
    x: egui::TextureHandle,
    sun: egui::TextureHandle,
    moon: egui::TextureHandle,
}

fn load_icon_texture(ctx: &egui::Context, name: &str, png_bytes: &[u8]) -> egui::TextureHandle {
    let decoded = image::load_from_memory(png_bytes)
        .expect("bundled Lucide PNG icon must decode")
        .to_rgba8();
    let size = [decoded.width() as usize, decoded.height() as usize];
    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, decoded.as_raw());
    ctx.load_texture(
        format!("lucide_{name}"),
        color_image,
        egui::TextureOptions::LINEAR,
    )
}

impl AppIcons {
    fn load(ctx: &egui::Context) -> Self {
        Self {
            zap: load_icon_texture(ctx, "zap", include_bytes!("../../../assets/icons/zap.png")),
            archive: load_icon_texture(
                ctx,
                "archive",
                include_bytes!("../../../assets/icons/archive.png"),
            ),
            wrench: load_icon_texture(
                ctx,
                "wrench",
                include_bytes!("../../../assets/icons/wrench.png"),
            ),
            settings: load_icon_texture(
                ctx,
                "settings",
                include_bytes!("../../../assets/icons/settings.png"),
            ),
            about: load_icon_texture(
                ctx,
                "about",
                include_bytes!("../../../assets/icons/about.png"),
            ),
            refresh: load_icon_texture(
                ctx,
                "refresh",
                include_bytes!("../../../assets/icons/refresh.png"),
            ),
            folder: load_icon_texture(
                ctx,
                "folder",
                include_bytes!("../../../assets/icons/folder.png"),
            ),
            shield: load_icon_texture(
                ctx,
                "shield",
                include_bytes!("../../../assets/icons/shield.png"),
            ),
            alert: load_icon_texture(
                ctx,
                "alert",
                include_bytes!("../../../assets/icons/alert.png"),
            ),
            search: load_icon_texture(
                ctx,
                "search",
                include_bytes!("../../../assets/icons/search.png"),
            ),
            x: load_icon_texture(ctx, "x", include_bytes!("../../../assets/icons/x.png")),
            sun: load_icon_texture(ctx, "sun", include_bytes!("../../../assets/icons/sun.png")),
            moon: load_icon_texture(
                ctx,
                "moon",
                include_bytes!("../../../assets/icons/moon.png"),
            ),
        }
    }
}

fn load_app_icon_texture(ctx: &egui::Context) -> egui::TextureHandle {
    let decoded = image::load_from_memory(APP_ICON_BYTES)
        .expect("bundled app icon PNG must decode")
        .to_rgba8();
    let size = [decoded.width() as usize, decoded.height() as usize];
    let img = egui::ColorImage::from_rgba_unmultiplied(size, decoded.as_raw());
    ctx.load_texture("nuflash_app_icon", img, egui::TextureOptions::LINEAR)
}

/// Bundled sibling fonts: Bitter Pro Regular + Bold, DejaVu Sans fallback.
fn install_bundled_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "eink_bitter_regular".into(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../../../assets/BitterPro-Regular.ttf"
        ))),
    );
    fonts.font_data.insert(
        "eink_bitter_bold".into(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../../../assets/BitterPro-Bold.ttf"
        ))),
    );
    fonts.font_data.insert(
        "unicode".into(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../../../assets/DejaVuSans.ttf"
        ))),
    );
    let prop = fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default();
    prop.clear();
    prop.push("eink_bitter_regular".into());
    prop.push("unicode".into());
    let bold = fonts
        .families
        .entry(egui::FontFamily::Name("BitterBold".into()))
        .or_default();
    bold.clear();
    bold.push("eink_bitter_bold".into());
    bold.push("unicode".into());
    let mono = fonts
        .families
        .entry(egui::FontFamily::Monospace)
        .or_default();
    mono.insert(0, "unicode".into());
    ctx.set_fonts(fonts);
    // Sibling text styles (Nuflow): Heading 18, Body/Button 13, Small 9.
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        ctx.style_mut_of(theme, |style| {
            style.text_styles.insert(
                egui::TextStyle::Heading,
                egui::FontId::new(18.0, egui::FontFamily::Name("BitterBold".into())),
            );
            style.text_styles.insert(
                egui::TextStyle::Body,
                egui::FontId::new(13.0, egui::FontFamily::Proportional),
            );
            style.text_styles.insert(
                egui::TextStyle::Button,
                egui::FontId::new(13.0, egui::FontFamily::Proportional),
            );
            style.text_styles.insert(
                egui::TextStyle::Small,
                egui::FontId::new(9.0, egui::FontFamily::Proportional),
            );
            style.text_styles.insert(
                egui::TextStyle::Monospace,
                egui::FontId::new(13.0, egui::FontFamily::Monospace),
            );
            style.spacing.interact_size.y = style.spacing.interact_size.y.max(24.0);
            style.spacing.scroll.floating = false;
            style.spacing.scroll.bar_width = 10.0;
        });
    }
}

fn bold_text(text: &str, size: f32) -> egui::RichText {
    egui::RichText::new(text)
        .family(egui::FontFamily::Name("BitterBold".into()))
        .size(size)
}

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(bold_text(text, 18.0));
}

fn icon_widget(
    tex: Option<&egui::TextureHandle>,
    size: f32,
    tint: egui::Color32,
) -> Option<egui::Image<'static>> {
    tex.map(|handle| {
        let sized = egui::load::SizedTexture::new(handle.id(), egui::vec2(size, size));
        egui::Image::from_texture(sized)
            .fit_to_exact_size(egui::vec2(size, size))
            .tint(tint)
    })
}

fn draw_icon(ui: &mut egui::Ui, tex: Option<&egui::TextureHandle>, size: f32) {
    if let Some(img) = icon_widget(tex, size, ui.visuals().text_color()) {
        ui.add(img.alt_text(""));
    }
}

/// Top-bar tab button: icon + label, inverted when active
/// (sibling selection token: ink fill, paper text).
fn nav_item(
    ui: &mut egui::Ui,
    current: &mut ActiveTab,
    tab: ActiveTab,
    icon: Option<&egui::TextureHandle>,
    label: &str,
) {
    let active = *current == tab;
    let dark = ui.visuals().dark_mode;
    let (fill, fg) = if active {
        if dark {
            (egui::Color32::WHITE, egui::Color32::BLACK)
        } else {
            (egui::Color32::BLACK, egui::Color32::WHITE)
        }
    } else if dark {
        (egui::Color32::BLACK, egui::Color32::WHITE)
    } else {
        (egui::Color32::WHITE, egui::Color32::BLACK)
    };
    let text = egui::RichText::new(label).color(fg).size(13.0);
    let img = icon_widget(icon, 15.0, fg);
    let btn = egui::Button::opt_image_and_text(img, Some(text.into()))
        .fill(fill)
        .stroke(egui::Stroke::new(
            1.0_f32,
            if active {
                fill
            } else if dark {
                egui::Color32::WHITE
            } else {
                egui::Color32::BLACK
            },
        ))
        .corner_radius(egui::CornerRadius::ZERO)
        .min_size(egui::vec2(0.0, 26.0));
    if ui.add(btn).clicked() {
        *current = tab;
    }
}

/// Sibling secondary button (theme.rs): paper fill, ink border/text, square.
fn secondary_icon_button(
    tex: Option<&egui::TextureHandle>,
    label: &str,
    ui: &egui::Ui,
    enabled: bool,
) -> egui::Button<'static> {
    let is_dark = ui.visuals().dark_mode;
    let bg = if is_dark {
        egui::Color32::from_rgb(0, 0, 0)
    } else {
        egui::Color32::from_rgb(255, 255, 255)
    };
    let fg = if !enabled {
        if is_dark {
            egui::Color32::from_gray(166)
        } else {
            egui::Color32::from_gray(89)
        }
    } else if is_dark {
        egui::Color32::from_rgb(255, 255, 255)
    } else {
        egui::Color32::from_rgb(0, 0, 0)
    };
    let border = if !enabled {
        if is_dark {
            egui::Color32::from_gray(60)
        } else {
            egui::Color32::from_gray(200)
        }
    } else if is_dark {
        egui::Color32::from_rgb(255, 255, 255)
    } else {
        egui::Color32::from_rgb(0, 0, 0)
    };
    let text = egui::RichText::new(label).color(fg).size(12.0);
    let img = icon_widget(tex, 14.0, fg);
    egui::Button::opt_image_and_text(img, Some(text.into()))
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .corner_radius(egui::CornerRadius::ZERO)
        .min_size(egui::vec2(0.0, 26.0))
}

/// Sibling primary button (theme.rs): inverted ink fill, Bitter Bold label.
fn primary_icon_button(
    tex: Option<&egui::TextureHandle>,
    label: &str,
    ui: &egui::Ui,
    enabled: bool,
) -> egui::Button<'static> {
    let is_dark = ui.visuals().dark_mode;
    let (fill, fg) = if !enabled {
        (
            if is_dark {
                egui::Color32::from_gray(30)
            } else {
                egui::Color32::from_gray(230)
            },
            if is_dark {
                egui::Color32::from_gray(200)
            } else {
                egui::Color32::from_gray(89)
            },
        )
    } else if is_dark {
        (egui::Color32::WHITE, egui::Color32::BLACK)
    } else {
        (egui::Color32::BLACK, egui::Color32::WHITE)
    };
    let border = if is_dark {
        egui::Color32::WHITE
    } else {
        egui::Color32::BLACK
    };
    let text = egui::RichText::new(label)
        .color(fg)
        .family(egui::FontFamily::Name("BitterBold".into()))
        .size(12.0);
    let img = icon_widget(tex, 14.0, fg);
    egui::Button::opt_image_and_text(img, Some(text.into()))
        .fill(fill)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .corner_radius(egui::CornerRadius::ZERO)
        .min_size(egui::vec2(0.0, 26.0))
}

fn eink_card_frame(ui: &egui::Ui) -> egui::Frame {
    let ink = ui.visuals().widgets.noninteractive.fg_stroke.color;
    let bg = ui.visuals().panel_fill;
    egui::Frame::NONE
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, ink))
        .inner_margin(egui::Margin::same(12))
}

/// Warning status color, matching the companions' console palette.
fn warning_color(theme: ThemeMode) -> egui::Color32 {
    match theme {
        ThemeMode::PaperLight => egui::Color32::from_rgb(146, 64, 14),
        ThemeMode::ObsidianDark => egui::Color32::from_rgb(252, 211, 77),
    }
}

/// Error status color, matching the companions' console palette.
fn error_color(theme: ThemeMode) -> egui::Color32 {
    match theme {
        ThemeMode::PaperLight => egui::Color32::from_rgb(185, 28, 28),
        ThemeMode::ObsidianDark => egui::Color32::from_rgb(252, 165, 165),
    }
}

/// Exact sibling monochrome E-Ink dual-theme visuals (companions'
/// `eink_visuals`): zero rounding, zero shadows, 1px hairlines.
fn nuflash_visuals(theme: ThemeMode) -> egui::Visuals {
    let dark = theme == ThemeMode::ObsidianDark;
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    let (bg, ink, hover_bg, track_bg) = if dark {
        (
            egui::Color32::from_rgb(0, 0, 0),
            egui::Color32::from_rgb(255, 255, 255),
            egui::Color32::from_gray(38),
            egui::Color32::from_gray(72),
        )
    } else {
        (
            egui::Color32::from_rgb(255, 255, 255),
            egui::Color32::from_rgb(0, 0, 0),
            egui::Color32::from_gray(232),
            egui::Color32::from_gray(216),
        )
    };
    visuals.dark_mode = dark;
    visuals.override_text_color = None;
    visuals.button_frame = true;
    visuals.panel_fill = bg;
    visuals.window_fill = bg;
    visuals.window_stroke = egui::Stroke::new(1.5_f32, ink);
    visuals.window_corner_radius = egui::CornerRadius::ZERO;
    visuals.window_shadow = egui::Shadow::NONE;
    visuals.popup_shadow = egui::Shadow::NONE;
    visuals.widgets.noninteractive.bg_fill = bg;
    visuals.widgets.noninteractive.weak_bg_fill = bg;
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, ink);
    visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, ink);
    visuals.widgets.noninteractive.corner_radius = egui::CornerRadius::ZERO;
    visuals.widgets.noninteractive.expansion = 0.0;
    visuals.widgets.inactive.bg_fill = track_bg;
    visuals.widgets.inactive.weak_bg_fill = bg;
    visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, ink);
    visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, ink);
    visuals.widgets.inactive.corner_radius = egui::CornerRadius::ZERO;
    visuals.widgets.inactive.expansion = 0.0;
    visuals.widgets.hovered.bg_fill = hover_bg;
    visuals.widgets.hovered.weak_bg_fill = hover_bg;
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.5_f32, ink);
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.5_f32, ink);
    visuals.widgets.hovered.corner_radius = egui::CornerRadius::ZERO;
    visuals.widgets.hovered.expansion = 0.0;
    visuals.widgets.active.bg_fill = hover_bg;
    visuals.widgets.active.weak_bg_fill = hover_bg;
    visuals.widgets.active.bg_stroke = egui::Stroke::new(2.5_f32, ink);
    visuals.widgets.active.fg_stroke = egui::Stroke::new(2.0_f32, ink);
    visuals.widgets.active.corner_radius = egui::CornerRadius::ZERO;
    visuals.widgets.active.expansion = 0.0;
    visuals.widgets.open.bg_fill = bg;
    visuals.widgets.open.weak_bg_fill = bg;
    visuals.widgets.open.bg_stroke = egui::Stroke::new(1.5_f32, ink);
    visuals.widgets.open.fg_stroke = egui::Stroke::new(1.0_f32, ink);
    visuals.widgets.open.corner_radius = egui::CornerRadius::ZERO;
    visuals.widgets.open.expansion = 0.0;
    visuals.selection.bg_fill = ink;
    visuals.selection.stroke = egui::Stroke::new(1.0_f32, bg);
    visuals.extreme_bg_color = bg;
    visuals.faint_bg_color = bg;
    visuals.hyperlink_color = ink;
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
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([920.0, 620.0])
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
        assert_eq!(light.panel_fill, egui::Color32::WHITE);
        assert_eq!(light.selection.bg_fill, egui::Color32::BLACK);
        assert_eq!(light.window_corner_radius, egui::CornerRadius::ZERO);
        assert_eq!(dark.panel_fill, egui::Color32::BLACK);
        assert_eq!(dark.selection.bg_fill, egui::Color32::WHITE);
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
    fn prerequisite_hints_work() {
        let app = NuflashApp::default();
        assert!(app.flash_prerequisite_hint().is_some());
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
