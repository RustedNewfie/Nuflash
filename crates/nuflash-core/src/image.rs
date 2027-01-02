//! ESP-IDF binary image header and partition-table validation (zero extra dependencies).

use crate::{sha256_hex, ChipFamily, DEFAULT_PARTITION_TABLE_OFFSET, FLASH_SECTOR_SIZE};
use std::collections::HashSet;
use thiserror::Error;

/// Standard ESP-IDF application/bootloader image magic byte.
pub const ESP_IMAGE_MAGIC: u8 = 0xE9;

/// Maximum number of segments allowed in a standard ESP-IDF image.
pub const ESP_IMAGE_MAX_SEGMENTS: u8 = 16;

/// Standard ESP-IDF partition entry magic bytes (little-endian 0x50AA).
pub const ESP_PARTITION_MAGIC: [u8; 2] = [0xAA, 0x50];

/// ESP-IDF MD5 checksum entry magic bytes.
pub const ESP_PARTITION_MD5_MAGIC: [u8; 2] = [0xEB, 0xEB];

/// Minimum ESP-IDF extended image header size (24 bytes).
pub const ESP_IMAGE_HEADER_LEN: usize = 24;

/// Size of a single ESP-IDF partition entry in bytes.
pub const ESP_PARTITION_ENTRY_LEN: usize = 32;

/// Size of a single ESP-IDF image segment header (`load_addr: u32`, `data_len: u32`).
pub const ESP_SEGMENT_HEADER_LEN: usize = 8;

/// Alignment required for ESP-IDF `app` partition offsets (64 KB).
pub const ESP_APP_PARTITION_ALIGN: u32 = 0x10000;

/// ESP-IDF partition type identifier for application partitions.
pub const ESP_PARTITION_TYPE_APP: u8 = 0x00;

/// Minimum safe offset for ESP-IDF partition entries (after `0x8000` partition table sector).
pub const ESP_MIN_PARTITION_OFFSET: u32 = 0x9000;

/// Standard ESP-IDF partition table binary region size (`0x0C00` = 3072 bytes = 96 entries).
pub const ESP_PARTITION_TABLE_SIZE: usize = 0x0C00;

/// Parsed subset of an ESP-IDF image header used for pre-flash safety checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EspImageHeader {
    pub magic: u8,
    pub segment_count: u8,
    pub flash_mode: u8,
    pub flash_size_freq: u8,
    pub chip_id: u16,
}

impl EspImageHeader {
    /// Flash capacity encoded in the header size nibble
    /// (0=1 MiB, 1=2 MiB, 2=4 MiB, 3=8 MiB, 4=16 MiB, 5=32 MiB, 6=64 MiB).
    pub fn flash_size_bytes(&self) -> Option<u32> {
        match self.flash_size_freq >> 4 {
            0 => Some(1024 * 1024),
            1 => Some(2 * 1024 * 1024),
            2 => Some(4 * 1024 * 1024),
            3 => Some(8 * 1024 * 1024),
            4 => Some(16 * 1024 * 1024),
            5 => Some(32 * 1024 * 1024),
            6 => Some(64 * 1024 * 1024),
            _ => None,
        }
    }

    /// Returns the detected `ChipFamily` if `chip_id` maps to a supported MCU.
    pub fn detected_chip(&self) -> Option<ChipFamily> {
        match self.chip_id {
            // Espressif ROM chip IDs: ESP32-C3 = 5, ESP32-S3 = 9,
            // ESP32-S31 = 32 (espflash 4.7 `Chip::id()`).
            5 => Some(ChipFamily::Esp32C3),
            9 => Some(ChipFamily::Esp32S3),
            32 => Some(ChipFamily::Esp32S31),
            _ => None,
        }
    }
}

