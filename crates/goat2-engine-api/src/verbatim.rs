//! The plain form of a canonical path for external programs, including Git and terminal shells.
//!
//! On Windows `std::fs::canonicalize` returns verbatim paths (`\\?\C:\Users\me\repo`,
//! `\\?\UNC\server\share\repo`). git for Windows cannot open one given as an argument: `git clone
//! --bare \\?\C:\...\seed \\?\C:\...\sample.git` fails with "could not open '...sample.git/HEAD' for
//! writing" (goat-si/goat Actions run 47471360984, windows-latest). As a working directory it is
//! fine: the host starts git inside canonical folders and the same clone test passes there (run
//! 47472462463). GOAT 1 never produced them (Node's `path.resolve` is lexical, v1
//! `SourceControlRepositoryService.ts:257`). The host's background upstream fetch got a canonical
//! git dir and failed `git --git-dir \\?\C:\...\.git count-objects` with "not a git repository"
//! (run 47519485741), so it, and a test that canonicalizes a temp dir (macOS `/var` ->
//! `/private/var`) and then passes paths under it to git, uses [`plain_path`]: like the
//! `dunce` crate it drops the prefix only when the plain form names the same file (a drive or UNC
//! root, at most 258 UTF-16 units (MAX_PATH - 2), no component Win32 would rewrite: `.`/`..`, a
//! trailing dot or space, a reserved device name such as `NUL` or `COM1`, a character Win32
//! forbids). Anything else (`\\?\Volume{...}`, long paths) stays verbatim.
//!
//! On every other OS the path is returned unchanged: there `\\?\C:\x` is an ordinary relative name.

use std::borrow::Cow;
use std::path::Path;

/// Longest plain path kept: SetCurrentDirectory takes at most MAX_PATH - 2 characters.
const MAX_PLAIN_UTF16: usize = 258;

/// The form of `path` to give an external program on this OS: on Windows a verbatim path is
/// simplified when the plain form names the same file, otherwise (and on every other OS) unchanged.
pub fn plain_path(path: &Path) -> Cow<'_, Path> {
    #[cfg(windows)]
    {
        if let Some(plain) = path.to_str().and_then(simplify_verbatim) {
            return Cow::Owned(std::path::PathBuf::from(plain));
        }
    }
    Cow::Borrowed(path)
}

/// The plain Win32 form of a verbatim path string (`\\?\C:\a` -> `C:\a`, `\\?\UNC\srv\share\a` ->
/// `\\srv\share\a`), or `None` when `raw` is not verbatim or its plain form would name a
/// different file. Pure string logic, so it is tested on every OS.
pub fn simplify_verbatim(raw: &str) -> Option<String> {
    let rest = raw.strip_prefix(r"\\?\")?;
    let (plain_root, tail) = if let Some(unc) = rest.strip_prefix(r"UNC\") {
        let mut parts = unc.splitn(3, '\\');
        let server = parts.next().filter(|s| valid_component(s))?;
        let share = parts.next().filter(|s| valid_component(s))?;
        (format!(r"\\{server}\{share}"), parts.next().unwrap_or(""))
    } else {
        let bytes = rest.as_bytes();
        if bytes.len() < 3
            || !bytes[0].is_ascii_alphabetic()
            || bytes[1] != b':'
            || bytes[2] != b'\\'
        {
            return None;
        }
        (rest[..2].to_owned(), &rest[3..])
    };
    if !tail.is_empty() && !tail.split('\\').all(valid_component) {
        return None;
    }
    let plain = format!(r"{plain_root}\{tail}");
    (plain.encode_utf16().count() <= MAX_PLAIN_UTF16).then_some(plain)
}

/// A component Win32 leaves untouched when the path is not verbatim.
fn valid_component(part: &str) -> bool {
    if part.is_empty() || part == "." || part == ".." || part.ends_with(['.', ' ']) {
        return false;
    }
    if part
        .chars()
        .any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '|' | '?' | '*'))
    {
        return false;
    }
    !is_reserved_device_name(part)
}

