use super::url_redact::{redact_http_headers, redact_urls_in_text};

/// Replacement marker substituted for all redacted secret values.
pub const REDACTED_PLACEHOLDER: &str = "[REDACTED]";

const SENSITIVE_KEY_EXACT: &[&str] = &[
    "auth",
    "authorization",
    "cookie",
    "set-cookie",
    "set_cookie",
    "dpop",
    "jwt",
    "key",
    "pass",
    "passwd",
    "password",
    "pen",
    "code",
    "handoff",
    "handoff_code",
    "secret",
    "session",
    "sig",
    "signature",
    "token",
    "credential",
    "credentials",
];

const SENSITIVE_KEY_SUBSTRINGS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "apikey",
    "api_key",
    "api-key",
    "authorization",
    "cookie",
    "dpop",
    "private_key",
    "private-key",
    "privatekey",
    "credential",
    "handoff",
    "room_key",
    "room-key",
    "pen_key",
    "pen_invite",
    "session_id",
    "session-id",
    "jwt",
];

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
    "g2h_",
    "pen1:",
    "xoxb-",
    "xoxp-",
    "AKIA",
];

/// Returns `true` if a structured field name, query key, or JSON property name is secret-bearing.
pub fn is_sensitive_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if SENSITIVE_KEY_EXACT.contains(&lower.as_str()) {
        return true;
    }
    SENSITIVE_KEY_SUBSTRINGS
        .iter()
        .any(|needle| lower.contains(needle))
}

