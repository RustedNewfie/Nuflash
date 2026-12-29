use nuflash_core::{
    validate_flash_plan, BackupManifest, BaudRate, ChipFamily, FlashPlan, FlashSegment,
    ValidationError,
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
}