/// `CON`, `PRN`, `AUX`, `NUL`, `COM0-9`, `LPT0-9` (and the superscript-digit forms), `CONIN$` and
/// `CONOUT$`, with any extension, trailing spaces, or NTFS `:stream` suffix, in any case.
pub fn is_reserved_device_name(part: &str) -> bool {
    let base = part.split(':').next().unwrap_or(part);
    let stem = base.split('.').next().unwrap_or(base).trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let mut chars = upper.chars();
    let prefix: String = chars.by_ref().take(3).collect();
    let digit: Vec<char> = chars.collect();
    (prefix == "COM" || prefix == "LPT")
        && digit.len() == 1
        && (digit[0].is_ascii_digit() || matches!(digit[0], '¹' | '²' | '³'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simplifies_drive_and_unc_verbatim_paths() {
        assert_eq!(
            simplify_verbatim(r"\\?\C:\Users\me\repo").as_deref(),
            Some(r"C:\Users\me\repo")
        );
        assert_eq!(simplify_verbatim(r"\\?\d:\").as_deref(), Some(r"d:\"));
        assert_eq!(
            simplify_verbatim(r"\\?\UNC\server\share\dir\repo.git").as_deref(),
            Some(r"\\server\share\dir\repo.git")
        );
        assert_eq!(
            simplify_verbatim(r"\\?\UNC\server\share").as_deref(),
            Some(r"\\server\share\")
        );
    }

    #[test]
    fn keeps_paths_whose_plain_form_names_another_file() {
        for raw in [
            r"C:\already\plain",
            r"\\server\share\plain",
            r"\\?\Volume{0b1c2d3e-0000-0000-0000-100000000000}\dir",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1\dir",
            r"\\?\C:",
            r"\\?\C:relative",
            r"\\?\1:\digit-drive",
            r"\\?\UNC\server",
            r"\\?\UNC\\share\dir",
            r"\\?\C:\dir\..\escape",
            r"\\?\C:\dir\.\here",
            r"\\?\C:\dir\\double",
            r"\\?\C:\trailing-dot.\x",
            r"\\?\C:\trailing-space \x",
            r"\\?\C:\dir\NUL",
            r"\\?\C:\dir\nul.txt",
            r"\\?\C:\dir\com1",
            r"\\?\C:\dir\LPT9.log",
            r"\\?\C:\dir\COM¹",
            r"\\?\C:\dir\CONOUT$",
            r"\\?\C:\dir\a:stream",
            r"\\?\C:\dir\what?",
            r"\\?\C:\dir\with/slash",
        ] {
            assert_eq!(simplify_verbatim(raw), None, "{raw}");
        }
        // Names that only look reserved stay simplifiable.
        assert_eq!(
            simplify_verbatim(r"\\?\C:\console\COM10\LPT\nul-ish\auxiliary.md").as_deref(),
            Some(r"C:\console\COM10\LPT\nul-ish\auxiliary.md")
        );
    }

    #[test]
    fn keeps_verbatim_paths_past_the_current_directory_limit() {
        let fits = format!(r"\\?\C:\{}", "a".repeat(MAX_PLAIN_UTF16 - 3));
        assert_eq!(
            simplify_verbatim(&fits).map(|p| p.encode_utf16().count()),
            Some(MAX_PLAIN_UTF16)
        );
        let long = format!(r"\\?\C:\{}", "a".repeat(MAX_PLAIN_UTF16 - 2));
        assert_eq!(simplify_verbatim(&long), None);
    }

    #[test]
    fn plain_path_changes_only_on_windows() {
        let verbatim = Path::new(r"\\?\C:\Users\me\repo");
        let expected = if cfg!(windows) {
            Path::new(r"C:\Users\me\repo")
        } else {
            verbatim
        };
        assert_eq!(plain_path(verbatim), expected);
        let unix_like = Path::new("/home/me/repo");
        assert_eq!(plain_path(unix_like), unix_like);
    }

    #[test]
    fn reserved_device_names_cover_extensions_spaces_superscripts_and_streams() {
        for reserved in [
            "CON",
            "nul",
            "NUL.txt",
            "PRN .md",
            "AUX",
            "COM0",
            "COM1.log",
            "COM¹",
            "LPT²",
            "LPT9.bin",
            "CONIN$",
            "conout$.txt",
            "NUL:stream",
            "COM1 :$DATA",
        ] {
            assert!(
                is_reserved_device_name(reserved),
                "expected reserved: {reserved}"
            );
        }
        for safe in [
            "null.txt",
            "console.rs",
            "COM10",
            "LPT",
            "aux-file.txt",
            ".git",
        ] {
            assert!(!is_reserved_device_name(safe), "expected safe: {safe}");
        }
    }
}
