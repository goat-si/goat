//! Refuses theme CSS that could load a file from anywhere but the stylesheet itself.
//!
//! A tokenizer after CSS Syntax Level 3 (section 4), so a load cannot hide behind a comment, a string, an escape or
//! an unquoted url. url() may hold only a data: value or a #id. The guard runs on the CSS as it was sent and again on
//! the text that is stored, which is what a browser reads. What CSS may style is the sanitizer's job
//! ([super::sanitizer]).

use goat2_contracts::{CssSanitizerErrorCode, CssSanitizerRejection, THEME_CSS_MAX_BYTES};

/// Functions that load or paint something else, whatever their arguments.
const LOADING_FUNCTIONS: &[&str] = &[
    "src",
    "image",
    "image-set",
    "cross-fade",
    "element",
    "paint",
    "expression",
    "url-prefix",
    "domain",
];
/// At-rules that load a file or exist to name one.
const LOADING_AT_RULES: &[&str] = &["import", "font-face", "namespace", "document"];

/// Deepest nesting of brackets, and most at-rules: real themes stay far below, and the checks after this one
/// rescan each level.
const MAX_DEPTH: usize = 32;
const MAX_AT_RULES: usize = 256;

/// Checks the CSS, sanitizes it, and checks the result: the one way theme CSS enters the settings.
pub fn checked_theme_css(css: &str) -> Result<String, CssSanitizerRejection> {
    refuse_remote_loads(css)?;
    let stored = super::sanitizer::sanitize_css(css)?;
    refuse_remote_loads(&stored)?;
    Ok(stored)
}

/// Ok when nothing in the CSS can load a file.
pub fn refuse_remote_loads(css: &str) -> Result<(), CssSanitizerRejection> {
    if css.len() > THEME_CSS_MAX_BYTES {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssTooLarge,
            "Theme CSS exceeds the maximum allowed size.",
            Some(format!("at most {THEME_CSS_MAX_BYTES} bytes")),
        ));
    }
    Lexer {
        chars: preprocess(css),
        at: 0,
        in_at_prelude: false,
        at_rules: 0,
        open: Vec::new(),
    }
    .run()
}

/// Section 3.3: newlines become \n and NUL becomes U+FFFD.
fn preprocess(css: &str) -> Vec<char> {
    let mut out = Vec::with_capacity(css.len());
    let mut chars = css.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                '\n'
            }
            '\x0c' => '\n',
            '\0' => '\u{FFFD}',
            c => c,
        });
    }
    out
}

fn blocked(what: impl Into<String>) -> CssSanitizerRejection {
    CssSanitizerRejection::new(
        CssSanitizerErrorCode::DisallowedResourceUrl,
        "Theme CSS cannot load files: url() takes only a data: value or a #id.",
        Some(what.into()),
    )
}

fn malformed(what: &str) -> CssSanitizerRejection {
    CssSanitizerRejection::new(CssSanitizerErrorCode::CssParseError, what, None)
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || !c.is_ascii()
}

fn is_name(c: char) -> bool {
    is_name_start(c) || c.is_ascii_digit() || c == '-'
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n')
}

