//! Static zero-allocation registry of supported ESP32 e-ink readers and custom firmware repositories.
//!
//! Firmware entries / plan builders are retained for Web Preview and
//! catalog parity (NL2-16); the native Flash tab flashes a local
//! merged `.bin` for the selected reader and does not use preset
//! firmware flashing.

use nuflash_core::{BaudRate, ChipFamily, FlashPlan, FlashSegment};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayoutMode {
    SplitEspIdf,
    Merged0x0,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseChannel {
    Stable,
    Beta,
    CommunityFork,
    Experimental,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SegmentSpec {
    pub label: &'static str,
    pub offset: u32,
    pub filename: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReaderProfile {
    pub id: &'static str,
    pub name: &'static str,
    pub chip: ChipFamily,
    pub flash_size_mb: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct FirmwareEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub repo_url: &'static str,
    pub channel: ReleaseChannel,
    pub layout_mode: LayoutMode,
    pub supported_chips: &'static [ChipFamily],
    pub default_segments: &'static [SegmentSpec],
    pub flashing_source: &'static str,
    pub requires_partition_repair_from_stock: bool,
}

const SPLIT_DEFAULT_SEGMENTS: &[SegmentSpec] = &[
    SegmentSpec {
        label: "bootloader",
        offset: 0x0000,
        filename: "bootloader.bin",
    },
    SegmentSpec {
        label: "partitions",
        offset: 0x8000,
        filename: "partitions.bin",
    },
    SegmentSpec {
        label: "app0",
        offset: 0x10000,
        filename: "firmware.bin",
    },
];

const CROSSPOINT_SEGMENTS: &[SegmentSpec] = &[
    SegmentSpec {
        label: "bootloader",
        offset: 0x0000,
        filename: "bootloader.bin",
    },
    SegmentSpec {
        label: "partitions",
        offset: 0x8000,
        filename: "partitions.bin",
    },
    SegmentSpec {
        label: "otadata",
        offset: 0xE000,
        filename: "boot_app0.bin",
    },
    SegmentSpec {
        label: "app0",
        offset: 0x10000,
        filename: "crosspoint-firmware.bin",
    },
];

const MERGED_DEFAULT_SEGMENTS: &[SegmentSpec] = &[SegmentSpec {
    label: "merged",
    offset: 0x0000,
    filename: "merged-firmware.bin",
}];

const READERS: &[ReaderProfile] = &[
    ReaderProfile {
        id: "xteink-x4",
        name: "Xteink X4",
        chip: ChipFamily::Esp32C3,
        flash_size_mb: 16,
    },
    ReaderProfile {
        id: "xteink-x3",
        name: "Xteink X3",
        chip: ChipFamily::Esp32C3,
        flash_size_mb: 16,
    },
    ReaderProfile {
        id: "xteink-x4-pro",
        name: "Xteink X4 Pro",
        chip: ChipFamily::Esp32S3,
        flash_size_mb: 16,
    },
    ReaderProfile {
        id: "xteink-x4-classic",
        name: "Xteink X4 Classic (v2)",
        chip: ChipFamily::Esp32S3,
        flash_size_mb: 16,
    },
    ReaderProfile {
        id: "reterminal-sticky",
        name: "Seeed reTerminal Sticky",
        chip: ChipFamily::Esp32S3,
        flash_size_mb: 16,
    },
    ReaderProfile {
        id: "m5-paper-mono",
        name: "M5PaperMono",
        chip: ChipFamily::Esp32S3,
        flash_size_mb: 16,
    },
    ReaderProfile {
        id: "boox-picco",
        name: "BOOX Picco",
        chip: ChipFamily::Esp32S3,
        flash_size_mb: 16,
    },
    ReaderProfile {
        id: "eego-a4",
        name: "EEGO A4",
        chip: ChipFamily::Esp32S3,
        flash_size_mb: 16,
    },
    ReaderProfile {
        id: "metalio-eink4",
        name: "Metalio E-INK4",
        chip: ChipFamily::Esp32S3,
        flash_size_mb: 16,
    },
    ReaderProfile {
        id: "metalio-eink4-plus",
        name: "Metalio E-INK4 Plus",
        chip: ChipFamily::Esp32S31,
        flash_size_mb: 16,
    },
    ReaderProfile {
        id: "murphy-m4",
        name: "Murphy M4",
        chip: ChipFamily::Esp32S3,
        flash_size_mb: 16,
    },
    ReaderProfile {
        id: "generic-esp32c3-4mb",
        name: "Generic ESP32-C3 E-Ink (4 MB)",
        chip: ChipFamily::Esp32C3,
        flash_size_mb: 4,
    },
];

const FIRMWARES: &[FirmwareEntry] = &[
    FirmwareEntry {
        id: "crosspoint-reader",
        name: "CrossPoint Reader",
        repo_url: "https://github.com/crosspoint-reader/crosspoint-reader",
        channel: ReleaseChannel::Stable,
        layout_mode: LayoutMode::SplitEspIdf,
        supported_chips: &[ChipFamily::Esp32C3, ChipFamily::Esp32S3],
        default_segments: CROSSPOINT_SEGMENTS,
        flashing_source: "crosspointreader.com/install",
        requires_partition_repair_from_stock: true,
    },
    FirmwareEntry {
        id: "crossink",
        name: "CrossInk",
        repo_url: "https://github.com/uxjulia/CrossInk",
        channel: ReleaseChannel::Stable,
        layout_mode: LayoutMode::Merged0x0,
        supported_chips: &[ChipFamily::Esp32C3, ChipFamily::Esp32S3],
        default_segments: MERGED_DEFAULT_SEGMENTS,
        flashing_source: "inky.crossink.dev/#flash-tools",
        requires_partition_repair_from_stock: true,
    },
    FirmwareEntry {
        id: "papyrix-reader",
        name: "Papyrix Reader",
        repo_url: "https://github.com/bigbag/papyrix-reader",
        channel: ReleaseChannel::Stable,
        layout_mode: LayoutMode::SplitEspIdf,
        supported_chips: &[ChipFamily::Esp32C3, ChipFamily::Esp32S3],
        default_segments: SPLIT_DEFAULT_SEGMENTS,
        flashing_source: "crosspoint-tools spec",
        requires_partition_repair_from_stock: false,
    },
    FirmwareEntry {
        id: "newt",
        name: "Newt",
        repo_url: "https://github.com/VargasDevelopment/newt",
        channel: ReleaseChannel::CommunityFork,
        layout_mode: LayoutMode::SplitEspIdf,
        supported_chips: &[ChipFamily::Esp32C3, ChipFamily::Esp32S3],
        default_segments: SPLIT_DEFAULT_SEGMENTS,
        flashing_source: "xteink-flasher offset map",
        requires_partition_repair_from_stock: false,
    },
    FirmwareEntry {
        id: "crossink-xray",
        name: "CrossInk X-Ray",
        repo_url: "https://github.com/glaucon1984/crossink-xray",
        channel: ReleaseChannel::CommunityFork,
        layout_mode: LayoutMode::SplitEspIdf,
        supported_chips: &[ChipFamily::Esp32C3, ChipFamily::Esp32S3],
        default_segments: SPLIT_DEFAULT_SEGMENTS,
        flashing_source: "inky-self-hosted spec",
        requires_partition_repair_from_stock: true,
    },
    FirmwareEntry {
        id: "inx-pro",
        name: "Inx-Pro",
        repo_url: "https://github.com/obijuankenobiii/inx-pro",
        channel: ReleaseChannel::CommunityFork,
        layout_mode: LayoutMode::SplitEspIdf,
        supported_chips: &[ChipFamily::Esp32S3],
        default_segments: SPLIT_DEFAULT_SEGMENTS,
        flashing_source: "crosspointreader.com/install",
        requires_partition_repair_from_stock: true,
    },
    FirmwareEntry {
        id: "monoleaf",
        name: "Monoleaf",
        repo_url: "https://github.com/dochoithuvi/Monoleaf",
        channel: ReleaseChannel::CommunityFork,
        layout_mode: LayoutMode::SplitEspIdf,
        supported_chips: &[ChipFamily::Esp32C3, ChipFamily::Esp32S3],
        default_segments: SPLIT_DEFAULT_SEGMENTS,
        flashing_source: "freeink.org/#software",
        requires_partition_repair_from_stock: false,
    },
    FirmwareEntry {
        id: "dpreader31",
        name: "dpReader31",
        repo_url: "https://github.com/dephia31/dpReader31",
        channel: ReleaseChannel::Experimental,
        layout_mode: LayoutMode::SplitEspIdf,
        supported_chips: &[ChipFamily::Esp32S31],
        default_segments: SPLIT_DEFAULT_SEGMENTS,
        flashing_source: "crosspoint-tools spec",
        requires_partition_repair_from_stock: false,
    },
    FirmwareEntry {
        id: "kaft-crosspoint",
        name: "Kaft CrossPoint",
        repo_url: "https://github.com/maxvoltar/kaft-crosspoint",
        channel: ReleaseChannel::CommunityFork,
        layout_mode: LayoutMode::SplitEspIdf,
        supported_chips: &[ChipFamily::Esp32C3, ChipFamily::Esp32S3],
        default_segments: SPLIT_DEFAULT_SEGMENTS,
        flashing_source: "crosspointreader.com/install",
        requires_partition_repair_from_stock: true,
    },
    FirmwareEntry {
        id: "metalio-eink4-plus",
        name: "Metalio E-INK4 Plus",
        repo_url: "https://github.com/CloudZao/Metalio-E-INK4-Plus",
        channel: ReleaseChannel::Stable,
        layout_mode: LayoutMode::Merged0x0,
        supported_chips: &[ChipFamily::Esp32S31],
        default_segments: MERGED_DEFAULT_SEGMENTS,
        flashing_source: "CloudZao device spec",
        requires_partition_repair_from_stock: false,
    },
    FirmwareEntry {
        id: "biscuit",
        name: "Biscuit",
        repo_url: "https://github.com/yattsu/biscuit",
        channel: ReleaseChannel::Beta,
        layout_mode: LayoutMode::SplitEspIdf,
        supported_chips: &[ChipFamily::Esp32C3, ChipFamily::Esp32S3],
        default_segments: SPLIT_DEFAULT_SEGMENTS,
        flashing_source: "freeink.org/#software",
        requires_partition_repair_from_stock: false,
    },
    FirmwareEntry {
        id: "witchhunt-reader",
        name: "Witchhunt Reader",
        repo_url: "https://github.com/jpirnay/witchhunt-reader",
        channel: ReleaseChannel::CommunityFork,
        layout_mode: LayoutMode::SplitEspIdf,
        supported_chips: &[ChipFamily::Esp32C3, ChipFamily::Esp32S3],
        default_segments: SPLIT_DEFAULT_SEGMENTS,
        flashing_source: "inky-self-hosted spec",
        requires_partition_repair_from_stock: true,
    },
];

/// Return all supported reader profiles without allocating.
pub fn reader_profiles() -> &'static [ReaderProfile] {
    READERS
}

/// Return all 12 ecosystem firmware entries without allocating.
pub fn firmware_entries() -> &'static [FirmwareEntry] {
    FIRMWARES
}

/// Look up a reader profile by its stable catalog identifier.
pub fn reader_by_id(id: &str) -> Option<&'static ReaderProfile> {
    READERS.iter().find(|r| r.id == id)
}

