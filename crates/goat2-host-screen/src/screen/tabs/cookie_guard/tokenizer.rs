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
    /// `;`
    Semi,
    /// `==`, `===`, `!=`, `!==`, `<=` or `>=`
    Compare,
    /// The `#` of a private name.
    Hash,
    Num,
    TmplStart,
    TmplExprStart,
    TmplExprEnd,
    TmplEnd,
    Other,
}

/// Up to max hex digits taken from chars; None (nothing taken) unless there are at least min.
fn take_hex(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    min: usize,
    max: usize,
) -> Option<u32> {
    let mut ahead = chars.clone();
    let mut value = 0;
    let mut count = 0;
    while count < max
        && let Some(digit) = ahead.peek().and_then(|c| c.to_digit(16))
    {
        value = value * 16 + digit;
        count += 1;
        ahead.next();
    }
    (count >= min).then(|| {
        *chars = ahead;
        value
    })
}

/// The code point after a backslash and a u: four hex digits (two escapes for a surrogate pair) or
/// one to six in braces.
fn take_unicode(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<char> {
    if chars.peek() == Some(&'{') {
        let mut ahead = chars.clone();
        ahead.next();
        while ahead.peek() == Some(&'0') {
            ahead.next();
        }
        let value = take_hex(&mut ahead, 0, 6)?;
        if ahead.next() != Some('}') {
            return None;
        }
        *chars = ahead;
        return char::from_u32(value);
    }
    let unit = take_hex(chars, 4, 4)?;
    if (0xD800..0xDC00).contains(&unit) {
        let mut ahead = chars.clone();
        if ahead.next() == Some('\\')
            && ahead.next() == Some('u')
            && let Some(low) = take_hex(&mut ahead, 4, 4)
            && (0xDC00..0xE000).contains(&low)
        {
            *chars = ahead;
            return char::from_u32(0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00));
        }
    }
    Some(char::from_u32(unit).unwrap_or(char::REPLACEMENT_CHARACTER))
}

