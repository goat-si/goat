//! The evaluate guard for `evaluate` and `waitForFunction`: an O(N) JS tokenizer that refuses
//! expressions reading or modifying browser cookies, Web Storage, IndexedDB, Cache Storage,
//! `navigator.credentials`, or `performance.getEntries*` (including template-literal and dynamic
//! bracket obfuscation).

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
    TmplStart,
    TmplExprStart,
    TmplExprEnd,
    TmplEnd,
    Other,
}

const GLOBAL_HOSTS: &[&str] = &["window", "self", "globalThis", "top", "parent", "frames"];
const BLOCKED_GLOBALS: &[&str] = &["cookieStore", "localStorage", "sessionStorage", "indexedDB"];
const BLOCKED_GLOBAL_PROPS: &[&str] = &[
    "cookieStore",
    "localStorage",
    "sessionStorage",
    "indexedDB",
    "caches",
];
const BLOCKED_PERF_METHODS: &[&str] = &["getEntries", "getEntriesByType", "getEntriesByName"];
const BLOCKED_REFLECT_PROPS: &[&str] = &[
    "cookie",
    "cookieStore",
    "localStorage",
    "sessionStorage",
    "indexedDB",
    "caches",
    "credentials",
    "getEntries",
    "getEntriesByType",
    "getEntriesByName",
];
const OBFUSCATED_KEY_IDENTS: &[&str] = &["fromCharCode", "fromCodePoint", "atob"];
const SENSITIVE_PROTO_TARGETS: &[&str] = &[
    "document",
    "Document",
    "HTMLDocument",
    "Storage",
    "Navigator",
    "Performance",
];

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

fn collapse_string_concat(mut input: Vec<EvalTok>) -> (Vec<EvalTok>, bool) {
    let mut tokens: Vec<EvalTok> = Vec::with_capacity(input.len());
    let mut changed = false;
    let mut idx = 0;
    while idx < input.len() {
        if let EvalTok::Str(first) = &input[idx] {
            let mut combined = first.clone();
            idx += 1;
            while idx + 1 < input.len() && input[idx] == EvalTok::Plus {
                if let EvalTok::Str(next) = &input[idx + 1] {
                    combined.push_str(next);
                    idx += 2;
                    changed = true;
                } else {
                    break;
                }
            }
            tokens.push(EvalTok::Str(combined));
        } else {
            tokens.push(std::mem::replace(&mut input[idx], EvalTok::Other));
            idx += 1;
        }
    }
    (tokens, changed)
}

fn fold_constant_templates(mut input: Vec<EvalTok>) -> (Vec<EvalTok>, bool) {
    let mut out: Vec<EvalTok> = Vec::with_capacity(input.len());
    let mut changed = false;
    let mut i = 0;
    while i < input.len() {
        if input[i] == EvalTok::TmplStart {
            let mut j = i + 1;
            let mut has_nested = false;
            while j < input.len() && input[j] != EvalTok::TmplEnd {
                if input[j] == EvalTok::TmplStart {
                    has_nested = true;
                    break;
                }
                j += 1;
            }
            if !has_nested && j < input.len() && input[j] == EvalTok::TmplEnd {
                let mut constant = true;
                let mut combined = String::new();
                let mut k = i + 1;
                while k < j {
                    match &input[k] {
                        EvalTok::Str(s) => {
                            combined.push_str(s);
                            k += 1;
                        }
                        EvalTok::TmplExprStart => {
                            k += 1;
                            if k < j && input[k] == EvalTok::TmplExprEnd {
                                k += 1;
                            } else if k + 1 < j
                                && let EvalTok::Str(s) = &input[k]
                                && input[k + 1] == EvalTok::TmplExprEnd
                            {
                                combined.push_str(s);
                                k += 2;
                            } else {
                                constant = false;
                                break;
                            }
                        }
                        _ => {
                            constant = false;
                            break;
                        }
                    }
                }
                if constant {
                    out.push(EvalTok::Str(combined));
                    changed = true;
                    i = j + 1;
                    continue;
                }
            }
        }
        out.push(std::mem::replace(&mut input[i], EvalTok::Other));
        i += 1;
    }
    (out, changed)
}

