//! Serial transport, ESP32 chip probing, state-machine flashing, atomic streaming backup,
//! UART crash-log ring buffer, and partition repair.
//!
//! Aligns with `crosspoint-reader/xteink-flasher`, `crosspoint-reader/crosspoint-tools`,
//! `uxjulia/inky-self-hosted`, and `crosspointreader.com/debug`.

use nuflash_core::image::{
    check_header_flash_size, parse_partition_entries_for_flash, validate_otadata_sectors,
    verify_esp_image_integrity, verify_image_chip, verify_merged_flash_image, ImageParseError,
    PartitionEntry, ESP_PARTITION_TABLE_SIZE, ESP_PARTITION_TYPE_APP,
};
use nuflash_core::{
    sha256_hex, validate_app_slot_fit, validate_bootloader_partition_guard, validate_flash_plan,
    BaudRate, ChipFamily, FlashFreq, FlashMode, FlashPlan, FlashSegment, ValidationError,
    DEFAULT_PARTITION_TABLE_OFFSET, FLASH_SECTOR_SIZE,
};
use std::collections::{HashSet, VecDeque};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use thiserror::Error;

mod backup;
#[cfg(feature = "espflash-backend")]
mod espflash_transport;
mod port_scan;

pub use backup::{
    backup_device_readonly, backup_flash_to_file, backup_flash_to_file_with_progress,
    build_backup_manifest, build_backup_manifest_from_reader, BackupProof,
};
#[cfg(feature = "espflash-backend")]
pub use espflash_transport::{identify_device, identify_device_with_cancel, EspflashTransport};
pub use port_scan::{
    classify_esp_port, is_likely_esp_port, list_serial_ports, sort_detected_ports, DetectedPort,
};

#[cfg(feature = "espflash-backend")]
pub(crate) use backup::TempFileGuard;
#[cfg(test)]
pub(crate) use backup::{manifest_path_for, manifest_to_json};

/// Default serial read/write timeout for ROM bootloader operations.
pub const DEFAULT_SERIAL_TIMEOUT: Duration = Duration::from_secs(5);

/// Maximum per-segment write timeout for large 6 MB+ firmware images.
pub const MAX_WRITE_TIMEOUT: Duration = Duration::from_secs(30);

/// Chunk size used when streaming backups and read-back verification (64 KB).
/// 1 MiB streaming read chunk (NL2-11): a 16 MiB backup/verify is
/// 16 chunk reads instead of 256, with the session temp file reused.
pub const FLASH_STREAM_CHUNK_BYTES: u32 = 1024 * 1024;

/// Sector-aligned write chunk (256 KiB): large segments are written
/// in chunks so cancellation takes effect between chunks instead of
/// only after one multi-megabyte blocking espflash call (NL2-05).
/// A cancelled chunked write still leaves a partial image; the
/// recovery guidance and journal say so.
pub const FLASH_WRITE_CHUNK_BYTES: usize = 256 * 1024;

/// Default bounded capacity for UART crash-log ring buffer lines.
pub const DEFAULT_UART_RING_CAPACITY: usize = 512;

/// Standard ESP-IDF `otadata` partition size (two 4 KB sectors).
pub const ESP_OTADATA_SIZE_BYTES: usize = 0x2000;

/// Maximum per-chunk retry count for transient transport failures during flash reads.
const READ_CHUNK_MAX_RETRIES: u8 = 2;

/// Upper bound for a single segment transfer timeout (15 minutes for slow 115200 baud dumps).
const MAX_SCALED_WRITE_TIMEOUT: Duration = Duration::from_secs(900);

/// Maximum byte length retained for a single line inside `UartRingBuffer`.
pub const MAX_UART_LINE_BYTES: usize = 4096;

/// Minimum interval between intermediate progress notifications to avoid flooding UI channels/logs.
const PROGRESS_THROTTLE_INTERVAL: Duration = Duration::from_millis(100);

/// Per-sector erase allowance (50 ms per 4 KB SPI flash sector).
const ERASE_ALLOWANCE_MS_PER_SECTOR: u64 = 50;

/// Compute a deterministic write timeout scaled by segment length, SPI sector erase allowance,
/// and serial baud rate. Uses 10 UART bits/byte (8N1) with a 1.5x framing safety margin, floored
/// at `MAX_WRITE_TIMEOUT` for payloads >= 1 MB (otherwise `DEFAULT_SERIAL_TIMEOUT`).
pub fn compute_segment_write_timeout(size_bytes: usize, baud: BaudRate) -> Duration {
    let bytes_per_sec = u64::from(baud.as_u32() / 10).max(1);
    let transfer_secs = (size_bytes as u64).div_ceil(bytes_per_sec);
    let sectors = (size_bytes as u64).div_ceil(u64::from(FLASH_SECTOR_SIZE));
    let erase_secs = sectors
        .saturating_mul(ERASE_ALLOWANCE_MS_PER_SECTOR)
        .div_ceil(1000);
    let padded_secs = transfer_secs
        .saturating_add(erase_secs)
        .saturating_mul(3)
        .div_ceil(2);
    let min_timeout = if size_bytes >= 1024 * 1024 {
        MAX_WRITE_TIMEOUT
    } else {
        DEFAULT_SERIAL_TIMEOUT
    };
    Duration::from_secs(padded_secs)
        .max(min_timeout)
        .min(MAX_SCALED_WRITE_TIMEOUT)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashStage {
    Idle,
    Connecting,
    Probing,
    /// Retained for a future erase phase (NL2-16); never emitted —
    /// full erase is refused in this beta.
    Erasing,
    /// Retained for a future repair phase (NL2-16); never emitted —
    /// partition repair is refused in this beta.
    RepairingPartitions,
    Writing,
    Reading,
    Verifying,
    Resetting,
    Done,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlashEvent {
    pub stage: FlashStage,
    pub progress_percent: u8,
    pub message: String,
}

/// Device security state reported at identify time (NL2-09).
/// `None` on [`ProbeInfo`] means the transport could not query it
/// (unknown, not "disabled"); the espflash transport fills this from
/// `Flasher::security_info()` + `secure_download_mode()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SecurityState {
    pub secure_boot_enabled: bool,
    pub flash_encryption_enabled: bool,
    pub secure_download_mode: bool,
}

impl SecurityState {
    /// Any feature that makes plain merged-image flashing unsafe or
    /// unverifiable: secure boot would reject unsigned images,
    /// flash encryption expects ciphertext, and secure download mode
    /// restricts reads (espflash silently drops its MD5 verify).
    pub fn blocks_plain_flash(&self) -> bool {
        self.secure_boot_enabled || self.flash_encryption_enabled || self.secure_download_mode
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeInfo {
    pub chip: ChipFamily,
    pub flash_size_bytes: u32,
    /// JEDEC flash ID; `0` when the transport cannot report it (espflash
    /// autodetects flash size without exposing the raw ID).
    pub jedec_id: u32,
    pub mac_address: Option<String>,
    pub chip_revision: Option<(u32, u32)>,
    pub security: Option<SecurityState>,
}

/// Refuse a mutating flash/restore (or read-back verify) on a device
/// with secure boot, flash encryption, or secure download mode
/// enabled (NL2-09). Unknown security state is logged, not refused:
/// some chip families may not answer the security-info command, and
/// blocking them would brick the recovery path entirely.
pub fn validate_security_for_write(probe: &ProbeInfo) -> Result<(), EspError> {
    match probe.security {
        Some(state) if state.blocks_plain_flash() => Err(EspError::Guardrail(format!(
            "device security features block plain flashing (secure_boot={}, \
             flash_encryption={}, secure_download={}); Nuflash refuses to write \
             or verify on secured devices — use the vendor tooling for this reader",
            state.secure_boot_enabled, state.flash_encryption_enabled, state.secure_download_mode
        ))),
        Some(_) => Ok(()),
        None => {
            log::warn!("device security state unknown; proceeding without secure-boot check");
            Ok(())
        }
    }
}

/// Read-only identity of a connected device: probe data plus the parsed
/// partition table (empty with `partition_error` set when unreadable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceIdentity {
    pub probe: ProbeInfo,
    pub partitions: Vec<PartitionEntry>,
    pub partition_error: Option<String>,
}

/// One firmware segment payload for a guarded flash, with the expected
/// SHA-256 of `data` when the source provides one (catalog/release
/// metadata). A mismatch refuses the flash before connecting.
#[derive(Debug, Clone, Copy)]
pub struct SegmentPayload<'a> {
    pub segment: &'a FlashSegment,
    pub data: &'a [u8],
    pub expected_sha256: Option<&'a str>,
}

/// Typed transport failure class (NL2-12). Retry/fatal decisions use
/// this kind, never English substring matching on the message
/// (substring fallback remains only for legacy `Transport(String)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportErrorKind {
    Sync,
    ChipMismatch,
    FlashConnect,
    DigestMismatch,
    SecureDownload,
    PermissionDenied,
    Disconnected,
    Timeout,
    Other,
}

