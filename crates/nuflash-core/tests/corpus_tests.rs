use nuflash_core::image::{
    esp_rom_crc32_le, parse_esp_image_header, parse_partition_entries_for_flash,
    validate_otadata_sectors, verify_esp_image_integrity, verify_merged_flash_image,
    ImageParseError, ESP_IMAGE_HEADER_LEN, ESP_IMAGE_MAGIC, ESP_PARTITION_ENTRY_LEN,
    ESP_PARTITION_MAGIC,
};
use nuflash_core::{
    validate_app_slot_fit, validate_bootloader_partition_guard, validate_flash_plan,
    validate_segment_filename, BackupManifest, BaudRate, ChipFamily, FlashPlan, FlashSegment,
    ValidationError, DEFAULT_PARTITION_TABLE_OFFSET,
};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct CorpusCase {
    id: String,
    description: String,
    chip: ChipFamily,
    target_chip: ChipFamily,
    flash_size_bytes: u32,
    user_accepted_risk: bool,
    #[serde(default)]
    erase_before_write: bool,
    #[serde(default)]
    verify_after_write: Option<bool>,
    #[serde(default)]
    repair_partitions: bool,
    #[serde(default)]
    verify_only: bool,
    segments: Vec<FlashSegment>,
    expect_valid: bool,
    expected_error: Option<String>,
}

fn error_code(err: &ValidationError) -> &'static str {
    match err {
        ValidationError::RiskNotAccepted => "RISK_NOT_ACCEPTED",
        ValidationError::ChipMismatch { .. } => "CHIP_MISMATCH",
        ValidationError::InvalidFlashSize { .. } => "INVALID_FLASH_SIZE",
        ValidationError::EmptyPlan => "EMPTY_PLAN",
        ValidationError::ZeroLength { .. } => "ZERO_LENGTH",
        ValidationError::InvalidFilename { .. } => "INVALID_FILENAME",
        ValidationError::MisalignedOffset { .. } => "MISALIGNED_OFFSET",
        ValidationError::IntegerOverflow { .. } => "INTEGER_OVERFLOW",
        ValidationError::OutOfBounds { .. } => "OUT_OF_BOUNDS",
        ValidationError::OverlappingSegments { .. } => "OVERLAPPING_SEGMENTS",
        ValidationError::DuplicateSegment { .. } => "DUPLICATE_SEGMENT",
        ValidationError::ConflictingOptions { .. } => "CONFLICTING_OPTIONS",
        ValidationError::EmptyLabel => "EMPTY_LABEL",
    }
}

fn make_esp_image(chip_id: u16) -> Vec<u8> {
    let mut img = vec![0u8; ESP_IMAGE_HEADER_LEN];
    img[0] = ESP_IMAGE_MAGIC;
    img[1] = 1; // segment_count
    img[2] = 2; // DIO
    img[3] = 0x4F; // 16 MB, 80 MHz
    img[12..14].copy_from_slice(&chip_id.to_le_bytes());

    img.extend_from_slice(&0x4038_0000u32.to_le_bytes());
    img.extend_from_slice(&4u32.to_le_bytes());
    let payload = [0x11u8, 0x22, 0x33, 0x44];
    img.extend_from_slice(&payload);
    while img.len() < 47 {
        img.push(0);
    }
    img.push(payload.iter().fold(0xEFu8, |acc, &b| acc ^ b));
    img
}

fn make_partition_entry(
    part_type: u8,
    subtype: u8,
    offset: u32,
    size: u32,
    label: &str,
) -> [u8; ESP_PARTITION_ENTRY_LEN] {
    let mut e = [0u8; ESP_PARTITION_ENTRY_LEN];
    e[0..2].copy_from_slice(&ESP_PARTITION_MAGIC);
    e[2] = part_type;
    e[3] = subtype;
    e[4..8].copy_from_slice(&offset.to_le_bytes());
    e[8..12].copy_from_slice(&size.to_le_bytes());
    let label_bytes = label.as_bytes();
    let copy_len = label_bytes.len().min(16);
    e[12..12 + copy_len].copy_from_slice(&label_bytes[..copy_len]);
    e
}

