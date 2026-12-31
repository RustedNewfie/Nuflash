//! Serial transport, ESP32 chip probing, state-machine flashing, atomic streaming backup,
//! UART crash-log ring buffer, and partition repair.
//!
//! Aligns with `crosspoint-reader/xteink-flasher`, `crosspoint-reader/crosspoint-tools`,
//! `uxjulia/inky-self-hosted`, and `crosspointreader.com/debug`.

use nuflash_core::image::{
    parse_partition_entries_for_flash, validate_otadata_sectors, verify_esp_image_integrity,
    verify_image_chip, verify_merged_flash_image, ImageParseError, PartitionEntry, ESP_IMAGE_MAGIC,
    ESP_PARTITION_TABLE_SIZE, ESP_PARTITION_TYPE_APP,
};
use nuflash_core::{
    sha256_hex, validate_app_slot_fit, validate_bootloader_partition_guard, validate_flash_plan,
    BaudRate, ChipFamily, FlashPlan, FlashSegment, ValidationError, DEFAULT_PARTITION_TABLE_OFFSET,
    FLASH_SECTOR_SIZE,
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

#[cfg(any(test, feature = "espflash-backend"))]
pub(crate) use backup::TempFileGuard;
#[cfg(test)]
pub(crate) use backup::{manifest_path_for, manifest_to_json};

/// Default serial read/write timeout for ROM bootloader operations.
pub const DEFAULT_SERIAL_TIMEOUT: Duration = Duration::from_secs(5);

/// Maximum per-segment write timeout for large 6 MB+ firmware images.
pub const MAX_WRITE_TIMEOUT: Duration = Duration::from_secs(30);

/// Chunk size used when streaming backups and read-back verification (64 KB).
pub const FLASH_STREAM_CHUNK_BYTES: u32 = 64 * 1024;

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
    Erasing,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeInfo {
    pub chip: ChipFamily,
    pub flash_size_bytes: u32,
    /// JEDEC flash ID; `0` when the transport cannot report it (espflash
    /// autodetects flash size without exposing the raw ID).
    pub jedec_id: u32,
    pub mac_address: Option<String>,
    pub chip_revision: Option<(u32, u32)>,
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
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("Backup length {actual} exceeds supported u32 flash range")]
    LengthOverflow { actual: usize },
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

fn is_fatal_transport_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("permission denied")
        || lower.contains("no such device")
        || lower.contains("device not found")
        || lower.contains("disconnected")
        || lower.contains("unplugged")
        || lower.contains("broken pipe")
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
                Err(EspError::Transport(ref msg))
                    if attempt < READ_CHUNK_MAX_RETRIES && !is_fatal_transport_error(msg) =>
                {
                    attempt += 1;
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
    check_cancel(cancel, FlashStage::Connecting)?;
    transport.connect(port, baud, DEFAULT_SERIAL_TIMEOUT)?;
    check_cancel(cancel, FlashStage::Probing)?;
    let probe = transport.probe()?;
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
            "Flash may be partially erased or written. Do NOT power off; keep the device in ROM download mode and re-flash or restore your verified backup."
        }
        FlashStage::Reading => {
            "Flash dump was interrupted during read. Device flash was not modified; check the USB cable and retry backup."
        }
        FlashStage::Verifying => {
            "Write completed but read-back verification did not finish. Do NOT reset or power off; keep the device in ROM download mode and re-flash at 115200 baud with a short data-capable USB cable, or restore your verified backup."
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

/// Validate that `payloads` exactly cover `plan.segments`, match byte lengths safely,
/// and pass full ESP-IDF binary integrity, chip ID, `otadata`, partition-table, and
/// slot-boundary checks before touching flash. Dispatch uses both segment labels and
/// canonical flash offsets/magic bytes so mislabeled payloads cannot bypass checks.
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

    let mut matched = HashSet::with_capacity(plan.segments.len());
    let mut parsed_partitions: Option<(u32, Vec<PartitionEntry>)> = None;
    let mut bootloader_seg: Option<&FlashSegment> = None;
    let mut app_segments: Vec<(&FlashSegment, u32)> = Vec::new();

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

        let label = seg.label.to_ascii_lowercase();
        let is_partitions = label == "partitions" || seg.offset == DEFAULT_PARTITION_TABLE_OFFSET;
        let is_otadata = label == "otadata"
            || (seg.offset == 0xE000 && data_len == ESP_OTADATA_SIZE_BYTES as u32);
        let is_bootloader_label = label == "bootloader";
        let is_merged = label == "merged"
            || label == "full"
            || (!is_bootloader_label
                && seg.offset == 0
                && data_len > DEFAULT_PARTITION_TABLE_OFFSET);
        let is_app_magic = !data.is_empty() && data[0] == ESP_IMAGE_MAGIC;

        if is_partitions {
            let entries = parse_partition_entries_for_flash(data, plan.flash_size_bytes)?;
            parsed_partitions = Some((seg.offset, entries));
        } else if is_otadata {
            validate_otadata(data)?;
        } else if is_merged {
            verify_merged_flash_image(data, plan.target_chip, plan.flash_size_bytes)?;
        } else if is_bootloader_label
            || matches!(label.as_str(), "app0" | "app1")
            || (seg.offset == 0 && is_app_magic)
            || (seg.offset >= 0x10000 && is_app_magic)
        {
            verify_image_chip(data, plan.target_chip)?;
            verify_esp_image_integrity(data)?;
            if is_bootloader_label || seg.offset == 0 {
                bootloader_seg = Some(*seg);
            } else {
                app_segments.push((*seg, data_len));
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
        let has_app_slots = entries
            .iter()
            .any(|e| e.part_type == ESP_PARTITION_TYPE_APP);
        for (app_seg, app_len) in app_segments {
            if let Some(slot) = entries
                .iter()
                .find(|e| e.part_type == ESP_PARTITION_TYPE_APP && e.offset == app_seg.offset)
            {
                validate_app_slot_fit(&app_seg.label, app_len, slot.size)?;
            } else if has_app_slots {
                return Err(EspError::InvalidPayload(format!(
                    "app segment '{}' @ {:#x} does not match any app partition offset",
                    app_seg.label, app_seg.offset
                )));
            }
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

/// Refuse segment writes at `>= 0x8C00` (between the partition table and `app0`,
/// excluding standard `0xE000` `otadata`) or `>= 0x10000` that do not match and
/// fit inside an entry of the partition table currently on the device. Merged (`0x0`),
/// bootloader, partition-table (`0x8000`) and `otadata` (`0xE000`) segments use
/// canonical offsets already bounds-checked by plan/payload validation; when the
/// plan itself carries a new partition table, payload validation has already
/// checked app segments against that table.
fn validate_partition_fit<T: FlashTransport>(
    transport: &mut T,
    plan: &FlashPlan,
    payloads: &[SegmentPayload<'_>],
    probe: &ProbeInfo,
) -> Result<(), EspError> {
    let pt_end = DEFAULT_PARTITION_TABLE_OFFSET.saturating_add(ESP_PARTITION_TABLE_SIZE as u32);
    let check_payloads: Vec<&SegmentPayload<'_>> = payloads
        .iter()
        .filter(|p| {
            let seg = p.segment;
            if seg.offset >= 0x10000 {
                return true;
            }
            if seg.offset >= pt_end {
                let is_canonical_otadata =
                    seg.offset == 0xE000 && seg.size_bytes == ESP_OTADATA_SIZE_BYTES as u32;
                return !is_canonical_otadata;
            }
            false
        })
        .collect();
    if check_payloads.is_empty()
        || plan
            .segments
            .iter()
            .any(|seg| seg.offset == DEFAULT_PARTITION_TABLE_OFFSET)
    {
        return Ok(());
    }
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
    let entries =
        parse_partition_entries_for_flash(&bytes, probe.flash_size_bytes).map_err(|err| {
            EspError::Guardrail(format!(
                "device partition table is unreadable ({err}); refusing to write segments \
                 without a verified partition layout"
            ))
        })?;
    for payload in check_payloads {
        let seg = payload.segment;
        if seg.offset < 0x9000 {
            return Err(EspError::Guardrail(format!(
                "segment '{}' @ {:#x} lands in reserved partition-table tail 0x8c00..0x9000; \
                 refusing to overwrite partition metadata",
                seg.label, seg.offset
            )));
        }
        let matched = if seg.offset >= 0x10000 {
            entries
                .iter()
                .find(|e| e.part_type == ESP_PARTITION_TYPE_APP && e.offset == seg.offset)
        } else {
            entries.iter().find(|e| e.offset == seg.offset)
        };
        let Some(entry) = matched else {
            return Err(EspError::Guardrail(format!(
                "segment '{}' @ {:#x} does not match any compatible partition on the device; \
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

fn execute_flash_inner<T: FlashTransport>(
    transport: &mut T,
    port: &str,
    plan: &FlashPlan,
    payloads: &[SegmentPayload<'_>],
    backup: Option<&BackupProof>,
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
    transport.connect(port, plan.baud_rate, DEFAULT_SERIAL_TIMEOUT)?;

    check_cancel(cancel, FlashStage::Probing)?;
    tracker.emit(
        FlashStage::Probing,
        15,
        "Probing ESP32 chip & JEDEC flash ID",
    );
    let probe = transport.probe()?;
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
        backup
            .expect("backup presence checked before connecting")
            .validate_for(&probe)?;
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
        let mut written_bytes = 0u64;
        for (segment, data) in &ordered_payloads {
            check_cancel(cancel, FlashStage::Writing)?;
            let write_pct = 40 + ((written_bytes.saturating_mul(30)) / total_bytes) as u8;
            tracker.emit(
                FlashStage::Writing,
                write_pct.min(70),
                format!(
                    "Writing {} ({} B) @ {:#x}",
                    segment.filename,
                    data.len(),
                    segment.offset
                ),
            );
            tracker.mutating_started = true;
            let write_timeout = compute_segment_write_timeout(data.len(), plan.baud_rate);
            transport.write_segment_with_timeout(segment, data, write_timeout)?;
            written_bytes = written_bytes.saturating_add(data.len() as u64);
            // Record achieved byte progress, not just segment starts, so a
            // cancellation after the write preserves where it actually got to.
            let done_pct = 40 + ((written_bytes.saturating_mul(30)) / total_bytes) as u8;
            tracker.emit(
                FlashStage::Writing,
                done_pct.min(70),
                format!(
                    "Wrote {} ({} B) @ {:#x}",
                    segment.filename,
                    data.len(),
                    segment.offset
                ),
            );
        }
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
/// plans are read-only and need no backup proof. Cancellation is
/// honoured between segments and during verification; a single
/// segment write is one blocking espflash call, so cancelling during
/// it takes effect at the next segment/verify boundary and the
/// recovery guidance warns the device may be incomplete.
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
    let mut tracker = ProgressTracker::new(progress_tx);
    let res = execute_flash_inner(
        transport,
        port,
        plan,
        payloads,
        backup,
        &mut tracker,
        cancel,
    );
    if let Err(ref err) = res {
        tracker.emit_error(err);
    }
    res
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

/// Bounded ring buffer capturing live UART crash logs (115200 baud) without unbounded RAM growth.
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
mod tests {
    use super::*;
    use chrono::Utc;
    use nuflash_core::image::{
        esp_rom_crc32_le, ESP_IMAGE_HEADER_LEN, ESP_IMAGE_MAGIC, ESP_PARTITION_MAGIC,
    };
    use nuflash_core::{sha256_reader, BackupManifest, APP_VERSION};
    use std::fs::{self, File};
    use std::path::PathBuf;
    use std::sync::mpsc;

    fn make_valid_esp_image(chip: ChipFamily, total_len: usize) -> Vec<u8> {
        assert!(total_len >= 48);
        let mut buf = vec![0xFFu8; total_len];
        buf[0..ESP_IMAGE_HEADER_LEN].fill(0);
        buf[0] = ESP_IMAGE_MAGIC;
        buf[1] = 1;
        buf[2] = 2;
        buf[3] = 0x4F;
        let chip_id: u16 = match chip {
            ChipFamily::Esp32C3 => 5,
            ChipFamily::Esp32S3 => 9,
            ChipFamily::Esp32S31 => 32,
        };
        buf[12..14].copy_from_slice(&chip_id.to_le_bytes());
        // Single valid 4-byte segment (cursor = 24 + 8 + 4 = 36, zero-pad 36..47, checksum at 47).
        buf[24..28].copy_from_slice(&0x4038_0000u32.to_le_bytes());
        buf[28..32].copy_from_slice(&4u32.to_le_bytes());
        let payload = [0x11u8, 0x22, 0x33, 0x44];
        buf[32..36].copy_from_slice(&payload);
        buf[36..47].fill(0x00);
        buf[47] = payload.iter().fold(0xEFu8, |acc, &b| acc ^ b);
        buf
    }

    #[derive(Default)]
    struct MockFailures {
        connect: bool,
        probe: bool,
        erase: bool,
        repair: bool,
        write: bool,
        read: bool,
        reset: bool,
    }

    struct MockTransport {
        probe: ProbeInfo,
        written: Vec<(u32, Vec<u8>)>,
        flash_bytes: Vec<u8>,
        erased: bool,
        repaired: bool,
        reset: bool,
        corrupt_readback: bool,
        failures: MockFailures,
        cancel_on_write: Option<Arc<AtomicBool>>,
        partition_table: Option<Vec<u8>>,
    }

    impl MockTransport {
        fn new(chip: ChipFamily) -> Self {
            Self {
                probe: ProbeInfo {
                    chip,
                    flash_size_bytes: 16 * 1024 * 1024,
                    jedec_id: 0xEF4018,
                    mac_address: Some("02:00:00:00:00:01".to_string()),
                    chip_revision: Some((0, 1)),
                },
                written: Vec::new(),
                flash_bytes: vec![0x5A; 16 * 1024],
                erased: false,
                repaired: false,
                reset: false,
                corrupt_readback: false,
                failures: MockFailures::default(),
                cancel_on_write: None,
                partition_table: Some(mock_partition_table()),
            }
        }
    }

    fn mock_partition_table() -> Vec<u8> {
        let mut table = vec![0xFFu8; PARTITION_TABLE_READ_BYTES as usize];
        for (idx, (ty, sub, off, size, label)) in [
            (0x01u8, 0x02u8, 0x9000u32, 0x5000u32, "nvs"),
            (0x00, 0x10, 0x10000, 0x60_0000, "app0"),
        ]
        .iter()
        .enumerate()
        {
            let e = &mut table[idx * 32..(idx + 1) * 32];
            e[0..2].copy_from_slice(&ESP_PARTITION_MAGIC);
            e[2] = *ty;
            e[3] = *sub;
            e[4..8].copy_from_slice(&off.to_le_bytes());
            e[8..12].copy_from_slice(&size.to_le_bytes());
            e[12..12 + label.len()].copy_from_slice(label.as_bytes());
            e[12 + label.len()..28].fill(0);
        }
        table
    }

    impl FlashTransport for MockTransport {
        fn connect(
            &mut self,
            _port: &str,
            _baud: BaudRate,
            _timeout: Duration,
        ) -> Result<(), EspError> {
            if self.failures.connect {
                return Err(EspError::Transport("connect failed".into()));
            }
            Ok(())
        }
        fn probe(&mut self) -> Result<ProbeInfo, EspError> {
            if self.failures.probe {
                return Err(EspError::Transport("probe failed".into()));
            }
            Ok(self.probe.clone())
        }
        fn erase_full(&mut self) -> Result<(), EspError> {
            if self.failures.erase {
                return Err(EspError::Transport("erase failed".into()));
            }
            self.erased = true;
            Ok(())
        }
        fn repair_partitions(&mut self) -> Result<(), EspError> {
            if self.failures.repair {
                return Err(EspError::Transport("repair failed".into()));
            }
            self.repaired = true;
            Ok(())
        }
        fn write_segment(&mut self, segment: &FlashSegment, data: &[u8]) -> Result<(), EspError> {
            if let Some(cancel) = &self.cancel_on_write {
                cancel.store(true, Ordering::Release);
            }
            if self.failures.write {
                return Err(EspError::Transport("usb disconnect during write".into()));
            }
            self.written.push((segment.offset, data.to_vec()));
            Ok(())
        }
        fn read_region(&mut self, offset: u32, length: u32) -> Result<Vec<u8>, EspError> {
            if self.failures.read {
                return Err(EspError::Transport("read failed".into()));
            }
            if offset == DEFAULT_PARTITION_TABLE_OFFSET {
                if let Some(table) = &self.partition_table {
                    let len = length as usize;
                    if len <= table.len() {
                        return Ok(table[..len].to_vec());
                    }
                }
            }
            if let Some((base, bytes)) = self
                .written
                .iter()
                .find(|(o, b)| offset >= *o && (offset - *o) as usize + length as usize <= b.len())
            {
                let start = (offset - *base) as usize;
                let mut out = bytes[start..start + length as usize].to_vec();
                if self.corrupt_readback && !out.is_empty() {
                    out[0] ^= 0xFF;
                }
                return Ok(out);
            }
            let start = offset as usize;
            let len = length as usize;
            if start + len <= self.flash_bytes.len() {
                return Ok(self.flash_bytes[start..start + len].to_vec());
            }
            Ok(vec![0xAA; len])
        }
        fn hard_reset(&mut self) -> Result<(), EspError> {
            if self.failures.reset {
                return Err(EspError::Transport("reset failed".into()));
            }
            self.reset = true;
            Ok(())
        }
    }

    fn base_plan(chip: ChipFamily) -> FlashPlan {
        FlashPlan {
            chip,
            target_chip: chip,
            flash_size_bytes: 16 * 1024 * 1024,
            baud_rate: BaudRate::B921600,
            erase_before_write: false,
            verify_after_write: true,
            repair_partitions: false,
            user_accepted_risk: true,
            flash_mode: None,
            flash_freq: None,
            stub_enabled: true,
            verify_only: false,
            segments: vec![FlashSegment {
                label: "app0".into(),
                offset: 0x10000,
                size_bytes: 48,
                filename: "app.bin".into(),
            }],
        }
    }

    fn payloads<'a>(plan: &'a FlashPlan, data: &'a [u8]) -> Vec<SegmentPayload<'a>> {
        vec![SegmentPayload {
            segment: &plan.segments[0],
            data,
            expected_sha256: None,
        }]
    }

    /// Sparse full-flash backup file + manifest proof for `chip`, paired with an RAII cleanup guard.
    fn backup_proof(chip: ChipFamily) -> (BackupProof, TempDirGuard) {
        let dir_guard = TempDirGuard::new("nuflash-proof");
        let path = dir_guard.path.join("full.bin");
        let file = File::create(&path).unwrap();
        file.set_len(16 * 1024 * 1024).unwrap();
        drop(file);
        let manifest = BackupManifest {
            device_id: "test-reader".to_string(),
            chip,
            start_offset: 0,
            length_bytes: 16 * 1024 * 1024,
            sha256: sha256_reader(File::open(&path).unwrap()).unwrap(),
            created_at_utc: Utc::now(),
            nuflash_version: APP_VERSION.to_string(),
            flash_size_bytes: Some(16 * 1024 * 1024),
            jedec_id: None,
            mac_address: None,
        };
        fs::write(
            dir_guard.path.join("full.manifest.json"),
            manifest_to_json(&manifest).unwrap(),
        )
        .unwrap();
        (BackupProof { manifest, path }, dir_guard)
    }

    #[test]
    fn executes_full_flash_state_machine_with_verification() {
        let plan = base_plan(ChipFamily::Esp32C3);
        let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
        let mut mock = MockTransport::new(ChipFamily::Esp32C3);
        let (tx, rx) = mpsc::channel();
        let cancel = AtomicBool::new(false);
        let (proof, _proof_guard) = backup_proof(ChipFamily::Esp32C3);

        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &payloads(&plan, &payload),
            Some(&proof),
            Some(tx),
            &cancel,
        )
        .unwrap();

        assert!(!mock.erased && !mock.repaired && mock.reset);
        let events: Vec<FlashEvent> = rx.try_iter().collect();
        assert_eq!(events.last().unwrap().stage, FlashStage::Done);
        assert_eq!(events.last().unwrap().progress_percent, 100);
        assert_eq!(events.last().unwrap().message, "Flash complete");
    }

    #[test]
    fn verify_only_emits_verification_complete_and_blocks_conflicts() {
        let mut plan = base_plan(ChipFamily::Esp32C3);
        plan.verify_only = true;
        plan.erase_before_write = false;
        plan.repair_partitions = false;
        let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
        let mut mock = MockTransport::new(ChipFamily::Esp32C3);
        mock.written.push((0x10000, payload.clone()));
        let (tx, rx) = mpsc::channel();
        let cancel = AtomicBool::new(false);

        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &payloads(&plan, &payload),
            None,
            Some(tx),
            &cancel,
        )
        .unwrap();
        let last = rx.try_iter().last().unwrap();
        assert_eq!(last.stage, FlashStage::Done);
        assert_eq!(last.message, "Verification complete");
        assert!(!mock.erased && !mock.repaired && !mock.reset);

        plan.erase_before_write = true;
        assert!(matches!(
            execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &plan,
                &payloads(&plan, &payload),
                None,
                None,
                &cancel,
            ),
            Err(EspError::Validation(
                ValidationError::ConflictingOptions { .. }
            ))
        ));
    }

    #[test]
    fn rejects_empty_mismatched_and_wrong_chip_payloads_before_erasing() {
        let plan = base_plan(ChipFamily::Esp32C3);
        let mut mock = MockTransport::new(ChipFamily::Esp32C3);
        let cancel = AtomicBool::new(false);

        // Empty payload slice must fail before erase/repair/write.
        assert!(matches!(
            execute_flash_guarded(&mut mock, "/dev/ttyACM0", &plan, &[], None, None, &cancel),
            Err(EspError::InvalidPayload(_))
        ));
        assert!(!mock.erased && !mock.repaired);

        // Wrong byte length.
        let short = vec![0xE9u8; 24];
        assert!(matches!(
            execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &plan,
                &payloads(&plan, &short),
                None,
                None,
                &cancel
            ),
            Err(EspError::InvalidPayload(_))
        ));
        assert!(!mock.erased);

        // Wrong chip ID embedded inside header.
        let s3_img = make_valid_esp_image(ChipFamily::Esp32S3, 48);
        assert!(matches!(
            execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &plan,
                &payloads(&plan, &s3_img),
                None,
                None,
                &cancel
            ),
            Err(EspError::ImageValidation(_))
        ));
        assert!(!mock.erased);

        // Valid 24-byte header but corrupted XOR checksum must fail before erasing.
        let mut corrupt_xor = make_valid_esp_image(ChipFamily::Esp32C3, 48);
        corrupt_xor[47] ^= 0xFF;
        assert!(matches!(
            execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &plan,
                &payloads(&plan, &corrupt_xor),
                None,
                None,
                &cancel
            ),
            Err(EspError::ImageValidation(
                ImageParseError::InvalidChecksum { .. }
            ))
        ));
        assert!(!mock.erased);

        // Truncated segment payload with valid header must fail before erasing.
        let mut truncated = make_valid_esp_image(ChipFamily::Esp32C3, 48);
        truncated[28..32].copy_from_slice(&128u32.to_le_bytes());
        assert!(matches!(
            execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &plan,
                &payloads(&plan, &truncated),
                None,
                None,
                &cancel
            ),
            Err(EspError::ImageValidation(
                ImageParseError::TruncatedImage { .. }
            ))
        ));
        assert!(!mock.erased);

        // Invalid otadata length must fail before erasing.
        let mut ota_plan = base_plan(ChipFamily::Esp32C3);
        ota_plan.segments[0] = FlashSegment {
            label: "otadata".into(),
            offset: 0xE000,
            size_bytes: 4096,
            filename: "boot_app0.bin".into(),
        };
        let bad_ota = vec![0xFFu8; 4096];
        assert!(matches!(
            execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &ota_plan,
                &payloads(&ota_plan, &bad_ota),
                None,
                None,
                &cancel
            ),
            Err(EspError::InvalidPayload(_))
        ));
        assert!(!mock.erased);

        // Invalid partition table payload.
        let mut pt_plan = base_plan(ChipFamily::Esp32C3);
        pt_plan.segments[0] = FlashSegment {
            label: "partitions".into(),
            offset: 0x8000,
            size_bytes: 32,
            filename: "partitions.bin".into(),
        };
        let mut bad_pt = vec![0u8; 32];
        bad_pt[0..2].copy_from_slice(&ESP_PARTITION_MAGIC);
        assert!(matches!(
            execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &pt_plan,
                &payloads(&pt_plan, &bad_pt),
                None,
                None,
                &cancel
            ),
            Err(EspError::ImageValidation(_))
        ));
        assert!(!mock.erased);
    }

    #[test]
    fn detects_readback_verification_failure_and_hardware_mismatch() {
        let plan = base_plan(ChipFamily::Esp32C3);
        let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
        let mut bad_verify = MockTransport::new(ChipFamily::Esp32C3);
        bad_verify.corrupt_readback = true;
        let cancel = AtomicBool::new(false);
        let (proof, _proof_guard) = backup_proof(ChipFamily::Esp32C3);
        assert!(matches!(
            execute_flash_guarded(
                &mut bad_verify,
                "/dev/ttyACM0",
                &plan,
                &payloads(&plan, &payload),
                Some(&proof),
                None,
                &cancel
            ),
            Err(EspError::VerificationFailed { .. })
        ));

        let mut wrong_chip = MockTransport::new(ChipFamily::Esp32S3);
        assert!(matches!(
            execute_flash_guarded(
                &mut wrong_chip,
                "/dev/ttyACM0",
                &plan,
                &payloads(&plan, &payload),
                Some(&proof),
                None,
                &cancel
            ),
            Err(EspError::HardwareMismatch { .. })
        ));
    }

    #[test]
    fn s31_flashes_with_backup_proof_and_honors_cancellation() {
        // ESP32-S31 is no longer gated (RS-02 phase 2); the backup
        // guardrail is what protects the first hardware flash.
        let s31_plan = base_plan(ChipFamily::Esp32S31);
        let payload = make_valid_esp_image(ChipFamily::Esp32S31, 48);
        let mut mock = MockTransport::new(ChipFamily::Esp32S31);
        let cancel = AtomicBool::new(false);
        let (proof, _s31_guard) = backup_proof(ChipFamily::Esp32S31);
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &s31_plan,
            &payloads(&s31_plan, &payload),
            Some(&proof),
            None,
            &cancel,
        )
        .unwrap();
        assert_eq!(mock.written.len(), 1);
        assert!(mock.reset);

        cancel.store(true, Ordering::Release);
        let c3_plan = base_plan(ChipFamily::Esp32C3);
        let c3_payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
        let (c3_proof, _c3_guard) = backup_proof(ChipFamily::Esp32C3);
        assert!(matches!(
            execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &c3_plan,
                &payloads(&c3_plan, &c3_payload),
                Some(&c3_proof),
                None,
                &cancel
            ),
            Err(EspError::Cancelled { .. })
        ));
    }

    #[test]
    fn guardrails_refuse_no_backup_wrong_backup_hash_and_erase_repair() {
        let plan = base_plan(ChipFamily::Esp32C3);
        let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
        let cancel = AtomicBool::new(false);
        let mut mock = MockTransport::new(ChipFamily::Esp32C3);

        // No backup proof: refused before connecting/writing.
        assert!(matches!(
            execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &plan,
                &payloads(&plan, &payload),
                None,
                None,
                &cancel
            ),
            Err(EspError::Guardrail(_))
        ));
        assert!(mock.written.is_empty());

        // Backup of a different chip.
        let (s3_proof, _s3_guard) = backup_proof(ChipFamily::Esp32S3);
        assert!(matches!(
            execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &plan,
                &payloads(&plan, &payload),
                Some(&s3_proof),
                None,
                &cancel
            ),
            Err(EspError::Guardrail(_))
        ));
        assert!(mock.written.is_empty());

        // Corrupted backup file (hash no longer matches manifest).
        let (mut corrupt, _corrupt_guard) = backup_proof(ChipFamily::Esp32C3);
        fs::write(&corrupt.path, vec![0xAA; 16 * 1024 * 1024]).unwrap();
        corrupt.manifest.sha256 = sha256_hex(b"not the backup");
        assert!(matches!(
            execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &plan,
                &payloads(&plan, &payload),
                Some(&corrupt),
                None,
                &cancel
            ),
            Err(EspError::Guardrail(_))
        ));
        assert!(mock.written.is_empty());

        // Expected image hash mismatch.
        let (proof, _proof_guard) = backup_proof(ChipFamily::Esp32C3);
        let bad_hash = [SegmentPayload {
            segment: &plan.segments[0],
            data: &payload,
            expected_sha256: Some(
                "0000000000000000000000000000000000000000000000000000000000000000",
            ),
        }];
        assert!(matches!(
            execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &plan,
                &bad_hash,
                Some(&proof),
                None,
                &cancel
            ),
            Err(EspError::Guardrail(_))
        ));
        assert!(mock.written.is_empty());

        // Erase/repair plans and verify-disabled plans refused.
        for mutate in 0..3 {
            let mut p = plan.clone();
            match mutate {
                0 => p.erase_before_write = true,
                1 => p.repair_partitions = true,
                _ => p.verify_after_write = false,
            }
            assert!(matches!(
                execute_flash_guarded(
                    &mut mock,
                    "/dev/ttyACM0",
                    &p,
                    &payloads(&p, &payload),
                    Some(&proof),
                    None,
                    &cancel
                ),
                Err(EspError::Guardrail(_))
            ));
        }
        assert!(mock.written.is_empty() && !mock.erased && !mock.repaired);
    }

    #[test]
    fn guardrail_refuses_app_segment_outside_device_partitions() {
        let mut plan = base_plan(ChipFamily::Esp32C3);
        plan.segments[0].offset = 0x20000;
        let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
        let cancel = AtomicBool::new(false);
        let (proof, _proof_guard) = backup_proof(ChipFamily::Esp32C3);
        let mut mock = MockTransport::new(ChipFamily::Esp32C3);
        assert!(matches!(
            execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &plan,
                &payloads(&plan, &payload),
                Some(&proof),
                None,
                &cancel
            ),
            Err(EspError::Guardrail(_))
        ));
        assert!(mock.written.is_empty());

        // Unreadable device partition table also refuses app writes.
        let plan = base_plan(ChipFamily::Esp32C3);
        mock.partition_table = None;
        assert!(matches!(
            execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &plan,
                &payloads(&plan, &payload),
                Some(&proof),
                None,
                &cancel
            ),
            Err(EspError::Guardrail(_))
        ));
        assert!(mock.written.is_empty());
    }

    #[test]
    fn worker_preserves_progress_and_emits_recovery_guidance_on_cancel_and_error() {
        let plan = base_plan(ChipFamily::Esp32C3);
        let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
        let cancel = Arc::new(AtomicBool::new(false));
        let mut mock = MockTransport::new(ChipFamily::Esp32C3);
        mock.cancel_on_write = Some(Arc::clone(&cancel));
        let (tx, rx) = mpsc::channel();
        let (proof1, _guard1) = backup_proof(ChipFamily::Esp32C3);

        let res = spawn_flash_worker(
            mock,
            "/dev/ttyACM0".into(),
            plan.clone(),
            vec![(plan.segments[0].clone(), payload.clone(), None)],
            Some(proof1),
            tx,
            cancel,
        )
        .join()
        .unwrap();
        assert!(matches!(
            res,
            Err(EspError::Cancelled {
                stage: FlashStage::Verifying
            })
        ));
        let events: Vec<FlashEvent> = rx.try_iter().collect();
        let last = events.last().unwrap();
        assert_eq!(last.stage, FlashStage::Cancelled);
        assert!(
            last.progress_percent >= 75,
            "progress must not reset to 0: {last:?}"
        );
        assert!(last.message.contains("download mode"));

        let mut disconnect_mock = MockTransport::new(ChipFamily::Esp32C3);
        disconnect_mock.failures.write = true;
        let (tx2, rx2) = mpsc::channel();
        let (proof2, _guard2) = backup_proof(ChipFamily::Esp32C3);
        let res2 = spawn_flash_worker(
            disconnect_mock,
            "/dev/ttyACM0".into(),
            plan.clone(),
            vec![(plan.segments[0].clone(), payload, None)],
            Some(proof2),
            tx2,
            Arc::new(AtomicBool::new(false)),
        )
        .join()
        .unwrap();
        assert!(matches!(res2, Err(EspError::Transport(_))));
        let last2 = rx2.try_iter().last().unwrap();
        assert_eq!(last2.stage, FlashStage::Failed);
        assert!(last2.progress_percent >= 40);
    }

    #[test]
    fn propagates_every_transport_failure() {
        let plan = base_plan(ChipFamily::Esp32C3);
        let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
        let cancel = AtomicBool::new(false);

        let (proof, _proof_guard) = backup_proof(ChipFamily::Esp32C3);
        for case in 0..5 {
            let mut mock = MockTransport::new(ChipFamily::Esp32C3);
            match case {
                0 => mock.failures.connect = true,
                1 => mock.failures.probe = true,
                2 => mock.failures.write = true,
                3 => mock.failures.read = true,
                _ => mock.failures.reset = true,
            }
            let err = execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &plan,
                &payloads(&plan, &payload),
                Some(&proof),
                None,
                &cancel,
            );
            assert!(
                matches!(
                    err,
                    Err(EspError::Transport(_)) | Err(EspError::Guardrail(_))
                ),
                "case {case} did not fail: {err:?}"
            );
        }
    }

    #[test]
    fn backup_validates_bounds_streams_atomically_writes_manifest_and_honors_cancel() {
        let cleanup = TempDirGuard::new("nuflash_test");
        let out_dir = cleanup.path.clone();
        let out_path = out_dir.join("reader_backup.bin");
        let mut mock = MockTransport::new(ChipFamily::Esp32C3);

        // Invalid backup requests.
        assert!(matches!(
            backup_flash_to_file(
                &mut mock,
                "/dev/ttyACM0",
                BaudRate::B921600,
                "x4",
                ChipFamily::Esp32C3,
                1,
                4096,
                &out_path
            ),
            Err(EspError::InvalidBackupRequest(_))
        ));
        assert!(matches!(
            backup_flash_to_file(
                &mut mock,
                "/dev/ttyACM0",
                BaudRate::B921600,
                "x4",
                ChipFamily::Esp32C3,
                0,
                0,
                &out_path
            ),
            Err(EspError::InvalidBackupRequest(_))
        ));
        assert!(matches!(
            backup_flash_to_file(
                &mut mock,
                "/dev/ttyACM0",
                BaudRate::B921600,
                "x4",
                ChipFamily::Esp32C3,
                0xFFFF_F000,
                0x2000,
                &out_path
            ),
            Err(EspError::InvalidBackupRequest(_))
        ));
        assert!(matches!(
            backup_flash_to_file(
                &mut mock,
                "/dev/ttyACM0",
                BaudRate::B921600,
                "x4",
                ChipFamily::Esp32S31,
                0,
                4096,
                &out_path
            ),
            // Phase 1: read-only backup is allowed for ESP32-S31 (only
            // writes stay gated); the mock probes as ESP32-C3, so the
            // expected-chip check is what fires here.
            Err(EspError::BackupChipMismatch { .. })
        ));
        assert!(matches!(
            backup_flash_to_file(
                &mut mock,
                "/dev/ttyACM0",
                BaudRate::B921600,
                "x4",
                ChipFamily::Esp32S3,
                0,
                4096,
                &out_path
            ),
            Err(EspError::BackupChipMismatch { .. })
        ));
        assert!(matches!(
            backup_flash_to_file(
                &mut mock,
                "/dev/ttyACM0",
                BaudRate::B921600,
                "x4",
                ChipFamily::Esp32C3,
                16 * 1024 * 1024,
                4096,
                &out_path
            ),
            Err(EspError::InvalidBackupRequest(_))
        ));

        // Valid streaming backup with progress events and sibling JSON manifest.
        let (tx, rx) = mpsc::channel();
        let cancel = AtomicBool::new(false);
        let manifest = backup_flash_to_file_with_progress(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B921600,
            "xteink-x4",
            ChipFamily::Esp32C3,
            0,
            8192,
            &out_path,
            Some(tx),
            &cancel,
        )
        .unwrap();
        assert_eq!(manifest.length_bytes, 8192);
        assert_eq!(manifest.flash_size_bytes, Some(16 * 1024 * 1024));
        assert_eq!(manifest.jedec_id, Some(0xEF4018));
        assert!(manifest.verify_file(&out_path).unwrap());
        let manifest_path = manifest_path_for(&out_path);
        assert!(manifest_path.exists());
        let manifest_text = fs::read_to_string(&manifest_path).unwrap();
        assert!(manifest_text.contains(&manifest.sha256));
        assert!(manifest_text.contains("\"chip\": \"esp32-c3\""));
        let events: Vec<FlashEvent> = rx.try_iter().collect();
        assert!(events.iter().any(|e| e.stage == FlashStage::Reading));
        assert!(events.iter().all(|e| e.stage != FlashStage::Verifying));
        assert_eq!(events.last().unwrap().stage, FlashStage::Done);

        // Pre-cancelled backup leaves no output file.
        let cancel_path = out_dir.join("cancelled_backup.bin");
        cancel.store(true, Ordering::Release);
        assert!(matches!(
            backup_flash_to_file_with_progress(
                &mut mock,
                "/dev/ttyACM0",
                BaudRate::B921600,
                "xteink-x4",
                ChipFamily::Esp32C3,
                0,
                4096,
                &cancel_path,
                None,
                &cancel,
            ),
            Err(EspError::Cancelled { .. })
        ));
        assert!(!cancel_path.exists());

        // Mid-read failure leaves no partial target file and cleans temp file.
        let fail_path = out_dir.join("failed_backup.bin");
        cancel.store(false, Ordering::Release);
        mock.failures.read = true;
        assert!(backup_flash_to_file(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B921600,
            "xteink-x4",
            ChipFamily::Esp32C3,
            0,
            4096,
            &fail_path,
        )
        .is_err());
        assert!(!fail_path.exists());

        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn builds_backup_manifests_from_slice_and_reader() {
        let data = vec![0x42u8; 4096];
        let m1 = build_backup_manifest("x4", ChipFamily::Esp32C3, 0, &data).unwrap();
        let m2 = build_backup_manifest_from_reader(
            "x4",
            ChipFamily::Esp32C3,
            0,
            data.len() as u64,
            std::io::Cursor::new(&data),
        )
        .unwrap();
        assert_eq!(m1.sha256, m2.sha256);
        assert_eq!(m1.length_bytes, 4096);
    }

    #[test]
    fn classifies_and_sorts_esp_ports_deterministically() {
        let mut ports = vec![
            DetectedPort {
                name: "/dev/ttyS0".into(),
                product: "Legacy".into(),
                vid_pid: None,
                likely_esp: false,
            },
            DetectedPort {
                name: "/dev/ttyUSB0".into(),
                product: "CP2102".into(),
                vid_pid: Some((0x10C4, 0xEA60)),
                likely_esp: is_likely_esp_port(Some((0x10C4, 0xEA60))),
            },
            DetectedPort {
                name: "/dev/ttyACM0".into(),
                product: "Espressif USB JTAG/Serial".into(),
                vid_pid: Some((0x303A, 0x1001)),
                likely_esp: is_likely_esp_port(Some((0x303A, 0x1001))),
            },
            DetectedPort {
                name: "/dev/ttyUSB1".into(),
                product: "FTDI Generic".into(),
                vid_pid: Some((0x0403, 0x6001)),
                likely_esp: is_likely_esp_port(Some((0x0403, 0x6001))),
            },
        ];
        sort_detected_ports(&mut ports);
        assert_eq!(ports[0].name, "/dev/ttyACM0");
        assert_eq!(ports[1].name, "/dev/ttyUSB0");
        assert_eq!(ports[2].name, "/dev/ttyUSB1");
        assert_eq!(ports[3].name, "/dev/ttyS0");
    }

    #[test]
    fn uart_ring_buffer_bounds_memory() {
        let mut ring = UartRingBuffer::new(3);
        for i in 0..5 {
            ring.push_line(format!("line {i}"));
        }
        assert_eq!(ring.lines().len(), 3);
        assert_eq!(ring.lines()[0], "line 2");
        assert_eq!(ring.lines()[2], "line 4");
    }

    #[test]
    fn scales_write_timeout_and_validates_otadata_and_manifest_round_trip() {
        let small = compute_segment_write_timeout(4096, BaudRate::B921600);
        assert_eq!(small, DEFAULT_SERIAL_TIMEOUT);

        let large_slow = compute_segment_write_timeout(6 * 1024 * 1024, BaudRate::B115200);
        assert!(large_slow > Duration::from_secs(500));
        assert!(large_slow <= MAX_SCALED_WRITE_TIMEOUT);

        let large_fast = compute_segment_write_timeout(2 * 1024 * 1024, BaudRate::B921600);
        assert!(large_fast >= MAX_WRITE_TIMEOUT);

        // Erased otadata passes; bad CRC fails; valid CRC passes.
        let mut ota = vec![0xFFu8; ESP_OTADATA_SIZE_BYTES];
        assert!(validate_otadata(&ota).is_ok());
        ota[0..4].copy_from_slice(&1u32.to_le_bytes());
        assert!(validate_otadata(&ota).is_err());
        let crc = esp_rom_crc32_le(&ota[0..4]);
        ota[28..32].copy_from_slice(&crc.to_le_bytes());
        assert!(validate_otadata(&ota).is_ok());

        // Manifest JSON round-trips with serde_json including escaped chars and optional fields.
        for chip in [
            ChipFamily::Esp32C3,
            ChipFamily::Esp32S3,
            ChipFamily::Esp32S31,
        ] {
            let manifest = BackupManifest {
                device_id: "xteink \"x4\"\nrev\t1".into(),
                chip,
                start_offset: 0,
                length_bytes: 4096,
                sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
                created_at_utc: Utc::now(),
                nuflash_version: APP_VERSION.into(),
                flash_size_bytes: Some(16 * 1024 * 1024),
                jedec_id: Some(0xEF4018),
                mac_address: Some("AA:BB:CC:DD:EE:FF".into()),
            };
            let json = manifest_to_json(&manifest).unwrap();
            let parsed: BackupManifest = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, manifest);

            let manifest_none = BackupManifest {
                flash_size_bytes: None,
                jedec_id: None,
                mac_address: None,
                ..manifest
            };
            let parsed_none: BackupManifest =
                serde_json::from_str(&manifest_to_json(&manifest_none).unwrap()).unwrap();
            assert_eq!(parsed_none, manifest_none);
        }
    }

    #[test]
    fn enforces_bootloader_guard_and_retries_transient_reads() {
        let mut plan = base_plan(ChipFamily::Esp32C3);
        plan.segments = vec![FlashSegment {
            label: "bootloader".into(),
            offset: 0,
            size_bytes: 0x9000,
            filename: "bootloader.bin".into(),
        }];
        let big_boot = make_valid_esp_image(ChipFamily::Esp32C3, 0x9000);
        assert!(matches!(
            validate_flash_payloads(&plan, &[(&plan.segments[0], &big_boot)]),
            Err(EspError::Validation(
                ValidationError::OverlappingSegments { .. }
            ))
        ));

        struct FlakyReadTransport {
            inner: MockTransport,
            remaining_failures: u8,
        }
        impl FlashTransport for FlakyReadTransport {
            fn connect(&mut self, p: &str, b: BaudRate, t: Duration) -> Result<(), EspError> {
                self.inner.connect(p, b, t)
            }
            fn probe(&mut self) -> Result<ProbeInfo, EspError> {
                self.inner.probe()
            }
            fn erase_full(&mut self) -> Result<(), EspError> {
                self.inner.erase_full()
            }
            fn repair_partitions(&mut self) -> Result<(), EspError> {
                self.inner.repair_partitions()
            }
            fn write_segment(&mut self, s: &FlashSegment, d: &[u8]) -> Result<(), EspError> {
                self.inner.write_segment(s, d)
            }
            fn read_region(&mut self, offset: u32, length: u32) -> Result<Vec<u8>, EspError> {
                if self.remaining_failures > 0 {
                    self.remaining_failures -= 1;
                    return Err(EspError::Transport("transient glitch".into()));
                }
                self.inner.read_region(offset, length)
            }
            fn hard_reset(&mut self) -> Result<(), EspError> {
                self.inner.hard_reset()
            }
        }

        let mut flaky = FlakyReadTransport {
            inner: MockTransport::new(ChipFamily::Esp32C3),
            remaining_failures: 1,
        };
        let mut received = 0usize;
        flaky
            .read_region_chunked(0, 4096, 4096, &mut |chunk| {
                received += chunk.len();
                Ok(())
            })
            .unwrap();
        assert_eq!(received, 4096);

        let mut exhausted = FlakyReadTransport {
            inner: MockTransport::new(ChipFamily::Esp32C3),
            remaining_failures: 5,
        };
        assert!(matches!(
            exhausted.read_region_chunked(0, 4096, 4096, &mut |_| Ok(())),
            Err(EspError::Transport(_))
        ));
    }

    #[test]
    fn verify_segment_streaming_honors_cancel_flag() {
        let mut mock = MockTransport::new(ChipFamily::Esp32C3);
        let seg = FlashSegment {
            label: "app0".into(),
            offset: 0x10000,
            size_bytes: 4096,
            filename: "app.bin".into(),
        };
        let payload = vec![0x5Au8; 4096];
        let cancel = AtomicBool::new(true);
        assert!(matches!(
            verify_segment_streaming(&mut mock, &seg, &payload, &cancel),
            Err(EspError::Cancelled {
                stage: FlashStage::Verifying
            })
        ));
    }

    #[test]
    fn flashes_in_ascending_offset_order_with_monotonic_progress_and_cancels_retries() {
        let mut plan = base_plan(ChipFamily::Esp32C3);
        plan.erase_before_write = false;
        plan.repair_partitions = false;
        let seg_boot = FlashSegment {
            label: "bootloader".into(),
            offset: 0x0,
            size_bytes: 48,
            filename: "bootloader.bin".into(),
        };
        let seg_app = FlashSegment {
            label: "app0".into(),
            offset: 0x10000,
            size_bytes: 48,
            filename: "app.bin".into(),
        };
        // Supply segments in reverse offset order to verify deterministic sorting.
        plan.segments = vec![seg_app.clone(), seg_boot.clone()];
        let boot_img = make_valid_esp_image(ChipFamily::Esp32C3, 48);
        let app_img = make_valid_esp_image(ChipFamily::Esp32C3, 48);
        let mut mock = MockTransport::new(ChipFamily::Esp32C3);
        let (tx, rx) = mpsc::channel();
        let cancel = AtomicBool::new(false);

        let (proof, _proof_guard) = backup_proof(ChipFamily::Esp32C3);
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &[
                SegmentPayload {
                    segment: &seg_app,
                    data: &app_img,
                    expected_sha256: None,
                },
                SegmentPayload {
                    segment: &seg_boot,
                    data: &boot_img,
                    expected_sha256: None,
                },
            ],
            Some(&proof),
            Some(tx),
            &cancel,
        )
        .unwrap();

        let written_offsets: Vec<u32> = mock.written.iter().map(|(o, _)| *o).collect();
        assert_eq!(written_offsets, vec![0x0, 0x10000]);

        let events: Vec<FlashEvent> = rx.try_iter().collect();
        for pair in events.windows(2) {
            assert!(
                pair[1].progress_percent >= pair[0].progress_percent,
                "progress regressed: {:?} -> {:?}",
                pair[0],
                pair[1]
            );
        }

        // read_region_chunked_with_cancel must abort immediately without exhausting retries.
        struct CountingFailTransport(u8);
        impl FlashTransport for CountingFailTransport {
            fn connect(&mut self, _: &str, _: BaudRate, _: Duration) -> Result<(), EspError> {
                Ok(())
            }
            fn probe(&mut self) -> Result<ProbeInfo, EspError> {
                Ok(ProbeInfo {
                    chip: ChipFamily::Esp32C3,
                    flash_size_bytes: 4 * 1024 * 1024,
                    jedec_id: 0,
                    mac_address: None,
                    chip_revision: None,
                })
            }
            fn erase_full(&mut self) -> Result<(), EspError> {
                Ok(())
            }
            fn repair_partitions(&mut self) -> Result<(), EspError> {
                Ok(())
            }
            fn write_segment(&mut self, _: &FlashSegment, _: &[u8]) -> Result<(), EspError> {
                Ok(())
            }
            fn read_region(&mut self, _: u32, _: u32) -> Result<Vec<u8>, EspError> {
                self.0 += 1;
                Err(EspError::Transport("glitched".into()))
            }
            fn hard_reset(&mut self) -> Result<(), EspError> {
                Ok(())
            }
        }
        let mut counting = CountingFailTransport(0);
        let pre_cancelled = AtomicBool::new(true);
        assert!(matches!(
            counting.read_region_chunked_with_cancel(
                0,
                4096,
                4096,
                &pre_cancelled,
                FlashStage::Reading,
                &mut |_| Ok(())
            ),
            Err(EspError::Cancelled {
                stage: FlashStage::Reading
            })
        ));
        assert_eq!(counting.0, 0);
    }

    #[test]
    fn crc32_matches_esp_rom_vector_and_validates_otadata_state() {
        // ESP ROM semantics, not IEEE CRC-32: `esp_rom_crc32_le` inverts its
        // seed and result, and the bootloader seeds it with `UINT32_MAX`
        // (`bootloader_common_ota_select_crc`), so the reflected polynomial
        // starts from 0. The IEEE check value 0xCBF4_3926 would require
        // seeding the ROM function with 0. Cross-checked against ESP-IDF
        // `otatool.py`: `binascii.crc32(data, 0xFFFFFFFF)`.
        assert_eq!(esp_rom_crc32_le(b"123456789"), 0xD202_D277);
        // Known otadata CRC for ota_seq = 1.
        assert_eq!(esp_rom_crc32_le(&1u32.to_le_bytes()), 0x4743_989A);

        let mut ota = vec![0xFFu8; ESP_OTADATA_SIZE_BYTES];
        ota[0..4].copy_from_slice(&1u32.to_le_bytes());
        let crc = esp_rom_crc32_le(&ota[0..4]);
        ota[28..32].copy_from_slice(&crc.to_le_bytes());
        // Invalid ota_state (99) must be rejected even when CRC matches.
        ota[24..28].copy_from_slice(&99u32.to_le_bytes());
        assert!(validate_otadata(&ota).is_err());
        // Valid ESP_OTA_IMG_VALID (2) passes.
        ota[24..28].copy_from_slice(&2u32.to_le_bytes());
        assert!(validate_otadata(&ota).is_ok());
    }

    #[test]
    fn validates_mislabeled_segments_by_offset_and_magic() {
        let mut plan = base_plan(ChipFamily::Esp32C3);
        let seg = FlashSegment {
            label: "custom_slot".into(),
            offset: 0x10000,
            size_bytes: 48,
            filename: "custom.bin".into(),
        };
        plan.segments = vec![seg.clone()];
        let wrong_chip = make_valid_esp_image(ChipFamily::Esp32S3, 48);
        assert!(validate_flash_payloads(&plan, &[(&seg, &wrong_chip)]).is_err());
    }

    #[test]
    fn rejects_zero_chunk_size_and_skips_retries_on_fatal_error() {
        struct FatalTransport(u8);
        impl FlashTransport for FatalTransport {
            fn connect(&mut self, _: &str, _: BaudRate, _: Duration) -> Result<(), EspError> {
                Ok(())
            }
            fn probe(&mut self) -> Result<ProbeInfo, EspError> {
                Ok(ProbeInfo {
                    chip: ChipFamily::Esp32C3,
                    flash_size_bytes: 4 * 1024 * 1024,
                    jedec_id: 0,
                    mac_address: None,
                    chip_revision: None,
                })
            }
            fn erase_full(&mut self) -> Result<(), EspError> {
                Ok(())
            }
            fn repair_partitions(&mut self) -> Result<(), EspError> {
                Ok(())
            }
            fn write_segment(&mut self, _: &FlashSegment, _: &[u8]) -> Result<(), EspError> {
                Ok(())
            }
            fn read_region(&mut self, _: u32, _: u32) -> Result<Vec<u8>, EspError> {
                self.0 += 1;
                Err(EspError::Transport("device disconnected".into()))
            }
            fn hard_reset(&mut self) -> Result<(), EspError> {
                Ok(())
            }
        }
        let mut t = FatalTransport(0);
        assert!(matches!(
            t.read_region_chunked(0, 4096, 0, &mut |_| Ok(())),
            Err(EspError::InvalidBackupRequest(_))
        ));
        assert!(t
            .read_region_chunked(0, 4096, 4096, &mut |_| Ok(()))
            .is_err());
        assert_eq!(t.0, 1);
    }

    #[test]
    fn uart_ring_buffer_truncates_runaway_line_and_progress_stays_monotonic() {
        let mut ring = UartRingBuffer::new(4);
        ring.push_line("a".repeat(MAX_UART_LINE_BYTES + 200));
        assert!(ring.lines()[0].len() <= MAX_UART_LINE_BYTES + 20);
        assert!(ring.lines()[0].ends_with("...[truncated]"));

        let (tx, rx) = mpsc::channel();
        let mut tracker = ProgressTracker::new(Some(tx));
        tracker.emit(FlashStage::Writing, 50, "halfway");
        tracker.emit(FlashStage::Writing, 40, "regressed");
        let events: Vec<FlashEvent> = rx.try_iter().collect();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].progress_percent, 50);
    }

    #[test]
    fn identify_reads_probe_and_partition_table_readonly() {
        let mut mock = MockTransport::new(ChipFamily::Esp32S31);
        // Valid table at 0x8000: nvs + app0, erased tail, no MD5 entry.
        let mut table = vec![0xFFu8; PARTITION_TABLE_READ_BYTES as usize];
        for (idx, (ty, sub, off, size, label)) in [
            (0x01u8, 0x02u8, 0x9000u32, 0x5000u32, "nvs"),
            (0x00, 0x10, 0x10000, 0x30_0000, "app0"),
        ]
        .iter()
        .enumerate()
        {
            let e = &mut table[idx * 32..(idx + 1) * 32];
            e[0..2].copy_from_slice(&ESP_PARTITION_MAGIC);
            e[2] = *ty;
            e[3] = *sub;
            e[4..8].copy_from_slice(&off.to_le_bytes());
            e[8..12].copy_from_slice(&size.to_le_bytes());
            e[12..12 + label.len()].copy_from_slice(label.as_bytes());
            e[12 + label.len()..28].fill(0);
        }
        mock.written.push((DEFAULT_PARTITION_TABLE_OFFSET, table));
        let identity =
            identify_device_with_transport(&mut mock, "/dev/ttyACM0", BaudRate::B115200).unwrap();
        assert_eq!(identity.probe.chip, ChipFamily::Esp32S31);
        assert_eq!(
            identity.probe.mac_address.as_deref(),
            Some("02:00:00:00:00:01")
        );
        assert!(
            identity.partition_error.is_none(),
            "{:?}",
            identity.partition_error
        );
        assert_eq!(identity.partitions.len(), 2);
        assert_eq!(identity.partitions[1].label, "app0");
        assert!(!mock.erased && !mock.repaired);
    }

    #[test]
    fn identify_reports_bad_partition_table_without_failing() {
        let mut mock = MockTransport::new(ChipFamily::Esp32C3);
        mock.partition_table = None;
        let identity =
            identify_device_with_transport(&mut mock, "/dev/ttyACM0", BaudRate::B115200).unwrap();
        assert_eq!(identity.probe.chip, ChipFamily::Esp32C3);
        assert!(identity.partitions.is_empty());
        assert!(identity.partition_error.is_some());
    }

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            static TEST_DIR_SEQ: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(0);
            let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn backup_device_readonly_uses_probed_flash_size_and_honours_cancel() {
        let dir_guard = TempDirGuard::new("nuflash-phase1");
        let dir = &dir_guard.path;
        let out = dir.join("full.bin");
        let mut mock = MockTransport::new(ChipFamily::Esp32S31);
        mock.probe.flash_size_bytes = 16 * 1024;
        let cancel = AtomicBool::new(false);
        let (probe, manifest) = backup_device_readonly(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B921600,
            "metalio-eink4-plus",
            0,
            None,
            &out,
            None,
            &cancel,
        )
        .unwrap();
        assert_eq!(probe.chip, ChipFamily::Esp32S31);
        assert_eq!(manifest.length_bytes, 16 * 1024);
        assert_eq!(manifest.sha256, sha256_hex(&vec![0x5A; 16 * 1024]));
        assert_eq!(fs::read(&out).unwrap().len(), 16 * 1024);
        assert!(dir.join("full.manifest.json").exists());
        assert!(!mock.erased && !mock.repaired && mock.written.is_empty());

        // Pre-cancelled backup leaves no output file behind.
        let out2 = dir.join("cancelled.bin");
        let cancel = AtomicBool::new(true);
        let mut mock = MockTransport::new(ChipFamily::Esp32C3);
        assert!(backup_device_readonly(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B921600,
            "x4",
            0,
            Some(4096),
            &out2,
            None,
            &cancel,
        )
        .is_err());
        assert!(!out2.exists());
    }

    #[test]
    fn backup_proof_rejects_mismatched_mac_address() {
        let dir_guard = TempDirGuard::new("nuflash-mac-check");
        let path = dir_guard.path.join("full.bin");
        let file = File::create(&path).unwrap();
        file.set_len(16 * 1024 * 1024).unwrap();
        drop(file);
        let proof = BackupProof {
            manifest: BackupManifest {
                device_id: "x4".into(),
                chip: ChipFamily::Esp32C3,
                start_offset: 0,
                length_bytes: 16 * 1024 * 1024,
                sha256: sha256_reader(File::open(&path).unwrap()).unwrap(),
                created_at_utc: Utc::now(),
                nuflash_version: APP_VERSION.into(),
                flash_size_bytes: Some(16 * 1024 * 1024),
                jedec_id: None,
                mac_address: Some("11:22:33:44:55:66".into()),
            },
            path,
        };
        let wrong_probe = ProbeInfo {
            chip: ChipFamily::Esp32C3,
            flash_size_bytes: 16 * 1024 * 1024,
            jedec_id: 0,
            mac_address: Some("AA:BB:CC:DD:EE:FF".into()),
            chip_revision: None,
        };
        assert!(matches!(
            proof.validate_for(&wrong_probe),
            Err(EspError::Guardrail(_))
        ));
    }

    #[test]
    fn validate_partition_fit_reads_0x0c00_and_requires_app_partition() {
        let mut table = vec![0xFFu8; PARTITION_TABLE_READ_BYTES as usize];
        // Data partition (type 0x01) at 0x10000 (not an app partition).
        table[0..2].copy_from_slice(&ESP_PARTITION_MAGIC);
        table[2] = 0x01;
        table[3] = 0x02;
        table[4..8].copy_from_slice(&0x10000u32.to_le_bytes());
        table[8..12].copy_from_slice(&0x10000u32.to_le_bytes());
        table[12..19].copy_from_slice(b"storage");
        table[19..28].fill(0);
        // Non-0xFF trailing bytes in 0x8C00..0x9000 must not break reading 0x0C00 bytes.
        table[0x0C10] = 0xAB;

        let mut mock = MockTransport::new(ChipFamily::Esp32C3);
        mock.partition_table = Some(table);
        let seg = FlashSegment {
            label: "app0".into(),
            offset: 0x10000,
            size_bytes: 0x1000,
            filename: "app0.bin".into(),
        };
        let mut plan = base_plan(ChipFamily::Esp32C3);
        plan.segments = vec![seg.clone()];
        let data = make_valid_esp_image(ChipFamily::Esp32C3, 0x1000);
        let payload = SegmentPayload {
            segment: &seg,
            data: &data,
            expected_sha256: None,
        };
        let probe = mock.probe.clone();
        let res = validate_partition_fit(&mut mock, &plan, &[payload], &probe);
        assert!(matches!(res, Err(EspError::Guardrail(_))));

        // Valid app partition (type 0x00) at 0x10000 passes even with non-0xFF byte at 0x0C10.
        let mut app_table = mock_partition_table();
        app_table[0x0C10] = 0xAB;
        mock.partition_table = Some(app_table);
        assert!(validate_partition_fit(&mut mock, &plan, &[payload], &probe).is_ok());
    }

    #[test]
    fn validate_partition_fit_checks_0x8c00_to_0x10000_segments() {
        let mut mock = MockTransport::new(ChipFamily::Esp32C3);
        let probe = mock.probe.clone();

        // 0x8C00..0x9000 reserved tail is always refused.
        let tail_seg = FlashSegment {
            label: "tail".into(),
            offset: 0x8C00,
            size_bytes: 0x400,
            filename: "tail.bin".into(),
        };
        let mut plan = base_plan(ChipFamily::Esp32C3);
        plan.segments = vec![tail_seg.clone()];
        let small = vec![0x11u8; 0x400];
        let tail_payload = SegmentPayload {
            segment: &tail_seg,
            data: &small,
            expected_sha256: None,
        };
        assert!(matches!(
            validate_partition_fit(&mut mock, &plan, &[tail_payload], &probe),
            Err(EspError::Guardrail(_))
        ));

        // 0x9000 matching mock `nvs` partition (size 0x5000) passes when it fits.
        let nvs_seg = FlashSegment {
            label: "nvs".into(),
            offset: 0x9000,
            size_bytes: 0x1000,
            filename: "nvs.bin".into(),
        };
        plan.segments = vec![nvs_seg.clone()];
        let nvs_data = vec![0x22u8; 0x1000];
        let nvs_payload = SegmentPayload {
            segment: &nvs_seg,
            data: &nvs_data,
            expected_sha256: None,
        };
        assert!(validate_partition_fit(&mut mock, &plan, &[nvs_payload], &probe).is_ok());

        // Oversized 0x9000 segment (> 0x5000) is refused.
        let big_nvs_seg = FlashSegment {
            label: "nvs".into(),
            offset: 0x9000,
            size_bytes: 0x6000,
            filename: "nvs.bin".into(),
        };
        plan.segments = vec![big_nvs_seg.clone()];
        let big_nvs_data = vec![0x22u8; 0x6000];
        let big_nvs_payload = SegmentPayload {
            segment: &big_nvs_seg,
            data: &big_nvs_data,
            expected_sha256: None,
        };
        assert!(matches!(
            validate_partition_fit(&mut mock, &plan, &[big_nvs_payload], &probe),
            Err(EspError::Guardrail(_))
        ));

        // Unmatched offset 0xA000 is refused.
        let unaligned_seg = FlashSegment {
            label: "custom".into(),
            offset: 0xA000,
            size_bytes: 0x1000,
            filename: "custom.bin".into(),
        };
        plan.segments = vec![unaligned_seg.clone()];
        let unaligned_payload = SegmentPayload {
            segment: &unaligned_seg,
            data: &nvs_data,
            expected_sha256: None,
        };
        assert!(matches!(
            validate_partition_fit(&mut mock, &plan, &[unaligned_payload], &probe),
            Err(EspError::Guardrail(_))
        ));
    }

    #[test]
    fn backup_overwrite_cleans_temps_and_restores_on_manifest_rename_failure() {
        let dir_guard = TempDirGuard::new("nuflash-rollback");
        let out = dir_guard.path.join("backup.bin");
        let mut mock = MockTransport::new(ChipFamily::Esp32C3);
        let cancel = AtomicBool::new(false);

        // First backup creates backup.bin + backup.manifest.json cleanly.
        backup_flash_to_file_with_progress(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B921600,
            "x4",
            ChipFamily::Esp32C3,
            0,
            4096,
            &out,
            None,
            &cancel,
        )
        .unwrap();

        // Overwrite existing backup.bin and verify no leftover temp/rollback files remain.
        mock.flash_bytes.fill(0x33);
        let second = backup_flash_to_file_with_progress(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B921600,
            "x4",
            ChipFamily::Esp32C3,
            0,
            4096,
            &out,
            None,
            &cancel,
        )
        .unwrap();
        assert!(second.verify_file(&out).unwrap());
        let leftovers: Vec<_> = fs::read_dir(&dir_guard.path)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name().to_str().is_some_and(|n| {
                    n.contains("nuflash-tmp")
                        || n.contains("nuflash-rollback")
                        || n.contains("nuflash-manifest-tmp")
                })
            })
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");

        // Simulate manifest rename failure by replacing backup.manifest.json with a non-empty directory.
        let prev_bytes = fs::read(&out).unwrap();
        let manifest_path = manifest_path_for(&out);
        fs::remove_file(&manifest_path).unwrap();
        fs::create_dir_all(manifest_path.join("blocker")).unwrap();
        mock.flash_bytes.fill(0x77);

        let err = backup_flash_to_file_with_progress(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B921600,
            "x4",
            ChipFamily::Esp32C3,
            0,
            4096,
            &out,
            None,
            &cancel,
        )
        .unwrap_err();
        assert!(matches!(err, EspError::Io(_)));
        assert_eq!(
            fs::read(&out).unwrap(),
            prev_bytes,
            "rollback must restore previous .bin when manifest rename fails"
        );
    }

    #[test]
    fn pre_cancelled_flash_and_identify_abort_before_hashing_or_probing() {
        let plan = base_plan(ChipFamily::Esp32C3);
        let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
        let (proof, _proof_guard) = backup_proof(ChipFamily::Esp32C3);
        let mut mock = MockTransport::new(ChipFamily::Esp32C3);
        let cancel = AtomicBool::new(true);

        // Even with a mismatching expected_sha256, pre-cancellation aborts before hashing.
        let bad_hash = [SegmentPayload {
            segment: &plan.segments[0],
            data: &payload,
            expected_sha256: Some(
                "0000000000000000000000000000000000000000000000000000000000000000",
            ),
        }];
        assert!(matches!(
            execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &plan,
                &bad_hash,
                Some(&proof),
                None,
                &cancel,
            ),
            Err(EspError::Cancelled {
                stage: FlashStage::Idle
            })
        ));
        assert!(mock.written.is_empty());

        // Cancellable identify aborts cleanly without touching transport.
        mock.failures.connect = true;
        assert!(matches!(
            identify_device_with_transport_cancellable(
                &mut mock,
                "/dev/ttyACM0",
                BaudRate::B115200,
                &cancel,
            ),
            Err(EspError::Cancelled {
                stage: FlashStage::Connecting
            })
        ));
    }
}
