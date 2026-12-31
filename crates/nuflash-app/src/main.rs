//! Nuflash native desktop entrypoint (Rust / eframe).
//! Run `cargo run -p nuflash-app` to launch the native flasher.

use eframe::egui;
use nuflash_catalog::{chip_artifact_tag, reader_profiles, FlashPlanOptions, ReaderProfile};
use nuflash_core::image::verify_merged_flash_image_info;
use nuflash_core::sha256_hex;
#[cfg(test)]
use nuflash_core::ChipFamily;
use nuflash_core::{validate_flash_plan, BaudRate, FlashPlan, FlashSegment, APP_VERSION};
#[cfg(feature = "espflash-backend")]
use nuflash_esp::{
    backup_device_readonly, execute_flash_guarded_for_device, execute_restore_guarded,
    identify_device_with_cancel, EspflashTransport, SegmentPayload,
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

mod flags;
mod helpers;
mod journal;
mod theme;

use helpers::*;
use theme::*;

/// A validated firmware image bound to its content hash (NL2-08):
/// confirmation and flashing use this SHA-256, so swapping the file
/// after confirmation is refused by the executor.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ImageSelection {
    path: PathBuf,
    reader_id: &'static str,
    size_bytes: u64,
    sha256: String,
    coverage_percent: u32,
    untouched_tail_bytes: u64,
    sidecar_verified: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfirmMode {
    Flash,
    Restore,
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
    image_selection: Option<ImageSelection>,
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
    active_validation_rx: Option<Receiver<Result<ImageSelection, String>>>,
    backup_result_rx: Option<Receiver<IdentityResult>>,
    identity_rx: Option<Receiver<IdentityResult>>,
    identity_text: Option<String>,
    backup_proof: Option<BackupProof>,
    confirm_flash_open: bool,
    confirm_mode: ConfirmMode,
    confirm_restore_open: bool,
    show_settings: bool,
    settings_draft: SettingsDraft,
    show_about: bool,
    active_cancel: Option<Arc<AtomicBool>>,
    worker_handles: Vec<thread::JoinHandle<()>>,
    progress_owner: Option<ProgressOwner>,
    progress_percent: u8,
    progress_stage: FlashStage,
    icons: Option<AppIcons>,
    app_icon_texture: Option<egui::TextureHandle>,
    repair_check_message: Option<Result<String, String>>,
    journal_path: Option<PathBuf>,
    journal_session: Option<&'static str>,
    interrupted_notice: bool,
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
            image_selection: None,
            selected_backup_path: None,
            backup_scope: BackupScope::Full,
            baud_rate: BaudRate::B460800,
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
            backup_result_rx: None,
            identity_rx: None,
            identity_text: None,
            backup_proof: None,
            confirm_flash_open: false,
            confirm_mode: ConfirmMode::Flash,
            confirm_restore_open: false,
            show_settings: false,
            settings_draft: SettingsDraft::default(),
            show_about: false,
            active_cancel: None,
            worker_handles: Vec::new(),
            progress_owner: None,
            progress_percent: 0,
            progress_stage: FlashStage::Idle,
            icons: None,
            app_icon_texture: None,
            repair_check_message: None,
            journal_path: Self::prefs_path().map(|p| journal::journal_path_next_to(&p)),
            journal_session: None,
            interrupted_notice: Self::prefs_path()
                .map(|p| journal::journal_path_next_to(&p))
                .is_some_and(|j| journal::interrupted_session(&j)),
        }
    }
}

impl Drop for NuflashApp {
    fn drop(&mut self) {
        // NL2-05: never join workers on the UI thread — a blocking
        // write chunk would hang shutdown and invite force-kill
        // mid-write. Normal close is refused while writing (see
        // `ui`); here we only signal cancel and detach.
        if let Some(cancel) = &self.active_cancel {
            cancel.store(true, Ordering::Release);
        }
        self.worker_handles.clear();
    }
}

impl NuflashApp {
    fn journal(&self, event: &str, detail: &str) {
        if let Some(path) = &self.journal_path {
            journal::append(path, event, detail);
        }
    }