/// Look up a firmware entry by its stable catalog identifier.
pub fn firmware_by_id(id: &str) -> Option<&'static FirmwareEntry> {
    FIRMWARES.iter().find(|f| f.id == id)
}

/// Filter catalog firmwares compatible with a specific ESP32 MCU family.
pub fn compatible_firmwares(chip: ChipFamily) -> Vec<&'static FirmwareEntry> {
    FIRMWARES
        .iter()
        .filter(|f| f.supported_chips.contains(&chip))
        .collect()
}

/// Canonical chip tag used to disambiguate ESP32-C3, ESP32-S3, and ESP32-S31 release binaries.
pub fn chip_artifact_tag(chip: ChipFamily) -> &'static str {
    match chip {
        ChipFamily::Esp32C3 => "esp32c3",
        ChipFamily::Esp32S3 => "esp32s3",
        ChipFamily::Esp32S31 => "esp32s31",
    }
}

/// Produce a chip-specific segment artifact filename (e.g., `firmware-esp32s3.bin`).
pub fn resolved_segment_filename(seg: &SegmentSpec, chip: ChipFamily) -> String {
    let tag = chip_artifact_tag(chip);
    if let Some(stem) = seg.filename.strip_suffix(".bin") {
        format!("{stem}-{tag}.bin")
    } else {
        format!("{}-{tag}", seg.filename)
    }
}

