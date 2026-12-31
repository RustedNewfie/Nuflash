//! Core data structures, memory-map validation, streaming checksums, and safety checks for Nuflash.

pub mod image;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path};
use thiserror::Error;

/// Workspace package version derived from `Cargo.toml` (single source of truth).
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// ESP32 SPI flash sector alignment boundary (4 KB).
pub const FLASH_SECTOR_SIZE: u32 = 0x1000;

/// Standard ESP-IDF partition table offset on ESP32-C3 / S3 / S31 devices.
pub const DEFAULT_PARTITION_TABLE_OFFSET: u32 = 0x8000;

/// Stack buffer size (8 KB) for zero-allocation streaming SHA-256 hashing.
pub const STREAM_BUFFER_BYTES: usize = 8 * 1024;

/// Allowed SPI flash capacities for supported e-ink hardware profiles (1 MB to 32 MB).
pub const SUPPORTED_FLASH_SIZES: [u32; 6] = [
    1024 * 1024,
    2 * 1024 * 1024,
    4 * 1024 * 1024,
    8 * 1024 * 1024,
    16 * 1024 * 1024,
    32 * 1024 * 1024,
];

/// Windows reserved device base names disallowed as segment filenames.
const WINDOWS_RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn default_true() -> bool {
    true
}

/// Supported Espressif MCU targets for pocket e-ink readers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChipFamily {
    Esp32C3,
    Esp32S3,
    Esp32S31,
}

impl ChipFamily {
    pub fn as_str(&self) -> &'static str {
        match self {
            ChipFamily::Esp32C3 => "ESP32-C3",
            ChipFamily::Esp32S3 => "ESP32-S3",
            ChipFamily::Esp32S31 => "ESP32-S31",
        }
    }

    /// Second-stage bootloader offset for this chip family.
    pub fn bootloader_offset(&self) -> u32 {
        match self {
            ChipFamily::Esp32C3 => 0x0000,
            ChipFamily::Esp32S3 => 0x0000,
            ChipFamily::Esp32S31 => 0x0000,
        }
    }

    /// Whether the bundled `espflash` backend may attempt hardware
    /// flashing for this family. All catalog families are enabled since
    /// RS-02 phase 2, but none is hardware-verified yet: the first real
    /// flash on each family is a test, guarded by a mandatory verified
    /// full backup and read-back verification.
    pub fn supports_hardware_flash(&self) -> bool {
        true
    }
}

/// Supported serial flashing baud rates (serialized numerically for JSON parity).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum BaudRate {
    B115200 = 115_200,
    B460800 = 460_800,
    B921600 = 921_600,
}

impl BaudRate {
    pub fn as_u32(self) -> u32 {
        self as u32
    }

    pub fn from_u32(value: u32) -> Option<Self> {
        match value {
            115_200 => Some(BaudRate::B115200),
            460_800 => Some(BaudRate::B460800),
            921_600 => Some(BaudRate::B921600),
            _ => None,
        }
    }
}

impl Serialize for BaudRate {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u32(self.as_u32())
    }
}

impl<'de> Deserialize<'de> for BaudRate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = u32::deserialize(deserializer)?;
        BaudRate::from_u32(value).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "unsupported baud rate: {value} (expected 115200, 460800, or 921600)"
            ))
        })
    }
}

/// SPI flash transfer mode matching `esptool`/`espflash` header conventions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FlashMode {
    Qio,
    Qout,
    Dio,
    Dout,
}

/// SPI flash clock frequency matching `esptool`/`espflash` header conventions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FlashFreq {
    Mhz40,
    Mhz80,
}

/// Single contiguous flash segment to write or back up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlashSegment {
    pub label: String,
    pub offset: u32,
    pub size_bytes: u32,
    pub filename: String,
}

/// Full firmware plan validated before touching serial hardware.
///
/// Optional protocol parameters default safely so legacy JSON plans remain compatible.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlashPlan {
    pub chip: ChipFamily,
    pub target_chip: ChipFamily,
    pub flash_size_bytes: u32,
    pub baud_rate: BaudRate,
    pub erase_before_write: bool,
    pub verify_after_write: bool,
    pub repair_partitions: bool,
    pub user_accepted_risk: bool,
    pub segments: Vec<FlashSegment>,
    #[serde(default)]
    pub flash_mode: Option<FlashMode>,
    #[serde(default)]
    pub flash_freq: Option<FlashFreq>,
    #[serde(default = "default_true")]
    pub stub_enabled: bool,
    #[serde(default)]
    pub verify_only: bool,
}

