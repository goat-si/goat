//! The names of credentials, which tell that a value follows.

use goat2_secret_redaction::{is_secret_name, replacement};

/// What makes a word the name of a credential, wherever it is in it, without its `-` and `_`.
pub(super) const NAME_PARTS: [&str; 12] = [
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
pub(super) fn is_name(word: &str) -> bool {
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

/// Whether a value follows this word: `--token`, `Bearer`, `api_key=`.
pub(super) fn names_a_value(word: &str) -> bool {
    word.ends_with(['=', ':'])
        || ["bearer", "basic"]
            .iter()
            .any(|scheme| word.eq_ignore_ascii_case(scheme))
        || is_secret_name(word)
        || is_name(word)
}

/// Where the quoted value of a credential starts that does not end in `row` (`name="...`, `"name": "...`), and its quote.
pub(super) fn open_secret_quote(row: &str) -> Option<(usize, char)> {
    ['"', '\''].into_iter().find_map(|quote| {
        let at = row.rfind(quote)?;
        let before = row[..at].trim_end_matches('\\').trim_end();
        // The end of a value that is hidden already.
        if before
            .strip_suffix(replacement())
            .is_some_and(|value| value.ends_with(quote))
        {
            return None;
        }
        // Its name can be hidden with a value before it. After an open quote, this one closes that value.
        let name = before.trim_end_matches(['=', ':', ' ']);
        let names_it = before[name.len()..].contains(['=', ':']);
        if name.ends_with(replacement()) && (names_it || name.matches(quote).count() % 2 == 0) {
            return Some((at + 1, quote));
        }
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

/// Whether a word starts like a token of a known kind. The parts of some tokens start with `eyJ` too, so that is not one.
pub(super) fn is_token_start(word: &str) -> bool {
    const STARTS: [&str; 16] = [
        "sk-",
        "sk_live_",
        "rk_live_",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "glpat-",
        "xoxb-",
        "xoxp-",
        "npm_",
        "pypi-",
        "AIza",
        "AKIA",
    ];
    let word = word.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
    STARTS.iter().any(|start| word.starts_with(start))
}
