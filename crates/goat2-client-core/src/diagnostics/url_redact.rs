use super::redact_common::{
    REDACTED_BYTES, REDACTED_PLACEHOLDER, is_key_boundary_before, is_sensitive_key, next_char_len,
    percent_decode_ascii_lossy, scan_quoted_value_fail_closed,
};

const SENSITIVE_HEADER_NAMES: &[&str] = &[
    "proxy-authorization",
    "authorization",
    "set-cookie",
    "cookie",
    "dpop",
    "x-api-key",
    "x-auth-token",
];

const URL_SCHEMES: &[&str] = &[
    "https://",
    "http://",
    "wss://",
    "ws://",
    "goat2-native-dev://",
    "goat2-native://",
    "goat2://",
    "goat2-approve:",
];

/// Redact userinfo, `goat2-approve:` challenge payloads, and sensitive query/fragment parameters.
pub fn redact_url(raw_url: &str) -> String {
    let lower = raw_url.to_ascii_lowercase();
    if lower.starts_with("goat2-approve:") {
        return format!("goat2-approve:{REDACTED_PLACEHOLDER}");
    }

    let mut work = redact_url_userinfo(raw_url);
    if let Some(q_idx) = work.find('?') {
        let frag_idx = work[q_idx + 1..].find('#').map(|rel| q_idx + 1 + rel);
        let query_end = frag_idx.unwrap_or(work.len());
        let redacted_query = redact_query_pairs(&work[q_idx + 1..query_end]);
        let mut rebuilt = String::with_capacity(work.len());
        rebuilt.push_str(&work[..=q_idx]);
        rebuilt.push_str(&redacted_query);
        if let Some(f_idx) = frag_idx {
            rebuilt.push('#');
            rebuilt.push_str(&redact_query_pairs(&work[f_idx + 1..]));
        }
        work = rebuilt;
    } else if let Some(f_idx) = work.find('#') {
        let redacted_frag = redact_query_pairs(&work[f_idx + 1..]);
        let mut rebuilt = String::with_capacity(work.len());
        rebuilt.push_str(&work[..=f_idx]);
        rebuilt.push_str(&redacted_frag);
        work = rebuilt;
    }
    work
}

pub(super) fn redact_http_headers(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for line in input.split_inclusive('\n') {
        out.push_str(&redact_headers_in_line(line));
    }
    out
}

fn redact_headers_in_line(line: &str) -> String {
    let (body, ending) = if let Some(stripped) = line.strip_suffix("\r\n") {
        (stripped, "\r\n")
    } else if let Some(stripped) = line.strip_suffix('\n') {
        (stripped, "\n")
    } else {
        (line, "")
    };

    let lower = body.to_ascii_lowercase();
    let bytes = body.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut pos = 0;

    while pos < bytes.len() {
        let mut matched_header = None;
        if is_key_boundary_before(bytes, pos) {
            for header in SENSITIVE_HEADER_NAMES {
                if lower.as_bytes()[pos..].starts_with(header.as_bytes())
                    && pos + header.len() < bytes.len()
                    && bytes[pos + header.len()] == b':'
                {
                    matched_header = Some(header.len());
                    break;
                }
            }
        }
        if let Some(hdr_len) = matched_header {
            let colon_pos = pos + hdr_len;
            let mut val_start = colon_pos + 1;
            while val_start < bytes.len() && bytes[val_start].is_ascii_whitespace() {
                val_start += 1;
            }
            out.push_str(&body[pos..=colon_pos]);
            out.push(' ');
            out.push_str(REDACTED_PLACEHOLDER);

            if body[..pos].trim().is_empty() {
                break;
            }
            // Inline header redacts past quoted values and cookie pairs up to an unquoted closing
            // structural delimiter (`{`, `)`, `]`, `}`), scanning safely over UTF-8 bytes.
            pos = scan_inline_header_value_end(bytes, val_start);
            continue;
        }
        let ch = next_char_len(body, pos);
        out.push_str(&body[pos..pos + ch]);
        pos += ch;
    }

    out.push_str(ending);
    out
}

fn scan_inline_header_value_end(bytes: &[u8], start: usize) -> usize {
    let mut end = start;
    while end < bytes.len() {
        if bytes[end..].starts_with(REDACTED_BYTES) {
            end += REDACTED_BYTES.len();
            continue;
        }
        match bytes[end] {
            b'"' | b'\'' => {
                end = scan_quoted_value_fail_closed(bytes, end);
            }
            b'{' | b')' | b']' | b'}' => break,
            _ => end += 1,
        }
    }
    end
}

