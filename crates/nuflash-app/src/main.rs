//! Nuflash native desktop entrypoint (Rust / eframe).
//! Run `cargo run -p nuflash-app` to launch the native flasher.

use eframe::egui;
use nuflash_catalog::{chip_artifact_tag, reader_profiles, FlashPlanOptions, ReaderProfile};
use nuflash_core::image::verify_merged_flash_image;
#[cfg(feature = "espflash-backend")]
use nuflash_core::sha256_hex;
#[cfg(test)]
use nuflash_core::ChipFamily;
use nuflash_core::{validate_flash_plan, BaudRate, FlashPlan, FlashSegment, APP_VERSION};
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
        "0x007000 (28 KB)",
        "ESP32-C3 / S3 / S31 2nd-stage loader",
    ),
    (
        "partitions",
        "data",
        "0x008000",
        "0x001000 (4 KB)",
        "Primary partition table header",
    ),
    (
        "nvs",
        "data",
        "0x009000",
        "0x005000 (20 KB)",
        "Wi-Fi, font, and device preferences",
    ),
    (
        "otadata",
        "data",
        "0x00E000",
        "0x002000 (8 KB)",
        "Active boot slot selector (app0 / app1)",
    ),
    (
        "app0",
        "app",
        "0x010000",
        "0x600000 (6 MB)",
        "Primary reader firmware slot",
    ),
    (
        "app1 / ota",
        "app",
        "0x610000",
        "0x600000 (6 MB)",
        "Secondary slot for rollback / OTA",
    ),
    (
        "storage",
        "fs",
        "0xC10000",
        "0x3F0000 (3.9 MB)",
        "LittleFS / fonts / caches on 16 MB chips",
    ),
];

/// Upstream flashing & recovery specification references (mirrors `SPEC_REFERENCES`).
const SPEC_REFERENCES: [(&str, &str, &str); 7] = [
    (
        "crosspoint-reader/crosspoint-tools",
        "https://github.com/crosspoint-reader/crosspoint-tools",
        "Image layout, partition packing, and recovery tooling spec",
    ),
    (
        "crosspoint-reader/xteink-flasher",
        "https://github.com/crosspoint-reader/xteink-flasher",
        "Web Serial flashing workflow, offset map, and reset sequence spec",
    ),
    (
        "uxjulia/inky-self-hosted",
        "https://github.com/uxjulia/inky-self-hosted",
        "Self-hosted firmware package manifest and release channel spec",
    ),
    (
        "freeink.org/#software",
        "https://freeink.org/#software",
        "Open e-ink software ecosystem conventions and hardware matrix",
    ),
    (
        "crosspointreader.com/debug",
        "https://crosspointreader.com/debug",
        "Partition layout repair and boot-region recovery procedure",
    ),
    (
        "crosspointreader.com/install",
        "https://crosspointreader.com/install",
        "First-time installation steps and USB-C Linux permission notes",
    ),
    (
        "inky.crossink.dev/#flash-tools",
        "https://inky.crossink.dev/#flash-tools",
        "Flash tools selection UI, stable/nightly channels, and verification flow",
    ),
];

