use super::*;

fn make_image_header(chip_id: u16) -> [u8; ESP_IMAGE_HEADER_LEN] {
    let mut buf = [0u8; ESP_IMAGE_HEADER_LEN];
    buf[0] = ESP_IMAGE_MAGIC;
    buf[1] = 1;
    buf[2] = 2; // DIO
    buf[3] = 0x4F;
    let id = chip_id.to_le_bytes();
    buf[12] = id[0];
    buf[13] = id[1];
    buf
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

fn make_valid_partition_table() -> [u8; 96] {
    let mut table = [0xFFu8; 96];
    let nvs = make_partition_entry(0x01, 0x02, 0x9000, 0x5000, "nvs");
    let app0 = make_partition_entry(0x00, 0x10, 0x10000, 0x30_0000, "app0");
    table[0..32].copy_from_slice(&nvs);
    table[32..64].copy_from_slice(&app0);
    table[64..66].copy_from_slice(&ESP_PARTITION_MD5_MAGIC);
    let digest = md5::digest(&table[..64]);
    table[80..96].copy_from_slice(&digest);
    table
}

#[test]
fn parses_valid_c3_and_s3_headers() {
    let c3 = make_image_header(5);
    assert_eq!(
        verify_image_chip(&c3, ChipFamily::Esp32C3).unwrap().chip_id,
        5
    );

    let s3 = make_image_header(9);
    assert_eq!(
        verify_image_chip(&s3, ChipFamily::Esp32S3).unwrap().chip_id,
        9
    );
}

#[test]
fn rejects_renamed_wrong_chip_binary() {
    let c3 = make_image_header(5);
    assert!(matches!(
        verify_image_chip(&c3, ChipFamily::Esp32S3),
        Err(ImageParseError::ChipIdMismatch { actual: 5, .. })
    ));
}

#[test]
fn rejects_invalid_magic_segment_count_and_short_buffer() {
    assert!(matches!(
        parse_esp_image_header(&[0xE9; 8]),
        Err(ImageParseError::TooShort { .. })
    ));
    let mut bad = make_image_header(5);
    bad[0] = 0x00;
    assert!(matches!(
        parse_esp_image_header(&bad),
        Err(ImageParseError::InvalidMagic { .. })
    ));
    let mut zero_seg = make_image_header(5);
    zero_seg[1] = 0;
    assert!(matches!(
        parse_esp_image_header(&zero_seg),
        Err(ImageParseError::InvalidSegmentCount { actual: 0, .. })
    ));
    zero_seg[1] = 17;
    assert!(matches!(
        parse_esp_image_header(&zero_seg),
        Err(ImageParseError::InvalidSegmentCount { actual: 17, .. })
    ));
}

#[test]
fn verifies_image_checksum_and_sha256_footer() {
    let mut img = make_image_header(5).to_vec();
    img[23] = 1; // appended SHA-256 enabled
    img.extend_from_slice(&0x4038_0000u32.to_le_bytes());
    img.extend_from_slice(&4u32.to_le_bytes());
    let payload = [0x11u8, 0x22, 0x33, 0x44];
    img.extend_from_slice(&payload);
    // cursor = 24 + 8 + 4 = 36; checksum_offset = (36 + 16) & !15 = 48; checksum_idx = 47
    while img.len() < 47 {
        img.push(0);
    }
    let xor = payload.iter().fold(0xEFu8, |acc, &b| acc ^ b);
    img.push(xor);
    let footer_hex = sha256_hex(&img);
    img.extend_from_slice(&hex::decode(footer_hex).unwrap());

    assert!(verify_esp_image_integrity(&img).is_ok());

    let mut bad_sha = img.clone();
    let last = bad_sha.len() - 1;
    bad_sha[last] ^= 0xFF;
    assert_eq!(
        verify_esp_image_integrity(&bad_sha),
        Err(ImageParseError::InvalidAppendedSha256)
    );
}

#[test]
fn validates_partition_table_md5_alignment_and_overlap() {
    let table = make_valid_partition_table();
    assert_eq!(validate_partition_table_magic(&table), Ok(2));

    let mut bad_md5 = table;
    bad_md5[95] ^= 0x01;
    assert!(matches!(
        validate_partition_table_magic(&bad_md5),
        Err(ImageParseError::InvalidPartitionMd5 { offset: 64 })
    ));

    let mut trailing = table.to_vec();
    trailing.push(0xFF);
    assert!(matches!(
        validate_partition_table_magic(&trailing),
        Err(ImageParseError::MisalignedPartitionTable { len: 97, .. })
    ));

    let mut overlap = [0xFFu8; 64];
    overlap[0..32].copy_from_slice(&make_partition_entry(0x01, 0x02, 0x9000, 0x10000, "nvs"));
    overlap[32..64].copy_from_slice(&make_partition_entry(0x00, 0x10, 0x10000, 0x20000, "app0"));
    assert!(matches!(
        validate_partition_table_magic(&overlap),
        Err(ImageParseError::OverlappingPartitions { .. })
    ));

    let mut bad = [0x00u8; 32];
    bad[0..2].copy_from_slice(&[0xDE, 0xAD]);
    assert!(matches!(
        validate_partition_table_magic(&bad),
        Err(ImageParseError::InvalidPartitionMagic { offset: 0 })
    ));

    let mut reserved = [0xFFu8; 32];
    reserved[0..32].copy_from_slice(&make_partition_entry(0x01, 0x02, 0x8000, 0x1000, "nvs"));
    assert!(matches!(
        validate_partition_table_magic(&reserved),
        Err(ImageParseError::ReservedPartitionOffset { offset: 0x8000, .. })
    ));

    let mut dup_label = [0xFFu8; 64];
    dup_label[0..32].copy_from_slice(&make_partition_entry(0x00, 0x10, 0x10000, 0x10000, "app0"));
    dup_label[32..64].copy_from_slice(&make_partition_entry(0x00, 0x11, 0x20000, 0x10000, "app0"));
    assert!(matches!(
        validate_partition_table_magic(&dup_label),
        Err(ImageParseError::DuplicatePartitionLabel { .. })
    ));
}

#[test]
fn rejects_nonzero_padding_and_non_ff_trailing_bytes() {
    let mut img = make_image_header(5).to_vec();
    img.extend_from_slice(&0x4038_0000u32.to_le_bytes());
    img.extend_from_slice(&4u32.to_le_bytes());
    let payload = [0x11u8, 0x22, 0x33, 0x44];
    img.extend_from_slice(&payload);
    while img.len() < 47 {
        img.push(0);
    }
    let xor = payload.iter().fold(0xEFu8, |acc, &b| acc ^ b);
    img.push(xor);
    assert!(verify_esp_image_integrity(&img).is_ok());

    let mut erased_padded = img.clone();
    erased_padded.extend_from_slice(&[0xFF; 16]);
    assert!(verify_esp_image_integrity(&erased_padded).is_ok());

    let mut bad_pad = img.clone();
    bad_pad[40] = 0x01;
    assert_eq!(
        verify_esp_image_integrity(&bad_pad),
        Err(ImageParseError::InvalidPadding)
    );

    let mut bad_tail = img;
    bad_tail.push(0x00);
    assert!(matches!(
        verify_esp_image_integrity(&bad_tail),
        Err(ImageParseError::TrailingBytes { .. })
    ));
}

#[test]
fn rejects_reserved_hash_flag_partition_overflow_trailing_garbage_and_case_dup_labels() {
    // Reserved bytes[23] value must be rejected.
    let mut img = make_image_header(5).to_vec();
    img[23] = 2;
    img.extend_from_slice(&0x4038_0000u32.to_le_bytes());
    img.extend_from_slice(&4u32.to_le_bytes());
    let payload = [0x11u8, 0x22, 0x33, 0x44];
    img.extend_from_slice(&payload);
    while img.len() < 47 {
        img.push(0);
    }
    img.push(payload.iter().fold(0xEFu8, |acc, &b| acc ^ b));
    assert_eq!(
        verify_esp_image_integrity(&img),
        Err(ImageParseError::InvalidAppendedSha256)
    );

    // Partition extending past 4 MB flash ceiling must fail.
    let table = make_valid_partition_table();
    assert!(parse_partition_entries_for_flash(&table, 4 * 1024 * 1024).is_ok());
    assert!(matches!(
        parse_partition_entries_for_flash(&table, 2 * 1024 * 1024),
        Err(ImageParseError::PartitionOverflow { .. })
    ));

    // Non-0xFF garbage after MD5 footer must fail.
    let mut after_md5 = vec![0xFFu8; 128];
    after_md5[..96].copy_from_slice(&table);
    after_md5[100] = 0xAA;
    assert!(matches!(
        parse_partition_entries(&after_md5),
        Err(ImageParseError::InvalidPartitionMagic { offset: 100 })
    ));

    // Non-0xFF garbage after 0xFF terminator must fail.
    let mut after_ff = vec![0xFFu8; 96];
    after_ff[0..32].copy_from_slice(&make_partition_entry(0x01, 0x02, 0x9000, 0x5000, "nvs"));
    after_ff[70] = 0x42;
    assert!(matches!(
        parse_partition_entries(&after_ff),
        Err(ImageParseError::InvalidPartitionMagic { offset: 70 })
    ));

    // Case-insensitive duplicate partition label must fail.
    let mut case_dup = [0xFFu8; 64];
    case_dup[0..32].copy_from_slice(&make_partition_entry(0x00, 0x10, 0x10000, 0x10000, "app0"));
    case_dup[32..64].copy_from_slice(&make_partition_entry(0x00, 0x11, 0x20000, 0x10000, "APP0"));
    assert!(matches!(
        parse_partition_entries(&case_dup),
        Err(ImageParseError::DuplicatePartitionLabel { .. })
    ));

    // Control char inside partition label must fail.
    let mut ctrl = [0xFFu8; 32];
    ctrl[0..32].copy_from_slice(&make_partition_entry(0x01, 0x02, 0x9000, 0x5000, "nv\x07s"));
    assert!(matches!(
        parse_partition_entries(&ctrl),
        Err(ImageParseError::InvalidPartitionMagic { offset: 0 })
    ));
}

fn make_valid_image_with_chip(chip_id: u16) -> Vec<u8> {
    let mut img = make_image_header(chip_id).to_vec();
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

#[test]
fn validates_merged_flash_images_with_partitions_and_app() {
    let mut merged = vec![0xFFu8; 0x20000];
    let boot = make_valid_image_with_chip(5);
    merged[..boot.len()].copy_from_slice(&boot);

    let table = make_valid_partition_table();
    let pt_start = DEFAULT_PARTITION_TABLE_OFFSET as usize;
    merged[pt_start..pt_start + table.len()].copy_from_slice(&table);

    let app_img = make_valid_image_with_chip(5);
    merged[0x10000..0x10000 + app_img.len()].copy_from_slice(&app_img);

    assert!(verify_merged_flash_image(&merged, ChipFamily::Esp32C3, 16 * 1024 * 1024).is_ok());

    // App image inside merged dump targeting wrong chip must be rejected.
    let wrong_app = make_valid_image_with_chip(9);
    merged[0x10000..0x10000 + wrong_app.len()].copy_from_slice(&wrong_app);
    assert!(matches!(
        verify_merged_flash_image(&merged, ChipFamily::Esp32C3, 16 * 1024 * 1024),
        Err(ImageParseError::ChipIdMismatch { actual: 9, .. })
    ));

    // Corrupt checksum in embedded app image must be rejected.
    let mut corrupt_app = make_valid_image_with_chip(5);
    let last = corrupt_app.len() - 1;
    corrupt_app[last] ^= 0xFF;
    merged[0x10000..0x10000 + corrupt_app.len()].copy_from_slice(&corrupt_app);
    assert!(matches!(
        verify_merged_flash_image(&merged, ChipFamily::Esp32C3, 16 * 1024 * 1024),
        Err(ImageParseError::InvalidChecksum { .. })
    ));

    // Truncated non-erased partition table (e.g. 0x8010 bytes) must be rejected.
    let mut truncated_pt = vec![0xFFu8; pt_start + 16];
    truncated_pt[..boot.len()].copy_from_slice(&boot);
    truncated_pt[pt_start] = 0xAA;
    assert!(matches!(
        verify_merged_flash_image(&truncated_pt, ChipFamily::Esp32C3, 16 * 1024 * 1024),
        Err(ImageParseError::PartitionTableTooShort { .. })
    ));
}

#[test]
fn rejects_invalid_utf8_label_trailing_garbage_and_unaligned_partition_size() {
    let mut bad_utf8 = make_partition_entry(0x01, 0x02, 0x9000, 0x5000, "nvs");
    bad_utf8[12] = 0xFF;
    assert!(matches!(
        parse_partition_entries(&bad_utf8),
        Err(ImageParseError::InvalidPartitionMagic { offset: 0 })
    ));

    let mut garbage_after_nul = make_partition_entry(0x01, 0x02, 0x9000, 0x5000, "nvs");
    garbage_after_nul[16] = 0x41;
    assert!(matches!(
        parse_partition_entries(&garbage_after_nul),
        Err(ImageParseError::InvalidPartitionMagic { offset: 0 })
    ));

    let bad_size = make_partition_entry(0x01, 0x02, 0x9000, 123, "nvs");
    assert!(matches!(
        parse_partition_entries(&bad_size),
        Err(ImageParseError::MisalignedPartitionOffset { .. })
    ));

    let mut bad_hash_flag = make_image_header(5);
    bad_hash_flag[23] = 2;
    assert_eq!(
        has_appended_sha256(&bad_hash_flag),
        Err(ImageParseError::InvalidAppendedSha256)
    );
}

#[test]
fn md5_matches_rfc1321_vectors() {
    assert_eq!(
        hex::encode(md5::digest(b"")),
        "d41d8cd98f00b204e9800998ecf8427e"
    );
    assert_eq!(
        hex::encode(md5::digest(b"abc")),
        "900150983cd24fb0d6963f7d28e17f72"
    );
    assert_eq!(
        hex::encode(md5::digest(b"message digest")),
        "f96b697d7cb7938d525a2f31aaf161d0"
    );
    assert_eq!(
        hex::encode(md5::digest(
            b"12345678901234567890123456789012345678901234567890123456789012345678901234567890"
        )),
        "57edf4a22be3c955ac49da2e2107b67a"
    );
}

#[test]
fn header_reports_dedicated_flash_mode_and_freq_errors() {
    let mut bad_mode = make_image_header(5);
    bad_mode[2] = 9;
    assert_eq!(
        parse_esp_image_header(&bad_mode),
        Err(ImageParseError::InvalidFlashMode { actual: 9 })
    );

    let mut bad_freq = make_image_header(5);
    bad_freq[3] = 0x25; // valid size nibble 2, invalid freq nibble 5
    assert_eq!(
        parse_esp_image_header(&bad_freq),
        Err(ImageParseError::InvalidFlashSizeFreq { actual: 0x25 })
    );
}

#[test]
fn validate_otadata_sectors_rejects_bad_state_and_trailing_bytes() {
    let mut data = vec![0xFFu8; 0x2000];
    // Valid seq=1, state=0, matching CRC.
    data[0..4].copy_from_slice(&1u32.to_le_bytes());
    data[24..28].copy_from_slice(&0u32.to_le_bytes());
    let crc = esp_rom_crc32_le(&data[0..4]);
    data[28..32].copy_from_slice(&crc.to_le_bytes());
    assert_eq!(validate_otadata_sectors(&data), Ok(()));

    let mut bad_state = data.clone();
    bad_state[24..28].copy_from_slice(&99u32.to_le_bytes());
    assert!(matches!(
        validate_otadata_sectors(&bad_state),
        Err(ImageParseError::InvalidChecksum { .. })
    ));

    let mut trailing = data;
    trailing[40] = 0x00;
    assert_eq!(
        validate_otadata_sectors(&trailing),
        Err(ImageParseError::TrailingBytes { offset: 40 })
    );
}
#[test]
fn merged_image_must_be_complete_nl2_02() {
    let flash = 16 * 1024 * 1024;
    let boot = make_valid_image_with_chip(5);
    let pt_start = DEFAULT_PARTITION_TABLE_OFFSET as usize;

    // Bootloader-only file (< 0x8000) is refused.
    assert!(matches!(
        verify_merged_flash_image(&boot, ChipFamily::Esp32C3, flash),
        Err(ImageParseError::IncompleteMergedImage { .. })
    ));

    // Erased partition table is refused.
    let mut erased_pt = vec![0xFFu8; 0x20000];
    erased_pt[..boot.len()].copy_from_slice(&boot);
    assert!(matches!(
        verify_merged_flash_image(&erased_pt, ChipFamily::Esp32C3, flash),
        Err(ImageParseError::IncompleteMergedImage { .. })
    ));

    // Table with no app partition is refused.
    let mut no_app = vec![0xFFu8; 0x20000];
    no_app[..boot.len()].copy_from_slice(&boot);
    no_app[pt_start..pt_start + 32]
        .copy_from_slice(&make_partition_entry(0x01, 0x02, 0x9000, 0x5000, "nvs"));
    assert!(matches!(
        verify_merged_flash_image(&no_app, ChipFamily::Esp32C3, flash),
        Err(ImageParseError::IncompleteMergedImage { .. })
    ));

    // Valid table but missing (erased) app image is refused.
    let mut missing_app = vec![0xFFu8; 0x20000];
    missing_app[..boot.len()].copy_from_slice(&boot);
    let table = make_valid_partition_table();
    missing_app[pt_start..pt_start + table.len()].copy_from_slice(&table);
    assert!(matches!(
        verify_merged_flash_image(&missing_app, ChipFamily::Esp32C3, flash),
        Err(ImageParseError::IncompleteMergedImage { .. })
    ));

    // Garbage (non-magic, non-erased) app slot is refused.
    let mut garbage_app = missing_app.clone();
    garbage_app[0x10000] = 0x42;
    assert!(matches!(
        verify_merged_flash_image(&garbage_app, ChipFamily::Esp32C3, flash),
        Err(ImageParseError::IncompleteMergedImage { .. })
    ));

    // Complete image reports coverage / untouched tail.
    let mut complete = missing_app;
    let app = make_valid_image_with_chip(5);
    complete[0x10000..0x10000 + app.len()].copy_from_slice(&app);
    let info = verify_merged_flash_image_info(&complete, ChipFamily::Esp32C3, flash).unwrap();
    assert_eq!(info.app_partition_count, 1);
    assert_eq!(info.image_len_bytes, 0x20000);
    assert_eq!(info.untouched_tail_bytes(), u64::from(flash) - 0x20000);
    assert_eq!(info.coverage_percent(), 0);

    // Header flash-size code (16 MiB in fixtures) vs 4 MiB device.
    assert!(matches!(
        verify_merged_flash_image(&complete, ChipFamily::Esp32C3, 4 * 1024 * 1024),
        Err(ImageParseError::FlashSizeMismatch {
            header_bytes: 0x100_0000,
            expected_bytes: 0x40_0000
        })
    ));
}

#[test]
fn seeded_mutations_never_panic_nl2_14() {
    // Deterministic seeded mutation smoke coverage for the
    // untrusted binary parsers (NL2-14). Real libFuzzer targets
    // need nightly + new deps, both out of scope; this runs in
    // normal CI and asserts typed errors / valid results only.
    let flash = 16 * 1024 * 1024;
    let boot = make_valid_image_with_chip(5);
    let mut complete = vec![0xFFu8; 0x20000];
    complete[..boot.len()].copy_from_slice(&boot);
    let table = make_valid_partition_table();
    let pt = DEFAULT_PARTITION_TABLE_OFFSET as usize;
    complete[pt..pt + table.len()].copy_from_slice(&table);
    complete[0x10000..0x10000 + boot.len()].copy_from_slice(&boot);
    assert!(verify_merged_flash_image(&complete, ChipFamily::Esp32C3, flash).is_ok());

    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..600 {
        let mut mutated = complete.clone();
        for _ in 0..(next() % 8 + 1) {
            let idx = (next() as usize) % mutated.len();
            mutated[idx] = next() as u8;
        }
        // Must return, never panic.
        let _ = verify_merged_flash_image(&mutated, ChipFamily::Esp32C3, flash);
        let _ = verify_esp_image_integrity(&mutated[..0x1000]);
        let _ = parse_partition_entries_for_flash(&mutated[pt..pt + 0xC00], flash);
        let truncated = &mutated[..(next() as usize) % mutated.len()];
        let _ = verify_merged_flash_image(truncated, ChipFamily::Esp32C3, flash);
    }
    // Random garbage inputs.
    for _ in 0..200 {
        let len = (next() as usize) % 0x9000;
        let garbage: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        let _ = verify_merged_flash_image(&garbage, ChipFamily::Esp32S3, flash);
        let _ = parse_partition_entries_for_flash(&garbage, flash);
    }
}

#[test]
fn check_header_flash_size_and_merged_info_edge_cases() {
    let header_16mb = EspImageHeader {
        magic: ESP_IMAGE_MAGIC,
        segment_count: 1,
        flash_mode: 2,
        flash_size_freq: 0x4F, // 16 MiB
        chip_id: 5,
    };
    assert_eq!(
        check_header_flash_size(&header_16mb, 16 * 1024 * 1024),
        Ok(())
    );
    assert!(matches!(
        check_header_flash_size(&header_16mb, 8 * 1024 * 1024),
        Err(ImageParseError::FlashSizeMismatch {
            header_bytes: 0x100_0000,
            expected_bytes: 0x80_0000,
        })
    ));
    let bad_nibble = EspImageHeader {
        flash_size_freq: 0x70, // unsupported nibble
        ..header_16mb
    };
    assert!(matches!(
        check_header_flash_size(&bad_nibble, 16 * 1024 * 1024),
        Err(ImageParseError::InvalidFlashSizeFreq { actual: 0x70 })
    ));

    // has_appended_sha256 handles 0, 1, reserved (>=2), and short buffers.
    let mut hdr = make_valid_image_with_chip(5);
    hdr[23] = 0;
    assert_eq!(has_appended_sha256(&hdr), Ok(false));
    hdr[23] = 1;
    assert_eq!(has_appended_sha256(&hdr), Ok(true));
    hdr[23] = 2;
    assert_eq!(
        has_appended_sha256(&hdr),
        Err(ImageParseError::InvalidAppendedSha256)
    );
    assert!(matches!(
        has_appended_sha256(&[0u8; 4]),
        Err(ImageParseError::TooShort { actual: 4, min: 24 })
    ));

    // validate_partition_table_magic returns parsed entry count.
    let table = make_valid_partition_table();
    assert!(validate_partition_table_magic(&table).unwrap() >= 1);

    // MergedImageInfo coverage / untouched_tail_bytes edge cases.
    let zero_flash = MergedImageInfo {
        header: header_16mb,
        image_len_bytes: 4096,
        flash_size_bytes: 0,
        app_partition_count: 1,
        partitions: Vec::new(),
    };
    assert_eq!(zero_flash.coverage_percent(), 0);
    assert_eq!(zero_flash.untouched_tail_bytes(), 0);

    let half_flash = MergedImageInfo {
        header: header_16mb,
        image_len_bytes: 8 * 1024 * 1024,
        flash_size_bytes: 16 * 1024 * 1024,
        app_partition_count: 1,
        partitions: Vec::new(),
    };
    assert_eq!(half_flash.coverage_percent(), 50);
    assert_eq!(half_flash.untouched_tail_bytes(), 8 * 1024 * 1024);
}

#[test]
fn validate_otadata_sectors_rejects_short_and_misaligned_buffers() {
    // Empty and short buffers (< 0x1000) must fail closed instead of succeeding via empty chunks_exact (AUD-10).
    assert!(matches!(
        validate_otadata_sectors(&[]),
        Err(ImageParseError::TooShort {
            actual: 0,
            min: 0x1000
        })
    ));
    let short = vec![0xFFu8; 0x0FFF];
    assert!(matches!(
        validate_otadata_sectors(&short),
        Err(ImageParseError::TooShort {
            actual: 0x0FFF,
            min: 0x1000
        })
    ));
    // Non-multiple of sector size (0x1000) must fail instead of silently ignoring trailing bytes.
    let misaligned = vec![0xFFu8; 0x1001];
    assert!(matches!(
        validate_otadata_sectors(&misaligned),
        Err(ImageParseError::MisalignedPartitionTable { len: 0x1001, .. })
    ));
}

