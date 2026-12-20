//! Strictly `O(n)` partial-JSON repairer for streaming `chart-json` fences
//! (port of `packages/shared/src/chartJson.ts:tryRepairPartialJson`).

/// Closes open strings/objects/arrays and trims dangling colons, commas, bare keys, or
/// incomplete numeric/keyword literals in strict `O(n)` time.
pub fn try_repair_partial_json(raw: &str) -> Option<String> {
    let input = raw.trim();
    if !(input.starts_with('{') || input.starts_with('[')) {
        return None;
    }

    let mut in_string = false;
    let mut escaped = false;
    let mut stack: Vec<char> = Vec::new();
    for ch in input.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' | '[' => stack.push(ch),
            '}' if stack.last() == Some(&'{') => {
                stack.pop();
            }
            ']' if stack.last() == Some(&'[') => {
                stack.pop();
            }
            _ => {}
        }
    }

    let mut candidate = input.to_owned();
    if in_string {
        if escaped {
            candidate.pop();
        }
        candidate.push('"');
    }

    for _ in 0..4 {
        let prev = candidate.clone();
        candidate = candidate.trim_end().to_owned();
        candidate = strip_trailing_incomplete_token(&candidate);
        candidate = strip_trailing_dangling_key_colon(&candidate);
        if stack.last() == Some(&'{') {
            candidate = strip_trailing_bare_object_key(&candidate);
        }
        while candidate.ends_with(',') {
            candidate.pop();
            candidate = candidate.trim_end().to_owned();
        }
        if candidate == prev {
            break;
        }
    }

    let mut close_stack: Vec<char> = Vec::new();
    let mut s_in = false;
    let mut s_esc = false;
    for ch in candidate.chars() {
        if s_in {
            if s_esc {
                s_esc = false;
            } else if ch == '\\' {
                s_esc = true;
            } else if ch == '"' {
                s_in = false;
            }
            continue;
        }
        match ch {
            '"' => s_in = true,
            '{' | '[' => close_stack.push(ch),
            '}' if close_stack.last() == Some(&'{') => {
                close_stack.pop();
            }
            ']' if close_stack.last() == Some(&'[') => {
                close_stack.pop();
            }
            _ => {}
        }
    }
    if s_in {
        candidate.push('"');
    }
    for opener in close_stack.into_iter().rev() {
        candidate.push(if opener == '{' { '}' } else { ']' });
    }
    Some(candidate)
}

fn count_preceding_backslashes(bytes: &[u8], idx: usize) -> usize {
    let mut count = 0usize;
    let mut j = idx;
    while j > 0 && bytes[j - 1] == b'\\' {
        count += 1;
        j -= 1;
    }
    count
}

fn find_matching_open_quote_backward(bytes: &[u8], close_idx: usize) -> Option<usize> {
    if count_preceding_backslashes(bytes, close_idx) & 1 == 1 {
        return None;
    }
    let mut i = close_idx;
    while i > 0 {
        i -= 1;
        if bytes[i] == b'"' {
            let bs = count_preceding_backslashes(bytes, i);
            if bs & 1 == 0 {
                return Some(i);
            }
            i = i.saturating_sub(bs);
        }
    }
    None
}

fn strip_trailing_dangling_key_colon(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    if end == 0 || bytes[end - 1] != b':' {
        return text.to_owned();
    }
    end -= 1;
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    if end == 0 || bytes[end - 1] != b'"' {
        return text.to_owned();
    }
    let Some(open_quote) = find_matching_open_quote_backward(bytes, end - 1) else {
        return text.to_owned();
    };
    let mut before = open_quote;
    while before > 0 && bytes[before - 1].is_ascii_whitespace() {
        before -= 1;
    }
    if before > 0 && bytes[before - 1] == b',' {
        return text[..before - 1].to_owned();
    }
    if before == 0 || bytes[before - 1] == b'{' {
        return text[..before].to_owned();
    }
    text.to_owned()
}

fn strip_trailing_bare_object_key(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    if end == 0 || bytes[end - 1] != b'"' {
        return text.to_owned();
    }
    let Some(open_quote) = find_matching_open_quote_backward(bytes, end - 1) else {
        return text.to_owned();
    };
    let mut before = open_quote;
    while before > 0 && bytes[before - 1].is_ascii_whitespace() {
        before -= 1;
    }
    if before > 0 && matches!(bytes[before - 1], b'{' | b',') {
        return text[..before].to_owned();
    }
    text.to_owned()
}

fn strip_trailing_incomplete_token(text: &str) -> String {
    let trimmed = text.trim_end();
    let bytes = trimmed.as_bytes();
    let mut token_start = bytes.len();
    while token_start > 0 {
        let b = bytes[token_start - 1];
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'+' | b'.' | b'_') {
            token_start -= 1;
        } else {
            break;
        }
    }
    if token_start == bytes.len() {
        return trimmed.to_owned();
    }
    let token = &trimmed[token_start..];
    let mut before = token_start;
    while before > 0 && bytes[before - 1].is_ascii_whitespace() {
        before -= 1;
    }
    if before == 0 || !matches!(bytes[before - 1], b',' | b':' | b'[') {
        return trimmed.to_owned();
    }
    let incomplete_number = is_incomplete_number_token(token);
    let incomplete_keyword = token.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_')
        && !matches!(token, "true" | "false" | "null");
    if incomplete_number || incomplete_keyword {
        trimmed[..before].to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Matches incomplete JSON number prefixes (`-`, `-?digits.`, `-?digits(.digits)?[eE][+-]?`)
/// without ever matching valid boolean literals (`true`, `false`) that end in `'e'`.
fn is_incomplete_number_token(lexeme: &str) -> bool {
    if lexeme == "-" {
        return true;
    }
    let rest = lexeme.strip_prefix('-').unwrap_or(lexeme);
    let bytes = rest.as_bytes();
    let int_digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    if int_digits == 0 {
        return false;
    }
    let after_int = &rest[int_digits..];
    if after_int == "." {
        return true;
    }
    let after_frac = if let Some(dot_rest) = after_int.strip_prefix('.') {
        let frac_digits = dot_rest
            .as_bytes()
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if frac_digits == 0 {
            return false;
        }
        &dot_rest[frac_digits..]
    } else {
        after_int
    };
    matches!(after_frac, "e" | "E" | "e+" | "e-" | "E+" | "E-")
}