type IdentityResult = Result<(String, Option<BackupProof>), String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProgressOwner {
    Flash,
    Backup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SettingsDraft {
    theme: ThemeMode,
    language_code: &'static str,
    baud_rate: BaudRate,
    verify_after_write: bool,
}

impl Default for SettingsDraft {
    fn default() -> Self {
        Self {
            theme: ThemeMode::PaperLight,
            language_code: "en",
            baud_rate: BaudRate::B921600,
            verify_after_write: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsAction {
    Apply,
    SaveDefault,
    Reset,
    Close,
}

struct NuflashApp {
    tab: ActiveTab,
    theme: ThemeMode,
    applied_theme: Option<ThemeMode>,
    fonts_configured: bool,
    fallback_font_loaded: bool,
    language_code: &'static str,
    selected_device_idx: usize,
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
    settings_draft: SettingsDraft,
    show_about: bool,
    active_cancel: Option<Arc<AtomicBool>>,
    progress_owner: Option<ProgressOwner>,
    progress_percent: u8,
    progress_stage: FlashStage,
    icons: Option<AppIcons>,
    app_icon_texture: Option<egui::TextureHandle>,
    repair_check_message: Option<Result<String, String>>,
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
            settings_draft: SettingsDraft::default(),
            show_about: false,
            active_cancel: None,
            progress_owner: None,
            progress_percent: 0,
            progress_stage: FlashStage::Idle,
            icons: None,
            app_icon_texture: None,
            repair_check_message: None,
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

    fn is_busy(&self) -> bool {
        self.active_rx.is_some()
            || self.active_validation_rx.is_some()
            || self.identity_rx.is_some()
    }

    fn can_initiate_flash(&self) -> bool {
        self.current_reader().is_some()
            && self.accepted_risk
            && !self.is_busy()
            && self.selected_bin_path.is_some()
            && self.backup_proof.is_some()
            && self.ports.get(self.selected_port_idx).is_some()
    }

    fn flash_prerequisite_hint(&self) -> Option<&'static str> {
        if self.current_reader().is_none() {
            return Some("Select a valid reader profile.");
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

    fn build_merged_flash_plan(
        reader: &ReaderProfile,
        baud_rate: BaudRate,
        file_len_u32: u32,
        opts: FlashPlanOptions,
    ) -> Result<FlashPlan, String> {
        let flash_size_bytes = reader
            .flash_size_mb
            .checked_mul(1024 * 1024)
            .ok_or_else(|| "Reader flash size overflows u32.".to_string())?;
        let tag = chip_artifact_tag(reader.chip);
        Ok(FlashPlan {
            chip: reader.chip,
            target_chip: reader.chip,
            flash_size_bytes,
            baud_rate,
            erase_before_write: opts.erase_before_write,
            verify_after_write: opts.verify_after_write,
            repair_partitions: opts.repair_partitions,
            user_accepted_risk: opts.user_accepted_risk,
            segments: vec![FlashSegment {
                label: "merged".to_string(),
                offset: 0x0000,
                size_bytes: file_len_u32,
                filename: format!("merged-firmware-{tag}.bin"),
            }],
            flash_mode: opts.flash_mode,
            flash_freq: opts.flash_freq,
            stub_enabled: true,
            verify_only: opts.verify_only,
        })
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

    fn current_settings_draft(&self) -> SettingsDraft {
        SettingsDraft {
            theme: self.theme,
            language_code: self.language_code,
            baud_rate: self.baud_rate,
            verify_after_write: self.verify_after_write,
        }
    }

    fn apply_settings_draft(&mut self, draft: SettingsDraft, persist: bool) {
        self.theme = draft.theme;
        self.language_code = draft.language_code;
        self.baud_rate = draft.baud_rate;
        self.verify_after_write = if cfg!(feature = "espflash-backend") {
            true
        } else {
            draft.verify_after_write
        };
        if persist {
            self.save_prefs();
        }
    }

    fn load_prefs(&mut self) {
        let Some(path) = Self::prefs_path() else {
            return;
        };
        if let Ok(content) = fs::read_to_string(path) {
            self.apply_serialized_prefs(&content);
        }
        self.settings_draft = self.current_settings_draft();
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

        verify_merged_flash_image(&bytes, reader.chip, flash_ceiling)
            .map_err(|e| format!("Merged image verification failed: {e}"))?;

        let plan = Self::build_merged_flash_plan(reader, baud_rate, file_len_u32, opts)?;
        validate_flash_plan(&plan).map_err(|e| e.to_string())?;
        Ok(format!(
            "Validated merged {} ({file_len_u32} B) -> {} @ {} baud.",
            path.display(),
            reader.name,
            baud_rate.as_u32()
        ))
    }

    #[cfg(test)]
    fn validate_selected_file_plan(&self, reader: &ReaderProfile) -> Result<String, String> {
        let Some(path) = &self.selected_bin_path else {
            return Err("Select a local firmware .bin file before validating flash.".to_string());
        };
        Self::validate_file_full(
            path,
            reader,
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

    fn start_async_validation(&mut self, reader: &'static ReaderProfile) {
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
            let res = Self::validate_file_full(&path, reader, baud_rate, opts);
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
    fn start_flash(&mut self, reader: &'static ReaderProfile) {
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
        if let Err(err) = Self::validate_file_full(&path, reader, self.baud_rate, opts) {
            self.status_line = format!("Validation blocked flash: {err}");
            return;
        }
        let Ok(file_len) = u32::try_from(bytes.len()) else {
            self.status_line = "Firmware image exceeds u32 flash range.".to_string();
            return;
        };
        let plan = match Self::build_merged_flash_plan(reader, self.baud_rate, file_len, opts) {
            Ok(plan) => plan,
            Err(err) => {
                self.status_line = err;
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
            path.display(),
            reader.name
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
    fn start_flash(&mut self, _reader: &'static ReaderProfile) {
        self.status_line =
            "Live hardware transport is disabled in this build (espflash-backend feature off); flashing is simulated only."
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
                        self.settings_draft = self.current_settings_draft();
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
                        let Some(current_reader) = self.current_reader() else {
                            ui.label("No reader profiles available.");
                            return;
                        };
                        let mut actions = FlashUiActions::default();

                        let outer_pad = 16.0_f32;
                        let content_w =
                            (ui.available_width() - outer_pad * 2.0).clamp(320.0, 1080.0);
                        let side_pad = ((ui.available_width() - content_w) * 0.5).max(outer_pad);

                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.add_space(side_pad);
                            ui.allocate_ui_with_layout(
                                egui::vec2(content_w, 0.0),
                                egui::Layout::top_down(align),
                                |ui| {
                                    ui.set_width(content_w);

                                    // 1. Full-width Safety Warning Banner + Backup First action
                                    eink_card_frame_padded(ui, 14).show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            draw_icon(
                                                ui,
                                                self.icons.as_ref().map(|i| &i.alert),
                                                18.0,
                                            );
                                            ui.add_space(4.0);
                                            let text_w = (ui.available_width() - 150.0).max(180.0);
                                            ui.allocate_ui_with_layout(
                                                egui::vec2(text_w, 0.0),
                                                egui::Layout::top_down(align),
                                                |ui| {
                                                    ui.set_width(text_w);
                                                    ui.label(bold_text(t.warning_title, 14.0));
                                                    ui.add_space(2.0);
                                                    ui.label(t.warning_body);
                                                },
                                            );
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui
                                                        .add(secondary_icon_button(
                                                            self.icons.as_ref().map(|i| &i.archive),
                                                            "Backup First",
                                                            ui,
                                                            true,
                                                        ))
                                                        .clicked()
                                                    {
                                                        actions.open_backup_tab = true;
                                                    }
                                                },
                                            );
                                        });
                                    });

                                    ui.add_space(16.0);

                                    // 2. Responsive 2-column layout (matches Web Preview Flash tab)
                                    let gap = 16.0_f32;
                                    let wide = content_w >= 720.0;
                                    let left_w = if wide {
                                        ((content_w - gap) * 0.58).floor()
                                    } else {
                                        content_w
                                    };
                                    let right_w = if wide {
                                        content_w - gap - left_w
                                    } else {
                                        content_w
                                    };

                                    if wide {
                                        ui.horizontal_top(|ui| {
                                            ui.allocate_ui_with_layout(
                                                egui::vec2(left_w, 0.0),
                                                egui::Layout::top_down(align),
                                                |ui| {
                                                    ui.set_width(left_w);
                                                    self.render_flash_left_card(
                                                        ui,
                                                        t,
                                                        current_reader,
                                                        busy,
                                                        align,
                                                        &mut actions,
                                                    );
                                                },
                                            );
                                            ui.add_space(gap);
                                            ui.allocate_ui_with_layout(
                                                egui::vec2(right_w, 0.0),
                                                egui::Layout::top_down(align),
                                                |ui| {
                                                    ui.set_width(right_w);
                                                    self.render_flash_right_column(
                                                        ui,
                                                        t,
                                                        extra,
                                                        current_reader,
                                                        busy,
                                                    );
                                                },
                                            );
                                        });
                                    } else {
                                        self.render_flash_left_card(
                                            ui,
                                            t,
                                            current_reader,
                                            busy,
                                            align,
                                            &mut actions,
                                        );
                                        ui.add_space(16.0);
                                        self.render_flash_right_column(
                                            ui,
                                            t,
                                            extra,
                                            current_reader,
                                            busy,
                                        );
                                    }
                                },
                            );
                        });

                        if actions.open_backup_tab {
                            self.tab = ActiveTab::Backup;
                        }
                        if actions.refresh_ports {
                            self.refresh_ports();
                        }
                        if actions.save_prefs {
                            self.save_prefs();
                        }
                        if actions.choose_bin {
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("ESP32 Firmware", &["bin"])
                                .pick_file()
                            {
                                self.status_line = format!("Selected image: {}", path.display());
                                self.selected_bin_path = Some(path);
                                self.start_async_validation(current_reader);
                            }
                        }
                        if actions.choose_backup {
                            self.select_existing_backup();
                        }

                        if self.confirm_flash_open {
                            let mut open = true;
                            let mut confirmed = false;
                            let mut cancelled = false;
                            egui::Window::new(t.flash_confirm_title)
                                .collapsible(false)
                                .resizable(false)
                                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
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
                                        "merged @ 0x00000000, {} baud, verify-after-write",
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
                                self.start_flash(current_reader);
                            } else if !open || cancelled {
                                self.confirm_flash_open = false;
                            }
                        }
                    }
                    ActiveTab::Backup => {
                        let Some(current_reader) = self.current_reader() else {
                            ui.label("No reader profiles available.");
                            return;
                        };
                        let mut actions = BackupUiActions::default();
                        let cancel_handle = self.active_cancel.clone();
                        let outer_pad = 16.0_f32;
                        let content_w =
                            (ui.available_width() - outer_pad * 2.0).clamp(320.0, 1080.0);
                        let side_pad = ((ui.available_width() - content_w) * 0.5).max(outer_pad);

                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.add_space(side_pad);
                            ui.allocate_ui_with_layout(
                                egui::vec2(content_w, 0.0),
                                egui::Layout::top_down(align),
                                |ui| {
                                    ui.set_width(content_w);

                                    // Card 1: Backup Reader Firmware
                                    eink_card_frame_padded(ui, 20).show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(bold_text("Backup Reader Firmware", 22.0));
                                        ui.add_space(2.0);
                                        ui.small(t.backup_desc);
                                        ui.add_space(14.0);

                                        ui.add_enabled_ui(!busy, |ui| {
                                            let readers = reader_profiles();
                                            let col_gap = 12.0_f32;
                                            let wide = ui.available_width() >= 680.0;
                                            let col_w = if wide {
                                                ((ui.available_width() - col_gap * 2.0) / 3.0)
                                                    .floor()
                                            } else {
                                                ui.available_width()
                                            };

                                            let render_reader_col =
                                                |ui: &mut egui::Ui,
                                                 selected_device_idx: &mut usize,
                                                 accepted_risk: &mut bool,
                                                 status_line: &mut String| {
                                                    ui.small(t.label_device);
                                                    ui.add_space(3.0);
                                                    let prev_device = *selected_device_idx;
                                                    egui::ComboBox::from_id_salt(
                                                        "backup_target_reader",
                                                    )
                                                    .width(ui.available_width())
                                                    .selected_text(format!(
                                                        "{} ({} MB)",
                                                        current_reader.name,
                                                        current_reader.flash_size_mb
                                                    ))
                                                    .show_ui(ui, |ui| {
                                                        for (idx, r) in readers.iter().enumerate() {
                                                            ui.selectable_value(
                                                                selected_device_idx,
                                                                idx,
                                                                format!(
                                                                    "{} ({} MB)",
                                                                    r.name, r.flash_size_mb
                                                                ),
                                                            );
                                                        }
                                                    });
                                                    if *selected_device_idx != prev_device {
                                                        *accepted_risk = false;
                                                        *status_line =
                                                            "Target reader changed; please re-acknowledge bricking risk."
                                                                .to_string();
                                                    }
                                                };

                                            let render_scope_col =
                                                |ui: &mut egui::Ui,
                                                 backup_scope: &mut BackupScope| {
                                                    ui.small(t.backup_scope_label);
                                                    ui.add_space(3.0);
                                                    egui::ComboBox::from_id_salt(
                                                        "backup_scope_select",
                                                    )
                                                    .width(ui.available_width())
                                                    .selected_text(backup_scope.label(t))
                                                    .show_ui(ui, |ui| {
                                                        for scope in [
                                                            BackupScope::Full,
                                                            BackupScope::Partitions,
                                                            BackupScope::App0,
                                                        ] {
                                                            ui.selectable_value(
                                                                backup_scope,
                                                                scope,
                                                                scope.label(t),
                                                            );
                                                        }
                                                    });
                                                };

                                            if wide {
                                                ui.horizontal_top(|ui| {
                                                    ui.allocate_ui_with_layout(
                                                        egui::vec2(col_w, 0.0),
                                                        egui::Layout::top_down(align),
                                                        |ui| {
                                                            ui.set_width(col_w);
                                                            render_reader_col(
                                                                ui,
                                                                &mut self.selected_device_idx,
                                                                &mut self.accepted_risk,
                                                                &mut self.status_line,
                                                            );
                                                        },
                                                    );
                                                    ui.add_space(col_gap);
                                                    ui.allocate_ui_with_layout(
                                                        egui::vec2(col_w, 0.0),
                                                        egui::Layout::top_down(align),
                                                        |ui| {
                                                            ui.set_width(col_w);
                                                            render_scope_col(
                                                                ui,
                                                                &mut self.backup_scope,
                                                            );
                                                        },
                                                    );
                                                    ui.add_space(col_gap);
                                                    ui.allocate_ui_with_layout(
                                                        egui::vec2(col_w, 0.0),
                                                        egui::Layout::top_down(align),
                                                        |ui| {
                                                            ui.set_width(col_w);
                                                            ui.small(t.label_serial_port);
                                                            ui.add_space(3.0);
                                                            ui.horizontal(|ui| {
                                                                let combo_w =
                                                                    (col_w - 34.0).max(80.0);
                                                                let port_label = self
                                                                    .ports
                                                                    .get(self.selected_port_idx)
                                                                    .map(|p| p.name.as_str())
                                                                    .unwrap_or("— No port —");
                                                                egui::ComboBox::from_id_salt(
                                                                    "backup_serial_port",
                                                                )
                                                                .width(combo_w)
                                                                .selected_text(port_label)
                                                                .show_ui(ui, |ui| {
                                                                    for (idx, p) in
                                                                        self.ports.iter().enumerate()
                                                                    {
                                                                        ui.selectable_value(
                                                                            &mut self
                                                                                .selected_port_idx,
                                                                            idx,
                                                                            format!(
                                                                                "{} ({})",
                                                                                p.name, p.product
                                                                            ),
                                                                        );
                                                                    }
                                                                });
                                                                if ui
                                                                    .add(square_icon_button(
                                                                        self.icons
                                                                            .as_ref()
                                                                            .map(|i| &i.refresh),
                                                                        ui,
                                                                        "R",
                                                                    ))
                                                                    .on_hover_text(
                                                                        t.action_refresh_ports,
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    actions.refresh_ports = true;
                                                                }
                                                            });
                                                        },
                                                    );
                                                });
                                            } else {
                                                render_reader_col(
                                                    ui,
                                                    &mut self.selected_device_idx,
                                                    &mut self.accepted_risk,
                                                    &mut self.status_line,
                                                );
                                                ui.add_space(8.0);
                                                render_scope_col(ui, &mut self.backup_scope);
                                                ui.add_space(8.0);
                                                ui.small(t.label_serial_port);
                                                ui.add_space(3.0);
                                                ui.horizontal(|ui| {
                                                    let combo_w =
                                                        (ui.available_width() - 34.0).max(80.0);
                                                    let port_label = self
                                                        .ports
                                                        .get(self.selected_port_idx)
                                                        .map(|p| p.name.as_str())
                                                        .unwrap_or("— No port —");
                                                    egui::ComboBox::from_id_salt(
                                                        "backup_serial_port_narrow",
                                                    )
                                                    .width(combo_w)
                                                    .selected_text(port_label)
                                                    .show_ui(ui, |ui| {
                                                        for (idx, p) in
                                                            self.ports.iter().enumerate()
                                                        {
                                                            ui.selectable_value(
                                                                &mut self.selected_port_idx,
                                                                idx,
                                                                format!(
                                                                    "{} ({})",
                                                                    p.name, p.product
                                                                ),
                                                            );
                                                        }
                                                    });
                                                    if ui
                                                        .add(square_icon_button(
                                                            self.icons
                                                                .as_ref()
                                                                .map(|i| &i.refresh),
                                                            ui,
                                                            "R",
                                                        ))
                                                        .on_hover_text(t.action_refresh_ports)
                                                        .clicked()
                                                    {
                                                        actions.refresh_ports = true;
                                                    }
                                                });
                                            }
                                        });

                                        ui.add_space(14.0);

                                        // Subtle command preview box (mirrors Web Preview)
                                        let (start, len) =
                                            self.backup_scope.range(current_reader.flash_size_mb);
                                        let end = start.saturating_add(len);
                                        let selected_port = self
                                            .ports
                                            .get(self.selected_port_idx)
                                            .map(|p| p.name.as_str())
                                            .unwrap_or("/dev/ttyACM0");
                                        let default_out = backup_filename_slug(
                                            current_reader.id,
                                            self.backup_scope,
                                        );
                                        eink_subtle_box_frame(ui).show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.monospace(backup_preview_command(
                                                selected_port,
                                                self.baud_rate,
                                                start,
                                                len,
                                                &default_out,
                                            ));
                                        });

                                        ui.add_space(14.0);

                                        // Bottom row: Range meta left, Identify + Start Backup right
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.small(format!(
                                                    "Range: {start:#08x} – {end:#08x} · {:.2} MB · {}",
                                                    len as f64 / (1024.0 * 1024.0),
                                                    current_reader.chip.as_str()
                                                ));
                                                ui.small(t.backup_readonly_note);
                                            });
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui
                                                        .add_enabled(
                                                            !busy,
                                                            primary_icon_button(
                                                                self.icons
                                                                    .as_ref()
                                                                    .map(|i| &i.archive),
                                                                t.action_backup,
                                                                ui,
                                                                !busy,
                                                            ),
                                                        )
                                                        .clicked()
                                                    {
                                                        actions.start_backup = true;
                                                    }
                                                    if ui
                                                        .add_enabled(
                                                            !busy,
                                                            secondary_icon_button(
                                                                self.icons
                                                                    .as_ref()
                                                                    .map(|i| &i.search),
                                                                t.action_identify,
                                                                ui,
                                                                !busy,
                                                            ),
                                                        )
                                                        .clicked()
                                                    {
                                                        actions.identify = true;
                                                    }
                                                    if let Some(cancel) = &cancel_handle {
                                                        if ui
                                                            .add(secondary_icon_button(
                                                                self.icons
                                                                    .as_ref()
                                                                    .map(|i| &i.x),
                                                                t.action_cancel,
                                                                ui,
                                                                true,
                                                            ))
                                                            .clicked()
                                                        {
                                                            cancel.store(true, Ordering::Release);
                                                        }
                                                    }
                                                },
                                            );
                                        });

                                        if self.progress_owner == Some(ProgressOwner::Backup)
                                            && self.progress_percent > 0
                                        {
                                            ui.add_space(10.0);
                                            ui.add(
                                                egui::ProgressBar::new(
                                                    f32::from(self.progress_percent) / 100.0,
                                                )
                                                .text(format!(
                                                    "{} ({}%)",
                                                    format_stage(self.progress_stage),
                                                    self.progress_percent
                                                )),
                                            );
                                        }
                                    });

                                    ui.add_space(16.0);

                                    // Card 2: Saved Backup & Device Status (mirrors Saved Backup Snapshots)
                                    eink_card_frame_padded(ui, 20).show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.label(bold_text(
                                                    "Saved Backup & Device Status",
                                                    16.0,
                                                ));
                                                ui.small(
                                                    "Native Rust backups compute real SHA-256 digests with a .manifest.json sidecar.",
                                                );
                                            });
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::TOP),
                                                |ui| {
                                                    let count_label = if self.backup_proof.is_some()
                                                    {
                                                        "1 verified"
                                                    } else {
                                                        "0 verified"
                                                    };
                                                    ui.small(count_label);
                                                },
                                            );
                                        });
                                        ui.add_space(12.0);
                                        if let Some(identity) = &self.identity_text {
                                            eink_subtle_box_frame(ui).show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.label(bold_text("Probed device", 12.5));
                                                ui.monospace(identity);
                                            });
                                            ui.add_space(8.0);
                                        }
                                        if let Some(proof) = &self.backup_proof {
                                            eink_subtle_box_frame(ui).show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.label(bold_text(
                                                    proof
                                                        .path
                                                        .file_name()
                                                        .and_then(|n| n.to_str())
                                                        .unwrap_or("backup.bin"),
                                                    13.0,
                                                ));
                                                ui.small(proof.path.display().to_string());
                                                ui.monospace(format!(
                                                    "{} · {:.2} MB · SHA-256 {}",
                                                    proof.manifest.chip.as_str(),
                                                    proof.manifest.length_bytes as f64
                                                        / (1024.0 * 1024.0),
                                                    proof.manifest.sha256
                                                ));
                                            });
                                        } else {
                                            ui.label(
                                                "No verified full backup recorded yet. Run Identify Device and a Full Flash backup above before flashing custom firmware.",
                                            );
                                        }
                                        if let Some(path) = &self.selected_backup_path {
                                            ui.add_space(6.0);
                                            ui.small(format!("Backup target: {}", path.display()));
                                        }
                                    });
                                },
                            );
                        });

                        if actions.refresh_ports {
                            self.refresh_ports();
                        }
                        if actions.identify {
                            self.start_identify();
                        }
                        if actions.start_backup {
                            let default_name =
                                backup_filename_slug(current_reader.id, self.backup_scope);
                            if let Some(path) = rfd::FileDialog::new()
                                .set_file_name(&default_name)
                                .save_file()
                            {
                                self.start_backup(path);
                            }
                        }
                    }
                    ActiveTab::Debug => {
                        let outer_pad = 16.0_f32;
                        let content_w =
                            (ui.available_width() - outer_pad * 2.0).clamp(320.0, 1080.0);
                        let side_pad = ((ui.available_width() - content_w) * 0.5).max(outer_pad);
                        let mut do_refresh_ports = false;

                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.add_space(side_pad);
                            ui.allocate_ui_with_layout(
                                egui::vec2(content_w, 0.0),
                                egui::Layout::top_down(align),
                                |ui| {
                                    ui.set_width(content_w);

                                    // Card 1: Debug & Partition Repair
                                    eink_card_frame_padded(ui, 20).show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.label(bold_text(t.nav_debug, 22.0));
                                                ui.add_space(2.0);
                                                ui.small(t.debug_desc);
                                            });
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::TOP),
                                                |ui| {
                                                    if ui
                                                        .add(primary_icon_button(
                                                            self.icons.as_ref().map(|i| &i.wrench),
                                                            "Validate Repair Plan",
                                                            ui,
                                                            true,
                                                        ))
                                                        .clicked()
                                                    {
                                                        let result =
                                                            validate_reference_partition_layout();
                                                        self.status_line = match &result {
                                                            Ok(msg) => msg.clone(),
                                                            Err(err) => err.clone(),
                                                        };
                                                        self.repair_check_message = Some(result);
                                                    }
                                                },
                                            );
                                        });

                                        if let Some(check) = &self.repair_check_message {
                                            ui.add_space(12.0);
                                            match check {
                                                Ok(msg) => {
                                                    eink_status_ok_frame(self.theme).show(
                                                        ui,
                                                        |ui| {
                                                            ui.set_width(ui.available_width());
                                                            ui.label(
                                                                egui::RichText::new(msg)
                                                                    .small()
                                                                    .color(ok_color(self.theme)),
                                                            );
                                                        },
                                                    );
                                                }
                                                Err(err) => {
                                                    eink_subtle_box_frame(ui).show(ui, |ui| {
                                                        ui.set_width(ui.available_width());
                                                        ui.label(
                                                            egui::RichText::new(err)
                                                                .small()
                                                                .color(error_color(self.theme)),
                                                        );
                                                    });
                                                }
                                            }
                                        }

                                        ui.add_space(16.0);
                                        let muted = if self.theme == ThemeMode::ObsidianDark {
                                            egui::Color32::from_gray(170)
                                        } else {
                                            egui::Color32::from_gray(95)
                                        };

                                        // Header row
                                        egui::Grid::new("debug_partition_map_grid")
                                            .num_columns(5)
                                            .min_col_width(64.0)
                                            .spacing([18.0, 10.0])
                                            .show(ui, |ui| {
                                                ui.label(
                                                    egui::RichText::new(extra.col_partition)
                                                        .small()
                                                        .color(muted),
                                                );
                                                ui.label(
                                                    egui::RichText::new(extra.col_type)
                                                        .small()
                                                        .color(muted),
                                                );
                                                ui.label(
                                                    egui::RichText::new(extra.col_offset)
                                                        .small()
                                                        .color(muted),
                                                );
                                                ui.label(
                                                    egui::RichText::new(extra.col_size)
                                                        .small()
                                                        .color(muted),
                                                );
                                                ui.label(
                                                    egui::RichText::new(extra.col_purpose)
                                                        .small()
                                                        .color(muted),
                                                );
                                                ui.end_row();

                                                for (name, kind, offset, size, purpose) in
                                                    REFERENCE_PARTITION_MAP
                                                {
                                                    ui.label(bold_text(name, 12.5));
                                                    ui.label(
                                                        egui::RichText::new(kind)
                                                            .small()
                                                            .color(muted),
                                                    );
                                                    ui.label(
                                                        egui::RichText::new(offset)
                                                            .monospace()
                                                            .small(),
                                                    );
                                                    ui.label(
                                                        egui::RichText::new(size)
                                                            .monospace()
                                                            .small(),
                                                    );
                                                    ui.label(egui::RichText::new(purpose).small());
                                                    ui.end_row();
                                                }
                                            });
                                    });

                                    ui.add_space(16.0);

                                    // Card 2: Upstream Flashing Specification Sources
                                    eink_card_frame_padded(ui, 20).show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(bold_text(
                                            "Upstream Flashing Specification Sources",
                                            16.0,
                                        ));
                                        ui.add_space(10.0);
                                        let muted = if self.theme == ThemeMode::ObsidianDark {
                                            egui::Color32::from_gray(170)
                                        } else {
                                            egui::Color32::from_gray(95)
                                        };
                                        for (idx, (title, url, role)) in
                                            SPEC_REFERENCES.iter().enumerate()
                                        {
                                            if idx > 0 {
                                                ui.separator();
                                            }
                                            ui.horizontal(|ui| {
                                                ui.vertical(|ui| {
                                                    ui.label(bold_text(title, 12.5));
                                                    ui.label(
                                                        egui::RichText::new(*role)
                                                            .small()
                                                            .color(muted),
                                                    );
                                                });
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        ui.hyperlink_to(spec_url_host(url), *url);
                                                    },
                                                );
                                            });
                                        }
                                    });

                                    ui.add_space(16.0);

                                    // Card 3: Detected Serial Ports (native hardware utility)
                                    eink_card_frame_padded(ui, 20).show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.label(bold_text("Detected Serial Ports", 16.0));
                                                ui.small(
                                                    "USB-UART ports ranked with likely ESP32 devices first.",
                                                );
                                            });
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::TOP),
                                                |ui| {
                                                    if ui
                                                        .add(secondary_icon_button(
                                                            self.icons
                                                                .as_ref()
                                                                .map(|i| &i.refresh),
                                                            t.action_refresh_ports,
                                                            ui,
                                                            true,
                                                        ))
                                                        .clicked()
                                                    {
                                                        do_refresh_ports = true;
                                                    }
                                                },
                                            );
                                        });
                                        ui.add_space(10.0);
                                        if self.ports.is_empty() {
                                            ui.small(
                                                "No serial ports detected. Connect your reader with a data-capable USB-C cable and click Refresh.",
                                            );
                                        } else {
                                            for port in &self.ports {
                                                eink_subtle_box_frame(ui).show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.horizontal(|ui| {
                                                        ui.monospace(&port.name);
                                                        ui.small(&port.product);
                                                        if port.likely_esp {
                                                            ui.with_layout(
                                                                egui::Layout::right_to_left(
                                                                    egui::Align::Center,
                                                                ),
                                                                |ui| {
                                                                    ui.label(bold_text(
                                                                        "[ESP]", 11.5,
                                                                    ));
                                                                },
                                                            );
                                                        }
                                                    });
                                                });
                                                ui.add_space(6.0);
                                            }
                                        }
                                    });
                                },
                            );
                        });

                        if do_refresh_ports {
                            self.refresh_ports();
                        }
                    }
                });
            });
        });
        self.render_settings_window(ctx, t, extra);
        self.render_about_window(ctx, t);
    }
}