/// RFC 3339 UTC timestamp (`YYYY-MM-DDTHH:MM:SSZ`), validated on
/// parse/deserialize. Replaces the direct `chrono` dependency
/// (NL2-15, unmaintained-warning surface); manifest JSON format is
/// unchanged, so legacy manifests still deserialize.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CreatedAtUtc(String);

impl CreatedAtUtc {
    pub fn now() -> Self {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        Self::from_unix_seconds(secs)
    }

    pub fn from_unix_seconds(secs: i64) -> Self {
        let days = secs.div_euclid(86_400);
        let tod = secs.rem_euclid(86_400);
        // Civil-from-days (Howard Hinnant's algorithm).
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = if m <= 2 { y + 1 } else { y };
        Self(format!(
            "{year:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
            tod / 3600,
            (tod % 3600) / 60,
            tod % 60
        ))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Seconds since Unix epoch, or `None` if somehow invalid
    /// (construction validates, so this is defensive).
    pub fn unix_seconds(&self) -> Option<i64> {
        let b = self.0.as_bytes();
        if b.len() != 20 {
            return None;
        }
        let num = |a: usize, n: usize| -> Option<i64> { self.0.get(a..a + n)?.parse().ok() };
        let (y, mo, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
        let (h, mi, sec) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
        // Days-from-civil (inverse of from_unix_seconds).
        let yy = if mo <= 2 { y - 1 } else { y };
        let era = yy.div_euclid(400);
        let yoe = yy.rem_euclid(400);
        let mp = if mo > 2 { mo - 3 } else { mo + 9 };
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        Some(days * 86_400 + h * 3600 + mi * 60 + sec)
    }
}

impl std::fmt::Display for CreatedAtUtc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::str::FromStr for CreatedAtUtc {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let b = s.as_bytes();
        let digit = |i: usize| b.get(i).is_some_and(|c| c.is_ascii_digit());
        let shape_ok = b.len() == 20
            && [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
                .iter()
                .all(|&i| digit(i))
            && b[4] == b'-'
            && b[7] == b'-'
            && b[10] == b'T'
            && b[13] == b':'
            && b[16] == b':'
            && b[19] == b'Z';
        if !shape_ok {
            return Err(format!("invalid RFC3339 UTC timestamp: {s}"));
        }
        let num = |a: usize, n: usize| s[a..a + n].parse::<i64>().unwrap_or(-1);
        let (y, mo, d) = (num(0, 4), num(5, 2), num(8, 2));
        let (h, mi, sec) = (num(11, 2), num(14, 2), num(17, 2));
        let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let dim = match mo {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => 0,
        };
        if !(1970..=9999).contains(&y)
            || dim == 0
            || !(1..=dim).contains(&d)
            || h > 23
            || mi > 59
            || sec > 60
        {
            return Err(format!("timestamp out of range: {s}"));
        }
        Ok(Self(s.to_string()))
    }
}

impl Serialize for CreatedAtUtc {
    fn serialize<S: Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        ser.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for CreatedAtUtc {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let s = String::deserialize(de)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// Backup metadata written beside each `.bin` dump.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupManifest {
    pub device_id: String,
    pub chip: ChipFamily,
    pub start_offset: u32,
    pub length_bytes: u64,
    pub sha256: String,
    pub created_at_utc: CreatedAtUtc,
    /// Commit generation binding `.bin`+manifest pair (NL2-13);
    /// `None` for legacy manifests.
    #[serde(default)]
    pub generation: Option<String>,
    pub nuflash_version: String,
    #[serde(default)]
    pub flash_size_bytes: Option<u32>,
    #[serde(default)]
    pub jedec_id: Option<u32>,
    #[serde(default)]
    pub mac_address: Option<String>,
}

impl BackupManifest {
    /// Verify a backup file on disk using streaming SHA-256 and exact length comparison.
    /// Rejects malformed SHA-256 digests without reading the file and rejects non-regular files.
    pub fn verify_file(&self, path: &Path) -> io::Result<bool> {
        if !is_valid_sha256_hex(&self.sha256) {
            return Ok(false);
        }
        let file = File::open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "backup path is not a regular file",
            ));
        }
        if meta.len() != self.length_bytes {
            return Ok(false);
        }
        let digest = sha256_reader(file)?;
        Ok(digest.eq_ignore_ascii_case(&self.sha256))
    }
}

