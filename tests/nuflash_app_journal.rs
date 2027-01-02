use super::*;

fn temp_journal(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("nuflash-journal-{name}-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    dir.join("journal.log")
}

#[test]
fn journal_roundtrip_escaping_and_interrupted_detection() {
    let path = temp_journal("roundtrip");
    let _ = std::fs::remove_file(&path);
    append(&path, "flash-start", "image=/tmp/a|b\\c.bin sha=abc\nline2");
    assert!(interrupted_session(&path));
    let events = read_events(&path);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].1, "flash-start");
    assert_eq!(events[0].2, "image=/tmp/a|b\\c.bin sha=abc\nline2");
    append(&path, "flash-done", "ok");
    assert!(!interrupted_session(&path));
    let diag = diagnostics(&path, 10);
    assert!(diag.contains("flash-start"));
    assert!(diag.contains("review before sharing"));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn missing_journal_is_not_interrupted() {
    let path = temp_journal("missing");
    let _ = std::fs::remove_file(&path);
    assert!(!interrupted_session(&path));
    assert!(read_events(&path).is_empty());
}

#[test]
fn journal_handles_malformed_lines_restore_states_and_diagnostics_cap() {
    assert_eq!(
        journal_path_next_to(Path::new("/tmp/nuflash/prefs.cfg")),
        PathBuf::from("/tmp/nuflash/journal.log")
    );

    let path = temp_journal("edges");
    let _ = std::fs::remove_file(&path);

    // Malformed lines (too few / too many unescaped fields) are skipped cleanly.
    std::fs::write(
        &path,
        "only-one-field\ntwo|fields\na|b|c|d\n2026-12-29T00:00:00Z|restore-start|cr=\\r|bad\n",
    )
    .unwrap();
    assert!(read_events(&path).is_empty());
    assert!(!interrupted_session(&path));

    // Trailing lone backslash in unescape preserves literal backslash.
    assert_eq!(unescape("abc\\"), "abc\\");

    // Restore start/done/failed and flash-failed transitions + CR roundtrip.
    append(&path, "restore-start", "line1\r\nline2");
    assert!(interrupted_session(&path));
    append(&path, "restore-failed", "usb unplugged");
    assert!(!interrupted_session(&path));
    append(&path, "flash-start", "attempt 2");
    assert!(interrupted_session(&path));
    append(&path, "flash-failed", "verify mismatch");
    assert!(!interrupted_session(&path));

    let events = read_events(&path);
    assert_eq!(events.len(), 4);
    assert_eq!(events[0].2, "line1\r\nline2");

    // diagnostics honors max_lines cap (0, 1, and > len).
    let diag0 = diagnostics(&path, 0);
    assert!(diag0.contains("diagnostics"));
    assert!(!diag0.contains("restore-start"));

    let diag1 = diagnostics(&path, 1);
    assert!(diag1.contains("flash-failed"));
    assert!(!diag1.contains("restore-start"));

    let diag_all = diagnostics(&path, 100);
    assert!(diag_all.contains("restore-start"));
    assert!(diag_all.contains("flash-failed"));

    let _ = std::fs::remove_file(&path);
}

#[test]
fn journal_enforces_private_mode_and_rotates_when_oversized() {
    let dir = std::env::temp_dir().join(format!("nuflash-journal-rotate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("journal.log");
    let rotated = dir.join("journal.log.1");

    append(&path, "flash-start", "mode check");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Seed journal.log past MAX_JOURNAL_BYTES and verify next append rotates it to journal.log.1.
    let oversized = vec![b'x'; MAX_JOURNAL_BYTES as usize + 64];
    std::fs::write(&path, &oversized).unwrap();
    append(&path, "flash-done", "after rotate");

    assert!(rotated.exists());
    assert_eq!(
        std::fs::metadata(&rotated).unwrap().len(),
        oversized.len() as u64
    );
    let events = read_events(&path);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].1, "flash-done");
    assert_eq!(events[0].2, "after rotate");

    let _ = std::fs::remove_dir_all(&dir);
}