fn without_vendor_prefix(name: &str) -> &str {
    ["-webkit-", "-moz-", "-ms-", "-o-"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
        .unwrap_or(name)
}

struct Name {
    /// Escapes decoded, ASCII lower case.
    text: String,
    escaped: bool,
}

struct Lexer {
    chars: Vec<char>,
    at: usize,
    /// Between an at-keyword and its { or ;, where no escape is accepted.
    in_at_prelude: bool,
    at_rules: usize,
    open: Vec<char>,
}

impl Lexer {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.at + ahead).copied()
    }

    fn run(mut self) -> Result<(), CssSanitizerRejection> {
        while let Some(c) = self.peek(0) {
            match c {
                '/' if self.peek(1) == Some('*') => self.comment()?,
                '"' | '\'' => {
                    self.string(c)?;
                }
                '@' if self.starts_name(1) => {
                    self.at += 1;
                    self.at_rule()?;
                }
                '#' if self.peek(1).is_some_and(is_name) || self.valid_escape(1) => {
                    self.at += 1;
                    self.name()?;
                }
                '{' | '(' | '[' => {
                    self.open.push(c);
                    if self.open.len() > MAX_DEPTH {
                        return Err(malformed("Theme CSS is nested too deeply."));
                    }
                    self.in_at_prelude &= c != '{';
                    self.at += 1;
                }
                '}' | ')' | ']' => {
                    let opened = match c {
                        '}' => '{',
                        ')' => '(',
                        _ => '[',
                    };
                    if self.open.pop() != Some(opened) {
                        return Err(malformed("Theme CSS has an unbalanced bracket."));
                    }
                    self.at += 1;
                }
                ';' => {
                    self.in_at_prelude = false;
                    self.at += 1;
                }
                _ if self.starts_number() => self.number()?,
                _ if self.starts_name(0) => self.name_or_function()?,
                '\\' => return Err(malformed("Theme CSS has a broken escape.")),
                _ => self.at += 1,
            }
        }
        if self.open.is_empty() {
            Ok(())
        } else {
            Err(malformed("Theme CSS ends inside an open block."))
        }
    }

    fn comment(&mut self) -> Result<(), CssSanitizerRejection> {
        self.at += 2;
        while self.at < self.chars.len() {
            if self.peek(0) == Some('*') && self.peek(1) == Some('/') {
                self.at += 2;
                return Ok(());
            }
            self.at += 1;
        }
        Err(malformed("Theme CSS ends inside a comment."))
    }

    /// Section 4.3.8: a backslash not followed by a newline (or the end).
    fn valid_escape(&self, ahead: usize) -> bool {
        self.peek(ahead) == Some('\\') && self.peek(ahead + 1).is_some_and(|c| c != '\n')
    }

    /// Section 4.3.9.
    fn starts_name(&self, ahead: usize) -> bool {
        match self.peek(ahead) {
            Some('-') => {
                self.peek(ahead + 1)
                    .is_some_and(|c| is_name_start(c) || c == '-')
                    || self.valid_escape(ahead + 1)
            }
            Some('\\') => self.valid_escape(ahead),
            Some(c) => is_name_start(c),
            None => false,
        }
    }

    /// Section 4.3.10.
    fn starts_number(&self) -> bool {
        let digit = |ahead| self.peek(ahead).is_some_and(|c| c.is_ascii_digit());
        match self.peek(0) {
            Some('+' | '-') => digit(1) || (self.peek(1) == Some('.') && digit(2)),
            Some('.') => digit(1),
            Some(c) => c.is_ascii_digit(),
            None => false,
        }
    }

    /// A number with its unit. The unit is a name of its own, never a function.
    fn number(&mut self) -> Result<(), CssSanitizerRejection> {
        if matches!(self.peek(0), Some('+' | '-')) {
            self.at += 1;
        }
        self.digits();
        if self.peek(0) == Some('.') && self.peek(1).is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
            self.digits();
        }
        if matches!(self.peek(0), Some('e' | 'E')) {
            let sign = usize::from(matches!(self.peek(1), Some('+' | '-')));
            if self.peek(1 + sign).is_some_and(|c| c.is_ascii_digit()) {
                self.at += 1 + sign;
                self.digits();
            }
        }
        if self.starts_name(0) {
            self.name()?;
        }
        Ok(())
    }

    fn digits(&mut self) {
        while self.peek(0).is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
    }

    /// Section 4.3.7, after the backslash.
    fn escape(&mut self) -> Option<char> {
        let first = self.peek(0)?;
        if !first.is_ascii_hexdigit() {
            self.at += 1;
            return Some(first);
        }
        let mut code = 0u32;
        for _ in 0..6 {
            let Some(digit) = self.peek(0).and_then(|c| c.to_digit(16)) else {
                break;
            };
            code = code * 16 + digit;
            self.at += 1;
        }
        if self.peek(0).is_some_and(is_space) {
            self.at += 1;
        }
        Some(
            char::from_u32(code)
                .filter(|c| *c != '\0')
                .unwrap_or('\u{FFFD}'),
        )
    }

    fn name(&mut self) -> Result<Name, CssSanitizerRejection> {
        let mut name = Name {
            text: String::new(),
            escaped: false,
        };
        while let Some(c) = self.peek(0) {
            if is_name(c) {
                name.text.push(c.to_ascii_lowercase());
                self.at += 1;
            } else if self.valid_escape(0) {
                self.at += 1;
                name.escaped = true;
                name.text
                    .extend(self.escape().map(|c| c.to_ascii_lowercase()));
            } else {
                break;
            }
        }
        if name.escaped && self.in_at_prelude {
            return Err(blocked("an at-rule cannot contain a backslash"));
        }
        Ok(name)
    }

    fn at_rule(&mut self) -> Result<(), CssSanitizerRejection> {
        self.in_at_prelude = true;
        self.at_rules += 1;
        if self.at_rules > MAX_AT_RULES {
            return Err(malformed("Theme CSS has too many at-rules."));
        }
        let name = self.name()?;
        if LOADING_AT_RULES.contains(&without_vendor_prefix(&name.text)) {
            return Err(blocked(format!("@{}", name.text)));
        }
        Ok(())
    }

    fn name_or_function(&mut self) -> Result<(), CssSanitizerRejection> {
        let name = self.name()?;
        if self.peek(0) != Some('(') {
            return Ok(());
        }
        if name.text == "url" {
            if name.escaped {
                return Err(blocked("url() cannot be written with a backslash"));
            }
            self.at += 1;
            return self.url();
        }
        if LOADING_FUNCTIONS.contains(&without_vendor_prefix(&name.text)) {
            return Err(blocked(format!("{}()", name.text)));
        }
        // The bracket itself is counted by the main loop.
        Ok(())
    }

    /// After "url(": one quoted or unquoted value and the closing bracket, nothing else.
    fn url(&mut self) -> Result<(), CssSanitizerRejection> {
        self.spaces();
        let value = match self.peek(0) {
            Some(quote @ ('"' | '\'')) => {
                let (value, escaped) = self.string(quote)?;
                if escaped {
                    return Err(blocked("a url cannot contain a backslash"));
                }
                value
            }
            _ => self.unquoted_url()?,
        };
        self.spaces();
        if self.peek(0) != Some(')') {
            return Err(blocked("url() takes one value"));
        }
        self.at += 1;
        // Compared as written: a url parser would skip control characters, so none may come first.
        let is_data = value
            .get(..5)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"));
        if is_data || (value.starts_with('#') && value.len() > 1) {
            Ok(())
        } else {
            Err(blocked("url() that is not data: or #id"))
        }
    }

    /// Section 4.3.6. A comment inside is part of the value, and what makes a bad-url token is refused.
    fn unquoted_url(&mut self) -> Result<String, CssSanitizerRejection> {
        let mut value = String::new();
        while let Some(c) = self.peek(0) {
            match c {
                ')' => break,
                c if is_space(c) => break,
                '\\' => return Err(blocked("a url cannot contain a backslash")),
                '"' | '\'' | '(' => return Err(blocked("a url with this character needs quotes")),
                c if c.is_control() => return Err(blocked("a url with a control character")),
                c => {
                    value.push(c);
                    self.at += 1;
                }
            }
        }
        Ok(value)
    }

    fn spaces(&mut self) {
        while self.peek(0).is_some_and(is_space) {
            self.at += 1;
        }
    }

    /// The string's text and whether it held a backslash.
    fn string(&mut self, quote: char) -> Result<(String, bool), CssSanitizerRejection> {
        self.at += 1;
        let mut text = String::new();
        let mut escaped = false;
        while let Some(c) = self.peek(0) {
            self.at += 1;
            match c {
                c if c == quote => {
                    if escaped && self.in_at_prelude {
                        return Err(blocked("an at-rule cannot contain a backslash"));
                    }
                    return Ok((text, escaped));
                }
                '\n' => return Err(malformed("Theme CSS has a string that is not closed.")),
                '\\' => {
                    escaped = true;
                    if self.peek(0) == Some('\n') {
                        self.at += 1;
                    } else {
                        text.extend(self.escape());
                    }
                }
                c => text.push(c),
            }
        }
        Err(malformed("Theme CSS ends inside a string."))
    }
}

#[cfg(test)]
#[path = "css_guard_tests.rs"]
mod tests;
