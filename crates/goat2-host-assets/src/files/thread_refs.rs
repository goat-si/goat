//! Thread-referenced host paths: whether a thread's own assistant and tool output names a host
//! path, or a folder that holds it.
//!
//! A bot often answers with links to files and folders outside the thread's workspace (a report it
//! wrote under the person's documents, a folder of lecture notes). The Files viewer already reads
//! and lists such absolute paths (`file_io::read_with_scope`, `list::folder_for_listing`, both
//! under [crate::files::policy]); only a tokenless asset URL for a file that is not media (a
//! download of a `.hwp`, an office document) needs more than that, and gets it only for a path the
//! thread itself named.
//!
//! Pure text matching: the caller canonicalizes, checks symlink containment and applies the
//! sensitive-path policy on top.

use std::path::{Component, Path, PathBuf};

/// The fewest normal components a referenced path needs (`/tmp` alone names nothing).
const MIN_ROOT_COMPONENTS: usize = 2;

/// The lexically normalized absolute path `raw` names, or `None` when it is not absolute or
/// carries a `..` segment (a reference is matched as written, never resolved upward).
pub fn lexical_absolute(raw: &str, home: Option<&Path>) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    if trimmed.split(['/', '\\']).any(|segment| segment == "..") {
        return None;
    }
    let path = if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        home?.join(trimmed[1..].trim_start_matches(['/', '\\']))
    } else {
        PathBuf::from(trimmed)
    };
    if !path.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => return None,
            other => out.push(other.as_os_str()),
        }
    }
    Some(out)
}

fn normal_component_count(path: &Path) -> usize {
    path.components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .count()
}

/// The path itself and the folders above it that a reference may name for `requested`, deepest
/// first. A filesystem root, a path with fewer than [MIN_ROOT_COMPONENTS] parts, and the home folder
/// or any folder above it never count: naming one would open everything below it.
pub fn candidate_roots(requested: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    requested
        .ancestors()
        .filter(|path| {
            normal_component_count(path) >= MIN_ROOT_COMPONENTS
                && !home.is_some_and(|home| home.starts_with(path))
        })
        .map(Path::to_path_buf)
        .collect()
}

/// The spellings a text may use for `root`: as written, with `/` for `\` on Windows, and
/// `~/...` when it sits under the home folder.
fn spellings(root: &Path, home: Option<&Path>) -> Vec<String> {
    let plain = root.to_string_lossy().into_owned();
    let mut out = vec![plain.clone()];
    if cfg!(windows) && plain.contains('\\') {
        out.push(plain.replace('\\', "/"));
    }
    if let Some(home) = home
        && let Ok(rest) = root.strip_prefix(home)
        && !rest.as_os_str().is_empty()
    {
        out.push(format!("~/{}", rest.to_string_lossy().replace('\\', "/")));
    }
    out
}

fn is_opener(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '(' | '<' | '[' | '`' | '"' | '\'' | '=' | ':' | ',' | '*' | '|'
        )
}

/// Where a path reference that starts after `opener` ends: a Markdown link destination `(...)`,
/// `<...>`, code or quotes end at their closing mark (a name inside may hold spaces); `None` for a bare
/// path, which ends at the first whitespace.
fn closer_for(opener: Option<char>) -> Option<char> {
    match opener {
        Some('(') => Some(')'),
        Some('<') => Some('>'),
        Some('`') => Some('`'),
        Some('"') => Some('"'),
        Some('\'') => Some('\''),
        _ => None,
    }
}