/// Typed error returned by `build_flash_plan_with_options`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogError {
    IncompatibleChip,
    SegmentCountMismatch,
    FlashSizeOverflow,
}

impl CatalogError {
    pub fn as_str(self) -> &'static str {
        match self {
            CatalogError::IncompatibleChip => {
                "firmware does not support selected reader chip family"
            }
            CatalogError::SegmentCountMismatch => {
                "segment_sizes length does not match firmware layout segment count"
            }
            CatalogError::FlashSizeOverflow => "reader flash size overflows u32",
        }
    }
}

impl std::fmt::Display for CatalogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::error::Error for CatalogError {}

/// Options bundle for constructing a `FlashPlan` without excessive positional arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlashPlanOptions {
    pub erase_before_write: bool,
    pub verify_after_write: bool,
    pub repair_partitions: bool,
    pub user_accepted_risk: bool,
    pub verify_only: bool,
    pub flash_mode: Option<nuflash_core::FlashMode>,
    pub flash_freq: Option<nuflash_core::FlashFreq>,
}

impl Default for FlashPlanOptions {
    fn default() -> Self {
        Self {
            erase_before_write: false,
            verify_after_write: true,
            repair_partitions: false,
            user_accepted_risk: false,
            verify_only: false,
            flash_mode: None,
            flash_freq: None,
        }
    }
}

