use super::*;
use nuflash_core::image::{
    esp_rom_crc32_le, ESP_IMAGE_HEADER_LEN, ESP_IMAGE_MAGIC, ESP_PARTITION_MAGIC,
};
use nuflash_core::{sha256_reader, BackupManifest, APP_VERSION};
use std::fs::{self, File};
use std::path::PathBuf;
use std::sync::mpsc;

fn make_valid_esp_image(chip: ChipFamily, total_len: usize) -> Vec<u8> {
    assert!(total_len >= 48);
    let mut buf = vec![0xFFu8; total_len];
    buf[0..ESP_IMAGE_HEADER_LEN].fill(0);
    buf[0] = ESP_IMAGE_MAGIC;
    buf[1] = 1;
    buf[2] = 2;
    buf[3] = 0x4F;
    let chip_id: u16 = match chip {
        ChipFamily::Esp32C3 => 5,
        ChipFamily::Esp32S3 => 9,
        ChipFamily::Esp32S31 => 32,
    };
    buf[12..14].copy_from_slice(&chip_id.to_le_bytes());
    // Single valid 4-byte segment (cursor = 24 + 8 + 4 = 36, zero-pad 36..47, checksum at 47).
    buf[24..28].copy_from_slice(&0x4038_0000u32.to_le_bytes());
    buf[28..32].copy_from_slice(&4u32.to_le_bytes());
    let payload = [0x11u8, 0x22, 0x33, 0x44];
    buf[32..36].copy_from_slice(&payload);
    buf[36..47].fill(0x00);
    buf[47] = payload.iter().fold(0xEFu8, |acc, &b| acc ^ b);
    buf
}

#[derive(Default)]
struct MockFailures {
    connect: bool,
    probe: bool,
    erase: bool,
    repair: bool,
    write: bool,
    read: bool,
    reset: bool,
}

struct MockTransport {
    probe: ProbeInfo,
    written: Vec<(u32, Vec<u8>)>,
    flash_bytes: Vec<u8>,
    erased: bool,
    repaired: bool,
    reset: bool,
    corrupt_readback: bool,
    failures: MockFailures,
    cancel_on_write: Option<Arc<AtomicBool>>,
    partition_table: Option<Vec<u8>>,
}

impl MockTransport {
    fn new(chip: ChipFamily) -> Self {
        Self {
            probe: ProbeInfo {
                chip,
                flash_size_bytes: 16 * 1024 * 1024,
                jedec_id: 0xEF4018,
                mac_address: Some("02:00:00:00:00:01".to_string()),
                chip_revision: Some((0, 1)),
                security: Some(SecurityState::default()),
            },
            written: Vec::new(),
            flash_bytes: vec![0x5A; 16 * 1024],
            erased: false,
            repaired: false,
            reset: false,
            corrupt_readback: false,
            failures: MockFailures::default(),
            cancel_on_write: None,
            partition_table: Some(mock_partition_table()),
        }
    }
}

fn mock_partition_table() -> Vec<u8> {
    let mut table = vec![0xFFu8; PARTITION_TABLE_READ_BYTES as usize];
    for (idx, (ty, sub, off, size, label)) in [
        (0x01u8, 0x02u8, 0x9000u32, 0x5000u32, "nvs"),
        (0x00, 0x10, 0x10000, 0x60_0000, "app0"),
    ]
    .iter()
    .enumerate()
    {
        let e = &mut table[idx * 32..(idx + 1) * 32];
        e[0..2].copy_from_slice(&ESP_PARTITION_MAGIC);
        e[2] = *ty;
        e[3] = *sub;
        e[4..8].copy_from_slice(&off.to_le_bytes());
        e[8..12].copy_from_slice(&size.to_le_bytes());
        e[12..12 + label.len()].copy_from_slice(label.as_bytes());
        e[12 + label.len()..28].fill(0);
    }
    table
}

impl FlashTransport for MockTransport {
    fn connect(
        &mut self,
        _port: &str,
        _baud: BaudRate,
        _timeout: Duration,
    ) -> Result<(), EspError> {
        if self.failures.connect {
            return Err(EspError::Transport("connect failed".into()));
        }
        Ok(())
    }
    fn probe(&mut self) -> Result<ProbeInfo, EspError> {
        if self.failures.probe {
            return Err(EspError::Transport("probe failed".into()));
        }
        Ok(self.probe.clone())
    }
    fn erase_full(&mut self) -> Result<(), EspError> {
        if self.failures.erase {
            return Err(EspError::Transport("erase failed".into()));
        }
        self.erased = true;
        Ok(())
    }
    fn repair_partitions(&mut self) -> Result<(), EspError> {
        if self.failures.repair {
            return Err(EspError::Transport("repair failed".into()));
        }
        self.repaired = true;
        Ok(())
    }
    fn write_segment(&mut self, segment: &FlashSegment, data: &[u8]) -> Result<(), EspError> {
        if let Some(cancel) = &self.cancel_on_write {
            cancel.store(true, Ordering::Release);
        }
        if self.failures.write {
            return Err(EspError::Transport("usb disconnect during write".into()));
        }
        self.written.push((segment.offset, data.to_vec()));
        Ok(())
    }
    fn read_region(&mut self, offset: u32, length: u32) -> Result<Vec<u8>, EspError> {
        if self.failures.read {
            return Err(EspError::Transport("read failed".into()));
        }
        if offset == DEFAULT_PARTITION_TABLE_OFFSET {
            if let Some(table) = &self.partition_table {
                let len = length as usize;
                if len <= table.len() {
                    return Ok(table[..len].to_vec());
                }
            }
        }
        // Assemble across written chunks (verify reads 1 MiB,
        // writes are 256 KiB chunks) over the base flash image.
        let start = offset as usize;
        let len = length as usize;
        let mut out = if start + len <= self.flash_bytes.len() {
            self.flash_bytes[start..start + len].to_vec()
        } else {
            vec![0xAA; len]
        };
        for (base, bytes) in &self.written {
            let base = *base as usize;
            let overlap_start = start.max(base);
            let overlap_end = (start + len).min(base + bytes.len());
            if overlap_start < overlap_end {
                out[overlap_start - start..overlap_end - start]
                    .copy_from_slice(&bytes[overlap_start - base..overlap_end - base]);
            }
        }
        if self.corrupt_readback && !out.is_empty() {
            out[0] ^= 0xFF;
        }
        Ok(out)
    }
    fn hard_reset(&mut self) -> Result<(), EspError> {
        if self.failures.reset {
            return Err(EspError::Transport("reset failed".into()));
        }
        self.reset = true;
        Ok(())
    }
}

fn base_plan(chip: ChipFamily) -> FlashPlan {
    FlashPlan {
        chip,
        target_chip: chip,
        flash_size_bytes: 16 * 1024 * 1024,
        baud_rate: BaudRate::B921600,
        erase_before_write: false,
        verify_after_write: true,
        repair_partitions: false,
        user_accepted_risk: true,
        flash_mode: None,
        flash_freq: None,
        stub_enabled: true,
        verify_only: false,
        segments: vec![FlashSegment {
            label: "app0".into(),
            offset: 0x10000,
            size_bytes: 48,
            filename: "app.bin".into(),
        }],
    }
}

fn payloads<'a>(plan: &'a FlashPlan, data: &'a [u8]) -> Vec<SegmentPayload<'a>> {
    vec![SegmentPayload {
        segment: &plan.segments[0],
        data,
        expected_sha256: None,
    }]
}

/// Sparse full-flash backup file + manifest proof for `chip`, paired with an RAII cleanup guard.
fn backup_proof(chip: ChipFamily) -> (BackupProof, TempDirGuard) {
    let dir_guard = TempDirGuard::new("nuflash-proof");
    let path = dir_guard.path.join("full.bin");
    let file = File::create(&path).unwrap();
    file.set_len(16 * 1024 * 1024).unwrap();
    drop(file);
    let manifest = BackupManifest {
        device_id: "test-reader".to_string(),
        chip,
        start_offset: 0,
        length_bytes: 16 * 1024 * 1024,
        sha256: sha256_reader(File::open(&path).unwrap()).unwrap(),
        created_at_utc: nuflash_core::CreatedAtUtc::now(),
        nuflash_version: APP_VERSION.to_string(),
        flash_size_bytes: Some(16 * 1024 * 1024),
        jedec_id: None,
        mac_address: Some("02:00:00:00:00:01".to_string()),
        generation: None,
    };
    fs::write(
        dir_guard.path.join("full.manifest.json"),
        manifest_to_json(&manifest).unwrap(),
    )
    .unwrap();
    (BackupProof { manifest, path }, dir_guard)
}

#[test]
fn executes_full_flash_state_machine_with_verification() {
    let plan = base_plan(ChipFamily::Esp32C3);
    let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    let (tx, rx) = mpsc::channel();
    let cancel = AtomicBool::new(false);
    let (proof, _proof_guard) = backup_proof(ChipFamily::Esp32C3);

    execute_flash_guarded(
        &mut mock,
        "/dev/ttyACM0",
        &plan,
        &payloads(&plan, &payload),
        Some(&proof),
        Some(tx),
        &cancel,
    )
    .unwrap();

    assert!(!mock.erased && !mock.repaired && mock.reset);
    let events: Vec<FlashEvent> = rx.try_iter().collect();
    assert_eq!(events.last().unwrap().stage, FlashStage::Done);
    assert_eq!(events.last().unwrap().progress_percent, 100);
    assert_eq!(events.last().unwrap().message, "Flash complete");
}

#[test]
fn verify_only_emits_verification_complete_and_blocks_conflicts() {
    let mut plan = base_plan(ChipFamily::Esp32C3);
    plan.verify_only = true;
    plan.erase_before_write = false;
    plan.repair_partitions = false;
    let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    mock.written.push((0x10000, payload.clone()));
    let (tx, rx) = mpsc::channel();
    let cancel = AtomicBool::new(false);

    execute_flash_guarded(
        &mut mock,
        "/dev/ttyACM0",
        &plan,
        &payloads(&plan, &payload),
        None,
        Some(tx),
        &cancel,
    )
    .unwrap();
    let last = rx.try_iter().last().unwrap();
    assert_eq!(last.stage, FlashStage::Done);
    assert_eq!(last.message, "Verification complete");
    assert!(!mock.erased && !mock.repaired && !mock.reset);

    plan.erase_before_write = true;
    assert!(matches!(
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &payloads(&plan, &payload),
            None,
            None,
            &cancel,
        ),
        Err(EspError::Validation(
            ValidationError::ConflictingOptions { .. }
        ))
    ));
}

