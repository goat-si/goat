//! Bounded, linear-time JavaScript/TypeScript lexer for the static skill code scanner.

const MAX_EXCERPT_CHARS: usize = 120;
/// Maximum nested template-expression depth allowed before failing closed.
pub(super) const MAX_LEX_DEPTH: usize = 32;
/// Fixed per-file lookahead step cap for regex literal probing.
const MAX_LEX_REGEX_STEPS: usize = 500_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TokKind {
    Ident(String),
    StringLit(String),
    Dot,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Eq,
    Comma,
    Colon,
    Semi,
    TemplateExpr(Vec<Tok>),
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Tok {
    pub(super) kind: TokKind,
    pub(super) line: usize,
}

pub(super) struct LexOutput {
    pub(super) tokens: Vec<Tok>,
    pub(super) incomplete: bool,
}

impl Tok {
    pub(super) fn ident(&self) -> Option<&str> {
        match &self.kind {
            TokKind::Ident(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub(super) fn string_lit(&self) -> Option<&str> {
        match &self.kind {
            TokKind::StringLit(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn simple_piece(&self) -> Option<&str> {
        match &self.kind {
            TokKind::Ident(s) | TokKind::Other(s) => Some(s.as_str()),
            TokKind::StringLit(_) => Some("\"...\""),
            TokKind::Dot => Some("."),
            TokKind::LParen => Some("("),
            TokKind::RParen => Some(")"),
            TokKind::LBrace => Some("{"),
            TokKind::RBrace => Some("}"),
            TokKind::LBracket => Some("["),
            TokKind::RBracket => Some("]"),
            TokKind::Eq => Some("="),
            TokKind::Comma => Some(","),
            TokKind::Colon => Some(":"),
            TokKind::Semi => Some(";"),
            TokKind::TemplateExpr(_) => None,
        }
    }
}

pub(super) fn lex_js(input: &str, start_line: usize, contraction_safe: bool) -> LexOutput {
    let mut incomplete = false;
    let mut regex_probe_budget = MAX_LEX_REGEX_STEPS;
    let tokens = lex_js_bounded(
        input,
        start_line,
        contraction_safe,
        0,
        &mut regex_probe_budget,
        &mut incomplete,
    );
    LexOutput { tokens, incomplete }
}

fn lex_js_bounded(
    input: &str,
    start_line: usize,
    contraction_safe: bool,
    depth: usize,
    regex_probe_budget: &mut usize,
    incomplete: &mut bool,
) -> Vec<Tok> {
    if depth >= MAX_LEX_DEPTH {
        *incomplete = true;
        return Vec::new();
    }
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut line = start_line;
    let mut out = Vec::new();

    while i < len {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < len {
                if bytes[i] == b'\n' {
                    line += 1;
                }
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                i = len;
            }
            continue;
        }
        if b == b'/'
            && can_start_regex_literal(&out)
            && *regex_probe_budget > 0
            && let Some(after_regex) = skip_regex_literal(bytes, i, regex_probe_budget, incomplete)
        {
            i = after_regex;
            out.push(Tok {
                kind: TokKind::Other("/regex/".to_owned()),
                line,
            });
            continue;
        }
        if b == b'"' || b == b'\'' {
            if b == b'\'' && contraction_safe && i > 0 && bytes[i - 1].is_ascii_alphanumeric() {
                i += 1;
                continue;
            }
            let quote = b;
            let tok_line = line;
            i += 1;
            let mut val = String::new();
            while i < len {
                let c = bytes[i];
                if c == b'\n' {
                    line += 1;
                    i += 1;
                    break;
                }
                if c == b'\\' && i + 1 < len {
                    if bytes[i + 1] == b'\n' {
                        line += 1;
                    }
                    i += 2;
                    continue;
                }
                if c == quote {
                    i += 1;
                    break;
                }
                if c.is_ascii() {
                    val.push(c as char);
                }
                i += 1;
            }
            out.push(Tok {
                kind: TokKind::StringLit(val),
                line: tok_line,
            });
            continue;
        }
        if b == b'`' {
            let tok_line = line;
            i += 1;
            while i < len {
                let c = bytes[i];
                if c == b'\n' {
                    line += 1;
                    i += 1;
                    continue;
                }
                if c == b'\\' && i + 1 < len {
                    if bytes[i + 1] == b'\n' {
                        line += 1;
                    }
                    i += 2;
                    continue;
                }
                if c == b'`' {
                    i += 1;
                    break;
                }
                if c == b'$' && i + 1 < len && bytes[i + 1] == b'{' {
                    i += 2;
                    let expr_start = i;
                    let expr_line = line;
                    let mut brace_depth = 1usize;
                    while i < len && brace_depth > 0 {
                        match bytes[i] {
                            b'\n' => line += 1,
                            b'{' => brace_depth += 1,
                            b'}' => brace_depth -= 1,
                            b'\\' if i + 1 < len => {
                                if bytes[i + 1] == b'\n' {
                                    line += 1;
                                }
                                i += 1;
                            }
                            _ => {}
                        }
                        if brace_depth > 0 {
                            i += 1;
                        }
                    }
                    if depth + 1 >= MAX_LEX_DEPTH {
                        *incomplete = true;
                    } else if input.is_char_boundary(expr_start) && input.is_char_boundary(i) {
                        let slice = &input[expr_start..i];
                        let inner = lex_js_bounded(
                            slice,
                            expr_line,
                            false,
                            depth + 1,
                            regex_probe_budget,
                            incomplete,
                        );
                        out.push(Tok {
                            kind: TokKind::TemplateExpr(inner),
                            line: tok_line,
                        });
                    } else {
                        *incomplete = true;
                    }
                    if i < len && bytes[i] == b'}' {
                        i += 1;
                    }
                    continue;
                }
                i += 1;
            }
            continue;
        }
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            out.push(Tok {
                kind: TokKind::Ident(input[start..i].to_owned()),
                line,
            });
            continue;
        }
        let kind = match b {
            b'.' => {
                i += 1;
                TokKind::Dot
            }
            b'(' => {
                i += 1;
                TokKind::LParen
            }
            b')' => {
                i += 1;
                TokKind::RParen
            }
            b'{' => {
                i += 1;
                TokKind::LBrace
            }
            b'}' => {
                i += 1;
                TokKind::RBrace
            }
            b'[' => {
                i += 1;
                TokKind::LBracket
            }
            b']' => {
                i += 1;
                TokKind::RBracket
            }
            b',' => {
                i += 1;
                TokKind::Comma
            }
            b':' => {
                i += 1;
                TokKind::Colon
            }
            b';' => {
                i += 1;
                TokKind::Semi
            }
            b'=' => {
                if i + 1 < len && (bytes[i + 1] == b'=' || bytes[i + 1] == b'>') {
                    let end = if bytes[i + 1] == b'=' && i + 2 < len && bytes[i + 2] == b'=' {
                        i + 3
                    } else {
                        i + 2
                    };
                    let op = input[i..end].to_owned();
                    i = end;
                    TokKind::Other(op)
                } else {
                    i += 1;
                    TokKind::Eq
                }
            }
            b'!' | b'<' | b'>' if i + 1 < len && bytes[i + 1] == b'=' => {
                let end = if i + 2 < len && bytes[i + 2] == b'=' {
                    i + 3
                } else {
                    i + 2
                };
                let op = input[i..end].to_owned();
                i = end;
                TokKind::Other(op)
            }
            _ => {
                if input.is_char_boundary(i) {
                    let ch = input[i..].chars().next().unwrap_or(' ');
                    i += ch.len_utf8();
                    TokKind::Other(ch.to_string())
                } else {
                    i += 1;
                    continue;
                }
            }
        };
        out.push(Tok { kind, line });
    }
    out
}

fn can_start_regex_literal(prev: &[Tok]) -> bool {
    let Some(last) = prev.last() else {
        return true;
    };
    match &last.kind {
        TokKind::Eq
        | TokKind::LParen
        | TokKind::LBracket
        | TokKind::LBrace
        | TokKind::Comma
        | TokKind::Colon
        | TokKind::Semi => true,
        TokKind::Other(op) => !matches!(op.as_str(), "++" | "--"),
        TokKind::Ident(kw) => matches!(
            kw.as_str(),
            "return"
                | "typeof"
                | "in"
                | "of"
                | "throw"
                | "case"
                | "yield"
                | "await"
                | "void"
                | "delete"
                | "new"
        ),
        _ => false,
    }
}

/// Skips a single-line JS regex literal `/pattern/flags` within the fixed step budget.
fn skip_regex_literal(
    bytes: &[u8],
    start: usize,
    budget: &mut usize,
    incomplete: &mut bool,
) -> Option<usize> {
    let len = bytes.len();
    let mut i = start + 1;
    let mut in_class = false;
    while i < len {
        if *budget == 0 {
            *incomplete = true;
            return None;
        }
        *budget -= 1;
        let c = bytes[i];
        if c == b'\n' || c == b'\r' {
            return None;
        }
        if c == b'\\' && i + 1 < len {
            if bytes[i + 1] == b'\n' || bytes[i + 1] == b'\r' {
                return None;
            }
            i += 2;
            continue;
        }
        if c == b'[' {
            in_class = true;
        } else if c == b']' {
            in_class = false;
        } else if c == b'/' && !in_class {
            i += 1;
            while i < len && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            return Some(i);
        }
        i += 1;
    }
    None
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

pub(super) fn format_excerpt(tokens: &[Tok]) -> String {
    let mut out = String::new();
    let mut chars = 0usize;
    let _ = append_excerpt_tokens(tokens, &mut out, &mut chars);
    out
}

fn push_excerpt_str(piece: &str, out: &mut String, chars: &mut usize) -> bool {
    for ch in piece.chars() {
        if *chars >= MAX_EXCERPT_CHARS {
            out.push_str("...");
            return false;
        }
        out.push(if ch.is_control() { ' ' } else { ch });
        *chars += 1;
    }
    true
}

fn append_excerpt_tokens(tokens: &[Tok], out: &mut String, chars: &mut usize) -> bool {
    for (idx, tok) in tokens.iter().enumerate() {
        let needs_space = idx > 0
            && !matches!(
                tok.kind,
                TokKind::Dot
                    | TokKind::LParen
                    | TokKind::RParen
                    | TokKind::LBracket
                    | TokKind::RBracket
                    | TokKind::Comma
                    | TokKind::Semi
                    | TokKind::Colon
            )
            && !matches!(
                tokens[idx - 1].kind,
                TokKind::Dot | TokKind::LParen | TokKind::LBracket
            );
        if needs_space && !push_excerpt_str(" ", out, chars) {
            return false;
        }
        if let Some(piece) = tok.simple_piece() {
            if !push_excerpt_str(piece, out, chars) {
                return false;
            }
        } else if let TokKind::TemplateExpr(inner) = &tok.kind
            && (!push_excerpt_str("${", out, chars)
                || !append_excerpt_tokens(inner, out, chars)
                || !push_excerpt_str("}", out, chars))
        {
            return false;
        }
    }
    true
}