/// Parsed ESP-IDF partition table entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartitionEntry {
    pub part_type: u8,
    pub subtype: u8,
    pub offset: u32,
    pub size: u32,
    pub label: String,
    pub flags: u32,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ImageParseError {
    #[error("Image buffer too short for ESP-IDF header ({actual} < {min} bytes)")]
    TooShort { actual: usize, min: usize },
    #[error("Invalid ESP-IDF image magic byte: expected {expected:#04x}, got {actual:#04x}")]
    InvalidMagic { expected: u8, actual: u8 },
    #[error("Invalid ESP-IDF image flash mode {actual} (expected 0..=3)")]
    InvalidFlashMode { actual: u8 },
    #[error("Invalid ESP-IDF image flash size/frequency byte {actual:#04x}")]
    InvalidFlashSizeFreq { actual: u8 },
    #[error("Invalid ESP-IDF image segment count {actual} (expected 1..={max})")]
    InvalidSegmentCount { actual: u8, max: u8 },
    #[error("Image chip ID {actual} ({detected}) does not match target reader {expected}")]
    ChipIdMismatch {
        actual: u16,
        detected: String,
        expected: String,
    },
    #[error("ESP-IDF image segment {index} truncated or exceeds buffer bounds")]
    TruncatedImage { index: u8 },
    #[error("ESP-IDF image checksum mismatch: expected {expected:#04x}, got {actual:#04x}")]
    InvalidChecksum { expected: u8, actual: u8 },
    #[error("ESP-IDF image appended SHA-256 footer mismatch")]
    InvalidAppendedSha256,
    #[error("Partition table buffer too short ({actual} < {min} bytes)")]
    PartitionTableTooShort { actual: usize, min: usize },
    #[error("Partition table length {len} is not a multiple of {entry_len} bytes")]
    MisalignedPartitionTable { len: usize, entry_len: usize },
    #[error("Invalid partition table magic bytes at offset {offset:#x}")]
    InvalidPartitionMagic { offset: usize },
    #[error("Partition table MD5 checksum entry invalid at offset {offset:#x}")]
    InvalidPartitionMd5 { offset: usize },
    #[error("Partition '{label}' has zero size")]
    ZeroPartitionSize { label: String },
    #[error("Partition '{label}' overflows 32-bit address space ({offset:#x} + {size:#x})")]
    PartitionOverflow {
        label: String,
        offset: u32,
        size: u32,
    },
    #[error("Partition '{label}' offset {offset:#x} is not aligned to {alignment:#x} bytes")]
    MisalignedPartitionOffset {
        label: String,
        offset: u32,
        alignment: u32,
    },
    #[error("Partition '{a}' overlaps with partition '{b}'")]
    OverlappingPartitions { a: String, b: String },
    #[error("No valid partition entries found in partition table")]
    EmptyPartitionTable,
    #[error("ESP-IDF image checksum padding contains unexpected non-zero bytes")]
    InvalidPadding,
    #[error("ESP-IDF image contains unexpected non-0xFF trailing byte at offset {offset:#x}")]
    TrailingBytes { offset: usize },
    #[error("Partition '{label}' offset {offset:#x} overlaps reserved boot/table region (< {min_offset:#x})")]
    ReservedPartitionOffset {
        label: String,
        offset: u32,
        min_offset: u32,
    },
    #[error("Duplicate partition label '{label}' in partition table")]
    DuplicatePartitionLabel { label: String },
    #[error("Incomplete merged image: {reason}")]
    IncompleteMergedImage { reason: String },
    #[error("Image header flash size {header_bytes} B does not match device flash size {expected_bytes} B")]
    FlashSizeMismatch {
        header_bytes: u32,
        expected_bytes: u32,
    },
}

/// Coverage summary for a complete merged image (NL2-02): how much of
/// the device flash the image overwrites and how much old content
/// beyond the image end stays untouched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedImageInfo {
    pub header: EspImageHeader,
    pub image_len_bytes: usize,
    pub flash_size_bytes: u32,
    pub app_partition_count: usize,
    pub partitions: Vec<PartitionEntry>,
}

impl MergedImageInfo {
    /// Bytes beyond the image end that keep their previous flash content.
    pub fn untouched_tail_bytes(&self) -> u64 {
        u64::from(self.flash_size_bytes).saturating_sub(self.image_len_bytes as u64)
    }

    /// Whole-percent flash coverage of the image (0..=100).
    pub fn coverage_percent(&self) -> u32 {
        if self.flash_size_bytes == 0 {
            return 0;
        }
        ((self.image_len_bytes as u64).saturating_mul(100) / u64::from(self.flash_size_bytes))
            as u32
    }
}

