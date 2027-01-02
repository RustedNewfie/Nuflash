//! Atomic flash backup streaming, rollback safety, and `.manifest.json` proof handling.

use crate::{
    check_cancel, connect_with_baud_fallback, EspError, FlashEvent, FlashStage, FlashTransport,
    ProbeInfo, ProgressTracker, FLASH_STREAM_CHUNK_BYTES,
};
use nuflash_core::{
    sha256_hex, sha256_reader, BackupManifest, BaudRate, ChipFamily, StreamingSha256, APP_VERSION,
    FLASH_SECTOR_SIZE,
};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;
use std::time::{SystemTime, UNIX_EPOCH};

/// Proof of a full-flash backup that a guarded flash may rely on:
/// either completed earlier in this session or loaded from an existing
/// backup file plus its `.manifest.json` sidecar. The file hash is
/// re-verified against the manifest immediately before writing, so a
/// stale, truncated or swapped backup cannot satisfy the guardrail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupProof {
    pub manifest: BackupManifest,
    pub path: PathBuf,
}

impl BackupProof {
    /// Load proof for an existing backup `.bin`, reading the sibling
    /// `.manifest.json` written by the backup pipeline. The backup file
    /// itself is hashed during guarded-flash validation, not here.
    pub fn load(backup_path: &Path) -> Result<Self, EspError> {
        let manifest_path = manifest_path_for(backup_path);
        let text = fs::read_to_string(&manifest_path).map_err(|err| {
            EspError::Guardrail(format!(
                "cannot read backup manifest {}: {err}. Flashing requires a full backup \
                 with its .manifest.json sidecar; run a full backup first.",
                manifest_path.display()
            ))
        })?;
        let manifest: BackupManifest = serde_json::from_str(&text).map_err(|err| {
            EspError::Guardrail(format!(
                "backup manifest {} is not valid: {err}",
                manifest_path.display()
            ))
        })?;
        Ok(Self {
            manifest,
            path: backup_path.to_path_buf(),
        })
    }

    /// Validate this proof against the probed device (NL2-04):
    /// same chip, full flash from offset 0, length and recorded
    /// flash size equal to the probed flash size, MAC binding
    /// (a manifest without a MAC no longer authorizes flashing a
    /// device that reports one — legacy proofs must re-backup),
    /// sane version/date metadata, and the file on disk still
    /// hashing to the manifest SHA-256.
    ///
    /// Note: the manifest is unauthenticated. A loaded proof proves
    /// the backup file's integrity and its recorded identity, not
    /// its provenance; the confirm dialog shows the recorded
    /// device/date/MAC so the user can sanity-check it.
    pub fn validate_for(&self, probe: &ProbeInfo) -> Result<(), EspError> {
        self.validate_for_device(probe, None)
    }

    /// Like [`BackupProof::validate_for`], additionally binding the
    /// manifest `device_id` to the selected reader profile when
    /// `expected_device_id` is given.
    ///
    /// Note: when a transport cannot expose the raw JEDEC flash ID
    /// (currently `EspflashTransport` reports `jedec_id: 0`), the active
    /// hardware bindings are chip family, flash size, MAC address, and
    /// reader profile.
    pub fn validate_for_device(
        &self,
        probe: &ProbeInfo,
        expected_device_id: Option<&str>,
    ) -> Result<(), EspError> {
        self.validate_metadata_for_device(probe, expected_device_id)?;
        match self.manifest.verify_file(&self.path) {
            Ok(true) => Ok(()),
            Ok(false) => Err(EspError::Guardrail(format!(
                "backup file {} does not match its manifest SHA-256/length; \
                 it is corrupt or was replaced. Run a fresh full backup.",
                self.path.display()
            ))),
            Err(err) => Err(EspError::Guardrail(format!(
                "cannot verify backup file {}: {err}",
                self.path.display()
            ))),
        }
    }

