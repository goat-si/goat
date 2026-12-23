// Parity-Pair: packages/goat2-client/src/shared/secretText.ts
use super::redact_common::{
    MAX_REDACT_INPUT_BYTES, REDACTED_PLACEHOLDER, decode_json_key_escapes,
    has_unescaped_closing_quote, is_key_boundary_before, is_key_char, is_secret_variable,
    is_sensitive_key, is_strong_secret_key, is_word_boundary_before, next_char_len,
    scan_escaped_quoted_value_fail_closed, scan_json_container_fail_closed,
    scan_quoted_value_fail_closed, scan_token_end, skip_ascii_ws, truncate_utf8,
};
use super::url_redact::{redact_http_headers, redact_link_users, redact_urls_in_text};

const AUTH_SCHEMES: &[&str] = &["bearer", "dpop", "basic"];

const KNOWN_SECRET_PREFIXES: &[&str] = &[
    "github_pat_",
    "sk-proj-",
    "sk-ant-",
    "sk-",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "glpat-",
    "g2h_",
    "goat_mcp_",
    "pen1:",
    "xoxa-",
    "xoxb-",
    "xoxp-",
    "xoxr-",
    "xoxs-",
    "xapp-",
    "AKIA",
    "ASIA",
    "AIza",
    "gsk_",
    "xai-",
    "tskey-",
    "sk_live_",
    "rk_live_",
    "whsec_",
];

/// Prefixes that also start ordinary names (npm_config_registry), with the length a key has at least.
const LONG_SECRET_PREFIXES: &[&str] = &[
    "npm_", "hf_", "ya29.", "lin_api_", "sk_test_", "rk_test_", "SG.",
];
const LONG_SECRET_BODY: usize = 20;

/// Scrub all recognized secret classes from arbitrary diagnostic text deterministically in strict
/// linear time (`O(n)`), bounding oversized inputs fail-closed.
pub fn redact_text(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let bounded = if input.len() > MAX_REDACT_INPUT_BYTES {
        truncate_utf8(input, MAX_REDACT_INPUT_BYTES)
    } else {
        input.to_owned()
    };
    let step1 = redact_pem_private_keys(&bounded);
    let step2 = redact_http_headers(&step1);
    let step3 = redact_auth_schemes(&step2);
    let step4 = redact_link_users(&redact_urls_in_text(&step3));
    let step5 = redact_jwts(&step4);
    let step6 = redact_kv_secrets(&step5);
    redact_known_prefixes(&step6)
}

fn redact_pem_private_keys(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;

    while let Some(rel_start) = lower[pos..].find("-----begin ") {
        let start = pos + rel_start;
        let after_first_dashes = start + 5;
        let Some(second_dashes_rel) = lower[after_first_dashes..].find("-----") else {
            break;
        };
        let header_end = after_first_dashes + second_dashes_rel + 5;
        let header_slice = &lower[start..header_end];
        if !header_slice.contains("private key") {
            out.push_str(&input[pos..header_end]);
            pos = header_end;
            continue;
        }
        out.push_str(&input[pos..start]);
        out.push_str(REDACTED_PLACEHOLDER);

        if let Some(end_rel) = lower[header_end..].find("-----end ") {
            let end_begin = header_end + end_rel;
            let search_from = end_begin + 9;
            if let Some(close_rel) = lower[search_from..].find("-----") {
                pos = search_from + close_rel + 5;
                continue;
            }
        }
        pos = bytes.len();
        break;
    }

    if pos < input.len() {
        out.push_str(&input[pos..]);
    }
    out
}

fn redact_auth_schemes(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;

    while pos < bytes.len() {
        let mut matched = None;
        if is_word_boundary_before(bytes, pos) {
            for scheme in AUTH_SCHEMES {
                if lower_bytes[pos..].starts_with(scheme.as_bytes())
                    && pos + scheme.len() < bytes.len()
                    && bytes[pos + scheme.len()].is_ascii_whitespace()
                {
                    matched = Some(scheme.len());
                    break;
                }
            }
        }
        if let Some(scheme_len) = matched {
            let val_start = skip_ascii_ws(bytes, pos + scheme_len);
            let val_end = scan_token_end(bytes, val_start);
            if val_end > val_start {
                out.push_str(&input[pos..val_start]);
                out.push_str(REDACTED_PLACEHOLDER);
                pos = val_end;
                continue;
            }
        }
        let ch = next_char_len(input, pos);
        out.push_str(&input[pos..pos + ch]);
        pos += ch;
    }
    out
}