#[derive(Default)]
struct FlashUiActions {
    open_backup_tab: bool,
    refresh_ports: bool,
    choose_bin: bool,
    choose_backup: bool,
    save_prefs: bool,
}

#[derive(Default)]
struct BackupUiActions {
    refresh_ports: bool,
    identify: bool,
    start_backup: bool,
}

impl NuflashApp {
    fn render_flash_left_card(
        &mut self,
        ui: &mut egui::Ui,
        t: &UiStrings,
        current_reader: &'static ReaderProfile,
        busy: bool,
        align: egui::Align,
        actions: &mut FlashUiActions,
    ) {
        let readers = reader_profiles();
        let enabled = self.can_initiate_flash();
        let cancel_handle = self.active_cancel.clone();

        eink_card_frame_padded(ui, 20).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(bold_text("Flash E-Ink Firmware", 22.0));
            ui.add_space(2.0);
            ui.small(
                "Select your ESP32 reader, verify memory offsets, and write a firmware image safely.",
            );
            ui.add_space(14.0);

            ui.add_enabled_ui(!busy, |ui| {
                // Target Reader (full-width)
                ui.small(t.label_device);
                ui.add_space(3.0);
                let prev_device = self.selected_device_idx;
                let reader_display = format!(
                    "{} ({} · {} MB)",
                    current_reader.name,
                    current_reader.chip.as_str(),
                    current_reader.flash_size_mb
                );
                egui::ComboBox::from_id_salt("flash_target_reader")
                    .width(ui.available_width())
                    .selected_text(reader_display)
                    .show_ui(ui, |ui| {
                        for (idx, r) in readers.iter().enumerate() {
                            ui.selectable_value(
                                &mut self.selected_device_idx,
                                idx,
                                format!("{} ({} · {} MB)", r.name, r.chip.as_str(), r.flash_size_mb),
                            );
                        }
                    })
                    .response
                    .on_hover_text(t.tip_device);
                if self.selected_device_idx != prev_device {
                    self.accepted_risk = false;
                    self.status_line =
                        "Target reader changed; please re-acknowledge bricking risk.".to_string();
                }

                ui.add_space(12.0);

                // Serial Port + Baud Rate (2-column row)
                let row_gap = 12.0_f32;
                let half_w = ((ui.available_width() - row_gap) * 0.5).max(120.0);
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(half_w, 0.0),
                        egui::Layout::top_down(align),
                        |ui| {
                            ui.set_width(half_w);
                            ui.small(t.label_serial_port);
                            ui.add_space(3.0);
                            ui.horizontal(|ui| {
                                let combo_w = (half_w - 34.0).max(80.0);
                                let port_label = self
                                    .ports
                                    .get(self.selected_port_idx)
                                    .map(|p| format!("{} ({})", p.name, p.product))
                                    .unwrap_or_else(|| "— No port —".to_string());
                                egui::ComboBox::from_id_salt("flash_serial_port")
                                    .width(combo_w)
                                    .selected_text(port_label)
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
                                    .add(square_icon_button(
                                        self.icons.as_ref().map(|i| &i.refresh),
                                        ui,
                                        "R",
                                    ))
                                    .on_hover_text(t.action_refresh_ports)
                                    .clicked()
                                {
                                    actions.refresh_ports = true;
                                }
                            });
                        },
                    );
                    ui.add_space(row_gap);
                    ui.allocate_ui_with_layout(
                        egui::vec2(half_w, 0.0),
                        egui::Layout::top_down(align),
                        |ui| {
                            ui.set_width(half_w);
                            ui.small(t.label_baud_rate);
                            ui.add_space(3.0);
                            let prev_baud = self.baud_rate;
                            egui::ComboBox::from_id_salt("flash_baud_rate")
                                .width(half_w)
                                .selected_text(baud_option_label(self.baud_rate))
                                .show_ui(ui, |ui| {
                                    for rate in
                                        [BaudRate::B921600, BaudRate::B460800, BaudRate::B115200]
                                    {
                                        ui.selectable_value(
                                            &mut self.baud_rate,
                                            rate,
                                            baud_option_label(rate),
                                        );
                                    }
                                });
                            if self.baud_rate != prev_baud {
                                actions.save_prefs = true;
                            }
                        },
                    );
                });

