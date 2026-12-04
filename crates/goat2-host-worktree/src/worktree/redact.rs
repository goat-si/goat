//! Credential redaction for preparation logs.
//!
//! Ported from v1 `apps/server/src/observability/LogTextRedaction.ts:1-443` (whole file), with
//! `packages/shared/src/urlCredentialRedaction.ts:3-7` and the variable-name pass of
//! `apps/server/src/mcp/goatCredentialRedaction.ts:1-45` (GOAT 2's `GOAT2_HOST_TOKEN` added).
//! Every pass is linear in the text, as v1's. One addition: v1's preparation log redacts each line
//! on its own (`preparationLog.ts:18-23`), so the body lines of a multi-line PEM key pass through;
//! [`redact_log_line`] carries the open-block state from line to line and hides them.

use std::sync::LazyLock;

use regex::{Captures, Regex};

pub const MASK: &str = "***";

const CREDENTIAL_KEY: &str = r"(?:(?:access|refresh|id|session|auth|bearer|csrf|xsrf|api|client)[_-]?)?token|(?:x[_-])?api[_-]?key|client[_-]?secret|secret|password|passwd|authorization|(?:set[_-]?)?cookie";

fn re(src: &str) -> Regex {
    Regex::new(src).expect("valid redaction regex")
}

static IS_CREDENTIAL_KEY: LazyLock<Regex> =
    LazyLock::new(|| re(&format!("(?i)^(?:{CREDENTIAL_KEY})$")));

struct FieldName {
    name: Regex,
    escaped: bool,
    decode: fn(&str) -> String,
}

fn json_string(body: &str) -> String {
    serde_json::from_str::<String>(&format!("\"{body}\"")).unwrap_or_else(|_| body.to_string())
}

