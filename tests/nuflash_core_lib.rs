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
