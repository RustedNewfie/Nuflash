use super::*;

fn bound_selection(app: &NuflashApp) -> ImageSelection {
    ImageSelection {
        path: PathBuf::from("firmware.bin"),
        reader_id: app.current_reader().unwrap().id,
        size_bytes: 4096,
        sha256: "0".repeat(64),
        coverage_percent: 1,
        untouched_tail_bytes: 0,
        sidecar_verified: false,
    }
}

#[test]
fn flash_button_requires_risk_backup_file_and_port() {
    let mut app = NuflashApp::default();
    assert!(!app.can_initiate_flash());

    app.accepted_risk = true;
    // Missing selected .bin file and serial port must still keep Flash disabled.
    assert!(!app.can_initiate_flash());

    app.selected_bin_path = Some(PathBuf::from("firmware.bin"));
    // No backup proof yet: still disabled.
    assert!(!app.can_initiate_flash());
    app.backup_proof = Some(BackupProof {
        manifest: nuflash_core::BackupManifest {
            device_id: "x4".into(),
            chip: ChipFamily::Esp32C3,
            start_offset: 0,
            length_bytes: 16 * 1024 * 1024,
            sha256: "0".repeat(64),
            created_at_utc: "2026-12-29T00:00:00Z".parse().unwrap(),
            nuflash_version: APP_VERSION.into(),
            flash_size_bytes: Some(16 * 1024 * 1024),
            jedec_id: None,
            mac_address: None,
            generation: None,
        },
        path: PathBuf::from("backup.bin"),
    });
    app.ports.push(DetectedPort {
        name: "/dev/ttyACM0".into(),
        product: "ESP32-C3".into(),
        vid_pid: Some((0x303A, 0x1001)),
        likely_esp: true,
    });
    // No hash-bound selection yet: still disabled (NL2-08).
    assert!(!app.can_initiate_flash());
    app.image_selection = Some(bound_selection(&app));
    assert!(app.can_initiate_flash());
    assert!(app.can_initiate_restore());

    let s31_idx = reader_profiles()
        .iter()
        .position(|r| r.id == "metalio-eink4-plus")
        .unwrap();
    app.selected_device_idx = s31_idx;
    // Selection was validated for another reader: stale, disabled
    // until re-validated for the S31 profile (NL2-08).
    assert!(!app.can_initiate_flash());
    app.image_selection = Some(bound_selection(&app));
    assert!(app.can_initiate_flash());
}

#[test]
fn out_of_bounds_indices_do_not_panic() {
    let mut app = NuflashApp::default();
    app.selected_device_idx = 999;
    app.accepted_risk = true;
    assert!(app.current_reader().is_none());
    assert!(!app.can_initiate_flash());
}

#[test]
fn stage_labels_are_human_readable_and_visuals_apply_palette() {
    assert_eq!(
        format_stage(FlashStage::RepairingPartitions),
        "Repairing partitions"
    );
    assert_eq!(format_stage(FlashStage::Reading), "Reading backup");
    assert_eq!(format_stage(FlashStage::Done), "Complete");
    let light = nuflash_visuals(ThemeMode::PaperLight);
    let dark = nuflash_visuals(ThemeMode::ObsidianDark);
    assert_eq!(light.panel_fill, egui::Color32::WHITE);
    assert_eq!(light.selection.bg_fill, egui::Color32::BLACK);
    assert_eq!(light.window_corner_radius, egui::CornerRadius::ZERO);
    assert_eq!(dark.panel_fill, egui::Color32::BLACK);
    assert_eq!(dark.selection.bg_fill, egui::Color32::WHITE);
    assert!(light.override_text_color.is_none());
    assert!(dark.override_text_color.is_none());
    assert_ne!(
        error_color(ThemeMode::PaperLight),
        error_color(ThemeMode::ObsidianDark)
    );
}

#[test]
fn validation_requires_selected_bin_and_backup_scopes_clamp_4mb() {
    let app = NuflashApp::default();
    let reader = app.current_reader().unwrap();
    assert!(app.validate_selected_file_plan(reader).is_err());
    let plan = NuflashApp::build_merged_flash_plan(
        reader,
        BaudRate::B921600,
        4096,
        FlashPlanOptions {
            user_accepted_risk: true,
            ..FlashPlanOptions::default()
        },
    )
    .unwrap();
    assert_eq!(plan.segments.len(), 1);
    assert_eq!(plan.segments[0].offset, 0x0000);
    assert_eq!(validate_flash_plan(&plan), Ok(()));
    assert_eq!(BackupScope::App0.range(4), (0x10000, 0x3F_0000));
    assert_eq!(BackupScope::Partitions.range(16), (0, 0x10000));
    assert_eq!(BackupScope::Full.range(16), (0, 16 * 1024 * 1024));
}