/// Returns `true` if `value` is exactly 64 ASCII hexadecimal characters (upper- or lowercase).
/// Note: `StreamingSha256::finalize_hex` and `sha256_hex` always emit lowercase hex.
pub fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ValidationError {
    #[error("User must accept bricking risk disclaimer before flashing")]
    RiskNotAccepted,
    #[error("Target chip mismatch: image targets {expected}, reader is {actual}")]
    ChipMismatch { expected: String, actual: String },
    #[error("Unsupported SPI flash size: {size_bytes} bytes")]
    InvalidFlashSize { size_bytes: u32 },
    #[error("No flash segments specified")]
    EmptyPlan,
    #[error("Segment '{label}' has zero length")]
    ZeroLength { label: String },
    #[error("Segment '{label}' has invalid filename '{filename}'")]
    InvalidFilename { label: String, filename: String },
    #[error("Segment '{label}' offset {offset:#x} is not aligned to {alignment:#x} byte sector boundary")]
    MisalignedOffset {
        label: String,
        offset: u32,
        alignment: u32,
    },
    #[error("Segment '{label}' overflows 32-bit address space ({offset:#x} + {size_bytes:#x})")]
    IntegerOverflow {
        label: String,
        offset: u32,
        size_bytes: u32,
    },
    #[error("Segment '{label}' exceeds flash capacity ({end:#x} > {limit:#x})")]
    OutOfBounds { label: String, end: u32, limit: u32 },
    #[error("Segment '{a}' overlaps with segment '{b}'")]
    OverlappingSegments { a: String, b: String },
    #[error("Duplicate segment {field} '{value}' in flash plan")]
    DuplicateSegment { field: String, value: String },
    #[error("Conflicting flash plan options: {reason}")]
    ConflictingOptions { reason: String },
    #[error("Segment label must not be empty or whitespace-only")]
    EmptyLabel,
}

/// Reject empty filenames, path separators, traversal components, control bytes,
/// trailing dots, drive prefixes, and Windows reserved device names.
///
/// Legitimate multi-dot filenames such as `firmware..v2.bin` are accepted.
pub fn validate_segment_filename(filename: &str) -> bool {
    let trimmed = filename.trim();
    if trimmed.is_empty() || trimmed != filename {
        return false;
    }
    if trimmed.ends_with('.') {
        return false;
    }
    if trimmed.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '\u{200B}'..='\u{200F}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{FEFF}'
            )
            || matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
    }) {
        return false;
    }

    let mut component_count = 0usize;
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(_) => component_count += 1,
            Component::ParentDir
            | Component::CurDir
            | Component::RootDir
            | Component::Prefix(_) => return false,
        }
    }
    if component_count != 1 {
        return false;
    }

    let stem = trimmed.split('.').next().unwrap_or(trimmed);
    let upper_stem = stem.to_ascii_uppercase();
    !WINDOWS_RESERVED_NAMES.contains(&upper_stem.as_str())
}