                ui.add_space(14.0);

                // Local merged .bin picker box
                eink_subtle_box_frame(ui).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let info_w = (ui.available_width() - 150.0).max(120.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(info_w, 0.0),
                            egui::Layout::top_down(align),
                            |ui| {
                                ui.set_width(info_w);
                                ui.label(bold_text("Local merged .bin firmware file", 12.5));
                                if let Some(path) = &self.selected_bin_path {
                                    ui.small(path.display().to_string());
                                } else {
                                    ui.small("Single full images write at 0x000000.");
                                }
                            },
                        );
                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                if ui
                                    .add(secondary_icon_button(
                                        self.icons.as_ref().map(|i| &i.folder),
                                        t.action_choose_file,
                                        ui,
                                        true,
                                    ))
                                    .clicked()
                                {
                                    actions.choose_bin = true;
                                }
                            },
                        );
                    });
                });

                ui.add_space(10.0);

                // Verified Backup Proof box (native hardware guardrail)
                eink_subtle_box_frame(ui).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let info_w = (ui.available_width() - 180.0).max(120.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(info_w, 0.0),
                            egui::Layout::top_down(align),
                            |ui| {
                                ui.set_width(info_w);
                                if let Some(proof) = &self.backup_proof {
                                    ui.label(bold_text("Verified full backup attached", 12.5));
                                    ui.small(format!(
                                        "{} (SHA-256 {}…)",
                                        proof
                                            .path
                                            .file_name()
                                            .and_then(|n| n.to_str())
                                            .unwrap_or("backup.bin"),
                                        &proof.manifest.sha256
                                            [..12.min(proof.manifest.sha256.len())]
                                    ));
                                } else {
                                    ui.small(t.flash_backup_required);
                                }
                            },
                        );
                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                if ui
                                    .add(secondary_icon_button(
                                        self.icons.as_ref().map(|i| &i.shield),
                                        t.action_select_backup,
                                        ui,
                                        true,
                                    ))
                                    .clicked()
                                {
                                    actions.choose_backup = true;
                                }
                            },
                        );
                    });
                });

                ui.add_space(12.0);

                // Horizontal option checkboxes (matching preview order)
                self.erase_before_write = false;
                self.repair_partitions = false;
                self.verify_after_write = true;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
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
                    ui.add_enabled(
                        false,
                        egui::Checkbox::new(&mut self.erase_before_write, t.label_erase_all),
                    );
                    if ui
                        .checkbox(&mut self.verify_only, t.label_verify_only)
                        .changed()
                        && self.verify_only
                    {
                        self.erase_before_write = false;
                        self.repair_partitions = false;
                    }
                });

                ui.add_space(12.0);

                // Boxed Risk Acknowledgement
                eink_card_frame_padded(ui, 10).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.checkbox(&mut self.accepted_risk, t.risk_acknowledge)
                        .on_hover_text(t.tip_risk);
                });
            });

            ui.add_space(14.0);

            // Flash Firmware primary button + inline note
            ui.horizontal_wrapped(|ui| {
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
                if let Some(cancel) = &cancel_handle {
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
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(t.flash_unverified_note)
                        .small()
                        .color(error_color(self.theme)),
                );
            });
        });
    }

    fn render_flash_right_column(
        &self,
        ui: &mut egui::Ui,
        t: &UiStrings,
        extra: &nuflash_i18n::ExtraUiStrings,
        current_reader: &'static ReaderProfile,
        busy: bool,
    ) {
        let (vendor, boot_hint) = reader_meta(current_reader.id);
        let preview_file = self
            .selected_bin_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| {
                format!(
                    "merged-firmware-{}.bin",
                    chip_artifact_tag(current_reader.chip)
                )
            });
        let selected_port_name = self
            .ports
            .get(self.selected_port_idx)
            .map(|p| p.name.as_str())
            .unwrap_or("/dev/ttyACM0");

        // Top Right Card: Device & Memory Map
        eink_card_frame_padded(ui, 16).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.small(format!(
                        "{vendor} · {} · {} MB",
                        current_reader.chip.as_str(),
                        current_reader.flash_size_mb
                    ));
                    ui.label(bold_text(current_reader.name, 18.0));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                    draw_icon(ui, self.icons.as_ref().map(|i| &i.settings), 18.0);
                });
            });
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);
            ui.label(egui::RichText::new(format!("Boot mode: {boot_hint}")).small());
            ui.add_space(3.0);
            let source_spec = if self.selected_bin_path.is_some() {
                "Local binary (0x000000 merged)"
            } else {
                "Merged 0x000000 image"
            };
            ui.label(egui::RichText::new(format!("Source spec: {source_spec}")).small());
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);
            ui.small(extra.segment_offset_preview);
            ui.add_space(4.0);
            egui::Grid::new("flash_segment_map")
                .striped(true)
                .min_col_width(72.0)
                .show(ui, |ui| {
                    ui.small(extra.col_segment);
                    ui.small(extra.col_offset);
                    ui.small(extra.col_file);
                    ui.end_row();
                    ui.monospace("merged");
                    ui.monospace(format!("{:#08X}", 0u32));
                    ui.monospace(&preview_file);
                    ui.end_row();
                });
        });

        ui.add_space(16.0);

        // Bottom Right Card: Inverted Black/White Flash Output Console
        let console_fg = egui::Color32::WHITE;
        let console_muted = egui::Color32::from_gray(196);
        let pct = if self.progress_owner == Some(ProgressOwner::Flash) {
            self.progress_percent
        } else {
            0
        };
        let console_cmd = flash_preview_command(
            selected_port_name,
            self.baud_rate,
            &preview_file,
            self.verify_only,
        );
        let footer_state = if busy {
            format!("{} ({pct}%)", format_stage(self.progress_stage))
        } else if self.backup_proof.is_none() {
            t.flash_backup_required.to_string()
        } else if let Some(hint) = self.flash_prerequisite_hint() {
            hint.to_string()
        } else {
            "Ready to confirm flash".to_string()
        };

        flash_console_frame(self.theme).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(">_  Flash Output")
                        .color(console_fg)
                        .size(12.5),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(format!("{pct}%"))
                            .color(console_fg)
                            .monospace()
                            .size(12.0),
                    );
                });
            });
            ui.add_space(6.0);
            let bar_rect = ui
                .allocate_space(egui::vec2(ui.available_width(), 4.0))
                .1;
            ui.painter().rect_filled(
                bar_rect,
                egui::CornerRadius::ZERO,
                egui::Color32::from_gray(55),
            );
            if pct > 0 {
                let fill_w = bar_rect.width() * (f32::from(pct) / 100.0);
                let fill_rect =
                    egui::Rect::from_min_size(bar_rect.min, egui::vec2(fill_w, bar_rect.height()));
                ui.painter()
                    .rect_filled(fill_rect, egui::CornerRadius::ZERO, console_fg);
            }
            ui.add_space(8.0);
            flash_console_well_frame(self.theme).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new(console_cmd)
                        .monospace()
                        .color(console_fg)
                        .size(11.5),
                );
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(&self.status_line)
                        .monospace()
                        .color(console_muted)
                        .size(11.5),
                );
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if let Some(img) =
                    icon_widget(self.icons.as_ref().map(|i| &i.about), 14.0, console_muted)
                {
                    ui.add(img.alt_text(""));
                }
                ui.label(
                    egui::RichText::new(footer_state)
                        .color(console_muted)
                        .size(12.0),
                );
            });
        });
    }

    /// Sibling-style Settings window (Nufolio parity: Language, Appearance & Theme,
    /// Flashing & Behavior, and Apply / Save as default / Reset defaults / Close).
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
        let mut draft = self.settings_draft;
        let mut action: Option<SettingsAction> = None;
        let icons = self.icons.as_ref();

        egui::Window::new(t.nav_settings)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_min_width(560.0);
                ui.set_max_width(640.0);

                // Section 1: Language
                ui.horizontal(|ui| {
                    draw_icon(ui, icons.map(|i| &i.settings), 16.0);
                    ui.label(egui::RichText::new(t.label_language).size(17.0));
                });
                ui.add_space(2.0);
                ui.small("Choose the interface language (Reset restores English).");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("App language:");
                    egui::ComboBox::from_id_salt("settings_language")
                        .width(200.0)
                        .selected_text(language_native_name(draft.language_code))
                        .show_ui(ui, |ui| {
                            for code in SUPPORTED_LANGUAGES {
                                ui.selectable_value(
                                    &mut draft.language_code,
                                    code,
                                    language_native_name(code),
                                );
                            }
                        });
                });
                if requires_extended_font_fallback(draft.language_code)
                    && !self.fallback_font_loaded
                {
                    ui.add_space(4.0);
                    ui.small(extra.note_extended_fonts);
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);

                // Section 2: Appearance & Theme
                ui.horizontal(|ui| {
                    draw_icon(ui, icons.map(|i| &i.sun), 16.0);
                    ui.label(egui::RichText::new("Appearance & Theme").size(17.0));
                });
                ui.add_space(2.0);
                ui.small("Choose your high-contrast E-Ink display mode.");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let light_active = draft.theme == ThemeMode::PaperLight;
                    let dark_active = draft.theme == ThemeMode::ObsidianDark;
                    let light_btn = if light_active {
                        primary_icon_button(
                            icons.map(|i| &i.sun),
                            t.theme_light,
                            ui,
                            true,
                        )
                    } else {
                        secondary_icon_button(
                            icons.map(|i| &i.sun),
                            t.theme_light,
                            ui,
                            true,
                        )
                    };
                    let dark_btn = if dark_active {
                        primary_icon_button(
                            icons.map(|i| &i.moon),
                            t.theme_dark,
                            ui,
                            true,
                        )
                    } else {
                        secondary_icon_button(
                            icons.map(|i| &i.moon),
                            t.theme_dark,
                            ui,
                            true,
                        )
                    };
                    if ui.add(light_btn).clicked() {
                        draft.theme = ThemeMode::PaperLight;
                    }
                    if ui.add(dark_btn).clicked() {
                        draft.theme = ThemeMode::ObsidianDark;
                    }
                });

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);

                // Section 3: Flashing & Behavior
                ui.horizontal(|ui| {
                    draw_icon(ui, icons.map(|i| &i.wrench), 16.0);
                    ui.label(egui::RichText::new("Flashing & Behavior").size(17.0));
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(format!("{}:", t.label_baud_rate));
                    egui::ComboBox::from_id_salt("settings_baud")
                        .width(120.0)
                        .selected_text(draft.baud_rate.as_u32().to_string())
                        .show_ui(ui, |ui| {
                            for rate in [BaudRate::B921600, BaudRate::B460800, BaudRate::B115200] {
                                ui.selectable_value(
                                    &mut draft.baud_rate,
                                    rate,
                                    rate.as_u32().to_string(),
                                );
                            }
                        });
                });
                ui.add_space(4.0);
                if cfg!(feature = "espflash-backend") {
                    let mut forced_verify = true;
                    ui.add_enabled(
                        false,
                        egui::Checkbox::new(
                            &mut forced_verify,
                            format!("{} (mandatory on hardware)", t.label_verify_after_write),
                        ),
                    );
                } else {
                    ui.checkbox(&mut draft.verify_after_write, t.label_verify_after_write);
                }

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(secondary_icon_button(None, "Apply", ui, true))
                        .clicked()
                    {
                        action = Some(SettingsAction::Apply);
                    }
                    if ui
                        .add(primary_icon_button(None, "Save as default", ui, true))
                        .clicked()
                    {
                        action = Some(SettingsAction::SaveDefault);
                    }
                    if ui
                        .add(secondary_icon_button(None, "Reset defaults", ui, true))
                        .clicked()
                    {
                        action = Some(SettingsAction::Reset);
                    }
                    if ui
                        .add(secondary_icon_button(None, "Close", ui, true))
                        .clicked()
                    {
                        action = Some(SettingsAction::Close);
                    }
                });
            });

        self.settings_draft = draft;
        let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        match action {
            Some(SettingsAction::Apply) => {
                self.apply_settings_draft(draft, false);
                self.status_line = "Settings applied for this session.".into();
            }
            Some(SettingsAction::SaveDefault) => {
                self.status_line = "Settings saved as default.".into();
                self.apply_settings_draft(draft, true);
            }
            Some(SettingsAction::Reset) => {
                self.settings_draft = SettingsDraft::default();
            }
            Some(SettingsAction::Close) => {
                open = false;
            }
            None => {}
        }
        self.show_settings = open && !esc;
    }

    /// Sibling-style About window (Nufolio parity: centered, non-resizable, Esc/X/Close).
    fn render_about_window(&mut self, ctx: &egui::Context, t: &UiStrings) {
        if !self.show_about {
            return;
        }
        let mut open = self.show_about;
        let heart_color = match self.theme {
            ThemeMode::PaperLight => egui::Color32::from_rgb(220, 38, 38),
            ThemeMode::ObsidianDark => egui::Color32::from_rgb(248, 113, 113),
        };
        egui::Window::new("About Nuflash - E-Ink Reader Firmware Flasher")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_min_width(480.0);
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
                ui.label(
                    "Cross-platform ESP32 e-ink reader firmware flasher with read-only backups, image validation, and guarded flashing.",
                );
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.horizontal(|ui| {
                    ui.label("Website:");
                    ui.hyperlink_to("RustedNewfie.github.io", "https://rustednewfie.github.io/");
                });
                ui.horizontal(|ui| {
                    ui.label("E-mail:");
                    ui.hyperlink_to("RustedNewfie@iCloud.com", "mailto:RustedNewfie@iCloud.com");
                });
                ui.horizontal(|ui| {
                    ui.label("Icons:");
                    ui.hyperlink_to("Lucide Icons (ISC)", "https://lucide.dev");
                });
                ui.horizontal(|ui| {
                    ui.label("Spec reference:");
                    ui.hyperlink_to(
                        "crosspoint-reader/crosspoint-tools",
                        "https://github.com/crosspoint-reader/crosspoint-tools",
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Companion apps:");
                    ui.hyperlink_to("Nuflow", "https://github.com/RustedNewfie/Nuflow");
                    ui.label("·");
                    ui.hyperlink_to("Nufolio", "https://github.com/RustedNewfie/Nufolio");
                    ui.label("·");
                    ui.hyperlink_to("Nuframe", "https://github.com/RustedNewfie/Nuframe");
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    draw_icon(ui, self.icons.as_ref().map(|i| &i.alert), 14.0);
                    ui.label(
                        egui::RichText::new(t.about_disclaimer)
                            .small()
                            .color(warning_color(self.theme)),
                    );
                });
                ui.add_space(4.0);
                eink_card_frame(ui).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(
                        "Financial support is never expected. A star on GitHub helps more people discover Nuflash and makes a real difference to its development.",
                    );
                    ui.add_space(6.0);
                    if ui
                        .add(primary_icon_button(
                            None,
                            "★ Star Nuflash on GitHub",
                            ui,
                            true,
                        ))
                        .clicked()
                    {
                        ctx.open_url(egui::OpenUrl::new_tab(
                            "https://github.com/RustedNewfie/Nuflash",
                        ));
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label("Made with");
                    ui.label(egui::RichText::new("❤").color(heart_color));
                    ui.label("by RustedNewfie");
                });
                ui.add_space(4.0);
                if ui
                    .add(secondary_icon_button(None, "Close", ui, true))
                    .clicked()
                {
                    open = false;
                }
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

fn square_icon_button(
    tex: Option<&egui::TextureHandle>,
    ui: &egui::Ui,
    fallback: &str,
) -> egui::Button<'static> {
    let is_dark = ui.visuals().dark_mode;
    let bg = if is_dark {
        egui::Color32::BLACK
    } else {
        egui::Color32::WHITE
    };
    let fg = if is_dark {
        egui::Color32::WHITE
    } else {
        egui::Color32::BLACK
    };
    let img = icon_widget(tex, 14.0, fg);
    let label = if img.is_some() {
        None
    } else {
        Some(egui::WidgetText::from(
            egui::RichText::new(fallback).color(fg).size(12.0),
        ))
    };
    egui::Button::opt_image_and_text(img, label)
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, fg))
        .corner_radius(egui::CornerRadius::ZERO)
        .min_size(egui::vec2(26.0, 26.0))
}

