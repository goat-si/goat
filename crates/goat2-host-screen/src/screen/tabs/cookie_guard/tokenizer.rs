//! Linear-time O(N) JS tokenizer with constant-template and string-concat folding for `cookie_guard`.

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
    Comma,
    Colon,
    Arrow,
    Num,
    TmplStart,
    TmplExprStart,
    TmplExprEnd,
    TmplEnd,
    Other,
}

fn decode_js_escapes(raw: &str) -> String {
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
        if ch.is_ascii_whitespace() {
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
        if ch.is_ascii_digit() {
            while i < len && (chars[i].is_ascii_digit() || chars[i] == '_') {
                i += 1;
            }
            raw_tokens.push(EvalTok::Num);
            continue;
        }
        if ch == '?' && i + 1 < len && chars[i + 1] == '.' {
            raw_tokens.push(EvalTok::OptDot);
            i += 2;
            continue;
        }
        if ch == '=' && i + 1 < len && chars[i + 1] == '>' {
            raw_tokens.push(EvalTok::Arrow);
            i += 2;
            continue;
        }
        if matches!(ch, '=' | '!' | '<' | '>') && i + 1 < len && chars[i + 1] == '=' {
            i += if i + 2 < len && chars[i + 2] == '=' {
                3
            } else {
                2
            };
            raw_tokens.push(EvalTok::Other);
            continue;
        }
        let tok = match ch {
            '.' => EvalTok::Dot,
            '[' => EvalTok::LBracket,
            ']' => EvalTok::RBracket,
            '(' => EvalTok::LParen,
            ')' => EvalTok::RParen,
            '=' => EvalTok::Eq,
            '+' => EvalTok::Plus,
            ',' => EvalTok::Comma,
            ':' => EvalTok::Colon,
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