impl TransportErrorKind {
    /// Fatal kinds are never retried in-session: the device is gone,
    /// inaccessible, the wrong chip, or secured.
    pub fn is_fatal(self) -> bool {
        matches!(
            self,
            Self::ChipMismatch | Self::SecureDownload | Self::PermissionDenied | Self::Disconnected
        )
    }
}

#[derive(Debug, Error)]
pub enum EspError {
    #[error("Flash plan validation failed: {0}")]
    Validation(#[from] ValidationError),
    #[error("Firmware image validation failed: {0}")]
    ImageValidation(#[from] ImageParseError),
    #[error("Invalid flash payload set: {0}")]
    InvalidPayload(String),
    #[error("Invalid backup parameters: {0}")]
    InvalidBackupRequest(String),
    #[error("Chip {chip} is not a supported reader family")]
    UnsupportedChip { chip: String },
    #[error("Flash guardrail refused: {0}")]
    Guardrail(String),
    #[error("Probed hardware ({probed_chip}, {probed_flash} B) does not match plan ({expected_chip}, {expected_flash} B)")]
    HardwareMismatch {
        probed_chip: String,
        probed_flash: u32,
        expected_chip: String,
        expected_flash: u32,
    },
    #[error("Probed hardware ({probed_chip}, {probed_flash} B) does not match requested backup chip ({expected_chip})")]
    BackupChipMismatch {
        probed_chip: String,
        probed_flash: u32,
        expected_chip: String,
    },
    #[error("Operation cancelled safely at stage {stage:?}")]
    Cancelled { stage: FlashStage },
    #[error("Read-back SHA-256 verification failed for segment '{label}'")]
    VerificationFailed { label: String },
    #[error("Serial port enumeration failed: {0}")]
    PortEnumeration(String),
    #[error("Serial transport error: {0}")]
    Transport(String),
    #[error("Serial transport error ({kind:?}): {message}")]
    TransportKind {
        kind: TransportErrorKind,
        message: String,
    },
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("Backup length {actual} exceeds supported u32 flash range")]
    LengthOverflow { actual: usize },
}

impl EspError {
    pub fn transport_kind(&self) -> Option<TransportErrorKind> {
        match self {
            EspError::TransportKind { kind, .. } => Some(*kind),
            EspError::Transport(msg) => Some(classify_legacy_transport(msg)),
            _ => None,
        }
    }

    pub fn is_transient_transport(&self) -> bool {
        self.transport_kind().is_some_and(|k| !k.is_fatal())
    }
}

/// Legacy substring classification, only for untyped
/// `Transport(String)` errors from mocks/older call sites (NL2-12).
fn classify_legacy_transport(message: &str) -> TransportErrorKind {
    let lower = message.to_ascii_lowercase();
    if lower.contains("permission denied") {
        TransportErrorKind::PermissionDenied
    } else if lower.contains("no such device")
        || lower.contains("device not found")
        || lower.contains("disconnected")
        || lower.contains("unplugged")
        || lower.contains("broken pipe")
    {
        TransportErrorKind::Disconnected
    } else if lower.contains("timed out") || lower.contains("timeout") {
        TransportErrorKind::Timeout
    } else {
        TransportErrorKind::Other
    }
}

/// Mockable transport abstraction allowing deterministic unit/integration testing
/// without physical ESP32 hardware.
pub trait FlashTransport: Send {
    fn connect(&mut self, port: &str, baud: BaudRate, timeout: Duration) -> Result<(), EspError>;
    fn probe(&mut self) -> Result<ProbeInfo, EspError>;
    fn erase_full(&mut self) -> Result<(), EspError>;
    fn repair_partitions(&mut self) -> Result<(), EspError>;
    fn write_segment(&mut self, segment: &FlashSegment, data: &[u8]) -> Result<(), EspError>;
    /// Write a segment with a baud/size-scaled timeout hint. Defaults to `write_segment`
    /// for backward compatibility with existing transport implementations.
    fn write_segment_with_timeout(
        &mut self,
        segment: &FlashSegment,
        data: &[u8],
        _timeout: Duration,
    ) -> Result<(), EspError> {
        self.write_segment(segment, data)
    }
    fn read_region(&mut self, offset: u32, length: u32) -> Result<Vec<u8>, EspError>;
    fn hard_reset(&mut self) -> Result<(), EspError>;

    /// Close the session so `connect` may be called again (baud
    /// fallback, read retry). Default: no-op for mock transports.
    fn disconnect(&mut self) {}

    /// Reconnect with the parameters of the last `connect` and
    /// re-probe, refusing if the device identity changed. Default:
    /// no-op success for mock transports; the espflash transport
    /// performs a real reconnect.
    fn reconnect(&mut self) -> Result<(), EspError> {
        Ok(())
    }

    /// Whether this transport refuses writes by construction
    /// (identify/backup sessions). The espflash read-only transport
    /// enforces this in `write_segment`/`hard_reset` (NL2-07).
    fn is_readonly(&self) -> bool {
        false
    }

    /// Stream flash data in bounded chunks with bounded retries for transient transport errors.
    /// Transports can override this to avoid buffering full 16 MB+ dumps in memory at once.
    fn read_region_chunked(
        &mut self,
        offset: u32,
        length: u32,
        chunk_size: u32,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), EspError>,
    ) -> Result<(), EspError> {
        read_region_chunked_inner(
            self,
            offset,
            length,
            chunk_size,
            None,
            FlashStage::Reading,
            on_chunk,
        )
    }

    /// Stream flash data in bounded chunks while polling `cancel` before reads, between retry
    /// sleeps, and before delivering each chunk so aborting stops promptly under transient errors.
    fn read_region_chunked_with_cancel(
        &mut self,
        offset: u32,
        length: u32,
        chunk_size: u32,
        cancel: &AtomicBool,
        stage: FlashStage,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), EspError>,
    ) -> Result<(), EspError> {
        read_region_chunked_inner(
            self,
            offset,
            length,
            chunk_size,
            Some(cancel),
            stage,
            on_chunk,
        )
    }
}