fn eink_card_frame(ui: &egui::Ui) -> egui::Frame {
    eink_card_frame_padded(ui, 12)
}

fn eink_card_frame_padded(ui: &egui::Ui, pad: i8) -> egui::Frame {
    let ink = ui.visuals().widgets.noninteractive.fg_stroke.color;
    let bg = ui.visuals().panel_fill;
    egui::Frame::NONE
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, ink))
        .inner_margin(egui::Margin::same(pad))
}

fn eink_subtle_box_frame(ui: &egui::Ui) -> egui::Frame {
    let dark = ui.visuals().dark_mode;
    let border = if dark {
        egui::Color32::from_gray(140)
    } else {
        egui::Color32::from_gray(110)
    };
    let bg = if dark {
        egui::Color32::from_gray(16)
    } else {
        egui::Color32::from_gray(250)
    };
    egui::Frame::NONE
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .inner_margin(egui::Margin::same(12))
}

fn flash_console_frame(theme: ThemeMode) -> egui::Frame {
    let (bg, border) = match theme {
        ThemeMode::PaperLight => (egui::Color32::BLACK, egui::Color32::BLACK),
        ThemeMode::ObsidianDark => (egui::Color32::from_gray(12), egui::Color32::WHITE),
    };
    egui::Frame::NONE
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .inner_margin(egui::Margin::same(16))
}