    fn current_reader(&self) -> Option<&'static nuflash_catalog::ReaderProfile> {
        reader_profiles().get(self.selected_device_idx)
    }

    fn is_busy(&self) -> bool {
        self.active_rx.is_some()
            || self.active_validation_rx.is_some()
            || self.backup_result_rx.is_some()
            || self.identity_rx.is_some()
    }

    fn can_initiate_flash(&self) -> bool {
        let selection_ok = match (self.current_reader(), &self.image_selection) {
            (Some(reader), Some(sel)) => {
                sel.reader_id == reader.id && self.selected_bin_path.as_ref() == Some(&sel.path)
            }
            _ => false,
        };
        self.current_reader().is_some()
            && self.accepted_risk
            && !self.is_busy()
            && selection_ok
            && (self.verify_only || self.backup_proof.is_some())
            && self.ports.get(self.selected_port_idx).is_some()
    }

    fn can_initiate_restore(&self) -> bool {
        self.current_reader().is_some()
            && self.accepted_risk
            && !self.is_busy()
            && self.backup_proof.is_some()
            && self.ports.get(self.selected_port_idx).is_some()
    }

    fn flash_prerequisite_hint(&self) -> Option<&'static str> {
        if self.current_reader().is_none() {
            return Some("Select a valid reader profile.");
        }
        if !self.verify_only && self.backup_proof.is_none() {
            return Some("A verified full backup is required before flashing.");
        }
        if self.selected_bin_path.is_none() {
            return Some("Select a local firmware .bin file to enable flashing.");
        }
        if self.image_selection.is_none() {
            return Some("Wait for image validation to finish (hash-bound selection).");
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

    fn read_and_validate_file_single_pass(
        path: &std::path::Path,
        reader: &ReaderProfile,
        baud_rate: BaudRate,
        opts: FlashPlanOptions,
    ) -> Result<(Vec<u8>, FlashPlan, String, ImageSelection), String> {
        let file = File::open(path).map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
        let flash_ceiling = reader.flash_size_mb.saturating_mul(1024 * 1024);
        let limit = u64::from(flash_ceiling);
        let meta_len = file
            .metadata()
            .map_err(|e| format!("Cannot stat {}: {e}", path.display()))?
            .len();
        if meta_len > limit {
            return Err(format!(
                "Image size ({meta_len} B) exceeds {} flash capacity ({flash_ceiling} B).",
                reader.name
            ));
        }

        // Bound the read strictly to flash_ceiling + 1 so a growing file cannot cause unbounded allocation.
        let mut bytes = Vec::with_capacity(meta_len as usize);
        file.take(limit.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        let actual_len = u32::try_from(bytes.len())
            .map_err(|_| format!("File size {} bytes exceeds u32 flash range", bytes.len()))?;
        if actual_len > flash_ceiling {
            return Err(format!(
                "Image size ({actual_len} B) exceeds {} flash capacity ({flash_ceiling} B).",
                reader.name
            ));
        }

        let info = verify_merged_flash_image_info(&bytes, reader.chip, flash_ceiling)
            .map_err(|e| format!("Merged image verification failed: {e}"))?;

        let plan = Self::build_merged_flash_plan(reader, baud_rate, actual_len, opts)?;
        validate_flash_plan(&plan).map_err(|e| e.to_string())?;
        let sha256 = sha256_hex(&bytes);
        // Optional .sha256 sidecar (NL2-08): when present it must match.
        let sidecar_path = path.with_extension("bin.sha256");
        let alt_sidecar = {
            let mut os = path.as_os_str().to_owned();
            os.push(".sha256");
            PathBuf::from(os)
        };
        let mut sidecar_verified = false;
        for candidate in [&sidecar_path, &alt_sidecar] {
            if let Ok(text) = fs::read_to_string(candidate) {
                let expected = text.split_whitespace().next().unwrap_or("");
                if !expected.eq_ignore_ascii_case(&sha256) {
                    return Err(format!(
                        "SHA-256 sidecar {} says {expected}, image hashes to {sha256}; refusing",
                        candidate.display()
                    ));
                }
                sidecar_verified = true;
                break;
            }
        }
        let summary = format!(
            "Validated complete merged {} ({actual_len} B, {}% of flash, {} B tail untouched, SHA-256 {sha256}{}) -> {} @ {} baud.",
            path.display(),
            info.coverage_percent(),
            info.untouched_tail_bytes(),
            if sidecar_verified { ", sidecar verified" } else { "" },
            reader.name,
            baud_rate.as_u32()
        );
        let selection = ImageSelection {
            path: path.to_path_buf(),
            reader_id: reader.id,
            size_bytes: u64::from(actual_len),
            sha256,
            coverage_percent: info.coverage_percent(),
            untouched_tail_bytes: info.untouched_tail_bytes(),
            sidecar_verified,
        };
        Ok((bytes, plan, summary, selection))
    }

    fn validate_file_full(
        path: &std::path::Path,
        reader: &ReaderProfile,
        baud_rate: BaudRate,
        opts: FlashPlanOptions,
    ) -> Result<ImageSelection, String> {
        Self::read_and_validate_file_single_pass(path, reader, baud_rate, opts)
            .map(|(_, _, _, selection)| selection)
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
            flash_plan_options_for_run(self.accepted_risk, self.verify_only),
        )
        .map(|sel| {
            format!(
                "Validated {} ({} B, SHA-256 {})",
                sel.path.display(),
                sel.size_bytes,
                sel.sha256
            )
        })
    }

    fn start_async_validation(&mut self, reader: &'static ReaderProfile) {
        let Some(path) = self.selected_bin_path.clone() else {
            self.status_line =
                "Validation blocked flash: Select a local firmware .bin file before validating flash."
                    .to_string();
            return;
        };
        let baud_rate = self.baud_rate;
        let opts = flash_plan_options_for_run(self.accepted_risk, self.verify_only);
        let (tx, rx) = mpsc::channel();
        self.active_validation_rx = Some(rx);
        self.progress_owner = Some(ProgressOwner::Flash);
        self.status_line = format!("Validating {}...", path.display());
        let handle = thread::spawn(move || {
            let res = Self::validate_file_full(&path, reader, baud_rate, opts);
            let _ = tx.send(res);
        });
        self.worker_handles.push(handle);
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
        let cancel = Arc::new(AtomicBool::new(false));
        self.identity_rx = Some(rx);
        self.active_cancel = Some(cancel.clone());
        self.status_line = format!("Identifying device on {port} (read-only)...");
        let handle = thread::spawn(move || {
            let res = identify_device_with_cancel(&port, baud, &cancel)
                .map(|identity| (format_identity(&identity), None))
                .map_err(|err| err.to_string());
            let _ = tx.send(res);
        });
        self.worker_handles.push(handle);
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
        let reader_mb = self.current_reader().map(|r| r.flash_size_mb).unwrap_or(16);
        let (start_offset, length) = self.backup_scope.request_range(reader_mb);
        let baud = self.baud_rate;
        let device_id = self
            .current_reader()
            .map(|r| r.id.to_string())
            .unwrap_or_else(|| "unknown-reader".to_string());
        let (progress_tx, progress_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_rx = Some(progress_rx);
        self.backup_result_rx = Some(result_rx);
        self.active_cancel = Some(cancel.clone());
        self.progress_owner = Some(ProgressOwner::Backup);
        self.progress_percent = 0;
        self.selected_backup_path = Some(out_path.clone());
        self.journal_session = Some("backup");
        self.journal("backup-start", &format!("port={port}"));
        self.status_line = format!("Backing up {port} (read-only)...");
        let handle = thread::spawn(move || {
            let mut transport = EspflashTransport::new_readonly();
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
        self.worker_handles.push(handle);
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
                    // Verify the pair now (NL2-13): a crash between the
                    // .bin and manifest renames leaves a mismatched pair
                    // that must not silently become a proof.
                    match proof.manifest.verify_file(&path) {
                        Ok(true) => {
                            self.status_line = format!(
                                "Backup proof loaded: {} ({}, {} bytes, SHA-256 {}, device {}, created {}, MAC {}). \
                                 It is re-verified against the device before flashing/restoring. \
                                 A loaded proof proves integrity, not provenance.",
                                path.display(),
                                proof.manifest.chip.as_str(),
                                proof.manifest.length_bytes,
                                proof.manifest.sha256,
                                proof.manifest.device_id,
                                proof.manifest.created_at_utc,
                                proof.manifest.mac_address.as_deref().unwrap_or("not recorded (legacy)")
                            );
                            self.selected_backup_path = Some(path);
                            self.backup_proof = Some(proof);
                        }
                        Ok(false) => {
                            self.status_line = format!(
                                "Backup {} does not match its manifest SHA-256/length \
                                 (corrupt or interrupted backup commit). Run a fresh full backup.",
                                path.display()
                            );
                        }
                        Err(err) => {
                            self.status_line =
                                format!("Cannot verify backup {}: {err}", path.display());
                        }
                    }
                }
                Err(err) => self.status_line = err.to_string(),
            }
        }
    }

    #[cfg(feature = "espflash-backend")]
    fn start_flash(&mut self, reader: &'static ReaderProfile) {
        let verify_only = self.verify_only;
        let (Some(port), Some(path)) = (self.selected_port_name(), self.selected_bin_path.clone())
        else {
            self.status_line = "Flash requires a serial port and a firmware .bin file.".to_string();
            return;
        };
        let proof = self.backup_proof.clone();
        let Some(selection) = self.image_selection.clone() else {
            self.status_line =
                "Flash requires a validated, hash-bound image selection first.".to_string();
            return;
        };
        if selection.path != path || selection.reader_id != reader.id {
            self.status_line =
                "Image selection is stale for this reader/file; re-select the .bin to re-validate."
                    .to_string();
            return;
        }
        if !verify_only && proof.is_none() {
            self.status_line =
                "Flash requires a port, a firmware .bin and a verified full backup.".to_string();
            return;
        }
        let baud_rate = self.baud_rate;
        let opts = flash_plan_options_for_run(self.accepted_risk, verify_only);
        let (progress_tx, progress_rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_rx = Some(progress_rx);
        self.active_cancel = Some(cancel.clone());
        self.progress_owner = Some(ProgressOwner::Flash);
        self.progress_percent = 0;
        if !verify_only {
            self.journal_session = Some("flash");
            self.journal(
                "flash-start",
                &format!(
                    "reader={} port={port} baud={} image={} sha256={}",
                    reader.id,
                    baud_rate.as_u32(),
                    path.display(),
                    selection.sha256
                ),
            );
        }
        self.status_line = if verify_only {
            format!(
                "Verifying {} against {} on {port} (read-only)...",
                path.display(),
                reader.name
            )
        } else {
            format!(
                "Flashing {} to {} on {port} (backup-guarded, verify-after-write)...",
                path.display(),
                reader.name
            )
        };

        let handle = thread::spawn(move || {
            let (bytes, plan, _, _) =
                match Self::read_and_validate_file_single_pass(&path, reader, baud_rate, opts) {
                    Ok(result) => result,
                    Err(err) => {
                        let _ = progress_tx.send(FlashEvent {
                            stage: FlashStage::Failed,
                            progress_percent: 0,
                            message: format!("Validation blocked flash: {err}"),
                        });
                        return;
                    }
                };
            if cancel.load(Ordering::Acquire) {
                let _ = progress_tx.send(FlashEvent {
                    stage: FlashStage::Cancelled,
                    progress_percent: 0,
                    message: "Cancelled before connecting.".to_string(),
                });
                return;
            }
            // NL2-08: expected hash comes from confirmation-time
            // selection, not from the bytes just re-read.
            let expected_sha256 = selection.sha256.clone();
            let segment = plan.segments[0].clone();
            let payload = SegmentPayload {
                segment: &segment,
                data: &bytes,
                expected_sha256: Some(&expected_sha256),
            };
            let mut transport = EspflashTransport::new();
            let _ = execute_flash_guarded_for_device(
                &mut transport,
                &port,
                &plan,
                &[payload],
                proof.as_ref(),
                Some(reader.id),
                Some(progress_tx),
                &cancel,
            );
        });
        self.worker_handles.push(handle);
    }

    #[cfg(not(feature = "espflash-backend"))]
    fn start_flash(&mut self, _reader: &'static ReaderProfile) {
        self.status_line =
            "Live hardware transport is disabled in this build (espflash-backend feature off); flashing is simulated only."
                .to_string();
    }

    #[cfg(feature = "espflash-backend")]
    fn start_restore(&mut self, reader: &'static ReaderProfile) {
        let (Some(port), Some(proof)) = (self.selected_port_name(), self.backup_proof.clone())
        else {
            self.status_line =
                "Restore requires a serial port and a verified full backup.".to_string();
            return;
        };
        let baud_rate = self.baud_rate;
        let (progress_tx, progress_rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_rx = Some(progress_rx);
        self.active_cancel = Some(cancel.clone());
        self.progress_owner = Some(ProgressOwner::Backup);
        self.progress_percent = 0;
        self.journal_session = Some("restore");
        self.journal(
            "restore-start",
            &format!(
                "reader={} port={port} baud={} backup={} sha256={}",
                reader.id,
                baud_rate.as_u32(),
                proof.path.display(),
                proof.manifest.sha256
            ),
        );
        self.status_line = format!(
            "Restoring {} to {} on {port} (guarded, verify-after-write)...",
            proof.path.display(),
            reader.name
        );
        let handle = thread::spawn(move || {
            let mut transport = EspflashTransport::new();
            let _ = execute_restore_guarded(
                &mut transport,
                &port,
                baud_rate,
                &proof,
                Some(reader.id),
                Some(progress_tx),
                &cancel,
            );
        });
        self.worker_handles.push(handle);
    }

    #[cfg(not(feature = "espflash-backend"))]
    fn start_restore(&mut self, _reader: &'static ReaderProfile) {
        self.status_line =
            "Live hardware transport is disabled in this build (espflash-backend feature off); restore unavailable."
                .to_string();
    }

    fn poll_worker(&mut self, ctx: &egui::Context) {
        // NL2-05: a disconnected channel means the worker died
        // (panic/exit) — surface it as failure instead of leaving
        // the UI busy forever.
        use std::sync::mpsc::TryRecvError;
        let mut finished = false;
        if let Some(rx) = &self.active_rx {
            loop {
                match rx.try_recv() {
                    Ok(evt) => {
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
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        if !finished {
                            self.progress_stage = FlashStage::Failed;
                            self.status_line =
                                "Worker stopped unexpectedly (channel disconnected). \
                                Device state may be incomplete; keep it in download mode and \
                                restore your verified backup or re-flash."
                                    .to_string();
                        }
                        finished = true;
                        break;
                    }
                }
            }
        }
        if finished {
            self.active_rx = None;
            if let Some(session) = self.journal_session.take() {
                let event = if self.progress_stage == FlashStage::Done {
                    format!("{session}-done")
                } else {
                    format!("{session}-failed")
                };
                let detail = self.status_line.clone();
                self.journal(&event, &detail);
            }
        }

        let mut val_done = false;
        if let Some(vrx) = &self.active_validation_rx {
            match vrx.try_recv() {
                Ok(Ok(selection)) => {
                    self.status_line = format!(
                        "Validated complete merged {} ({} B, {}% of flash, {} B tail untouched, SHA-256 {}{}).",
                        selection.path.display(),
                        selection.size_bytes,
                        selection.coverage_percent,
                        selection.untouched_tail_bytes,
                        selection.sha256,
                        if selection.sidecar_verified {
                            ", sidecar verified"
                        } else {
                            ""
                        }
                    );
                    self.image_selection = Some(selection);
                    val_done = true;
                }
                Ok(Err(msg)) => {
                    self.image_selection = None;
                    self.status_line = format!("Validation blocked flash: {msg}");
                    val_done = true;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.image_selection = None;
                    self.status_line =
                        "Validation worker stopped unexpectedly; re-select the .bin file."
                            .to_string();
                    val_done = true;
                }
            }
        }
        if val_done {
            self.active_validation_rx = None;
        }

        let mut backup_done = false;
        if let Some(brx) = &self.backup_result_rx {
            loop {
                match brx.try_recv() {
                    Ok(Ok((msg, proof))) => {
                        self.status_line = msg;
                        if proof.is_some() {
                            self.backup_proof = proof;
                        }
                        backup_done = true;
                    }
                    Ok(Err(msg)) => {
                        self.status_line = msg;
                        backup_done = true;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        if !backup_done {
                            self.status_line =
                                "Backup worker stopped unexpectedly; no proof was recorded."
                                    .to_string();
                        }
                        backup_done = true;
                        break;
                    }
                }
            }
        }
        if backup_done {
            self.backup_result_rx = None;
            if self.journal_session == Some("backup") {
                self.journal_session = None;
                let detail = self.status_line.clone();
                self.journal("backup-done", &detail);
            }
        }

        let mut identity_done = false;
        if let Some(irx) = &self.identity_rx {
            loop {
                match irx.try_recv() {
                    Ok(Ok((msg, proof))) => {
                        self.identity_text = Some(msg.clone());
                        self.status_line = msg;
                        if proof.is_some() {
                            self.backup_proof = proof;
                        }
                        identity_done = true;
                    }
                    Ok(Err(msg)) => {
                        self.status_line = msg;
                        identity_done = true;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        if !identity_done {
                            self.status_line = "Identify worker stopped unexpectedly.".to_string();
                        }
                        identity_done = true;
                        break;
                    }
                }
            }
        }
        if identity_done {
            self.identity_rx = None;
        }

        if self.active_rx.is_none() && self.backup_result_rx.is_none() && self.identity_rx.is_none()
        {
            self.active_cancel = None;
        }

        let mut remaining = Vec::with_capacity(self.worker_handles.len());
        for handle in self.worker_handles.drain(..) {
            if handle.is_finished() {
                let _ = handle.join();
            } else {
                remaining.push(handle);
            }
        }
        self.worker_handles = remaining;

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
        // NL2-05: refuse window close while a mutating write is in
        // flight instead of hanging in Drop or inviting force-kill.
        let writing = self.active_rx.is_some()
            && matches!(
                self.progress_stage,
                FlashStage::Writing
                    | FlashStage::Erasing
                    | FlashStage::RepairingPartitions
                    | FlashStage::Resetting
            );
        if writing && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.status_line = extra_strings(self.language_code)
                .do_not_unplug_writing
                .to_string();
        }
        let t = strings(self.language_code);
        let extra = extra_strings(self.language_code);
        if self.interrupted_notice && !self.is_busy() {
            self.interrupted_notice = false;
            self.status_line = extra.interrupted_session_notice.to_string();
        }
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
            && !self.confirm_flash_open
            && !self.confirm_restore_open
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

                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.add_space(side_pad);
                            ui.allocate_ui_with_layout(
                                egui::vec2(content_w, 0.0),
                                egui::Layout::top_down(align),
                                |ui| {
                                    ui.set_width(content_w);

                                    // 1. Full-width Safety Warning Banner + Backup First action
                                    eink_card_frame_padded(ui, 10).show(ui, |ui| {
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
                                                            extra.backup_first,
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

                                    ui.add_space(10.0);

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

                                    let flash_ctx = FlashRenderCtx {
                                        t,
                                        extra,
                                        current_reader,
                                        busy,
                                        align,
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
                                                        &flash_ctx,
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
                                        self.render_flash_left_card(ui, &flash_ctx, &mut actions);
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
                                self.image_selection = None;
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
                                    let mode_label = if self.verify_only {
                                        "verify-only (read-only)"
                                    } else {
                                        "verify-after-write"
                                    };
                                    ui.monospace(format!(
                                        "merged @ 0x00000000, {} baud, {mode_label}",
                                        self.baud_rate.as_u32()
                                    ));
                                    if let Some(sel) = &self.image_selection {
                                        ui.monospace(format!(
                                            "Image: {} ({} B, {}% of flash)",
                                            sel.path.display(),
                                            sel.size_bytes,
                                            sel.coverage_percent
                                        ));
                                        ui.monospace(format!("Image SHA-256: {}", sel.sha256));
                                        ui.label(extra.coverage_untouched_note);
                                        ui.monospace(format!(
                                            "Untouched tail: {} B",
                                            sel.untouched_tail_bytes
                                        ));
                                    }
                                    if let Some(proof) = &self.backup_proof {
                                        ui.monospace(format!(
                                            "Backup: {} (SHA-256 {})",
                                            proof.path.display(),
                                            proof.manifest.sha256
                                        ));
                                        ui.monospace(format!(
                                            "Backup device: {} · created {} · MAC {}",
                                            proof.manifest.device_id,
                                            proof.manifest.created_at_utc,
                                            proof
                                                .manifest
                                                .mac_address
                                                .as_deref()
                                                .unwrap_or("not recorded (legacy — re-backup required)")
                                        ));
                                    }
                                    ui.horizontal(|ui| {
                                        let can_confirm =
                                            !self.is_busy() && self.can_initiate_flash();
                                        if ui
                                            .add_enabled(
                                                can_confirm,
                                                primary_icon_button(
                                                    self.icons.as_ref().map(|i| &i.zap),
                                                    t.action_flash,
                                                    ui,
                                                    can_confirm,
                                                ),
                                            )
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
                            let esc = ctx.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                            });
                            if confirmed && !self.is_busy() && self.can_initiate_flash() {
                                self.confirm_flash_open = false;
                                self.start_flash(current_reader);
                            } else if !open || cancelled || esc {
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
                                                ui.monospace(format!(
                                                    "device {} · created {} · MAC {}",
                                                    proof.manifest.device_id,
                                                    proof.manifest.created_at_utc,
                                                    proof
                                                        .manifest
                                                        .mac_address
                                                        .as_deref()
                                                        .unwrap_or("not recorded (legacy)")
                                                ));
                                                ui.small(extra.backup_secrets_warning);
                                                let can_restore =
                                                    !busy && self.can_initiate_restore();
                                                if ui
                                                    .add_enabled(
                                                        can_restore,
                                                        secondary_icon_button(
                                                            self.icons
                                                                .as_ref()
                                                                .map(|i| &i.archive),
                                                            extra.action_restore_backup,
                                                            ui,
                                                            can_restore,
                                                        ),
                                                    )
                                                    .clicked()
                                                {
                                                    actions.restore_backup = true;
                                                }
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
                        if actions.restore_backup {
                            self.confirm_mode = ConfirmMode::Restore;
                            self.confirm_restore_open = true;
                        }
                        if self.confirm_restore_open {
                            let mut open = true;
                            let mut confirmed = false;
                            let mut cancelled = false;
                            egui::Window::new(extra.action_restore_backup)
                                .collapsible(false)
                                .resizable(false)
                                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                                .open(&mut open)
                                .show(ctx, |ui| {
                                    ui.colored_label(error_color(self.theme), t.warning_title);
                                    ui.label(extra.restore_warning);
                                    ui.label(t.flash_unverified_note);
                                    ui.separator();
                                    ui.monospace(format!(
                                        "{} ({}, {} MB) @ {} · {} baud",
                                        current_reader.name,
                                        current_reader.chip.as_str(),
                                        current_reader.flash_size_mb,
                                        self.ports
                                            .get(self.selected_port_idx)
                                            .map(|p| p.name.as_str())
                                            .unwrap_or("—"),
                                        self.baud_rate.as_u32()
                                    ));
                                    if let Some(proof) = &self.backup_proof {
                                        ui.monospace(format!(
                                            "Backup: {} ({} B, SHA-256 {})",
                                            proof.path.display(),
                                            proof.manifest.length_bytes,
                                            proof.manifest.sha256
                                        ));
                                        ui.monospace(format!(
                                            "device {} · created {} · MAC {}",
                                            proof.manifest.device_id,
                                            proof.manifest.created_at_utc,
                                            proof
                                                .manifest
                                                .mac_address
                                                .as_deref()
                                                .unwrap_or("not recorded (legacy — re-backup required)")
                                        ));
                                    }
                                    ui.horizontal(|ui| {
                                        let can_confirm =
                                            !self.is_busy() && self.can_initiate_restore();
                                        if ui
                                            .add_enabled(
                                                can_confirm,
                                                primary_icon_button(
                                                    self.icons.as_ref().map(|i| &i.archive),
                                                    extra.action_restore_backup,
                                                    ui,
                                                    can_confirm,
                                                ),
                                            )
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
                            let esc = ctx.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                            });
                            if confirmed && !self.is_busy() && self.can_initiate_restore() {
                                self.confirm_restore_open = false;
                                self.start_restore(current_reader);
                            } else if !open || cancelled || esc {
                                self.confirm_restore_open = false;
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

                                    // Card 2: Detected Serial Ports (native hardware utility)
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

                        ui.add_space(12.0);
                        if ui.button(extra.copy_diagnostics).clicked() {
                            if let Some(path) = &self.journal_path {
                                ui.ctx().copy_text(journal::diagnostics(path, 50));
                                self.status_line =
                                    "Diagnostics copied (review before sharing: may contain paths, hashes, MAC)."
                                        .to_string();
                            }
                        }
                        if do_refresh_ports {
                            self.refresh_ports();
                        }
                    }
                });
            });
        });
        self.render_settings_window(ctx, t, extra);
        self.render_about_window(ctx, t, extra);
    }
}

#[derive(Clone, Copy)]
struct FlashRenderCtx<'a> {
    t: &'a UiStrings,
    extra: &'a nuflash_i18n::ExtraUiStrings,
    current_reader: &'static ReaderProfile,
    busy: bool,
    align: egui::Align,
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
    restore_backup: bool,
}

impl NuflashApp {
    fn render_flash_left_card(
        &mut self,
        ui: &mut egui::Ui,
        rcx: &FlashRenderCtx<'_>,
        actions: &mut FlashUiActions,
    ) {
        let FlashRenderCtx {
            t,
            extra,
            current_reader,
            busy,
            align,
        } = *rcx;
        let readers = reader_profiles();
        let enabled = self.can_initiate_flash();
        let cancel_handle = self.active_cancel.clone();

        eink_card_frame_padded(ui, 14).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(bold_text(extra.flash_title, 20.0));
            ui.add_space(2.0);
            ui.small(extra.flash_subtitle);
            ui.add_space(8.0);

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
                                format!(
                                    "{} ({} · {} MB)",
                                    r.name,
                                    r.chip.as_str(),
                                    r.flash_size_mb
                                ),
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

                ui.add_space(8.0);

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
                                    .unwrap_or_else(|| extra.no_port.to_string());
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
                                        [BaudRate::B460800, BaudRate::B115200, BaudRate::B921600]
                                    {
                                        ui.selectable_value(
                                            &mut self.baud_rate,
                                            rate,
                                            baud_option_label(rate),
                                        );
                                    }
                                })
                                .response
                                .on_hover_text(t.tip_baud_rate);
                            if self.baud_rate != prev_baud {
                                actions.save_prefs = true;
                            }
                        },
                    );
                });

                ui.add_space(8.0);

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
                                ui.label(bold_text(extra.local_bin_title, 12.5));
                                if let Some(path) = &self.selected_bin_path {
                                    ui.small(path.display().to_string());
                                } else {
                                    ui.small(extra.local_bin_hint);
                                }
                            },
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
                        });
                    });
                });

                ui.add_space(6.0);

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
                                    ui.label(bold_text(extra.verified_backup_attached, 12.5));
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
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
                        });
                    });
                });

                ui.add_space(8.0);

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
                        egui::Checkbox::new(&mut self.repair_partitions, t.label_repair_partitions),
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

                ui.add_space(8.0);

                // Boxed Risk Acknowledgement
                eink_card_frame_padded(ui, 10).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.checkbox(&mut self.accepted_risk, t.risk_acknowledge)
                        .on_hover_text(t.tip_risk);
                });
            });

            ui.add_space(8.0);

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
        eink_card_frame_padded(ui, 12).show(ui, |ui| {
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
            ui.label(egui::RichText::new(format!("{} {boot_hint}", extra.boot_mode)).small());
            ui.add_space(3.0);
            let source_spec = if self.selected_bin_path.is_some() {
                extra.source_spec_local
            } else {
                extra.source_spec_merged
            };
            ui.label(egui::RichText::new(format!("{} {source_spec}", extra.source_spec)).small());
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

        ui.add_space(10.0);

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
            extra.ready_to_confirm.to_string()
        };

        flash_console_frame(self.theme).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!(">_  {}", extra.flash_output))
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
            let bar_rect = ui.allocate_space(egui::vec2(ui.available_width(), 4.0)).1;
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
                ui.small(extra.settings_language_hint);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(extra.app_language);
                    flags::paint_flag_icon_static(ui, draft.language_code)
                        .on_hover_text(language_native_name(draft.language_code));
                    egui::ComboBox::from_id_salt("settings_language")
                        .width(210.0)
                        .height(300.0)
                        .selected_text(language_native_name(draft.language_code))
                        .show_ui(ui, |ui| {
                            let row_width = ui.available_width();
                            ui.set_min_width(row_width);
                            ui.with_layout(
                                egui::Layout::top_down_justified(egui::Align::LEFT),
                                |ui| {
                                    for code in SUPPORTED_LANGUAGES {
                                        let selected = draft.language_code == code;
                                        let clicked = ui
                                            .horizontal(|ui| {
                                                ui.set_min_width(row_width);
                                                let flag_clicked =
                                                    flags::paint_flag_icon(ui, code).clicked();
                                                let label_width = (row_width
                                                    - 18.0
                                                    - ui.spacing().item_spacing.x)
                                                    .max(0.0);
                                                let label_clicked = ui
                                                    .add_sized(
                                                        [label_width, ui.spacing().interact_size.y],
                                                        egui::Button::selectable(
                                                            selected,
                                                            language_native_name(code),
                                                        ),
                                                    )
                                                    .clicked();
                                                flag_clicked || label_clicked
                                            })
                                            .inner;
                                        if clicked {
                                            draft.language_code = code;
                                        }
                                    }
                                },
                            );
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
                    ui.label(egui::RichText::new(extra.appearance_theme).size(17.0));
                });
                ui.add_space(2.0);
                ui.small(extra.appearance_hint);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let light_active = draft.theme == ThemeMode::PaperLight;
                    let dark_active = draft.theme == ThemeMode::ObsidianDark;
                    let light_btn = if light_active {
                        primary_icon_button(icons.map(|i| &i.sun), t.theme_light, ui, true)
                    } else {
                        secondary_icon_button(icons.map(|i| &i.sun), t.theme_light, ui, true)
                    };
                    let dark_btn = if dark_active {
                        primary_icon_button(icons.map(|i| &i.moon), t.theme_dark, ui, true)
                    } else {
                        secondary_icon_button(icons.map(|i| &i.moon), t.theme_dark, ui, true)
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
                    ui.label(egui::RichText::new(extra.flashing_behavior).size(17.0));
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(format!("{}:", t.label_baud_rate));
                    egui::ComboBox::from_id_salt("settings_baud")
                        .width(120.0)
                        .selected_text(draft.baud_rate.as_u32().to_string())
                        .show_ui(ui, |ui| {
                            for rate in [BaudRate::B460800, BaudRate::B115200, BaudRate::B921600] {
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
                            format!(
                                "{} ({})",
                                t.label_verify_after_write, extra.mandatory_on_hardware
                            ),
                        ),
                    );
                } else {
                    ui.checkbox(&mut draft.verify_after_write, t.label_verify_after_write);
                }

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(secondary_icon_button(None, extra.action_apply, ui, true))
                        .clicked()
                    {
                        action = Some(SettingsAction::Apply);
                    }
                    if ui
                        .add(primary_icon_button(
                            None,
                            extra.action_save_default,
                            ui,
                            true,
                        ))
                        .clicked()
                    {
                        action = Some(SettingsAction::SaveDefault);
                    }
                    if ui
                        .add(secondary_icon_button(
                            None,
                            extra.action_reset_defaults,
                            ui,
                            true,
                        ))
                        .clicked()
                    {
                        action = Some(SettingsAction::Reset);
                    }
                    if ui
                        .add(secondary_icon_button(None, extra.action_close, ui, true))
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
    fn render_about_window(
        &mut self,
        ctx: &egui::Context,
        t: &UiStrings,
        extra: &nuflash_i18n::ExtraUiStrings,
    ) {
        if !self.show_about {
            return;
        }
        let mut open = self.show_about;
        let mut close_requested = false;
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
                    .add(secondary_icon_button(None, extra.action_close, ui, true))
                    .clicked()
                {
                    close_requested = true;
                }
            });
        let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        self.show_about = open && !close_requested && !esc;
    }
}

