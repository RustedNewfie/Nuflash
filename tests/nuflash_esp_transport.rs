use super::*;

#[test]
fn chip_mapping_covers_catalog_and_rejects_others() {
    assert_eq!(map_chip(Chip::Esp32c3).unwrap(), ChipFamily::Esp32C3);
    assert_eq!(map_chip(Chip::Esp32s3).unwrap(), ChipFamily::Esp32S3);
    assert_eq!(map_chip(Chip::Esp32s31).unwrap(), ChipFamily::Esp32S31);
    assert!(matches!(
        map_chip(Chip::Esp32),
        Err(EspError::UnsupportedChip { .. })
    ));
    assert!(matches!(
        map_chip(Chip::Esp32c6),
        Err(EspError::UnsupportedChip { .. })
    ));
}

#[test]
fn erase_and_repair_stay_refused_and_write_needs_identified_device() {
    let mut transport = EspflashTransport::new();
    assert_eq!(transport.reset_after, ResetAfterOperation::HardReset);
    assert!(matches!(
        transport.erase_full(),
        Err(EspError::Guardrail(_))
    ));
    assert!(matches!(
        transport.repair_partitions(),
        Err(EspError::Guardrail(_))
    ));
    let segment = FlashSegment {
        label: "app0".to_string(),
        offset: 0x10000,
        size_bytes: 1,
        filename: "app0.bin".to_string(),
    };
    // No device identified this session: write refuses before any
    // serial access.
    assert!(matches!(
        transport.write_segment(&segment, &[0xE9]),
        Err(EspError::Guardrail(_))
    ));
    assert!(matches!(
        transport.write_segment_with_timeout(&segment, &[0xE9], Duration::from_secs(30)),
        Err(EspError::Guardrail(_))
    ));
    assert!(transport.probe().is_err());
    assert!(transport.read_region(0, 0).unwrap().is_empty());

    let mut ro = EspflashTransport::new_readonly();
    assert_eq!(ro.reset_after, ResetAfterOperation::NoReset);
    assert!(ro.is_readonly());
    // NL2-07: read-only refuses write/reset even with a cached probe.
    ro.probe = Some(ProbeInfo {
        chip: ChipFamily::Esp32C3,
        flash_size_bytes: 16 * 1024 * 1024,
        jedec_id: 0,
        mac_address: None,
        chip_revision: None,
        security: Some(SecurityState::default()),
    });
    ro.state = SessionState::Connected;
    assert!(matches!(
        ro.write_segment(&segment, &[0xE9]),
        Err(EspError::Guardrail(_))
    ));
    assert!(matches!(ro.hard_reset(), Err(EspError::Guardrail(_))));
    assert!(matches!(ro.erase_full(), Err(EspError::Guardrail(_))));
    // Double-connect is refused while connected.
    assert!(matches!(
        ro.connect("/dev/ttyACM0", BaudRate::B115200, Duration::from_secs(5)),
        Err(EspError::Guardrail(_))
    ));
    ro.disconnect();
    assert_eq!(ro.state, SessionState::Disconnected);
    assert!(ro.probe.is_none());
}

#[test]
fn error_mapping_is_actionable() {
    let err = map_espflash_error(espflash::Error::FlashConnect);
    assert!(err.to_string().contains("download mode"), "{err}");
    let err = map_espflash_error(espflash::Error::ChipMismatch(
        "esp32c3".into(),
        "esp32s3".into(),
    ));
    assert!(err.to_string().contains("esp32s3"), "{err}");
}

#[test]
fn create_private_read_temp_file_is_unique_restricted_and_raii_cleaned() {
    let (path1, guard1) = create_private_read_temp_file(0x1000).unwrap();
    let (path2, guard2) = create_private_read_temp_file(0x1000).unwrap();
    assert_ne!(path1, path2);
    assert!(path1.exists());
    assert!(path2.exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path1).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    drop(guard1);
    drop(guard2);
    assert!(!path1.exists());
    assert!(!path2.exists());
}

#[test]
fn decode_security_info_maps_flags_and_encryption_parity() {
    // All clear.
    let clean = EspflashTransport::decode_security_info(0, 0, false);
    assert!(!clean.secure_boot_enabled);
    assert!(!clean.flash_encryption_enabled);
    assert!(!clean.secure_download_mode);

    // Secure boot bit (bit 0).
    let sb = EspflashTransport::decode_security_info(1 << 0, 0, false);
    assert!(sb.secure_boot_enabled);
    assert!(!sb.flash_encryption_enabled);
    assert!(!sb.secure_download_mode);

    // Odd popcount in flash_crypt_cnt enables flash encryption; even disables it.
    assert!(EspflashTransport::decode_security_info(0, 0b0001, false).flash_encryption_enabled);
    assert!(!EspflashTransport::decode_security_info(0, 0b0011, false).flash_encryption_enabled);
    assert!(EspflashTransport::decode_security_info(0, 0b0111, false).flash_encryption_enabled);

    // Secure download mode via either explicit bool or flags bit 2.
    assert!(EspflashTransport::decode_security_info(0, 0, true).secure_download_mode);
    assert!(EspflashTransport::decode_security_info(1 << 2, 0, false).secure_download_mode);
    let all = EspflashTransport::decode_security_info((1 << 0) | (1 << 2), 0b1011, false);
    assert!(all.secure_boot_enabled && all.flash_encryption_enabled && all.secure_download_mode);
}