fn flash_console_well_frame(theme: ThemeMode) -> egui::Frame {
    let bg = match theme {
        ThemeMode::PaperLight => egui::Color32::from_gray(16),
        ThemeMode::ObsidianDark => egui::Color32::BLACK,
    };
    egui::Frame::NONE
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_gray(72)))
        .inner_margin(egui::Margin::same(12))
}

fn reader_meta(id: &str) -> (&'static str, &'static str) {
    match id {
        "xteink-x4" => (
            "Xteink",
            "Hold Reset briefly, then hold Home/Power while connecting data USB-C cable.",
        ),
        "xteink-x3" => (
            "Xteink",
            "Hold Reset + Boot/Menu button while plugging in USB-C data cable.",
        ),
        "xteink-x4-pro" => (
            "Xteink",
            "Hold Power + side Up/Boot key while connecting USB-C to enter ROM download mode.",
        ),
        "xteink-x4-classic" => (
            "Xteink",
            "Hold BOOT button and press Reset briefly while USB-C is attached.",
        ),
        "reterminal-sticky" => (
            "Seeed Studio",
            "Hold the recessed BOOT button while tapping Reset via paperclip.",
        ),
        "m5-paper-mono" => (
            "M5Stack",
            "Hold side button during power-on via USB-C for download mode.",
        ),
        "boox-picco" => (
            "Onyx / Community",
            "Hold page-down/boot key during USB-C attach until ROM enumerates.",
        ),
        "eego-a4" => ("EEGO", "Enter download mode with BOOT held + Reset tap."),
        "metalio-eink4" => ("Metalio", "Hold rear boot key while tapping Reset."),
        "metalio-eink4-plus" => (
            "Metalio",
            "Hold BOOT key during USB-C connection until serial enumerates.",
        ),
        "murphy-m4" => (
            "Murphy",
            "Hold BOOT + tap Reset while connected via USB-C data cable.",
        ),
        "generic-esp32c3-4mb" => (
            "Generic Dev Board",
            "Hold BOOT and tap Reset while connected via USB-C data cable.",
        ),
        _ => (
            "ESP32",
            "Hold BOOT while connecting a data-capable USB-C cable.",
        ),
    }
}