fn read_region_chunked_inner<T: FlashTransport + ?Sized>(
    transport: &mut T,
    offset: u32,
    length: u32,
    chunk_size: u32,
    cancel: Option<&AtomicBool>,
    stage: FlashStage,
    on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), EspError>,
) -> Result<(), EspError> {
    if chunk_size == 0 {
        return Err(EspError::InvalidBackupRequest(
            "read chunk_size must be greater than zero".to_string(),
        ));
    }
    let step = chunk_size;
    let mut remaining = length;
    let mut cursor = offset;
    while remaining > 0 {
        if let Some(flag) = cancel {
            check_cancel(flag, stage)?;
        }
        let take = remaining.min(step);
        let mut attempt: u8 = 0;
        let chunk = loop {
            if let Some(flag) = cancel {
                check_cancel(flag, stage)?;
            }
            match transport.read_region(cursor, take) {
                Ok(buf) => break buf,
                Err(ref err)
                    if attempt < READ_CHUNK_MAX_RETRIES && err.is_transient_transport() =>
                {
                    attempt += 1;
                    // NL2-12: a desynced session is not reused for
                    // backup/identify reads — reconnect + re-probe
                    // (identity-checked) before retrying. Verify
                    // reads stay in-session: reconnecting could reset
                    // into a possibly bad image.
                    if let Some(flag) = cancel {
                        check_cancel(flag, stage)?;
                    }
                    if stage != FlashStage::Verifying {
                        transport.reconnect()?;
                    }
                    let delay_ms = 10 * u64::from(attempt);
                    if let Some(flag) = cancel {
                        check_cancel(flag, stage)?;
                        // Poll cancel in short slices instead of sleeping through the full backoff.
                        let mut slept = 0u64;
                        while slept < delay_ms {
                            let step_ms = (delay_ms - slept).min(5);
                            thread::sleep(Duration::from_millis(step_ms));
                            slept += step_ms;
                            check_cancel(flag, stage)?;
                        }
                    } else {
                        thread::sleep(Duration::from_millis(delay_ms));
                    }
                }
                Err(err) => return Err(err),
            }
        };
        if chunk.len() != take as usize {
            return Err(EspError::Transport(format!(
                "short flash read at {cursor:#x}: expected {take} B, got {} B",
                chunk.len()
            )));
        }
        if let Some(flag) = cancel {
            check_cancel(flag, stage)?;
        }
        on_chunk(&chunk)?;
        cursor = cursor.checked_add(take).ok_or_else(|| {
            EspError::InvalidBackupRequest(format!(
                "flash read cursor overflow at {cursor:#x} + {take:#x}"
            ))
        })?;
        remaining -= take;
    }
    Ok(())
}

/// Next lower baud rate for read-only / pre-write fallback (NL2-06).
pub fn lower_baud(baud: BaudRate) -> Option<BaudRate> {
    match baud {
        BaudRate::B921600 => Some(BaudRate::B460800),
        BaudRate::B460800 => Some(BaudRate::B115200),
        BaudRate::B115200 => None,
    }
}

/// Connect + probe, retrying at successively lower baud rates when
/// sync/identify fails (NL2-06). Only ever called before any write:
/// once a mutating phase starts, the baud rate never changes.
/// Returns the probe and the baud rate that actually connected.
/// Note: espflash's `Flasher::connect` applies its own internal
/// per-command timeouts (3 s sync default); the `timeout` passed to
/// `connect` bounds serial-port open/read setup, not the whole sync.
pub fn connect_with_baud_fallback<T: FlashTransport>(
    transport: &mut T,
    port: &str,
    baud: BaudRate,
    cancel: &AtomicBool,
) -> Result<(ProbeInfo, BaudRate), EspError> {
    let mut current = baud;
    loop {
        check_cancel(cancel, FlashStage::Connecting)?;
        let attempt = (|| -> Result<ProbeInfo, EspError> {
            transport.connect(port, current, DEFAULT_SERIAL_TIMEOUT)?;
            check_cancel(cancel, FlashStage::Probing)?;
            transport.probe()
        })();
        match attempt {
            Ok(probe) => return Ok((probe, current)),
            Err(err) => {
                transport.disconnect();
                let is_fatal = err
                    .transport_kind()
                    .is_some_and(TransportErrorKind::is_fatal);
                match lower_baud(current) {
                    Some(next) if !matches!(err, EspError::Cancelled { .. }) && !is_fatal => {
                        log::warn!(
                            "connect/probe at {} baud failed ({err}); retrying at {} baud",
                            current.as_u32(),
                            next.as_u32()
                        );
                        current = next;
                    }
                    _ => return Err(err),
                }
            }
        }
    }
}

/// Partition-table sector size read during identification.
pub const PARTITION_TABLE_READ_BYTES: u32 = 0x1000;

/// Connect, probe and read the partition table without modifying the
/// device while polling `cancel` between transport calls. Partition-table
/// parse/read failures are reported in `DeviceIdentity::partition_error`
/// instead of failing identification, so a blank or corrupted table still
/// yields chip/flash/MAC identity.
pub fn identify_device_with_transport_cancellable<T: FlashTransport>(
    transport: &mut T,
    port: &str,
    baud: BaudRate,
    cancel: &AtomicBool,
) -> Result<DeviceIdentity, EspError> {
    let (probe, _effective_baud) = connect_with_baud_fallback(transport, port, baud, cancel)?;
    check_cancel(cancel, FlashStage::Reading)?;
    let (partitions, partition_error) =
        match transport.read_region(DEFAULT_PARTITION_TABLE_OFFSET, PARTITION_TABLE_READ_BYTES) {
            Ok(bytes) => {
                check_cancel(cancel, FlashStage::Reading)?;
                match parse_partition_entries_for_flash(&bytes, probe.flash_size_bytes) {
                    Ok(entries) => (entries, None),
                    Err(err) => (
                        Vec::new(),
                        Some(format!("partition table parse failed: {err}")),
                    ),
                }
            }
            Err(err) => (
                Vec::new(),
                Some(format!("partition table read failed: {err}")),
            ),
        };
    Ok(DeviceIdentity {
        probe,
        partitions,
        partition_error,
    })
}

/// Connect, probe and read the partition table without modifying the
/// device. Partition-table parse/read failures are reported in
/// `DeviceIdentity::partition_error` instead of failing identification,
/// so a blank or corrupted table still yields chip/flash/MAC identity.
pub fn identify_device_with_transport<T: FlashTransport>(
    transport: &mut T,
    port: &str,
    baud: BaudRate,
) -> Result<DeviceIdentity, EspError> {
    let cancel = AtomicBool::new(false);
    identify_device_with_transport_cancellable(transport, port, baud, &cancel)
}

/// Provide actionable recovery guidance when a flash attempt aborts or fails.
pub fn recovery_guidance(stage: FlashStage, mutating_started: bool) -> &'static str {
    if !mutating_started {
        return "No flash bytes were modified. Verify cable, port, and firmware image before retrying.";
    }
    match stage {
        FlashStage::Erasing | FlashStage::RepairingPartitions | FlashStage::Writing => {
            "Flash may be partially erased or written. Do NOT power off; keep the device in ROM download mode and re-flash, or restore your verified backup from the Backup tab (Restore backup)."
        }
        FlashStage::Reading => {
            "Flash dump was interrupted during read. Device flash was not modified; check the USB cable and retry backup."
        }
        FlashStage::Verifying => {
            "Write completed but read-back verification did not finish. Do NOT reset or power off; keep the device in ROM download mode and re-flash at 115200 baud with a short data-capable USB cable, or restore your verified backup from the Backup tab (Restore backup)."
        }
        FlashStage::Resetting => {
            "Firmware was written and verified, but automatic reset failed. Perform a manual hardware reset."
        }
        _ => "Inspect the error and retry in ROM download mode if the reader does not boot.",
    }
}