#[test]
fn prefs_round_trip_and_ignore_unknown_values() {
    let mut app = NuflashApp::default();
    app.theme = ThemeMode::ObsidianDark;
    app.language_code = "ar";
    app.baud_rate = BaudRate::B115200;
    app.verify_after_write = false;
    let saved = app.serialize_prefs();

    let mut restored = NuflashApp::default();
    restored.apply_serialized_prefs(&saved);
    assert_eq!(restored.theme, ThemeMode::ObsidianDark);
    assert_eq!(restored.language_code, "ar");
    assert_eq!(restored.baud_rate, BaudRate::B115200);
    assert!(!restored.verify_after_write);

    restored.apply_serialized_prefs("language=invalid\nbaud=999\n");
    assert_eq!(restored.language_code, "ar");
    assert_eq!(restored.baud_rate, BaudRate::B115200);

    restored.apply_serialized_prefs("language=ZH-TW\n");
    assert_eq!(restored.language_code, "zh-TW");
}

#[test]
fn prerequisite_hints_work() {
    let app = NuflashApp::default();
    assert!(app.flash_prerequisite_hint().is_some());
}

#[test]
fn poll_worker_clears_active_rx_on_terminal_stage_and_preserves_progress() {
    let mut app = NuflashApp::default();
    let (tx, rx) = mpsc::channel();
    app.active_rx = Some(rx);
    app.progress_owner = Some(ProgressOwner::Backup);
    tx.send(FlashEvent {
        stage: FlashStage::Done,
        progress_percent: 100,
        message: "Backup complete".into(),
    })
    .unwrap();
    let ctx = egui::Context::default();
    app.poll_worker(&ctx);
    assert!(app.active_rx.is_none());
    assert_eq!(app.progress_owner, Some(ProgressOwner::Backup));
    assert_eq!(app.progress_percent, 100);
    assert_eq!(app.status_line, "Backup complete");
}

#[test]
fn settings_draft_apply_and_reset_defaults() {
    let mut app = NuflashApp::default();
    let custom = SettingsDraft {
        theme: ThemeMode::ObsidianDark,
        language_code: "de",
        baud_rate: BaudRate::B115200,
        verify_after_write: false,
    };
    app.apply_settings_draft(custom, false);
    assert_eq!(app.theme, ThemeMode::ObsidianDark);
    assert_eq!(app.language_code, "de");
    assert_eq!(app.baud_rate, BaudRate::B115200);
    assert_eq!(app.verify_after_write, cfg!(feature = "espflash-backend"));

    let defaults = SettingsDraft::default();
    assert_eq!(defaults.theme, ThemeMode::PaperLight);
    assert_eq!(defaults.language_code, "en");
    assert_eq!(defaults.baud_rate, BaudRate::B460800);
    assert!(defaults.verify_after_write);
}

#[test]
fn flash_preview_command_and_reader_meta_cover_catalog() {
    for reader in reader_profiles() {
        let (vendor, boot) = reader_meta(reader.id);
        assert!(!vendor.is_empty());
        assert!(!boot.is_empty());
    }
    let write_cmd = flash_preview_command("/dev/ttyACM0", BaudRate::B921600, "fw.bin", false);
    assert!(write_cmd.contains("write-bin"));
    assert!(write_cmd.contains("0x000000 fw.bin"));
    assert!(write_cmd.contains("# verify=sha256"));
    let verify_cmd = flash_preview_command("/dev/ttyACM0", BaudRate::B115200, "fw.bin", true);
    assert!(verify_cmd.contains("verify --port /dev/ttyACM0"));
    assert!(verify_cmd.contains("115200"));
}

#[test]
fn backup_preview_command_and_slug_format() {
    assert_eq!(
        backup_filename_slug("xteink-x4", BackupScope::Full),
        "xteink-x4-full-backup.bin"
    );
    assert_eq!(
        backup_filename_slug("xteink-x4", BackupScope::Partitions),
        "xteink-x4-partitions-backup.bin"
    );
    assert_eq!(
        backup_filename_slug("xteink-x4", BackupScope::App0),
        "xteink-x4-app0-backup.bin"
    );
    let cmd = backup_preview_command(
        "/dev/ttyACM0",
        BaudRate::B921600,
        0,
        0x0100_0000,
        "xteink-x4-full-backup.bin",
    );
    assert!(cmd.contains("read-flash --port /dev/ttyACM0 --baud 921600"));
    assert!(cmd.contains("0x000000 0x1000000 xteink-x4-full-backup.bin"));
}

