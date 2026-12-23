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

const MAX_NESTED_URL_REDACT_DEPTH: u8 = 2;

/// Redact userinfo, `goat2-approve:` challenge payloads, and sensitive query/fragment parameters
/// (including nested URL-bearing query values such as `relay=wss://user:pass@host`).
pub fn redact_url(raw_url: &str) -> String {
    redact_url_depth(raw_url, MAX_NESTED_URL_REDACT_DEPTH)
}

fn redact_url_depth(raw_url: &str, depth: u8) -> String {
    let lower = raw_url.to_ascii_lowercase();
    if lower.starts_with("goat2-approve:") {
        return format!("goat2-approve:{REDACTED_PLACEHOLDER}");
    }

    let mut work = redact_url_userinfo(raw_url);
    if let Some(q_idx) = work.find('?') {
        let frag_idx = work[q_idx + 1..].find('#').map(|rel| q_idx + 1 + rel);
        let query_end = frag_idx.unwrap_or(work.len());
        let redacted_query = redact_query_pairs(&work[q_idx + 1..query_end], depth);
        let mut rebuilt = String::with_capacity(work.len());
        rebuilt.push_str(&work[..=q_idx]);
        rebuilt.push_str(&redacted_query);
        if let Some(f_idx) = frag_idx {
            rebuilt.push('#');
            rebuilt.push_str(&redact_query_pairs(&work[f_idx + 1..], depth));
        }
        work = rebuilt;
    } else if let Some(f_idx) = work.find('#') {
        let redacted_frag = redact_query_pairs(&work[f_idx + 1..], depth);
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
    let mut delim_stack: Vec<u8> = Vec::new();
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
            let hdr_name = &lower[pos..pos + hdr_len];
            let is_cookie_header = matches!(hdr_name, "cookie" | "set-cookie");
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
            let closing_delim = delim_stack.last().copied();
            pos = scan_inline_header_value_end(bytes, val_start, closing_delim, is_cookie_header);
            continue;
        }
        let b = bytes[pos];
        match b {
            b'(' => delim_stack.push(b')'),
            b'[' => delim_stack.push(b']'),
            b'{' => delim_stack.push(b'}'),
            b')' | b']' | b'}' if delim_stack.last() == Some(&b) => {
                delim_stack.pop();
            }
            _ => {}
        }
        let ch = next_char_len(body, pos);
        out.push_str(&body[pos..pos + ch]);
        pos += ch;
    }

    out.push_str(ending);
    out
}

fn scan_inline_header_value_end(
    bytes: &[u8],
    start: usize,
    closing_delim: Option<u8>,
    is_cookie_header: bool,
) -> usize {
    let mut end = start;
    while end < bytes.len() {
        if bytes[end..].starts_with(REDACTED_BYTES) {
            end += REDACTED_BYTES.len();
            continue;
        }
        let b = bytes[end];
        if matches!(b, b'"' | b'\'') {
            end = scan_quoted_value_fail_closed(bytes, end);
            continue;
        }
        // For non-cookie single-token headers (e.g. `Authorization: Bearer tok {"password":...}`),
        // stop before an adjacent whitespace-separated JSON object `{"` so multi-line JSON is not
        // severed. For `Cookie:` / `Set-Cookie:`, never break on `{` (cookie values like
        // `theme={dark}; sid=CANARY` must fail closed through all trailing cookie pairs).
        if !is_cookie_header && b == b'{' && end > start && bytes[end - 1].is_ascii_whitespace() {
            let mut look = end + 1;
            while look < bytes.len() && bytes[look].is_ascii_whitespace() {
                look += 1;
            }
            if look < bytes.len() && bytes[look] == b'"' {
                break;
            }
        }
        // Only terminate at an enclosing delimiter when it is NOT immediately followed by a
        // cookie-pair separator `;` (preventing `theme=dark); sid=CANARY` from escaping).
        if closing_delim == Some(b) {
            let mut next = end + 1;
            while next < bytes.len() && bytes[next].is_ascii_whitespace() {
                next += 1;
            }
            if next >= bytes.len() || bytes[next] != b';' {
                break;
            }
        }
        end += 1;
    }
    end
}

