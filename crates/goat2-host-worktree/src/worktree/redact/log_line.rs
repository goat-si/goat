//! Line-by-line redaction of setup and git output, with state carried across lines.

use super::*;

/// What one line's redaction leaves for the next, so a log redacted line by line hides at least
/// what v1's whole-text pass hides across lines: PEM blocks still open, and everything after a
/// line that names an authorization or a cookie. v1 masks a folded `Authorization` / `Cookie`
/// header (`:381-412`) and an authorization value on a later line (`LONE_SCHEME_WORD`,
/// `:276-280`) by looking at the whole text; line by line, the continuations cannot be told
/// apart reliably, so the rest of the stream is hidden (fail closed). So is the rest after a line
/// cut for length ([`LineState::hide_rest`]), whose dropped part could have named one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineState {
    /// Labels of PEM blocks opened on an earlier line and not yet closed (bounded).
    pub open_keys: Vec<String>,
    /// Every later non-blank line is hidden.
    hidden: bool,
    /// The previous line ended in an escaped newline: its text (bounded), which the shell joins
    /// to this line, so a name, flag or value split over both is judged whole.
    continued: Option<String>,
}

impl LineState {
    /// Hides every later non-blank line (a line was cut for length: its dropped part is unseen).
    pub fn hide_rest(&mut self) {
        self.hidden = true;
    }
}

/// A line naming an authorization or a cookie (Unicode case folding, as the header patterns).
/// Credential names, as the detection form spells them (`CREDENTIAL_KEY` without separators,
/// plus a bearer scheme and a PEM private key opening).
pub(super) const CREDENTIAL_WORDS: [&str; 9] = [
    "authorization",
    "cookie",
    "token",
    "apikey",
    "secret",
    "password",
    "passwd",
    "bearer",
    "privatekey",
];
/// Complete CSI and OSC escape sequences (colours, cursor moves, terminal titles).
pub(super) static ESCAPE_SEQUENCE: LazyLock<Regex> =
    LazyLock::new(|| re(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)"));
/// Control and format characters (zero-width joiners and the like), tab and escape aside.
pub(super) static INVISIBLE: LazyLock<Regex> = LazyLock::new(|| re(r"[\p{Cc}\p{Cf}--[\t\x1b]]"));
/// `\uXXXX`, `\xXX` and `%XX` escapes, decoded before names are looked for.
pub(super) static TEXT_ESCAPE: LazyLock<Regex> =
    LazyLock::new(|| re(r"\\u([0-9A-Fa-f]{4})|\\x([0-9A-Fa-f]{2})|%([0-9A-Fa-f]{2})"));
/// Git's own sign-in failures name a password but are what explains the failure, so they are
/// shown: rebuilt from fixed text and the URL's scheme and host only (`sign_in_failure`).
pub(super) static GIT_COULD_NOT_READ: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^fatal: could not read (Username|Password) for '([^']*)': (terminal prompts disabled|No such device or address|Device not configured)$",
    )
});
/// Any other form of git's could-not-read failure: masked whole.
pub(super) static GIT_COULD_NOT_READ_ANY: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)could not read (?:Username|Password)\b"));
pub(super) static GIT_AUTH_FAILED: LazyLock<Regex> =
    LazyLock::new(|| re(r"^fatal: Authentication failed for '([^']*)'$"));
pub(super) static GITHUB_SIGN_IN_FAILURE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^remote: (?:Invalid username or password\.|Support for password authentication was removed on [A-Z][a-z]{2,8} \d{1,2}, \d{4}\.)$",
    )
});
/// A URL's scheme and authority (up to the first `/`, `?` or `#`).
pub(super) static URL_AUTHORITY: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)^([a-z][a-z0-9+.-]{0,15}://)([^/?#]*)"));
/// A host (and port) as kept: letters, digits, dots and dashes only.
pub(super) static URL_HOST: LazyLock<Regex> =
    LazyLock::new(|| re(r"^[A-Za-z0-9.-]{1,253}(?::\d{1,5})?$"));

/// A URL's scheme and host (and port): the authority ends at the first `/`, `?` or `#`, user
/// info (up to its last `@`) is dropped, and anything but a plain host is `<url>`.
pub(super) fn url_origin(url: &str) -> String {
    let Some(c) = URL_AUTHORITY.captures(url) else {
        return "<url>".to_string();
    };
    let host = c[2].rsplit('@').next().unwrap_or("");
    if URL_HOST.is_match(host) {
        format!("{}{host}", &c[1])
    } else {
        "<url>".to_string()
    }
}

/// Any URL in a log line.
pub(super) static ANY_URL: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(?i)\b[a-z][a-z0-9+.-]{0,15}://[^\s'"<>`]+"#));
/// What a URL line may keep of its start: git's tag and one of git's fixed phrases, each matched
/// whole from a fixed list, so no free text (an unlabelled value) can come along.
pub(super) static KNOWN_START: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(fatal|error|warning|hint|remote): (unable to access|repository|Cloning into|Failed to connect to|Could not resolve host|could not read from remote repository|unable to update url base from redirection|the remote end hung up unexpectedly)?",
    )
});
/// How many URL origins a URL line keeps.
pub(super) const MAX_ORIGINS: usize = 4;