fn baud_option_label(rate: BaudRate) -> &'static str {
    match rate {
        BaudRate::B921600 => "921600 baud (Fast USB-C)",
        BaudRate::B460800 => "460800 baud (Balanced)",
        BaudRate::B115200 => "115200 baud (Recovery)",
    }
}

fn flash_preview_command(
    port: &str,
    baud: BaudRate,
    file_name: &str,
    verify_only: bool,
) -> String {
    if verify_only {
        format!(
            "$ espflash verify --port {port} --baud {} 0x000000 {file_name}",
            baud.as_u32()
        )
    } else {
        format!(
            "$ espflash write-bin --port {port} --baud {} 0x000000 {file_name} # verify=sha256",
            baud.as_u32()
        )
    }
}

fn backup_filename_slug(reader_id: &str, scope: BackupScope) -> String {
    let suffix = match scope {
        BackupScope::Full => "full",
        BackupScope::Partitions => "partitions",
        BackupScope::App0 => "app0",
    };
    format!("{reader_id}-{suffix}-backup.bin")
}

fn backup_preview_command(
    port: &str,
    baud: BaudRate,
    start: u32,
    len: u32,
    out_file: &str,
) -> String {
    format!(
        "$ espflash read-flash --port {port} --baud {} {start:#08x} {len:#08x} {out_file}",
        baud.as_u32()
    )
}

