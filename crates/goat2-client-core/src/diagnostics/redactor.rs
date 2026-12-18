use super::redact_common::{
    MAX_KV_KEY_SCAN_BYTES, MAX_REDACT_INPUT_BYTES, REDACTED_PLACEHOLDER, is_key_boundary_before,
    is_key_char, is_sensitive_key, is_word_boundary_before, next_char_len,
    scan_quoted_value_fail_closed, scan_token_end, skip_ascii_ws, truncate_utf8,
};
use super::url_redact::{redact_http_headers, redact_urls_in_text};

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

/// Scrub all recognized secret classes from arbitrary diagnostic text deterministically in linear
/// time (`O(n)`), bounding oversized inputs fail-closed.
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
        if is_word_boundary_before(bytes, pos) {
            for scheme in AUTH_SCHEMES {
                if lower[pos..].starts_with(scheme)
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
            let val_end = scan_token_end(input, bytes, val_start);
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
        if bytes[pos] == b'"' {
            if let Some((prefix_end, val_end, quote_char)) = match_quoted_kv(input, bytes, pos) {
                out.push_str(&input[pos..prefix_end]);
                write_redacted_kv(&mut out, quote_char);
                pos = val_end;
                continue;
            }
            out.push('"');
            pos += 1;
            continue;
        }

        if is_key_char(bytes[pos]) && is_key_boundary_before(bytes, pos) {
            let mut key_end = pos;
            while key_end < bytes.len() && is_key_char(bytes[key_end]) {
                key_end += 1;
            }
            if let Some((prefix_end, val_end, quote_char)) =
                match_unquoted_kv(input, bytes, pos, key_end)
            {
                out.push_str(&input[pos..prefix_end]);
                write_redacted_kv(&mut out, quote_char);
                pos = val_end;
                continue;
            }
            // Advance past the entire identifier in one step so scanning is strictly O(n).
            out.push_str(&input[pos..key_end]);
            pos = key_end;
            continue;
        }

        let ch = next_char_len(input, pos);
        out.push_str(&input[pos..pos + ch]);
        pos += ch;
    }
    out
}

fn write_redacted_kv(out: &mut String, quote_char: Option<u8>) {
    if let Some(q) = quote_char {
        out.push(q as char);
        out.push_str(REDACTED_PLACEHOLDER);
        out.push(q as char);
    } else {
        out.push_str(REDACTED_PLACEHOLDER);
    }
}

fn match_quoted_kv(input: &str, bytes: &[u8], pos: usize) -> Option<(usize, usize, Option<u8>)> {
    let key_start = pos + 1;
    let mut key_end = key_start;
    let scan_limit = (key_start + MAX_KV_KEY_SCAN_BYTES).min(bytes.len());
    while key_end < scan_limit && is_key_char(bytes[key_end]) {
        key_end += 1;
    }
    if key_end == key_start || key_end >= bytes.len() || bytes[key_end] != b'"' {
        return None;
    }
    let key = &input[key_start..key_end];
    if !is_sensitive_key(key) {
        return None;
    }
    let sep_pos = skip_ascii_ws(bytes, key_end + 1);
    if sep_pos >= bytes.len() || !matches!(bytes[sep_pos], b':' | b'=') {
        return None;
    }
    let val_start = skip_ascii_ws(bytes, sep_pos + 1);
    if val_start >= bytes.len() {
        return None;
    }
    if matches!(bytes[val_start], b'"' | b'\'') {
        let q = bytes[val_start];
        let val_end = scan_quoted_value_fail_closed(bytes, val_start);
        return Some((val_start, val_end, Some(q)));
    }
    // Also redact unquoted primitive values (e.g., `{"token": 12345}`) except `null`/`true`/`false`.
    let val_end = scan_token_end(input, bytes, val_start);
    if val_end > val_start {
        let raw_val = &input[val_start..val_end];
        if !matches!(raw_val, "null" | "true" | "false") {
            return Some((val_start, val_end, None));
        }
    }
    None
}

fn match_unquoted_kv(
    input: &str,
    bytes: &[u8],
    key_start: usize,
    key_end: usize,
) -> Option<(usize, usize, Option<u8>)> {
    let key = &input[key_start..key_end];
    if !is_sensitive_key(key) {
        return None;
    }
    let sep_pos = skip_ascii_ws(bytes, key_end);
    if sep_pos >= bytes.len() {
        return None;
    }
    let sep = bytes[sep_pos];
    if sep != b'=' && sep != b':' {
        return None;
    }
    // For `:`, require whitespace after `:` so URL schemes (`https://`) are not treated as kv pairs.
    let val_start = if sep == b':' {
        if sep_pos + 1 >= bytes.len() || !bytes[sep_pos + 1].is_ascii_whitespace() {
            return None;
        }
        skip_ascii_ws(bytes, sep_pos + 1)
    } else {
        skip_ascii_ws(bytes, sep_pos + 1)
    };
    if val_start >= bytes.len() {
        return None;
    }
    if matches!(bytes[val_start], b'"' | b'\'') {
        let q = bytes[val_start];
        let val_end = scan_quoted_value_fail_closed(bytes, val_start);
        return Some((val_start, val_end, Some(q)));
    }
    let val_end = scan_token_end(input, bytes, val_start);
    if val_end > val_start {
        return Some((val_start, val_end, None));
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
                    let end = scan_token_end(input, bytes, pos);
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