/// Validate an ESP-IDF `otadata` payload (two 4 KB sectors).
/// Delegates sector validation to `nuflash_core::image::validate_otadata_sectors`
/// so standalone and merged-image checks stay strictly consistent.
pub fn validate_otadata(data: &[u8]) -> Result<(), EspError> {
    if data.len() != ESP_OTADATA_SIZE_BYTES {
        return Err(EspError::InvalidPayload(format!(
            "otadata segment must be {} bytes, got {} bytes",
            ESP_OTADATA_SIZE_BYTES,
            data.len()
        )));
    }
    validate_otadata_sectors(data)
        .map_err(|err| EspError::InvalidPayload(format!("invalid otadata sector: {err}")))
}

/// Explicit segment kinds accepted by the guarded executor
/// (NL2-03). Classification is an allowlist over label + offset:
/// unknown labels, reserved-region offsets, and label/offset
/// mismatches are refused instead of skipping integrity checks.
/// Non-image payloads must declare themselves with a data label
/// (`data`, `data:<name>`, `nvs`, `storage`, `spiffs`, `littlefs`,
/// `fat`, `coredump`) and are then fit-checked against the
/// partition table like every other segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentKind {
    Bootloader,
    PartitionTable,
    Otadata,
    App,
    Merged,
    Data,
}

fn classify_segment(seg: &FlashSegment) -> Result<SegmentKind, EspError> {
    let label = seg.label.trim().to_ascii_lowercase();
    let reject = |why: &str| {
        EspError::InvalidPayload(format!(
            "segment '{}' @ {:#x}: {why}",
            seg.label, seg.offset
        ))
    };
    let is_data_label = label == "data"
        || label.starts_with("data:")
        || matches!(
            label.as_str(),
            "nvs" | "storage" | "spiffs" | "littlefs" | "fat" | "coredump"
        );
    match label.as_str() {
        "bootloader" => {
            if seg.offset != 0 {
                return Err(reject("bootloader must be at offset 0x0"));
            }
            Ok(SegmentKind::Bootloader)
        }
        "merged" | "full" => {
            if seg.offset != 0 {
                return Err(reject("merged image must be at offset 0x0"));
            }
            Ok(SegmentKind::Merged)
        }
        "partitions" | "partition_table" | "partition-table" => {
            if seg.offset != DEFAULT_PARTITION_TABLE_OFFSET {
                return Err(reject("partition table must be at offset 0x8000"));
            }
            Ok(SegmentKind::PartitionTable)
        }
        "otadata" => {
            if seg.offset != 0xE000 || seg.size_bytes != ESP_OTADATA_SIZE_BYTES as u32 {
                return Err(reject("otadata must be 0x2000 bytes at offset 0xe000"));
            }
            Ok(SegmentKind::Otadata)
        }
        "app0" | "app1" | "app" | "ota_0" | "ota_1" => {
            if seg.offset < 0x10000 || !seg.offset.is_multiple_of(0x10000) {
                return Err(reject(
                    "app segment must be at a 64 KiB-aligned offset >= 0x10000",
                ));
            }
            Ok(SegmentKind::App)
        }
        _ if is_data_label => {
            if seg.offset < 0x9000 {
                return Err(reject(
                    "data segment lands in the reserved bootloader/partition-table region",
                ));
            }
            Ok(SegmentKind::Data)
        }
        _ => Err(reject(
            "unknown segment kind; use bootloader/partitions/otadata/app0/app1/merged or an explicit data label",
        )),
    }
}

fn check_plan_header_fields(
    plan: &FlashPlan,
    header: &nuflash_core::image::EspImageHeader,
    label: &str,
) -> Result<(), EspError> {
    check_header_flash_size(header, plan.flash_size_bytes)?;
    if let Some(mode) = plan.flash_mode {
        let expected = match mode {
            FlashMode::Qio => 0,
            FlashMode::Qout => 1,
            FlashMode::Dio => 2,
            FlashMode::Dout => 3,
        };
        if header.flash_mode != expected {
            return Err(EspError::InvalidPayload(format!(
                "segment '{label}' header flash_mode {} does not match plan flash_mode {mode:?}",
                header.flash_mode
            )));
        }
    }
    if let Some(freq) = plan.flash_freq {
        let expected = match freq {
            FlashFreq::Mhz40 => 0,
            FlashFreq::Mhz80 => 0x0F,
        };
        if header.flash_size_freq & 0x0F != expected {
            return Err(EspError::InvalidPayload(format!(
                "segment '{label}' header flash freq code {:#x} does not match plan flash_freq {freq:?}",
                header.flash_size_freq & 0x0F
            )));
        }
    }
    Ok(())
}