#[test]
fn reference_partition_map_and_spec_refs_are_valid() {
    let msg = validate_reference_partition_layout()
        .expect("16 MB reference partition map should be valid");
    assert!(msg.contains("7 entries"));
    assert!(msg.contains("16 MB"));
}

#[test]
fn verify_only_propagates_and_backup_request_range_clamps_4mb() {
    let run_verify = flash_plan_options_for_run(true, true);
    assert!(run_verify.verify_only);
    assert!(run_verify.verify_after_write);
    assert!(!run_verify.erase_before_write);
    assert!(!run_verify.repair_partitions);

    let run_write = flash_plan_options_for_run(true, false);
    assert!(!run_write.verify_only);

    assert_eq!(BackupScope::Full.request_range(4), (0, None));
    assert_eq!(BackupScope::Partitions.request_range(4), (0, Some(0x10000)));
    assert_eq!(
        BackupScope::App0.request_range(4),
        (0x10000, Some(0x3F_0000))
    );
    assert_eq!(
        BackupScope::App0.request_range(16),
        (0x10000, Some(0x60_0000))
    );

    let mut app = NuflashApp::default();
    app.accepted_risk = true;
    app.selected_bin_path = Some(PathBuf::from("firmware.bin"));
    app.ports.push(DetectedPort {
        name: "/dev/ttyACM0".into(),
        product: "ESP32-C3".into(),
        vid_pid: Some((0x303A, 0x1001)),
        likely_esp: true,
    });
    assert!(!app.can_initiate_flash());
    app.verify_only = true;
    assert!(!app.can_initiate_flash());
    app.image_selection = Some(bound_selection(&app));
    assert!(app.can_initiate_flash());
}

#[test]
fn poll_worker_preserves_identity_and_cancel_until_backup_channels_finish() {
    let mut app = NuflashApp::default();
    app.identity_text = Some("ESP32-C3 · 16 MB".into());
    let (ptx, prx) = mpsc::channel();
    let (btx, brx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    app.active_rx = Some(prx);
    app.backup_result_rx = Some(brx);
    app.active_cancel = Some(cancel);
    let ctx = egui::Context::default();

    // Progress finishes first; cancel handle must stay alive until backup_result_rx drains.
    ptx.send(FlashEvent {
        stage: FlashStage::Done,
        progress_percent: 100,
        message: "Backup complete".into(),
    })
    .unwrap();
    app.poll_worker(&ctx);
    assert!(app.active_rx.is_none());
    assert!(app.active_cancel.is_some());

    btx.send(Ok(("Backup saved".into(), None))).unwrap();
    app.poll_worker(&ctx);
    assert!(app.backup_result_rx.is_none());
    assert!(app.active_cancel.is_none());
    assert_eq!(app.status_line, "Backup saved");
    assert_eq!(app.identity_text.as_deref(), Some("ESP32-C3 · 16 MB"));
}

#[test]
fn poll_worker_reaps_finished_handles_and_drop_cancels_without_joining() {
    let mut app = NuflashApp::default();
    let cancel = Arc::new(AtomicBool::new(false));
    let exited = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let worker_exited = Arc::clone(&exited);
    let (_tx, rx) = mpsc::channel::<IdentityResult>();
    app.identity_rx = Some(rx);
    app.active_cancel = Some(Arc::clone(&cancel));
    app.worker_handles.push(thread::spawn(move || {
        while !worker_cancel.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(5));
        }
        worker_exited.store(true, Ordering::Release);
    }));

    // Identity channel still open -> active_cancel must remain set during poll_worker.
    let ctx = egui::Context::default();
    app.poll_worker(&ctx);
    assert!(app.active_cancel.is_some());

    // NL2-05: dropping NuflashApp signals cancel and detaches
    // (never joins on the UI thread); the worker then exits.
    drop(app);
    assert!(cancel.load(Ordering::Acquire));
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !exited.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(exited.load(Ordering::Acquire));

    // Finished handles are reaped by poll_worker.
    let mut app2 = NuflashApp::default();
    app2.worker_handles.push(thread::spawn(|| {}));
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !app2.worker_handles.is_empty() && std::time::Instant::now() < deadline {
        app2.poll_worker(&ctx);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(app2.worker_handles.is_empty());
}
#[test]
fn poll_worker_disconnected_channel_is_failure_not_stuck_busy() {
    let mut app = NuflashApp::default();
    let (tx, rx) = mpsc::channel::<FlashEvent>();
    app.active_rx = Some(rx);
    drop(tx);
    let ctx = egui::Context::default();
    app.poll_worker(&ctx);
    assert!(app.active_rx.is_none());
    assert!(!app.is_busy());
    assert_eq!(app.progress_stage, FlashStage::Failed);
    assert!(app.status_line.contains("disconnected"));
}

