//! The private keys a message names. Its text holds only a reference, and people see a lock with the name.

use std::ops::Range;

use super::closed_code_ranges_utf16;

/// How a message names a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretReferenceKind {
    /// `[secret:NAME]`, written by every client.
    Token,
    /// `vault:NAME`, an item of the machine's Vault, as people type it on the web.
    Vault,
    /// `[NAME](goat-context://v1/secret/...)`, the chip of an older message.
    Chip,
    /// `NAME (saved in ...)` with the file a host keeps the value in.
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretReference {
    pub kind: SecretReferenceKind,
    pub name: String,
    pub utf8: Range<usize>,
    pub utf16: Range<usize>,
}

const MAX_NAME_LEN: usize = 128;
const FILE_MARK: &str = " (saved in `";

/// Every reference outside of code, in order.
pub fn read_secret_references(text: &str) -> Vec<SecretReference> {
    let mut found = Vec::new();
    let mut code: Option<Vec<(u32, u32)>> = None;
    let (mut at, mut utf8_at, mut utf16_at, mut code_at) = (0, 0, 0, 0);
    while let Some((kind, name, range)) = next_reference(text, at) {
        utf16_at += text[utf8_at..range.start].encode_utf16().count();
        let end = utf16_at + text[range.clone()].encode_utf16().count();
        let code = code.get_or_insert_with(|| closed_code_ranges_utf16(text));
        while code
            .get(code_at)
            .is_some_and(|(_, to)| *to as usize <= utf16_at)
        {
            code_at += 1;
        }
        // The path of a file reference is code itself.
        let is_code = kind != SecretReferenceKind::File
            && code
                .get(code_at)
                .is_some_and(|(from, _)| (*from as usize) < end);
        if !is_code {
            found.push(SecretReference {
                kind,
                name: name.to_owned(),
                utf8: range.clone(),
                utf16: utf16_at..end,
            });
        }
        (at, utf8_at, utf16_at) = (range.end, range.end, end);
    }
    found
}

type Reference<'a> = (SecretReferenceKind, &'a str, Range<usize>);

fn next_reference(text: &str, from: usize) -> Option<Reference<'_>> {
    text[from..]
        .match_indices(['[', 'v', ' '])
        .find_map(|(at, _)| {
            let start = from + at;
            let rest = &text[start..];
            if let Some(tail) = rest.strip_prefix("[secret:") {
                let name = name_at(tail)?;
                let end = start + 9 + name.len();
                return tail[name.len()..].starts_with(']').then_some((
                    SecretReferenceKind::Token,
                    name,
                    start..end,
                ));
            }
            if let Some(tail) = rest.strip_prefix("vault:") {
                let before = text[..start].chars().next_back();
                if before.is_some_and(|c| c.is_alphanumeric() || "_-/.:".contains(c)) {
                    return None;
                }
                let name = name_at(tail)?;
                return Some((
                    SecretReferenceKind::Vault,
                    name,
                    start..start + 6 + name.len(),
                ));
            }
            if let Some(tail) = rest.strip_prefix('[') {
                let name = name_at(tail)?;
                let link = tail[name.len()..].strip_prefix("](")?;
                let id = ["goat-context://v1/secret", "t3-context://v1/secret"]
                    .iter()
                    .find_map(|scheme| link.strip_prefix(scheme))?;
                let (id, after) = split_near(id, b')', 201)?;
                return (!id.contains(char::is_whitespace)).then_some((
                    SecretReferenceKind::Chip,
                    name,
                    start..text.len() - after.len(),
                ));
            }
            let tail = rest.strip_prefix(FILE_MARK)?;
            let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
            let name = &text[from + text[from..start].trim_end_matches(is_name).len()..start];
            if name_at(name) != Some(name) {
                return None;
            }
            let (path, rest) = split_near(tail, b'`', 1200)?;
            let is_secret_file = !path.contains(['\n', '\r'])
                && ["/secrets/files/", "/secret-files/"].iter().any(|folder| {
                    path.rsplit_once(folder)
                        .is_some_and(|(_, file)| (1..=128).contains(&file.len()))
                });
            let (note, _) = split_near(rest, b')', 201)?;
            let is_note =
                note.is_empty() || (note.starts_with(';') && !note.contains(['(', '\n', '\r']));
            let end = start + FILE_MARK.len() + path.len() + 1 + note.len() + 1;
            (is_secret_file && is_note).then_some((
                SecretReferenceKind::File,
                name,
                start - name.len()..end,
            ))
        })
}

/// Splits at an ASCII byte that comes soon, so that many open references stay cheap.
fn split_near(text: &str, mark: u8, limit: usize) -> Option<(&str, &str)> {
    let at = text.bytes().take(limit).position(|byte| byte == mark)?;
    Some((&text[..at], &text[at + 1..]))
}

fn name_at(text: &str) -> Option<&str> {
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    let name = &text[..end];
    (!name.starts_with(|c: char| c.is_ascii_digit()) && (1..=MAX_NAME_LEN).contains(&name.len()))
        .then_some(name)
}

/// Whether `text` is a whole 1Password reference, `op://vault/item/field` with an optional section
/// (`isOnePasswordReference` in packages/contracts/src/secretReference.ts).
pub fn is_one_password_reference(text: &str) -> bool {
    let Some(path) = text.strip_prefix("op://").filter(|_| text.len() <= 1024) else {
        return false;
    };
    let (path, query) = path
        .split_once('?')
        .map_or((path, None), |(path, query)| (path, Some(query)));
    let is_part = |part: &str| {
        !part.is_empty()
            && !part.starts_with(' ')
            && !part.ends_with(' ')
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._ -".contains(&b))
    };
    let is_query = query.is_none_or(|query| {
        query.split_once('=').is_some_and(|(key, value)| {
            !key.is_empty()
                && !value.is_empty()
                && key.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
    });
    is_query && (3..=4).contains(&path.split('/').count()) && path.split('/').all(is_part)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_names_its_keys_in_four_ways() {
        use SecretReferenceKind::{Chip, File, Token, Vault};
        for (kind, source) in [
            (Token, "[secret:KEY]"),
            (Vault, "vault:KEY"),
            (Chip, "[KEY](goat-context://v1/secret/0)"),
            (
                File,
                "KEY (saved in ~/home/me/.goat2/secrets/files/0123~; never print it)",
            ),
            (
                File,
                "KEY (saved in ~/home/me/.goat2/secret-files/thr/0123~)",
            ),
        ] {
            let source = source.replace('~', "\u{60}");
            let one = &read_secret_references(&format!("🐐 {source} now"))[0];
            assert_eq!((one.kind, one.name.as_str()), (kind, "KEY"));
            assert_eq!(one.utf8, 5..5 + source.len());
            assert_eq!(one.utf16, 3..3 + source.len());
        }
        for text in "~[secret:A]~|https://vault:8200|myvault:A|[secret:]|[secret:1A]|vault: A|notes (saved in ~docs/plan.md~)|[docs](https://a.com) a[0]".split('|') {
            assert_eq!(read_secret_references(&text.replace('~', "\u{60}")), [], "{text}");
        }
    }

    #[test]
    fn a_one_password_reference_is_complete_or_none() {
        for text in [
            "op://vault/item/field",
            "op://My Vault/item/section/field?attribute=otp",
        ] {
            assert!(is_one_password_reference(text), "{text}");
        }
        for text in "op://vault/item|op://vault/item/field\n--help|op://vault/{{item}}/field|op://v/i/f/g/h|op://v/i/ f".split('|') {
            assert!(!is_one_password_reference(text), "{text}");
        }
    }
}