/// Validate a flash plan before initiating any serial erase or write operation.
pub fn validate_flash_plan(plan: &FlashPlan) -> Result<(), ValidationError> {
    if !plan.user_accepted_risk {
        return Err(ValidationError::RiskNotAccepted);
    }
    if plan.chip != plan.target_chip {
        return Err(ValidationError::ChipMismatch {
            expected: plan.chip.as_str().to_string(),
            actual: plan.target_chip.as_str().to_string(),
        });
    }
    if !SUPPORTED_FLASH_SIZES.contains(&plan.flash_size_bytes) {
        return Err(ValidationError::InvalidFlashSize {
            size_bytes: plan.flash_size_bytes,
        });
    }
    if plan.verify_only && (plan.erase_before_write || plan.repair_partitions) {
        return Err(ValidationError::ConflictingOptions {
            reason: "verify_only cannot be combined with erase_before_write or repair_partitions"
                .to_string(),
        });
    }
    if plan.segments.is_empty() {
        return Err(ValidationError::EmptyPlan);
    }

    // Sort references and borrow lowercase keys when possible to avoid unnecessary cloning.
    let mut sorted: Vec<&FlashSegment> = plan.segments.iter().collect();
    sorted.sort_by_key(|s| s.offset);
    let mut seen_labels: HashSet<Cow<'_, str>> = HashSet::with_capacity(sorted.len());
    let mut seen_filenames: HashSet<Cow<'_, str>> = HashSet::with_capacity(sorted.len());

    for (idx, seg) in sorted.iter().enumerate() {
        let trimmed_label = seg.label.trim();
        if trimmed_label.is_empty() {
            return Err(ValidationError::EmptyLabel);
        }
        if seg.size_bytes == 0 {
            return Err(ValidationError::ZeroLength {
                label: seg.label.clone(),
            });
        }
        if !validate_segment_filename(&seg.filename) {
            return Err(ValidationError::InvalidFilename {
                label: seg.label.clone(),
                filename: seg.filename.clone(),
            });
        }
        let norm_label: Cow<'_, str> = if trimmed_label
            .bytes()
            .all(|b| b.is_ascii() && !b.is_ascii_uppercase())
        {
            Cow::Borrowed(trimmed_label)
        } else {
            Cow::Owned(trimmed_label.to_lowercase())
        };
        let is_bootloader = norm_label == "bootloader";
        if !seen_labels.insert(norm_label) {
            return Err(ValidationError::DuplicateSegment {
                field: "label".to_string(),
                value: seg.label.clone(),
            });
        }
        let norm_filename: Cow<'_, str> = if seg
            .filename
            .bytes()
            .all(|b| b.is_ascii() && !b.is_ascii_uppercase())
        {
            Cow::Borrowed(seg.filename.as_str())
        } else {
            Cow::Owned(seg.filename.to_lowercase())
        };
        if !seen_filenames.insert(norm_filename) {
            return Err(ValidationError::DuplicateSegment {
                field: "filename".to_string(),
                value: seg.filename.clone(),
            });
        }
        if is_bootloader && seg.offset != plan.target_chip.bootloader_offset() {
            return Err(ValidationError::ConflictingOptions {
                reason: format!(
                    "bootloader offset {:#x} does not match expected {:#x} for {}",
                    seg.offset,
                    plan.target_chip.bootloader_offset(),
                    plan.target_chip.as_str()
                ),
            });
        }
        if seg.offset % FLASH_SECTOR_SIZE != 0 {
            return Err(ValidationError::MisalignedOffset {
                label: seg.label.clone(),
                offset: seg.offset,
                alignment: FLASH_SECTOR_SIZE,
            });
        }

        let end = seg.offset.checked_add(seg.size_bytes).ok_or_else(|| {
            ValidationError::IntegerOverflow {
                label: seg.label.clone(),
                offset: seg.offset,
                size_bytes: seg.size_bytes,
            }
        })?;

        if end > plan.flash_size_bytes {
            return Err(ValidationError::OutOfBounds {
                label: seg.label.clone(),
                end,
                limit: plan.flash_size_bytes,
            });
        }

        if idx > 0 {
            let prev = sorted[idx - 1];
            let prev_end = prev.offset.checked_add(prev.size_bytes).ok_or_else(|| {
                ValidationError::IntegerOverflow {
                    label: prev.label.clone(),
                    offset: prev.offset,
                    size_bytes: prev.size_bytes,
                }
            })?;
            if prev_end > seg.offset {
                return Err(ValidationError::OverlappingSegments {
                    a: prev.label.clone(),
                    b: seg.label.clone(),
                });
            }
        }
    }

    Ok(())
}

/// Optional strict guard ensuring a bootloader image cannot collide with the standard
/// `0x8000` partition table offset even when `partitions` is omitted from the plan.
pub fn validate_bootloader_partition_guard(
    bootloader: &FlashSegment,
    partition_table_offset: u32,
) -> Result<(), ValidationError> {
    let end = bootloader
        .offset
        .checked_add(bootloader.size_bytes)
        .ok_or_else(|| ValidationError::IntegerOverflow {
            label: bootloader.label.clone(),
            offset: bootloader.offset,
            size_bytes: bootloader.size_bytes,
        })?;
    if end > partition_table_offset {
        return Err(ValidationError::OverlappingSegments {
            a: bootloader.label.clone(),
            b: format!("partition_table@{partition_table_offset:#x}"),
        });
    }
    Ok(())
}