/// A line naming a URL keeps only git's tag and fixed phrase it starts with, when it starts with
/// one from [`KNOWN_START`] (`fatal: unable to access`), the scheme and host of its first URLs
/// (those that are a plain host), and `…`. Whatever else it holds (free words, paths, queries,
/// user info, quoted or spaced values before, inside or after a URL) is dropped: such a line
/// cannot be split into what is safe and what is not, so it fails closed. Redacting the result
/// again can only drop more, never bring anything back.
pub(super) fn reduce_urls(text: &str) -> String {
    if !text.contains("://") {
        return text.to_string();
    }
    let mut out = KNOWN_START
        .captures(text)
        .map_or_else(String::new, |c| match c.get(2) {
            Some(phrase) => format!("{}: {}", &c[1], phrase.as_str()),
            None => format!("{}:", &c[1]),
        });
    let origins: Vec<String> = ANY_URL
        .find_iter(text)
        .map(|m| url_origin(m.as_str()))
        .filter(|origin| origin != "<url>")
        .take(MAX_ORIGINS)
        .collect();
    for origin in origins {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&origin);
    }
    out.push_str(" …");
    out
}

/// One of git's sign-in failures, rebuilt so nothing but fixed words and a URL origin is kept.
pub(super) fn sign_in_failure(text: &str) -> Option<String> {
    let text = text.trim_end();
    if let Some(c) = GIT_COULD_NOT_READ.captures(text) {
        return Some(format!(
            "fatal: could not read {} for '{}': {}",
            &c[1],
            url_origin(&c[2]),
            &c[3]
        ));
    }
    if let Some(c) = GIT_AUTH_FAILED.captures(text) {
        return Some(format!(
            "fatal: Authentication failed for '{}'",
            url_origin(&c[1])
        ));
    }
    GITHUB_SIGN_IN_FAILURE
        .is_match(text)
        .then(|| text.to_string())
}

/// The line as names are looked for in it: escapes decoded, lowercased (Unicode case folding),
/// only ASCII letters and digits kept, so separators, quotes and case cannot hide a name.
pub(super) fn detection_form(text: &str) -> String {
    let decoded = TEXT_ESCAPE.replace_all(text, |c: &Captures| {
        let hex = c
            .get(1)
            .or(c.get(2))
            .or(c.get(3))
            .map_or("", |m| m.as_str());
        u32::from_str_radix(hex, 16)
            .ok()
            .and_then(char::from_u32)
            .map_or_else(|| c[0].to_string(), String::from)
    });
    decoded
        .chars()
        .flat_map(char::to_lowercase)
        .filter(char::is_ascii_alphanumeric)
        .collect()
}

/// Whether text (a whole line or the start of one) names a credential key.
pub fn names_credential(text: &str) -> bool {
    let visible = INVISIBLE
        .replace_all(&ESCAPE_SEQUENCE.replace_all(text, ""), "")
        .into_owned();
    let form = detection_form(&visible);
    CREDENTIAL_WORDS.iter().any(|w| form.contains(w))
}