fn starts_path(rest: &str) -> bool {
    let b = rest.as_bytes();
    rest.starts_with('/')
        || rest.starts_with("~/")
        || rest.starts_with("~\\")
        || (b.len() > 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
}

/// A reference without a trailing separator (`folder/`, never part of a name). Nothing else is
/// trimmed: a name may hold spaces, dots, colons and digits (`Reports 2026`, `Reports:2026`, `notes.md.`),
/// so a line suffix or sentence punctuation can never be told apart from the name and is kept.
fn trim_reference(span: &str) -> &str {
    span.trim_end_matches('/')
}

/// Whether a bare path that stopped at whitespace is the last thing on its line. Any word after
/// it could be more of its name (`/a/Reports 2026`), so only a line-final bare path is a reference
/// (fail closed; a link, `<...>`, code or quotes delimit a path with spaces).
fn ends_its_line(after: &str) -> bool {
    after.split('\n').next().unwrap_or("").trim().is_empty()
}

/// Every complete path reference in `text` (absolute, `~/`, `file://`), as written and
/// percent-decoded. A reference is the whole span between its delimiters, so a shorter path that a
/// longer one starts with (`/a/b` in `/a/b.txt`, `/a/b/c` or `(/a/b 2026/c)`) is never one.
pub fn path_references(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (at, _) in text.char_indices() {
        let rest = &text[at..];
        if !starts_path(rest) {
            continue;
        }
        let before = &text[..at];
        let before = before.strip_suffix("file://").unwrap_or(before);
        let opener = before.chars().next_back();
        if opener.is_some_and(|c| !is_opener(c)) {
            continue;
        }
        let closer = closer_for(opener);
        let end = match closer {
            Some(close) => rest.find([close, '\n']),
            None => rest.find(char::is_whitespace),
        }
        .unwrap_or(rest.len());
        if closer.is_none() && !ends_its_line(&rest[end..]) {
            continue;
        }
        let span = trim_reference(&rest[..end]);
        if span.is_empty() {
            continue;
        }
        if let Some(decoded) = percent_decoded(span) {
            out.push(trim_reference(&decoded).to_owned());
        }
        out.push(span.to_owned());
    }
    out
}

/// `text` with `%XX` escapes decoded (Markdown link destinations write spaces as `%20`), or
/// `None` when it has none or decodes to invalid UTF-8.
pub fn percent_decoded(text: &str) -> Option<String> {
    if !text.contains('%') {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut changed = false;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(hi * 16 + lo);
            i += 3;
            changed = true;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    if !changed {
        return None;
    }
    String::from_utf8(out).ok()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// The deepest of `roots` (from [candidate_roots]) that `text` names as a complete reference.
pub fn referenced_root<'a>(
    text: &str,
    roots: &'a [PathBuf],
    home: Option<&Path>,
) -> Option<&'a PathBuf> {
    referenced_roots(text, roots, home).into_iter().next()
}

/// Every one of `roots` that `text` names as a complete reference, deepest first.
pub fn referenced_roots<'a>(
    text: &str,
    roots: &'a [PathBuf],
    home: Option<&Path>,
) -> Vec<&'a PathBuf> {
    let references = path_references(text);
    if references.is_empty() {
        return Vec::new();
    }
    roots
        .iter()
        .filter(|root| {
            spellings(root, home)
                .iter()
                .any(|needle| references.iter().any(|r| r == needle))
        })
        .collect()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn roots(path: &str) -> Vec<PathBuf> {
        candidate_roots(Path::new(path), Some(Path::new("/Users/me")))
    }

    #[test]
    fn roots_stop_above_the_home_folder_and_short_paths() {
        assert_eq!(
            roots("/Users/me/Docs/GEHI084/notes.hwp"),
            vec![
                PathBuf::from("/Users/me/Docs/GEHI084/notes.hwp"),
                PathBuf::from("/Users/me/Docs/GEHI084"),
                PathBuf::from("/Users/me/Docs"),
            ]
        );
        assert_eq!(roots("/tmp/a.txt"), vec![PathBuf::from("/tmp/a.txt")]);
        assert!(roots("/etc").is_empty());
        assert!(roots("/Users/me").is_empty());
    }

    #[test]
    fn a_folder_link_names_its_files_and_a_file_link_never_names_its_folder() {
        let home = Some(Path::new("/Users/me"));
        let file = roots("/Users/me/Docs/GEHI084/1강 필기.hwp");
        let folder_link = "[📁 GEHI084](/Users/me/Docs/GEHI084)";
        assert_eq!(
            referenced_root(folder_link, &file, home),
            Some(&PathBuf::from("/Users/me/Docs/GEHI084"))
        );
        // A sibling file's link names that file only.
        let sibling = "saved to /Users/me/Docs/GEHI084/other.pdf.";
        assert_eq!(referenced_root(sibling, &file, home), None);
        // A longer name that starts with the folder's name is another path.
        assert_eq!(
            referenced_root("see /Users/me/Docs/GEHI0845", &file, home),
            None
        );
        assert_eq!(
            referenced_root("see /Users/me/Docs/GEHI084.zip", &file, home),
            None
        );
    }

    #[test]
    fn spellings_cover_links_code_home_and_percent_escapes() {
        let home = Some(Path::new("/Users/me"));
        let file = roots("/Users/me/Docs/My Report.md");
        for text in [
            "[M↓ My Report](/Users/me/Docs/My%20Report.md)",
            "[x](<~/Docs/My Report.md>)",
            "wrote `/Users/me/Docs/My Report.md` for you",
            "file:///Users/me/Docs/My%20Report.md",
            "it is in the folder ~/Docs/",
            "saved to\n/Users/me/Docs/My%20Report.md\nok",
        ] {
            assert!(referenced_root(text, &file, home).is_some(), "{text}");
        }
        for text in [
            "/Users/me/Docs/My Report.md.bak",
            "/Users/me/Docs/My Report.mdx",
            "prefix/Users/me/Docs/My Report.md",
            // A line suffix or a sentence's dot cannot be told from the name, so neither counts.
            "wrote `/Users/me/Docs/My Report.md:12`",
            "folder ~/Docs/ has it",
            "nothing here",
        ] {
            assert_eq!(referenced_root(text, &file, home), None, "{text}");
        }
    }

    #[test]
    fn a_longer_path_with_a_space_never_names_a_shorter_folder() {
        // Review P1: `/a/Reports 2026/notes.pdf` named in a link or in text never names `/a/Reports`.
        let home = Some(Path::new("/home/me"));
        let file = candidate_roots(Path::new("/home/me/Documents/Reports/private.hwp"), home);
        for text in [
            "[r](/home/me/Documents/Reports 2026/notes.pdf)",
            "[r](/home/me/Documents/Reports%202026/notes.pdf)",
            "saved /home/me/Documents/Reports 2026/notes.pdf today",
            "saved /home/me/Documents/Reports 2026 course/notes.pdf",
            "saved /home/me/Documents/Reports 2026 course final.pdf for you",
            "saved /home/me/Documents/Reports%202026/notes.pdf",
            "wrote /home/me/Documents/Reports draft.md",
            // Round 3: a bare path with any word after it on its line, and a colon suffix inside a link.
            "saved /home/me/Documents/Reports 2026",
            "saved /home/me/Documents/Reports 2026\nnext line",
            "[r](/home/me/Documents/Reports:2026)",
            "see `/home/me/Documents/Reports:12`",
            "saved /home/me/Documents/Reports.",
            "look in /home/me/Documents/Reports for it",
        ] {
            assert_eq!(referenced_root(text, &file, home), None, "{text}");
        }
        // The folder itself, named whole, still counts.
        assert!(
            referenced_root(
                "in [📁 Reports](/home/me/Documents/Reports) now",
                &file,
                home
            )
            .is_some()
        );
        assert!(
            referenced_root("look in `/home/me/Documents/Reports` for it", &file, home).is_some()
        );
    }

    #[test]
    fn lexical_absolute_refuses_parent_segments_and_relative_paths() {
        let home = Some(Path::new("/Users/me"));
        assert_eq!(
            lexical_absolute("~/a/./b", home),
            Some(PathBuf::from("/Users/me/a/b"))
        );
        assert_eq!(lexical_absolute("/a/../etc/passwd", home), None);
        assert_eq!(lexical_absolute("a/b", home), None);
        assert_eq!(lexical_absolute("/a/b\u{0}", home), None);
    }
}