#[test]
fn rejects_empty_mismatched_and_wrong_chip_payloads_before_erasing() {
    let plan = base_plan(ChipFamily::Esp32C3);
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    let cancel = AtomicBool::new(false);

    // Empty payload slice must fail before erase/repair/write.
    assert!(matches!(
        execute_flash_guarded(&mut mock, "/dev/ttyACM0", &plan, &[], None, None, &cancel),
        Err(EspError::InvalidPayload(_))
    ));
    assert!(!mock.erased && !mock.repaired);

    // Wrong byte length.
    let short = vec![0xE9u8; 24];
    assert!(matches!(
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &payloads(&plan, &short),
            None,
            None,
            &cancel
        ),
        Err(EspError::InvalidPayload(_))
    ));
    assert!(!mock.erased);

    // Wrong chip ID embedded inside header.
    let s3_img = make_valid_esp_image(ChipFamily::Esp32S3, 48);
    assert!(matches!(
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &payloads(&plan, &s3_img),
            None,
            None,
            &cancel
        ),
        Err(EspError::ImageValidation(_))
    ));
    assert!(!mock.erased);

    // Valid 24-byte header but corrupted XOR checksum must fail before erasing.
    let mut corrupt_xor = make_valid_esp_image(ChipFamily::Esp32C3, 48);
    corrupt_xor[47] ^= 0xFF;
    assert!(matches!(
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &payloads(&plan, &corrupt_xor),
            None,
            None,
            &cancel
        ),
        Err(EspError::ImageValidation(
            ImageParseError::InvalidChecksum { .. }
        ))
    ));
    assert!(!mock.erased);

    // Truncated segment payload with valid header must fail before erasing.
    let mut truncated = make_valid_esp_image(ChipFamily::Esp32C3, 48);
    truncated[28..32].copy_from_slice(&128u32.to_le_bytes());
    assert!(matches!(
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &payloads(&plan, &truncated),
            None,
            None,
            &cancel
        ),
        Err(EspError::ImageValidation(
            ImageParseError::TruncatedImage { .. }
        ))
    ));
    assert!(!mock.erased);

    // Invalid otadata length must fail before erasing.
    let mut ota_plan = base_plan(ChipFamily::Esp32C3);
    ota_plan.segments[0] = FlashSegment {
        label: "otadata".into(),
        offset: 0xE000,
        size_bytes: 4096,
        filename: "boot_app0.bin".into(),
    };
    let bad_ota = vec![0xFFu8; 4096];
    assert!(matches!(
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &ota_plan,
            &payloads(&ota_plan, &bad_ota),
            None,
            None,
            &cancel
        ),
        Err(EspError::InvalidPayload(_))
    ));
    assert!(!mock.erased);

    // Invalid partition table payload.
    let mut pt_plan = base_plan(ChipFamily::Esp32C3);
    pt_plan.segments[0] = FlashSegment {
        label: "partitions".into(),
        offset: 0x8000,
        size_bytes: 32,
        filename: "partitions.bin".into(),
    };
    let mut bad_pt = vec![0u8; 32];
    bad_pt[0..2].copy_from_slice(&ESP_PARTITION_MAGIC);
    assert!(matches!(
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &pt_plan,
            &payloads(&pt_plan, &bad_pt),
            None,
            None,
            &cancel
        ),
        Err(EspError::ImageValidation(_))
    ));
    assert!(!mock.erased);
}

#[test]
fn detects_readback_verification_failure_and_hardware_mismatch() {
    let plan = base_plan(ChipFamily::Esp32C3);
    let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
    let mut bad_verify = MockTransport::new(ChipFamily::Esp32C3);
    bad_verify.corrupt_readback = true;
    let cancel = AtomicBool::new(false);
    let (proof, _proof_guard) = backup_proof(ChipFamily::Esp32C3);
    assert!(matches!(
        execute_flash_guarded(
            &mut bad_verify,
            "/dev/ttyACM0",
            &plan,
            &payloads(&plan, &payload),
            Some(&proof),
            None,
            &cancel
        ),
        Err(EspError::VerificationFailed { .. })
    ));

    let mut wrong_chip = MockTransport::new(ChipFamily::Esp32S3);
    assert!(matches!(
        execute_flash_guarded(
            &mut wrong_chip,
            "/dev/ttyACM0",
            &plan,
            &payloads(&plan, &payload),
            Some(&proof),
            None,
            &cancel
        ),
        Err(EspError::HardwareMismatch { .. })
    ));
}

#[test]
fn s31_flashes_with_backup_proof_and_honors_cancellation() {
    // ESP32-S31 is no longer gated (RS-02 phase 2); the backup
    // guardrail is what protects the first hardware flash.
    let s31_plan = base_plan(ChipFamily::Esp32S31);
    let payload = make_valid_esp_image(ChipFamily::Esp32S31, 48);
    let mut mock = MockTransport::new(ChipFamily::Esp32S31);
    let cancel = AtomicBool::new(false);
    let (proof, _s31_guard) = backup_proof(ChipFamily::Esp32S31);
    execute_flash_guarded(
        &mut mock,
        "/dev/ttyACM0",
        &s31_plan,
        &payloads(&s31_plan, &payload),
        Some(&proof),
        None,
        &cancel,
    )
    .unwrap();
    assert_eq!(mock.written.len(), 1);
    assert!(mock.reset);

    cancel.store(true, Ordering::Release);
    let c3_plan = base_plan(ChipFamily::Esp32C3);
    let c3_payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
    let (c3_proof, _c3_guard) = backup_proof(ChipFamily::Esp32C3);
    assert!(matches!(
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &c3_plan,
            &payloads(&c3_plan, &c3_payload),
            Some(&c3_proof),
            None,
            &cancel
        ),
        Err(EspError::Cancelled { .. })
    ));
}

#[test]
fn guardrails_refuse_no_backup_wrong_backup_hash_and_erase_repair() {
    let plan = base_plan(ChipFamily::Esp32C3);
    let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
    let cancel = AtomicBool::new(false);
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);

    // No backup proof: refused before connecting/writing.
    assert!(matches!(
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &payloads(&plan, &payload),
            None,
            None,
            &cancel
        ),
        Err(EspError::Guardrail(_))
    ));
    assert!(mock.written.is_empty());

    // Backup of a different chip.
    let (s3_proof, _s3_guard) = backup_proof(ChipFamily::Esp32S3);
    assert!(matches!(
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &payloads(&plan, &payload),
            Some(&s3_proof),
            None,
            &cancel
        ),
        Err(EspError::Guardrail(_))
    ));
    assert!(mock.written.is_empty());

    // Corrupted backup file (hash no longer matches manifest).
    let (mut corrupt, _corrupt_guard) = backup_proof(ChipFamily::Esp32C3);
    fs::write(&corrupt.path, vec![0xAA; 16 * 1024 * 1024]).unwrap();
    corrupt.manifest.sha256 = sha256_hex(b"not the backup");
    assert!(matches!(
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &payloads(&plan, &payload),
            Some(&corrupt),
            None,
            &cancel
        ),
        Err(EspError::Guardrail(_))
    ));
    assert!(mock.written.is_empty());

    // Expected image hash mismatch.
    let (proof, _proof_guard) = backup_proof(ChipFamily::Esp32C3);
    let bad_hash = [SegmentPayload {
        segment: &plan.segments[0],
        data: &payload,
        expected_sha256: Some("0000000000000000000000000000000000000000000000000000000000000000"),
    }];
    assert!(matches!(
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &bad_hash,
            Some(&proof),
            None,
            &cancel
        ),
        Err(EspError::Guardrail(_))
    ));
    assert!(mock.written.is_empty());

    // Erase/repair plans and verify-disabled plans refused.
    for mutate in 0..3 {
        let mut p = plan.clone();
        match mutate {
            0 => p.erase_before_write = true,
            1 => p.repair_partitions = true,
            _ => p.verify_after_write = false,
        }
        assert!(matches!(
            execute_flash_guarded(
                &mut mock,
                "/dev/ttyACM0",
                &p,
                &payloads(&p, &payload),
                Some(&proof),
                None,
                &cancel
            ),
            Err(EspError::Guardrail(_))
        ));
    }
    assert!(mock.written.is_empty() && !mock.erased && !mock.repaired);
}

#[test]
fn guardrail_refuses_app_segment_outside_device_partitions() {
    let mut plan = base_plan(ChipFamily::Esp32C3);
    plan.segments[0].offset = 0x20000;
    let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
    let cancel = AtomicBool::new(false);
    let (proof, _proof_guard) = backup_proof(ChipFamily::Esp32C3);
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    assert!(matches!(
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &payloads(&plan, &payload),
            Some(&proof),
            None,
            &cancel
        ),
        Err(EspError::Guardrail(_))
    ));
    assert!(mock.written.is_empty());

    // Unreadable device partition table also refuses app writes.
    let plan = base_plan(ChipFamily::Esp32C3);
    mock.partition_table = None;
    assert!(matches!(
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &payloads(&plan, &payload),
            Some(&proof),
            None,
            &cancel
        ),
        Err(EspError::Guardrail(_))
    ));
    assert!(mock.written.is_empty());
}

#[test]
fn worker_preserves_progress_and_emits_recovery_guidance_on_cancel_and_error() {
    let plan = base_plan(ChipFamily::Esp32C3);
    let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
    let cancel = Arc::new(AtomicBool::new(false));
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    mock.cancel_on_write = Some(Arc::clone(&cancel));
    let (tx, rx) = mpsc::channel();
    let (proof1, _guard1) = backup_proof(ChipFamily::Esp32C3);

    let res = spawn_flash_worker(
        mock,
        "/dev/ttyACM0".into(),
        plan.clone(),
        vec![(plan.segments[0].clone(), payload.clone(), None)],
        Some(proof1),
        tx,
        cancel,
    )
    .join()
    .unwrap();
    assert!(matches!(
        res,
        Err(EspError::Cancelled {
            stage: FlashStage::Verifying
        })
    ));
    let events: Vec<FlashEvent> = rx.try_iter().collect();
    let last = events.last().unwrap();
    assert_eq!(last.stage, FlashStage::Cancelled);
    assert!(
        last.progress_percent >= 75,
        "progress must not reset to 0: {last:?}"
    );
    assert!(last.message.contains("download mode"));

    let mut disconnect_mock = MockTransport::new(ChipFamily::Esp32C3);
    disconnect_mock.failures.write = true;
    let (tx2, rx2) = mpsc::channel();
    let (proof2, _guard2) = backup_proof(ChipFamily::Esp32C3);
    let res2 = spawn_flash_worker(
        disconnect_mock,
        "/dev/ttyACM0".into(),
        plan.clone(),
        vec![(plan.segments[0].clone(), payload, None)],
        Some(proof2),
        tx2,
        Arc::new(AtomicBool::new(false)),
    )
    .join()
    .unwrap();
    assert!(matches!(res2, Err(EspError::Transport(_))));
    let last2 = rx2.try_iter().last().unwrap();
    assert_eq!(last2.stage, FlashStage::Failed);
    assert!(last2.progress_percent >= 40);
}

#[test]
fn propagates_every_transport_failure() {
    let plan = base_plan(ChipFamily::Esp32C3);
    let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
    let cancel = AtomicBool::new(false);

    let (proof, _proof_guard) = backup_proof(ChipFamily::Esp32C3);
    for case in 0..5 {
        let mut mock = MockTransport::new(ChipFamily::Esp32C3);
        match case {
            0 => mock.failures.connect = true,
            1 => mock.failures.probe = true,
            2 => mock.failures.write = true,
            3 => mock.failures.read = true,
            _ => mock.failures.reset = true,
        }
        let err = execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &payloads(&plan, &payload),
            Some(&proof),
            None,
            &cancel,
        );
        assert!(
            matches!(
                err,
                Err(EspError::Transport(_)) | Err(EspError::Guardrail(_))
            ),
            "case {case} did not fail: {err:?}"
        );
    }
}