/// Verify that an application payload fits within its target partition slot size.
pub fn validate_app_slot_fit(
    label: &str,
    app_size_bytes: u32,
    slot_size_bytes: u32,
) -> Result<(), ValidationError> {
    if app_size_bytes == 0 {
        return Err(ValidationError::ZeroLength {
            label: label.to_string(),
        });
    }
    if app_size_bytes > slot_size_bytes {
        return Err(ValidationError::OutOfBounds {
            label: label.to_string(),
            end: app_size_bytes,
            limit: slot_size_bytes,
        });
    }
    Ok(())
}

/// Incremental SHA-256 hasher wrapper so downstream crates can hash streamed backups
/// without taking a direct `sha2`/`hex` dependency.
pub struct StreamingSha256 {
    hasher: Sha256,
}

impl std::fmt::Debug for StreamingSha256 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamingSha256").finish_non_exhaustive()
    }
}

impl Default for StreamingSha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamingSha256 {
    pub fn new() -> Self {
        Self {
            hasher: Sha256::new(),
        }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.hasher.update(bytes);
    }

    pub fn finalize_hex(self) -> String {
        hex::encode(self.hasher.finalize())
    }
}

/// Compute lowercase hex SHA-256 digest of a byte slice.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = StreamingSha256::new();
    hasher.update(bytes);
    hasher.finalize_hex()
}