/// Parse an ESP-IDF image header from the leading bytes of a bootloader or app binary.
pub fn parse_esp_image_header(bytes: &[u8]) -> Result<EspImageHeader, ImageParseError> {
    if bytes.len() < ESP_IMAGE_HEADER_LEN {
        return Err(ImageParseError::TooShort {
            actual: bytes.len(),
            min: ESP_IMAGE_HEADER_LEN,
        });
    }

    let magic = bytes[0];
    if magic != ESP_IMAGE_MAGIC {
        return Err(ImageParseError::InvalidMagic {
            expected: ESP_IMAGE_MAGIC,
            actual: magic,
        });
    }

    let segment_count = bytes[1];
    if segment_count == 0 || segment_count > ESP_IMAGE_MAX_SEGMENTS {
        return Err(ImageParseError::InvalidSegmentCount {
            actual: segment_count,
            max: ESP_IMAGE_MAX_SEGMENTS,
        });
    }

    let flash_mode = bytes[2];
    let flash_size_freq = bytes[3];
    // ESP-IDF image header: flash_mode 0..=3 (QIO, QOUT, DIO, DOUT).
    if flash_mode > 3 {
        return Err(ImageParseError::InvalidFlashMode { actual: flash_mode });
    }
    // High nibble encodes flash size (0=1MB .. 6=64MB), low nibble encodes freq (0=40M,1=26M,2=20M,0xF=80M).
    let flash_size_code = flash_size_freq >> 4;
    let flash_freq_code = flash_size_freq & 0x0F;
    if flash_size_code > 6 || !matches!(flash_freq_code, 0 | 1 | 2 | 0x0F) {
        return Err(ImageParseError::InvalidFlashSizeFreq {
            actual: flash_size_freq,
        });
    }

    let chip_id = u16::from_le_bytes([bytes[12], bytes[13]]);
    Ok(EspImageHeader {
        magic,
        segment_count,
        flash_mode,
        flash_size_freq,
        chip_id,
    })
}

/// Returns whether the ESP-IDF extended header requests a trailing 32-byte SHA-256 footer.
/// Rejects reserved header values (`>= 2`) consistently with `verify_esp_image_integrity`.
pub fn has_appended_sha256(bytes: &[u8]) -> Result<bool, ImageParseError> {
    let _ = parse_esp_image_header(bytes)?;
    match bytes[23] {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(ImageParseError::InvalidAppendedSha256),
    }
}

/// Verify header, segment bounds, XOR checksum, and optional appended SHA-256 footer.
/// Returns the parsed header and the byte offset immediately after the image content.
fn verify_esp_image_body(bytes: &[u8]) -> Result<(EspImageHeader, usize), ImageParseError> {
    let header = parse_esp_image_header(bytes)?;
    let mut cursor = ESP_IMAGE_HEADER_LEN;
    let mut xor_acc: u8 = 0xEF;

    for idx in 0..header.segment_count {
        let seg_end = cursor
            .checked_add(ESP_SEGMENT_HEADER_LEN)
            .ok_or(ImageParseError::TruncatedImage { index: idx })?;
        if seg_end > bytes.len() {
            return Err(ImageParseError::TruncatedImage { index: idx });
        }
        let data_len = u32::from_le_bytes([
            bytes[cursor + 4],
            bytes[cursor + 5],
            bytes[cursor + 6],
            bytes[cursor + 7],
        ]) as usize;
        cursor = seg_end;

        let payload_end = cursor
            .checked_add(data_len)
            .ok_or(ImageParseError::TruncatedImage { index: idx })?;
        if payload_end > bytes.len() {
            return Err(ImageParseError::TruncatedImage { index: idx });
        }
        for &b in &bytes[cursor..payload_end] {
            xor_acc ^= b;
        }
        cursor = payload_end;
    }

    // Checksum byte is stored at the last byte of the 16-byte-aligned block.
    let checksum_offset =
        cursor
            .checked_add(16)
            .map(|v| v & !0x0F)
            .ok_or(ImageParseError::TruncatedImage {
                index: header.segment_count.saturating_sub(1),
            })?;
    let checksum_idx = checksum_offset
        .checked_sub(1)
        .ok_or(ImageParseError::TruncatedImage {
            index: header.segment_count.saturating_sub(1),
        })?;
    if checksum_idx >= bytes.len() {
        return Err(ImageParseError::TruncatedImage {
            index: header.segment_count.saturating_sub(1),
        });
    }
    if bytes[cursor..checksum_idx].iter().any(|&b| b != 0x00) {
        return Err(ImageParseError::InvalidPadding);
    }
    let expected_checksum = bytes[checksum_idx];
    if xor_acc != expected_checksum {
        return Err(ImageParseError::InvalidChecksum {
            expected: expected_checksum,
            actual: xor_acc,
        });
    }

    let after_checksum = checksum_idx
        .checked_add(1)
        .ok_or(ImageParseError::TruncatedImage {
            index: header.segment_count.saturating_sub(1),
        })?;
    let content_end = match bytes[23] {
        0 => after_checksum,
        1 => {
            let footer_end = after_checksum
                .checked_add(32)
                .ok_or(ImageParseError::InvalidAppendedSha256)?;
            if footer_end > bytes.len() {
                return Err(ImageParseError::InvalidAppendedSha256);
            }
            let digest_hex = sha256_hex(&bytes[..after_checksum]);
            let expected_hex = hex::encode(&bytes[after_checksum..footer_end]);
            if digest_hex != expected_hex {
                return Err(ImageParseError::InvalidAppendedSha256);
            }
            footer_end
        }
        _ => return Err(ImageParseError::InvalidAppendedSha256),
    };

    Ok((header, content_end))
}