#[test]
fn validates_shared_firmware_corpus_strictly() {
    let raw = include_str!("../../../tests/corpus/firmware_corpus.json");
    let cases: Vec<CorpusCase> = serde_json::from_str(raw).expect("valid corpus JSON");
    assert!(!cases.is_empty(), "corpus must not be empty");

    for case in cases {
        let plan = FlashPlan {
            chip: case.chip,
            target_chip: case.target_chip,
            flash_size_bytes: case.flash_size_bytes,
            baud_rate: BaudRate::B921600,
            erase_before_write: case.erase_before_write,
            verify_after_write: case.verify_after_write.unwrap_or(true),
            repair_partitions: case.repair_partitions,
            user_accepted_risk: case.user_accepted_risk,
            flash_mode: None,
            flash_freq: None,
            stub_enabled: true,
            verify_only: case.verify_only,
            segments: case.segments,
        };
        let result = validate_flash_plan(&plan);
        assert_eq!(
            result.is_ok(),
            case.expect_valid,
            "corpus case '{}' ({}) failed: {:?}",
            case.id,
            case.description,
            result
        );

        if let Some(expected_code) = case.expected_error.as_deref() {
            let err = result.expect_err("expected error for case with expected_error");
            assert_eq!(
                error_code(&err),
                expected_code,
                "corpus case '{}' ({}) returned wrong error: {:?}",
                case.id,
                case.description,
                err
            );
        }
    }
}

#[test]
fn baud_rate_serializes_numerically() {
    let json = serde_json::to_string(&BaudRate::B921600).unwrap();
    assert_eq!(json, "921600");
    let decoded: BaudRate = serde_json::from_str("115200").unwrap();
    assert_eq!(decoded, BaudRate::B115200);
    assert!(serde_json::from_str::<BaudRate>("\"B921600\"").is_err());
}

#[test]
fn legacy_plan_and_manifest_json_deserialize_with_defaults() {
    let legacy_plan = r#"{
        "chip": "esp32-c3",
        "target_chip": "esp32-c3",
        "flash_size_bytes": 16777216,
        "baud_rate": 921600,
        "erase_before_write": false,
        "verify_after_write": true,
        "repair_partitions": false,
        "user_accepted_risk": true,
        "segments": [
            { "label": "app0", "offset": 65536, "size_bytes": 4096, "filename": "app.bin" }
        ]
    }"#;
    let plan: FlashPlan = serde_json::from_str(legacy_plan).unwrap();
    assert!(plan.stub_enabled);
    assert!(!plan.verify_only);
    assert_eq!(plan.flash_mode, None);
    assert_eq!(plan.flash_freq, None);

    let legacy_manifest = r#"{
        "device_id": "xteink-x4",
        "chip": "esp32-c3",
        "start_offset": 0,
        "length_bytes": 16777216,
        "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        "created_at_utc": "2026-12-29T00:00:00Z",
        "nuflash_version": "0.0.1-beta"
    }"#;
    let manifest: BackupManifest = serde_json::from_str(legacy_manifest).unwrap();
    assert_eq!(manifest.flash_size_bytes, None);
    assert_eq!(manifest.jedec_id, None);
    assert_eq!(manifest.mac_address, None);
}