pub(super) fn redact_urls_in_text_counted(input: &str) -> (String, usize) {
    let lower = input.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;
    let mut steps = 0usize;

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
            let (end, scan_steps) = scan_url_end_counted(bytes, lower_bytes, pos);
            steps += scan_steps;
            out.push_str(&redact_url(&input[pos..end]));
            pos = end;
        } else {
            let ch = next_char_len(input, pos);
            out.push_str(&input[pos..pos + ch]);
            pos += ch;
            steps += 1;
        }
    }
    (out, steps)
}

/// Redacts the user part of a link of any scheme (postgres://user:password@host).
pub(super) fn redact_link_users(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        out.push_str(before);
        let end = after
            .find(|c: char| {
                c.is_ascii_whitespace() || matches!(c, '/' | '?' | '#' | '"' | '\'' | '<' | '>')
            })
            .unwrap_or(after.len());
        rest = after;
        if let Some(user_end) = after[..end].rfind('@') {
            out.push_str(REDACTED_PLACEHOLDER);
            rest = &after[user_end..];
        }
    }
    out.push_str(rest);
    out
}

pub(super) fn redact_urls_in_text(input: &str) -> String {
    redact_urls_in_text_counted(input).0
}

fn scan_url_end_counted(bytes: &[u8], lower_bytes: &[u8], start: usize) -> (usize, usize) {
    let mut end = start;
    let mut open_brackets = 0usize;
    let mut close_brackets = 0usize;
    let mut steps = 0usize;

    while end < bytes.len() {
        steps += 1;
        if bytes[end..].starts_with(REDACTED_BYTES) {
            end += REDACTED_BYTES.len();
            continue;
        }
        let b = bytes[end];
        if b.is_ascii_whitespace() || matches!(b, b'"' | b'<' | b'>' | b'{') {
            break;
        }
        if matches!(b, b',' | b';') && starts_with_url_scheme(lower_bytes, end + 1) {
            break;
        }
        if b == b'[' {
            open_brackets += 1;
        } else if b == b']' {
            close_brackets += 1;
        }
        end += 1;
    }

    while end > start {
        steps += 1;
        if end >= start + REDACTED_BYTES.len()
            && &bytes[end - REDACTED_BYTES.len()..end] == REDACTED_BYTES
        {
            break;
        }
        let last = bytes[end - 1];
        if matches!(last, b',' | b'.' | b';' | b')' | b'}' | b'\'') {
            end -= 1;
        } else if last == b']' && close_brackets > open_brackets {
            close_brackets -= 1;
            end -= 1;
        } else {
            break;
        }
    }
    (end, steps)
}

fn starts_with_url_scheme(lower_bytes: &[u8], pos: usize) -> bool {
    if pos >= lower_bytes.len() {
        return false;
    }
    URL_SCHEMES
        .iter()
        .any(|scheme| lower_bytes[pos..].starts_with(scheme.as_bytes()))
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

fn redact_query_pairs(query: &str, depth: u8) -> String {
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
            let raw_val = &pair[eq_idx + 1..];
            let decoded_key = percent_decode_ascii_lossy(raw_key);
            if is_sensitive_key(raw_key) || is_sensitive_key(&decoded_key) {
                out.push_str(raw_key);
                out.push('=');
                out.push_str(REDACTED_PLACEHOLDER);
                continue;
            }
            if let Some(redacted_nested) = redact_nested_url_value(raw_val, depth) {
                out.push_str(raw_key);
                out.push('=');
                out.push_str(&redacted_nested);
                continue;
            }
        }
        out.push_str(pair);
    }
    out
}