    /// Validate manifest identity/metadata against `probe` without
    /// re-reading `self.path` from disk. Callers that use this helper
    /// (e.g., `execute_restore_inner`) must have already boundedly read
    /// and SHA-256 verified the file bytes in memory.
    pub(crate) fn validate_metadata_for_device(
        &self,
        probe: &ProbeInfo,
        expected_device_id: Option<&str>,
    ) -> Result<(), EspError> {
        let m = &self.manifest;
        if m.chip != probe.chip {
            return Err(EspError::Guardrail(format!(
                "backup is for {} but the connected device is {}; refusing to flash \
                 without a backup of this device",
                m.chip.as_str(),
                probe.chip.as_str()
            )));
        }
        if m.start_offset != 0 || m.length_bytes != u64::from(probe.flash_size_bytes) {
            return Err(EspError::Guardrail(format!(
                "backup is not a full-flash backup of this device (offset {:#x}, {} B; \
                 device flash is {} B); run a full backup first",
                m.start_offset, m.length_bytes, probe.flash_size_bytes
            )));
        }
        match m.flash_size_bytes {
            Some(flash_size) if flash_size == probe.flash_size_bytes => {}
            Some(flash_size) => {
                return Err(EspError::Guardrail(format!(
                    "backup manifest flash size {flash_size} B does not match probed \
                     flash size {} B",
                    probe.flash_size_bytes
                )));
            }
            None => {
                return Err(EspError::Guardrail(
                    "backup manifest does not record the flash size (legacy backup); \
                     run a fresh full backup so the proof is bound to this device"
                        .to_string(),
                ));
            }
        }
        match (&m.mac_address, &probe.mac_address) {
            (Some(manifest_mac), Some(probed_mac))
                if !manifest_mac.eq_ignore_ascii_case(probed_mac) =>
            {
                return Err(EspError::Guardrail(format!(
                    "backup manifest MAC {manifest_mac} does not match connected device MAC {probed_mac}; \
                     run a full backup of this device first"
                )));
            }
            (None, Some(probed_mac)) => {
                return Err(EspError::Guardrail(format!(
                    "backup manifest does not record a MAC address (legacy backup), so it \
                     cannot be bound to the connected device (MAC {probed_mac}); \
                     run a fresh full backup of this device first"
                )));
            }
            _ => {}
        }
        if let (Some(manifest_jedec), probed_jedec) = (m.jedec_id, probe.jedec_id) {
            if manifest_jedec != 0 && probed_jedec != 0 && manifest_jedec != probed_jedec {
                return Err(EspError::Guardrail(format!(
                    "backup manifest JEDEC ID {manifest_jedec:#x} does not match probed \
                     JEDEC ID {probed_jedec:#x}"
                )));
            }
        }
        if let Some(expected) = expected_device_id {
            if m.device_id != expected {
                return Err(EspError::Guardrail(format!(
                    "backup was recorded for reader profile '{}' but '{}' is selected; \
                     select the matching profile or run a fresh full backup",
                    m.device_id, expected
                )));
            }
        }
        if m.nuflash_version.trim().is_empty() {
            return Err(EspError::Guardrail(
                "backup manifest does not record the Nuflash version; run a fresh full backup"
                    .to_string(),
            ));
        }
        let future = m.created_at_utc.unix_seconds().is_some_and(|t| {
            t > nuflash_core::CreatedAtUtc::now()
                .unix_seconds()
                .unwrap_or(0)
                + 86_400
        });
        if future {
            return Err(EspError::Guardrail(format!(
                "backup manifest creation date {} is in the future; the manifest is \
                 not trustworthy, run a fresh full backup",
                m.created_at_utc
            )));
        }
        Ok(())
    }
}

