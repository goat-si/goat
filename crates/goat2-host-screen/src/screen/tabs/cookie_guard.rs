//! The cookie guard for `evaluate`: a small JS tokenizer that refuses expressions reading `document.cookie`.

#[derive(Debug, PartialEq, Eq)]
pub(super) enum EvalTok {
    Ident(String),
    Str(String),
    Dot,
    OptDot,
    LBracket,
    RBracket,
    LParen,
    RParen,
    LBrace,
    RBrace,
    Eq,
    Plus,
    Other,
}

pub(super) fn decode_js_escapes(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'x' if i + 3 < bytes.len() => {
                    if let Ok(hex) = std::str::from_utf8(&bytes[i + 2..i + 4])
                        && let Ok(val) = u8::from_str_radix(hex, 16)
                    {
                        out.push(char::from(val));
                        i += 4;
                        continue;
                    }
                }
                b'u' if i + 2 < bytes.len() && bytes[i + 2] == b'{' => {
                    if let Some(rel_end) = bytes[i + 3..].iter().position(|&b| b == b'}') {
                        let hex_slice = &bytes[i + 3..i + 3 + rel_end];
                        if (1..=6).contains(&hex_slice.len())
                            && let Ok(hex) = std::str::from_utf8(hex_slice)
                            && let Ok(cp) = u32::from_str_radix(hex, 16)
                            && let Some(ch) = char::from_u32(cp)
                        {
                            out.push(ch);
                            i += 4 + rel_end;
                            continue;
                        }
                    }
                }
                b'u' if i + 5 < bytes.len() => {
                    if let Ok(hex) = std::str::from_utf8(&bytes[i + 2..i + 6])
                        && let Ok(val) = u32::from_str_radix(hex, 16)
                        && let Some(ch) = char::from_u32(val)
                    {
                        out.push(ch);
                        i += 6;
                        continue;
                    }
                }
                _ => {}
            }
        }
        let ch = raw[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub(super) fn tokenize_js_for_cookie_guard(expression: &str) -> Vec<EvalTok> {
    let chars: Vec<char> = expression.chars().collect();
    let len = chars.len();
    let mut raw_tokens: Vec<EvalTok> = Vec::new();
    let mut template_brace_stack: Vec<usize> = Vec::new();
    let mut brace_depth: usize = 0;
    let mut i = 0;

    let scan_template_chunk = |i: &mut usize,
                               is_head: bool,
                               raw_tokens: &mut Vec<EvalTok>,
                               template_brace_stack: &mut Vec<usize>,
                               brace_depth: &mut usize| {
        let mut buf = String::new();
        while *i < len {
            let c = chars[*i];
            if c == '\\' && *i + 1 < len {
                buf.push(c);
                buf.push(chars[*i + 1]);
                *i += 2;
                continue;
            }
            if c == '$' && *i + 1 < len && chars[*i + 1] == '{' {
                raw_tokens.push(EvalTok::Other);
                template_brace_stack.push(*brace_depth);
                *brace_depth += 1;
                *i += 2;
                return;
            }
            *i += 1;
            if c == '`' {
                if is_head {
                    raw_tokens.push(EvalTok::Str(decode_js_escapes(&buf)));
                } else {
                    raw_tokens.push(EvalTok::Other);
                }
                return;
            }
            buf.push(c);
        }
        raw_tokens.push(EvalTok::Other);
    };

    while i < len {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch == '/' && i + 1 < len && chars[i + 1] == '/' {
            i += 2;
            while i < len && chars[i] != '\n' && chars[i] != '\r' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && i + 1 < len && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < len && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        if ch == '\'' || ch == '"' {
            let quote = ch;
            i += 1;
            let mut buf = String::new();
            while i < len {
                let c = chars[i];
                if c == '\\' && i + 1 < len {
                    buf.push(c);
                    buf.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                i += 1;
                if c == quote {
                    break;
                }
                buf.push(c);
            }
            raw_tokens.push(EvalTok::Str(decode_js_escapes(&buf)));
            continue;
        }
        if ch == '`' {
            i += 1;
            scan_template_chunk(
                &mut i,
                true,
                &mut raw_tokens,
                &mut template_brace_stack,
                &mut brace_depth,
            );
            continue;
        }
        if ch == '{' {
            brace_depth += 1;
            raw_tokens.push(EvalTok::LBrace);
            i += 1;
            continue;
        }
        if ch == '}' {
            if brace_depth > 0 && template_brace_stack.last() == Some(&(brace_depth - 1)) {
                template_brace_stack.pop();
                brace_depth -= 1;
                i += 1;
                scan_template_chunk(
                    &mut i,
                    false,
                    &mut raw_tokens,
                    &mut template_brace_stack,
                    &mut brace_depth,
                );
                continue;
            }
            brace_depth = brace_depth.saturating_sub(1);
            raw_tokens.push(EvalTok::RBrace);
            i += 1;
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' || ch == '$' || ch == '\\' {
            let mut buf = String::new();
            while i < len {
                let c = chars[i];
                if c == '\\' && i + 1 < len && (chars[i + 1] == 'u' || chars[i + 1] == 'x') {
                    buf.push(c);
                    buf.push(chars[i + 1]);
                    i += 2;
                    if i < len && chars[i] == '{' {
                        while i < len && chars[i] != '}' {
                            buf.push(chars[i]);
                            i += 1;
                        }
                        if i < len {
                            buf.push('}');
                            i += 1;
                        }
                    }
                    continue;
                }
                if c.is_ascii_alphanumeric() || c == '_' || c == '$' {
                    buf.push(c);
                    i += 1;
                } else {
                    break;
                }
            }
            if !buf.is_empty() {
                raw_tokens.push(EvalTok::Ident(decode_js_escapes(&buf)));
            } else {
                i += 1;
                raw_tokens.push(EvalTok::Other);
            }
            continue;
        }
        if ch == '?' && i + 1 < len && chars[i + 1] == '.' {
            raw_tokens.push(EvalTok::OptDot);
            i += 2;
            continue;
        }
        let tok = match ch {
            '.' => EvalTok::Dot,
            '[' => EvalTok::LBracket,
            ']' => EvalTok::RBracket,
            '(' => EvalTok::LParen,
            ')' => EvalTok::RParen,
            '{' => EvalTok::LBrace,
            '}' => EvalTok::RBrace,
            '=' => EvalTok::Eq,
            '+' => EvalTok::Plus,
            _ => EvalTok::Other,
        };
        raw_tokens.push(tok);
        i += 1;
    }

    // Collapse adjacent string concatenations (`'coo' + 'kie'` -> `'cookie'`).
    let mut tokens: Vec<EvalTok> = Vec::with_capacity(raw_tokens.len());
    let mut idx = 0;
    while idx < raw_tokens.len() {
        if let EvalTok::Str(first) = &raw_tokens[idx] {
            let mut combined = first.clone();
            idx += 1;
            while idx + 1 < raw_tokens.len() && raw_tokens[idx] == EvalTok::Plus {
                if let EvalTok::Str(next) = &raw_tokens[idx + 1] {
                    combined.push_str(next);
                    idx += 2;
                } else {
                    break;
                }
            }
            tokens.push(EvalTok::Str(combined));
        } else {
            tokens.push(std::mem::replace(&mut raw_tokens[idx], EvalTok::Other));
            idx += 1;
        }
    }
    tokens
}

pub(super) fn is_dot(tok: Option<&EvalTok>) -> bool {
    matches!(tok, Some(EvalTok::Dot | EvalTok::OptDot))
}

pub(super) fn skip_opt_dot(tokens: &[EvalTok], pos: usize) -> usize {
    if matches!(tokens.get(pos), Some(EvalTok::OptDot)) {
        pos + 1
    } else {
        pos
    }
}

pub(super) fn find_matching_paren_end(tokens: &[EvalTok], open_paren: usize) -> Option<usize> {
    if tokens.get(open_paren) != Some(&EvalTok::LParen) {
        return None;
    }
    let mut depth = 0usize;
    for (offset, tok) in tokens[open_paren..].iter().enumerate() {
        match tok {
            EvalTok::LParen => depth += 1,
            EvalTok::RParen => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(open_paren + offset + 1);
                }
            }
            _ => {}
        }
    }
    None
}

pub(super) fn paren_args_contain_str(tokens: &[EvalTok], open_paren: usize, target: &str) -> bool {
    let Some(end) = find_matching_paren_end(tokens, open_paren) else {
        return false;
    };
    tokens[open_paren + 1..end - 1]
        .iter()
        .any(|tok| matches!(tok, EvalTok::Str(s) if s == target))
}

pub(super) fn paren_args_contain_doc_ident(tokens: &[EvalTok], open_paren: usize) -> bool {
    let Some(end) = find_matching_paren_end(tokens, open_paren) else {
        return false;
    };
    tokens[open_paren + 1..end - 1].iter().any(|tok| {
        matches!(
            tok,
            EvalTok::Ident(id) if matches!(id.as_str(), "document" | "Document" | "HTMLDocument")
        )
    })
}

pub(super) fn matches_cookie_member_access(tokens: &[EvalTok], pos: usize) -> bool {
    if is_dot(tokens.get(pos))
        && matches!(tokens.get(pos + 1), Some(EvalTok::Ident(id)) if id == "cookie")
    {
        return true;
    }
    let p = skip_opt_dot(tokens, pos);
    tokens.get(p) == Some(&EvalTok::LBracket)
        && matches!(tokens.get(p + 1), Some(EvalTok::Str(s)) if s == "cookie")
        && tokens.get(p + 2) == Some(&EvalTok::RBracket)
}

pub(super) fn match_method_after(tokens: &[EvalTok], pos: usize, names: &[&str]) -> Option<usize> {
    if is_dot(tokens.get(pos))
        && matches!(tokens.get(pos + 1), Some(EvalTok::Ident(m)) if names.contains(&m.as_str()))
    {
        return Some(pos + 2);
    }
    let p = skip_opt_dot(tokens, pos);
    if tokens.get(p) == Some(&EvalTok::LBracket)
        && matches!(tokens.get(p + 1), Some(EvalTok::Str(m)) if names.contains(&m.as_str()))
        && tokens.get(p + 2) == Some(&EvalTok::RBracket)
    {
        return Some(p + 3);
    }
    None
}

pub(super) fn is_document_like_rhs(tokens: &[EvalTok], rhs: usize) -> bool {
    if matches!(tokens.get(rhs), Some(EvalTok::Ident(t)) if t == "document") {
        return true;
    }
    if matches!(
        tokens.get(rhs),
        Some(EvalTok::Ident(g))
            if matches!(g.as_str(), "window" | "self" | "globalThis" | "top" | "parent")
    ) && is_dot(tokens.get(rhs + 1))
        && matches!(tokens.get(rhs + 2), Some(EvalTok::Ident(t)) if t == "document")
    {
        return true;
    }
    if matches!(
        tokens.get(rhs),
        Some(EvalTok::Ident(t)) if t == "Document" || t == "HTMLDocument"
    ) && is_dot(tokens.get(rhs + 1))
        && matches!(tokens.get(rhs + 2), Some(EvalTok::Ident(p)) if p == "prototype")
    {
        return true;
    }
    if matches!(tokens.get(rhs), Some(EvalTok::Ident(t)) if t == "Object" || t == "Reflect")
        && let Some(proto_paren) = match_method_after(tokens, rhs + 1, &["getPrototypeOf"])
        && paren_args_contain_doc_ident(tokens, proto_paren)
    {
        return true;
    }
    false
}

pub(super) fn is_blocked_cookie_evaluate_expression(expression: &str) -> bool {
    let tokens = tokenize_js_for_cookie_guard(expression);
    for i in 0..tokens.len() {
        match &tokens[i] {
            EvalTok::Ident(id) if id == "cookieStore" => return true,
            EvalTok::Ident(id)
                if matches!(
                    id.as_str(),
                    "window" | "self" | "globalThis" | "top" | "parent"
                ) =>
            {
                let p = skip_opt_dot(&tokens, i + 1);
                if tokens.get(p) == Some(&EvalTok::LBracket)
                    && matches!(tokens.get(p + 1), Some(EvalTok::Str(s)) if s == "cookieStore")
                    && tokens.get(p + 2) == Some(&EvalTok::RBracket)
                {
                    return true;
                }
            }
            EvalTok::Ident(id) if id == "document" => {
                if matches_cookie_member_access(&tokens, i + 1) {
                    return true;
                }
                if is_dot(tokens.get(i + 1))
                    && matches!(tokens.get(i + 2), Some(EvalTok::Ident(p)) if p == "__proto__")
                    && matches_cookie_member_access(&tokens, i + 3)
                {
                    return true;
                }
            }
            EvalTok::Ident(id)
                if (id == "Document" || id == "HTMLDocument")
                    && is_dot(tokens.get(i + 1))
                    && matches!(tokens.get(i + 2), Some(EvalTok::Ident(p)) if p == "prototype")
                    && matches_cookie_member_access(&tokens, i + 3) =>
            {
                return true;
            }
            EvalTok::LBracket
                if matches!(tokens.get(i + 1), Some(EvalTok::Str(s)) if s == "document")
                    && tokens.get(i + 2) == Some(&EvalTok::RBracket)
                    && matches_cookie_member_access(&tokens, i + 3) =>
            {
                return true;
            }
            EvalTok::Ident(id) if id == "Reflect" => {
                if let Some(proto_paren) = match_method_after(&tokens, i + 1, &["getPrototypeOf"])
                    && paren_args_contain_doc_ident(&tokens, proto_paren)
                    && let Some(after_paren) = find_matching_paren_end(&tokens, proto_paren)
                    && matches_cookie_member_access(&tokens, after_paren)
                {
                    return true;
                }
                if let Some(open_paren) =
                    match_method_after(&tokens, i + 1, &["get", "set", "getOwnPropertyDescriptor"])
                    && paren_args_contain_str(&tokens, open_paren, "cookie")
                {
                    return true;
                }
            }
            EvalTok::Ident(id) if id == "Object" => {
                if let Some(proto_paren) = match_method_after(&tokens, i + 1, &["getPrototypeOf"])
                    && paren_args_contain_doc_ident(&tokens, proto_paren)
                    && let Some(after_paren) = find_matching_paren_end(&tokens, proto_paren)
                    && matches_cookie_member_access(&tokens, after_paren)
                {
                    return true;
                }
                if let Some(open_paren) =
                    match_method_after(&tokens, i + 1, &["getOwnPropertyDescriptor"])
                    && paren_args_contain_str(&tokens, open_paren, "cookie")
                {
                    return true;
                }
                if let Some(open_paren) =
                    match_method_after(&tokens, i + 1, &["getOwnPropertyDescriptors"])
                    && paren_args_contain_doc_ident(&tokens, open_paren)
                {
                    return true;
                }
            }
            EvalTok::Ident(id)
                if (id == "__lookupGetter__" || id == "__lookupSetter__")
                    && paren_args_contain_str(&tokens, i + 1, "cookie") =>
            {
                return true;
            }
            EvalTok::LBrace => {
                let mut depth = 1usize;
                let mut saw_cookie = false;
                let mut j = i + 1;
                while j < tokens.len() && depth > 0 {
                    match &tokens[j] {
                        EvalTok::LBrace => depth += 1,
                        EvalTok::RBrace => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        EvalTok::Ident(id) if id == "cookie" => saw_cookie = true,
                        EvalTok::Str(s) if s == "cookie" => saw_cookie = true,
                        _ => {}
                    }
                    j += 1;
                }
                if saw_cookie
                    && tokens.get(j) == Some(&EvalTok::RBrace)
                    && tokens.get(j + 1) == Some(&EvalTok::Eq)
                    && is_document_like_rhs(&tokens, j + 2)
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}
