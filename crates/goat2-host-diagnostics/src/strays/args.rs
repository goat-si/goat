//! Reads the data folder from the arguments after `serve`. Paths may hold spaces and quotes.

pub(super) fn next_ws_token_range(s: &str, from: usize) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut start = from;
    while start < bytes.len() && bytes[start].is_ascii_whitespace() {
        start += 1;
    }
    if start >= bytes.len() {
        return None;
    }
    let mut end = start;
    while end < bytes.len() && !bytes[end].is_ascii_whitespace() {
        end += 1;
    }
    Some((start, end))
}

fn is_option_token(tok: &str) -> bool {
    if tok == "--" {
        return true;
    }
    let head = tok.split_once('=').map_or(tok, |(k, _)| k);
    if head.contains('/') || head.contains('\\') {
        return false;
    }
    if let Some(long) = head.strip_prefix("--") {
        return !long.is_empty()
            && long.as_bytes()[0].is_ascii_alphanumeric()
            && long
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    }
    if let Some(short) = head.strip_prefix('-') {
        return !short.is_empty()
            && short
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'?');
    }
    false
}

fn find_next_option(tail: &str) -> Option<usize> {
    let bytes = tail.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            let ws_start = i;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            let tok_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if is_option_token(&tail[tok_start..i]) {
                return Some(ws_start);
            }
        } else {
            i += 1;
        }
    }
    None
}

fn parse_flag_value(args: &str, val_start: usize) -> (Option<String>, usize) {
    let bytes = args.as_bytes();
    if val_start >= bytes.len() || bytes[val_start].is_ascii_whitespace() {
        return (None, val_start);
    }
    let tail = &args[val_start..];
    // Parse balanced quoted values BEFORE calling `find_next_option` so paths such as
    // `"/tmp/my -p home"` are never truncated inside quotes.
    if let Some(q @ (b'"' | b'\'')) = tail.as_bytes().first().copied() {
        if let Some(rel_close) = tail[1..].find(q as char) {
            let close_idx = 1 + rel_close;
            let after_close = close_idx + 1;
            if after_close == tail.len() || tail.as_bytes()[after_close].is_ascii_whitespace() {
                let inner = &tail[1..close_idx];
                let val = (!inner.is_empty()).then(|| inner.to_owned());
                return (val, val_start + after_close);
            }
        }
        return (None, args.len());
    }

    // Unquoted value: refuse missing value followed immediately by another option token.
    let first_end = tail
        .find(|c: char| c.is_ascii_whitespace())
        .unwrap_or(tail.len());
    if is_option_token(&tail[..first_end]) {
        return (None, val_start);
    }

    let end = find_next_option(tail).unwrap_or(tail.len());
    let value = tail[..end].trim();
    if value.is_empty() {
        (None, val_start + end)
    } else {
        (Some(value.to_owned()), val_start + end)
    }
}

/// Scans `args_after_serve` left-to-right before standalone `--`, applying last-flag-wins across
/// `--base-dir` and `--data-dir` (matching `goat2-host` / `goat2` CLI parsing).
pub(super) fn extract_last_dir_flag(args_after_serve: &str) -> Option<String> {
    let mut pos = 0;
    let mut last_dir: Option<Option<String>> = None;

    while let Some((tok_start, tok_end)) = next_ws_token_range(args_after_serve, pos) {
        let tok = &args_after_serve[tok_start..tok_end];
        if tok == "--" {
            break;
        }
        if tok == "--data-dir" || tok == "--base-dir" {
            let bytes = args_after_serve.as_bytes();
            let mut val_start = tok_end;
            while val_start < bytes.len() && bytes[val_start].is_ascii_whitespace() {
                val_start += 1;
            }
            let (val, next_pos) = parse_flag_value(args_after_serve, val_start);
            last_dir = Some(val);
            pos = next_pos;
            continue;
        }
        if let Some(flag_len) = if tok.starts_with("--data-dir=") {
            Some("--data-dir=".len())
        } else if tok.starts_with("--base-dir=") {
            Some("--base-dir=".len())
        } else {
            None
        } {
            let val_start = tok_start + flag_len;
            let (val, next_pos) = parse_flag_value(args_after_serve, val_start);
            last_dir = Some(val);
            pos = next_pos.max(tok_end);
            continue;
        }

        // Skip balanced quoted argument strings on unrelated flags (both standalone `"..."` and
        // `--flag="..."`) so interior text like `--label="--data-dir /fake"` cannot be mistaken
        // for a real `--data-dir` flag.
        let quote_start_rel = match tok.as_bytes().first().copied() {
            Some(b'"' | b'\'') => Some(0),
            _ => tok.find('=').and_then(|eq| {
                matches!(tok.as_bytes().get(eq + 1), Some(b'"' | b'\'')).then_some(eq + 1)
            }),
        };
        if let Some(q_rel) = quote_start_rel {
            let q = tok.as_bytes()[q_rel] as char;
            let open_abs = tok_start + q_rel;
            let rest = &args_after_serve[open_abs + 1..];
            if let Some(rel_close) = rest.find(q) {
                pos = (open_abs + 1 + rel_close + 1).max(tok_end);
                continue;
            }
        }
        pos = tok_end;
    }

    last_dir.flatten()
}