/// Verify an entire standalone ESP-IDF image binary: header, segment bounds, XOR checksum byte,
/// trailing 32-byte SHA-256 digest when `bytes[23] == 1`, and erased `0xFF` tail.
pub fn verify_esp_image_integrity(bytes: &[u8]) -> Result<EspImageHeader, ImageParseError> {
    let (header, content_end) = verify_esp_image_body(bytes)?;
    if let Some(rel_idx) = bytes[content_end..].iter().position(|&b| b != 0xFF) {
        return Err(ImageParseError::TrailingBytes {
            offset: content_end + rel_idx,
        });
    }
    Ok(header)
}

fn check_chip_id(
    header: &EspImageHeader,
    expected_chip: ChipFamily,
) -> Result<(), ImageParseError> {
    match header.detected_chip() {
        Some(detected) if detected == expected_chip => Ok(()),
        Some(detected) => Err(ImageParseError::ChipIdMismatch {
            actual: header.chip_id,
            detected: detected.as_str().to_string(),
            expected: expected_chip.as_str().to_string(),
        }),
        None => Err(ImageParseError::ChipIdMismatch {
            actual: header.chip_id,
            detected: format!("unknown chip id {}", header.chip_id),
            expected: expected_chip.as_str().to_string(),
        }),
    }
}