/// Validate that `payloads` exactly cover `plan.segments`, match byte lengths safely,
/// and pass full ESP-IDF binary integrity, chip ID, header flash-size/mode/freq,
/// `otadata`, partition-table, and slot-boundary checks before touching flash.
/// Dispatch is an explicit kind allowlist (see [`SegmentKind`]): a mislabeled or
/// unknown-kind payload is refused, never skipped. When the plan carries its own
/// partition table, app/data segments are fit-checked against that table here
/// (including "no app slot" as an error); otherwise the executor fit-checks
/// against the table read from the device.
pub fn validate_flash_payloads(
    plan: &FlashPlan,
    payloads: &[(&FlashSegment, &[u8])],
) -> Result<(), EspError> {
    if payloads.is_empty() {
        return Err(EspError::InvalidPayload(
            "no firmware payloads supplied for flash plan".to_string(),
        ));
    }
    if payloads.len() != plan.segments.len() {
        return Err(EspError::InvalidPayload(format!(
            "payload count {} does not match plan segment count {}",
            payloads.len(),
            plan.segments.len()
        )));
    }
    if !plan.stub_enabled {
        return Err(EspError::Guardrail(
            "stub_enabled=false is not supported: the espflash RAM stub is required \
             for read-back verification and backup reads"
                .to_string(),
        ));
    }

    let mut matched = HashSet::with_capacity(plan.segments.len());
    let mut parsed_partitions: Option<(u32, Vec<PartitionEntry>)> = None;
    let mut bootloader_seg: Option<&FlashSegment> = None;
    let mut fit_segments: Vec<(SegmentKind, &FlashSegment, u32)> = Vec::new();

    for (seg, data) in payloads {
        let data_len = u32::try_from(data.len()).map_err(|_| {
            EspError::InvalidPayload(format!(
                "segment '{}' payload length {} exceeds u32 flash range",
                seg.label,
                data.len()
            ))
        })?;
        let Some(plan_idx) = plan.segments.iter().position(|p| p == *seg) else {
            return Err(EspError::InvalidPayload(format!(
                "payload segment '{}' @ {:#x} does not match any entry in plan",
                seg.label, seg.offset
            )));
        };
        if !matched.insert(plan_idx) {
            return Err(EspError::InvalidPayload(format!(
                "duplicate payload provided for segment '{}'",
                seg.label
            )));
        }
        if data_len != seg.size_bytes {
            return Err(EspError::InvalidPayload(format!(
                "segment '{}' byte length {} does not match planned size {}",
                seg.label, data_len, seg.size_bytes
            )));
        }

        match classify_segment(seg)? {
            SegmentKind::PartitionTable => {
                let entries = parse_partition_entries_for_flash(data, plan.flash_size_bytes)?;
                parsed_partitions = Some((seg.offset, entries));
            }
            SegmentKind::Otadata => validate_otadata(data)?,
            SegmentKind::Merged => {
                let header =
                    verify_merged_flash_image(data, plan.target_chip, plan.flash_size_bytes)?;
                check_plan_header_fields(plan, &header, &seg.label)?;
            }
            SegmentKind::Bootloader => {
                let header = verify_image_chip(data, plan.target_chip)?;
                verify_esp_image_integrity(data)?;
                check_plan_header_fields(plan, &header, &seg.label)?;
                bootloader_seg = Some(*seg);
            }
            SegmentKind::App => {
                let header = verify_image_chip(data, plan.target_chip)?;
                verify_esp_image_integrity(data)?;
                check_plan_header_fields(plan, &header, &seg.label)?;
                fit_segments.push((SegmentKind::App, *seg, data_len));
            }
            SegmentKind::Data => {
                fit_segments.push((SegmentKind::Data, *seg, data_len));
            }
        }
    }

    if let Some(boot) = bootloader_seg {
        let guard_offset = match &parsed_partitions {
            Some((table_offset, entries)) => {
                let min_entry_offset = entries
                    .iter()
                    .map(|e| e.offset)
                    .min()
                    .unwrap_or(DEFAULT_PARTITION_TABLE_OFFSET);
                DEFAULT_PARTITION_TABLE_OFFSET
                    .min(*table_offset)
                    .min(min_entry_offset)
            }
            None => DEFAULT_PARTITION_TABLE_OFFSET,
        };
        validate_bootloader_partition_guard(boot, guard_offset)?;
    }

    if let Some((_, entries)) = &parsed_partitions {
        for (kind, seg, len) in fit_segments {
            let matched_entry = entries.iter().find(|e| {
                e.offset == seg.offset
                    && match kind {
                        SegmentKind::App => e.part_type == ESP_PARTITION_TYPE_APP,
                        _ => e.part_type != ESP_PARTITION_TYPE_APP,
                    }
            });
            let Some(entry) = matched_entry else {
                return Err(EspError::InvalidPayload(format!(
                    "segment '{}' @ {:#x} does not match any compatible partition \
                     in the plan partition table",
                    seg.label, seg.offset
                )));
            };
            validate_app_slot_fit(&seg.label, len, entry.size)?;
        }
    }

    Ok(())
}

pub(crate) struct ProgressTracker {
    tx: Option<Sender<FlashEvent>>,
    last_stage: FlashStage,
    last_percent: u8,
    last_emit_at: Option<Instant>,
    mutating_started: bool,
    pub(crate) backup_target_replaced: bool,
}

impl ProgressTracker {
    pub(crate) fn new(tx: Option<Sender<FlashEvent>>) -> Self {
        Self {
            tx,
            last_stage: FlashStage::Idle,
            last_percent: 0,
            last_emit_at: None,
            mutating_started: false,
            backup_target_replaced: false,
        }
    }

    pub(crate) fn emit(
        &mut self,
        stage: FlashStage,
        progress_percent: u8,
        message: impl Into<String>,
    ) {
        let monotonic_pct = if stage == FlashStage::Idle {
            progress_percent
        } else {
            progress_percent.max(self.last_percent)
        };
        let is_stage_change = stage != self.last_stage;
        let is_terminal = matches!(
            stage,
            FlashStage::Done | FlashStage::Cancelled | FlashStage::Failed
        );
        let pct_advanced = monotonic_pct > self.last_percent;
        let now = Instant::now();
        let interval_elapsed = self
            .last_emit_at
            .is_none_or(|prev| now.duration_since(prev) >= PROGRESS_THROTTLE_INTERVAL);

        if !is_stage_change && !is_terminal && !pct_advanced && !interval_elapsed {
            return;
        }

        self.last_stage = stage;
        self.last_percent = monotonic_pct;
        self.last_emit_at = Some(now);
        let msg = message.into();
        log::info!("[{stage:?} {monotonic_pct}%] {msg}");
        if let Some(sender) = &self.tx {
            if sender
                .send(FlashEvent {
                    stage,
                    progress_percent: monotonic_pct,
                    message: msg,
                })
                .is_err()
            {
                log::warn!("progress channel receiver dropped; silencing further UI events");
                self.tx = None;
            }
        }
    }

    pub(crate) fn emit_error(&mut self, err: &EspError) {
        let stage = match err {
            EspError::Cancelled { .. } => FlashStage::Cancelled,
            _ => FlashStage::Failed,
        };
        let hint = if self.backup_target_replaced {
            "Local backup file was replaced before the manifest rename finished. Re-run backup or verify the .bin SHA-256 manually."
        } else {
            recovery_guidance(self.last_stage, self.mutating_started)
        };
        let msg = format!("{err} | {hint}");
        log::warn!("[{stage:?} {}%] {msg}", self.last_percent);
        if let Some(sender) = &self.tx {
            let _ = sender.send(FlashEvent {
                stage,
                progress_percent: self.last_percent,
                message: msg,
            });
        }
    }
}

pub(crate) fn check_cancel(cancel: &AtomicBool, stage: FlashStage) -> Result<(), EspError> {
    if cancel.load(Ordering::Acquire) {
        return Err(EspError::Cancelled { stage });
    }
    Ok(())
}

#[cfg(test)]
fn verify_segment_streaming<T: FlashTransport>(
    transport: &mut T,
    segment: &FlashSegment,
    expected: &[u8],
    cancel: &AtomicBool,
) -> Result<(), EspError> {
    verify_segment_streaming_with_progress(transport, segment, expected, cancel, &mut |_, _| {})
}