fn spec_url_host(url: &str) -> &str {
    let without_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    without_scheme
        .split('/')
        .next()
        .unwrap_or(without_scheme)
}

fn validate_reference_partition_layout() -> Result<String, String> {
    const FLASH_SIZE_16MB: u32 = 0x100_0000;
    const SECTOR_SIZE: u32 = 0x1000;
    let mut prev_end = 0_u32;
    let mut parsed_count = 0_usize;

    for (name, _kind, offset_str, size_str, _purpose) in REFERENCE_PARTITION_MAP {
        let offset = u32::from_str_radix(
            offset_str
                .strip_prefix("0x")
                .or_else(|| offset_str.strip_prefix("0X"))
                .unwrap_or(offset_str),
            16,
        )
        .map_err(|_| format!("Invalid offset for {name}: {offset_str}"))?;
        let hex_size = size_str.split_whitespace().next().unwrap_or(size_str);
        let size = u32::from_str_radix(
            hex_size
                .strip_prefix("0x")
                .or_else(|| hex_size.strip_prefix("0X"))
                .unwrap_or(hex_size),
            16,
        )
        .map_err(|_| format!("Invalid size for {name}: {size_str}"))?;

        if offset % SECTOR_SIZE != 0 || size == 0 || size % SECTOR_SIZE != 0 {
            return Err(format!(
                "Partition {name} ({offset:#08x}, {size:#08x}) is not 4 KB sector aligned."
            ));
        }
        let end = offset
            .checked_add(size)
            .ok_or_else(|| format!("Partition {name} overflows u32 bounds."))?;
        if offset < prev_end {
            return Err(format!(
                "Partition {name} overlaps previous region (offset {offset:#08x} < {prev_end:#08x})."
            ));
        }
        if end > FLASH_SIZE_16MB {
            return Err(format!(
                "Partition {name} exceeds 16 MB flash bounds (end {end:#08x})."
            ));
        }
        prev_end = end;
        parsed_count += 1;
    }

    Ok(format!(
        "Reference layout check passed ({parsed_count} entries, 4 KB aligned, non-overlapping within 16 MB). Hardware partition repair writes remain disabled in this beta."
    ))
}

fn ok_color(theme: ThemeMode) -> egui::Color32 {
    match theme {
        ThemeMode::PaperLight => egui::Color32::from_rgb(22, 101, 52),
        ThemeMode::ObsidianDark => egui::Color32::from_rgb(134, 239, 172),
    }
}

fn eink_status_ok_frame(theme: ThemeMode) -> egui::Frame {
    let (bg, border) = match theme {
        ThemeMode::PaperLight => (
            egui::Color32::from_rgb(240, 253, 244),
            egui::Color32::from_rgb(22, 101, 52),
        ),
        ThemeMode::ObsidianDark => (
            egui::Color32::from_rgb(10, 32, 18),
            egui::Color32::from_rgb(74, 222, 128),
        ),
    };
    egui::Frame::NONE
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .corner_radius(egui::CornerRadius::ZERO)
        .inner_margin(egui::Margin::symmetric(14, 10))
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
    visuals.hyperlink_color = if dark {
        egui::Color32::from_rgb(96, 175, 255)
    } else {
        egui::Color32::from_rgb(0, 122, 204)
    };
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
    fn flash_button_requires_risk_backup_file_and_port() {
        let mut app = NuflashApp::default();
        assert!(!app.can_initiate_flash());

        app.accepted_risk = true;
        // Missing selected .bin file and serial port must still keep Flash disabled.
        assert!(!app.can_initiate_flash());

        app.selected_bin_path = Some(PathBuf::from("firmware.bin"));
        // No backup proof yet: still disabled.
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
        assert!(app.can_initiate_flash());

        let s31_idx = reader_profiles()
            .iter()
            .position(|r| r.id == "metalio-eink4-plus")
            .unwrap();
        app.selected_device_idx = s31_idx;
        // ESP32-S31 is no longer gated; backup guardrail protects it.
        assert!(app.can_initiate_flash());
    }

    #[test]
    fn out_of_bounds_indices_do_not_panic() {
        let mut app = NuflashApp::default();
        app.selected_device_idx = 999;
        app.accepted_risk = true;
        assert!(app.current_reader().is_none());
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
        assert!(app.validate_selected_file_plan(reader).is_err());
        let plan = NuflashApp::build_merged_flash_plan(
            reader,
            BaudRate::B921600,
            4096,
            FlashPlanOptions {
                user_accepted_risk: true,
                ..FlashPlanOptions::default()
            },
        )
        .unwrap();
        assert_eq!(plan.segments.len(), 1);
        assert_eq!(plan.segments[0].offset, 0x0000);
        assert_eq!(validate_flash_plan(&plan), Ok(()));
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

    #[test]
    fn settings_draft_apply_and_reset_defaults() {
        let mut app = NuflashApp::default();
        let custom = SettingsDraft {
            theme: ThemeMode::ObsidianDark,
            language_code: "de",
            baud_rate: BaudRate::B115200,
            verify_after_write: false,
        };
        app.apply_settings_draft(custom, false);
        assert_eq!(app.theme, ThemeMode::ObsidianDark);
        assert_eq!(app.language_code, "de");
        assert_eq!(app.baud_rate, BaudRate::B115200);
        assert_eq!(app.verify_after_write, cfg!(feature = "espflash-backend"));

        let defaults = SettingsDraft::default();
        assert_eq!(defaults.theme, ThemeMode::PaperLight);
        assert_eq!(defaults.language_code, "en");
        assert_eq!(defaults.baud_rate, BaudRate::B921600);
        assert!(defaults.verify_after_write);
    }

    #[test]
    fn flash_preview_command_and_reader_meta_cover_catalog() {
        for reader in reader_profiles() {
            let (vendor, boot) = reader_meta(reader.id);
            assert!(!vendor.is_empty());
            assert!(!boot.is_empty());
        }
        let write_cmd = flash_preview_command("/dev/ttyACM0", BaudRate::B921600, "fw.bin", false);
        assert!(write_cmd.contains("write-bin"));
        assert!(write_cmd.contains("0x000000 fw.bin"));
        assert!(write_cmd.contains("# verify=sha256"));
        let verify_cmd = flash_preview_command("/dev/ttyACM0", BaudRate::B115200, "fw.bin", true);
        assert!(verify_cmd.contains("verify --port /dev/ttyACM0"));
        assert!(verify_cmd.contains("115200"));
    }

    #[test]
    fn backup_preview_command_and_slug_format() {
        assert_eq!(
            backup_filename_slug("xteink-x4", BackupScope::Full),
            "xteink-x4-full-backup.bin"
        );
        assert_eq!(
            backup_filename_slug("xteink-x4", BackupScope::Partitions),
            "xteink-x4-partitions-backup.bin"
        );
        assert_eq!(
            backup_filename_slug("xteink-x4", BackupScope::App0),
            "xteink-x4-app0-backup.bin"
        );
        let cmd = backup_preview_command(
            "/dev/ttyACM0",
            BaudRate::B921600,
            0,
            0x0100_0000,
            "xteink-x4-full-backup.bin",
        );
        assert!(cmd.contains("read-flash --port /dev/ttyACM0 --baud 921600"));
        assert!(cmd.contains("0x000000 0x1000000 xteink-x4-full-backup.bin"));
    }

    #[test]
    fn reference_partition_map_and_spec_refs_are_valid() {
        let msg = validate_reference_partition_layout()
            .expect("16 MB reference partition map should be valid");
        assert!(msg.contains("7 entries"));
        assert!(msg.contains("16 MB"));
        assert_eq!(SPEC_REFERENCES.len(), 7);
        assert_eq!(spec_url_host(SPEC_REFERENCES[0].1), "github.com");
        assert_eq!(spec_url_host(SPEC_REFERENCES[3].1), "freeink.org");
        assert_eq!(spec_url_host(SPEC_REFERENCES[4].1), "crosspointreader.com");
        assert_eq!(spec_url_host(SPEC_REFERENCES[6].1), "inky.crossink.dev");
    }
}