fn redact_nested_url_value(raw_val: &str, depth: u8) -> Option<String> {
    let raw_lower = raw_val.to_ascii_lowercase();
    let raw_is_url = raw_lower.contains("://") || raw_lower.starts_with("goat2-approve:");
    let decoded_raw = percent_decode_ascii_lossy(raw_val);
    let dec_raw_lower = decoded_raw.to_ascii_lowercase();
    let decoded_is_url =
        dec_raw_lower.contains("://") || dec_raw_lower.starts_with("goat2-approve:");

    if !raw_is_url && !decoded_is_url {
        return None;
    }

    if depth == 0 {
        return if has_nested_url_risk(&raw_lower) || has_nested_url_risk(&dec_raw_lower) {
            Some(REDACTED_PLACEHOLDER.to_owned())
        } else {
            None
        };
    }

    // Step 1: When the raw value already exposes URL structure, scrub it first so `%2f` inside
    // raw userinfo is stripped BEFORE decoding.
    let step1 = if raw_is_url {
        redact_url_depth(raw_val, depth - 1)
    } else {
        raw_val.to_owned()
    };

    // Step 2: Also decode percent-encoded delimiters (e.g. literal `wss://` with `%40` or `%3F`)
    // and run a second bounded scrub on the decoded representation.
    let decoded = percent_decode_ascii_lossy(&step1);
    let dec_lower = decoded.to_ascii_lowercase();
    let step2 = if dec_lower.contains("://") || dec_lower.starts_with("goat2-approve:") {
        redact_url_depth(&decoded, depth - 1)
    } else {
        decoded.clone()
    };

    // Step 3: Fail closed with constant `[REDACTED]` whenever:
    // - residual encoded delimiters (`%40`, `%3f`, `%23`) or unredacted `@` remain, OR
    // - the decoded pass was needed to redact credentials (never emit percent-decoded text like
    //   `%22` -> `"` back into surrounding JSON/log syntax!), OR
    // - the scrubbed value contains quotes, backslashes, or whitespace.
    let step2_lower = step2.to_ascii_lowercase();
    if has_residual_unredacted_nested_secret(&step2, &step2_lower) || step2 != decoded {
        return Some(REDACTED_PLACEHOLDER.to_owned());
    }

    if step1 != raw_val {
        if step1
            .bytes()
            .any(|b| matches!(b, b'"' | b'\'' | b'\\') || b.is_ascii_whitespace())
        {
            Some(REDACTED_PLACEHOLDER.to_owned())
        } else {
            Some(step1)
        }
    } else {
        None
    }
}

fn has_nested_url_risk(lower: &str) -> bool {
    lower.contains('@')
        || lower.contains("%40")
        || lower.contains('?')
        || lower.contains("%3f")
        || lower.contains('#')
        || lower.contains("%23")
        || lower.starts_with("goat2-approve:")
}

fn has_residual_unredacted_nested_secret(scrubbed: &str, lower: &str) -> bool {
    if lower.contains("%40") || lower.contains("%3f") || lower.contains("%23") {
        return true;
    }
    if let Some(scheme_sep) = scrubbed.find("://") {
        let after = &scrubbed[scheme_sep + 3..];
        let auth_end = after.find(['/', '?', '#']).unwrap_or(after.len());
        let auth = &after[..auth_end];
        if let Some(at_idx) = auth.rfind('@')
            && &auth[..at_idx] != REDACTED_PLACEHOLDER
        {
            return true;
        }
        // Ambiguous encoded slash placed `@` after `/` in decoded form: fail closed.
        if after[auth_end..].contains('@') {
            return true;
        }
    }
    false
}

fn is_url_start_boundary(bytes: &[u8], pos: usize) -> bool {
    if pos == 0 {
        return true;
    }
    let prev = bytes[pos - 1];
    !(prev.is_ascii_alphanumeric() || matches!(prev, b'_' | b'-' | b'.' | b'+'))
}