/// Generate a backup manifest from an in-memory buffer with checked 32-bit flash range conversion.
/// Retained library helper (NL2-16); the app backup flow builds its
/// manifest inline with probe identity + generation.
pub fn build_backup_manifest(
    device_id: &str,
    chip: ChipFamily,
    start_offset: u32,
    dump: &[u8],
) -> Result<BackupManifest, EspError> {
    let length_u32 =
        u32::try_from(dump.len()).map_err(|_| EspError::LengthOverflow { actual: dump.len() })?;
    Ok(BackupManifest {
        device_id: device_id.to_string(),
        chip,
        start_offset,
        length_bytes: u64::from(length_u32),
        sha256: sha256_hex(dump),
        created_at_utc: nuflash_core::CreatedAtUtc::now(),
        nuflash_version: APP_VERSION.to_string(),
        flash_size_bytes: None,
        jedec_id: None,
        mac_address: None,
        generation: None,
    })
}

/// Generate a backup manifest from any `Read` stream using a bounded stack buffer.
pub fn build_backup_manifest_from_reader<R: Read>(
    device_id: &str,
    chip: ChipFamily,
    start_offset: u32,
    length_bytes: u64,
    reader: R,
) -> io::Result<BackupManifest> {
    let sha256 = sha256_reader(reader)?;
    Ok(BackupManifest {
        device_id: device_id.to_string(),
        chip,
        start_offset,
        length_bytes,
        sha256,
        created_at_utc: nuflash_core::CreatedAtUtc::now(),
        nuflash_version: APP_VERSION.to_string(),
        flash_size_bytes: None,
        jedec_id: None,
        mac_address: None,
        generation: None,
    })
}

/// RAII cleanup guard removing an uncommitted temporary backup file on error or drop.
#[derive(Debug)]
pub(crate) struct TempFileGuard {
    path: PathBuf,
    active: bool,
}

impl TempFileGuard {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path, active: true }
    }

    pub(crate) fn commit(&mut self) {
        self.active = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn parent_dir_or_dot(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn open_unique_temp_file(out_path: &Path, label: &str) -> io::Result<(PathBuf, File)> {
    let parent = parent_dir_or_dot(out_path);
    let stem = out_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "output path must end with a valid UTF-8 filename",
            )
        })?;
    let pid = std::process::id();
    for attempt in 0u32..8 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let candidate = parent.join(format!(".{stem}.{pid}.{nanos}.{attempt}.{label}"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to create unique temporary backup file",
    ))
}

fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        for attempt in 0u8..3 {
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(err) if attempt < 2 && err.kind() == io::ErrorKind::PermissionDenied => {
                    std::thread::sleep(std::time::Duration::from_millis(
                        25 * u64::from(attempt + 1),
                    ));
                }
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        fs::rename(from, to)
    }
}

fn sync_parent_dir(out_path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let dir = File::open(parent_dir_or_dot(out_path))?;
        dir.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        let _ = out_path;
    }
    Ok(())
}

pub(crate) fn manifest_path_for(out_path: &Path) -> PathBuf {
    let mut name = out_path
        .file_name()
        .map(|s| s.to_os_string())
        .unwrap_or_else(|| std::ffi::OsString::from("backup.bin"));
    if let Some(utf8) = name.to_str() {
        let manifest_name = if let Some(base) = utf8.strip_suffix(".bin") {
            format!("{base}.manifest.json")
        } else {
            format!("{utf8}.manifest.json")
        };
        return parent_dir_or_dot(out_path).join(manifest_name);
    }
    name.push(".manifest.json");
    parent_dir_or_dot(out_path).join(name)
}

pub(crate) fn manifest_to_json(manifest: &BackupManifest) -> io::Result<String> {
    let mut json = serde_json::to_string_pretty(manifest).map_err(|err| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("serialize manifest: {err}"),
        )
    })?;
    json.push('\n');
    Ok(json)
}

