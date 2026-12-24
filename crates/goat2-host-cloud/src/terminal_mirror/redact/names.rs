//! The names of credentials, which tell that a value follows.

use goat2_secret_redaction::is_secret_name;

/// What makes a word the name of a credential, wherever it is in it, without its `-` and `_`.
const NAME_PARTS: [&str; 12] = [
    "token",
    "secret",
    "passw",
    "passphrase",
    "session",
    "cookie",
    "credential",
    "authorization",
    "apikey",
    "privatekey",
    "accesskey",
    "signingkey",
];

/// Whether a word is the name of a credential and not a part of one: letters, in the case that names are written in.
fn is_name(word: &str) -> bool {
    let word = word
        .trim_start_matches(|c: char| !c.is_ascii_alphanumeric())
        .split(['=', ':', '"', '\''])
        .next()
        .unwrap_or_default();
    let is_written_part = |part: &str| {
        let part = part.as_bytes();
        // `TOKEN`, or `token` and `accessToken`: a capital starts at least three letters.
        part.iter().all(u8::is_ascii_uppercase)
            || part.iter().enumerate().all(|(at, b)| {
                b.is_ascii_lowercase()
                    || (b.is_ascii_uppercase()
                        && part.len() >= at + 3
                        && part[at + 1..at + 3].iter().all(u8::is_ascii_lowercase))
            })
    };
    // Longer than the shared patterns, some of which are three letters that a key can hold by chance.
    let name = word.replace(['_', '-'], "").to_ascii_lowercase();
    word.split(['_', '-'])
        .all(|part| !part.is_empty() && is_written_part(part))
        && (NAME_PARTS.iter().any(|part| name.contains(part))
            || [
                "bearer", "basic", "auth", "otp", "cvc", "cvv", "csrf", "xsrf",
            ]
            .contains(&&*name))
}

/// Where the quoted value of a credential starts that does not end in `row` (`name="...`, `"name": "...`), and its quote.
pub(super) fn open_secret_quote(row: &str) -> Option<(usize, char)> {
    ['"', '\''].into_iter().find_map(|quote| {
        let at = row.rfind(quote)?;
        let before = row[..at].trim_end_matches('\\').trim_end();
        let key = before.strip_suffix(['=', ':'])?.trim_end();
        let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
        let unquoted = key.trim_end_matches(['"', '\'', '\\']);
        let name = unquoted.rsplit(|c: char| !is_part(c)).next()?;
        // The name and its sign are both inside quotes, so this quote closes them.
        if unquoted == key && unquoted[..unquoted.len() - name.len()].ends_with(quote) {
            return None;
        }
        (is_secret_name(name) || is_name(name)).then_some((at + 1, quote))
    })
}

/// Whether a row starts with a header whose whole line is a secret.
pub(super) fn is_header(row: &str) -> bool {
    let name = row.split(':').next().unwrap_or_default().trim();
    name.len() < row.len()
        && [
            "authorization",
            "proxy-authorization",
            "cookie",
            "set-cookie",
        ]
        .iter()
        .any(|header| name.eq_ignore_ascii_case(header))
}
