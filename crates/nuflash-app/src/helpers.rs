//! Pure domain/UI helpers, partition reference map, settings draft state, and command formatters.

use crate::theme::ThemeMode;
use nuflash_catalog::FlashPlanOptions;
use nuflash_core::BaudRate;
#[cfg(feature = "espflash-backend")]
use nuflash_esp::DeviceIdentity;
use nuflash_esp::{BackupProof, FlashStage};
use nuflash_i18n::UiStrings;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackupScope {
    Full,
    Partitions,
    App0,
}

impl BackupScope {
    pub(crate) fn label(self, t: &UiStrings) -> &str {
        match self {
            BackupScope::Full => t.backup_scope_full,
            BackupScope::Partitions => t.backup_scope_partitions,
            BackupScope::App0 => t.backup_scope_app0,
        }
    }

    pub(crate) fn range(self, flash_size_mb: u32) -> (u32, u32) {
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

    #[cfg_attr(not(feature = "espflash-backend"), allow(dead_code))]
    pub(crate) fn request_range(self, flash_size_mb: u32) -> (u32, Option<u32>) {
        match self {
            BackupScope::Full => (0, None),
            BackupScope::Partitions | BackupScope::App0 => {
                let (start, len) = self.range(flash_size_mb);
                (start, Some(len))
            }
        }
    }
}

pub(crate) fn flash_plan_options_for_run(
    accepted_risk: bool,
    verify_only: bool,
) -> FlashPlanOptions {
    FlashPlanOptions {
        erase_before_write: false,
        verify_after_write: true,
        repair_partitions: false,
        user_accepted_risk: accepted_risk,
        verify_only,
        flash_mode: None,
        flash_freq: None,
    }
}

/// Standard 16 MB ESP-IDF reference partition layout shown in Debug & Repair.
pub(crate) const REFERENCE_PARTITION_MAP: [(&str, &str, &str, &str, &str); 7] = [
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

pub(crate) type IdentityResult = Result<(String, Option<BackupProof>), String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProgressOwner {
    Flash,
    Backup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SettingsDraft {
    pub(crate) theme: ThemeMode,
    pub(crate) language_code: &'static str,
    pub(crate) baud_rate: BaudRate,
    pub(crate) verify_after_write: bool,
}

impl Default for SettingsDraft {
    fn default() -> Self {
        Self {
            theme: ThemeMode::PaperLight,
            language_code: "en",
            baud_rate: BaudRate::B460800,
            verify_after_write: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsAction {
    Apply,
    SaveDefault,
    Reset,
    Close,
}

pub(crate) fn reader_meta(id: &str) -> (&'static str, &'static str) {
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

pub(crate) fn baud_option_label(rate: BaudRate) -> &'static str {
    match rate {
        BaudRate::B921600 => "921600 baud (Fast, unverified)",
        BaudRate::B460800 => "460800 baud (Default)",
        BaudRate::B115200 => "115200 baud (Recovery)",
    }
}

pub(crate) fn flash_preview_command(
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

pub(crate) fn backup_filename_slug(reader_id: &str, scope: BackupScope) -> String {
    let suffix = match scope {
        BackupScope::Full => "full",
        BackupScope::Partitions => "partitions",
        BackupScope::App0 => "app0",
    };
    format!("{reader_id}-{suffix}-backup.bin")
}

pub(crate) fn backup_preview_command(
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

pub(crate) fn validate_reference_partition_layout() -> Result<String, String> {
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

#[cfg(feature = "espflash-backend")]
pub(crate) fn format_identity(identity: &DeviceIdentity) -> String {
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
    match probe.security {
        Some(state) if state.blocks_plain_flash() => {
            out.push_str(&format!(
                "\nSecurity: secure_boot={} flash_encryption={} secure_download={} — plain flashing refused",
                state.secure_boot_enabled,
                state.flash_encryption_enabled,
                state.secure_download_mode
            ));
        }
        Some(_) => out.push_str(" · security: no secure boot/encryption"),
        None => out.push_str(" · security: unknown"),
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

pub(crate) fn format_stage(stage: FlashStage) -> &'static str {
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
