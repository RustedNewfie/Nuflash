//! Append-only flash/restore/backup journal (NL2-10).
//!
//! One escaped line per event: `timestamp|event|detail`. The journal
//! is local-only and may contain file paths, hashes and MAC
//! addresses — diagnostics copied from it should be reviewed before
//! sharing. A mutating session (`flash-start`/`restore-start`)
//! without a matching terminal event means the previous run was
//! interrupted (crash, force-kill, power loss).

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

pub fn journal_path_next_to(prefs: &Path) -> PathBuf {
    prefs.with_file_name("journal.log")
}

fn escape(field: &str) -> String {
    field
        .replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn unescape(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    let mut chars = field.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn append(path: &Path, event: &str, detail: &str) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let line = format!(
        "{}|{}|{}\n",
        nuflash_core::CreatedAtUtc::now(),
        escape(event),
        escape(detail)
    );
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
        let _ = file.sync_data();
    }
}

pub fn read_events(path: &Path) -> Vec<(String, String, String)> {
    let Ok(content) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    content
        .lines()
        .filter_map(|line| {
            // Split on unescaped '|': fields escape '|' as '\|', so a
            // naive split is safe only after masking; do a manual scan.
            let mut fields = Vec::new();
            let mut current = String::new();
            let mut chars = line.chars().peekable();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => {
                        current.push(c);
                        if let Some(next) = chars.next() {
                            current.push(next);
                        }
                    }
                    '|' => {
                        fields.push(std::mem::take(&mut current));
                    }
                    _ => current.push(c),
                }
            }
            fields.push(current);
            if fields.len() == 3 {
                Some((
                    unescape(&fields[0]),
                    unescape(&fields[1]),
                    unescape(&fields[2]),
                ))
            } else {
                None
            }
        })
        .collect()
}

/// True when the last mutating session has no terminal event.
pub fn interrupted_session(path: &Path) -> bool {
    let mut open = false;
    for (_, event, _) in read_events(path) {
        match event.as_str() {
            "flash-start" | "restore-start" => open = true,
            "flash-done" | "flash-failed" | "restore-done" | "restore-failed" => open = false,
            _ => {}
        }
    }
    open
}

/// Recent journal lines for the Copy diagnostics button. Callers
/// must warn that paths/hashes/MAC may be included.
pub fn diagnostics(path: &Path, max_lines: usize) -> String {
    let events = read_events(path);
    let start = events.len().saturating_sub(max_lines);
    let mut out = format!(
        "Nuflash {} diagnostics (review before sharing: may contain paths, hashes, MAC)\n",
        nuflash_core::APP_VERSION
    );
    for (ts, event, detail) in &events[start..] {
        out.push_str(&format!("{ts} {event} {detail}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_journal(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nuflash-journal-{name}-{}", std::process::id()));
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
}
