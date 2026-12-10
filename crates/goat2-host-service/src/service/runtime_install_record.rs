//! Record and parse the host runtime locations.

use super::*;

/// What the serving host knows about finding runtimes: its login-shell PATH and the absolute
/// binaries its provider probes resolved, by runtime.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeLocations {
    pub login_path: String,
    pub binaries: Vec<(String, String)>,
}

fn plain_field(value: &str) -> bool {
    !value.is_empty() && !value.chars().any(char::is_control)
}

/// An absolute path as a record keeps it: POSIX, or Windows (a Windows host records its
/// provider binaries as `C:\...`).
#[must_use]
pub fn is_absolute_record_path(value: &str) -> bool {
    value.starts_with('/') || super::super::runtime_install_windows::is_windows_absolute(value)
}

/// The record's text; refuses a value a line format cannot hold.
pub fn render_record(record: &RuntimeLocations) -> Result<String, String> {
    if !plain_field(&record.login_path) {
        return Err("login PATH is empty or has control characters".into());
    }
    let mut out = format!("{RECORD_HEADER}\nPATH\t{}\n", record.login_path);
    for (runtime, path) in &record.binaries {
        if program_of(runtime).is_none() || !plain_field(path) || !is_absolute_record_path(path) {
            continue;
        }
        out.push_str(&format!("BIN\t{runtime}\t{path}\n"));
    }
    Ok(out)
}

/// Reads [render_record]'s text (lines a probe echoes back with a `REC\t` prefix are accepted too).
#[must_use]
pub fn parse_record(text: &str) -> Option<RuntimeLocations> {
    let mut record = RuntimeLocations::default();
    for line in text.lines() {
        let line = line.strip_prefix("REC\t").unwrap_or(line);
        let mut fields = line.split('\t');
        match (fields.next(), fields.next(), fields.next()) {
            (Some("PATH"), Some(path), None) if plain_field(path) => {
                record.login_path = path.to_owned();
            }
            (Some("BIN"), Some(runtime), Some(path))
                if program_of(runtime).is_some()
                    && plain_field(path)
                    && is_absolute_record_path(path) =>
            {
                record.binaries.push((runtime.to_owned(), path.to_owned()));
            }
            _ => {}
        }
    }
    (!record.login_path.is_empty()).then_some(record)
}

/// Writes the record into `data_dir` (0600, replaced atomically) when its content changed.
pub fn write_record(data_dir: &Path, record: &RuntimeLocations) -> std::io::Result<()> {
    let text = render_record(record).map_err(std::io::Error::other)?;
    let path = data_dir.join(RECORD_FILE);
    if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let tmp = data_dir.join(format!(".{RECORD_FILE}.{}.{nanos}.tmp", std::process::id()));
    {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        // O_CREAT|O_EXCL: never an existing file, never through a symlink; the mode applies.
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
    }
    // A reader holding the record without delete sharing (a scanner, an indexer, a backup tool)
    // makes Windows refuse the rename for a moment; the lock is waited out, and a rename that still
    // fails takes its temporary along (docs/design/windows-landmine-audit.md
    // atomic-rename-loses-to-scanner).
    crate::lock_retry::retry_io(|| std::fs::rename(&tmp, &path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}
