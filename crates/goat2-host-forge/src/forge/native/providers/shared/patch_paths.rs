//! Shared Git patch path quoting, unquoting, and unified diff header path extraction.
//!
//! Ported from v1 `packages/v1/shared/src/gitPatchPath.ts` and
//! `packages/v1/source-control-core/src/server/diffFileRevisions.ts` (`parseDiffFilePaths`).

use std::fmt::Write as _;

const ENTRY: &str = "diff --git ";
const QUOTE: char = '"';

fn escape_of(c: char) -> Option<&'static str> {
    Some(match c {
        '"' => "\\\"",
        '\\' => "\\\\",
        '\u{7}' => "\\a",
        '\u{8}' => "\\b",
        '\t' => "\\t",
        '\n' => "\\n",
        '\u{b}' => "\\v",
        '\u{c}' => "\\f",
        '\r' => "\\r",
        _ => return None,
    })
}

/// `quoteGitPatchPath`: quote and C-escape a path token (including `a/` or `b/` when passed).
pub(crate) fn quote_git_patch_path(path: &str) -> String {
    let mut body = String::with_capacity(path.len());
    let mut quoting = false;
    for c in path.chars() {
        if let Some(escape) = escape_of(c) {
            body.push_str(escape);
            quoting = true;
        } else if (c as u32) < 0x20 || c as u32 == 0x7f {
            let _ = write!(body, "\\{:03o}", c as u32);
            quoting = true;
        } else {
            body.push(c);
        }
    }
    if quoting {
        format!("{QUOTE}{body}{QUOTE}")
    } else {
        path.to_owned()
    }
}

fn named_escape(c: char) -> Option<u8> {
    Some(match c {
        '"' => 0x22,
        '\\' => 0x5c,
        'a' => 0x07,
        'b' => 0x08,
        'f' => 0x0c,
        'n' => 0x0a,
        'r' => 0x0d,
        't' => 0x09,
        'v' => 0x0b,
        _ => return None,
    })
}

/// Octal escapes are bytes; literal runs keep their UTF-8.
fn unescape_body(body: &str) -> String {
    if !body.contains('\\') {
        return body.to_owned();
    }
    let mut bytes = Vec::with_capacity(body.len());
    let mut chars = body.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if c != '\\' {
            let mut buffer = [0; 4];
            bytes.extend_from_slice(c.encode_utf8(&mut buffer).as_bytes());
            continue;
        }
        let Some(&(_, escaped)) = chars.peek() else {
            bytes.push(b'\\');
            break;
        };
        if let Some(byte) = named_escape(escaped) {
            bytes.push(byte);
            chars.next();
            continue;
        }
        let octal = body.get(at + 1..at + 4).filter(|digits| {
            digits.len() == 3 && digits.bytes().all(|b| (b'0'..=b'7').contains(&b))
        });
        if let Some(octal) = octal {
            if let Ok(value) = u32::from_str_radix(octal, 8) {
                // JS pushes the number into a byte array (values above 255 wrap).
                bytes.push((value & 0xff) as u8);
            }
            chars.next();
            chars.next();
            chars.next();
            continue;
        }
        let mut buffer = [0; 4];
        bytes.extend_from_slice(escaped.encode_utf8(&mut buffer).as_bytes());
        chars.next();
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// `unquoteGitPatchPath`: unescape with or without surrounding quotes.
pub(crate) fn unquote_git_patch_path(token: &str) -> String {
    if token.chars().count() >= 2 && token.starts_with(QUOTE) && token.ends_with(QUOTE) {
        return unescape_body(&token[1..token.len() - 1]);
    }
    unescape_body(token)
}

fn quoted_end(rest: &str) -> Option<usize> {
    let mut chars = rest.char_indices().skip(1);
    while let Some((at, c)) = chars.next() {
        if c == '\\' {
            chars.next();
            continue;
        }
        if c == QUOTE {
            return Some(at);
        }
    }
    None
}

fn side_path(rest: &str, prefix: &str) -> Option<String> {
    let token = rest.split_once('\t').map_or(rest, |(token, _)| token);
    if token == "/dev/null" {
        return None;
    }
    let path = unquote_git_patch_path(token);
    Some(path.strip_prefix(prefix).map(str::to_owned).unwrap_or(path))
}

fn header_side(token: &str, prefix: &str) -> Option<String> {
    unquote_git_patch_path(token)
        .strip_prefix(prefix)
        .map(str::to_owned)
}

pub(crate) fn header_paths(rest: &str) -> (Option<String>, Option<String>) {
    if rest.starts_with(QUOTE) {
        let Some(end) = quoted_end(rest) else {
            return (None, None);
        };
        if !rest[end + 1..].starts_with(' ') {
            return (None, None);
        }
        return (
            header_side(&rest[..=end], "a/"),
            header_side(&rest[end + 2..], "b/"),
        );
    }
    if rest.ends_with(QUOTE) {
        let opens = rest.find(QUOTE).unwrap_or(0);
        if opens < 1 || !rest[..opens].ends_with(' ') {
            return (None, None);
        }
        return (
            header_side(&rest[..opens - 1], "a/"),
            header_side(&rest[opens..], "b/"),
        );
    }
    if !rest.starts_with("a/") {
        return (None, None);
    }
    let splits: Vec<usize> = rest.match_indices(" b/").map(|(at, _)| at).collect();
    let chosen = splits
        .iter()
        .copied()
        .find(|at| rest.get(2..*at) == rest.get(at + 3..))
        .or_else(|| (splits.len() == 1).then(|| splits[0]));
    match chosen {
        Some(at) => (
            Some(rest[2..at].to_owned()),
            Some(rest[at + 3..].to_owned()),
        ),
        None => (None, None),
    }
}

/// One file a unified diff names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiffFilePaths {
    pub old_path: Option<String>,
    pub new_path: Option<String>,
}