#[test]
fn backup_validates_bounds_streams_atomically_writes_manifest_and_honors_cancel() {
    let cleanup = TempDirGuard::new("nuflash_test");
    let out_dir = cleanup.path.clone();
    let out_path = out_dir.join("reader_backup.bin");
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);

    // Invalid backup requests.
    assert!(matches!(
        backup_flash_to_file(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B921600,
            "x4",
            ChipFamily::Esp32C3,
            1,
            4096,
            &out_path
        ),
        Err(EspError::InvalidBackupRequest(_))
    ));
    assert!(matches!(
        backup_flash_to_file(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B921600,
            "x4",
            ChipFamily::Esp32C3,
            0,
            0,
            &out_path
        ),
        Err(EspError::InvalidBackupRequest(_))
    ));
    assert!(matches!(
        backup_flash_to_file(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B921600,
            "x4",
            ChipFamily::Esp32C3,
            0xFFFF_F000,
            0x2000,
            &out_path
        ),
        Err(EspError::InvalidBackupRequest(_))
    ));
    assert!(matches!(
        backup_flash_to_file(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B921600,
            "x4",
            ChipFamily::Esp32S31,
            0,
            4096,
            &out_path
        ),
        // Phase 1: read-only backup is allowed for ESP32-S31 (only
        // writes stay gated); the mock probes as ESP32-C3, so the
        // expected-chip check is what fires here.
        Err(EspError::BackupChipMismatch { .. })
    ));
    assert!(matches!(
        backup_flash_to_file(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B921600,
            "x4",
            ChipFamily::Esp32S3,
            0,
            4096,
            &out_path
        ),
        Err(EspError::BackupChipMismatch { .. })
    ));
    assert!(matches!(
        backup_flash_to_file(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B921600,
            "x4",
            ChipFamily::Esp32C3,
            16 * 1024 * 1024,
            4096,
            &out_path
        ),
        Err(EspError::InvalidBackupRequest(_))
    ));

    // Valid streaming backup with progress events and sibling JSON manifest.
    let (tx, rx) = mpsc::channel();
    let cancel = AtomicBool::new(false);
    let manifest = backup_flash_to_file_with_progress(
        &mut mock,
        "/dev/ttyACM0",
        BaudRate::B921600,
        "xteink-x4",
        ChipFamily::Esp32C3,
        0,
        8192,
        &out_path,
        Some(tx),
        &cancel,
    )
    .unwrap();
    assert_eq!(manifest.length_bytes, 8192);
    assert_eq!(manifest.flash_size_bytes, Some(16 * 1024 * 1024));
    assert_eq!(manifest.jedec_id, Some(0xEF4018));
    assert!(manifest.verify_file(&out_path).unwrap());
    let manifest_path = manifest_path_for(&out_path);
    assert!(manifest_path.exists());
    let manifest_text = fs::read_to_string(&manifest_path).unwrap();
    assert!(manifest_text.contains(&manifest.sha256));
    assert!(manifest_text.contains("\"chip\": \"esp32-c3\""));
    let events: Vec<FlashEvent> = rx.try_iter().collect();
    assert!(events.iter().any(|e| e.stage == FlashStage::Reading));
    assert!(events.iter().all(|e| e.stage != FlashStage::Verifying));
    assert_eq!(events.last().unwrap().stage, FlashStage::Done);

    // Pre-cancelled backup leaves no output file.
    let cancel_path = out_dir.join("cancelled_backup.bin");
    cancel.store(true, Ordering::Release);
    assert!(matches!(
        backup_flash_to_file_with_progress(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B921600,
            "xteink-x4",
            ChipFamily::Esp32C3,
            0,
            4096,
            &cancel_path,
            None,
            &cancel,
        ),
        Err(EspError::Cancelled { .. })
    ));
    assert!(!cancel_path.exists());

    // Mid-read failure leaves no partial target file and cleans temp file.
    let fail_path = out_dir.join("failed_backup.bin");
    cancel.store(false, Ordering::Release);
    mock.failures.read = true;
    assert!(backup_flash_to_file(
        &mut mock,
        "/dev/ttyACM0",
        BaudRate::B921600,
        "xteink-x4",
        ChipFamily::Esp32C3,
        0,
        4096,
        &fail_path,
    )
    .is_err());
    assert!(!fail_path.exists());

    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn builds_backup_manifests_from_slice_and_reader() {
    let data = vec![0x42u8; 4096];
    let m1 = build_backup_manifest("x4", ChipFamily::Esp32C3, 0, &data).unwrap();
    let m2 = build_backup_manifest_from_reader(
        "x4",
        ChipFamily::Esp32C3,
        0,
        data.len() as u64,
        std::io::Cursor::new(&data),
    )
    .unwrap();
    assert_eq!(m1.sha256, m2.sha256);
    assert_eq!(m1.length_bytes, 4096);
}

#[test]
fn classifies_and_sorts_esp_ports_deterministically() {
    let mut ports = vec![
        DetectedPort {
            name: "/dev/ttyS0".into(),
            product: "Legacy".into(),
            vid_pid: None,
            likely_esp: false,
        },
        DetectedPort {
            name: "/dev/ttyUSB0".into(),
            product: "CP2102".into(),
            vid_pid: Some((0x10C4, 0xEA60)),
            likely_esp: is_likely_esp_port(Some((0x10C4, 0xEA60))),
        },
        DetectedPort {
            name: "/dev/ttyACM0".into(),
            product: "Espressif USB JTAG/Serial".into(),
            vid_pid: Some((0x303A, 0x1001)),
            likely_esp: is_likely_esp_port(Some((0x303A, 0x1001))),
        },
        DetectedPort {
            name: "/dev/ttyUSB1".into(),
            product: "FTDI Generic".into(),
            vid_pid: Some((0x0403, 0x6001)),
            likely_esp: is_likely_esp_port(Some((0x0403, 0x6001))),
        },
    ];
    sort_detected_ports(&mut ports);
    assert_eq!(ports[0].name, "/dev/ttyACM0");
    assert_eq!(ports[1].name, "/dev/ttyUSB0");
    assert_eq!(ports[2].name, "/dev/ttyUSB1");
    assert_eq!(ports[3].name, "/dev/ttyS0");
}

#[test]
fn uart_ring_buffer_bounds_memory() {
    let mut ring = UartRingBuffer::new(3);
    for i in 0..5 {
        ring.push_line(format!("line {i}"));
    }
    assert_eq!(ring.lines().len(), 3);
    assert_eq!(ring.lines()[0], "line 2");
    assert_eq!(ring.lines()[2], "line 4");
}

#[test]
fn scales_write_timeout_and_validates_otadata_and_manifest_round_trip() {
    let small = compute_segment_write_timeout(4096, BaudRate::B921600);
    assert_eq!(small, DEFAULT_SERIAL_TIMEOUT);

    let large_slow = compute_segment_write_timeout(6 * 1024 * 1024, BaudRate::B115200);
    assert!(large_slow > Duration::from_secs(500));
    assert!(large_slow <= MAX_SCALED_WRITE_TIMEOUT);

    let large_fast = compute_segment_write_timeout(2 * 1024 * 1024, BaudRate::B921600);
    assert!(large_fast >= MAX_WRITE_TIMEOUT);

    // Erased otadata passes; bad CRC fails; valid CRC passes.
    let mut ota = vec![0xFFu8; ESP_OTADATA_SIZE_BYTES];
    assert!(validate_otadata(&ota).is_ok());
    ota[0..4].copy_from_slice(&1u32.to_le_bytes());
    assert!(validate_otadata(&ota).is_err());
    let crc = esp_rom_crc32_le(&ota[0..4]);
    ota[28..32].copy_from_slice(&crc.to_le_bytes());
    assert!(validate_otadata(&ota).is_ok());

    // Manifest JSON round-trips with serde_json including escaped chars and optional fields.
    for chip in [
        ChipFamily::Esp32C3,
        ChipFamily::Esp32S3,
        ChipFamily::Esp32S31,
    ] {
        let manifest = BackupManifest {
            device_id: "xteink \"x4\"\nrev\t1".into(),
            chip,
            start_offset: 0,
            length_bytes: 4096,
            sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
            created_at_utc: nuflash_core::CreatedAtUtc::now(),
            nuflash_version: APP_VERSION.into(),
            flash_size_bytes: Some(16 * 1024 * 1024),
            jedec_id: Some(0xEF4018),
            mac_address: Some("AA:BB:CC:DD:EE:FF".into()),
            generation: None,
        };
        let json = manifest_to_json(&manifest).unwrap();
        let parsed: BackupManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, manifest);

        let manifest_none = BackupManifest {
            flash_size_bytes: None,
            jedec_id: None,
            mac_address: None,
            generation: None,
            ..manifest
        };
        let parsed_none: BackupManifest =
            serde_json::from_str(&manifest_to_json(&manifest_none).unwrap()).unwrap();
        assert_eq!(parsed_none, manifest_none);
    }
}

#[test]
fn enforces_bootloader_guard_and_retries_transient_reads() {
    let mut plan = base_plan(ChipFamily::Esp32C3);
    plan.segments = vec![FlashSegment {
        label: "bootloader".into(),
        offset: 0,
        size_bytes: 0x9000,
        filename: "bootloader.bin".into(),
    }];
    let big_boot = make_valid_esp_image(ChipFamily::Esp32C3, 0x9000);
    assert!(matches!(
        validate_flash_payloads(&plan, &[(&plan.segments[0], &big_boot)]),
        Err(EspError::Validation(
            ValidationError::OverlappingSegments { .. }
        ))
    ));

    struct FlakyReadTransport {
        inner: MockTransport,
        remaining_failures: u8,
    }
    impl FlashTransport for FlakyReadTransport {
        fn connect(&mut self, p: &str, b: BaudRate, t: Duration) -> Result<(), EspError> {
            self.inner.connect(p, b, t)
        }
        fn probe(&mut self) -> Result<ProbeInfo, EspError> {
            self.inner.probe()
        }
        fn erase_full(&mut self) -> Result<(), EspError> {
            self.inner.erase_full()
        }
        fn repair_partitions(&mut self) -> Result<(), EspError> {
            self.inner.repair_partitions()
        }
        fn write_segment(&mut self, s: &FlashSegment, d: &[u8]) -> Result<(), EspError> {
            self.inner.write_segment(s, d)
        }
        fn read_region(&mut self, offset: u32, length: u32) -> Result<Vec<u8>, EspError> {
            if self.remaining_failures > 0 {
                self.remaining_failures -= 1;
                return Err(EspError::Transport("transient glitch".into()));
            }
            self.inner.read_region(offset, length)
        }
        fn hard_reset(&mut self) -> Result<(), EspError> {
            self.inner.hard_reset()
        }
    }

    let mut flaky = FlakyReadTransport {
        inner: MockTransport::new(ChipFamily::Esp32C3),
        remaining_failures: 1,
    };
    let mut received = 0usize;
    flaky
        .read_region_chunked(0, 4096, 4096, &mut |chunk| {
            received += chunk.len();
            Ok(())
        })
        .unwrap();
    assert_eq!(received, 4096);

    let mut exhausted = FlakyReadTransport {
        inner: MockTransport::new(ChipFamily::Esp32C3),
        remaining_failures: 5,
    };
    assert!(matches!(
        exhausted.read_region_chunked(0, 4096, 4096, &mut |_| Ok(())),
        Err(EspError::Transport(_))
    ));
}