fn decode_escaped(raw: &str) -> String {
    static UNESCAPE: LazyLock<Regex> = LazyLock::new(|| re(r#"\\(\\|")"#));
    json_string(&UNESCAPE.replace_all(raw, "$1"))
}

fn decode_single(raw: &str) -> String {
    json_string(&raw.replace("\\'", "'").replace('"', "\\\""))
}

static FIELD_NAMES: LazyLock<[FieldName; 3]> = LazyLock::new(|| {
    [
        FieldName {
            name: re(
                r#"\\"((?:\\\\(?:\\\\|\\"|[^\\"])|[^\\"]){1,128})\\"(?:\s|\\[nrt])*:(?:\s|\\[nrt])*"#,
            ),
            escaped: true,
            decode: decode_escaped,
        },
        FieldName {
            name: re(r#""((?:\\.|[^"\\]){1,128})"\s*:\s*"#),
            escaped: false,
            decode: json_string,
        },
        FieldName {
            name: re(r#"'((?:\\.|[^'\\]){1,128})'\s*:\s*"#),
            escaped: false,
            decode: decode_single,
        },
    ]
});

const ESCAPED_QUOTE: &[u8] = b"\\\"";
const ESCAPED_BACKSLASH: &[u8] = b"\\\\";

/// `valueEnd` (`LogTextRedaction.ts:62-108`): where the JSON value starting at `start` ends. A
/// value that never closes runs to the end of the text, so a cut value is hidden whole.
fn value_end(text: &str, start: usize, escaped: bool) -> usize {
    let b = text.as_bytes();
    let starts = |i: usize, pat: &[u8]| b.get(i..i + pat.len()) == Some(pat);
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut i = start;
    while i < b.len() {
        if let Some(q) = quote {
            if escaped {
                if starts(i, ESCAPED_BACKSLASH) {
                    let next = b.get(i + 2..i + 4);
                    i += if next == Some(ESCAPED_BACKSLASH) || next == Some(ESCAPED_QUOTE) {
                        4
                    } else {
                        3
                    };
                    continue;
                }
                if starts(i, ESCAPED_QUOTE) {
                    quote = None;
                    i += 2;
                    if depth == 0 {
                        return i.min(b.len());
                    }
                    continue;
                }
            } else if b[i] == b'\\' {
                i += 2;
                continue;
            } else if b[i] == q {
                quote = None;
                i += 1;
                if depth == 0 {
                    return i;
                }
                continue;
            }
            i += 1;
            continue;
        }
        let c = b[i];
        if escaped && starts(i, ESCAPED_QUOTE) {
            quote = Some(b'"');
            i += 2;
            continue;
        }
        if !escaped && (c == b'"' || c == b'\'') {
            quote = Some(c);
            i += 1;
            continue;
        }
        if c == b'[' || c == b'{' {
            depth += 1;
        } else if c == b']' || c == b'}' {
            if depth == 0 {
                return i;
            }
            depth -= 1;
            if depth == 0 {
                return i + 1;
            }
        } else if depth == 0 && (c == b',' || c == b'\\' || c.is_ascii_whitespace()) {
            return i;
        }
        i += 1;
    }
    b.len()
}

/// `maskCredentialFields` (`:111-128`).
fn mask_credential_fields(text: &str) -> String {
    let mut masked = text.to_string();
    for field in FIELD_NAMES.iter() {
        let mut out = String::new();
        let mut shown = 0usize;
        let mut pos = 0usize;
        while pos <= masked.len() {
            let Some(c) = field.name.captures_at(&masked, pos) else {
                break;
            };
            let m = c.get(0).unwrap();
            if m.start() < shown || !IS_CREDENTIAL_KEY.is_match(&(field.decode)(&c[1])) {
                pos = next_pos(&masked, m.end().max(m.start() + 1));
                continue;
            }
            let start = m.end();
            let end = value_end(&masked, start, field.escaped);
            out.push_str(&masked[shown..start]);
            out.push_str(MASK);
            shown = end;
            pos = next_pos(&masked, end.max(start).max(m.start() + 1));
        }
        out.push_str(&masked[shown..]);
        masked = out;
    }
    masked
}

/// The first char boundary at or after `i`.
fn next_pos(text: &str, mut i: usize) -> usize {
    while i < text.len() && !text.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// Node's lenient base64url decode: other characters are skipped.
fn b64url(part: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(part.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in part.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => continue,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

fn decoded(part: &str) -> String {
    String::from_utf8_lossy(&b64url(part)).into_owned()
}

fn opens_object(s: &str) -> bool {
    s.trim_start().starts_with('{')
}

/// `isJoseHeader` (`:131-141`).
fn is_jose_header(part: &str) -> bool {
    let d = decoded(part);
    opens_object(&d)
        && serde_json::from_str::<serde_json::Value>(&d)
            .is_ok_and(|v| v.as_object().is_some_and(|o| o.contains_key("alg")))
}

/// `mayStartObject` (`:148-156`).
fn may_start_object(part: &[u8], offset: usize) -> bool {
    let lead = part.get(offset).copied().unwrap_or(0);
    let next = part.get(offset + 1).copied().unwrap_or(0);
    match lead {
        b'e' => matches!(next, b'w'..=b'z' | b'0'..=b'9' | b'_' | b'-'),
        b'I' => matches!(next, b'A'..=b'P'),
        b'C' => matches!(next, b'Q'..=b'Z' | b'a'..=b'v'),
        b'D' => matches!(next, b'Q'..=b'Z' | b'a'..=b'f'),
        _ => false,
    }
}

const MAX_HEADER_CHECKS: usize = 8;

/// `headerOffset` (`:166-181`).
fn header_offset(part: &str, accepts: &dyn Fn(&str) -> bool) -> Option<usize> {
    let b = part.as_bytes();
    if b.len() < 8 {
        return None;
    }
    let mut first = None;
    let mut checks = 0;
    for offset in 0..=b.len() - 8 {
        if !may_start_object(b, offset) {
            continue;
        }
        let rest = &part[offset..];
        if !opens_object(&decoded(&rest[..rest.len().min(16)])) {
            continue;
        }
        first.get_or_insert(offset);
        checks += 1;
        if checks > MAX_HEADER_CHECKS {
            return first;
        }
        if accepts(rest) {
            return Some(with_leading_whitespace(part, offset));
        }
    }
    None
}

/// `withLeadingWhitespace` (`:184-192`).
fn with_leading_whitespace(part: &str, offset: usize) -> usize {
    let mut start = offset;
    while start >= 4 {
        let d = decoded(&part[start - 4..start]);
        if d.is_empty() || !d.chars().all(char::is_whitespace) {
            break;
        }
        start -= 4;
    }
    start
}

type Accepts = Box<dyn Fn(&str) -> bool>;

/// `maskFromHeader` (`:195-208`).
fn mask_from_header(
    parts: &[&str],
    accepts_at: &dyn Fn(usize) -> Option<Accepts>,
) -> Option<String> {
    for (index, part) in parts.iter().enumerate() {
        let Some(accepts) = accepts_at(index) else {
            continue;
        };
        if let Some(offset) = header_offset(part, &*accepts) {
            let mut head: Vec<String> = parts[..index].iter().map(|p| p.to_string()).collect();
            head.push(format!("{}{MASK}", &part[..offset]));
            return Some(head.join("."));
        }
    }
    None
}

fn run_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
}

/// `maskUnfinishedJose` (`:215-225`).
fn mask_unfinished_jose(text: &str) -> String {
    let b = text.as_bytes();
    let mut start = b.len();
    while start > 0 && (run_byte(b[start - 1]) || b[start - 1] == b'.') {
        start -= 1;
    }
    let parts: Vec<&str> = text[start..].split('.').collect();
    let last = parts.len() - 1;
    let masked = mask_from_header(&parts, &|index| {
        Some(if index == last {
            Box::new(|rest: &str| opens_object(&decoded(rest)) || is_jose_header(rest)) as Accepts
        } else {
            Box::new(is_jose_header) as Accepts
        })
    });
    match masked {
        Some(m) => format!("{}{m}", &text[..start]),
        None => text.to_string(),
    }
}

/// `maskUnfinishedUrl` (`:231-233`).
fn mask_unfinished_url(text: &str) -> String {
    static URL_TAIL: LazyLock<Regex> =
        LazyLock::new(|| re(r"(?i)([a-z][a-z0-9+.-]{0,31}://)[^/\r\n?#]*$"));
    URL_TAIL.replace(text, format!("${{1}}{MASK}")).into_owned()
}

/// `isJsonObject` (`:241-252`).
fn is_json_object(part: &str) -> bool {
    if part.len() < 2 || !may_start_object(part.as_bytes(), 0) {
        return false;
    }
    let d = decoded(part);
    if !d.trim_end().ends_with('}') {
        return false;
    }
    serde_json::from_str::<serde_json::Value>(&d).is_ok_and(|v| v.is_object())
}

/// `maskJoseToken` (`:259-268`).
fn mask_jose_token(run: &str) -> String {
    let parts: Vec<&str> = run.split('.').collect();
    let n = parts.len();
    if let Some(m) = mask_from_header(&parts, &|index| {
        (index + 2 < n).then(|| Box::new(is_jose_header) as Accepts)
    }) {
        return m;
    }
    for index in 0..n.saturating_sub(2) {
        if is_json_object(parts[index + 1]) {
            let mut head: Vec<&str> = parts[..index].to_vec();
            head.push(MASK);
            return head.join(".");
        }
    }
    run.to_string()
}

/// v1 `JOSE_RUN` without its lookbehind: matches are found leftmost and end where the run ends,
/// so a run never starts right after a run character.
static JOSE_RUN: LazyLock<Regex> = LazyLock::new(|| re(r"[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]*){2,}"));

static ASSIGNMENT: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"(?i)\b({CREDENTIAL_KEY})\s*[=:]\s*")));
static LONE_SCHEME_WORD: LazyLock<Regex> =
    LazyLock::new(|| re(r"^[A-Za-z][\w+.~-]*[ \t]*[\r\n]\s*"));

/// `maskAssignments` (`:283-311`).
fn mask_assignments(text: &str) -> String {
    let mut out = String::new();
    let mut shown = 0usize;
    let mut pos = 0usize;
    while pos <= text.len() {
        let Some(c) = ASSIGNMENT.captures_at(text, pos) else {
            break;
        };
        let m = c.get(0).unwrap();
        let start = m.end();
        if m.start() < shown || start >= text.len() {
            pos = next_pos(text, m.end().max(m.start() + 1));
            continue;
        }
        let lead = text.as_bytes()[start];
        let key = c[1].to_ascii_lowercase();
        let line_end = |b: u8| b == b'\r' || b == b'\n';
        let end = if lead == b'{' || lead == b'[' {
            value_end(text, start, false)
        } else if key == "authorization" {
            word_end(text, start + lone_scheme_length(text, start), line_end)
        } else if key == "cookie" {
            word_end(text, start, line_end)
        } else {
            word_end(text, start, |b| b.is_ascii_whitespace())
        };
        if end == start {
            pos = next_pos(text, m.end().max(m.start() + 1));
            continue;
        }
        out.push_str(&text[shown..start]);
        out.push_str(MASK);
        shown = end;
        pos = end;
    }
    out.push_str(&text[shown..]);
    out
}

fn lone_scheme_length(text: &str, start: usize) -> usize {
    match LONE_SCHEME_WORD.find(&text[start..]) {
        Some(m)
            if text[start + m.end()..]
                .chars()
                .next()
                .is_some_and(|c| !c.is_whitespace()) =>
        {
            m.end()
        }
        _ => 0,
    }
}

/// `wordEnd` (`:318-334`).
fn word_end(text: &str, start: usize, stop: impl Fn(u8) -> bool) -> usize {
    let b = text.as_bytes();
    let mut i = start;
    while i < b.len() {
        let c = b[i];
        if stop(c) {
            break;
        }
        if c == b'\\' {
            i += 2;
            continue;
        }
        if c == b'"' || c == b'\'' {
            i += 1;
            while i < b.len() && b[i] != c {
                i += if b[i] == b'\\' && c == b'"' { 2 } else { 1 };
            }
        }
        i += 1;
    }
    next_pos(text, i.min(b.len()))
}

/// Nested PEM openings tracked across lines before the log fails closed.
pub const MAX_OPEN_KEYS: usize = 16;
/// A block label no END marker carries.
const UNCLOSABLE: &str = "\u{0}unclosable";

static PRIVATE_KEY_MARKER: LazyLock<Regex> =
    LazyLock::new(|| re(r"-----(BEGIN|END) ((?:[A-Z0-9]{1,16} ){0,3}PRIVATE KEY(?: BLOCK)?)-----"));

/// `maskPrivateKeys` (`:345-365`), resumable: `open` holds the labels of blocks still open
/// from earlier lines; the text inside them is hidden.
/// The stack is bounded: past [`MAX_OPEN_KEYS`] nested openings it collapses to a label no END
/// marker matches, so the rest of the log stays hidden (fail closed) and memory stays bounded.
fn mask_private_keys(text: &str, open: &mut Vec<String>) -> String {
    let mut out = String::new();
    let mut shown: Option<usize> = open.is_empty().then_some(0);
    for c in PRIVATE_KEY_MARKER.captures_iter(text) {
        let whole = c.get(0).unwrap();
        let label = c[2].to_string();
        if &c[1] == "BEGIN" {
            if open.is_empty()
                && let Some(s) = shown
            {
                out.push_str(&text[s..whole.end()]);
                out.push_str(MASK);
                shown = None;
            }
            if open.len() >= MAX_OPEN_KEYS {
                open.clear();
                open.push(UNCLOSABLE.into());
            } else if open.last().map(String::as_str) != Some(UNCLOSABLE) {
                open.push(label);
            }
        } else if open.last() == Some(&label) {
            open.pop();
            if open.is_empty() {
                shown = Some(whole.start());
            }
        }
    }
    if let Some(s) = shown {
        out.push_str(&text[s..]);
    }
    out
}

static TOKEN_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    re(r"gh[pousr]_|github_pat_|[sr]k-|[sr]k_(?:live|test)_|AKIA|AIza|xox[a-z]-|xapp-")
});

/// Whether the text's last `-----BEGIN` is a header the text does not finish (no closing `-----`),
/// as when a line is cut inside it. A cut line answering true must fail closed.
pub fn has_unfinished_key_opening(text: &str) -> bool {
    const OPEN: &str = "-----BEGIN";
    match text.rfind(OPEN) {
        Some(i) => !text[i + OPEN.len()..].contains("-----"),
        None => false,
    }
}

/// `maskUnfinishedToken` (`:374-379`).
fn mask_unfinished_token(text: &str) -> String {
    let b = text.as_bytes();
    let mut start = b.len();
    while start > 0 && run_byte(b[start - 1]) {
        start -= 1;
    }
    match TOKEN_PREFIX.find(&text[start..]) {
        Some(m) => format!("{}{MASK}", &text[..start + m.start()]),
        None => text.to_string(),
    }
}

/// `maskUnfinished` (`:417-421`): a cut text with whatever credential the cut leaves unfinished
/// masked. Used wherever GOAT cuts a line before it is redacted.
pub fn mask_unfinished(cut: &str) -> String {
    let jose = mask_unfinished_jose(cut);
    let token = mask_unfinished_token(cut);
    mask_unfinished_url(if jose.len() <= token.len() {
        &jose
    } else {
        &token
    })
}

/// v1 `REDACTIONS` (`:381-412`) narrowed to patterns not already covered as broadly by
/// `goat2-secret-redaction::redact_text_with_replacement`: folded HTTP headers, URL userinfo,
/// case-insensitive/multiline `Bearer|Basic|token <12+>`, and narrow v1-only token prefixes
/// (`gh[pousr]_` 16–19 chars, `rk-`, `[sr]k_(live|test)_`, `xoxe.`/`xapp-`, `AIza`). Shared rules
/// (`github_pat_`, `gh[pousr]_` 20+, `sk-`, `xox[abprs]-`, `AKIA`, JWTs, CLI flags, Luhn cards,
/// query params, JSON pairs) run via `goat2_secret_redaction::redact_text_with_replacement`.
/// The JOSE pass runs between the first and second entry.
static REDACTIONS: LazyLock<Vec<(Regex, String)>> = LazyLock::new(|| {
    vec![
        (
            re(r"(?i)\b((?:set-)?cookie\s*:\s*)[^\r\n]+(?:(?:\r?\n|\r)[ \t][^\r\n]*)*"),
            format!("${{1}}{MASK}"),
        ),
        (
            re(r"(?i)([a-z][a-z0-9+.-]{0,31}://)[^/\r\n?#]*@"),
            format!("${{1}}{MASK}@"),
        ),
        (
            re(r"(?i)\b(authorization\s*:\s*)[^\r\n]+(?:(?:\r?\n|\r)[ \t][^\r\n]*)*"),
            format!("${{1}}{MASK}"),
        ),
        (re(r"\bgh[pousr]_[A-Za-z0-9]{16,19}\b"), MASK.into()),
        (re(r"\brk-[A-Za-z0-9_-]{16,}"), MASK.into()),
        (re(r"\b[sr]k_(?:live|test)_[A-Za-z0-9]{10,}"), MASK.into()),
        (
            re(r"\b(?:xoxe\.(?:xox[a-z]|xapp)|xox[c-oqtu-z]|xapp)-[A-Za-z0-9-]{10,}"),
            MASK.into(),
        ),
        (re(r"\bAIza[0-9A-Za-z_-]{35,}"), MASK.into()),
        (
            re(r"(?i)\b(Bearer|Basic|token)\s+[A-Za-z0-9._~+/=-]{12,}"),
            format!("${{1}} {MASK}"),
        ),
    ]
});

/// `redactUrlCredentials` (`urlCredentialRedaction.ts:3-7`).
fn redact_url_credentials(text: &str) -> String {
    static P: LazyLock<Regex> = LazyLock::new(|| re(r#"(^|[?&"\s])(wsTicket|dpop)=[^&#"\\\s]*"#));
    P.replace_all(text, "${1}${2}=<redacted>").into_owned()
}

/// The variable-name pass of `goatCredentialRedaction.ts:20-45`.
fn redact_goat_credentials(text: &str) -> String {
    static P: LazyLock<Regex> = LazyLock::new(|| {
        let names = [
            "GOAT_ACP_MCP_AUTHORIZATION",
            "GOAT_MCP_AUTHORIZATION",
            "GOAT_MCP_BEARER_TOKEN",
            "GOAT_CUA_LEASE_AUTHORIZATION",
            "T3CODE_ACP_MCP_AUTHORIZATION",
            "T3CODE_MCP_AUTHORIZATION",
            "T3CODE_MCP_BEARER_TOKEN",
            "T3CODE_CUA_LEASE_AUTHORIZATION",
            "GOAT2_HOST_TOKEN",
            "GOAT2_PASSKEY_BRIDGE_TOKEN",
        ]
        .join("|");
        re(&format!(
            r#"((?:{names})\\?["']?[ \t]{{0,8}}[=:][ \t]{{0,8}}\\?["']?(?:Bearer(?:\\?[ \t]){{1,8}})?)[^\s"'\\,;\x00]{{1,256}}"#
        ))
    });
    P.replace_all(text, "${1}[redacted]").into_owned()
}

const MAX_STRING: usize = 32_000;
const MAX_SCANNED: usize = 8 * MAX_STRING;

fn floor_boundary(text: &str, mut i: usize) -> usize {
    while !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// v1 `redactLogText` (`:424-443`): credentials replaced, then the text cut to a bound.
/// One text on its own; logs use [`redact_log_line`], which also hides what may go on over lines.
pub fn redact_log_text(text: &str) -> String {
    v1_pass(text, &mut Vec::new())
}

/// A bounded preview of untrusted setup script text, using the same fail-closed state as logs.
pub fn redact_preview(text: &str) -> String {
    let mut state = LineState::default();
    let mut preview = String::new();
    for (index, line) in text.split('\n').enumerate() {
        if index != 0 {
            preview.push('\n');
        }
        preview.push_str(&redact_log_line(line, &mut state));
        if preview.len() > MAX_STRING {
            preview.truncate(floor_boundary(&preview, MAX_STRING));
            preview.push_str("…[cut]");
            break;
        }
    }
    preview
}

/// Shell syntax permits credentials in arbitrary positions, so only exact, known-safe
/// commands may be copied into a persisted preview. Everything else stays opaque.
pub fn setup_command_preview(command: &str) -> &str {
    match command {
        "pnpm install"
        | "pnpm install --frozen-lockfile"
        | "npm install"
        | "npm ci"
        | "yarn install"
        | "yarn install --immutable"
        | "cargo fetch" => command,
        _ => "***",
    }
}

/// A setup script's name as the approval item, refusal and preparation log show it. Names come
/// from the project's `goat.json`, so they are untrusted: one that reads as a plain label is
/// shown (so a person sees which script asks for approval), anything else is hidden whole. Not
/// plain: an assignment (`=`), more than one line, an escape, longer than 200 bytes, a name that
/// names a credential (the shared secret-name vocabulary, the log's credential words, `auth`,
/// `pwd`), or text the log's line redaction would change (token shapes such as `glpat-`, a
/// password flag such as `redis-cli -a`).
pub fn setup_name_preview(name: &str) -> &str {
    static TOKEN_SHAPE: LazyLock<Regex> = LazyLock::new(|| re(r"\bglpat-[A-Za-z0-9_-]{10,}"));
    let form = detection_form(name);
    let plain = name.len() <= 200
        && !name.contains(['=', '\n', '\r', '\x1b'])
        && !name.chars().any(|c| c.is_control())
        && !goat2_secret_redaction::is_secret_name(&form)
        && !CREDENTIAL_WORDS
            .iter()
            .chain(&["auth", "pwd"])
            .any(|w| form.contains(w))
        && !TOKEN_SHAPE.is_match(name)
        && redact_preview(name) == name;
    if plain { name } else { MASK }
}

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
const CREDENTIAL_WORDS: [&str; 9] = [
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
static ESCAPE_SEQUENCE: LazyLock<Regex> =
    LazyLock::new(|| re(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)"));
/// Control and format characters (zero-width joiners and the like), tab and escape aside.
static INVISIBLE: LazyLock<Regex> = LazyLock::new(|| re(r"[\p{Cc}\p{Cf}--[\t\x1b]]"));
/// `\uXXXX`, `\xXX` and `%XX` escapes, decoded before names are looked for.
static TEXT_ESCAPE: LazyLock<Regex> =
    LazyLock::new(|| re(r"\\u([0-9A-Fa-f]{4})|\\x([0-9A-Fa-f]{2})|%([0-9A-Fa-f]{2})"));
/// Git's own sign-in failures name a password but are what explains the failure, so they are
/// shown: rebuilt from fixed text and the URL's scheme and host only (`sign_in_failure`).
static GIT_COULD_NOT_READ: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^fatal: could not read (Username|Password) for '([^']*)': (terminal prompts disabled|No such device or address|Device not configured)$",
    )
});
/// Any other form of git's could-not-read failure: masked whole.
static GIT_COULD_NOT_READ_ANY: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)could not read (?:Username|Password)\b"));
static GIT_AUTH_FAILED: LazyLock<Regex> =
    LazyLock::new(|| re(r"^fatal: Authentication failed for '([^']*)'$"));