/// [`redact_log_text`] for one line of a log, carrying [`LineState`] across lines.
///
/// Complete escape sequences and invisible characters are dropped first, so none can split a name
/// or a value from the patterns; a line with an escape left over (incomplete or unknown) is
/// hidden with the rest. A line naming a credential ([`CREDENTIAL_WORDS`] in [`detection_form`]) is
/// hidden whole, with the rest, except git's own sign-in failures ([`sign_in_failure`]); so is a
/// command line passing a credential by a flag or variable that names none ([`shell_credential`]).
/// A line continued by a trailing backslash is judged joined to the next. A line too long to scan
/// hides the rest. Scope: output a person or a tool printed by accident; text
/// shaped on purpose to slip past (look-alike letters, say) is not, since the setup script is the
/// person's own code and runs with their access.
pub fn redact_log_line(text: &str, state: &mut LineState) -> String {
    if state.hidden {
        return if text.trim().is_empty() {
            String::new()
        } else {
            MASK.to_string()
        };
    }
    let visible = INVISIBLE
        .replace_all(&ESCAPE_SEQUENCE.replace_all(text, ""), "")
        .into_owned();
    let text: &str = &visible;
    if text.trim().is_empty() {
        return text.to_string();
    }
    // A leftover escape, or a line already masked whole by another redactor (a stream that
    // started hiding): hide the rest too.
    if text.contains('\x1b') || text.trim() == MASK {
        state.hidden = true;
        return MASK.to_string();
    }
    // A shell continuation (a trailing backslash) can split a credential's name, flag or value:
    // this line is judged joined to the one it continues.
    let joined = match state.continued.take() {
        Some(head) => format!("{head}{text}"),
        None => text.to_string(),
    };
    if let Some(head) = text.trim_end().strip_suffix('\\') {
        let head_len = joined.len() - (text.len() - head.len());
        if head_len > MAX_CONTINUED {
            // Too long to keep judging joined: hide the rest (fail closed).
            state.hidden = true;
            return MASK.to_string();
        }
        state.continued = Some(joined[..head_len].to_string());
    }
    let form = detection_form(text);
    // Git's sign-in failures are shown rebuilt (fixed words and the URL origin) whatever their
    // URL held, whether or not they name a credential.
    if let Some(rebuilt) = sign_in_failure(text) {
        if CREDENTIAL_WORDS.iter().any(|w| form.contains(w)) {
            state.hidden = true;
        }
        // The kept host still passes v1's patterns: a token-shaped host is masked like any token.
        return v1_pass(&rebuilt, &mut state.open_keys);
    }
    if GIT_COULD_NOT_READ_ANY.is_match(text) {
        // A form the rebuild does not know: nothing of it is kept.
        if CREDENTIAL_WORDS.iter().any(|w| form.contains(w)) {
            state.hidden = true;
        }
        return MASK.to_string();
    }
    let joined_form = detection_form(&joined);
    if CREDENTIAL_WORDS.iter().any(|w| joined_form.contains(w)) || shell_credential(&joined) {
        // Its value may be on this line in a shape the patterns miss, or go on over later lines.
        state.hidden = true;
        return MASK.to_string();
    }
    if text.len() > MAX_SCANNED {
        // The unscanned rest may open a key or a value that goes on over later lines.
        state.hidden = true;
    }
    v1_pass(&reduce_urls(text), &mut state.open_keys)
}

/// How much of a shell continuation is kept to judge the next line with.
pub(super) const MAX_CONTINUED: usize = 4_096;

/// A command line that passes a credential to a common tool in a way that names no credential
/// word: a password flag (`mysql -p...` and the other `mysql*` / `mariadb*` tools, `docker
/// login -p`, `redis-cli -a` or `--pass`), also quoted as xtrace prints it (`'-p...'`), a
/// credential variable without one (`MYSQL_PWD=`, `REDISCLI_AUTH=`), or an npm `_auth` setting,
/// scoped or not. Seen in setup output when a script echoes or traces (`set -x`) its commands.
pub(super) fn shell_credential(text: &str) -> bool {
    static SHELL_CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
        re(concat!(
            // xtrace quotes a whole word holding $, a space or !, so a flag may follow a quote.
            r#"(?i)\b(?:mysql[a-z]*|mariadb[a-z-]*)\b[^\r\n;|&]*[ \t]['"]?(?-i:-p)[ \t]*\S"#,
            r#"|\bdocker\b[^\r\n;|&]*\blogin\b[^\r\n;|&]*[ \t]['"]?(?-i:-p)[ \t=]*\S"#,
            r#"|\bredis-cli\b[^\r\n;|&]*[ \t]['"]?(?:(?-i:-a)['"]?[ \t]+|--pass(?:['"]?[ \t]+|=))\S"#,
            r"|\b(?:MYSQL_PWD|REDISCLI_AUTH)[ \t]*=",
            r#"|(?:^|[\s/:'"])_auth(?:token)?\b"#,
        ))
    });
    SHELL_CREDENTIAL.is_match(text)
}

/// v1's passes over one text, in v1's order; `open_keys` carries PEM blocks across lines.
pub(super) fn v1_pass(text: &str, open_keys: &mut Vec<String>) -> String {
    let cut = text.len() > MAX_SCANNED;
    let scanned = if cut {
        mask_unfinished(&text[..floor_boundary(text, MAX_SCANNED)])
    } else {
        text.to_string()
    };
    let mut current = mask_credential_fields(&redact_goat_credentials(&mask_private_keys(
        &redact_url_credentials(&scanned),
        open_keys,
    )));
    for (i, (pattern, replacement)) in REDACTIONS.iter().enumerate() {
        if i == 1 {
            current = JOSE_RUN
                .replace_all(&current, |c: &Captures| mask_jose_token(&c[0]))
                .into_owned();
        }
        current = pattern
            .replace_all(&current, replacement.as_str())
            .into_owned();
    }
    current = goat2_secret_redaction::redact_text_with_replacement(&current, MASK);
    let assigned = mask_assignments(&current);
    if assigned.len() <= MAX_STRING && !cut {
        assigned
    } else {
        format!(
            "{}…[cut from {} characters]",
            &assigned[..floor_boundary(&assigned, MAX_STRING.min(assigned.len()))],
            text.chars().count()
        )
    }
}