/// The text a JavaScript string, template chunk or identifier stands for: every escape V8 reads, so no
/// spelling of a name (hex, unicode, octal, a line continuation, a backslash before a plain letter) hides it.
fn decode_js_escapes(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(escaped) = chars.next() else {
            out.push(c);
            break;
        };
        match escaped {
            'b' => out.push('\u{8}'),
            'f' => out.push('\u{c}'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'v' => out.push('\u{b}'),
            // A line continuation stands for nothing.
            '\r' => {
                chars.next_if_eq(&'\n');
            }
            '\n' | '\u{2028}' | '\u{2029}' => {}
            'x' => out.push(
                take_hex(&mut chars, 2, 2)
                    .and_then(char::from_u32)
                    .unwrap_or('x'),
            ),
            'u' => out.push(take_unicode(&mut chars).unwrap_or('u')),
            '0'..='7' => {
                let mut value = escaped.to_digit(8).unwrap_or(0);
                while value < 32
                    && let Some(digit) = chars.peek().and_then(|c| c.to_digit(8))
                {
                    value = value * 8 + digit;
                    chars.next();
                    if value >= 64 {
                        break;
                    }
                }
                out.push(char::from_u32(value).unwrap_or('0'));
            }
            other => out.push(other),
        }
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

/// The tokens of an expression, and whether a `/` V8 may read as division or as a regular
/// expression (after `}`, an `if` head's `)`, a postfix `++`, `of`, ...) would, read as a regular
/// expression, hide a quote, a backtick, a brace or a comment opener from this tokenizer, or the
/// regular-expression scans ran out of budget: such an expression is refused.
pub(super) struct Tokenized {
    pub(super) tokens: Vec<EvalTok>,
    pub(super) ambiguous_regex: bool,
    /// The bodies of the regular expressions read in operand position. Should V8 read a division
    /// there (a token this tokenizer misreads), the body is code, so the guard judges it as code too.
    ///
    /// The flag says the literal opens where V8 can only read an operand (after an
    /// operator, an opening bracket, `return` or at the start), so its body is a pattern and never runs.
    pub(super) regex_bodies: Vec<(String, bool)>,
    /// Whether a tagged template holds an escape: its tag can use the raw text or the decoded one, so both
    /// are judged.
    pub(super) raw_tags_differ: bool,
}

/// Whether a template after this token may have a tag; a keyword before it counts too, which only costs a
/// second look.
fn may_be_tag(tok: Option<&EvalTok>) -> bool {
    matches!(
        tok,
        Some(
            EvalTok::Ident(_)
                | EvalTok::RParen
                | EvalTok::RBracket
                | EvalTok::RBrace
                | EvalTok::Str(_)
                | EvalTok::TmplEnd
        )
    )
}

/// JS line terminators (ECMA-262 LineTerminator).
fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// JS white space and line terminators: ASCII, every Unicode space (NBSP, U+202F, ...) and the BOM.
fn is_js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{FEFF}'
}

/// Words after which a `/` starts a regular expression, not a division.
const REGEX_AFTER_WORDS: &[&str] = &[
    "return",
    "typeof",
    "void",
    "delete",
    "in",
    "instanceof",
    "new",
    "case",
    "do",
    "else",
    "throw",
    "extends",
];
/// Words that are keywords or plain names depending on context (`var of = 1; of / 2`): a `/` after
/// one is ambiguous.
const AMBIGUOUS_WORDS: &[&str] = &["of", "await", "yield"];
/// Words whose `(...)` head may be followed by a regular expression statement (`if (x) /re/`).
const CONTROL_HEAD_WORDS: &[&str] = &["if", "while", "for", "with"];
/// ASCII characters lexed as operators (the `Other` tokens after which a `/` starts an operand).
/// Any other character left over (`#`, `@`, a lone backslash, a control character) makes a `/` after it
/// ambiguous.
const OPERATOR_CHARS: &[char] = &[';', '!', '&', '|', '?', '*', '%', '^', '~', '<', '>', '-'];

/// Whether a character continues an identifier: ASCII letters, digits, `_` and `$`, and every
/// non-ASCII character that is not white space (V8 has no non-ASCII punctuators, so outside strings,
/// comments and regular expressions such a character is a name or a syntax error).
fn is_ident_part(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$' || (!c.is_ascii() && !is_js_space(c))
}

/// What a regular-expression read from a `/` found.
enum RegexScan {
    /// A literal: the index past its flags, and its body.
    Literal(usize, String),
    /// A line ended first: not a regular expression.
    NotRegex,
    /// The scan budget ran out (a long line of unterminated scans): refused.
    Exhausted,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct GuardWork {
    pub(super) tokenize_chars: usize,
    pub(super) regex_scan_steps: usize,
    pub(super) classify_calls: usize,
}

#[cfg(test)]
impl GuardWork {
    pub(super) fn total(self) -> usize {
        self.tokenize_chars + self.regex_scan_steps + self.classify_calls
    }
}

#[cfg(test)]
thread_local! {
    static GUARD_WORK: std::cell::Cell<GuardWork> = const { std::cell::Cell::new(GuardWork {
        tokenize_chars: 0,
        regex_scan_steps: 0,
        classify_calls: 0,
    }) };
}

#[cfg(test)]
pub(super) fn reset_guard_work() {
    GUARD_WORK.with(|cell| cell.set(GuardWork::default()));
}

#[cfg(test)]
pub(super) fn guard_work() -> GuardWork {
    GUARD_WORK.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(super) fn record_classify_call() {
    GUARD_WORK.with(|cell| {
        let mut w = cell.get();
        w.classify_calls += 1;
        cell.set(w);
    });
}

#[cfg(test)]
fn record_tokenize_chars(n: usize) {
    GUARD_WORK.with(|cell| {
        let mut w = cell.get();
        w.tokenize_chars += n;
        cell.set(w);
    });
}

#[cfg(test)]
fn record_regex_scan_step() {
    GUARD_WORK.with(|cell| {
        let mut w = cell.get();
        w.regex_scan_steps += 1;
        cell.set(w);
    });
}

/// Reads a regular expression literal whose `/` is at `start`, spending `budget` per character so
/// the scans of one expression stay linear.
fn scan_regex(chars: &[char], start: usize, budget: &mut usize) -> RegexScan {
    let mut j = start + 1;
    let mut in_class = false;
    while j < chars.len() {
        if *budget == 0 {
            return RegexScan::Exhausted;
        }
        *budget -= 1;
        #[cfg(test)]
        record_regex_scan_step();
        let c = chars[j];
        if is_line_terminator(c) {
            return RegexScan::NotRegex;
        }
        if c == '\\' {
            if chars
                .get(j + 1)
                .is_some_and(|&next| is_line_terminator(next))
            {
                return RegexScan::NotRegex;
            }
            j += 2;
            continue;
        }
        match c {
            '[' => in_class = true,
            ']' => in_class = false,
            '/' if !in_class => {
                let body: String = chars[start + 1..j].iter().collect();
                j += 1;
                while j < chars.len()
                    && (chars[j].is_ascii_alphanumeric() || chars[j] == '_' || chars[j] == '$')
                {
                    j += 1;
                }
                return RegexScan::Literal(j, body);
            }
            _ => {}
        }
        j += 1;
    }
    RegexScan::NotRegex
}

/// With `raw_tags`, a tagged template reads as its raw text, as `String.raw` gives it.
pub(super) fn tokenize_js_for_cookie_guard(expression: &str, raw_tags: bool) -> Tokenized {
    let chars: Vec<char> = expression.chars().collect();
    let len = chars.len();
    #[cfg(test)]
    record_tokenize_chars(len);
    let mut raw_tokens: Vec<EvalTok> = Vec::new();
    let mut template_brace_stack: Vec<usize> = Vec::new();
    let mut brace_depth: usize = 0;
    let mut i = 0;
    let mut ambiguous_regex = false;
    let mut regex_bodies: Vec<(String, bool)> = Vec::new();
    let mut regex_budget = len.saturating_mul(4).saturating_add(4096);
    // The raw token index of the last regular expression literal (a `/` after one is a division).
    let mut last_regex: Option<usize> = None;
    // The raw token index of the last `++` / `--` (postfix: division; prefix before `/`: invalid).
    let mut last_incdec: Option<usize> = None;
    // The raw token index of the last character this tokenizer does not know (`#`, `@`, ...).
    let mut last_unknown: Option<usize> = None;
    // Per open `(`: whether it opens an `if` / `while` / `for` / `with` head; and for the last `)`.
    let mut paren_heads: Vec<bool> = Vec::new();
    let mut last_rparen_head = false;
    // Only white space and comments since the last line terminator (an HTML-like `-->` comment).
    let mut line_start = true;

    // Per template open in a substitution: whether it may have a tag.
    let mut template_tags: Vec<bool> = Vec::new();
    let mut raw_tags_differ = false;

    let scan_template_chunk = |i: &mut usize,
                               raw_tokens: &mut Vec<EvalTok>,
                               template_brace_stack: &mut Vec<usize>,
                               template_tags: &mut Vec<bool>,
                               brace_depth: &mut usize,
                               tagged: bool,
                               raw_tags_differ: &mut bool| {
        let mut buf = String::new();
        let mut substitution = false;
        while *i < len {
            let c = chars[*i];
            if c == '\\' && *i + 1 < len {
                buf.push(c);
                buf.push(chars[*i + 1]);
                *i += 2;
                continue;
            }
            if c == '$' && chars.get(*i + 1) == Some(&'{') {
                *i += 2;
                substitution = true;
                break;
            }
            *i += 1;
            if c == '`' {
                break;
            }
            buf.push(c);
        }
        *raw_tags_differ |= tagged && buf.contains('\\');
        let text = if tagged && raw_tags {
            buf
        } else {
            decode_js_escapes(&buf)
        };
        raw_tokens.push(EvalTok::Str(text));
        if substitution {
            raw_tokens.push(EvalTok::TmplExprStart);
            template_brace_stack.push(*brace_depth);
            template_tags.push(tagged);
            *brace_depth += 1;
        } else {
            raw_tokens.push(EvalTok::TmplEnd);
        }
    };

    while i < len {
        let ch = chars[i];
        if is_js_space(ch) {
            if is_line_terminator(ch) {
                line_start = true;
            }
            i += 1;
            continue;
        }
        // Single-line comments: `//`, the HTML-like `<!--` anywhere and `-->` at a line start (V8
        // reads both in a classic script); each ends at any line terminator, U+2028 and U+2029 too.
        let line_comment = (ch == '/' && chars.get(i + 1) == Some(&'/'))
            || (ch == '<' && chars[i..].starts_with(&['<', '!', '-', '-']))
            || (line_start && ch == '-' && chars[i..].starts_with(&['-', '-', '>']));
        if line_comment {
            while i < len && !is_line_terminator(chars[i]) {
                i += 1;
            }
            continue;
        }
        if ch == '/' && i + 1 < len && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < len && !(chars[i] == '*' && chars[i + 1] == '/') {
                if is_line_terminator(chars[i]) {
                    line_start = true;
                }
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        line_start = false;
        if ch == '/' {
            let dotted = matches!(
                raw_tokens
                    .len()
                    .checked_sub(2)
                    .and_then(|p| raw_tokens.get(p)),
                Some(EvalTok::Dot | EvalTok::OptDot)
            );
            let last_index = raw_tokens.len().checked_sub(1);
            let just_after = |marker: Option<usize>| marker.is_some() && marker == last_index;
            // Division, regular expression, or either (V8 decides by a grammar this tokenizer lacks).
            let (operand, ambiguous) = if just_after(last_regex) {
                (false, false)
            } else if just_after(last_incdec) || just_after(last_unknown) {
                (false, true)
            } else {
                match raw_tokens.last() {
                    Some(EvalTok::Ident(word)) if !dotted => {
                        if AMBIGUOUS_WORDS.contains(&word.as_str()) {
                            (false, true)
                        } else {
                            (REGEX_AFTER_WORDS.contains(&word.as_str()), false)
                        }
                    }
                    Some(
                        EvalTok::Ident(_)
                        | EvalTok::Num
                        | EvalTok::Str(_)
                        | EvalTok::RBracket
                        | EvalTok::TmplEnd,
                    ) => (false, false),
                    Some(EvalTok::RParen) => (false, last_rparen_head),
                    Some(EvalTok::RBrace) => (false, true),
                    _ => (true, false),
                }
            };
            if operand || ambiguous {
                match scan_regex(&chars, i, &mut regex_budget) {
                    RegexScan::Exhausted => ambiguous_regex = true,
                    RegexScan::Literal(end, body) if operand => {
                        let only_operand = match raw_tokens.last() {
                            // `1./x/1` divides, and a keyword the list above misjudges might.
                            Some(EvalTok::Dot | EvalTok::OptDot) => false,
                            Some(EvalTok::Ident(word)) => word == "return",
                            _ => true,
                        };
                        raw_tokens.push(EvalTok::Other);
                        last_regex = Some(raw_tokens.len() - 1);
                        regex_bodies.push((body, only_operand));
                        i = end;
                        continue;
                    }
                    // Read here as a division; a regular expression reading would hide text.
                    RegexScan::Literal(_, body)
                        if body.contains(['\'', '"', '`', '{', '}'])
                            || body.contains("/*")
                            || body.contains("//")
                            || body.contains("<!--") =>
                    {
                        ambiguous_regex = true;
                    }
                    // An operand `/` with no closing `/` on its line: V8 refuses it, unless the
                    // `/` is in fact a division, so the rest is read as code.
                    RegexScan::Literal(..) | RegexScan::NotRegex => {}
                }
            }
            raw_tokens.push(EvalTok::Other);
            i += 1;
            continue;
        }
        if ch == '(' {
            // A keyword read as a word (not a member such as `a.if`); `for await (` is a head too.
            let word_at = |back: usize| {
                let at = raw_tokens.len().checked_sub(back)?;
                let dotted = at > 0
                    && matches!(raw_tokens.get(at - 1), Some(EvalTok::Dot | EvalTok::OptDot));
                match raw_tokens.get(at) {
                    Some(EvalTok::Ident(word)) if !dotted => Some(word.as_str()),
                    _ => None,
                }
            };
            let head = word_at(1).is_some_and(|word| CONTROL_HEAD_WORDS.contains(&word))
                || (word_at(1) == Some("await") && word_at(2) == Some("for"));
            paren_heads.push(head);
            raw_tokens.push(EvalTok::LParen);
            i += 1;
            continue;
        }
        if ch == ')' {
            // An unbalanced `)` may close anything: ambiguous.
            last_rparen_head = paren_heads.pop().unwrap_or(true);
            raw_tokens.push(EvalTok::RParen);
            i += 1;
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
            let tagged = may_be_tag(raw_tokens.last());
            raw_tokens.push(EvalTok::TmplStart);
            scan_template_chunk(
                &mut i,
                &mut raw_tokens,
                &mut template_brace_stack,
                &mut template_tags,
                &mut brace_depth,
                tagged,
                &mut raw_tags_differ,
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
                let tagged = template_tags.pop().unwrap_or(true);
                scan_template_chunk(
                    &mut i,
                    &mut raw_tokens,
                    &mut template_brace_stack,
                    &mut template_tags,
                    &mut brace_depth,
                    tagged,
                    &mut raw_tags_differ,
                );
                continue;
            }
            brace_depth = brace_depth.saturating_sub(1);
            raw_tokens.push(EvalTok::RBrace);
            i += 1;
            continue;
        }
        // Identifiers may use any non-ASCII character (`var é = 1`, `℘`), as V8 reads them.
        if (is_ident_part(ch) && !ch.is_ascii_digit()) || ch == '\\' {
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
                if is_ident_part(c) {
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
                last_unknown = Some(raw_tokens.len() - 1);
            }
            continue;
        }
        if ch.is_ascii_digit() {
            // One number: digits, hex, exponents, a BigInt `n`, and one fraction dot (`1.` too).
            let number_part = |c: char| c.is_ascii_alphanumeric() || c == '_';
            while i < len && number_part(chars[i]) {
                i += 1;
            }
            if i < len && chars[i] == '.' && chars.get(i + 1) != Some(&'.') {
                i += 1;
                while i < len && number_part(chars[i]) {
                    i += 1;
                }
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
        // `++` / `--` as one token, so a postfix one is known even with a comment before a `/`.
        if (ch == '+' || ch == '-') && chars.get(i + 1) == Some(&ch) {
            raw_tokens.push(EvalTok::Other);
            last_incdec = Some(raw_tokens.len() - 1);
            i += 2;
            continue;
        }
        if matches!(ch, '=' | '!' | '<' | '>') && i + 1 < len && chars[i + 1] == '=' {
            i += if i + 2 < len && chars[i + 2] == '=' {
                3
            } else {
                2
            };
            raw_tokens.push(EvalTok::Compare);
            continue;
        }
        let tok = match ch {
            '.' => EvalTok::Dot,
            '[' => EvalTok::LBracket,
            ']' => EvalTok::RBracket,
            '=' => EvalTok::Eq,
            '+' => EvalTok::Plus,
            ',' => EvalTok::Comma,
            ':' => EvalTok::Colon,
            ';' => EvalTok::Semi,
            '#' => EvalTok::Hash,
            _ => EvalTok::Other,
        };
        if tok == EvalTok::Hash || (tok == EvalTok::Other && !OPERATOR_CHARS.contains(&ch)) {
            last_unknown = Some(raw_tokens.len());
        }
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
    Tokenized {
        tokens: collapse_string_concat(tokens).0,
        ambiguous_regex,
        regex_bodies,
        raw_tags_differ,
    }
}