#[test]
fn verify_segment_streaming_honors_cancel_flag() {
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    let seg = FlashSegment {
        label: "app0".into(),
        offset: 0x10000,
        size_bytes: 4096,
        filename: "app.bin".into(),
    };
    let payload = vec![0x5Au8; 4096];
    let cancel = AtomicBool::new(true);
    assert!(matches!(
        verify_segment_streaming(&mut mock, &seg, &payload, &cancel),
        Err(EspError::Cancelled {
            stage: FlashStage::Verifying
        })
    ));
}

#[test]
fn flashes_in_ascending_offset_order_with_monotonic_progress_and_cancels_retries() {
    let mut plan = base_plan(ChipFamily::Esp32C3);
    plan.erase_before_write = false;
    plan.repair_partitions = false;
    let seg_boot = FlashSegment {
        label: "bootloader".into(),
        offset: 0x0,
        size_bytes: 48,
        filename: "bootloader.bin".into(),
    };
    let seg_app = FlashSegment {
        label: "app0".into(),
        offset: 0x10000,
        size_bytes: 48,
        filename: "app.bin".into(),
    };
    // Supply segments in reverse offset order to verify deterministic sorting.
    plan.segments = vec![seg_app.clone(), seg_boot.clone()];
    let boot_img = make_valid_esp_image(ChipFamily::Esp32C3, 48);
    let app_img = make_valid_esp_image(ChipFamily::Esp32C3, 48);
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    let (tx, rx) = mpsc::channel();
    let cancel = AtomicBool::new(false);

    let (proof, _proof_guard) = backup_proof(ChipFamily::Esp32C3);
    execute_flash_guarded(
        &mut mock,
        "/dev/ttyACM0",
        &plan,
        &[
            SegmentPayload {
                segment: &seg_app,
                data: &app_img,
                expected_sha256: None,
            },
            SegmentPayload {
                segment: &seg_boot,
                data: &boot_img,
                expected_sha256: None,
            },
        ],
        Some(&proof),
        Some(tx),
        &cancel,
    )
    .unwrap();

    let written_offsets: Vec<u32> = mock.written.iter().map(|(o, _)| *o).collect();
    assert_eq!(written_offsets, vec![0x0, 0x10000]);

    let events: Vec<FlashEvent> = rx.try_iter().collect();
    for pair in events.windows(2) {
        assert!(
            pair[1].progress_percent >= pair[0].progress_percent,
            "progress regressed: {:?} -> {:?}",
            pair[0],
            pair[1]
        );
    }

    // read_region_chunked_with_cancel must abort immediately without exhausting retries.
    struct CountingFailTransport(u8);
    impl FlashTransport for CountingFailTransport {
        fn connect(&mut self, _: &str, _: BaudRate, _: Duration) -> Result<(), EspError> {
            Ok(())
        }
        fn probe(&mut self) -> Result<ProbeInfo, EspError> {
            Ok(ProbeInfo {
                chip: ChipFamily::Esp32C3,
                flash_size_bytes: 4 * 1024 * 1024,
                jedec_id: 0,
                mac_address: None,
                chip_revision: None,
                security: Some(SecurityState::default()),
            })
        }
        fn erase_full(&mut self) -> Result<(), EspError> {
            Ok(())
        }
        fn repair_partitions(&mut self) -> Result<(), EspError> {
            Ok(())
        }
        fn write_segment(&mut self, _: &FlashSegment, _: &[u8]) -> Result<(), EspError> {
            Ok(())
        }
        fn read_region(&mut self, _: u32, _: u32) -> Result<Vec<u8>, EspError> {
            self.0 += 1;
            Err(EspError::Transport("glitched".into()))
        }
        fn hard_reset(&mut self) -> Result<(), EspError> {
            Ok(())
        }
    }
    let mut counting = CountingFailTransport(0);
    let pre_cancelled = AtomicBool::new(true);
    assert!(matches!(
        counting.read_region_chunked_with_cancel(
            0,
            4096,
            4096,
            &pre_cancelled,
            FlashStage::Reading,
            &mut |_| Ok(())
        ),
        Err(EspError::Cancelled {
            stage: FlashStage::Reading
        })
    ));
    assert_eq!(counting.0, 0);
}

#[test]
fn crc32_matches_esp_rom_vector_and_validates_otadata_state() {
    // ESP ROM semantics, not IEEE CRC-32: `esp_rom_crc32_le` inverts its
    // seed and result, and the bootloader seeds it with `UINT32_MAX`
    // (`bootloader_common_ota_select_crc`), so the reflected polynomial
    // starts from 0. The IEEE check value 0xCBF4_3926 would require
    // seeding the ROM function with 0. Cross-checked against ESP-IDF
    // `otatool.py`: `binascii.crc32(data, 0xFFFFFFFF)`.
    assert_eq!(esp_rom_crc32_le(b"123456789"), 0xD202_D277);
    // Known otadata CRC for ota_seq = 1.
    assert_eq!(esp_rom_crc32_le(&1u32.to_le_bytes()), 0x4743_989A);

    let mut ota = vec![0xFFu8; ESP_OTADATA_SIZE_BYTES];
    ota[0..4].copy_from_slice(&1u32.to_le_bytes());
    let crc = esp_rom_crc32_le(&ota[0..4]);
    ota[28..32].copy_from_slice(&crc.to_le_bytes());
    // Invalid ota_state (99) must be rejected even when CRC matches.
    ota[24..28].copy_from_slice(&99u32.to_le_bytes());
    assert!(validate_otadata(&ota).is_err());
    // Valid ESP_OTA_IMG_VALID (2) passes.
    ota[24..28].copy_from_slice(&2u32.to_le_bytes());
    assert!(validate_otadata(&ota).is_ok());
}

#[test]
fn validates_mislabeled_segments_by_offset_and_magic() {
    let mut plan = base_plan(ChipFamily::Esp32C3);
    let seg = FlashSegment {
        label: "custom_slot".into(),
        offset: 0x10000,
        size_bytes: 48,
        filename: "custom.bin".into(),
    };
    plan.segments = vec![seg.clone()];
    let wrong_chip = make_valid_esp_image(ChipFamily::Esp32S3, 48);
    assert!(validate_flash_payloads(&plan, &[(&seg, &wrong_chip)]).is_err());
}

#[test]
fn rejects_zero_chunk_size_and_skips_retries_on_fatal_error() {
    struct FatalTransport(u8);
    impl FlashTransport for FatalTransport {
        fn connect(&mut self, _: &str, _: BaudRate, _: Duration) -> Result<(), EspError> {
            Ok(())
        }
        fn probe(&mut self) -> Result<ProbeInfo, EspError> {
            Ok(ProbeInfo {
                chip: ChipFamily::Esp32C3,
                flash_size_bytes: 4 * 1024 * 1024,
                jedec_id: 0,
                mac_address: None,
                chip_revision: None,
                security: Some(SecurityState::default()),
            })
        }
        fn erase_full(&mut self) -> Result<(), EspError> {
            Ok(())
        }
        fn repair_partitions(&mut self) -> Result<(), EspError> {
            Ok(())
        }
        fn write_segment(&mut self, _: &FlashSegment, _: &[u8]) -> Result<(), EspError> {
            Ok(())
        }
        fn read_region(&mut self, _: u32, _: u32) -> Result<Vec<u8>, EspError> {
            self.0 += 1;
            Err(EspError::Transport("device disconnected".into()))
        }
        fn hard_reset(&mut self) -> Result<(), EspError> {
            Ok(())
        }
    }
    let mut t = FatalTransport(0);
    assert!(matches!(
        t.read_region_chunked(0, 4096, 0, &mut |_| Ok(())),
        Err(EspError::InvalidBackupRequest(_))
    ));
    assert!(t
        .read_region_chunked(0, 4096, 4096, &mut |_| Ok(()))
        .is_err());
    assert_eq!(t.0, 1);
}

#[test]
fn uart_ring_buffer_truncates_runaway_line_and_progress_stays_monotonic() {
    let mut ring = UartRingBuffer::new(4);
    ring.push_line("a".repeat(MAX_UART_LINE_BYTES + 200));
    assert!(ring.lines()[0].len() <= MAX_UART_LINE_BYTES + 20);
    assert!(ring.lines()[0].ends_with("...[truncated]"));

    let (tx, rx) = mpsc::channel();
    let mut tracker = ProgressTracker::new(Some(tx));
    tracker.emit(FlashStage::Writing, 50, "halfway");
    tracker.emit(FlashStage::Writing, 40, "regressed");
    let events: Vec<FlashEvent> = rx.try_iter().collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].progress_percent, 50);
}

#[test]
fn identify_reads_probe_and_partition_table_readonly() {
    let mut mock = MockTransport::new(ChipFamily::Esp32S31);
    // Valid table at 0x8000: nvs + app0, erased tail, no MD5 entry.
    let mut table = vec![0xFFu8; PARTITION_TABLE_READ_BYTES as usize];
    for (idx, (ty, sub, off, size, label)) in [
        (0x01u8, 0x02u8, 0x9000u32, 0x5000u32, "nvs"),
        (0x00, 0x10, 0x10000, 0x30_0000, "app0"),
    ]
    .iter()
    .enumerate()
    {
        let e = &mut table[idx * 32..(idx + 1) * 32];
        e[0..2].copy_from_slice(&ESP_PARTITION_MAGIC);
        e[2] = *ty;
        e[3] = *sub;
        e[4..8].copy_from_slice(&off.to_le_bytes());
        e[8..12].copy_from_slice(&size.to_le_bytes());
        e[12..12 + label.len()].copy_from_slice(label.as_bytes());
        e[12 + label.len()..28].fill(0);
    }
    mock.written.push((DEFAULT_PARTITION_TABLE_OFFSET, table));
    let identity =
        identify_device_with_transport(&mut mock, "/dev/ttyACM0", BaudRate::B115200).unwrap();
    assert_eq!(identity.probe.chip, ChipFamily::Esp32S31);
    assert_eq!(
        identity.probe.mac_address.as_deref(),
        Some("02:00:00:00:00:01")
    );
    assert!(
        identity.partition_error.is_none(),
        "{:?}",
        identity.partition_error
    );
    assert_eq!(identity.partitions.len(), 2);
    assert_eq!(identity.partitions[1].label, "app0");
    assert!(!mock.erased && !mock.repaired);
}