pub(super) fn redact_urls_in_text(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;

    while pos < bytes.len() {
        let mut found_scheme = false;
        if is_url_start_boundary(bytes, pos) {
            for scheme in URL_SCHEMES {
                if lower_bytes[pos..].starts_with(scheme.as_bytes()) {
                    found_scheme = true;
                    break;
                }
            }
        }
        if found_scheme {
            let end = scan_url_end(bytes, lower_bytes, pos);
            out.push_str(&redact_url(&input[pos..end]));
            pos = end;
        } else {
            let ch = next_char_len(input, pos);
            out.push_str(&input[pos..pos + ch]);
            pos += ch;
        }
    }
    out
}

/// Scan a complete URL span starting at `start`, safely handling:
/// - Multi-byte UTF-8 paths (compares `&[u8]` only, never slices `&str` mid-character)
/// - IPv6 authority brackets (`https://[::1]/...`)
/// - RFC 3986 sub-delimiters in userinfo (`)`, `'`, `,`)
/// - Comma/semicolon-separated adjacent URLs (`https://x/,https://user:secret@host/`)
/// - Atomic `[REDACTED]` placeholders for idempotence
fn scan_url_end(bytes: &[u8], lower_bytes: &[u8], start: usize) -> usize {
    let mut end = start;
    while end < bytes.len() {
        if bytes[end..].starts_with(REDACTED_BYTES) {
            end += REDACTED_BYTES.len();
            continue;
        }
        let b = bytes[end];
        if b.is_ascii_whitespace() || matches!(b, b'"' | b'<' | b'>' | b'{') {
            break;
        }
        // Split comma/semicolon-separated lists of URLs (e.g. `https://a/,https://user:pw@b/`).
        if matches!(b, b',' | b';') && starts_with_url_scheme(lower_bytes, end + 1) {
            break;
        }
        end += 1;
    }

    // Trim trailing enclosing sentence delimiters (`)`, `]`, `}`, `'`, `,`, `.`, `;`) from the
    // right end of the URL only, never chopping `]` of `[REDACTED]` or IPv6 `[::1]`.
    while end > start {
        if end >= start + REDACTED_BYTES.len()
            && &bytes[end - REDACTED_BYTES.len()..end] == REDACTED_BYTES
        {
            break;
        }
        let last = bytes[end - 1];
        if matches!(last, b',' | b'.' | b';' | b')' | b'}' | b'\'')
            || (last == b']' && !has_unmatched_open_bracket(&bytes[start..end]))
        {
            end -= 1;
        } else {
            break;
        }
    }
    end
}

fn starts_with_url_scheme(lower_bytes: &[u8], pos: usize) -> bool {
    if pos >= lower_bytes.len() {
        return false;
    }
    URL_SCHEMES
        .iter()
        .any(|scheme| lower_bytes[pos..].starts_with(scheme.as_bytes()))
}

fn has_unmatched_open_bracket(slice: &[u8]) -> bool {
    let mut depth = 0i32;
    for &b in slice {
        if b == b'[' {
            depth += 1;
        } else if b == b']' {
            depth -= 1;
        }
    }
    // `depth == 0` when the trailing `]` closed an earlier `[` inside the URL (like `[::1]`).
    depth >= 0 && slice.contains(&b'[')
}

fn redact_url_userinfo(url: &str) -> String {
    let Some(scheme_sep) = url.find("://") else {
        return url.to_owned();
    };
    let authority_start = scheme_sep + 3;
    let authority_end = url[authority_start..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |rel| authority_start + rel);
    let authority = &url[authority_start..authority_end];
    let Some(at_rel) = authority.rfind('@') else {
        return url.to_owned();
    };
    let mut out = String::with_capacity(url.len());
    out.push_str(&url[..authority_start]);
    out.push_str(REDACTED_PLACEHOLDER);
    out.push_str(&url[authority_start + at_rel..]);
    out
}

fn redact_query_pairs(query: &str) -> String {
    if query.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(query.len());
    for (i, pair) in query.split('&').enumerate() {
        if i > 0 {
            out.push('&');
        }
        if let Some(eq_idx) = pair.find('=') {
            let raw_key = &pair[..eq_idx];
            let decoded_key = percent_decode_ascii_lossy(raw_key);
            if is_sensitive_key(raw_key) || is_sensitive_key(&decoded_key) {
                out.push_str(raw_key);
                out.push('=');
                out.push_str(REDACTED_PLACEHOLDER);
            } else {
                out.push_str(pair);
            }
        } else {
            out.push_str(pair);
        }
    }
    out
}

fn is_url_start_boundary(bytes: &[u8], pos: usize) -> bool {
    if pos == 0 {
        return true;
    }
    let prev = bytes[pos - 1];
    !(prev.is_ascii_alphanumeric() || matches!(prev, b'_' | b'-' | b'.' | b'+'))
}