fn main() -> eframe::Result<()> {
    let _ = env_logger::try_init();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("io.github.rustednewfie.nuflash")
            .with_inner_size([1180.0, 800.0])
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

    fn bound_selection(app: &NuflashApp) -> ImageSelection {
        ImageSelection {
            path: PathBuf::from("firmware.bin"),
            reader_id: app.current_reader().unwrap().id,
            size_bytes: 4096,
            sha256: "0".repeat(64),
            coverage_percent: 1,
            untouched_tail_bytes: 0,
            sidecar_verified: false,
        }
    }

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
                mac_address: None,
                generation: None,
            },
            path: PathBuf::from("backup.bin"),
        });
        app.ports.push(DetectedPort {
            name: "/dev/ttyACM0".into(),
            product: "ESP32-C3".into(),
            vid_pid: Some((0x303A, 0x1001)),
            likely_esp: true,
        });
        // No hash-bound selection yet: still disabled (NL2-08).
        assert!(!app.can_initiate_flash());
        app.image_selection = Some(bound_selection(&app));
        assert!(app.can_initiate_flash());
        assert!(app.can_initiate_restore());

        let s31_idx = reader_profiles()
            .iter()
            .position(|r| r.id == "metalio-eink4-plus")
            .unwrap();
        app.selected_device_idx = s31_idx;
        // Selection was validated for another reader: stale, disabled
        // until re-validated for the S31 profile (NL2-08).
        assert!(!app.can_initiate_flash());
        app.image_selection = Some(bound_selection(&app));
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
        assert_eq!(defaults.baud_rate, BaudRate::B460800);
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
    }

    #[test]
    fn verify_only_propagates_and_backup_request_range_clamps_4mb() {
        let run_verify = flash_plan_options_for_run(true, true);
        assert!(run_verify.verify_only);
        assert!(run_verify.verify_after_write);
        assert!(!run_verify.erase_before_write);
        assert!(!run_verify.repair_partitions);

        let run_write = flash_plan_options_for_run(true, false);
        assert!(!run_write.verify_only);

        assert_eq!(BackupScope::Full.request_range(4), (0, None));
        assert_eq!(BackupScope::Partitions.request_range(4), (0, Some(0x10000)));
        assert_eq!(
            BackupScope::App0.request_range(4),
            (0x10000, Some(0x3F_0000))
        );
        assert_eq!(
            BackupScope::App0.request_range(16),
            (0x10000, Some(0x60_0000))
        );

        let mut app = NuflashApp::default();
        app.accepted_risk = true;
        app.selected_bin_path = Some(PathBuf::from("firmware.bin"));
        app.ports.push(DetectedPort {
            name: "/dev/ttyACM0".into(),
            product: "ESP32-C3".into(),
            vid_pid: Some((0x303A, 0x1001)),
            likely_esp: true,
        });
        assert!(!app.can_initiate_flash());
        app.verify_only = true;
        assert!(!app.can_initiate_flash());
        app.image_selection = Some(bound_selection(&app));
        assert!(app.can_initiate_flash());
    }

    #[test]
    fn poll_worker_preserves_identity_and_cancel_until_backup_channels_finish() {
        let mut app = NuflashApp::default();
        app.identity_text = Some("ESP32-C3 · 16 MB".into());
        let (ptx, prx) = mpsc::channel();
        let (btx, brx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        app.active_rx = Some(prx);
        app.backup_result_rx = Some(brx);
        app.active_cancel = Some(cancel);
        let ctx = egui::Context::default();

        // Progress finishes first; cancel handle must stay alive until backup_result_rx drains.
        ptx.send(FlashEvent {
            stage: FlashStage::Done,
            progress_percent: 100,
            message: "Backup complete".into(),
        })
        .unwrap();
        app.poll_worker(&ctx);
        assert!(app.active_rx.is_none());
        assert!(app.active_cancel.is_some());

        btx.send(Ok(("Backup saved".into(), None))).unwrap();
        app.poll_worker(&ctx);
        assert!(app.backup_result_rx.is_none());
        assert!(app.active_cancel.is_none());
        assert_eq!(app.status_line, "Backup saved");
        assert_eq!(app.identity_text.as_deref(), Some("ESP32-C3 · 16 MB"));
    }

    #[test]
    fn poll_worker_reaps_finished_handles_and_drop_cancels_without_joining() {
        let mut app = NuflashApp::default();
        let cancel = Arc::new(AtomicBool::new(false));
        let exited = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let worker_exited = Arc::clone(&exited);
        let (_tx, rx) = mpsc::channel::<IdentityResult>();
        app.identity_rx = Some(rx);
        app.active_cancel = Some(Arc::clone(&cancel));
        app.worker_handles.push(thread::spawn(move || {
            while !worker_cancel.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(5));
            }
            worker_exited.store(true, Ordering::Release);
        }));

        // Identity channel still open -> active_cancel must remain set during poll_worker.
        let ctx = egui::Context::default();
        app.poll_worker(&ctx);
        assert!(app.active_cancel.is_some());

        // NL2-05: dropping NuflashApp signals cancel and detaches
        // (never joins on the UI thread); the worker then exits.
        drop(app);
        assert!(cancel.load(Ordering::Acquire));
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !exited.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(exited.load(Ordering::Acquire));

        // Finished handles are reaped by poll_worker.
        let mut app2 = NuflashApp::default();
        app2.worker_handles.push(thread::spawn(|| {}));
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !app2.worker_handles.is_empty() && std::time::Instant::now() < deadline {
            app2.poll_worker(&ctx);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(app2.worker_handles.is_empty());
    }
    #[test]
    fn poll_worker_disconnected_channel_is_failure_not_stuck_busy() {
        let mut app = NuflashApp::default();
        let (tx, rx) = mpsc::channel::<FlashEvent>();
        app.active_rx = Some(rx);
        drop(tx);
        let ctx = egui::Context::default();
        app.poll_worker(&ctx);
        assert!(app.active_rx.is_none());
        assert!(!app.is_busy());
        assert_eq!(app.progress_stage, FlashStage::Failed);
        assert!(app.status_line.contains("disconnected"));
    }

    #[test]
    fn default_baud_is_conservative_460800() {
        assert_eq!(NuflashApp::default().baud_rate, BaudRate::B460800);
    }
}