static GITHUB_SIGN_IN_FAILURE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^remote: (?:Invalid username or password\.|Support for password authentication was removed on [A-Z][a-z]{2,8} \d{1,2}, \d{4}\.)$",
    )
});
/// A URL's scheme and authority (up to the first `/`, `?` or `#`).
static URL_AUTHORITY: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)^([a-z][a-z0-9+.-]{0,15}://)([^/?#]*)"));
/// A host (and port) as kept: letters, digits, dots and dashes only.
static URL_HOST: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Za-z0-9.-]{1,253}(?::\d{1,5})?$"));

/// A URL's scheme and host (and port): the authority ends at the first `/`, `?` or `#`, user
/// info (up to its last `@`) is dropped, and anything but a plain host is `<url>`.
fn url_origin(url: &str) -> String {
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
static ANY_URL: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(?i)\b[a-z][a-z0-9+.-]{0,15}://[^\s'"<>`]+"#));
/// What a URL line may keep of its start: git's tag and one of git's fixed phrases, each matched
/// whole from a fixed list, so no free text (an unlabelled value) can come along.
static KNOWN_START: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(fatal|error|warning|hint|remote): (unable to access|repository|Cloning into|Failed to connect to|Could not resolve host|could not read from remote repository|unable to update url base from redirection|the remote end hung up unexpectedly)?",
    )
});
/// How many URL origins a URL line keeps.
const MAX_ORIGINS: usize = 4;

