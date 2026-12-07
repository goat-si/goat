//! PATH split the way Windows starts programs.
//!
//! `std::env::split_paths` on Windows reads `"` as opening a quoted span and keeps it open to the
//! end: one hand-edited entry with an unmatched quote (`"C:\Tools;C:\node`) turns every later entry
//! into part of one bogus folder, so tools installed after it read as not installed. Windows' own
//! process search does not read quotes at all (fuck-powershell path-unmatched-quote-swallows,
//! docs/design/windows-landmine-audit.md WA-7). [split_paths] keeps quoted spans (`"C:\a;b"` is one
//! folder) and drops a quote that never closes instead of letting it swallow the rest. Elsewhere it
//! is std's split.

use std::ffi::OsStr;
use std::path::PathBuf;

/// The folders of a PATH-style value; on Windows through [split_windows], elsewhere std's split.
pub fn split_paths<T: AsRef<OsStr> + ?Sized>(path: &T) -> std::vec::IntoIter<PathBuf> {
    let path = path.as_ref();
    #[cfg(windows)]
    {
        if let Some(text) = path.to_str() {
            return split_windows(text)
                .into_iter()
                .map(PathBuf::from)
                .collect::<Vec<_>>()
                .into_iter();
        }
    }
    std::env::split_paths(path).collect::<Vec<_>>().into_iter()
}

/// A Windows PATH value split on `;`: a double-quoted span may hold `;` and loses its quotes; a
/// quote that never closes is dropped. Pure string logic, so it is tested on every OS.
pub fn split_windows(raw: &str) -> Vec<String> {
    // The last quote, when the count is odd, has no partner: it is dropped (Windows ignores it).
    let unmatched = (raw.matches('"').count() % 2 == 1)
        .then(|| raw.rfind('"'))
        .flatten();
    let mut entries = vec![String::new()];
    let mut quoted = false;
    for (at, c) in raw.char_indices() {
        match c {
            '"' if Some(at) == unmatched => {}
            '"' => quoted = !quoted,
            ';' if !quoted => entries.push(String::new()),
            _ => entries.last_mut().expect("never empty").push(c),
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::split_windows;

    #[test]
    fn quoted_spans_hold_semicolons_and_lose_their_quotes() {
        assert_eq!(
            split_windows(r#"C:\x;"C:\a;b";C:\y"#),
            [r"C:\x", r"C:\a;b", r"C:\y"]
        );
        assert_eq!(split_windows(r"C:\x;;C:\y"), [r"C:\x", "", r"C:\y"]);
    }

    #[test]
    fn an_unmatched_quote_swallows_nothing() {
        assert_eq!(
            split_windows(r#"C:\x;"C:\broken;C:\nodejs"#),
            [r"C:\x", r"C:\broken", r"C:\nodejs"]
        );
        assert_eq!(
            split_windows(r#""C:\a;b";C:\c";C:\d"#),
            [r"C:\a;b", r"C:\c", r"C:\d"]
        );
    }
}