/// Strictly linear single-pass JWT scanner: scans each maximal run of JWT characters
/// (`[A-Za-z0-9_.-]+`) once, excluding trailing sentence periods from the candidate before
/// classification so `<jwt>.` redacts cleanly to `[REDACTED].`.
pub(super) fn redact_jwts_counted(input: &str) -> (String, usize) {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;
    let mut steps = 0usize;

    while pos < bytes.len() {
        if is_jwt_char(bytes[pos]) {
            let run_start = pos;
            while pos < bytes.len() && is_jwt_char(bytes[pos]) {
                pos += 1;
                steps += 1;
            }
            let mut trim_end = pos;
            while trim_end > run_start && bytes[trim_end - 1] == b'.' {
                trim_end -= 1;
                steps += 1;
            }
            let token = &bytes[run_start..trim_end];
            steps += token.len();
            if is_compact_jwt(token) {
                out.push_str(REDACTED_PLACEHOLDER);
                out.push_str(&input[trim_end..pos]);
            } else {
                out.push_str(&input[run_start..pos]);
            }
            continue;
        }
        let ch = next_char_len(input, pos);
        out.push_str(&input[pos..pos + ch]);
        pos += ch;
        steps += 1;
    }
    (out, steps)
}

fn redact_jwts(input: &str) -> String {
    redact_jwts_counted(input).0
}

fn is_jwt_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')
}

fn is_compact_jwt(token: &[u8]) -> bool {
    if !token.starts_with(b"eyJ") {
        return false;
    }
    let mut parts = 0usize;
    let mut part_len = 0usize;
    for &b in token {
        if b == b'.' {
            if part_len < 4 || parts >= 2 {
                return false;
            }
            parts += 1;
            part_len = 0;
        } else {
            part_len += 1;
        }
    }
    parts == 2 && part_len >= 4
}

pub(super) fn redact_kv_secrets_counted(input: &str) -> (String, usize) {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;
    let mut steps = 0usize;

    while pos < bytes.len() {
        if bytes[pos] == b'"' {
            let quote_end = scan_quoted_value_fail_closed(bytes, pos);
            steps += quote_end.saturating_sub(pos);
            if let Some((prefix_end, val_end, quote_char)) =
                match_quoted_kv(input, bytes, pos, quote_end)
            {
                out.push_str(&input[pos..prefix_end]);
                write_redacted_kv(&mut out, quote_char);
                steps += val_end.saturating_sub(quote_end);
                pos = val_end;
                continue;
            }
            // Non-sensitive quoted string (e.g. `{"message":"retry with password=CANARY"}`):
            // scan its interior linearly for unquoted key-value secrets without rescanning quotes.
            let has_closing = has_unescaped_closing_quote(bytes, pos, quote_end);
            let inner_end = if has_closing {
                quote_end - 1
            } else {
                quote_end
            };
            // A stray quote (24" monitor, password="x") pairs with the one that opens a value or a secret name: step
            // over it.
            let opens_secret = |quote: usize| {
                let end = scan_quoted_value_fail_closed(bytes, quote);
                match_quoted_kv(input, bytes, quote, end).is_some()
            };
            if has_closing
                && (ends_with_secret_key(&input[pos + 1..inner_end]) || opens_secret(inner_end))
            {
                out.push('"');
                pos += 1;
                continue;
            }
            out.push('"');
            let (scrubbed_inner, inner_steps) =
                redact_unquoted_kv_in_slice(&input[pos + 1..inner_end]);
            steps += inner_steps;
            out.push_str(&scrubbed_inner);
            if has_closing {
                out.push('"');
            }
            pos = quote_end;
            continue;
        }

        if is_key_char(bytes[pos]) && is_key_boundary_before(bytes, pos) {
            let mut key_end = pos;
            while key_end < bytes.len() && is_key_char(bytes[key_end]) {
                key_end += 1;
                steps += 1;
            }
            if let Some((prefix_end, val_end, quote_char)) =
                match_unquoted_kv(input, bytes, pos, key_end)
            {
                out.push_str(&input[pos..prefix_end]);
                write_redacted_kv(&mut out, quote_char);
                steps += val_end.saturating_sub(key_end);
                pos = val_end;
                continue;
            }
            out.push_str(&input[pos..key_end]);
            pos = key_end;
            continue;
        }

        let ch = next_char_len(input, pos);
        out.push_str(&input[pos..pos + ch]);
        pos += ch;
        steps += 1;
    }
    (out, steps)
}

