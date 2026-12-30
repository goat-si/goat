//! Secret collection, redaction, stderr URL/device-code parsing, and error formatting for ACP
//! sign-in flows.

use serde_json::Value;

/// Shorter instance or inherited values are not replaced: they are not plausibly secret, and
/// replacing `openai` or `1` would blank ordinary words of a message. Values the person typed
/// into secret fields are replaced whatever their length.
pub const MIN_REDACTED_CHARS: usize = 8;

/// Values the agent could echo back. `plausible`: the instance's variables and inherited
/// values that look secret, replaced from [MIN_REDACTED_CHARS] characters on. `given`: values
/// the person typed into secret fields, replaced whatever their length.
#[derive(Default, Clone)]
pub(super) struct Secrets {
    plausible: Vec<String>,
    given: Vec<String>,
    /// User names and passwords of the URLs among `plausible` and `given`.
    user_info: Vec<String>,
}

impl Secrets {
    /// The values to replace, longest first, each once. A value that is a URL with user info
    /// also gives its password and user name (as written and percent-decoded) as plausible
    /// values: an agent may print the credential without the rest of the URL.
    pub(super) fn values(&self) -> Vec<&str> {
        let mut values: Vec<&str> = self
            .plausible
            .iter()
            .chain(&self.user_info)
            .filter(|s| s.chars().count() >= MIN_REDACTED_CHARS)
            .chain(self.given.iter().filter(|s| !s.is_empty()))
            .map(String::as_str)
            .collect();
        values.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        values.dedup();
        values
    }

    /// Add plausible values, with the user info of the ones that are URLs.
    pub(super) fn add_plausible(&mut self, values: impl IntoIterator<Item = String>) {
        for value in values {
            self.add_user_info(&value);
            self.plausible.push(value);
        }
    }

    /// Add values the person gave, with the user info of the ones that are URLs.
    pub(super) fn add_given(&mut self, values: impl IntoIterator<Item = String>) {
        for value in values {
            self.add_user_info(&value);
            self.given.push(value);
        }
    }

    fn add_user_info(&mut self, value: &str) {
        if let Ok(url) = reqwest::Url::parse(value) {
            let parts = [Some(url.username()), url.password()];
            for part in parts.into_iter().flatten().filter(|p| !p.is_empty()) {
                self.user_info.push(part.to_owned());
                self.user_info.push(percent_decode(part));
            }
        }
    }

    /// True when `text`, as it is or percent-decoded, holds one of the values.
    pub(super) fn found_in(&self, text: &str) -> bool {
        let decoded = percent_decode(text);
        self.values()
            .iter()
            .any(|v| text.contains(v) || decoded.contains(v))
    }
}

/// `text` with every secret ([Secrets::values]) replaced in each of its [echo_forms], the longest
/// values first, so a value inside another leaves no fragment of the longer one.
pub(super) fn redact(mut text: String, secrets: &Secrets) -> String {
    for value in secrets.values() {
        for form in echo_forms(value) {
            text = text.replace(form.as_str(), "<redacted>");
        }
    }
    text
}

/// The first https URL on a stderr line, when it is a usable sign-in URL (v1
/// `normalizeAcpRegistryWebUrl`, [crate::probe::registry::normalize_web_url], with a host);
/// plain http and malformed links are ignored.
pub(crate) fn stderr_sign_in_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let raw = line[start..]
        .split(|c: char| c.is_whitespace() || c.is_control() || "\"'<>`".contains(c))
        .next()?
        .trim_end_matches(|c: char| ".,;:)]}!".contains(c));
    let url = crate::probe::registry::normalize_web_url(raw)?;
    let parsed = reqwest::Url::parse(&url).ok()?;
    // A link with user info carries a credential, never a sign-in page (fix round 3).
    (parsed.scheme() == "https"
        && parsed.host_str().is_some_and(|h| !h.is_empty())
        && parsed.username().is_empty()
        && parsed.password().is_none())
    .then_some(url)
}

/// Words that make a stderr line read as a sign-in prompt (Cline prints `[acp/auth] <link>`).
const SIGN_IN_WORDS: &[&str] = &[
    "[acp/auth]",
    "login",
    "log in",
    "sign in",
    "sign-in",
    "signin",
    "device",
    "user_code",
    "verification",
    "authorize",
    "authenticate",
];

/// True when the line, links left out, reads as a sign-in prompt: a link an agent prints for
/// another reason ("using base url https://...") is not a sign-in page.
pub(super) fn sign_in_prompt(line: &str) -> bool {
    let words = line
        .split_whitespace()
        .filter(|w| !w.contains("://"))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    SIGN_IN_WORDS.iter().any(|w| words.contains(w))
}