#[test]
fn merged_image_otadata_and_partition_bounds_integration() {
    let mut merged = vec![0xFFu8; 0x20000];
    let boot = make_esp_image(5);
    merged[..boot.len()].copy_from_slice(&boot);

    let pt = DEFAULT_PARTITION_TABLE_OFFSET as usize;
    merged[pt..pt + 32].copy_from_slice(&make_partition_entry(0x01, 0x02, 0x9000, 0x5000, "nvs"));
    merged[pt + 32..pt + 64]
        .copy_from_slice(&make_partition_entry(0x01, 0x00, 0xE000, 0x2000, "otadata"));
    merged[pt + 64..pt + 96].copy_from_slice(&make_partition_entry(
        0x00, 0x10, 0x10000, 0x30_0000, "app0",
    ));

    // Populate first otadata sector with seq=1, state=0, matching ESP ROM CRC.
    merged[0xE000..0xE004].copy_from_slice(&1u32.to_le_bytes());
    merged[0xE018..0xE01C].copy_from_slice(&0u32.to_le_bytes());
    let ota_crc = esp_rom_crc32_le(&merged[0xE000..0xE004]);
    merged[0xE01C..0xE020].copy_from_slice(&ota_crc.to_le_bytes());

    let app = make_esp_image(5);
    merged[0x10000..0x10000 + app.len()].copy_from_slice(&app);

    let flash_16mb = 16 * 1024 * 1024;
    assert!(verify_merged_flash_image(&merged, ChipFamily::Esp32C3, flash_16mb).is_ok());

    let parsed = parse_partition_entries_for_flash(&merged[pt..pt + 96], flash_16mb).unwrap();
    assert_eq!(parsed.len(), 3);
    assert!(matches!(
        parse_partition_entries_for_flash(&merged[pt..pt + 96], 2 * 1024 * 1024),
        Err(ImageParseError::PartitionOverflow { .. })
    ));

    assert!(validate_otadata_sectors(&merged[0xE000..0x10000]).is_ok());
    merged[0xE028] = 0x55;
    assert_eq!(
        validate_otadata_sectors(&merged[0xE000..0x10000]),
        Err(ImageParseError::TrailingBytes { offset: 40 })
    );
    assert!(matches!(
        verify_merged_flash_image(&merged, ChipFamily::Esp32C3, flash_16mb),
        Err(ImageParseError::TrailingBytes { offset: 40 })
    ));

    let mut standalone = make_esp_image(9);
    assert!(verify_esp_image_integrity(&standalone).is_ok());
    standalone.push(0x01);
    assert!(matches!(
        verify_esp_image_integrity(&standalone),
        Err(ImageParseError::TrailingBytes { .. })
    ));
}

#[test]
fn guards_header_errors_and_filename_hardening_integration() {
    let bootloader_fits = FlashSegment {
        label: "bootloader".to_string(),
        offset: 0x0000,
        size_bytes: 0x8000,
        filename: "bootloader.bin".to_string(),
    };
    assert_eq!(
        validate_bootloader_partition_guard(&bootloader_fits, DEFAULT_PARTITION_TABLE_OFFSET),
        Ok(())
    );
    let bootloader_overlaps = FlashSegment {
        size_bytes: 0x9000,
        ..bootloader_fits
    };
    assert!(matches!(
        validate_bootloader_partition_guard(&bootloader_overlaps, DEFAULT_PARTITION_TABLE_OFFSET),
        Err(ValidationError::OverlappingSegments { .. })
    ));
    assert_eq!(validate_app_slot_fit("app0", 4096, 8192), Ok(()));
    assert!(matches!(
        validate_app_slot_fit("app0", 16384, 8192),
        Err(ValidationError::OutOfBounds { .. })
    ));

    let mut hdr = make_esp_image(5);
    hdr[2] = 7;
    assert_eq!(
        parse_esp_image_header(&hdr),
        Err(ImageParseError::InvalidFlashMode { actual: 7 })
    );
    let mut hdr_freq = make_esp_image(5);
    hdr_freq[3] = 0x90;
    assert_eq!(
        parse_esp_image_header(&hdr_freq),
        Err(ImageParseError::InvalidFlashSizeFreq { actual: 0x90 })
    );

    assert!(validate_segment_filename("firmware..v2.bin"));
    assert!(!validate_segment_filename("app\u{202E}nib.bin"));
    assert!(!validate_segment_filename("app\u{200B}.bin"));
    assert!(!validate_segment_filename("../app.bin"));
}