/// A line naming a URL keeps only git's tag and fixed phrase it starts with, when it starts with
/// one from [`KNOWN_START`] (`fatal: unable to access`), the scheme and host of its first URLs
/// (those that are a plain host), and `…`. Whatever else it holds (free words, paths, queries,
/// user info, quoted or spaced values before, inside or after a URL) is dropped: such a line
/// cannot be split into what is safe and what is not, so it fails closed. Redacting the result
/// again can only drop more, never bring anything back.
fn reduce_urls(text: &str) -> String {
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
fn sign_in_failure(text: &str) -> Option<String> {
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
fn detection_form(text: &str) -> String {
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
const MAX_CONTINUED: usize = 4_096;

/// A command line that passes a credential to a common tool in a way that names no credential
/// word: a password flag (`mysql -p...` and the other `mysql*` / `mariadb*` tools, `docker
/// login -p`, `redis-cli -a` or `--pass`), also quoted as xtrace prints it (`'-p...'`), a
/// credential variable without one (`MYSQL_PWD=`, `REDISCLI_AUTH=`), or an npm `_auth` setting,
/// scoped or not. Seen in setup output when a script echoes or traces (`set -x`) its commands.
fn shell_credential(text: &str) -> bool {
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
fn v1_pass(text: &str, open_keys: &mut Vec<String>) -> String {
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

#[cfg(test)]
mod shared_ruleset_tests {
    use super::*;

    #[test]
    fn preview_keeps_safe_lines_and_hides_credentials_and_following_lines() {
        assert_eq!(
            redact_preview("echo start\necho done"),
            "echo start\necho done"
        );
        let masked = redact_preview("echo start\nPGPASSWORD=synthetic-value psql\necho done");
        assert!(masked == "echo start\n***\n***");
        assert!(redact_preview(&"x".repeat(MAX_STRING + 1)).len() < MAX_STRING + 32);
    }
    #[test]
    fn setup_name_preview_shows_plain_labels_and_hides_credentials_whole() {
        for name in [
            "Setup",
            "Setup Worktree",
            "Install deps (pnpm)",
            "Bootstrap: cargo fetch",
        ] {
            assert_eq!(setup_name_preview(name), name);
        }
        for (name, secret) in [
            ("Setup password=synthetic-name-5829", "synthetic-name-5829"),
            ("REDIS_AUTH=synthetic-redis-value", "synthetic-redis-value"),
            (
                "Setup glpat-abcdefghijklmnopqrst",
                "glpat-abcdefghijklmnopqrst",
            ),
            (
                "CREDENTIALS=synthetic-credential-value",
                "synthetic-credential-value",
            ),
            ("SESSION=synthetic-session-value", "synthetic-session-value"),
            (
                "Setup ghp_abcdefghijklmnopqrstuvwxyz0123456789",
                "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            ),
            ("Setup\nsynthetic-second-line", "synthetic-second-line"),
            ("mysql pwd synthetic-mysql-value", "synthetic-mysql-value"),
        ] {
            let shown = setup_name_preview(name);
            assert_eq!(shown, MASK, "{name:?} is hidden whole");
            assert!(!shown.contains(secret));
            // The preparation log line that carries it keeps it hidden too.
            let mut log = super::super::prep_log::PreparationLog::new();
            log.append(&format!("Running setup script \"{shown}\": ***"));
            assert!(!log.render().unwrap().contains(secret));
        }
        assert_eq!(setup_name_preview(&"x".repeat(201)), MASK);
    }

    #[test]
    fn setup_credentials_do_not_leak_in_preview_or_trace() {
        for (command, secret) in [
            (
                "docker login -u user -p example-docker-value registry.example",
                "example-docker-value",
            ),
            (
                "docker --context test login -p example-docker-value registry.example",
                "example-docker-value",
            ),
            (
                "redis-cli -h cache -a example-redis-value ping",
                "example-redis-value",
            ),
            (
                "mysql -u root -pexample-mysql-value db",
                "example-mysql-value",
            ),
            (
                "mariadb -u root -p example-maria-value db",
                "example-maria-value",
            ),
            ("MYSQL_PWD=example-mysql-value mysql", "example-mysql-value"),
            (
                "REDISCLI_AUTH=example-redis-value redis-cli ping",
                "example-redis-value",
            ),
            (
                "npm config set //registry.example/:_auth example-npm-value",
                "example-npm-value",
            ),
            (
                "echo //registry.example/:_auth=example-npm-value >> .npmrc",
                "example-npm-value",
            ),
        ] {
            // The approval preview stays opaque.
            assert_eq!(setup_command_preview(command), MASK);
            // An echoed or traced command is hidden, and so is what follows (its value may go
            // on over later lines), as for a line naming a credential.
            let mut state = LineState::default();
            let trace = redact_log_line(&format!("+ {command}"), &mut state);
            assert!(!trace.contains(secret), "{command:?}");
            assert_eq!(redact_log_line("ordinary output", &mut state), MASK);
            let mut log = super::super::prep_log::PreparationLog::new();
            log.append(&format!("+ {command}"));
            assert!(!log.render().unwrap().contains(secret));
            assert!(!redact_preview(&format!("echo start\n{command}")).contains(secret));
        }
        // Lookalikes that carry no credential stay readable.
        for line in [
            "mysql -P 3306 -u root db",
            "docker --context test ps",
            "redis-cli ping",
            "npm config set color always",
        ] {
            let mut state = LineState::default();
            assert_eq!(redact_log_line(line, &mut state), line);
        }
    }

    #[test]
    fn unquoted_trace_credential_fails_closed_across_lines() {
        for name in ["AWS_SECRET_ACCESS_KEY", "MYSQL_PWD", "REDISCLI_AUTH"] {
            let mut state = LineState::default();
            let mut log = super::super::prep_log::PreparationLog::new();
            for line in [
                format!("+ {name}=synthetic-first"),
                "synthetic-second".to_owned(),
                "ordinary output".to_owned(),
            ] {
                log.append(&redact_log_line(&line, &mut state));
            }
            let persisted = log.render().unwrap();
            assert!(!persisted.contains("synthetic-first"), "{name}");
            assert!(!persisted.contains("synthetic-second"), "{name}");
        }
    }

    #[test]
    fn a_credential_name_split_by_an_escaped_newline_is_hidden() {
        for lines in [
            ["+ PGPASS\\", "WORD=synthetic-split-value psql"],
            ["MYSQL_P\\", "WD=synthetic-split-value mysql"],
            [
                "docker login -u user \\",
                "-p synthetic-split-value registry",
            ],
        ] {
            let mut state = LineState::default();
            let shown: Vec<String> = lines
                .iter()
                .map(|line| redact_log_line(line, &mut state))
                .collect();
            assert!(
                !shown.iter().any(|l| l.contains("synthetic-split-value")),
                "{lines:?}"
            );
            assert_eq!(redact_log_line("ordinary output", &mut state), MASK);
        }
        // A continued line that names nothing keeps the following output readable.
        let mut state = LineState::default();
        assert_eq!(
            redact_log_line("cargo build \\", &mut state),
            "cargo build \\"
        );
        assert_eq!(redact_log_line("  --release", &mut state), "  --release");
        assert_eq!(
            redact_log_line("ordinary output", &mut state),
            "ordinary output"
        );
    }

    #[test]
    fn xtrace_quoted_and_other_password_flags_are_hidden() {
        // bash xtrace quotes a whole word that holds $, a space or !: the flag is inside the quote.
        for (line, secret) in [
            ("+ mysql -u root '-psynth$val' db", "synth$val"),
            ("+ mysql -u root \"-psynth val\" db", "synth val"),
            ("+ mysqldump -u root '-psynth!val' db", "synth!val"),
            (
                "+ mysqlsh -u root -psynth-mysqlsh-value",
                "synth-mysqlsh-value",
            ),
            (
                "+ mariadb -u root '-p synth-maria-value' db",
                "synth-maria-value",
            ),
            (
                "+ docker login -u user '-psynth$docker' registry",
                "synth$docker",
            ),
            (
                "+ redis-cli -h cache '-a' 'synth$redis' ping",
                "synth$redis",
            ),
            (
                "+ redis-cli -h cache --pass synth-redis-pass ping",
                "synth-redis-pass",
            ),
            (
                "+ redis-cli -h cache '--pass=synth$redis' ping",
                "synth$redis",
            ),
            ("+ npm config set _auth synth-npm-auth", "synth-npm-auth"),
            ("+ npm config set '_auth' 'synth$npm'", "synth$npm"),
        ] {
            let mut state = LineState::default();
            let shown = redact_log_line(line, &mut state);
            assert!(!shown.contains(secret), "{line:?}");
            assert_eq!(
                redact_log_line("synth-next-line", &mut state),
                MASK,
                "{line:?}"
            );
        }
        for line in [
            "+ mysql -u root -P 3306 db",
            "+ redis-cli -h cache --pipe",
            "+ npm config set authors-file x",
        ] {
            let mut state = LineState::default();
            assert_eq!(redact_log_line(line, &mut state), line);
        }
    }

    #[test]
    fn setup_name_preview_hides_names_the_log_would_hide() {
        for name in [
            "redis-cli -a synth-name-value ping",
            "docker login -u u -p synth-name-value",
            "mysql -psynth-name-value",
        ] {
            assert_eq!(setup_name_preview(name), MASK, "{name:?}");
        }
        assert_eq!(setup_name_preview("Setup Worktree"), "Setup Worktree");
    }

    #[test]
    fn setup_command_preview_only_shows_exact_safe_commands() {
        assert_eq!(setup_command_preview("pnpm install"), "pnpm install");
        assert_eq!(setup_command_preview("npm ci"), "npm ci");
        assert_eq!(setup_command_preview("pnpm install; echo arbitrary"), "***");
        assert_eq!(setup_command_preview("pnpm install\necho arbitrary"), "***");
    }

    #[test]
    fn shared_ruleset_patterns_redact_with_mask_and_are_idempotent() {
        let cases = [
            (
                "daemon --auth-token=secret123456 --pty-auth-token supersecret ok",
                "daemon --auth-token=*** --pty-auth-token *** ok",
            ),
            ("aws AKIAIOSFODNN7EXAMPLE ok", "aws *** ok"),
            ("key sk-abcdefghijklmnop ok", "key *** ok"),
            ("gh ghp_0123456789abcdefghij ok", "gh *** ok"),
            ("pat github_pat_0123456789abcdefghij ok", "pat *** ok"),
            ("card 4111-1111-1111-1111 ok", "card *** ok"),
            (
                "using Bearer abcdefgh12345678 and Basic dXNlcjpwYXNz now",
                "using Bearer *** and Basic *** now",
            ),
            (
                "invalid bearer abcdefghijklmnop1234 and BEARER abcdefghijklmnop1234",
                "invalid bearer *** and BEARER ***",
            ),
            ("Bearer\nabcdefghijklmnop1234 ok", "Bearer *** ok"),
            (
                "GOAT2_PASSKEY_BRIDGE_TOKEN=passkey_secret_987654 ok",
                "GOAT2_PASSKEY_BRIDGE_TOKEN=[redacted] ok",
            ),
            (
                "\"GOAT2_PASSKEY_BRIDGE_TOKEN\":\"Bearer passkey_secret_987654\"",
                "\"GOAT2_PASSKEY_BRIDGE_TOKEN\":\"***\"",
            ),
        ];
        for (input, expected) in cases {
            let once = redact_log_text(input);
            assert_eq!(once, expected, "input: {input}");
            let twice = redact_log_text(&once);
            assert_eq!(twice, once, "idempotent redact_log_text: {input}");
        }

        for line in [
            "aws AKIAIOSFODNN7EXAMPLE ok",
            "key sk-abcdefghijklmnop ok",
            "card 4111-1111-1111-1111 ok",
        ] {
            let once = redact_log_line(line, &mut LineState::default());
            let twice = redact_log_line(&once, &mut LineState::default());
            assert_eq!(once, twice, "idempotent redact_log_line: {line}");
        }
    }
}
