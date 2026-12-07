//! PATH split the way Windows starts programs.
//!
//! `std::env::split_paths` on Windows reads `"` as opening a quoted span and keeps it open to the
//! end: one hand-edited entry with an unmatched quote (`"C:\Tools;C:\node`) turns every later entry
//! into part of one bogus folder, so tools installed after it read as not installed. Windows' own
//! process search does not read quotes at all (fuck-powershell path-unmatched-quote-swallows,
//! docs/design/windows-landmine-audit.md WA-7). [split_paths] keeps a quoted entry whole
//! (`"C:\a;b"` is one folder) and drops a quote that never closes instead of letting it swallow the
//! rest; it lists every entry, as what Windows itself would search (the Node inspector guard and a
//! child's rebuilt PATH need them all). [executable_folders] is for GOAT's own choice of a program to
//! run: on Windows it keeps only absolute folders (a drive root or a UNC share), so a `.` or relative
//! entry cannot let the host's working folder, a cloned checkout, supply `node.exe` or `git.exe`
//! (the rule of the device and Codex lookups). Elsewhere both are std's split.

use std::ffi::OsStr;
use std::path::PathBuf;

/// Every folder of a PATH-style value: on Windows through [split_windows] (std's split for a value
/// that is not Unicode), elsewhere std's split.
pub fn split_paths<T: AsRef<OsStr> + ?Sized>(path: &T) -> std::vec::IntoIter<PathBuf> {
    let path = path.as_ref();
    #[cfg(windows)]
    if let Some(text) = path.to_str() {
        return split_windows(text)
            .into_iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>()
            .into_iter();
    }
    std::env::split_paths(path).collect::<Vec<_>>().into_iter()
}

/// The folders GOAT may take a program from: [split_paths], on Windows only the absolute ones (a
/// drive root or a UNC share; see [windows_absolute]); elsewhere every folder, as before.
#[cfg(windows)]
pub fn executable_folders<T: AsRef<OsStr> + ?Sized>(path: &T) -> std::vec::IntoIter<PathBuf> {
    split_paths(path)
        .filter(|dir| dir.to_str().map_or(dir.is_absolute(), windows_absolute))
        .collect::<Vec<_>>()
        .into_iter()
}

/// The folders GOAT may take a program from: every folder of [split_paths] off Windows.
#[cfg(not(windows))]
pub fn executable_folders<T: AsRef<OsStr> + ?Sized>(path: &T) -> std::vec::IntoIter<PathBuf> {
    split_paths(path)
}

/// A Windows PATH value split on `;`. A piece with an odd number of quotes opens a span that runs to
/// the next piece with an odd number (so `"C:\a;b"` and `C:\tools"semi;colon"` stay one folder),
/// stopping where a piece starts a quoted entry of its own; a span that never closes keeps its
/// pieces apart (the stray quote is dropped), and quotes are removed. Pure string logic, so it is
/// tested on every OS.
pub fn split_windows(raw: &str) -> Vec<String> {
    let parts: Vec<&str> = raw.split(';').collect();
    let mut entries = Vec::new();
    let mut at = 0;
    while at < parts.len() {
        let part = parts[at];
        let odd = |piece: &str| piece.matches('"').count() % 2 == 1;
        let opens = odd(part);
        // The partner: a later piece with an odd quote count, before any piece that starts its own.
        let closes = opens
            .then(|| {
                parts[at + 1..]
                    .iter()
                    .take_while(|next| !next.starts_with('"'))
                    .position(|next| odd(next))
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
        // A quoted span inside an entry, as std reads it (review r2 of WA-7).
        assert_eq!(
            split_windows(r#"C:\tools"semi;colon";C:\y"#),
            [r"C:\toolssemi;colon", r"C:\y"]
        );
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

    /// On Windows every entry is listed (what Windows itself searches), while only absolute folders
    /// may supply a program GOAT runs: a malformed PATH recovered there cannot hand out `.` (reviews
    /// r1 and r2 of WA-7).
    #[cfg(windows)]
    #[test]
    fn windows_lists_every_folder_but_runs_programs_from_absolute_ones() {
        use std::path::PathBuf;
        let path = std::ffi::OsStr::new(r#""C:\broken;.;tools;C:\trusted"#);
        let all: Vec<PathBuf> = super::split_paths(path).collect();
        assert_eq!(
            all,
            [r"C:\broken", ".", "tools", r"C:\trusted"].map(PathBuf::from)
        );
        let runnable: Vec<PathBuf> = super::executable_folders(path).collect();
        assert_eq!(runnable, [r"C:\broken", r"C:\trusted"].map(PathBuf::from));
    }
}