#[test]
fn identify_reports_bad_partition_table_without_failing() {
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    mock.partition_table = None;
    let identity =
        identify_device_with_transport(&mut mock, "/dev/ttyACM0", BaudRate::B115200).unwrap();
    assert_eq!(identity.probe.chip, ChipFamily::Esp32C3);
    assert!(identity.partitions.is_empty());
    assert!(identity.partition_error.is_some());
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static TEST_DIR_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn backup_device_readonly_uses_probed_flash_size_and_honours_cancel() {
    let dir_guard = TempDirGuard::new("nuflash-phase1");
    let dir = &dir_guard.path;
    let out = dir.join("full.bin");
    let mut mock = MockTransport::new(ChipFamily::Esp32S31);
    mock.probe.flash_size_bytes = 16 * 1024;
    let cancel = AtomicBool::new(false);
    let (probe, manifest) = backup_device_readonly(
        &mut mock,
        "/dev/ttyACM0",
        BaudRate::B921600,
        "metalio-eink4-plus",
        0,
        None,
        &out,
        None,
        &cancel,
    )
    .unwrap();
    assert_eq!(probe.chip, ChipFamily::Esp32S31);
    assert_eq!(manifest.length_bytes, 16 * 1024);
    assert_eq!(manifest.sha256, sha256_hex(&vec![0x5A; 16 * 1024]));
    assert_eq!(fs::read(&out).unwrap().len(), 16 * 1024);
    assert!(dir.join("full.manifest.json").exists());
    assert!(!mock.erased && !mock.repaired && mock.written.is_empty());

    // Pre-cancelled backup leaves no output file behind.
    let out2 = dir.join("cancelled.bin");
    let cancel = AtomicBool::new(true);
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    assert!(backup_device_readonly(
        &mut mock,
        "/dev/ttyACM0",
        BaudRate::B921600,
        "x4",
        0,
        Some(4096),
        &out2,
        None,
        &cancel,
    )
    .is_err());
    assert!(!out2.exists());
}

#[test]
fn backup_proof_rejects_mismatched_mac_address() {
    let dir_guard = TempDirGuard::new("nuflash-mac-check");
    let path = dir_guard.path.join("full.bin");
    let file = File::create(&path).unwrap();
    file.set_len(16 * 1024 * 1024).unwrap();
    drop(file);
    let proof = BackupProof {
        manifest: BackupManifest {
            device_id: "x4".into(),
            chip: ChipFamily::Esp32C3,
            start_offset: 0,
            length_bytes: 16 * 1024 * 1024,
            sha256: sha256_reader(File::open(&path).unwrap()).unwrap(),
            created_at_utc: nuflash_core::CreatedAtUtc::now(),
            nuflash_version: APP_VERSION.into(),
            flash_size_bytes: Some(16 * 1024 * 1024),
            jedec_id: None,
            mac_address: Some("11:22:33:44:55:66".into()),
            generation: None,
        },
        path,
    };
    let wrong_probe = ProbeInfo {
        chip: ChipFamily::Esp32C3,
        flash_size_bytes: 16 * 1024 * 1024,
        jedec_id: 0,
        mac_address: Some("AA:BB:CC:DD:EE:FF".into()),
        chip_revision: None,
        security: Some(SecurityState::default()),
    };
    assert!(matches!(
        proof.validate_for(&wrong_probe),
        Err(EspError::Guardrail(_))
    ));
}

#[test]
fn validate_partition_fit_reads_0x0c00_and_requires_app_partition() {
    let mut table = vec![0xFFu8; PARTITION_TABLE_READ_BYTES as usize];
    // Data partition (type 0x01) at 0x10000 (not an app partition).
    table[0..2].copy_from_slice(&ESP_PARTITION_MAGIC);
    table[2] = 0x01;
    table[3] = 0x02;
    table[4..8].copy_from_slice(&0x10000u32.to_le_bytes());
    table[8..12].copy_from_slice(&0x10000u32.to_le_bytes());
    table[12..19].copy_from_slice(b"storage");
    table[19..28].fill(0);
    // Non-0xFF trailing bytes in 0x8C00..0x9000 must not break reading 0x0C00 bytes.
    table[0x0C10] = 0xAB;

    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    mock.partition_table = Some(table);
    let seg = FlashSegment {
        label: "app0".into(),
        offset: 0x10000,
        size_bytes: 0x1000,
        filename: "app0.bin".into(),
    };
    let mut plan = base_plan(ChipFamily::Esp32C3);
    plan.segments = vec![seg.clone()];
    let data = make_valid_esp_image(ChipFamily::Esp32C3, 0x1000);
    let payload = SegmentPayload {
        segment: &seg,
        data: &data,
        expected_sha256: None,
    };
    let probe = mock.probe.clone();
    let res = validate_partition_fit(&mut mock, &plan, &[payload], &probe);
    assert!(matches!(res, Err(EspError::Guardrail(_))));

    // Valid app partition (type 0x00) at 0x10000 passes even with non-0xFF byte at 0x0C10.
    let mut app_table = mock_partition_table();
    app_table[0x0C10] = 0xAB;
    mock.partition_table = Some(app_table);
    assert!(validate_partition_fit(&mut mock, &plan, &[payload], &probe).is_ok());
}

#[test]
fn validate_partition_fit_checks_0x8c00_to_0x10000_segments() {
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    let probe = mock.probe.clone();

    // 0x8C00..0x9000 reserved tail is always refused.
    let tail_seg = FlashSegment {
        label: "tail".into(),
        offset: 0x8C00,
        size_bytes: 0x400,
        filename: "tail.bin".into(),
    };
    let mut plan = base_plan(ChipFamily::Esp32C3);
    plan.segments = vec![tail_seg.clone()];
    let small = vec![0x11u8; 0x400];
    let tail_payload = SegmentPayload {
        segment: &tail_seg,
        data: &small,
        expected_sha256: None,
    };
    // Unknown kind in the reserved tail: refused by the kind
    // allowlist (NL2-03) before any fit check.
    assert!(matches!(
        validate_partition_fit(&mut mock, &plan, &[tail_payload], &probe),
        Err(EspError::InvalidPayload(_))
    ));

    // 0x9000 matching mock `nvs` partition (size 0x5000) passes when it fits.
    let nvs_seg = FlashSegment {
        label: "nvs".into(),
        offset: 0x9000,
        size_bytes: 0x1000,
        filename: "nvs.bin".into(),
    };
    plan.segments = vec![nvs_seg.clone()];
    let nvs_data = vec![0x22u8; 0x1000];
    let nvs_payload = SegmentPayload {
        segment: &nvs_seg,
        data: &nvs_data,
        expected_sha256: None,
    };
    assert!(validate_partition_fit(&mut mock, &plan, &[nvs_payload], &probe).is_ok());

    // Oversized 0x9000 segment (> 0x5000) is refused.
    let big_nvs_seg = FlashSegment {
        label: "nvs".into(),
        offset: 0x9000,
        size_bytes: 0x6000,
        filename: "nvs.bin".into(),
    };
    plan.segments = vec![big_nvs_seg.clone()];
    let big_nvs_data = vec![0x22u8; 0x6000];
    let big_nvs_payload = SegmentPayload {
        segment: &big_nvs_seg,
        data: &big_nvs_data,
        expected_sha256: None,
    };
    assert!(matches!(
        validate_partition_fit(&mut mock, &plan, &[big_nvs_payload], &probe),
        Err(EspError::Guardrail(_))
    ));

    // Unmatched offset 0xA000 is refused.
    let unaligned_seg = FlashSegment {
        label: "custom".into(),
        offset: 0xA000,
        size_bytes: 0x1000,
        filename: "custom.bin".into(),
    };
    plan.segments = vec![unaligned_seg.clone()];
    let unaligned_payload = SegmentPayload {
        segment: &unaligned_seg,
        data: &nvs_data,
        expected_sha256: None,
    };
    assert!(matches!(
        validate_partition_fit(&mut mock, &plan, &[unaligned_payload], &probe),
        Err(EspError::InvalidPayload(_))
    ));
}

#[test]
fn backup_overwrite_cleans_temps_and_restores_on_manifest_rename_failure() {
    let dir_guard = TempDirGuard::new("nuflash-rollback");
    let out = dir_guard.path.join("backup.bin");
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    let cancel = AtomicBool::new(false);

    // First backup creates backup.bin + backup.manifest.json cleanly.
    backup_flash_to_file_with_progress(
        &mut mock,
        "/dev/ttyACM0",
        BaudRate::B921600,
        "x4",
        ChipFamily::Esp32C3,
        0,
        4096,
        &out,
        None,
        &cancel,
    )
    .unwrap();

    // Overwrite existing backup.bin and verify no leftover temp/rollback files remain.
    mock.flash_bytes.fill(0x33);
    let second = backup_flash_to_file_with_progress(
        &mut mock,
        "/dev/ttyACM0",
        BaudRate::B921600,
        "x4",
        ChipFamily::Esp32C3,
        0,
        4096,
        &out,
        None,
        &cancel,
    )
    .unwrap();
    assert!(second.verify_file(&out).unwrap());
    let leftovers: Vec<_> = fs::read_dir(&dir_guard.path)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name().to_str().is_some_and(|n| {
                n.contains("nuflash-tmp")
                    || n.contains("nuflash-rollback")
                    || n.contains("nuflash-manifest-tmp")
            })
        })
        .collect();
    assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");

    // Simulate manifest rename failure by replacing backup.manifest.json with a non-empty directory.
    let prev_bytes = fs::read(&out).unwrap();
    let manifest_path = manifest_path_for(&out);
    fs::remove_file(&manifest_path).unwrap();
    fs::create_dir_all(manifest_path.join("blocker")).unwrap();
    mock.flash_bytes.fill(0x77);

    let err = backup_flash_to_file_with_progress(
        &mut mock,
        "/dev/ttyACM0",
        BaudRate::B921600,
        "x4",
        ChipFamily::Esp32C3,
        0,
        4096,
        &out,
        None,
        &cancel,
    )
    .unwrap_err();
    assert!(matches!(err, EspError::Io(_)));
    assert_eq!(
        fs::read(&out).unwrap(),
        prev_bytes,
        "rollback must restore previous .bin when manifest rename fails"
    );
}