/// Strictly single-pass unquoted KV scanner used inside non-sensitive quoted log/JSON strings.
fn redact_unquoted_kv_in_slice(slice: &str) -> (String, usize) {
    let bytes = slice.as_bytes();
    let mut out = String::with_capacity(slice.len());
    let mut pos = 0;
    let mut steps = 0usize;

    while pos < bytes.len() {
        if is_key_char(bytes[pos]) && is_key_boundary_before(bytes, pos) {
            let mut key_end = pos;
            while key_end < bytes.len() && is_key_char(bytes[key_end]) {
                key_end += 1;
                steps += 1;
            }
            if let Some((prefix_end, val_end, quote_char)) =
                match_unquoted_kv(slice, bytes, pos, key_end)
            {
                out.push_str(&slice[pos..prefix_end]);
                write_redacted_kv(&mut out, quote_char);
                steps += val_end.saturating_sub(key_end);
                pos = val_end;
                continue;
            }
            out.push_str(&slice[pos..key_end]);
            pos = key_end;
            continue;
        }
        let ch = next_char_len(slice, pos);
        out.push_str(&slice[pos..pos + ch]);
        pos += ch;
        steps += 1;
    }
    (out, steps)
}

fn redact_kv_secrets(input: &str) -> String {
    redact_kv_secrets_counted(input).0
}

enum KvRedactionFormat {
    Unquoted,
    Quoted(u8),
    EscapedDoubleQuoted,
}

fn write_redacted_kv(out: &mut String, format: KvRedactionFormat) {
    match format {
        KvRedactionFormat::Unquoted => out.push_str(REDACTED_PLACEHOLDER),
        KvRedactionFormat::Quoted(q) => {
            out.push(q as char);
            out.push_str(REDACTED_PLACEHOLDER);
            out.push(q as char);
        }
        KvRedactionFormat::EscapedDoubleQuoted => {
            out.push_str("\\\"");
            out.push_str(REDACTED_PLACEHOLDER);
            out.push_str("\\\"");
        }
    }
}

fn match_quoted_kv(
    input: &str,
    bytes: &[u8],
    quote_start: usize,
    quote_end: usize,
) -> Option<(usize, usize, KvRedactionFormat)> {
    if quote_end <= quote_start + 2 || bytes[quote_end - 1] != b'"' {
        return None;
    }
    let raw_key = &input[quote_start + 1..quote_end - 1];
    let decoded_key = decode_json_key_escapes(raw_key);
    if !is_sensitive_key(raw_key) && !is_sensitive_key(&decoded_key) {
        return None;
    }
    let sep_pos = skip_ascii_ws(bytes, quote_end);
    if sep_pos >= bytes.len() || !matches!(bytes[sep_pos], b':' | b'=') {
        return None;
    }
    let val_start = skip_ascii_ws(bytes, sep_pos + 1);
    if val_start >= bytes.len() {
        return None;
    }
    match bytes[val_start] {
        b'"' | b'\'' => {
            let q = bytes[val_start];
            let val_end = scan_quoted_value_fail_closed(bytes, val_start);
            Some((val_start, val_end, KvRedactionFormat::Quoted(q)))
        }
        b'[' | b'{' => {
            let val_end = scan_json_container_fail_closed(bytes, val_start);
            Some((val_start, val_end, KvRedactionFormat::Quoted(b'"')))
        }
        _ => {
            let val_end = scan_token_end(bytes, val_start);
            if val_end > val_start {
                let raw_val = &input[val_start..val_end];
                if !matches!(raw_val, "null" | "true" | "false") {
                    return Some((val_start, val_end, KvRedactionFormat::Quoted(b'"')));
                }
            }
            None
        }
    }
}