/// Construct a `FlashPlan` using typed errors and full protocol option support.
///
/// Callers must pass the returned plan through `nuflash_core::validate_flash_plan` before
/// erasing or writing hardware flash (checks risk acceptance, flash size, zero lengths,
/// alignment, bounds, and overlaps).
pub fn build_flash_plan_with_options(
    reader: &ReaderProfile,
    fw: &FirmwareEntry,
    baud_rate: BaudRate,
    segment_sizes: &[u32],
    opts: FlashPlanOptions,
) -> Result<FlashPlan, CatalogError> {
    if !fw.supported_chips.contains(&reader.chip) {
        return Err(CatalogError::IncompatibleChip);
    }
    if segment_sizes.len() != fw.default_segments.len() {
        return Err(CatalogError::SegmentCountMismatch);
    }
    let flash_size_bytes = reader
        .flash_size_mb
        .checked_mul(1024 * 1024)
        .ok_or(CatalogError::FlashSizeOverflow)?;

    let segments = fw
        .default_segments
        .iter()
        .zip(segment_sizes.iter())
        .map(|(spec, &size_bytes)| FlashSegment {
            label: spec.label.to_string(),
            offset: spec.offset,
            size_bytes,
            filename: resolved_segment_filename(spec, reader.chip),
        })
        .collect();

    Ok(FlashPlan {
        chip: reader.chip,
        target_chip: reader.chip,
        flash_size_bytes,
        baud_rate,
        erase_before_write: opts.erase_before_write,
        verify_after_write: opts.verify_after_write,
        repair_partitions: opts.repair_partitions,
        user_accepted_risk: opts.user_accepted_risk,
        flash_mode: opts.flash_mode,
        flash_freq: opts.flash_freq,
        stub_enabled: true,
        verify_only: opts.verify_only,
        segments,
    })
}