#[test]
fn default_baud_is_conservative_460800() {
    assert_eq!(NuflashApp::default().baud_rate, BaudRate::B460800);
}

#[test]
fn baud_option_labels_and_flash_plan_options_stay_safe() {
    assert!(baud_option_label(BaudRate::B115200).contains("Recovery"));
    assert!(baud_option_label(BaudRate::B460800).contains("Default"));
    assert!(baud_option_label(BaudRate::B921600).contains("Fast"));

    let write_opts = flash_plan_options_for_run(true, false);
    assert!(!write_opts.erase_before_write);
    assert!(!write_opts.repair_partitions);
    assert!(write_opts.verify_after_write);
    assert!(write_opts.user_accepted_risk);
    assert!(!write_opts.verify_only);

    let verify_opts = flash_plan_options_for_run(false, true);
    assert!(!verify_opts.user_accepted_risk);
    assert!(verify_opts.verify_only);
    assert!(verify_opts.verify_after_write);
}

#[cfg(feature = "espflash-backend")]
#[test]
fn format_identity_reports_security_revision_mac_and_partitions() {
    use nuflash_core::image::PartitionEntry;
    use nuflash_esp::{DeviceIdentity, ProbeInfo, SecurityState};

    let blocked = DeviceIdentity {
        probe: ProbeInfo {
            chip: ChipFamily::Esp32S3,
            flash_size_bytes: 16 * 1024 * 1024,
            jedec_id: 0xEF4018,
            mac_address: Some("11:22:33:44:55:66".into()),
            chip_revision: Some((0, 2)),
            security: Some(SecurityState {
                secure_boot_enabled: true,
                ..SecurityState::default()
            }),
        },
        partitions: Vec::new(),
        partition_error: Some("partition table unreadable".into()),
    };
    let text = format_identity(&blocked);
    assert!(text.contains("16 MB flash"));
    assert!(text.contains("rev v0.2"));
    assert!(text.contains("MAC 11:22:33:44:55:66"));
    assert!(text.contains("plain flashing refused"));
    assert!(text.contains("partition table unreadable"));

    let ok = DeviceIdentity {
        probe: ProbeInfo {
            chip: ChipFamily::Esp32C3,
            flash_size_bytes: 4 * 1024 * 1024,
            jedec_id: 0,
            mac_address: None,
            chip_revision: None,
            security: None,
        },
        partitions: vec![PartitionEntry {
            part_type: 0,
            subtype: 0x10,
            offset: 0x10000,
            size: 0x20_0000,
            label: "app0".into(),
            flags: 0,
        }],
        partition_error: None,
    };
    let ok_text = format_identity(&ok);
    assert!(ok_text.contains("security: unknown"));
    assert!(ok_text.contains("app0 @ 0x010000 (2048 KB)"));
}