fn verify_segment_streaming_with_progress<T: FlashTransport>(
    transport: &mut T,
    segment: &FlashSegment,
    expected: &[u8],
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<(), EspError> {
    let expected_len = u32::try_from(expected.len()).map_err(|_| {
        EspError::InvalidPayload(format!(
            "segment '{}' length {} exceeds u32 flash range",
            segment.label,
            expected.len()
        ))
    })?;
    let mut cursor = 0usize;
    let total_u64 = expected.len() as u64;

    transport.read_region_chunked_with_cancel(
        segment.offset,
        expected_len,
        FLASH_STREAM_CHUNK_BYTES,
        cancel,
        FlashStage::Verifying,
        &mut |chunk| {
            check_cancel(cancel, FlashStage::Verifying)?;
            let end =
                cursor
                    .checked_add(chunk.len())
                    .ok_or_else(|| EspError::VerificationFailed {
                        label: segment.label.clone(),
                    })?;
            // Exact byte-for-byte comparison guarantees hash equivalence without re-hashing
            // the entire expected buffer a second time after streaming completes.
            if end > expected.len() || &expected[cursor..end] != chunk {
                return Err(EspError::VerificationFailed {
                    label: segment.label.clone(),
                });
            }
            cursor = end;
            on_progress(cursor as u64, total_u64);
            Ok(())
        },
    )?;

    if cursor != expected.len() {
        return Err(EspError::VerificationFailed {
            label: segment.label.clone(),
        });
    }
    Ok(())
}

/// Fit-check every app/data segment against a partition table
/// (NL2-03): the plan's own table when the plan carries one,
/// otherwise the table read from the device. There is no early
/// return that skips the check, and a table without a matching
/// slot is a refusal. Merged/bootloader/partition-table/otadata
/// segments use canonical offsets already validated by
/// [`validate_flash_payloads`]; a merged image carries and
/// validates its own complete table.
fn validate_partition_fit<T: FlashTransport>(
    transport: &mut T,
    plan: &FlashPlan,
    payloads: &[SegmentPayload<'_>],
    probe: &ProbeInfo,
) -> Result<(), EspError> {
    let mut check_payloads: Vec<(SegmentKind, &SegmentPayload<'_>)> = Vec::new();
    let mut plan_table: Option<Vec<PartitionEntry>> = None;
    for payload in payloads {
        let kind = classify_segment(payload.segment)?;
        match kind {
            SegmentKind::App | SegmentKind::Data => {
                check_payloads.push((kind, payload));
            }
            SegmentKind::PartitionTable => {
                plan_table = Some(parse_partition_entries_for_flash(
                    payload.data,
                    probe.flash_size_bytes,
                )?);
            }
            _ => {}
        }
    }
    let _ = plan;
    if check_payloads.is_empty() {
        return Ok(());
    }
    let entries = match plan_table {
        Some(entries) => entries,
        None => {
            let bytes = transport
                .read_region(
                    DEFAULT_PARTITION_TABLE_OFFSET,
                    ESP_PARTITION_TABLE_SIZE as u32,
                )
                .map_err(|err| {
                    EspError::Guardrail(format!(
                        "cannot read the device partition table to verify segment fit: {err}"
                    ))
                })?;
            parse_partition_entries_for_flash(&bytes, probe.flash_size_bytes).map_err(|err| {
                EspError::Guardrail(format!(
                    "device partition table is unreadable ({err}); refusing to write segments \
                     without a verified partition layout"
                ))
            })?
        }
    };
    for (kind, payload) in check_payloads {
        let seg = payload.segment;
        let matched = entries.iter().find(|e| {
            e.offset == seg.offset
                && match kind {
                    SegmentKind::App => e.part_type == ESP_PARTITION_TYPE_APP,
                    _ => e.part_type != ESP_PARTITION_TYPE_APP,
                }
        });
        let Some(entry) = matched else {
            return Err(EspError::Guardrail(format!(
                "segment '{}' @ {:#x} does not match any compatible partition; \
                 refusing to write outside the partition layout",
                seg.label, seg.offset
            )));
        };
        if seg.size_bytes > entry.size {
            return Err(EspError::Guardrail(format!(
                "segment '{}' ({} B) does not fit partition '{}' ({} B @ {:#x})",
                seg.label, seg.size_bytes, entry.label, entry.size, entry.offset
            )));
        }
    }
    Ok(())
}

/// Write segments in sector-aligned chunks, polling cancel between
/// chunks and logging the computed timeout budget per chunk
/// (espflash enforces its own per-command timeouts; the budget is
/// an expectation check, not a hard abort — see NL2-06).
#[allow(clippy::too_many_arguments)]
fn write_segments_chunked<T: FlashTransport>(
    transport: &mut T,
    ordered_payloads: &[(&FlashSegment, &[u8])],
    baud: BaudRate,
    total_bytes: u64,
    tracker: &mut ProgressTracker,
    cancel: &AtomicBool,
) -> Result<(), EspError> {
    let mut written_bytes = 0u64;
    for (segment, data) in ordered_payloads {
        let mut offset_in_seg = 0usize;
        while offset_in_seg < data.len() {
            check_cancel(cancel, FlashStage::Writing)?;
            let take = FLASH_WRITE_CHUNK_BYTES.min(data.len() - offset_in_seg);
            let chunk = &data[offset_in_seg..offset_in_seg + take];
            let offset_delta = u32::try_from(offset_in_seg).map_err(|_| {
                EspError::LengthOverflow {
                    actual: offset_in_seg,
                }
            })?;
            let chunk_offset = segment
                .offset
                .checked_add(offset_delta)
                .ok_or_else(|| EspError::InvalidPayload("segment offset overflow".to_string()))?;
            let take_u32 = u32::try_from(take).map_err(|_| EspError::LengthOverflow {
                actual: take,
            })?;
            let chunk_segment = FlashSegment {
                label: segment.label.clone(),
                offset: chunk_offset,
                size_bytes: take_u32,
                filename: segment.filename.clone(),
            };
            let write_pct = 40 + ((written_bytes.saturating_mul(30)) / total_bytes) as u8;
            tracker.emit(
                FlashStage::Writing,
                write_pct.min(70),
                format!(
                    "Writing {} ({} / {} B) @ {:#x} — do not unplug or close Nuflash",
                    segment.filename, written_bytes, total_bytes, chunk_segment.offset
                ),
            );
            tracker.mutating_started = true;
            let write_timeout = compute_segment_write_timeout(take, baud);
            let started = Instant::now();
            transport.write_segment_with_timeout(&chunk_segment, chunk, write_timeout)?;
            if started.elapsed() > write_timeout {
                log::warn!(
                    "write chunk @ {:#x} took {:?}, over the computed budget {:?}",
                    chunk_segment.offset,
                    started.elapsed(),
                    write_timeout
                );
            }
            written_bytes = written_bytes.saturating_add(take as u64);
            offset_in_seg += take;
            let done_pct = 40 + ((written_bytes.saturating_mul(30)) / total_bytes) as u8;
            tracker.emit(
                FlashStage::Writing,
                done_pct.min(70),
                format!(
                    "Wrote {} ({} / {} B)",
                    segment.filename, written_bytes, total_bytes
                ),
            );
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn execute_flash_inner<T: FlashTransport>(
    transport: &mut T,
    port: &str,
    plan: &FlashPlan,
    payloads: &[SegmentPayload<'_>],
    backup: Option<&BackupProof>,
    expected_device_id: Option<&str>,
    tracker: &mut ProgressTracker,
    cancel: &AtomicBool,
) -> Result<(), EspError> {
    validate_flash_plan(plan)?;

    // Phase guardrails, enforced here in code rather than only in the
    // UI: full erase and partition repair stay refused in this phase,
    // read-back verification is mandatory, and a mutating flash needs
    // proof of a full backup (validated against the probed device and
    // re-hashed below, before any write).
    if plan.erase_before_write || plan.repair_partitions {
        return Err(EspError::Guardrail(
            "full erase and partition repair are not enabled in this phase; \
             flash writes erase only the sectors they overwrite"
                .to_string(),
        ));
    }
    if !plan.verify_only && !plan.verify_after_write {
        return Err(EspError::Guardrail(
            "verify-after-write is mandatory and cannot be disabled".to_string(),
        ));
    }
    check_cancel(cancel, FlashStage::Idle)?;

    let plain_payloads: Vec<(&FlashSegment, &[u8])> =
        payloads.iter().map(|p| (p.segment, p.data)).collect();
    validate_flash_payloads(plan, &plain_payloads)?;

    if !plan.verify_only && backup.is_none() {
        return Err(EspError::Guardrail(
            "no full backup proof supplied; run a full backup of this device first \
             (or select an existing verified full backup) before flashing"
                .to_string(),
        ));
    }

    for payload in payloads {
        check_cancel(cancel, FlashStage::Idle)?;
        if let Some(expected) = payload.expected_sha256 {
            let actual = sha256_hex(payload.data);
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(EspError::Guardrail(format!(
                    "segment '{}' SHA-256 {actual} does not match expected {expected}; \
                     refusing to flash a corrupt or substituted image",
                    payload.segment.label
                )));
            }
        }
    }

    check_cancel(cancel, FlashStage::Connecting)?;
    tracker.emit(
        FlashStage::Connecting,
        5,
        format!("Opening {port} at {} baud", plan.baud_rate.as_u32()),
    );
    let (probe, effective_baud) =
        connect_with_baud_fallback(transport, port, plan.baud_rate, cancel)?;
    tracker.emit(
        FlashStage::Probing,
        15,
        format!(
            "Probed {} at {} baud",
            probe.chip.as_str(),
            effective_baud.as_u32()
        ),
    );
    validate_security_for_write(&probe)?;
    if probe.chip != plan.target_chip || probe.flash_size_bytes != plan.flash_size_bytes {
        return Err(EspError::HardwareMismatch {
            probed_chip: probe.chip.as_str().to_string(),
            probed_flash: probe.flash_size_bytes,
            expected_chip: plan.target_chip.as_str().to_string(),
            expected_flash: plan.flash_size_bytes,
        });
    }

    if !plan.verify_only {
        // Backup proof is checked against the device identified in this
        // session (chip + flash size) and the file is re-hashed now.
        let required_backup = backup.ok_or_else(|| {
            EspError::Guardrail(
                "no full backup proof supplied; run a full backup of this device first \
                 (or select an existing verified full backup) before flashing"
                    .to_string(),
            )
        })?;
        required_backup.validate_for_device(&probe, expected_device_id)?;
        validate_partition_fit(transport, plan, payloads, &probe)?;
    }

    // Sort canonically by ascending flash offset for deterministic write & verify order.
    let mut ordered_payloads: Vec<(&FlashSegment, &[u8])> = plain_payloads;
    ordered_payloads.sort_by_key(|(seg, _)| seg.offset);
    let total_bytes: u64 = ordered_payloads
        .iter()
        .fold(0u64, |acc, (_, data)| acc.saturating_add(data.len() as u64))
        .max(1);

    if !plan.verify_only {
        write_segments_chunked(
            transport,
            &ordered_payloads,
            effective_baud,
            total_bytes,
            tracker,
            cancel,
        )?;
    }

    if plan.verify_after_write || plan.verify_only {
        let verify_start = if plan.verify_only { 20u64 } else { 75u64 };
        let verify_span = if plan.verify_only { 74u64 } else { 19u64 };
        let mut verified_before = 0u64;
        for (segment, data) in &ordered_payloads {
            let base_pct =
                verify_start + ((verified_before.saturating_mul(verify_span)) / total_bytes);
            // Record stage entry before the cancel check so cancelling at
            // the verify boundary preserves achieved progress (75% after a
            // write) instead of reporting the last write-start percentage.
            // The check still runs before any read-back.
            tracker.emit(
                FlashStage::Verifying,
                (base_pct as u8).min(94),
                format!("Verifying {} @ {:#x}", segment.filename, segment.offset),
            );
            check_cancel(cancel, FlashStage::Verifying)?;
            let seg_len = data.len() as u64;
            verify_segment_streaming_with_progress(
                transport,
                segment,
                data,
                cancel,
                &mut |done_in_seg, _seg_total| {
                    let overall = verified_before.saturating_add(done_in_seg);
                    let pct = verify_start + ((overall.saturating_mul(verify_span)) / total_bytes);
                    tracker.emit(
                        FlashStage::Verifying,
                        (pct as u8).min(94),
                        format!(
                            "Verifying {} ({done_in_seg} / {seg_len} B)",
                            segment.filename
                        ),
                    );
                },
            )?;
            verified_before = verified_before.saturating_add(seg_len);
        }
    }

    if !plan.verify_only {
        check_cancel(cancel, FlashStage::Resetting)?;
        tracker.emit(FlashStage::Resetting, 95, "Resetting reader");
        transport.hard_reset()?;
        tracker.emit(FlashStage::Done, 100, "Flash complete");
    } else {
        tracker.emit(FlashStage::Done, 100, "Verification complete");
    }
    Ok(())
}

/// Guarded flashing state machine (RS-02 phase 2).
///
/// Always validates the plan, payloads, binary headers, expected
/// segment hashes and the probed hardware before writing a single
/// byte. A mutating flash additionally requires `backup` proof of a
/// full-flash backup of the identified device, re-hashed immediately
/// before writing; full erase / partition repair plans are refused in
/// this phase, and read-back verification is mandatory. `verify_only`
/// plans are read-only and need no backup proof. Writes are chunked
/// (256 KiB) so cancellation takes effect between chunks; a
/// cancelled write still leaves a partial image and the recovery
/// guidance says so. Connect/probe retries at lower baud rates
/// before any write (NL2-06); secured devices are refused (NL2-09).
#[allow(clippy::too_many_arguments)]
pub fn execute_flash_guarded<T: FlashTransport>(
    transport: &mut T,
    port: &str,
    plan: &FlashPlan,
    payloads: &[SegmentPayload<'_>],
    backup: Option<&BackupProof>,
    progress_tx: Option<Sender<FlashEvent>>,
    cancel: &AtomicBool,
) -> Result<(), EspError> {
    execute_flash_guarded_for_device(
        transport,
        port,
        plan,
        payloads,
        backup,
        None,
        progress_tx,
        cancel,
    )
}

/// Like [`execute_flash_guarded`], additionally binding the backup
/// proof to the selected reader profile id (NL2-04).
#[allow(clippy::too_many_arguments)]
pub fn execute_flash_guarded_for_device<T: FlashTransport>(
    transport: &mut T,
    port: &str,
    plan: &FlashPlan,
    payloads: &[SegmentPayload<'_>],
    backup: Option<&BackupProof>,
    expected_device_id: Option<&str>,
    progress_tx: Option<Sender<FlashEvent>>,
    cancel: &AtomicBool,
) -> Result<(), EspError> {
    let mut tracker = ProgressTracker::new(progress_tx);
    let res = execute_flash_inner(
        transport,
        port,
        plan,
        payloads,
        backup,
        expected_device_id,
        &mut tracker,
        cancel,
    );
    if let Err(ref err) = res {
        tracker.emit_error(err);
    }
    res
}

/// Guarded in-app restore of a verified full backup (NL2-01).
///
/// The backup proof is validated against the probed device exactly
/// like a flash (chip, flash size, MAC binding, reader profile,
/// re-hash), the file bytes are re-hashed after reading so a swap
/// between validation and read is refused, secured devices are
/// refused, and the full image is written at `0x0` in 256 KiB
/// chunks with mandatory read-back verification and reset. No
/// second backup is required: restore is the recovery path, and
/// the device state being overwritten may already be broken. The
/// backup bytes are restored verbatim, so a backup of a blank or
/// corrupt flash restores that state — completeness validation
/// (NL2-02) applies to firmware images, not to recovery dumps.
/// Not yet hardware-verified.
#[allow(clippy::too_many_arguments)]
pub fn execute_restore_guarded<T: FlashTransport>(
    transport: &mut T,
    port: &str,
    baud: BaudRate,
    proof: &BackupProof,
    expected_device_id: Option<&str>,
    progress_tx: Option<Sender<FlashEvent>>,
    cancel: &AtomicBool,
) -> Result<(), EspError> {
    let mut tracker = ProgressTracker::new(progress_tx);
    let res = execute_restore_inner(
        transport,
        port,
        baud,
        proof,
        expected_device_id,
        &mut tracker,
        cancel,
    );
    if let Err(ref err) = res {
        tracker.emit_error(err);
    }
    res
}

#[allow(clippy::too_many_arguments)]
fn execute_restore_inner<T: FlashTransport>(
    transport: &mut T,
    port: &str,
    baud: BaudRate,
    proof: &BackupProof,
    expected_device_id: Option<&str>,
    tracker: &mut ProgressTracker,
    cancel: &AtomicBool,
) -> Result<(), EspError> {
    check_cancel(cancel, FlashStage::Idle)?;
    let manifest = &proof.manifest;
    if manifest.start_offset != 0 {
        return Err(EspError::Guardrail(format!(
            "restore requires a full-flash backup from offset 0x0, got {:#x}",
            manifest.start_offset
        )));
    }
    // Cap restore buffer to the largest ESP-IDF flash size (64 MiB) and check
    // actual file length before pre-allocating so a crafted manifest cannot
    // trigger an OOM abort via Vec::with_capacity(u32::MAX) (AUD-02).
    const MAX_RESTORE_FLASH_BYTES: u64 = 64 * 1024 * 1024;
    if manifest.length_bytes == 0 || manifest.length_bytes > MAX_RESTORE_FLASH_BYTES {
        return Err(EspError::Guardrail(format!(
            "backup length {} B is outside supported restore bounds (1..={MAX_RESTORE_FLASH_BYTES} B)",
            manifest.length_bytes
        )));
    }
    let length = u32::try_from(manifest.length_bytes)
        .map_err(|_| EspError::Guardrail("backup length exceeds u32 flash range".to_string()))?;
    // Bounded read: stat first, verify length matches manifest, then read at most length + 1.
    let bytes = {
        use std::io::Read as _;
        let file = std::fs::File::open(&proof.path)?;
        let meta_len = file.metadata()?.len();
        if meta_len != manifest.length_bytes {
            return Err(EspError::Guardrail(format!(
                "backup file {} is {} B, manifest says {} B; refusing to restore",
                proof.path.display(),
                meta_len,
                length
            )));
        }
        let alloc_len = usize::try_from(meta_len)
            .map_err(|_| EspError::Guardrail("backup length exceeds addressable memory".to_string()))?;
        let mut buf = Vec::with_capacity(alloc_len);
        file.take(manifest.length_bytes.saturating_add(1))
            .read_to_end(&mut buf)?;
        buf
    };
    if u64::try_from(bytes.len()).ok() != Some(manifest.length_bytes) {
        return Err(EspError::Guardrail(format!(
            "backup file {} is {} B, manifest says {} B; refusing to restore",
            proof.path.display(),
            bytes.len(),
            length
        )));
    }
    let actual_sha = sha256_hex(&bytes);
    if !actual_sha.eq_ignore_ascii_case(&manifest.sha256) {
        return Err(EspError::Guardrail(format!(
            "backup file SHA-256 {actual_sha} does not match manifest {}; \
             refusing to restore a corrupt or substituted backup",
            manifest.sha256
        )));
    }

    tracker.emit(
        FlashStage::Connecting,
        5,
        format!("Opening {port} at {} baud for restore", baud.as_u32()),
    );
    let (probe, effective_baud) = connect_with_baud_fallback(transport, port, baud, cancel)?;
    tracker.emit(
        FlashStage::Probing,
        15,
        format!(
            "Probed {} at {} baud",
            probe.chip.as_str(),
            effective_baud.as_u32()
        ),
    );
    validate_security_for_write(&probe)?;
    if probe.flash_size_bytes != length {
        return Err(EspError::Guardrail(format!(
            "backup length {length} B does not equal probed flash size {} B; \
             refusing to restore",
            probe.flash_size_bytes
        )));
    }
    // Bytes were already boundedly read and SHA-256 verified above (AUD-08).
    proof.validate_metadata_for_device(&probe, expected_device_id)?;

    let segment = FlashSegment {
        label: "merged".to_string(),
        offset: 0,
        size_bytes: length,
        filename: proof
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "backup.bin".to_string()),
    };
    let total = u64::from(length).max(1);
    write_segments_chunked(
        transport,
        &[(&segment, bytes.as_slice())],
        effective_baud,
        total,
        tracker,
        cancel,
    )?;

    tracker.emit(FlashStage::Verifying, 75, "Verifying restored backup @ 0x0");
    check_cancel(cancel, FlashStage::Verifying)?;
    verify_segment_streaming_with_progress(transport, &segment, &bytes, cancel, &mut |done, _| {
        let pct = 75 + ((done.saturating_mul(19)) / total) as u8;
        tracker.emit(
            FlashStage::Verifying,
            pct.min(94),
            format!("Verifying restored backup ({done} / {total} B)"),
        );
    })?;

    check_cancel(cancel, FlashStage::Resetting)?;
    tracker.emit(FlashStage::Resetting, 95, "Resetting reader");
    transport.hard_reset()?;
    tracker.emit(FlashStage::Done, 100, "Restore complete");
    Ok(())
}

/// Spawn a non-blocking worker thread running `execute_flash_guarded`
/// while preserving achieved stage progress percentage on error or
/// cancellation.
#[allow(clippy::too_many_arguments)]
pub fn spawn_flash_worker<T: FlashTransport + 'static>(
    mut transport: T,
    port: String,
    plan: FlashPlan,
    owned_payloads: Vec<(FlashSegment, Vec<u8>, Option<String>)>,
    backup: Option<BackupProof>,
    progress_tx: Sender<FlashEvent>,
    cancel: Arc<AtomicBool>,
) -> JoinHandle<Result<(), EspError>> {
    thread::spawn(move || {
        let refs: Vec<SegmentPayload<'_>> = owned_payloads
            .iter()
            .map(|(seg, bytes, hash)| SegmentPayload {
                segment: seg,
                data: bytes.as_slice(),
                expected_sha256: hash.as_deref(),
            })
            .collect();
        execute_flash_guarded(
            &mut transport,
            &port,
            &plan,
            &refs,
            backup.as_ref(),
            Some(progress_tx),
            &cancel,
        )
    })
}

/// Bounded ring buffer for a future UART crash-log monitor.
/// Retained library API (NL2-16): no UART monitor exists in the app
/// yet and docs must not claim one.
#[derive(Debug, Clone)]
pub struct UartRingBuffer {
    capacity: usize,
    lines: VecDeque<String>,
}

impl UartRingBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            lines: VecDeque::with_capacity(capacity.max(1)),
        }
    }

    pub fn push_line(&mut self, line: impl Into<String>) {
        if self.lines.len() >= self.capacity {
            self.lines.pop_front();
        }
        let mut owned = line.into();
        if owned.len() > MAX_UART_LINE_BYTES {
            let mut cutoff = MAX_UART_LINE_BYTES;
            while cutoff > 0 && !owned.is_char_boundary(cutoff) {
                cutoff -= 1;
            }
            owned.truncate(cutoff);
            owned.push_str("...[truncated]");
        }
        self.lines.push_back(owned);
    }

    pub fn lines(&self) -> &VecDeque<String> {
        &self.lines
    }

    pub fn clear(&mut self) {
        self.lines.clear();
    }
}

#[cfg(test)]
#[path = "../../../tests/nuflash_esp_lib.rs"]
mod tests;