/// Names whose values are kept as secrets when the agent inherits them.
const SECRET_NAME_PARTS: &[&str] = &["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL"];

/// The values of an agent's environment that look secret: a name containing KEY, TOKEN,
/// SECRET, PASSWORD or CREDENTIAL (any case), or a URL with user info.
pub(super) fn inherited_secrets(vars: impl IntoIterator<Item = (String, String)>) -> Vec<String> {
    vars.into_iter()
        .filter(|(name, value)| {
            let upper = name.to_ascii_uppercase();
            SECRET_NAME_PARTS.iter().any(|p| upper.contains(p))
                || reqwest::Url::parse(value)
                    .is_ok_and(|u| !u.username().is_empty() || u.password().is_some())
        })
        .map(|(_, value)| value)
        .collect()
}

/// Percent-decoding of `text` (`%XX` sequences; anything else kept), lossy for non-UTF-8.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Percent-encoding of `value`, every byte outside `keep` and ASCII letters and digits as
/// `%XX` (upper- or lower-case hex).
fn percent_encode(value: &str, keep: &str, upper: bool) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || keep.as_bytes().contains(&b) {
            out.push(b as char);
        } else if upper {
            out.push_str(&format!("%{b:02X}"));
        } else {
            out.push_str(&format!("%{b:02x}"));
        }
    }
    out
}

/// The forms an agent may echo a value in: as it is, percent-encoded (RFC 3986 unreserved
/// kept, and JavaScript `encodeURIComponent`'s set, upper- and lower-case hex) and
/// JSON-escaped.
fn echo_forms(value: &str) -> Vec<String> {
    let mut forms = vec![value.to_owned()];
    for keep in ["-._~", "-_.!~*'()"] {
        for upper in [true, false] {
            forms.push(percent_encode(value, keep, upper));
        }
    }
    if let Ok(json) = serde_json::to_string(value) {
        forms.push(json[1..json.len() - 1].to_owned());
    }
    forms.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    forms.dedup();
    forms
}

/// A device code on a stderr line without a link, as Cline prints it (`Enter this code in your
/// browser: HFDJ-KZGB`): the word after the last colon of a line that asks to enter a code
/// ("enter" before "code"), made of upper-case letters and digits in groups joined by `-`, 4 to
/// 32 characters. Error codes (`error code: E-500`) are not prompts.
pub(crate) fn device_code(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    let prompt = lower
        .find("enter")
        .is_some_and(|at| lower[at..].contains("code"));
    if line.contains("://") || !prompt {
        return None;
    }
    let (_, rest) = line.rsplit_once(':')?;
    let token = rest
        .split_whitespace()
        .next()?
        .trim_end_matches(|c: char| ".,;!".contains(c));
    let groups: Vec<&str> = token.split('-').collect();
    let ok = (4..=32).contains(&token.len())
        && groups.len() >= 2
        && groups.iter().all(|g| {
            !g.is_empty()
                && g.chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        });
    ok.then(|| token.to_owned())
}

/// A failed ACP request as text for [failure_detail]: its message, then the agent's own detail
/// from `error.data` (`details`, else `message`, else `data` itself when it is a string)
/// when it adds something (GOAT 2 addition: v1 used the message only, so Qwen Code's "Internal
/// error" hid its reason).
pub fn error_text(message: &str, data: Option<&Value>) -> String {
    let message = message.trim();
    let detail = data.and_then(|data| {
        data.get("details")
            .and_then(Value::as_str)
            .or_else(|| data.get("message").and_then(Value::as_str))
            .or_else(|| data.as_str())
    });
    match detail
        .map(str::trim)
        .filter(|d| !d.is_empty() && !message.contains(d))
    {
        None => message.to_owned(),
        Some(detail) if message.is_empty() => detail.to_owned(),
        Some(detail) => {
            let sep = if message.ends_with(['.', ':']) {
                " "
            } else {
                ": "
            };
            format!("{message}{sep}{detail}")
        }
    }
}

/// v1 `formatFailureDetail` (auth.ts:32-40): the agent's own error message after the detail,
/// trimmed and cut at 500 characters.
pub fn failure_detail(detail: &str, message: Option<&str>) -> String {
    let Some(message) = message.map(str::trim).filter(|m| !m.is_empty()) else {
        return detail.to_owned();
    };
    let message = if message.chars().count() > 500 {
        format!(
            "{}…",
            message.chars().take(500).collect::<String>().trim_end()
        )
    } else {
        message.to_owned()
    };
    let base = detail.trim_end();
    let sep = if base.ends_with('.') { " " } else { ". " };
    format!("{base}{sep}{message}")
}