#[test]
fn pre_cancelled_flash_and_identify_abort_before_hashing_or_probing() {
    let plan = base_plan(ChipFamily::Esp32C3);
    let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
    let (proof, _proof_guard) = backup_proof(ChipFamily::Esp32C3);
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    let cancel = AtomicBool::new(true);

    // Even with a mismatching expected_sha256, pre-cancellation aborts before hashing.
    let bad_hash = [SegmentPayload {
        segment: &plan.segments[0],
        data: &payload,
        expected_sha256: Some("0000000000000000000000000000000000000000000000000000000000000000"),
    }];
    assert!(matches!(
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &bad_hash,
            Some(&proof),
            None,
            &cancel,
        ),
        Err(EspError::Cancelled {
            stage: FlashStage::Idle
        })
    ));
    assert!(mock.written.is_empty());

    // Cancellable identify aborts cleanly without touching transport.
    mock.failures.connect = true;
    assert!(matches!(
        identify_device_with_transport_cancellable(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B115200,
            &cancel,
        ),
        Err(EspError::Cancelled {
            stage: FlashStage::Connecting
        })
    ));
}
#[test]
fn restore_writes_full_backup_and_refuses_mismatched_proof_nl2_01() {
    let cancel = AtomicBool::new(false);
    let (proof, _guard) = backup_proof(ChipFamily::Esp32C3);
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    let (tx, rx) = mpsc::channel();
    execute_restore_guarded(
        &mut mock,
        "/dev/ttyACM0",
        BaudRate::B460800,
        &proof,
        Some("test-reader"),
        Some(tx),
        &cancel,
    )
    .unwrap();
    // 16 MiB in 256 KiB chunks, verified, reset.
    assert_eq!(mock.written.len(), 64);
    assert_eq!(mock.written[0].0, 0);
    assert!(mock.reset);
    assert_eq!(rx.try_iter().last().unwrap().message, "Restore complete");

    // Wrong reader profile binding refuses before writing.
    let mut mock2 = MockTransport::new(ChipFamily::Esp32C3);
    assert!(matches!(
        execute_restore_guarded(
            &mut mock2,
            "/dev/ttyACM0",
            BaudRate::B460800,
            &proof,
            Some("other-reader"),
            None,
            &cancel,
        ),
        Err(EspError::Guardrail(_))
    ));
    assert!(mock2.written.is_empty());

    // Legacy proof without MAC cannot authorize restore/flash
    // on a device that reports a MAC (NL2-04).
    let (mut legacy, _legacy_guard) = backup_proof(ChipFamily::Esp32C3);
    legacy.manifest.mac_address = None;
    let mut mock3 = MockTransport::new(ChipFamily::Esp32C3);
    assert!(matches!(
        execute_restore_guarded(
            &mut mock3,
            "/dev/ttyACM0",
            BaudRate::B460800,
            &legacy,
            None,
            None,
            &cancel,
        ),
        Err(EspError::Guardrail(_))
    ));
    assert!(mock3.written.is_empty());
}

#[test]
fn unknown_segment_kinds_and_no_app_table_refused_nl2_03() {
    // Garbage at app offset with app label: magic check refuses.
    let mut plan = base_plan(ChipFamily::Esp32C3);
    let garbage = vec![0x42u8; 48];
    assert!(validate_flash_payloads(&plan, &[(&plan.segments[0], &garbage)]).is_err());

    // Unknown label at app offset: allowlist refuses even with
    // a valid image.
    plan.segments[0].label = "mystery".into();
    let img = make_valid_esp_image(ChipFamily::Esp32C3, 48);
    assert!(matches!(
        validate_flash_payloads(&plan, &[(&plan.segments[0], &img)]),
        Err(EspError::InvalidPayload(_))
    ));

    // Segment in reserved 0x1000..0x8000 region refused.
    plan.segments[0].label = "data:blob".into();
    plan.segments[0].offset = 0x4000;
    assert!(validate_flash_payloads(&plan, &[(&plan.segments[0], &img)]).is_err());

    // Plan carrying a partition table without app slots +
    // app segment: fit check refuses (no early return).
    let mut pt = vec![0xFFu8; 64];
    pt[0..2].copy_from_slice(&ESP_PARTITION_MAGIC);
    pt[2] = 0x01;
    pt[3] = 0x02;
    pt[4..8].copy_from_slice(&0x9000u32.to_le_bytes());
    pt[8..12].copy_from_slice(&0x5000u32.to_le_bytes());
    pt[12..15].copy_from_slice(b"nvs");
    let mut plan2 = base_plan(ChipFamily::Esp32C3);
    plan2.segments = vec![
        FlashSegment {
            label: "partitions".into(),
            offset: 0x8000,
            size_bytes: 64,
            filename: "partitions.bin".into(),
        },
        FlashSegment {
            label: "app0".into(),
            offset: 0x10000,
            size_bytes: 48,
            filename: "app.bin".into(),
        },
    ];
    assert!(validate_flash_payloads(
        &plan2,
        &[(&plan2.segments[0], &pt), (&plan2.segments[1], &img)]
    )
    .is_err());
}

#[test]
fn baud_fallback_and_security_refusal_nl2_06_09() {
    struct FlakyBaud {
        inner: MockTransport,
        attempts: Vec<BaudRate>,
    }
    impl FlashTransport for FlakyBaud {
        fn connect(&mut self, _p: &str, b: BaudRate, _t: Duration) -> Result<(), EspError> {
            self.attempts.push(b);
            if b != BaudRate::B115200 {
                return Err(EspError::Transport("sync failed".into()));
            }
            Ok(())
        }
        fn probe(&mut self) -> Result<ProbeInfo, EspError> {
            self.inner.probe()
        }
        fn erase_full(&mut self) -> Result<(), EspError> {
            self.inner.erase_full()
        }
        fn repair_partitions(&mut self) -> Result<(), EspError> {
            self.inner.repair_partitions()
        }
        fn write_segment(&mut self, s: &FlashSegment, d: &[u8]) -> Result<(), EspError> {
            self.inner.write_segment(s, d)
        }
        fn read_region(&mut self, o: u32, l: u32) -> Result<Vec<u8>, EspError> {
            self.inner.read_region(o, l)
        }
        fn hard_reset(&mut self) -> Result<(), EspError> {
            self.inner.hard_reset()
        }
    }
    let cancel = AtomicBool::new(false);
    let mut flaky = FlakyBaud {
        inner: MockTransport::new(ChipFamily::Esp32C3),
        attempts: Vec::new(),
    };
    let (_probe, effective) =
        connect_with_baud_fallback(&mut flaky, "/dev/ttyACM0", BaudRate::B921600, &cancel).unwrap();
    assert_eq!(effective, BaudRate::B115200);
    assert_eq!(
        flaky.attempts,
        vec![BaudRate::B921600, BaudRate::B460800, BaudRate::B115200]
    );
    assert_eq!(lower_baud(BaudRate::B115200), None);

    // Secure-boot device: flash refused before writing.
    let plan = base_plan(ChipFamily::Esp32C3);
    let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
    let (proof, _guard) = backup_proof(ChipFamily::Esp32C3);
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    mock.probe.security = Some(SecurityState {
        secure_boot_enabled: true,
        flash_encryption_enabled: false,
        secure_download_mode: false,
    });
    assert!(matches!(
        execute_flash_guarded(
            &mut mock,
            "/dev/ttyACM0",
            &plan,
            &payloads(&plan, &payload),
            Some(&proof),
            None,
            &cancel,
        ),
        Err(EspError::Guardrail(_))
    ));
    assert!(mock.written.is_empty());
}

#[test]
fn chunked_write_cancels_between_chunks_nl2_05() {
    // Merged-sized segment via restore path is covered above;
    // here a large app segment cancels after the first chunk.
    let mut plan = base_plan(ChipFamily::Esp32C3);
    plan.segments[0].size_bytes = (FLASH_WRITE_CHUNK_BYTES * 2) as u32;
    // App image header/checksum only cover the first bytes; use
    // data segment instead to isolate chunking behaviour.
    plan.segments[0].label = "data:blob".into();
    plan.segments[0].offset = 0x9000;
    let data = vec![0xA5u8; FLASH_WRITE_CHUNK_BYTES * 2];
    let (proof, _guard) = backup_proof(ChipFamily::Esp32C3);
    let cancel = Arc::new(AtomicBool::new(false));
    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    mock.cancel_on_write = Some(Arc::clone(&cancel));
    // Device table has nvs @0x9000 size 0x5000: too small, so
    // this would refuse on fit; enlarge via custom table.
    let mut table = vec![0xFFu8; PARTITION_TABLE_READ_BYTES as usize];
    table[0..2].copy_from_slice(&ESP_PARTITION_MAGIC);
    table[2] = 0x01;
    table[3] = 0x82;
    table[4..8].copy_from_slice(&0x9000u32.to_le_bytes());
    table[8..12].copy_from_slice(&0x10_0000u32.to_le_bytes());
    table[12..16].copy_from_slice(b"blob");
    table[16..28].fill(0);
    mock.partition_table = Some(table);
    let res = execute_flash_guarded(
        &mut mock,
        "/dev/ttyACM0",
        &plan,
        &payloads(&plan, &data),
        Some(&proof),
        None,
        &cancel,
    );
    assert!(
        matches!(res, Err(EspError::Cancelled { .. })),
        "res={res:?} written={}",
        mock.written.len()
    );
    assert_eq!(mock.written.len(), 1);
}

#[test]
fn typed_transport_retry_policy_nl2_12() {
    struct Faulty {
        inner: MockTransport,
        failures: Vec<EspError>,
        reconnects: usize,
        reads: usize,
    }
    impl FlashTransport for Faulty {
        fn connect(&mut self, p: &str, b: BaudRate, t: Duration) -> Result<(), EspError> {
            self.inner.connect(p, b, t)
        }
        fn probe(&mut self) -> Result<ProbeInfo, EspError> {
            self.inner.probe()
        }
        fn erase_full(&mut self) -> Result<(), EspError> {
            self.inner.erase_full()
        }
        fn repair_partitions(&mut self) -> Result<(), EspError> {
            self.inner.repair_partitions()
        }
        fn write_segment(&mut self, s: &FlashSegment, d: &[u8]) -> Result<(), EspError> {
            self.inner.write_segment(s, d)
        }
        fn read_region(&mut self, offset: u32, length: u32) -> Result<Vec<u8>, EspError> {
            self.reads += 1;
            if !self.failures.is_empty() {
                return Err(self.failures.remove(0));
            }
            self.inner.read_region(offset, length)
        }
        fn hard_reset(&mut self) -> Result<(), EspError> {
            self.inner.hard_reset()
        }
        fn reconnect(&mut self) -> Result<(), EspError> {
            self.reconnects += 1;
            Ok(())
        }
    }
    let cancel = AtomicBool::new(false);
    let sync_err = || EspError::TransportKind {
        kind: TransportErrorKind::Sync,
        message: "desync".into(),
    };

    // Backup/identify read: transient failure reconnects+re-probes.
    let mut faulty = Faulty {
        inner: MockTransport::new(ChipFamily::Esp32C3),
        failures: vec![sync_err()],
        reconnects: 0,
        reads: 0,
    };
    let mut got = 0usize;
    faulty
        .read_region_chunked_with_cancel(0, 4096, 4096, &cancel, FlashStage::Reading, &mut |c| {
            got += c.len();
            Ok(())
        })
        .unwrap();
    assert_eq!(got, 4096);
    assert_eq!(faulty.reconnects, 1);

    // Verify read: same-session retry, never reconnect/reset.
    let mut faulty = Faulty {
        inner: MockTransport::new(ChipFamily::Esp32C3),
        failures: vec![sync_err()],
        reconnects: 0,
        reads: 0,
    };
    faulty
        .read_region_chunked_with_cancel(0, 4096, 4096, &cancel, FlashStage::Verifying, &mut |_| {
            Ok(())
        })
        .unwrap();
    assert_eq!(faulty.reconnects, 0);
    assert!(!faulty.inner.reset);

    // Fatal kind: no retry at all.
    let mut faulty = Faulty {
        inner: MockTransport::new(ChipFamily::Esp32C3),
        failures: vec![EspError::TransportKind {
            kind: TransportErrorKind::Disconnected,
            message: "gone".into(),
        }],
        reconnects: 0,
        reads: 0,
    };
    assert!(faulty
        .read_region_chunked_with_cancel(0, 4096, 4096, &cancel, FlashStage::Reading, &mut |_| Ok(
            ()
        ))
        .is_err());
    assert_eq!(faulty.reads, 1);
    assert_eq!(faulty.reconnects, 0);

    // 1 MiB stream chunk (NL2-11).
    assert_eq!(FLASH_STREAM_CHUNK_BYTES, 1024 * 1024);
}