/// ESP-IDF `esp_rom_crc32_le(UINT32_MAX, bytes, len)` for the `otadata` CRC
/// (see `nuflash-esp` for the seed-inversion rationale; not the IEEE CRC-32
/// check value).
pub fn esp_rom_crc32_le(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0; // ~u32::MAX
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

/// Validate ESP-IDF `otadata` sectors (4 KB each): every non-erased sector must
/// carry a valid `ota_state` (`0..=4` or `u32::MAX`), matching ROM CRC-32, and
/// erased (`0xFF`) trailing bytes past offset 32.
pub fn validate_otadata_sectors(data: &[u8]) -> Result<(), ImageParseError> {
    let sector_len = FLASH_SECTOR_SIZE as usize;
    if data.len() < sector_len {
        return Err(ImageParseError::TooShort {
            actual: data.len(),
            min: sector_len,
        });
    }
    if !data.len().is_multiple_of(sector_len) {
        return Err(ImageParseError::MisalignedPartitionTable {
            len: data.len(),
            entry_len: sector_len,
        });
    }
    for (idx, sector) in data.chunks_exact(sector_len).enumerate() {
        if sector.iter().all(|&b| b == 0xFF) {
            continue;
        }
        let ota_state = u32::from_le_bytes([sector[24], sector[25], sector[26], sector[27]]);
        if !matches!(ota_state, 0..=4 | u32::MAX) {
            return Err(ImageParseError::InvalidChecksum {
                expected: 0,
                actual: (ota_state & 0xFF) as u8,
            });
        }
        let expected_crc = esp_rom_crc32_le(&sector[0..4]);
        let stored_crc = u32::from_le_bytes([sector[28], sector[29], sector[30], sector[31]]);
        if stored_crc != expected_crc {
            return Err(ImageParseError::InvalidChecksum {
                expected: (expected_crc & 0xFF) as u8,
                actual: (stored_crc & 0xFF) as u8,
            });
        }
        if let Some(rel) = sector[32..].iter().position(|&b| b != 0xFF) {
            return Err(ImageParseError::TrailingBytes {
                offset: idx.saturating_mul(sector_len) + 32 + rel,
            });
        }
    }
    Ok(())
}

/// Verify embedded `otadata` partition (two 4 KB sectors) when present in a merged image.
fn verify_embedded_otadata(data: &[u8]) -> Result<(), ImageParseError> {
    validate_otadata_sectors(data)
}

/// Verify a merged/full ESP32 flash image flashed at `0x0000` and
/// return its coverage summary.
///
/// A merged image must be *complete* (NL2-02): a valid bootloader that
/// ends before `0x8000` with an erased gap, a non-erased partition
/// table at `0x8000`, at least one app partition, and a valid app
/// image (chip, checksum, SHA-256 footer, header flash size) inside
/// at least one app slot; other app slots may be erased (`0xFF`) but
/// must not contain garbage. Embedded `otadata` is CRC-checked when
/// the image covers it. Bootloader-only files, erased partition
/// tables, tables without app partitions, and missing/truncated app
/// images are refused: flashing them would leave a hybrid of new
/// prefix + old tail. Bytes beyond the image end keep their previous
/// flash content; see [`MergedImageInfo::untouched_tail_bytes`].
/// There is deliberately no partial-image mode in the UI path.
pub fn verify_merged_flash_image_info(
    bytes: &[u8],
    expected_chip: ChipFamily,
    flash_size_bytes: u32,
) -> Result<MergedImageInfo, ImageParseError> {
    let incomplete = |reason: &str| ImageParseError::IncompleteMergedImage {
        reason: reason.to_string(),
    };
    if bytes.len() > flash_size_bytes as usize {
        return Err(incomplete("image is larger than the device flash"));
    }
    let (header, content_end) = verify_esp_image_body(bytes)?;
    check_chip_id(&header, expected_chip)?;
    check_header_flash_size(&header, flash_size_bytes)?;

    let pt_start = DEFAULT_PARTITION_TABLE_OFFSET as usize;
    if content_end > pt_start {
        return Err(ImageParseError::TrailingBytes { offset: pt_start });
    }
    if bytes.len() <= pt_start {
        return Err(incomplete(
            "bootloader-only image: no partition table at 0x8000",
        ));
    }
    if let Some(rel) = bytes[content_end..pt_start].iter().position(|&b| b != 0xFF) {
        return Err(ImageParseError::TrailingBytes {
            offset: content_end + rel,
        });
    }
    let pt_max_end = pt_start + ESP_PARTITION_TABLE_SIZE;
    let raw_pt_end = bytes.len().min(pt_max_end);
    let raw_pt_slice = &bytes[pt_start..raw_pt_end];
    if raw_pt_slice.iter().all(|&b| b == 0xFF) {
        return Err(incomplete("partition table at 0x8000 is erased (all 0xFF)"));
    }
    if raw_pt_slice.len() < ESP_PARTITION_ENTRY_LEN {
        return Err(ImageParseError::PartitionTableTooShort {
            actual: raw_pt_slice.len(),
            min: ESP_PARTITION_ENTRY_LEN,
        });
    }
    if raw_pt_slice.len() < ESP_PARTITION_TABLE_SIZE
        && !raw_pt_slice.len().is_multiple_of(ESP_PARTITION_ENTRY_LEN)
    {
        return Err(ImageParseError::MisalignedPartitionTable {
            len: raw_pt_slice.len(),
            entry_len: ESP_PARTITION_ENTRY_LEN,
        });
    }
    let entries = parse_partition_entries_for_flash(raw_pt_slice, flash_size_bytes)?;
    let app_entries: Vec<&PartitionEntry> = entries
        .iter()
        .filter(|e| e.part_type == ESP_PARTITION_TYPE_APP)
        .collect();
    if app_entries.is_empty() {
        return Err(incomplete("partition table declares no app partition"));
    }
    let mut valid_apps = 0usize;
    for entry in &entries {
        let start = entry.offset as usize;
        let size = entry.size as usize;
        if entry.part_type == ESP_PARTITION_TYPE_APP {
            let slot = bytes.get(start..start.saturating_add(size).min(bytes.len()));
            match slot {
                None => {}
                Some(slot) if slot.iter().all(|&b| b == 0xFF) => {}
                Some(slot) => {
                    if slot.first() != Some(&ESP_IMAGE_MAGIC) {
                        return Err(incomplete(
                            "app partition contains data that is not an ESP-IDF app image",
                        ));
                    }
                    let (app_hdr, app_content_end) = verify_esp_image_body(slot)?;
                    check_chip_id(&app_hdr, expected_chip)?;
                    check_header_flash_size(&app_hdr, flash_size_bytes)?;
                    if app_content_end > size {
                        return Err(ImageParseError::PartitionOverflow {
                            label: entry.label.clone(),
                            offset: entry.offset,
                            size: entry.size,
                        });
                    }
                    // Bytes after the app image inside its slot must be
                    // erased, not leftover hybrid content.
                    if let Some(rel) = slot[app_content_end..].iter().position(|&b| b != 0xFF) {
                        return Err(ImageParseError::TrailingBytes {
                            offset: start + app_content_end + rel,
                        });
                    }
                    valid_apps += 1;
                }
            }
        } else if entry.part_type == 0x01 && entry.subtype == 0x00 && size == 0x2000 {
            // ESP-IDF data/ota partition (two 4 KB sectors).
            if let Some(ota_end) = start.checked_add(size) {
                if ota_end <= bytes.len() {
                    verify_embedded_otadata(&bytes[start..ota_end])?;
                }
            }
        }
    }
    if valid_apps == 0 {
        return Err(incomplete(
            "no valid app image in any app partition (missing or truncated app)",
        ));
    }
    Ok(MergedImageInfo {
        header,
        image_len_bytes: bytes.len(),
        flash_size_bytes,
        app_partition_count: app_entries.len(),
        partitions: entries,
    })
}

/// Verify a complete merged/full ESP32 flash image flashed at
/// `0x0000`; see [`verify_merged_flash_image_info`] for the
/// completeness rules.
pub fn verify_merged_flash_image(
    bytes: &[u8],
    expected_chip: ChipFamily,
    flash_size_bytes: u32,
) -> Result<EspImageHeader, ImageParseError> {
    verify_merged_flash_image_info(bytes, expected_chip, flash_size_bytes).map(|info| info.header)
}

/// Cross-check the header flash-size code against the probed/planned
/// flash capacity (NL2-09). A bootloader built for a smaller flash
/// would misreport capacity to the app even if it fits.
pub fn check_header_flash_size(
    header: &EspImageHeader,
    flash_size_bytes: u32,
) -> Result<(), ImageParseError> {
    match header.flash_size_bytes() {
        Some(header_bytes) if header_bytes == flash_size_bytes => Ok(()),
        Some(header_bytes) => Err(ImageParseError::FlashSizeMismatch {
            header_bytes,
            expected_bytes: flash_size_bytes,
        }),
        None => Err(ImageParseError::InvalidFlashSizeFreq {
            actual: header.flash_size_freq,
        }),
    }
}

/// Verify that an ESP-IDF image binary's embedded chip ID matches `expected_chip`.
///
/// ESP32-S31 uses ROM chip ID 32 per espflash 4.7 `Chip::id()`; it is
/// not yet confirmed against a physical S31 image.
pub fn verify_image_chip(
    bytes: &[u8],
    expected_chip: ChipFamily,
) -> Result<EspImageHeader, ImageParseError> {
    let header = parse_esp_image_header(bytes)?;
    check_chip_id(&header, expected_chip)?;
    Ok(header)
}

fn parse_partition_entries_inner(
    bytes: &[u8],
    max_flash_bytes: Option<u32>,
) -> Result<Vec<PartitionEntry>, ImageParseError> {
    if bytes.len() < ESP_PARTITION_ENTRY_LEN {
        return Err(ImageParseError::PartitionTableTooShort {
            actual: bytes.len(),
            min: ESP_PARTITION_ENTRY_LEN,
        });
    }
    if !bytes.len().is_multiple_of(ESP_PARTITION_ENTRY_LEN) {
        return Err(ImageParseError::MisalignedPartitionTable {
            len: bytes.len(),
            entry_len: ESP_PARTITION_ENTRY_LEN,
        });
    }

    let mut entries = Vec::new();
    let mut seen_labels: HashSet<String> = HashSet::new();
    let mut offset = 0usize;
    while offset + ESP_PARTITION_ENTRY_LEN <= bytes.len() {
        let entry = &bytes[offset..offset + ESP_PARTITION_ENTRY_LEN];
        let magic = [entry[0], entry[1]];
        if magic == ESP_PARTITION_MAGIC {
            let part_type = entry[2];
            let subtype = entry[3];
            let part_offset = u32::from_le_bytes([entry[4], entry[5], entry[6], entry[7]]);
            let part_size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]);
            let label_bytes = &entry[12..28];
            let label_len = label_bytes
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(label_bytes.len());
            if label_bytes[..label_len]
                .iter()
                .any(|&b| b < 0x20 || b == 0x7F)
            {
                return Err(ImageParseError::InvalidPartitionMagic { offset });
            }
            if label_len < label_bytes.len()
                && !label_bytes[label_len..]
                    .iter()
                    .all(|&b| b == 0x00 || b == 0xFF)
            {
                return Err(ImageParseError::InvalidPartitionMagic { offset });
            }
            let label = std::str::from_utf8(&label_bytes[..label_len])
                .map_err(|_| ImageParseError::InvalidPartitionMagic { offset })?
                .to_string();
            let flags = u32::from_le_bytes([entry[28], entry[29], entry[30], entry[31]]);

            if part_size == 0 {
                return Err(ImageParseError::ZeroPartitionSize { label });
            }
            if !part_size.is_multiple_of(FLASH_SECTOR_SIZE) {
                return Err(ImageParseError::MisalignedPartitionOffset {
                    label,
                    offset: part_size,
                    alignment: FLASH_SECTOR_SIZE,
                });
            }
            if part_offset < ESP_MIN_PARTITION_OFFSET {
                return Err(ImageParseError::ReservedPartitionOffset {
                    label,
                    offset: part_offset,
                    min_offset: ESP_MIN_PARTITION_OFFSET,
                });
            }
            if !label.is_empty() && !seen_labels.insert(label.to_lowercase()) {
                return Err(ImageParseError::DuplicatePartitionLabel { label });
            }
            let end = part_offset.checked_add(part_size).ok_or_else(|| {
                ImageParseError::PartitionOverflow {
                    label: label.clone(),
                    offset: part_offset,
                    size: part_size,
                }
            })?;
            if let Some(limit) = max_flash_bytes {
                if end > limit {
                    return Err(ImageParseError::PartitionOverflow {
                        label,
                        offset: part_offset,
                        size: part_size,
                    });
                }
            }
            let required_align = if part_type == ESP_PARTITION_TYPE_APP {
                ESP_APP_PARTITION_ALIGN
            } else {
                FLASH_SECTOR_SIZE
            };
            if !part_offset.is_multiple_of(required_align) {
                return Err(ImageParseError::MisalignedPartitionOffset {
                    label,
                    offset: part_offset,
                    alignment: required_align,
                });
            }

            entries.push(PartitionEntry {
                part_type,
                subtype,
                offset: part_offset,
                size: part_size,
                label,
                flags,
            });
            offset += ESP_PARTITION_ENTRY_LEN;
        } else if magic == ESP_PARTITION_MD5_MAGIC {
            if !entry[2..16].iter().all(|&b| b == 0xFF) {
                return Err(ImageParseError::InvalidPartitionMd5 { offset });
            }
            let computed = md5::digest(&bytes[..offset]);
            if computed != entry[16..32] {
                return Err(ImageParseError::InvalidPartitionMd5 { offset });
            }
            let tail_start = offset + ESP_PARTITION_ENTRY_LEN;
            if let Some(rel) = bytes[tail_start..].iter().position(|&b| b != 0xFF) {
                return Err(ImageParseError::InvalidPartitionMagic {
                    offset: tail_start + rel,
                });
            }
            break;
        } else if entry.iter().all(|&b| b == 0xFF) {
            let tail_start = offset + ESP_PARTITION_ENTRY_LEN;
            if let Some(rel) = bytes[tail_start..].iter().position(|&b| b != 0xFF) {
                return Err(ImageParseError::InvalidPartitionMagic {
                    offset: tail_start + rel,
                });
            }
            break;
        } else {
            return Err(ImageParseError::InvalidPartitionMagic { offset });
        }
    }

    if entries.is_empty() {
        return Err(ImageParseError::EmptyPartitionTable);
    }

    let mut sorted: Vec<&PartitionEntry> = entries.iter().collect();
    sorted.sort_by_key(|e| e.offset);
    for pair in sorted.windows(2) {
        let prev_end = pair[0].offset.checked_add(pair[0].size).ok_or_else(|| {
            ImageParseError::PartitionOverflow {
                label: pair[0].label.clone(),
                offset: pair[0].offset,
                size: pair[0].size,
            }
        })?;
        if prev_end > pair[1].offset {
            return Err(ImageParseError::OverlappingPartitions {
                a: pair[0].label.clone(),
                b: pair[1].label.clone(),
            });
        }
    }

    Ok(entries)
}

