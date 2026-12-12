use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use crate::error::{Result, StoreError};

/// Current UTC time as RFC 3339.
pub fn now_rfc3339() -> Result<String> {
    format_rfc3339(time::OffsetDateTime::now_utc())
}

/// A caller's line time as the store writes line times (RFC 3339 in UTC), with its instant for
/// comparisons. Anything that is not RFC 3339 is refused.
pub fn line_time(at: &str) -> Result<(String, time::OffsetDateTime)> {
    use time::format_description::well_known::Rfc3339;
    let parsed = time::OffsetDateTime::parse(at, &Rfc3339)
        .map_err(|e| StoreError::InvalidEvent(format!("line time {at:?} is not RFC 3339: {e}")))?
        .to_offset(time::UtcOffset::UTC);
    Ok((format_rfc3339(parsed)?, parsed))
}

fn format_rfc3339(at: time::OffsetDateTime) -> Result<String> {
    use time::format_description::well_known::Rfc3339;
    at.format(&Rfc3339)
        .map_err(|error| std::io::Error::other(error).into())
}

pub fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn random_hex(n: usize) -> String {
    let s = uuid::Uuid::new_v4().simple().to_string();
    s[..n.min(s.len())].to_owned()
}

/// Thread ids are folder names: 1-128 of `A-Z a-z 0-9 . _ -`, not starting with a dot (dot names are
/// reserved for the store's own entries such as `.trash-*`).
pub fn validate_thread_id(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(StoreError::InvalidThreadId(id.to_owned()))
    }
}

/// [validate_thread_id] for an id about to name a NEW thread folder: also refuses a Windows
/// device name on every platform, since thread folders move between hosts. Startup keeps using
/// [validate_thread_id], so a folder already named that way on Linux or macOS still loads.
pub fn validate_new_thread_id(id: &str) -> Result<()> {
    validate_thread_id(id)?;
    if is_windows_reserved_device_name(id) {
        return Err(StoreError::InvalidThreadId(id.to_owned()));
    }
    Ok(())
}

/// True when Windows opens `name` (one path segment) as an MS-DOS device instead of a file:
/// CON, PRN, AUX, NUL, COM1-COM9, LPT1-LPT9 with the superscript digits (COM\u{b9}, \u{b2},
/// \u{b3}), CONIN$ and CONOUT$, in any case, with or without an extension (`NUL.txt` and
/// `nul.tar.gz` are NUL), after Win32 drops trailing dots and spaces and the spaces before an
/// extension or a colon (`CON .txt`, `PRN:`). Win32 does this in every folder, so a write
/// "succeeds" into the device and creates nothing (fuck-powershell case reserved-dos-device-names).
/// Near names are ordinary: COM0, COM10, CON1, console.txt.
pub fn is_windows_reserved_device_name(name: &str) -> bool {
    let whole = name.trim_end_matches(['.', ' ']);
    let stem = whole[..whole.find(['.', ':']).unwrap_or(whole.len())].trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    match upper.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        _ => upper
            .strip_prefix("COM")
            .or_else(|| upper.strip_prefix("LPT"))
            .is_some_and(|n| {
                matches!(
                    n,
                    "1" | "2"
                        | "3"
                        | "4"
                        | "5"
                        | "6"
                        | "7"
                        | "8"
                        | "9"
                        | "\u{b9}"
                        | "\u{b2}"
                        | "\u{b3}"
                )
            }),
    }
}

/// A file-name-safe version of `s` (at most 64 characters, never empty, never starting with a dot).
pub fn sanitize_name(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if out.is_empty() {
        out.push('x');
    }
    out
}

/// fsync a directory so a create/rename inside it is durable. No-op where directories cannot be
/// opened for sync.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        fs::File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// Write `bytes` to `path` through a unique temp file in the same directory, then rename it over
/// `path`. With `fsync` the temp file is synced before the rename and the directory after it.
pub fn atomic_write(path: &Path, bytes: &[u8], fsync: bool) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("path without a parent directory"))?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::other("path without a UTF-8 file name"))?;
    let tmp = dir.join(format!(
        ".{name}.tmp-{}-{}",
        std::process::id(),
        random_hex(8)
    ));
    let result = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(bytes)?;
        if fsync {
            file.sync_all()?;
        }
        drop(file);
        fs::rename(&tmp, path)?;
        if fsync {
            sync_dir(dir)?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::is_windows_reserved_device_name as reserved;

    #[test]
    fn dos_device_names_match_the_documented_set() {
        for name in [
            "CON",
            "con",
            "Prn",
            "AUX",
            "nul",
            "COM1",
            "com9",
            "LPT1",
            "lpt9",
            "CONIN$",
            "conout$",
            "NUL.txt",
            "nul.tar.gz",
            "CON.",
            "nul. . ",
            "AUX ",
            "CON .txt",
            "PRN:",
            "COM1:x",
            "com\u{b9}",
            "COM\u{b2}.log",
            "lpt\u{b3}",
        ] {
            assert!(reserved(name), "{name}");
        }
        for name in [
            "",
            ".",
            "..",
            "COM0",
            "COM10",
            "LPT0",
            "CON1",
            "console.txt",
            "nullable",
            "AUXX",
            " CON",
            "xNUL",
            "COM",
            "LPT",
            "COM\u{b4}",
            "COM\u{b9}\u{b9}",
            "nul-abcd1234.txt",
        ] {
            assert!(!reserved(name), "{name}");
        }
    }
}

#[cfg(test)]
mod timestamp_tests {
    #[test]
    fn unrepresentable_rfc3339_year_returns_error() {
        let date = time::Date::from_calendar_date(-1, time::Month::January, 1).unwrap();
        assert!(super::format_rfc3339(date.midnight().assume_utc()).is_err());
    }
}