#[test]
fn backup_proof_load_and_validate_for_device_enforces_all_bindings() {
    let dir_guard = TempDirGuard::new("nuflash-proof-bindings");
    let bin_path = dir_guard.path.join("device.bin");

    // Missing manifest fails closed.
    assert!(matches!(
        BackupProof::load(&bin_path),
        Err(EspError::Guardrail(_))
    ));

    // Malformed manifest JSON fails closed.
    let manifest_path = manifest_path_for(&bin_path);
    fs::write(&manifest_path, "{not valid json").unwrap();
    assert!(matches!(
        BackupProof::load(&bin_path),
        Err(EspError::Guardrail(_))
    ));

    // Write valid full-flash backup and matching manifest.
    let flash_size: u32 = 16 * 1024 * 1024;
    let file = File::create(&bin_path).unwrap();
    file.set_len(u64::from(flash_size)).unwrap();
    drop(file);
    let sha = sha256_reader(File::open(&bin_path).unwrap()).unwrap();
    let valid_manifest = BackupManifest {
        device_id: "xteink-x4".to_string(),
        chip: ChipFamily::Esp32C3,
        start_offset: 0,
        length_bytes: u64::from(flash_size),
        sha256: sha,
        created_at_utc: nuflash_core::CreatedAtUtc::now(),
        nuflash_version: APP_VERSION.to_string(),
        flash_size_bytes: Some(flash_size),
        jedec_id: Some(0xEF4018),
        mac_address: Some("aa:bb:cc:dd:ee:ff".to_string()),
        generation: Some("gen-1".to_string()),
    };
    fs::write(&manifest_path, manifest_to_json(&valid_manifest).unwrap()).unwrap();

    let loaded = BackupProof::load(&bin_path).unwrap();
    assert_eq!(loaded.path, bin_path);
    let probe = ProbeInfo {
        chip: ChipFamily::Esp32C3,
        flash_size_bytes: flash_size,
        jedec_id: 0xEF4018,
        mac_address: Some("AA:BB:CC:DD:EE:FF".to_string()),
        chip_revision: Some((0, 3)),
        security: Some(SecurityState::default()),
    };
    // Case-insensitive MAC + matching device_id passes.
    assert!(loaded
        .validate_for_device(&probe, Some("xteink-x4"))
        .is_ok());

    // Wrong reader profile rejected.
    assert!(matches!(
        loaded.validate_for_device(&probe, Some("xteink-x3")),
        Err(EspError::Guardrail(_))
    ));

    // Legacy manifest missing flash_size_bytes rejected.
    let mut legacy_size = loaded.clone();
    legacy_size.manifest.flash_size_bytes = None;
    assert!(matches!(
        legacy_size.validate_for(&probe),
        Err(EspError::Guardrail(_))
    ));

    // Legacy manifest missing mac_address rejected when probe reports one.
    let mut legacy_mac = loaded.clone();
    legacy_mac.manifest.mac_address = None;
    assert!(matches!(
        legacy_mac.validate_for(&probe),
        Err(EspError::Guardrail(_))
    ));

    // JEDEC mismatch rejected when both are non-zero.
    let mut bad_jedec = loaded.clone();
    bad_jedec.manifest.jedec_id = Some(0xC84018);
    assert!(matches!(
        bad_jedec.validate_for(&probe),
        Err(EspError::Guardrail(_))
    ));

    // Empty version rejected.
    let mut empty_ver = loaded.clone();
    empty_ver.manifest.nuflash_version = "   ".to_string();
    assert!(matches!(
        empty_ver.validate_for(&probe),
        Err(EspError::Guardrail(_))
    ));

    // Future creation timestamp (> 24h ahead) rejected.
    let mut future = loaded.clone();
    let now_secs = nuflash_core::CreatedAtUtc::now().unix_seconds().unwrap();
    future.manifest.created_at_utc =
        nuflash_core::CreatedAtUtc::from_unix_seconds(now_secs + 172_800);
    assert!(matches!(
        future.validate_for(&probe),
        Err(EspError::Guardrail(_))
    ));
}

#[test]
fn backup_security_refusal_manifest_path_and_temp_guard() {
    let dir_guard = TempDirGuard::new("nuflash-backup-sec");
    let out = dir_guard.path.join("dump.bin");

    // manifest_path_for handles .bin, non-.bin, and extensionless names.
    assert_eq!(
        manifest_path_for(&out),
        dir_guard.path.join("dump.manifest.json")
    );
    assert_eq!(
        manifest_path_for(&dir_guard.path.join("dump.img")),
        dir_guard.path.join("dump.img.manifest.json")
    );
    assert_eq!(
        manifest_path_for(&dir_guard.path.join("rawdump")),
        dir_guard.path.join("rawdump.manifest.json")
    );

    // TempFileGuard deletes uncommitted files and preserves committed files.
    let uncommitted = dir_guard.path.join("tmp-uncommitted");
    fs::write(&uncommitted, b"temp").unwrap();
    {
        let _guard = backup::TempFileGuard::new(uncommitted.clone());
    }
    assert!(!uncommitted.exists());

    let committed = dir_guard.path.join("tmp-committed");
    fs::write(&committed, b"keep").unwrap();
    {
        let mut guard = backup::TempFileGuard::new(committed.clone());
        guard.commit();
    }
    assert!(committed.exists());

    // backup_device_readonly refuses encrypted / secure-download devices.
    let cancel = AtomicBool::new(false);
    for sec in [
        SecurityState {
            flash_encryption_enabled: true,
            ..SecurityState::default()
        },
        SecurityState {
            secure_download_mode: true,
            ..SecurityState::default()
        },
    ] {
        let mut mock = MockTransport::new(ChipFamily::Esp32C3);
        mock.probe.security = Some(sec);
        assert!(matches!(
            backup_device_readonly(
                &mut mock,
                "/dev/ttyACM0",
                BaudRate::B460800,
                "xteink-x4",
                0,
                Some(4096),
                &out,
                None,
                &cancel,
            ),
            Err(EspError::Guardrail(_))
        ));
    }

    // Backward-compatible wrapper backup_flash_to_file works end-to-end.
    let mut ok_mock = MockTransport::new(ChipFamily::Esp32C3);
    let manifest = backup_flash_to_file(
        &mut ok_mock,
        "/dev/ttyACM0",
        BaudRate::B460800,
        "xteink-x4",
        ChipFamily::Esp32C3,
        0,
        4096,
        &out,
    )
    .unwrap();
    assert_eq!(manifest.length_bytes, 4096);
    assert!(out.exists());
    assert!(manifest_path_for(&out).exists());
}

#[test]
fn port_scan_classify_scores_tiers_and_tie_breaks() {
    assert!(is_likely_esp_port(Some((0x303A, 0x1001))));
    assert!(is_likely_esp_port(Some((0x10C4, 0xEA60))));
    assert!(is_likely_esp_port(Some((0x1A86, 0x55D4))));
    assert!(is_likely_esp_port(Some((0x0403, 0x6001))));
    assert!(!is_likely_esp_port(Some((0x1234, 0x5678))));
    assert!(!is_likely_esp_port(None));

    // Native Espressif PID + keyword outranks generic VID and bridge chips.
    assert_eq!(
        classify_esp_port(Some((0x303A, 0x1001)), "USB JTAG/serial debug unit"),
        100
    );
    assert_eq!(classify_esp_port(Some((0x303A, 0x9999)), "Unknown"), 70);
    assert_eq!(classify_esp_port(Some((0x10C4, 0xEA60)), "CP2102N"), 55);
    assert_eq!(classify_esp_port(Some((0x1A86, 0x7523)), "CH340"), 55);
    assert_eq!(classify_esp_port(Some((0x0403, 0x6001)), "FTDI"), 30);
    assert_eq!(classify_esp_port(None, "Xteink X4"), 20);
    assert_eq!(classify_esp_port(None, "Bluetooth-Incoming-Port"), 0);

    let mut ports = vec![
        DetectedPort {
            name: "/dev/ttyB".into(),
            product: "Unknown".into(),
            vid_pid: None,
            likely_esp: false,
        },
        DetectedPort {
            name: "/dev/ttyA".into(),
            product: "Unknown".into(),
            vid_pid: None,
            likely_esp: false,
        },
        DetectedPort {
            name: "/dev/ttyC".into(),
            product: "CP2102".into(),
            vid_pid: Some((0x10C4, 0xEA60)),
            likely_esp: true,
        },
    ];
    sort_detected_ports(&mut ports);
    assert_eq!(
        ports.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        vec!["/dev/ttyC", "/dev/ttyA", "/dev/ttyB"]
    );
}

#[test]
fn error_classification_security_guard_baud_ladder_and_recovery_guidance() {
    // Fatal vs transient transport kinds.
    assert!(TransportErrorKind::ChipMismatch.is_fatal());
    assert!(TransportErrorKind::SecureDownload.is_fatal());
    assert!(TransportErrorKind::PermissionDenied.is_fatal());
    assert!(TransportErrorKind::Disconnected.is_fatal());
    assert!(!TransportErrorKind::Timeout.is_fatal());
    assert!(!TransportErrorKind::Sync.is_fatal());
    assert!(!TransportErrorKind::Other.is_fatal());

    let timeout_err = EspError::Transport("serial read timed out".into());
    assert_eq!(
        timeout_err.transport_kind(),
        Some(TransportErrorKind::Timeout)
    );
    assert!(timeout_err.is_transient_transport());

    let disc_err = EspError::Transport("No such device".into());
    assert_eq!(
        disc_err.transport_kind(),
        Some(TransportErrorKind::Disconnected)
    );
    assert!(!disc_err.is_transient_transport());

    let perm_err = EspError::Transport("Permission denied".into());
    assert_eq!(
        perm_err.transport_kind(),
        Some(TransportErrorKind::PermissionDenied)
    );
    assert!(!perm_err.is_transient_transport());

    let guardrail_err = EspError::Guardrail("refused".into());
    assert_eq!(guardrail_err.transport_kind(), None);
    assert!(!guardrail_err.is_transient_transport());

    // validate_security_for_write checks all 3 flags and allows None / all-false.
    let mut probe = ProbeInfo {
        chip: ChipFamily::Esp32C3,
        flash_size_bytes: 16 * 1024 * 1024,
        jedec_id: 0,
        mac_address: None,
        chip_revision: None,
        security: None,
    };
    assert!(validate_security_for_write(&probe).is_ok());
    probe.security = Some(SecurityState::default());
    assert!(validate_security_for_write(&probe).is_ok());
    for sec in [
        SecurityState {
            secure_boot_enabled: true,
            ..SecurityState::default()
        },
        SecurityState {
            flash_encryption_enabled: true,
            ..SecurityState::default()
        },
        SecurityState {
            secure_download_mode: true,
            ..SecurityState::default()
        },
    ] {
        probe.security = Some(sec);
        assert!(matches!(
            validate_security_for_write(&probe),
            Err(EspError::Guardrail(_))
        ));
    }

    // Complete baud fallback ladder.
    assert_eq!(lower_baud(BaudRate::B921600), Some(BaudRate::B460800));
    assert_eq!(lower_baud(BaudRate::B460800), Some(BaudRate::B115200));
    assert_eq!(lower_baud(BaudRate::B115200), None);

    // Recovery guidance differentiates pre-write vs mutating stages.
    assert!(recovery_guidance(FlashStage::Connecting, false).contains("No flash bytes"));
    assert!(recovery_guidance(FlashStage::Writing, true).contains("Do NOT power off"));
    assert!(recovery_guidance(FlashStage::Reading, true).contains("not modified"));
    assert!(recovery_guidance(FlashStage::Verifying, true).contains("115200"));
    assert!(recovery_guidance(FlashStage::Resetting, true).contains("manual hardware reset"));
}