#[test]
fn poll_worker_logs_backup_failed_on_error_and_disconnect_aud03() {
    let dir = std::env::temp_dir().join(format!("nuflash-backup-journal-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let jpath = dir.join("journal.log");
    let ctx = egui::Context::default();

    // Ok(Err(_)) must journal backup-failed, not backup-done.
    let mut app = NuflashApp::default();
    app.journal_path = Some(jpath.clone());
    app.journal_session = Some("backup");
    let (tx, rx) = mpsc::channel();
    app.backup_result_rx = Some(rx);
    tx.send(Err("disk full".into())).unwrap();
    app.poll_worker(&ctx);
    assert!(app.backup_result_rx.is_none());
    assert!(app.journal_session.is_none());

    // Disconnected channel must also journal backup-failed.
    let mut app2 = NuflashApp::default();
    app2.journal_path = Some(jpath.clone());
    app2.journal_session = Some("backup");
    let (tx2, rx2) = mpsc::channel::<IdentityResult>();
    app2.backup_result_rx = Some(rx2);
    drop(tx2);
    app2.poll_worker(&ctx);
    assert!(app2.backup_result_rx.is_none());
    assert!(app2.journal_session.is_none());

    let events = journal::read_events(&jpath);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].1, "backup-failed");
    assert_eq!(events[1].1, "backup-failed");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sidecar_verification_fails_closed_and_supports_non_bin_paths_aud05() {
    use nuflash_core::image::{ESP_IMAGE_HEADER_LEN, ESP_IMAGE_MAGIC, ESP_PARTITION_MAGIC};
    use nuflash_core::DEFAULT_PARTITION_TABLE_OFFSET;

    fn minimal_esp_image(chip_id: u16) -> Vec<u8> {
        let mut img = vec![0u8; ESP_IMAGE_HEADER_LEN];
        img[0] = ESP_IMAGE_MAGIC;
        img[1] = 1;
        img[2] = 2;
        img[3] = 0x4F; // 16 MiB
        let id = chip_id.to_le_bytes();
        img[12] = id[0];
        img[13] = id[1];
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

    let dir = std::env::temp_dir().join(format!("nuflash-sidecar-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let img_path = dir.join("firmware.img");
    let mut merged = vec![0xFFu8; 0x20000];
    let boot = minimal_esp_image(5);
    merged[..boot.len()].copy_from_slice(&boot);
    let pt = DEFAULT_PARTITION_TABLE_OFFSET as usize;
    merged[pt..pt + 2].copy_from_slice(&ESP_PARTITION_MAGIC);
    merged[pt + 2] = 0x00;
    merged[pt + 3] = 0x10;
    merged[pt + 4..pt + 8].copy_from_slice(&0x10000u32.to_le_bytes());
    merged[pt + 8..pt + 12].copy_from_slice(&0x30_0000u32.to_le_bytes());
    merged[pt + 12..pt + 16].copy_from_slice(b"app0");
    merged[pt + 16..pt + 28].fill(0);
    merged[0x10000..0x10000 + boot.len()].copy_from_slice(&boot);
    fs::write(&img_path, &merged).unwrap();

    let reader = reader_profiles()
        .iter()
        .find(|r| r.chip == ChipFamily::Esp32C3 && r.flash_size_mb == 16)
        .unwrap();
    let opts = flash_plan_options_for_run(true, false);

    // Matching <full_path>.sha256 verifies non-.bin image paths.
    let digest = sha256_hex(&merged);
    let sidecar = dir.join("firmware.img.sha256");
    fs::write(&sidecar, format!("{digest}  firmware.img\n")).unwrap();
    let sel = NuflashApp::validate_file_full(&img_path, reader, BaudRate::B460800, opts).unwrap();
    assert!(sel.sidecar_verified);

    // Corrupt (invalid UTF-8) sidecar must fail closed instead of silently skipping.
    fs::write(&sidecar, [0xFFu8, 0xFE, 0xFD]).unwrap();
    let err =
        NuflashApp::validate_file_full(&img_path, reader, BaudRate::B460800, opts).unwrap_err();
    assert!(err.contains("could not be read"), "{err}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn poll_worker_discards_stale_validation_generation_aud06() {
    let mut app = NuflashApp::default();
    app.validation_generation = 2;
    app.status_line = "keep me".into();
    let (tx, rx) = mpsc::channel();
    app.active_validation_rx = Some(rx);
    let stale_sel = bound_selection(&app);
    tx.send((1, Ok(stale_sel))).unwrap();

    let ctx = egui::Context::default();
    app.poll_worker(&ctx);
    assert!(app.active_validation_rx.is_none());
    assert!(app.image_selection.is_none());
    assert_eq!(app.status_line, "keep me");

    // Matching generation applies normally.
    let (tx2, rx2) = mpsc::channel();
    app.active_validation_rx = Some(rx2);
    let fresh_sel = bound_selection(&app);
    tx2.send((2, Ok(fresh_sel.clone()))).unwrap();
    app.poll_worker(&ctx);
    assert!(app.active_validation_rx.is_none());
    assert_eq!(
        app.image_selection.as_ref().map(|s| s.sha256.as_str()),
        Some(fresh_sel.sha256.as_str())
    );
}

#[cfg(feature = "espflash-backend")]
#[test]
fn start_operations_refuse_when_busy_aud06() {
    let mut app = NuflashApp::default();
    let reader = app.current_reader().unwrap();
    let (_tx, rx) = mpsc::channel::<FlashEvent>();
    app.active_rx = Some(rx);
    assert!(app.is_busy());

    app.start_identify();
    assert!(app.status_line.contains("already running"));
    app.status_line.clear();

    app.start_backup(PathBuf::from("out.bin"));
    assert!(app.status_line.contains("already running"));
    app.status_line.clear();

    app.start_flash(reader);
    assert!(app.status_line.contains("already running"));
    app.status_line.clear();

    app.start_restore(reader);
    assert!(app.status_line.contains("already running"));
}