fn stage_manifest_temp(
    out_path: &Path,
    manifest: &BackupManifest,
) -> io::Result<(PathBuf, PathBuf, TempFileGuard)> {
    let manifest_path = manifest_path_for(out_path);
    let (tmp_path, file) = open_unique_temp_file(&manifest_path, "nuflash-manifest-tmp")?;
    let guard = TempFileGuard::new(tmp_path.clone());
    let payload = manifest_to_json(manifest)?;
    {
        let mut writer = BufWriter::new(file);
        writer.write_all(payload.as_bytes())?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
    }
    Ok((manifest_path, tmp_path, guard))
}

struct BackupParams<'a> {
    port: &'a str,
    baud: BaudRate,
    device_id: &'a str,
    expected_chip: Option<ChipFamily>,
    start_offset: u32,
    length_bytes: Option<u32>,
    out_path: &'a Path,
    progress_tx: Option<Sender<FlashEvent>>,
    cancel: &'a AtomicBool,
}

/// Read a flash region via `transport`, stream it to a unique sibling temp file (`create_new`),
/// hash inline with SHA-256, sync file and parent directory, atomically rename into `out_path`,
/// and write a matching `.manifest.json` file alongside it.
#[allow(clippy::too_many_arguments)]
pub fn backup_flash_to_file_with_progress<T: FlashTransport>(
    transport: &mut T,
    port: &str,
    baud: BaudRate,
    device_id: &str,
    chip: ChipFamily,
    start_offset: u32,
    length_bytes: u32,
    out_path: &Path,
    progress_tx: Option<Sender<FlashEvent>>,
    cancel: &AtomicBool,
) -> Result<BackupManifest, EspError> {
    backup_readonly_inner(
        transport,
        BackupParams {
            port,
            baud,
            device_id,
            expected_chip: Some(chip),
            start_offset,
            length_bytes: Some(length_bytes),
            out_path,
            progress_tx,
            cancel,
        },
    )
    .map(|(_, manifest)| manifest)
}

/// Read-only backup that trusts the probed device instead of a catalog
/// profile: chip family and flash size come from `probe()`, and
/// `length_bytes: None` backs up from `start_offset` to the end of the
/// probed flash. This is the phase-1 hardware path; it never writes to
/// the device, so every supported chip family (including ESP32-S31,
/// whose writes are backup-guarded) may be backed up.
#[allow(clippy::too_many_arguments)]
pub fn backup_device_readonly<T: FlashTransport>(
    transport: &mut T,
    port: &str,
    baud: BaudRate,
    device_id: &str,
    start_offset: u32,
    length_bytes: Option<u32>,
    out_path: &Path,
    progress_tx: Option<Sender<FlashEvent>>,
    cancel: &AtomicBool,
) -> Result<(ProbeInfo, BackupManifest), EspError> {
    backup_readonly_inner(
        transport,
        BackupParams {
            port,
            baud,
            device_id,
            expected_chip: None,
            start_offset,
            length_bytes,
            out_path,
            progress_tx,
            cancel,
        },
    )
}

