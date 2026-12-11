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

fn is_closing(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            ')' | '>' | ']' | '`' | '"' | '\'' | ',' | ';' | '#' | '*' | '|'
        )
}

fn opens_token(text: &str, at: usize) -> bool {
    let before = &text[..at];
    if before.is_empty() || before.ends_with("file://") {
        return true;
    }
    before.chars().next_back().is_some_and(|c| {
        c.is_whitespace()
            || matches!(
                c,
                '(' | '<' | '[' | '`' | '"' | '\'' | '=' | ':' | ',' | '*' | '|'
            )
    })
}

/// Whether the text after a match ends the path there: a space or closing mark, a line suffix
/// (`path:12`), or one `.` / `/` / `:` that ends a sentence or names the folder. A name
/// character after it means a longer path (`/a/b` inside `/a/b.txt` or `/a/b/c`).
fn closes_token(rest: &str) -> bool {
    let mut chars = rest.chars();
    let Some(first) = chars.next() else {
        return true;
    };
    if is_closing(first) {
        return true;
    }
    if !matches!(first, ':' | '.' | '!' | '?' | '/' | '\\') {
        return false;
    }
    match chars.next() {
        None => true,
        Some(next) => is_closing(next) || (first == ':' && next.is_ascii_digit()),
    }
}

/// Whether `text` names `needle` as a whole path token.
pub fn mentions(text: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let mut from = 0;
    while let Some(found) = text[from..].find(needle) {
        let at = from + found;
        if opens_token(text, at) && closes_token(&text[at + needle.len()..]) {
            return true;
        }
        from = at + needle.chars().next().map_or(1, char::len_utf8);
    }
    false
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

/// The deepest of `roots` (from [candidate_roots]) that `text` names, as written or percent-decoded.
pub fn referenced_root<'a>(
    text: &str,
    roots: &'a [PathBuf],
    home: Option<&Path>,
) -> Option<&'a PathBuf> {
    let decoded = percent_decoded(text);
    roots.iter().find(|root| {
        spellings(root, home).iter().any(|needle| {
            mentions(text, needle) || decoded.as_deref().is_some_and(|d| mentions(d, needle))
        })
    })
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
            "wrote `/Users/me/Docs/My Report.md:12`",
            "file:///Users/me/Docs/My%20Report.md",
            "Done: /Users/me/Docs/My Report.md.",
            "folder ~/Docs/ has it",
        ] {
            assert!(referenced_root(text, &file, home).is_some(), "{text}");
        }
        for text in [
            "/Users/me/Docs/My Report.md.bak",
            "/Users/me/Docs/My Report.mdx",
            "prefix/Users/me/Docs/My Report.md",
            "nothing here",
        ] {
            assert_eq!(referenced_root(text, &file, home), None, "{text}");
        }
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
