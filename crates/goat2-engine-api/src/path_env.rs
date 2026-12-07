//! PATH split the way Windows starts programs.
//!
//! `std::env::split_paths` on Windows reads `"` as opening a quoted span and keeps it open to the
//! end: one hand-edited entry with an unmatched quote (`"C:\Tools;C:\node`) turns every later entry
//! into part of one bogus folder, so tools installed after it read as not installed. Windows' own
//! process search does not read quotes at all (fuck-powershell path-unmatched-quote-swallows,
//! docs/design/windows-landmine-audit.md WA-7). [split_paths] keeps a quoted entry whole
//! (`"C:\a;b"` is one folder) and drops a quote that never closes instead of letting it swallow the
//! rest. On Windows it also keeps only absolute folders (a drive root or a UNC share): a `.` or
//! relative entry would let the host's working folder, a cloned checkout, supply `node.exe` or
//! `git.exe` (the rule of the device and Codex lookups). Elsewhere it is std's split.

use std::ffi::OsStr;
use std::path::PathBuf;

/// The folders of a PATH-style value: on Windows the absolute entries of [split_windows] (std's
/// split, absolute entries only, for a value that is not Unicode), elsewhere std's split.
pub fn split_paths<T: AsRef<OsStr> + ?Sized>(path: &T) -> std::vec::IntoIter<PathBuf> {
    let path = path.as_ref();
    #[cfg(windows)]
    {
        let folders: Vec<PathBuf> = match path.to_str() {
            Some(text) => split_windows(text)
                .into_iter()
                .filter(|entry| windows_absolute(entry))
                .map(PathBuf::from)
                .collect(),
            None => std::env::split_paths(path)
                .filter(|dir| dir.is_absolute())
                .collect(),
        };
        return folders.into_iter();
    }
    #[cfg(not(windows))]
    std::env::split_paths(path).collect::<Vec<_>>().into_iter()
}

/// A Windows PATH value split on `;`. An entry that opens a quote runs to the next entry that closes
/// one (so `"C:\a;b"` stays one folder), stopping where another quoted entry starts; a quote that
/// never closes is dropped, and the quotes themselves are removed. Pure string logic, so it is
/// tested on every OS.
pub fn split_windows(raw: &str) -> Vec<String> {
    let parts: Vec<&str> = raw.split(';').collect();
    let mut entries = Vec::new();
    let mut at = 0;
    while at < parts.len() {
        let part = parts[at];
        let opens = part.starts_with('"') && !(part.len() > 1 && part.ends_with('"'));
        // The partner quote: a later part that ends with one, before any part that opens its own.
        let closes = opens
            .then(|| {
                parts[at + 1..]
                    .iter()
                    .take_while(|next| !next.starts_with('"'))
                    .position(|next| next.ends_with('"'))
                    .map(|offset| at + 1 + offset)
            })
            .flatten();
        let end = closes.unwrap_or(at);
        entries.push(parts[at..=end].join(";").replace('"', ""));
        at = end + 1;
    }
    entries
}

/// Whether a Windows PATH entry names an absolute folder: a drive root (`C:\`, `C:/`) or a UNC
/// share (`\\server\share`). Pure, so it is tested on every OS.
pub fn windows_absolute(entry: &str) -> bool {
    let bytes = entry.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    drive || entry.starts_with("\\\\")
}

#[cfg(test)]
mod tests {
    use super::{split_windows, windows_absolute};

    #[test]
    fn quoted_entries_hold_semicolons_and_lose_their_quotes() {
        assert_eq!(
            split_windows(r#"C:\x;"C:\a;b";C:\y"#),
            [r"C:\x", r"C:\a;b", r"C:\y"]
        );
        assert_eq!(
            split_windows(r#""C:\Program Files\tool";C:\y"#),
            [r"C:\Program Files\tool", r"C:\y"]
        );
        assert_eq!(split_windows(r"C:\x;;C:\y"), [r"C:\x", "", r"C:\y"]);
    }

    #[test]
    fn an_unmatched_quote_swallows_nothing() {
        assert_eq!(
            split_windows(r#"C:\x;"C:\broken;C:\nodejs"#),
            [r"C:\x", r"C:\broken", r"C:\nodejs"]
        );
        // A stray quote before a valid quoted entry (review r1 of WA-7).
        assert_eq!(
            split_windows(r#""C:\broken;C:\node;"C:\Program Files\tool""#),
            [r"C:\broken", r"C:\node", r"C:\Program Files\tool"]
        );
        assert_eq!(
            split_windows(r#"C:\a;C:\b";C:\c"#),
            [r"C:\a", r"C:\b", r"C:\c"]
        );
    }

    #[test]
    fn only_drive_and_unc_folders_are_absolute() {
        for entry in [r"C:\x", "C:/x", r"\\server\share\x"] {
            assert!(windows_absolute(entry), "{entry}");
        }
        for entry in [".", "", r"tools\bin", r"C:x", r"\x"] {
            assert!(!windows_absolute(entry), "{entry}");
        }
    }

    /// A malformed PATH recovered on Windows gives no relative folder back: `.` stays out, so a
    /// checkout in the host's working folder cannot supply a program (review r1 of WA-7).
    #[cfg(windows)]
    #[test]
    fn windows_split_paths_returns_absolute_folders_only() {
        let folders: Vec<std::path::PathBuf> =
            super::split_paths(std::ffi::OsStr::new(r#""C:\broken;.;tools;C:\trusted"#)).collect();
        assert_eq!(
            folders,
            [
                std::path::PathBuf::from(r"C:\broken"),
                std::path::PathBuf::from(r"C:\trusted")
            ]
        );
    }
}