#[test]
fn execute_flash_guarded_for_device_refuses_wrong_profile_and_allows_match() {
    let plan = base_plan(ChipFamily::Esp32C3);
    let payload = make_valid_esp_image(ChipFamily::Esp32C3, 48);
    let (proof, _guard) = backup_proof(ChipFamily::Esp32C3);
    let cancel = AtomicBool::new(false);

    // Wrong reader profile id refuses before writing.
    let mut mock_bad = MockTransport::new(ChipFamily::Esp32C3);
    let err = execute_flash_guarded_for_device(
        &mut mock_bad,
        "/dev/ttyACM0",
        &plan,
        &payloads(&plan, &payload),
        Some(&proof),
        Some("different-reader"),
        None,
        &cancel,
    );
    assert!(matches!(err, Err(EspError::Guardrail(_))));
    assert!(mock_bad.written.is_empty());

    // Matching reader profile id succeeds.
    let mut mock_ok = MockTransport::new(ChipFamily::Esp32C3);
    execute_flash_guarded_for_device(
        &mut mock_ok,
        "/dev/ttyACM0",
        &plan,
        &payloads(&plan, &payload),
        Some(&proof),
        Some("test-reader"),
        None,
        &cancel,
    )
    .unwrap();
    assert!(!mock_ok.written.is_empty());
}

#[test]
fn execute_restore_rejects_oversized_or_mismatched_manifest_lengths_aud02() {
    let dir_guard = TempDirGuard::new("nuflash-restore-bounds");
    let path = dir_guard.path.join("backup.bin");
    let data = vec![0x5Au8; 4096];
    fs::write(&path, &data).unwrap();
    let sha = sha256_hex(&data);

    let mut mock = MockTransport::new(ChipFamily::Esp32C3);
    mock.probe.flash_size_bytes = 4096;
    let cancel = AtomicBool::new(false);

    // Zero length refused.
    let zero_proof = BackupProof {
        manifest: BackupManifest {
            device_id: "test-reader".into(),
            chip: ChipFamily::Esp32C3,
            start_offset: 0,
            length_bytes: 0,
            sha256: sha.clone(),
            created_at_utc: nuflash_core::CreatedAtUtc::now(),
            nuflash_version: APP_VERSION.into(),
            flash_size_bytes: Some(4096),
            jedec_id: None,
            mac_address: mock.probe.mac_address.clone(),
            generation: None,
        },
        path: path.clone(),
    };
    assert!(matches!(
        execute_restore_guarded(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B460800,
            &zero_proof,
            Some("test-reader"),
            None,
            &cancel
        ),
        Err(EspError::Guardrail(_))
    ));

    // Huge bogus length (> 64 MiB cap) refused without pre-allocating.
    let huge_proof = BackupProof {
        manifest: BackupManifest {
            length_bytes: 65 * 1024 * 1024,
            ..zero_proof.manifest.clone()
        },
        path: path.clone(),
    };
    assert!(matches!(
        execute_restore_guarded(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B460800,
            &huge_proof,
            Some("test-reader"),
            None,
            &cancel
        ),
        Err(EspError::Guardrail(_))
    ));

    // Valid cap but mismatched file length (manifest says 8192, file is 4096) refused pre-alloc.
    let mismatch_proof = BackupProof {
        manifest: BackupManifest {
            length_bytes: 8192,
            ..zero_proof.manifest
        },
        path,
    };
    assert!(matches!(
        execute_restore_guarded(
            &mut mock,
            "/dev/ttyACM0",
            BaudRate::B460800,
            &mismatch_proof,
            Some("test-reader"),
            None,
            &cancel
        ),
        Err(EspError::Guardrail(_))
    ));
    assert!(mock.written.is_empty());
}

#[test]
fn connect_with_baud_fallback_skips_retries_on_fatal_transport_kind_aud04() {
    struct FatalConnectTransport {
        kind: TransportErrorKind,
        attempts: u8,
    }
    impl FlashTransport for FatalConnectTransport {
        fn connect(&mut self, _: &str, _: BaudRate, _: Duration) -> Result<(), EspError> {
            self.attempts += 1;
            Err(EspError::TransportKind {
                kind: self.kind,
                message: "fatal".into(),
            })
        }
        fn probe(&mut self) -> Result<ProbeInfo, EspError> {
            unreachable!()
        }
        fn erase_full(&mut self) -> Result<(), EspError> {
            Ok(())
        }
        fn repair_partitions(&mut self) -> Result<(), EspError> {
            Ok(())
        }
        fn write_segment(&mut self, _: &FlashSegment, _: &[u8]) -> Result<(), EspError> {
            Ok(())
        }
        fn read_region(&mut self, _: u32, _: u32) -> Result<Vec<u8>, EspError> {
            Ok(Vec::new())
        }
        fn hard_reset(&mut self) -> Result<(), EspError> {
            Ok(())
        }
    }

    let cancel = AtomicBool::new(false);
    for fatal in [
        TransportErrorKind::PermissionDenied,
        TransportErrorKind::Disconnected,
        TransportErrorKind::ChipMismatch,
        TransportErrorKind::SecureDownload,
    ] {
        let mut t = FatalConnectTransport {
            kind: fatal,
            attempts: 0,
        };
        let err = connect_with_baud_fallback(&mut t, "/dev/ttyACM0", BaudRate::B921600, &cancel);
        assert!(err.is_err());
        assert_eq!(
            t.attempts, 1,
            "fatal kind {fatal:?} must not retry lower baud"
        );
    }
}

#[test]
fn read_region_chunked_checks_cancel_before_reconnect_aud07() {
    struct CancelOnReadTransport {
        cancel: Arc<AtomicBool>,
        reconnects: u8,
    }
    impl FlashTransport for CancelOnReadTransport {
        fn connect(&mut self, _: &str, _: BaudRate, _: Duration) -> Result<(), EspError> {
            Ok(())
        }
        fn reconnect(&mut self) -> Result<(), EspError> {
            self.reconnects += 1;
            Ok(())
        }
        fn probe(&mut self) -> Result<ProbeInfo, EspError> {
            Ok(ProbeInfo {
                chip: ChipFamily::Esp32C3,
                flash_size_bytes: 4096,
                jedec_id: 0,
                mac_address: None,
                chip_revision: None,
                security: Some(SecurityState::default()),
            })
        }
        fn erase_full(&mut self) -> Result<(), EspError> {
            Ok(())
        }
        fn repair_partitions(&mut self) -> Result<(), EspError> {
            Ok(())
        }
        fn write_segment(&mut self, _: &FlashSegment, _: &[u8]) -> Result<(), EspError> {
            Ok(())
        }
        fn read_region(&mut self, _: u32, _: u32) -> Result<Vec<u8>, EspError> {
            self.cancel.store(true, Ordering::Release);
            Err(EspError::TransportKind {
                kind: TransportErrorKind::Timeout,
                message: "timeout".into(),
            })
        }
        fn hard_reset(&mut self) -> Result<(), EspError> {
            Ok(())
        }
    }

    let cancel = Arc::new(AtomicBool::new(false));
    let mut t = CancelOnReadTransport {
        cancel: Arc::clone(&cancel),
        reconnects: 0,
    };
    let res = read_region_chunked_inner(
        &mut t,
        0,
        4096,
        4096,
        Some(&cancel),
        FlashStage::Reading,
        &mut |_| Ok(()),
    );
    assert!(matches!(
        res,
        Err(EspError::Cancelled {
            stage: FlashStage::Reading
        })
    ));
    assert_eq!(t.reconnects, 0);
}

#[test]
fn backup_proof_allows_zero_jedec_wildcard_and_uart_truncates_utf8_aud18() {
    let dir_guard = TempDirGuard::new("nuflash-jedec-zero");
    let path = dir_guard.path.join("full.bin");
    let data = vec![0x5Au8; 4096];
    fs::write(&path, &data).unwrap();
    let proof = BackupProof {
        manifest: BackupManifest {
            device_id: "test-reader".into(),
            chip: ChipFamily::Esp32C3,
            start_offset: 0,
            length_bytes: 4096,
            sha256: sha256_hex(&data),
            created_at_utc: nuflash_core::CreatedAtUtc::now(),
            nuflash_version: APP_VERSION.into(),
            flash_size_bytes: Some(4096),
            jedec_id: Some(0xEF4018),
            mac_address: Some("02:00:00:00:00:01".into()),
            generation: None,
        },
        path,
    };
    // Probe reporting jedec_id = 0 (like EspflashTransport) is treated as wildcard.
    let zero_jedec_probe = ProbeInfo {
        chip: ChipFamily::Esp32C3,
        flash_size_bytes: 4096,
        jedec_id: 0,
        mac_address: Some("02:00:00:00:00:01".into()),
        chip_revision: None,
        security: Some(SecurityState::default()),
    };
    assert!(proof
        .validate_metadata_for_device(&zero_jedec_probe, Some("test-reader"))
        .is_ok());

    // UartRingBuffer truncates multibyte UTF-8 strictly on a char boundary.
    let mut ring = UartRingBuffer::new(2);
    let prefix = "é"; // 2 bytes each
    let long_utf8 = prefix.repeat(MAX_UART_LINE_BYTES);
    ring.push_line(long_utf8);
    let stored = &ring.lines()[0];
    assert!(stored.ends_with("...[truncated]"));
    let body = stored.strip_suffix("...[truncated]").unwrap();
    assert!(body.len() <= MAX_UART_LINE_BYTES);
    assert!(body.chars().all(|c| c == 'é'));
}