/// Parse and validate an ESP-IDF partition table binary including magic bytes,
/// 32-byte alignment, optional MD5 checksum entry, offset alignment, bounds, and overlaps.
pub fn parse_partition_entries(bytes: &[u8]) -> Result<Vec<PartitionEntry>, ImageParseError> {
    parse_partition_entries_inner(bytes, None)
}

/// Parse and validate an ESP-IDF partition table binary ensuring every partition fits
/// within `flash_size_bytes`.
pub fn parse_partition_entries_for_flash(
    bytes: &[u8],
    flash_size_bytes: u32,
) -> Result<Vec<PartitionEntry>, ImageParseError> {
    parse_partition_entries_inner(bytes, Some(flash_size_bytes))
}

/// Validate the structural magic bytes, MD5 digest, alignment, and non-overlap of an
/// ESP-IDF partition table binary. Returns the number of parsed partition entries.
pub fn validate_partition_table_magic(bytes: &[u8]) -> Result<usize, ImageParseError> {
    parse_partition_entries(bytes).map(|entries| entries.len())
}

/// Zero-dependency pure-safe RFC 1321 MD5 used solely to verify ESP-IDF partition table footers.
mod md5 {
    const SHIFTS: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];

    const K: [u32; 64] = [
        0xd76a_a478,
        0xe8c7_b756,
        0x2420_70db,
        0xc1bd_ceee,
        0xf57c_0faf,
        0x4787_c62a,
        0xa830_4613,
        0xfd46_9501,
        0x6980_98d8,
        0x8b44_f7af,
        0xffff_5bb1,
        0x895c_d7be,
        0x6b90_1122,
        0xfd98_7193,
        0xa679_438e,
        0x49b4_0821,
        0xf61e_2562,
        0xc040_b340,
        0x265e_5a51,
        0xe9b6_c7aa,
        0xd62f_105d,
        0x0244_1453,
        0xd8a1_e681,
        0xe7d3_fbc8,
        0x21e1_cde6,
        0xc337_07d6,
        0xf4d5_0d87,
        0x455a_14ed,
        0xa9e3_e905,
        0xfcef_a3f8,
        0x676f_02d9,
        0x8d2a_4c8a,
        0xfffa_3942,
        0x8771_f681,
        0x6d9d_6122,
        0xfde5_380c,
        0xa4be_ea44,
        0x4bde_cfa9,
        0xf6bb_4b60,
        0xbebf_bc70,
        0x289b_7ec6,
        0xeaa1_27fa,
        0xd4ef_3085,
        0x0488_1d05,
        0xd9d4_d039,
        0xe6db_99e5,
        0x1fa2_7cf8,
        0xc4ac_5665,
        0xf429_2244,
        0x432a_ff97,
        0xab94_23a7,
        0xfc93_a039,
        0x655b_59c3,
        0x8f0c_cc92,
        0xffef_f47d,
        0x8584_5dd1,
        0x6fa8_7e4f,
        0xfe2c_e6e0,
        0xa301_4314,
        0x4e08_11a1,
        0xf753_7e82,
        0xbd3a_f235,
        0x2ad7_d2bb,
        0xeb86_d391,
    ];

    fn compress_block(chunk: &[u8], a0: &mut u32, b0: &mut u32, c0: &mut u32, d0: &mut u32) {
        let mut m = [0u32; 16];
        for (idx, word) in m.iter_mut().enumerate() {
            let start = idx * 4;
            *word = u32::from_le_bytes([
                chunk[start],
                chunk[start + 1],
                chunk[start + 2],
                chunk[start + 3],
            ]);
        }

        let mut a = *a0;
        let mut b = *b0;
        let mut c = *c0;
        let mut d = *d0;

        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(SHIFTS[i]));
            a = temp;
        }

        *a0 = a0.wrapping_add(a);
        *b0 = b0.wrapping_add(b);
        *c0 = c0.wrapping_add(c);
        *d0 = d0.wrapping_add(d);
    }

    pub(crate) fn digest(input: &[u8]) -> [u8; 16] {
        let mut a0: u32 = 0x6745_2301;
        let mut b0: u32 = 0xefcd_ab89;
        let mut c0: u32 = 0x98ba_dcfe;
        let mut d0: u32 = 0x1032_5476;

        let bit_len = (input.len() as u64).wrapping_mul(8);
        let (chunks, rem) = input.as_chunks::<64>();
        for chunk in chunks {
            compress_block(chunk, &mut a0, &mut b0, &mut c0, &mut d0);
        }

        let mut tail = [0u8; 128];
        tail[..rem.len()].copy_from_slice(rem);
        tail[rem.len()] = 0x80;
        let pad_len = if rem.len() < 56 { 64 } else { 128 };
        tail[pad_len - 8..pad_len].copy_from_slice(&bit_len.to_le_bytes());

        for chunk in tail[..pad_len].as_chunks::<64>().0 {
            compress_block(chunk, &mut a0, &mut b0, &mut c0, &mut d0);
        }

        let mut out = [0u8; 16];
        out[0..4].copy_from_slice(&a0.to_le_bytes());
        out[4..8].copy_from_slice(&b0.to_le_bytes());
        out[8..12].copy_from_slice(&c0.to_le_bytes());
        out[12..16].copy_from_slice(&d0.to_le_bytes());
        out
    }
}

#[cfg(test)]
#[path = "../../../tests/nuflash_core_image.rs"]
mod tests;