/// Backward-compatible wrapper around `build_flash_plan_with_options`.
#[allow(clippy::too_many_arguments)]
pub fn build_flash_plan(
    reader: &ReaderProfile,
    fw: &FirmwareEntry,
    baud_rate: BaudRate,
    segment_sizes: &[u32],
    erase_before_write: bool,
    verify_after_write: bool,
    repair_partitions: bool,
    user_accepted_risk: bool,
) -> Result<FlashPlan, &'static str> {
    build_flash_plan_with_options(
        reader,
        fw,
        baud_rate,
        segment_sizes,
        FlashPlanOptions {
            erase_before_write,
            verify_after_write,
            repair_partitions,
            user_accepted_risk,
            ..FlashPlanOptions::default()
        },
    )
    .map_err(CatalogError::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuflash_core::{validate_flash_plan, validate_segment_filename, FLASH_SECTOR_SIZE};
    use std::collections::HashSet;

    #[test]
    fn catalog_matches_12_devices_and_12_firmwares_with_unique_ids() {
        assert_eq!(reader_profiles().len(), 12);
        assert_eq!(firmware_entries().len(), 12);

        let reader_ids: HashSet<_> = reader_profiles().iter().map(|r| r.id).collect();
        assert_eq!(reader_ids.len(), reader_profiles().len());
        assert!(reader_ids.contains("generic-esp32c3-4mb"));

        let fw_ids: HashSet<_> = firmware_entries().iter().map(|f| f.id).collect();
        assert_eq!(fw_ids.len(), firmware_entries().len());
    }

    #[test]
    fn firmware_entries_have_valid_urls_chips_and_aligned_segments() {
        for fw in firmware_entries() {
            assert!(
                fw.repo_url.starts_with("https://"),
                "non-HTTPS url in {}",
                fw.id
            );
            assert!(!fw.supported_chips.is_empty(), "empty chips in {}", fw.id);
            assert!(
                !fw.default_segments.is_empty(),
                "empty segments in {}",
                fw.id
            );
            for seg in fw.default_segments {
                assert_eq!(
                    seg.offset % FLASH_SECTOR_SIZE,
                    0,
                    "misaligned offset in {}",
                    fw.id
                );
                assert!(
                    validate_segment_filename(seg.filename),
                    "unsafe filename in {}",
                    fw.id
                );
                for chip in [
                    ChipFamily::Esp32C3,
                    ChipFamily::Esp32S3,
                    ChipFamily::Esp32S31,
                ] {
                    assert!(validate_segment_filename(&resolved_segment_filename(
                        seg, chip
                    )));
                }
            }
        }
    }

    #[test]
    fn lookups_chip_filters_and_plan_builder_work() {
        let x4 = reader_by_id("xteink-x4").unwrap();
        let x4_pro = reader_by_id("xteink-x4-pro").unwrap();
        let crosspoint = firmware_by_id("crosspoint-reader").unwrap();
        let inx_pro = firmware_by_id("inx-pro").unwrap();

        assert!(reader_by_id("missing").is_none());
        assert!(firmware_by_id("missing").is_none());

        let c3_fws = compatible_firmwares(ChipFamily::Esp32C3);
        assert!(c3_fws.iter().any(|f| f.id == "crosspoint-reader"));
        assert!(!c3_fws.iter().any(|f| f.id == "inx-pro"));
        assert!(!c3_fws.iter().any(|f| f.id == "dpreader31"));

        let s31_fws = compatible_firmwares(ChipFamily::Esp32S31);
        assert_eq!(s31_fws.len(), 2);

        // Incompatible combo rejected.
        assert!(build_flash_plan(
            x4,
            inx_pro,
            BaudRate::B921600,
            &[1024, 1024, 1024],
            false,
            true,
            false,
            true
        )
        .is_err());

        // Wrong segment_sizes count rejected.
        assert!(build_flash_plan(
            x4,
            crosspoint,
            BaudRate::B921600,
            &[1024],
            false,
            true,
            false,
            true
        )
        .is_err());

        // Valid plan with chip-differentiated filenames passes core validator.
        let plan = build_flash_plan(
            x4_pro,
            crosspoint,
            BaudRate::B921600,
            &[0x4800, 0x0C00, 0x2000, 0x20_0000],
            false,
            true,
            false,
            true,
        )
        .unwrap();
        assert!(plan.segments[3].filename.contains("esp32s3"));
        assert_eq!(validate_flash_plan(&plan), Ok(()));

        // Typed error and full protocol option support.
        assert!(matches!(
            build_flash_plan_with_options(
                x4,
                inx_pro,
                BaudRate::B921600,
                &[1024, 1024, 1024],
                FlashPlanOptions::default(),
            ),
            Err(CatalogError::IncompatibleChip)
        ));
        let custom_plan = build_flash_plan_with_options(
            x4_pro,
            crosspoint,
            BaudRate::B460800,
            &[0x4800, 0x0C00, 0x2000, 0x20_0000],
            FlashPlanOptions {
                verify_only: true,
                user_accepted_risk: true,
                flash_mode: Some(nuflash_core::FlashMode::Dio),
                flash_freq: Some(nuflash_core::FlashFreq::Mhz80),
                ..FlashPlanOptions::default()
            },
        )
        .unwrap();
        assert!(custom_plan.verify_only);
        assert_eq!(custom_plan.flash_mode, Some(nuflash_core::FlashMode::Dio));
        assert_eq!(custom_plan.flash_freq, Some(nuflash_core::FlashFreq::Mhz80));
        assert_eq!(validate_flash_plan(&custom_plan), Ok(()));
    }
}