/// `parseDiffFilePaths`: every file entry with at least one path (keeping absent sides as `None`).
pub(crate) fn parse_diff_file_paths(patch: &str) -> Vec<DiffFilePaths> {
    struct Entry {
        old_path: Option<String>,
        new_path: Option<String>,
        in_body: bool,
    }
    let mut entries = Vec::new();
    let mut entry: Option<Entry> = None;
    for line in patch.split('\n') {
        if let Some(rest) = line.strip_prefix(ENTRY) {
            if let Some(closed) = entry.take() {
                entries.push(closed);
            }
            let (old_path, new_path) = header_paths(rest);
            entry = Some(Entry {
                old_path,
                new_path,
                in_body: false,
            });
            continue;
        }
        let Some(current) = entry.as_mut().filter(|entry| !entry.in_body) else {
            continue;
        };
        if line.starts_with("@@") {
            current.in_body = true;
        } else if let Some(rest) = line.strip_prefix("rename from ") {
            current.old_path = Some(unquote_git_patch_path(rest));
        } else if let Some(rest) = line.strip_prefix("rename to ") {
            current.new_path = Some(unquote_git_patch_path(rest));
        } else if let Some(rest) = line.strip_prefix("--- ") {
            current.old_path = side_path(rest, "a/");
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            current.new_path = side_path(rest, "b/");
        }
    }
    if let Some(closed) = entry {
        entries.push(closed);
    }
    entries
        .into_iter()
        .filter(|entry| entry.old_path.is_some() || entry.new_path.is_some())
        .map(|entry| DiffFilePaths {
            old_path: entry.old_path,
            new_path: entry.new_path,
        })
        .collect()
}

/// GitLab variant of `parseDiffFilePaths`: fills in a missing old or new path from the present
/// side (so added/deleted files yield `(new, new)` / `(old, old)`).
pub(crate) fn parse_diff_file_paths_filled(patch: &str) -> Vec<(String, String)> {
    parse_diff_file_paths(patch)
        .into_iter()
        .filter_map(|entry| {
            let old = entry.old_path.or_else(|| entry.new_path.clone())?;
            let new = entry.new_path.unwrap_or_else(|| old.clone());
            Some((old, new))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_round_trips_git_escapes() {
        assert_eq!(quote_git_patch_path("a/plain.txt"), "a/plain.txt");
        assert_eq!(quote_git_patch_path("a/tab\there"), "\"a/tab\\there\"");
        assert_eq!(quote_git_patch_path("a/\u{1}x"), "\"a/\\001x\"");
        assert_eq!(unquote_git_patch_path("\"a/tab\\there\""), "a/tab\there");
        assert_eq!(unquote_git_patch_path("\"a/\\303\\251\""), "a/é");
        assert_eq!(unquote_git_patch_path("a/é"), "a/é");
    }

    #[test]
    fn parses_absent_vs_filled_sides_and_ambiguous_spaces() {
        let patch = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-diff --git a/q b/q\n+y\ndiff --git a/old b/new\nrename from old\nrename to new\ndiff --git \"a/caf\\303\\251\" \"b/caf\\303\\251\"\n--- \"a/caf\\303\\251\"\n+++ /dev/null\ndiff --git a/add b/add\n--- /dev/null\n+++ b/add\n";
        assert_eq!(
            parse_diff_file_paths(patch),
            vec![
                DiffFilePaths {
                    old_path: Some("x".into()),
                    new_path: Some("x".into())
                },
                DiffFilePaths {
                    old_path: Some("old".into()),
                    new_path: Some("new".into())
                },
                DiffFilePaths {
                    old_path: Some("café".into()),
                    new_path: None
                },
                DiffFilePaths {
                    old_path: None,
                    new_path: Some("add".into())
                },
            ]
        );
        assert_eq!(
            parse_diff_file_paths_filled(patch),
            vec![
                ("x".into(), "x".into()),
                ("old".into(), "new".into()),
                ("café".into(), "café".into()),
                ("add".into(), "add".into()),
            ]
        );
        assert_eq!(
            header_paths("a/x b/y b/x b/y"),
            (Some("x b/y".into()), Some("x b/y".into()))
        );
        assert_eq!(header_paths("a/x b/y b/z"), (None, None));
    }
}