pub(super) fn tokenize_js_for_cookie_guard(expression: &str) -> Vec<EvalTok> {
    let chars: Vec<char> = expression.chars().collect();
    let len = chars.len();
    let mut raw_tokens: Vec<EvalTok> = Vec::new();
    let mut template_brace_stack: Vec<usize> = Vec::new();
    let mut brace_depth: usize = 0;
    let mut i = 0;

    let scan_template_chunk = |i: &mut usize,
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
                raw_tokens.push(EvalTok::Str(decode_js_escapes(&buf)));
                raw_tokens.push(EvalTok::TmplExprStart);
                template_brace_stack.push(*brace_depth);
                *brace_depth += 1;
                *i += 2;
                return;
            }
            *i += 1;
            if c == '`' {
                raw_tokens.push(EvalTok::Str(decode_js_escapes(&buf)));
                raw_tokens.push(EvalTok::TmplEnd);
                return;
            }
            buf.push(c);
        }
        raw_tokens.push(EvalTok::Str(decode_js_escapes(&buf)));
        raw_tokens.push(EvalTok::TmplEnd);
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
            raw_tokens.push(EvalTok::TmplStart);
            scan_template_chunk(
                &mut i,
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
                raw_tokens.push(EvalTok::TmplExprEnd);
                scan_template_chunk(
                    &mut i,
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

    let mut tokens = raw_tokens;
    for _ in 0..8 {
        let (t1, c1) = collapse_string_concat(tokens);
        let (t2, c2) = fold_constant_templates(t1);
        tokens = t2;
        if !c1 && !c2 {
            break;
        }
    }
    collapse_string_concat(tokens).0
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

fn find_matching_delim_end(
    tokens: &[EvalTok],
    open_pos: usize,
    open_tok: &EvalTok,
    close_tok: &EvalTok,
) -> Option<usize> {
    if tokens.get(open_pos) != Some(open_tok) {
        return None;
    }
    let mut depth = 0usize;
    for (offset, tok) in tokens[open_pos..].iter().enumerate() {
        if tok == open_tok {
            depth += 1;
        } else if tok == close_tok {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(open_pos + offset + 1);
            }
        }
    }
    None
}

pub(super) fn find_matching_paren_end(tokens: &[EvalTok], open_paren: usize) -> Option<usize> {
    find_matching_delim_end(tokens, open_paren, &EvalTok::LParen, &EvalTok::RParen)
}

fn find_matching_bracket_end(tokens: &[EvalTok], open_bracket: usize) -> Option<usize> {
    find_matching_delim_end(tokens, open_bracket, &EvalTok::LBracket, &EvalTok::RBracket)
}

fn slice_has_dynamic_key_obfuscation(tokens: &[EvalTok]) -> bool {
    tokens.iter().any(|tok| match tok {
        EvalTok::TmplStart => true,
        EvalTok::Ident(id) => OBFUSCATED_KEY_IDENTS.contains(&id.as_str()),
        _ => false,
    })
}

fn paren_args_contain_any_str(tokens: &[EvalTok], open_paren: usize, targets: &[&str]) -> bool {
    let Some(end) = find_matching_paren_end(tokens, open_paren) else {
        return false;
    };
    tokens[open_paren + 1..end - 1]
        .iter()
        .any(|tok| matches!(tok, EvalTok::Str(s) if targets.contains(&s.as_str())))
}

fn paren_args_contain_any_ident(tokens: &[EvalTok], open_paren: usize, targets: &[&str]) -> bool {
    let Some(end) = find_matching_paren_end(tokens, open_paren) else {
        return false;
    };
    tokens[open_paren + 1..end - 1]
        .iter()
        .any(|tok| matches!(tok, EvalTok::Ident(id) if targets.contains(&id.as_str())))
}

fn paren_args_have_obfuscated_sensitive_lookup(tokens: &[EvalTok], open_paren: usize) -> bool {
    let Some(end) = find_matching_paren_end(tokens, open_paren) else {
        return false;
    };
    (paren_args_contain_any_ident(tokens, open_paren, SENSITIVE_PROTO_TARGETS)
        || paren_args_contain_any_ident(tokens, open_paren, GLOBAL_HOSTS))
        && slice_has_dynamic_key_obfuscation(&tokens[open_paren + 1..end - 1])
}

pub(super) fn paren_args_contain_doc_ident(tokens: &[EvalTok], open_paren: usize) -> bool {
    paren_args_contain_any_ident(
        tokens,
        open_paren,
        &["document", "Document", "HTMLDocument"],
    )
}

pub(super) fn matches_cookie_member_access(tokens: &[EvalTok], pos: usize) -> bool {
    if is_dot(tokens.get(pos))
        && matches!(tokens.get(pos + 1), Some(EvalTok::Ident(id)) if id == "cookie")
    {
        return true;
    }
    let p = skip_opt_dot(tokens, pos);
    if tokens.get(p) != Some(&EvalTok::LBracket) {
        return false;
    }
    let Some(end) = find_matching_bracket_end(tokens, p) else {
        return true;
    };
    if end == p + 3
        && let Some(EvalTok::Str(s)) = tokens.get(p + 1)
        && s != "cookie"
    {
        return false;
    }
    true
}

fn matches_member_in_set(
    tokens: &[EvalTok],
    pos: usize,
    names: &[&str],
    block_dynamic_obfuscation: bool,
) -> bool {
    if is_dot(tokens.get(pos))
        && matches!(tokens.get(pos + 1), Some(EvalTok::Ident(m)) if names.contains(&m.as_str()))
    {
        return true;
    }
    let p = skip_opt_dot(tokens, pos);
    if tokens.get(p) != Some(&EvalTok::LBracket) {
        return false;
    }
    let Some(end) = find_matching_bracket_end(tokens, p) else {
        return block_dynamic_obfuscation;
    };
    if end == p + 3
        && let Some(EvalTok::Str(s)) = tokens.get(p + 1)
    {
        return names.contains(&s.as_str());
    }
    block_dynamic_obfuscation && slice_has_dynamic_key_obfuscation(&tokens[p + 1..end - 1])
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
    if matches!(tokens.get(rhs), Some(EvalTok::Ident(g)) if GLOBAL_HOSTS.contains(&g.as_str()))
        && is_dot(tokens.get(rhs + 1))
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

fn is_global_like_rhs(tokens: &[EvalTok], rhs: usize) -> bool {
    matches!(tokens.get(rhs), Some(EvalTok::Ident(g)) if GLOBAL_HOSTS.contains(&g.as_str()))
}

fn is_host_or_proto_rhs(tokens: &[EvalTok], rhs: usize, instance: &str, ctor: &str) -> bool {
    if matches!(tokens.get(rhs), Some(EvalTok::Ident(t)) if t == instance) {
        return true;
    }
    if matches!(tokens.get(rhs), Some(EvalTok::Ident(g)) if GLOBAL_HOSTS.contains(&g.as_str()))
        && is_dot(tokens.get(rhs + 1))
        && matches!(tokens.get(rhs + 2), Some(EvalTok::Ident(t)) if t == instance)
    {
        return true;
    }
    matches!(tokens.get(rhs), Some(EvalTok::Ident(t)) if t == ctor)
        && is_dot(tokens.get(rhs + 1))
        && matches!(tokens.get(rhs + 2), Some(EvalTok::Ident(p)) if p == "prototype")
}

pub(crate) fn is_blocked_cookie_evaluate_expression(expression: &str) -> bool {
    let tokens = tokenize_js_for_cookie_guard(expression);
    for i in 0..tokens.len() {
        match &tokens[i] {
            EvalTok::Ident(id) if BLOCKED_GLOBALS.contains(&id.as_str()) => return true,
            EvalTok::Ident(id) if id == "caches" && (i == 0 || !is_dot(tokens.get(i - 1))) => {
                return true;
            }
            EvalTok::Ident(id)
                if GLOBAL_HOSTS.contains(&id.as_str())
                    && matches_member_in_set(&tokens, i + 1, BLOCKED_GLOBAL_PROPS, true) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if id == "Storage"
                    && ((is_dot(tokens.get(i + 1))
                        && matches!(tokens.get(i + 2), Some(EvalTok::Ident(p)) if p == "prototype"))
                        || (tokens.get(i + 1) == Some(&EvalTok::LBracket)
                            && matches!(tokens.get(i + 2), Some(EvalTok::Str(p)) if p == "prototype"))) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if id == "navigator"
                    && matches_member_in_set(&tokens, i + 1, &["credentials"], true) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if id == "Navigator"
                    && is_dot(tokens.get(i + 1))
                    && matches!(tokens.get(i + 2), Some(EvalTok::Ident(p)) if p == "prototype")
                    && matches_member_in_set(&tokens, i + 3, &["credentials"], true) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if id == "performance"
                    && matches_member_in_set(&tokens, i + 1, BLOCKED_PERF_METHODS, true) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if id == "Performance"
                    && is_dot(tokens.get(i + 1))
                    && matches!(tokens.get(i + 2), Some(EvalTok::Ident(p)) if p == "prototype")
                    && matches_member_in_set(&tokens, i + 3, BLOCKED_PERF_METHODS, true) =>
            {
                return true;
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
                    && (paren_args_contain_any_str(&tokens, open_paren, BLOCKED_REFLECT_PROPS)
                        || paren_args_have_obfuscated_sensitive_lookup(&tokens, open_paren))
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
                    && (paren_args_contain_any_str(&tokens, open_paren, BLOCKED_REFLECT_PROPS)
                        || paren_args_have_obfuscated_sensitive_lookup(&tokens, open_paren))
                {
                    return true;
                }
                if let Some(open_paren) =
                    match_method_after(&tokens, i + 1, &["getOwnPropertyDescriptors"])
                    && paren_args_contain_any_ident(&tokens, open_paren, SENSITIVE_PROTO_TARGETS)
                {
                    return true;
                }
            }
            EvalTok::Ident(id) if id == "__lookupGetter__" || id == "__lookupSetter__" => {
                if paren_args_contain_any_str(&tokens, i + 1, BLOCKED_REFLECT_PROPS) {
                    return true;
                }
                if let Some(end) = find_matching_paren_end(&tokens, i + 1)
                    && slice_has_dynamic_key_obfuscation(&tokens[i + 2..end - 1])
                {
                    return true;
                }
            }
            EvalTok::LBrace => {
                let mut depth = 1usize;
                let mut saw_cookie = false;
                let mut saw_global_blocked = false;
                let mut saw_credentials = false;
                let mut saw_perf = false;
                let mut saw_dynamic_computed_key = false;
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
                        EvalTok::LBracket => {
                            let is_const_str =
                                find_matching_bracket_end(&tokens, j).is_some_and(|b_end| {
                                    b_end == j + 3
                                        && matches!(tokens.get(j + 1), Some(EvalTok::Str(_)))
                                });
                            if !is_const_str {
                                saw_dynamic_computed_key = true;
                            }
                        }
                        EvalTok::Ident(id) | EvalTok::Str(id) => {
                            if id == "cookie" {
                                saw_cookie = true;
                            }
                            if BLOCKED_GLOBAL_PROPS.contains(&id.as_str()) {
                                saw_global_blocked = true;
                            }
                            if id == "credentials" {
                                saw_credentials = true;
                            }
                            if BLOCKED_PERF_METHODS.contains(&id.as_str()) {
                                saw_perf = true;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                if tokens.get(j) == Some(&EvalTok::RBrace)
                    && tokens.get(j + 1) == Some(&EvalTok::Eq)
                {
                    let rhs = j + 2;
                    if (saw_cookie || saw_dynamic_computed_key)
                        && is_document_like_rhs(&tokens, rhs)
                    {
                        return true;
                    }
                    if (saw_global_blocked || saw_dynamic_computed_key)
                        && is_global_like_rhs(&tokens, rhs)
                    {
                        return true;
                    }
                    if (saw_credentials || saw_dynamic_computed_key)
                        && is_host_or_proto_rhs(&tokens, rhs, "navigator", "Navigator")
                    {
                        return true;
                    }
                    if (saw_perf || saw_dynamic_computed_key)
                        && is_host_or_proto_rhs(&tokens, rhs, "performance", "Performance")
                    {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}