/// Scrub all recognized secret classes from arbitrary diagnostic text deterministically.
pub fn redact_text(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let step1 = redact_pem_private_keys(input);
    let step2 = redact_http_headers(&step1);
    let step3 = redact_auth_schemes(&step2);
    let step4 = redact_urls_in_text(&step3);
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
        let Some(header_end_rel) = lower[start..].find("-----") else {
            break;
        };
        let after_first_dashes = start + header_end_rel + 5;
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
        // Truncated/unclosed PEM private key block: redact through the rest of the input.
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
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;

    while pos < bytes.len() {
        let mut matched = None;
        for scheme in AUTH_SCHEMES {
            if lower[pos..].starts_with(scheme)
                && is_word_boundary_before(bytes, pos)
                && pos + scheme.len() < bytes.len()
                && bytes[pos + scheme.len()].is_ascii_whitespace()
            {
                matched = Some(scheme.len());
                break;
            }
        }
        if let Some(scheme_len) = matched {
            let mut val_start = pos + scheme_len;
            while val_start < bytes.len() && bytes[val_start] == b' ' {
                val_start += 1;
            }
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

fn redact_jwts(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;

    while pos < bytes.len() {
        if input[pos..].starts_with("eyJ")
            && is_word_boundary_before(bytes, pos)
            && let Some(end) = match_jwt_end(bytes, pos)
        {
            out.push_str(REDACTED_PLACEHOLDER);
            pos = end;
            continue;
        }
        let ch = next_char_len(input, pos);
        out.push_str(&input[pos..pos + ch]);
        pos += ch;
    }
    out
}

fn match_jwt_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut idx = start;
    let mut parts = 0usize;
    let mut part_len = 0usize;
    while idx < bytes.len() {
        let b = bytes[idx];
        if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' {
            part_len += 1;
            idx += 1;
        } else if b == b'.' && parts < 2 && part_len >= 4 {
            parts += 1;
            part_len = 0;
            idx += 1;
        } else {
            break;
        }
    }
    if parts == 2 && part_len >= 4 {
        Some(idx)
    } else {
        None
    }
}

fn redact_kv_secrets(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;

    while pos < bytes.len() {
        if let Some((prefix_end, val_end, quoted)) = match_sensitive_kv(input, bytes, pos) {
            out.push_str(&input[pos..prefix_end]);
            if quoted {
                out.push('"');
                out.push_str(REDACTED_PLACEHOLDER);
                out.push('"');
            } else {
                out.push_str(REDACTED_PLACEHOLDER);
            }
            pos = val_end;
            continue;
        }
        let ch = next_char_len(input, pos);
        out.push_str(&input[pos..pos + ch]);
        pos += ch;
    }
    out
}

fn match_sensitive_kv(input: &str, bytes: &[u8], pos: usize) -> Option<(usize, usize, bool)> {
    // Match `"key": "val"`, `key=val`, `key="val"`, or `key: val` / `key: "val"`.
    if bytes[pos] == b'"' {
        let key_start = pos + 1;
        let mut key_end = key_start;
        while key_end < bytes.len() && is_key_char(bytes[key_end]) {
            key_end += 1;
        }
        if key_end == key_start || key_end >= bytes.len() || bytes[key_end] != b'"' {
            return None;
        }
        let key = &input[key_start..key_end];
        if !is_sensitive_key(key) {
            return None;
        }
        let mut cur = key_end + 1;
        while cur < bytes.len() && bytes[cur] == b' ' {
            cur += 1;
        }
        if cur >= bytes.len() || bytes[cur] != b':' {
            return None;
        }
        cur += 1;
        while cur < bytes.len() && bytes[cur] == b' ' {
            cur += 1;
        }
        if cur < bytes.len() && bytes[cur] == b'"' {
            let val_end = scan_json_string_end(bytes, cur)?;
            return Some((cur, val_end, true));
        }
        return None;
    }

    if is_key_char(bytes[pos]) && is_word_boundary_before(bytes, pos) {
        let mut key_end = pos;
        while key_end < bytes.len() && is_key_char(bytes[key_end]) {
            key_end += 1;
        }
        if key_end >= bytes.len() {
            return None;
        }
        let sep = bytes[key_end];
        if sep != b'=' && sep != b':' {
            return None;
        }
        let key = &input[pos..key_end];
        if !is_sensitive_key(key) {
            return None;
        }
        let mut val_start = key_end + 1;
        if sep == b':' {
            // Require whitespace after `:` so URL schemes (`https:`) are not treated as kv pairs.
            if val_start >= bytes.len() || bytes[val_start] != b' ' {
                return None;
            }
            while val_start < bytes.len() && bytes[val_start] == b' ' {
                val_start += 1;
            }
        }
        if val_start >= bytes.len() {
            return None;
        }
        if bytes[val_start] == b'"' {
            let val_end = scan_json_string_end(bytes, val_start)?;
            return Some((val_start, val_end, true));
        }
        let val_end = scan_token_end(bytes, val_start);
        if val_end > val_start {
            return Some((val_start, val_end, false));
        }
    }
    None
}

fn redact_known_prefixes(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;

    while pos < bytes.len() {
        let mut matched = false;
        if is_word_boundary_before(bytes, pos) {
            for prefix in KNOWN_SECRET_PREFIXES {
                if input[pos..].starts_with(prefix) {
                    let end = scan_token_end(bytes, pos);
                    if end >= pos + prefix.len() + 6 {
                        out.push_str(REDACTED_PLACEHOLDER);
                        pos = end;
                        matched = true;
                        break;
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

fn scan_json_string_end(bytes: &[u8], quote_start: usize) -> Option<usize> {
    let mut idx = quote_start + 1;
    let mut escaped = false;
    while idx < bytes.len() {
        let b = bytes[idx];
        if escaped {
            escaped = false;
        } else if b == b'\\' {
            escaped = true;
        } else if b == b'"' {
            return Some(idx + 1);
        }
        idx += 1;
    }
    None
}

fn scan_token_end(bytes: &[u8], start: usize) -> usize {
    let mut idx = start;
    while idx < bytes.len() {
        let b = bytes[idx];
        if b.is_ascii_whitespace()
            || matches!(
                b,
                b'"' | b'\'' | b',' | b';' | b')' | b']' | b'}' | b'<' | b'>'
            )
        {
            break;
        }
        idx += 1;
    }
    idx
}

fn is_key_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

pub(super) fn is_word_boundary_before(bytes: &[u8], pos: usize) -> bool {
    if pos == 0 {
        return true;
    }
    let prev = bytes[pos - 1];
    !(prev.is_ascii_alphanumeric() || prev == b'_')
}

pub(super) fn next_char_len(s: &str, pos: usize) -> usize {
    s[pos..].chars().next().map_or(1, char::len_utf8)
}