fn ends_with_secret_key(text: &str) -> bool {
    let text = text.trim_end();
    let Some(before) = text.strip_suffix(['=', ':']) else {
        return false;
    };
    let before = before.trim_end().trim_end_matches(['\'', '`', '*']);
    let key = before.trim_end_matches(|c: char| c.is_ascii() && is_key_char(c as u8));
    let key = &before[key.len()..];
    is_sensitive_key(key) || is_secret_variable(key)
}

fn match_unquoted_kv(
    input: &str,
    bytes: &[u8],
    key_start: usize,
    key_end: usize,
) -> Option<(usize, usize, KvRedactionFormat)> {
    let key = &input[key_start..key_end];
    if !is_sensitive_key(key) && !is_secret_variable(key) {
        return None;
    }
    // Quotes and Markdown around the key: 'password': x, **password**: x, **password:** x.
    let skip = |mut at: usize, marks: &[u8]| {
        while at < bytes.len() && marks.contains(&bytes[at]) {
            at += 1;
        }
        at
    };
    let sep_pos = skip_ascii_ws(bytes, skip(key_end, b"'`*"));
    let val_start = match *bytes.get(sep_pos)? {
        b'=' => skip_ascii_ws(bytes, skip(sep_pos + 1, b"*")),
        b':' => {
            let after = skip(sep_pos + 1, b"*");
            let is_quoted = bytes[key_end] == b'\'';
            if !bytes.get(after)?.is_ascii_whitespace() && !is_quoted && !is_strong_secret_key(key)
            {
                return None;
            }
            skip_ascii_ws(bytes, after)
        }
        // --password x
        next if key.starts_with("--") && sep_pos > key_end && next != b'-' => sep_pos,
        _ => return None,
    };
    if val_start >= bytes.len() {
        return None;
    }
    if bytes[val_start] == b'\\' && val_start + 1 < bytes.len() && bytes[val_start + 1] == b'"' {
        let val_end = scan_escaped_quoted_value_fail_closed(bytes, val_start);
        return Some((val_start, val_end, KvRedactionFormat::EscapedDoubleQuoted));
    }
    match bytes[val_start] {
        b'"' | b'\'' => {
            let q = bytes[val_start];
            let val_end = scan_quoted_value_fail_closed(bytes, val_start);
            Some((val_start, val_end, KvRedactionFormat::Quoted(q)))
        }
        b'[' | b'{' => {
            let val_end = scan_json_container_fail_closed(bytes, val_start);
            Some((val_start, val_end, KvRedactionFormat::Unquoted))
        }
        _ => {
            let val_end = scan_token_end(bytes, val_start);
            if val_end > val_start {
                Some((val_start, val_end, KvRedactionFormat::Unquoted))
            } else {
                None
            }
        }
    }
}

fn redact_known_prefixes(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;

    while pos < bytes.len() {
        let mut matched = false;
        if is_word_boundary_before(bytes, pos) {
            for prefix in KNOWN_SECRET_PREFIXES {
                if bytes[pos..].starts_with(prefix.as_bytes()) {
                    let end = scan_token_end(bytes, pos);
                    if end >= pos + prefix.len() + 6 {
                        out.push_str(REDACTED_PLACEHOLDER);
                        pos = end;
                        matched = true;
                        break;
                    }
                }
            }
            for prefix in LONG_SECRET_PREFIXES {
                if !matched && bytes[pos..].starts_with(prefix.as_bytes()) {
                    let end = scan_token_end(bytes, pos);
                    if end >= pos + prefix.len() + LONG_SECRET_BODY {
                        out.push_str(REDACTED_PLACEHOLDER);
                        pos = end;
                        matched = true;
                    }
                }
            }
        }
        if matched {
            continue;
        }
        let ch = next_char_len(input, pos);
        out.push_str(&input[pos..pos + ch]);
        pos += ch;
    }
    out
}