/// Compute lowercase hex SHA-256 digest from any `Read` stream using a caller-supplied buffer.
pub fn sha256_reader_with_buf<R: Read>(mut reader: R, buf: &mut [u8]) -> io::Result<String> {
    if buf.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "SHA-256 read buffer must not be empty",
        ));
    }
    let mut hasher = StreamingSha256::new();
    loop {
        let n = match reader.read(buf) {
            Ok(0) => break,
            Ok(read) => read,
            Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

/// Compute lowercase hex SHA-256 digest from any `Read` stream using an 8 KB stack buffer
/// (zero heap allocations).
pub fn sha256_reader<R: Read>(reader: R) -> io::Result<String> {
    let mut buf = [0u8; STREAM_BUFFER_BYTES];
    sha256_reader_with_buf(reader, &mut buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn sample_plan() -> FlashPlan {
        FlashPlan {
            chip: ChipFamily::Esp32C3,
            target_chip: ChipFamily::Esp32C3,
            flash_size_bytes: 0x100_0000, // 16 MB
            baud_rate: BaudRate::B921600,
            erase_before_write: false,
            verify_after_write: true,
            repair_partitions: false,
            user_accepted_risk: true,
            flash_mode: Some(FlashMode::Dio),
            flash_freq: Some(FlashFreq::Mhz80),
            stub_enabled: true,
            verify_only: false,
            segments: vec![
                FlashSegment {
                    label: "bootloader".into(),
                    offset: 0x0000,
                    size_bytes: 0x4800,
                    filename: "bootloader.bin".into(),
                },
                FlashSegment {
                    label: "partitions".into(),
                    offset: 0x8000,
                    size_bytes: 0x0C00,
                    filename: "partitions.bin".into(),
                },
                FlashSegment {
                    label: "app0".into(),
                    offset: 0x10000,
                    size_bytes: 0x35_0000,
                    filename: "firmware.bin".into(),
                },
            ],
        }
    }

    #[test]
    fn valid_split_plan_passes() {
        assert_eq!(validate_flash_plan(&sample_plan()), Ok(()));
    }

    #[test]
    fn blocks_without_risk_acceptance() {
        let mut plan = sample_plan();
        plan.user_accepted_risk = false;
        assert_eq!(
            validate_flash_plan(&plan),
            Err(ValidationError::RiskNotAccepted)
        );
    }

    #[test]
    fn detects_chip_mismatch() {
        let mut plan = sample_plan();
        plan.target_chip = ChipFamily::Esp32S3;
        assert!(matches!(
            validate_flash_plan(&plan),
            Err(ValidationError::ChipMismatch { .. })
        ));
    }

    #[test]
    fn detects_overlapping_segments() {
        let mut plan = sample_plan();
        plan.segments[0].size_bytes = 0x9000;
        assert!(matches!(
            validate_flash_plan(&plan),
            Err(ValidationError::OverlappingSegments { .. })
        ));
    }

    #[test]
    fn detects_out_of_bounds_image() {
        let mut plan = sample_plan();
        plan.flash_size_bytes = 0x20_0000; // 2 MB
        assert!(matches!(
            validate_flash_plan(&plan),
            Err(ValidationError::OutOfBounds { .. })
        ));
    }

    #[test]
    fn detects_integer_overflow() {
        let mut plan = sample_plan();
        plan.segments = vec![FlashSegment {
            label: "overflow".into(),
            offset: 0xFFFF_F000,
            size_bytes: 0x2000,
            filename: "bad.bin".into(),
        }];
        assert!(matches!(
            validate_flash_plan(&plan),
            Err(ValidationError::IntegerOverflow { .. })
        ));
    }

    #[test]
    fn detects_misaligned_offset_and_invalid_flash_size() {
        let mut misaligned = sample_plan();
        misaligned.segments[1].offset = 0x8005;
        assert!(matches!(
            validate_flash_plan(&misaligned),
            Err(ValidationError::MisalignedOffset { .. })
        ));

        let mut bad_flash = sample_plan();
        bad_flash.flash_size_bytes = 0;
        assert!(matches!(
            validate_flash_plan(&bad_flash),
            Err(ValidationError::InvalidFlashSize { size_bytes: 0 })
        ));
    }

    #[test]
    fn rejects_invalid_and_reserved_filenames_and_allows_double_dots() {
        for bad in [
            "",
            " ",
            "../evil.bin",
            "/etc/passwd",
            "dir\\fw.bin",
            "C:fw.bin",
            "..",
            ".",
            "CON",
            "nul.bin",
            "COM1",
            "lpt9.dat",
            "firmware.bin.",
            "bad\0name.bin",
            "bad\nname.bin",
            "bad<name.bin",
            "bad>name.bin",
            "bad\"name.bin",
            "bad|name.bin",
            "bad?name.bin",
            "bad*name.bin",
            "bad\x7fname.bin",
        ] {
            let mut plan = sample_plan();
            plan.segments[0].filename = bad.into();
            assert!(
                matches!(
                    validate_flash_plan(&plan),
                    Err(ValidationError::InvalidFilename { .. })
                ),
                "expected InvalidFilename for '{bad}'"
            );
        }

        assert!(validate_segment_filename("firmware..v2.bin"));
        assert!(validate_segment_filename("crosspoint-1.2.3.bin"));
    }

    #[test]
    fn rejects_duplicate_labels_filenames_and_conflicting_verify_only_flags() {
        let mut dup_label = sample_plan();
        dup_label.segments[1].label = "APP0".into();
        assert!(matches!(
            validate_flash_plan(&dup_label),
            Err(ValidationError::DuplicateSegment { ref field, .. }) if field == "label"
        ));

        let mut dup_file = sample_plan();
        dup_file.segments[1].filename = "FIRMWARE.BIN".into();
        assert!(matches!(
            validate_flash_plan(&dup_file),
            Err(ValidationError::DuplicateSegment { ref field, .. }) if field == "filename"
        ));

        let mut conflict_erase = sample_plan();
        conflict_erase.verify_only = true;
        conflict_erase.erase_before_write = true;
        assert!(matches!(
            validate_flash_plan(&conflict_erase),
            Err(ValidationError::ConflictingOptions { .. })
        ));

        let mut conflict_repair = sample_plan();
        conflict_repair.verify_only = true;
        conflict_repair.repair_partitions = true;
        assert!(matches!(
            validate_flash_plan(&conflict_repair),
            Err(ValidationError::ConflictingOptions { .. })
        ));

        let mut blank_label = sample_plan();
        blank_label.segments[0].label = "   ".into();
        assert_eq!(
            validate_flash_plan(&blank_label),
            Err(ValidationError::EmptyLabel)
        );
    }

    #[test]
    fn validates_bootloader_guard_and_app_slot_fit() {
        let ok_boot = FlashSegment {
            label: "bootloader".into(),
            offset: 0,
            size_bytes: 0x6000,
            filename: "bootloader.bin".into(),
        };
        assert_eq!(
            validate_bootloader_partition_guard(&ok_boot, DEFAULT_PARTITION_TABLE_OFFSET),
            Ok(())
        );
        let big_boot = FlashSegment {
            size_bytes: 0x9000,
            ..ok_boot
        };
        assert!(matches!(
            validate_bootloader_partition_guard(&big_boot, DEFAULT_PARTITION_TABLE_OFFSET),
            Err(ValidationError::OverlappingSegments { .. })
        ));

        assert_eq!(validate_app_slot_fit("app0", 1024, 2048), Ok(()));
        assert!(matches!(
            validate_app_slot_fit("app0", 0, 2048),
            Err(ValidationError::ZeroLength { .. })
        ));
        assert!(matches!(
            validate_app_slot_fit("app0", 4096, 2048),
            Err(ValidationError::OutOfBounds { .. })
        ));
    }

    #[test]
    fn backup_manifest_rejects_malformed_sha256_and_directory() {
        let bad_manifest = BackupManifest {
            device_id: "xteink-x4".into(),
            chip: ChipFamily::Esp32C3,
            start_offset: 0,
            length_bytes: 0,
            sha256: "not-hex".into(),
            created_at_utc: CreatedAtUtc::now(),
            generation: None,
            nuflash_version: APP_VERSION.into(),
            flash_size_bytes: Some(16 * 1024 * 1024),
            jedec_id: None,
            mac_address: None,
        };
        assert!(matches!(
            bad_manifest.verify_file(Path::new("/nonexistent")),
            Ok(false)
        ));

        let valid_hex_manifest = BackupManifest {
            sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
            ..bad_manifest
        };
        assert!(valid_hex_manifest.verify_file(Path::new(".")).is_err());
    }

    #[test]
    fn sha256_reader_with_buf_rejects_empty_buffer_and_matches_stream() {
        let data = vec![0xA5u8; STREAM_BUFFER_BYTES * 2 + 137];
        assert!(sha256_reader_with_buf(Cursor::new(&data), &mut []).is_err());
        let mut small_buf = [0u8; 64];
        assert_eq!(
            sha256_reader_with_buf(Cursor::new(&data), &mut small_buf).unwrap(),
            sha256_hex(&data)
        );
    }

    #[test]
    fn app_version_matches_cargo_pkg() {
        assert_eq!(APP_VERSION, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn bootloader_offset_and_s31_capability() {
        assert_eq!(ChipFamily::Esp32C3.bootloader_offset(), 0);
        assert_eq!(ChipFamily::Esp32S3.bootloader_offset(), 0);
        assert_eq!(ChipFamily::Esp32S31.bootloader_offset(), 0);
        assert!(ChipFamily::Esp32C3.supports_hardware_flash());
        assert!(ChipFamily::Esp32S3.supports_hardware_flash());
        assert!(ChipFamily::Esp32S31.supports_hardware_flash());
    }

    #[test]
    fn baud_rate_from_u32_round_trips() {
        for rate in [BaudRate::B115200, BaudRate::B460800, BaudRate::B921600] {
            assert_eq!(BaudRate::from_u32(rate.as_u32()), Some(rate));
        }
        assert_eq!(BaudRate::from_u32(57_600), None);
    }

    #[test]
    fn sha256_matches_known_vectors() {
        // NF-01: corrected digest for b"nuflash" plus NIST vectors.
        assert_eq!(
            sha256_hex(b"nuflash"),
            "463facf5f8bb52c70277548f8671cbfda65a1829e76355fdf2dc9a8880eef1f0"
        );
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn sha256_reader_matches_slice_hash() {
        let data = vec![0xA5u8; STREAM_BUFFER_BYTES * 2 + 137];
        assert_eq!(
            sha256_reader(Cursor::new(&data)).unwrap(),
            sha256_hex(&data)
        );
    }

    #[test]
    fn deterministic_property_invariants_for_segments() {
        // Zero-dependency seeded PRNG invariant check (NF-26).
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            seed
        };

        let flash_size = 16 * 1024 * 1024u32;
        for _ in 0..250 {
            let count = (next() % 5) as usize;
            let mut segments = Vec::with_capacity(count);
            for idx in 0..count {
                let offset = ((next() % 4096) as u32) * FLASH_SECTOR_SIZE;
                let size_bytes = ((next() % 1024) as u32 + 1) * FLASH_SECTOR_SIZE;
                segments.push(FlashSegment {
                    label: format!("seg{idx}"),
                    offset,
                    size_bytes,
                    filename: format!("seg{idx}.bin"),
                });
            }

            let plan = FlashPlan {
                chip: ChipFamily::Esp32S3,
                target_chip: ChipFamily::Esp32S3,
                flash_size_bytes: flash_size,
                baud_rate: BaudRate::B921600,
                erase_before_write: false,
                verify_after_write: true,
                repair_partitions: false,
                user_accepted_risk: true,
                flash_mode: None,
                flash_freq: None,
                stub_enabled: true,
                verify_only: false,
                segments: segments.clone(),
            };

            let mut reversed = plan.clone();
            reversed.segments.reverse();
            assert_eq!(
                validate_flash_plan(&plan).is_ok(),
                validate_flash_plan(&reversed).is_ok(),
                "validation outcome must be invariant to segment ordering"
            );

            if validate_flash_plan(&plan).is_ok() {
                let mut sorted = segments;
                sorted.sort_by_key(|s| s.offset);
                for pair in sorted.windows(2) {
                    assert!(
                        pair[0].offset.checked_add(pair[0].size_bytes).unwrap() <= pair[1].offset
                    );
                }
                for seg in &sorted {
                    assert!(seg.offset.checked_add(seg.size_bytes).unwrap() <= flash_size);
                }
            }
        }
    }

    #[test]
    fn rejects_bootloader_at_wrong_offset() {
        let mut plan = sample_plan();
        plan.segments[0].offset = 0x1000;
        assert!(matches!(
            validate_flash_plan(&plan),
            Err(ValidationError::ConflictingOptions { .. })
        ));
    }

    #[test]
    fn sha256_reader_retries_on_interrupted() {
        struct FlakyReader<'a> {
            data: &'a [u8],
            pos: usize,
            interrupted_once: bool,
        }
        impl Read for FlakyReader<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if !self.interrupted_once {
                    self.interrupted_once = true;
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "EINTR"));
                }
                let remaining = &self.data[self.pos..];
                let take = remaining.len().min(buf.len());
                buf[..take].copy_from_slice(&remaining[..take]);
                self.pos += take;
                Ok(take)
            }
        }
        let sample = b"nuflash-interrupted-test";
        let reader = FlakyReader {
            data: sample,
            pos: 0,
            interrupted_once: false,
        };
        assert_eq!(sha256_reader(reader).unwrap(), sha256_hex(sample));
    }

    #[test]
    fn is_valid_sha256_hex_accepts_upper_and_lower_only() {
        let lower = sha256_hex(b"abc");
        let upper = lower.to_ascii_uppercase();
        assert!(is_valid_sha256_hex(&lower));
        assert!(is_valid_sha256_hex(&upper));
        assert!(!is_valid_sha256_hex(&lower[..63]));
        assert!(!is_valid_sha256_hex(&format!("{}g", &lower[..63])));
    }

    #[test]
    fn validate_segment_filename_rejects_unicode_control_and_bidi_chars() {
        assert!(!validate_segment_filename("fw\u{202E}nib.exe"));
        assert!(!validate_segment_filename("fw\u{200B}.bin"));
        assert!(!validate_segment_filename("\u{FEFF}fw.bin"));
        assert!(!validate_segment_filename("fw\u{0085}.bin"));
        assert!(validate_segment_filename("firmware..v2.bin"));
    }

    #[test]
    fn created_at_utc_roundtrip_and_validation_nl2_15() {
        assert_eq!(
            CreatedAtUtc::from_unix_seconds(0).as_str(),
            "1970-01-01T00:00:00Z"
        );
        // 2024-02-29 leap day, known epoch 1709164800.
        assert_eq!(
            CreatedAtUtc::from_unix_seconds(1_709_164_800).as_str(),
            "2024-02-29T00:00:00Z"
        );
        let parsed: CreatedAtUtc = "2026-12-29T00:00:00Z".parse().unwrap();
        assert_eq!(parsed.unix_seconds(), Some(1_798_502_400));
        assert_eq!(
            CreatedAtUtc::from_unix_seconds(parsed.unix_seconds().unwrap()),
            parsed
        );
        for bad in [
            "2026-13-01T00:00:00Z",
            "2023-02-29T00:00:00Z",
            "2026-12-29 00:00:00Z",
            "2026-12-29T24:00:00Z",
            "not-a-date",
            "2026-12-29T00:00:00+01:00",
        ] {
            assert!(bad.parse::<CreatedAtUtc>().is_err(), "{bad}");
        }
        // Legacy manifest JSON (no generation) still deserializes.
        let legacy = r#"{"device_id":"x","chip":"esp32-c3","start_offset":0,"length_bytes":1,"sha256":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855","created_at_utc":"2026-12-29T00:00:00Z","nuflash_version":"0.0.3-beta"}"#;
        let manifest: BackupManifest = serde_json::from_str(legacy).unwrap();
        assert_eq!(manifest.generation, None);
        assert_eq!(manifest.created_at_utc, parsed);
    }
}