fn backup_readonly_inner<T: FlashTransport>(
    transport: &mut T,
    params: BackupParams<'_>,
) -> Result<(ProbeInfo, BackupManifest), EspError> {
    let BackupParams {
        port,
        baud,
        device_id,
        expected_chip,
        start_offset,
        length_bytes,
        out_path,
        progress_tx,
        cancel,
    } = params;
    let mut tracker = ProgressTracker::new(progress_tx);
    let result = (|| -> Result<(ProbeInfo, BackupManifest), EspError> {
        if !start_offset.is_multiple_of(FLASH_SECTOR_SIZE) {
            return Err(EspError::InvalidBackupRequest(format!(
                "start_offset {start_offset:#x} is not aligned to {FLASH_SECTOR_SIZE:#x} byte sector boundary"
            )));
        }
        if length_bytes == Some(0) {
            return Err(EspError::InvalidBackupRequest(
                "backup length must be greater than zero".to_string(),
            ));
        }
        if let Some(length) = length_bytes {
            start_offset.checked_add(length).ok_or_else(|| {
                EspError::InvalidBackupRequest(format!(
                    "backup range overflows u32 address space ({start_offset:#x} + {length:#x})"
                ))
            })?;
        }

        check_cancel(cancel, FlashStage::Connecting)?;
        tracker.emit(
            FlashStage::Connecting,
            5,
            format!("Opening {port} at {} baud for backup", baud.as_u32()),
        );
        let (probe, effective_baud) = connect_with_baud_fallback(transport, port, baud, cancel)?;
        if effective_baud != baud {
            tracker.emit(
                FlashStage::Probing,
                15,
                format!(
                    "Connected at {} baud after fallback from {} baud",
                    effective_baud.as_u32(),
                    baud.as_u32()
                ),
            );
        }
        if let Some(state) = probe.security {
            if state.flash_encryption_enabled || state.secure_download_mode {
                return Err(EspError::Guardrail(format!(
                    "device security features block backup reads (flash_encryption={}, \
                     secure_download={}); a plain backup would not be restorable",
                    state.flash_encryption_enabled, state.secure_download_mode
                )));
            }
        }
        if let Some(chip) = expected_chip {
            if probe.chip != chip {
                return Err(EspError::BackupChipMismatch {
                    probed_chip: probe.chip.as_str().to_string(),
                    probed_flash: probe.flash_size_bytes,
                    expected_chip: chip.as_str().to_string(),
                });
            }
        }
        let chip = probe.chip;
        let length_bytes = match length_bytes {
            Some(length) => length,
            None => probe
                .flash_size_bytes
                .checked_sub(start_offset)
                .ok_or_else(|| {
                    EspError::InvalidBackupRequest(format!(
                        "backup start {start_offset:#x} exceeds probed flash size {:#x}",
                        probe.flash_size_bytes
                    ))
                })?,
        };
        if length_bytes == 0 {
            return Err(EspError::InvalidBackupRequest(
                "backup length must be greater than zero".to_string(),
            ));
        }
        let end = start_offset.checked_add(length_bytes).ok_or_else(|| {
            EspError::InvalidBackupRequest(format!(
                "backup range overflows u32 address space ({start_offset:#x} + {length_bytes:#x})"
            ))
        })?;
        if end > probe.flash_size_bytes {
            return Err(EspError::InvalidBackupRequest(format!(
                "backup range {start_offset:#x}..{end:#x} exceeds probed flash size {:#x}",
                probe.flash_size_bytes
            )));
        }

        let (tmp_path, file) = open_unique_temp_file(out_path, "nuflash-tmp")?;
        let mut guard = TempFileGuard::new(tmp_path.clone());
        let mut hasher = StreamingSha256::new();
        let mut written_bytes: u64 = 0;
        let total_u64 = u64::from(length_bytes);

        {
            let mut writer = BufWriter::new(file);
            transport.read_region_chunked_with_cancel(
                start_offset,
                length_bytes,
                FLASH_STREAM_CHUNK_BYTES,
                cancel,
                FlashStage::Reading,
                &mut |chunk| {
                    check_cancel(cancel, FlashStage::Reading)?;
                    writer.write_all(chunk)?;
                    hasher.update(chunk);
                    written_bytes = written_bytes.checked_add(chunk.len() as u64).ok_or(
                        EspError::LengthOverflow {
                            actual: chunk.len(),
                        },
                    )?;
                    let pct = 20 + ((written_bytes.saturating_mul(70)) / total_u64) as u8;
                    tracker.emit(
                        FlashStage::Reading,
                        pct.min(90),
                        format!("Reading backup ({written_bytes} / {total_u64} B)"),
                    );
                    Ok(())
                },
            )?;
            writer.flush()?;
            writer.get_ref().sync_all()?;
        }

        if written_bytes != total_u64 {
            return Err(EspError::Transport(format!(
                "incomplete backup stream: expected {length_bytes} B, wrote {written_bytes} B"
            )));
        }

        let sha256 = hasher.finalize_hex();
        let manifest = BackupManifest {
            device_id: device_id.to_string(),
            chip,
            start_offset,
            length_bytes: written_bytes,
            sha256: sha256.clone(),
            created_at_utc: nuflash_core::CreatedAtUtc::now(),
            nuflash_version: APP_VERSION.to_string(),
            flash_size_bytes: Some(probe.flash_size_bytes),
            jedec_id: Some(probe.jedec_id),
            mac_address: probe.mac_address.clone(),
            // NL2-13: generation binds this .bin+manifest pair; a
            // crash between the two renames leaves a pair whose
            // hash/length check fails at load (interrupted commit).
            generation: Some(format!(
                "{}-{}-{}",
                std::process::id(),
                nuflash_core::CreatedAtUtc::now()
                    .unix_seconds()
                    .unwrap_or(0),
                &sha256[..12]
            )),
        };
        // Stage and sync the sibling manifest before replacing out_path so disk-full/permission
        // failures leave any existing backup file intact.
        check_cancel(cancel, FlashStage::Reading)?;
        let (manifest_path, manifest_tmp, mut manifest_guard) =
            stage_manifest_temp(out_path, &manifest)?;

        check_cancel(cancel, FlashStage::Reading)?;
        // Preserve any pre-existing backup file via a rollback copy so a manifest rename
        // failure can restore the previous .bin cleanly instead of leaving mismatched files.
        let rollback_guard = match File::open(out_path) {
            Ok(mut src) => {
                let (rb_path, mut rb_file) = open_unique_temp_file(out_path, "nuflash-rollback")?;
                let rb_guard = TempFileGuard::new(rb_path);
                io::copy(&mut src, &mut rb_file)?;
                rb_file.sync_all()?;
                drop(rb_file);
                Some(rb_guard)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err.into()),
        };

        rename_with_retry(&tmp_path, out_path)?;
        guard.commit();
        // NL2-13: fsync parent between renames so a crash cannot
        // persist the manifest rename without the .bin rename.
        sync_parent_dir(out_path)?;
        tracker.backup_target_replaced = true;

        if let Err(err) = rename_with_retry(&manifest_tmp, &manifest_path) {
            if let Some(rb) = rollback_guard {
                match rename_with_retry(&rb.path, out_path) {
                    Ok(()) => tracker.backup_target_replaced = false,
                    Err(rb_err) => {
                        return Err(EspError::Io(io::Error::new(
                            err.kind(),
                            format!(
                                "manifest replace failed ({err}) and rollback restore of {} failed ({rb_err})",
                                out_path.display()
                            ),
                        )));
                    }
                }
            }
            return Err(err.into());
        }
        manifest_guard.commit();
        if let Some(mut rb) = rollback_guard {
            let _ = fs::remove_file(&rb.path);
            rb.commit();
        }
        sync_parent_dir(out_path)?;
        tracker.emit(FlashStage::Done, 100, "Backup complete");
        Ok((probe, manifest))
    })();

    if let Err(ref err) = result {
        tracker.emit_error(err);
    }
    result
}

/// Backward-compatible wrapper around `backup_flash_to_file_with_progress`.
#[allow(clippy::too_many_arguments)]
pub fn backup_flash_to_file<T: FlashTransport>(
    transport: &mut T,
    port: &str,
    baud: BaudRate,
    device_id: &str,
    chip: ChipFamily,
    start_offset: u32,
    length_bytes: u32,
    out_path: &Path,
) -> Result<BackupManifest, EspError> {
    let cancel = AtomicBool::new(false);
    backup_flash_to_file_with_progress(
        transport,
        port,
        baud,
        device_id,
        chip,
        start_offset,
        length_bytes,
        out_path,
        None,
        &cancel,
    )
}
