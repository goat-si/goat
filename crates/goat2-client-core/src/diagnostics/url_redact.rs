use super::redact_common::{
    REDACTED_PLACEHOLDER, is_key_boundary_before, is_sensitive_key, next_char_len,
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
                if let Some(rest) = lower[pos..].strip_prefix(header)
                    && rest.starts_with(':')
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

            // Header at line start redacts the entire header value through end of line.
            if body[..pos].trim().is_empty() {
                break;
            }
            // Inline header redacts past quoted values and cookie pairs up to an unquoted closing
            // structural delimiter (`)`, `]`, `}`), recognizing existing `[REDACTED]` atomically.
            pos = scan_inline_header_value_end(body, bytes, val_start);
            continue;
        }
        let ch = next_char_len(body, pos);
        out.push_str(&body[pos..pos + ch]);
        pos += ch;
    }

    out.push_str(ending);
    out
}

fn scan_inline_header_value_end(body: &str, bytes: &[u8], start: usize) -> usize {
    let mut end = start;
    while end < bytes.len() {
        if body[end..].starts_with(REDACTED_PLACEHOLDER) {
            end += REDACTED_PLACEHOLDER.len();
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
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;

    while pos < bytes.len() {
        let mut found_scheme = false;
        for scheme in URL_SCHEMES {
            if lower[pos..].starts_with(scheme) && is_url_start_boundary(bytes, pos) {
                found_scheme = true;
                break;
            }
        }
        if found_scheme {
            let mut end = pos;
            while end < bytes.len() {
                if input[end..].starts_with(REDACTED_PLACEHOLDER) {
                    end += REDACTED_PLACEHOLDER.len();
                    continue;
                }
                if is_url_terminator(bytes[end]) {
                    break;
                }
                end += 1;
            }
            // Trim trailing sentence punctuation (e.g. `,` or `.`) only at the very end of the URL,
            // never stopping early on RFC 3986 sub-delimiters like `,` inside userinfo or queries.
            while end > pos && matches!(bytes[end - 1], b',' | b'.' | b';') {
                end -= 1;
            }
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

fn is_url_terminator(b: u8) -> bool {
    b.is_ascii_whitespace() || matches!(b, b'"' | b'\'' | b'<' | b'>' | b')' | b']' | b'}')
}
