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

#[test]
fn chip_artifact_tag_and_resolved_filename_cover_all_chips() {
    assert_eq!(chip_artifact_tag(ChipFamily::Esp32C3), "esp32c3");
    assert_eq!(chip_artifact_tag(ChipFamily::Esp32S3), "esp32s3");
    assert_eq!(chip_artifact_tag(ChipFamily::Esp32S31), "esp32s31");

    let bin_seg = SegmentSpec {
        label: "app0",
        offset: 0x10000,
        filename: "firmware.bin",
    };
    assert_eq!(
        resolved_segment_filename(&bin_seg, ChipFamily::Esp32C3),
        "firmware-esp32c3.bin"
    );
    assert_eq!(
        resolved_segment_filename(&bin_seg, ChipFamily::Esp32S31),
        "firmware-esp32s31.bin"
    );

    let extless = SegmentSpec {
        label: "app0",
        offset: 0x10000,
        filename: "firmware",
    };
    assert_eq!(
        resolved_segment_filename(&extless, ChipFamily::Esp32S3),
        "firmware-esp32s3"
    );
}

