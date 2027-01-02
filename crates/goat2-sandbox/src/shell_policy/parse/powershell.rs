//! PowerShell leading-invocation classifier for [super::super::ShellPolicy].
//!
//! Strips leading `<# ... #>` block comments and `# ...` line comments, recognizes `&` and `.`
//! call operators, and unescapes single-quoted, double-quoted, and backtick-escaped executable
//! names and arguments before rule evaluation.

use super::{Command, MAX_SCRIPT_BYTES, Read, Unreadable, Word};

/// Result of classifying the leading command in a PowerShell script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PowerShellLeading {
    pub command: Option<Command>,
    /// True when the script contains additional operators, pipelines, redirections, or statements
    /// beyond the leading invocation.
    pub has_trailing_syntax: bool,
}

fn is_ps_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{206a}'..='\u{206f}' | '\u{feff}'
    )
}

fn is_ps_horizontal_space(c: char) -> bool {
    (c.is_whitespace() && !matches!(c, '\n' | '\r')) || is_ps_invisible(c)
}

fn is_ps_any_space(c: char) -> bool {
    c.is_whitespace() || is_ps_invisible(c)
}

struct PsCursor<'a> {
    src: &'a str,
    at: usize,
}

impl<'a> PsCursor<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, at: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.at..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn next_char(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.at += ch.len_utf8();
        Some(ch)
    }

    fn starts_with(&self, prefix: &str) -> bool {
        self.rest().starts_with(prefix)
    }

    /// Skip whitespace (including newlines and NBSP/ZWSP) and `# ...` / `<# ... #>` comments.
    fn skip_leading_ws_and_comments(&mut self) -> Read<()> {
        loop {
            while let Some(ch) = self.peek() {
                if is_ps_any_space(ch) {
                    self.at += ch.len_utf8();
                } else {
                    break;
                }
            }
            if self.starts_with("<#") {
                self.at += 2;
                let Some(end) = self.rest().find("#>") else {
                    return Err(Unreadable("an unclosed PowerShell block comment"));
                };
                self.at += end + 2;
                continue;
            }
            if self.peek() == Some('#') {
                while let Some(ch) = self.next_char() {
                    if ch == '\n' {
                        break;
                    }
                }
                continue;
            }
            return Ok(());
        }
    }

    /// Skip horizontal spaces, inline `<# ... #>` comments, and backtick line continuations.
    fn skip_inline_ws_and_comments(&mut self) -> Read<()> {
        loop {
            while let Some(ch) = self.peek() {
                if is_ps_horizontal_space(ch) {
                    self.at += ch.len_utf8();
                } else {
                    break;
                }
            }
            if self.starts_with("<#") {
                self.at += 2;
                let Some(end) = self.rest().find("#>") else {
                    return Err(Unreadable("an unclosed PowerShell block comment"));
                };
                self.at += end + 2;
                continue;
            }
            if self.starts_with("`\r\n") {
                self.at += 3;
                continue;
            }
            if self.starts_with("`\n") {
                self.at += 2;
                continue;
            }
            return Ok(());
        }
    }

    /// Whether `.` at the current offset is PowerShell's dot-source call operator (followed by
    /// whitespace, a comment, a quote, or another call operator) rather than a relative path like
    /// `./tool` or `.\tool`.
    fn is_dot_call_operator(&self) -> bool {
        let Some(after) = self.rest().strip_prefix('.') else {
            return false;
        };
        let Some(next) = after.chars().next() else {
            return false;
        };
        is_ps_any_space(next)
            || next == '#'
            || after.starts_with("<#")
            || matches!(next, '\'' | '"' | '&')
    }

    fn read_word(&mut self) -> Read<Option<Word>> {
        let mut text = String::new();
        let mut fixed = true;
        let mut known = None;
        let mut any = false;

        while let Some(ch) = self.peek() {
            if is_ps_any_space(ch)
                || matches!(
                    ch,
                    ';' | '|' | '\n' | '\r' | '<' | '>' | '(' | ')' | '{' | '}'
                )
            {
                break;
            }
            if self.starts_with("<#") {
                break;
            }
            if ch == '#' && !any {
                break;
            }
            if ch == '&' && !any {
                break;
            }
            any = true;
            match ch {
                '\'' => {
                    self.at += 1;
                    loop {
                        match self.next_char() {
                            None => {
                                return Err(Unreadable("an unclosed PowerShell single quote"));
                            }
                            Some('\'') => {
                                if self.peek() == Some('\'') {
                                    self.at += 1;
                                    text.push('\'');
                                } else {
                                    break;
                                }
                            }
                            Some(other) => {
                                if !is_ps_invisible(other) {
                                    text.push(other);
                                }
                            }
                        }
                    }
                }
                '"' => {
                    self.at += 1;
                    loop {
                        match self.next_char() {
                            None => {
                                return Err(Unreadable("an unclosed PowerShell double quote"));
                            }
                            Some('"') => {
                                if self.peek() == Some('"') {
                                    self.at += 1;
                                    text.push('"');
                                } else {
                                    break;
                                }
                            }
                            Some('`') => {
                                let Some(escaped) = self.next_char() else {
                                    return Err(Unreadable("an unclosed PowerShell double quote"));
                                };
                                push_ps_escape(&mut text, escaped);
                            }
                            Some('$') => {
                                known.get_or_insert(text.len());
                                fixed = false;
                                text.push('$');
                            }
                            Some(other) => {
                                if !is_ps_invisible(other) {
                                    text.push(other);
                                }
                            }
                        }
                    }
                }
                '`' => {
                    if self.starts_with("`\r\n") || self.starts_with("`\n") {
                        break;
                    }
                    self.at += 1;
                    let Some(escaped) = self.next_char() else {
                        return Err(Unreadable("a trailing PowerShell backtick"));
                    };
                    push_ps_escape(&mut text, escaped);
                }
                '$' | '@' | '*' | '?' | '[' | ']' => {
                    self.at += ch.len_utf8();
                    known.get_or_insert(text.len());
                    fixed = false;
                    text.push(ch);
                }
                other => {
                    self.at += other.len_utf8();
                    if !is_ps_invisible(other) {
                        text.push(other);
                    }
                }
            }
        }

        if !any {
            return Ok(None);
        }
        Ok(Some(Word {
            known: known.unwrap_or(text.len()),
            text,
            fixed,
            splits: false,
            number: false,
        }))
    }
}

fn push_ps_escape(out: &mut String, escaped: char) {
    match escaped {
        '0' => out.push('\0'),
        'a' => out.push('\x07'),
        'b' => out.push('\x08'),
        'f' => out.push('\x0c'),
        'n' => out.push('\n'),
        'r' => out.push('\r'),
        't' => out.push('\t'),
        'v' => out.push('\x0b'),
        other => out.push(other),
    }
}

/// Parse the leading invocation of a PowerShell script.
pub(crate) fn parse_powershell_leading_invocation(script: &str) -> Read<PowerShellLeading> {
    if script.len() > MAX_SCRIPT_BYTES {
        return Err(Unreadable("the script is too long"));
    }
    let mut cursor = PsCursor::new(script);
    cursor.skip_leading_ws_and_comments()?;
    if cursor.peek().is_none() {
        return Ok(PowerShellLeading {
            command: None,
            has_trailing_syntax: false,
        });
    }

    // Consume leading `&` / `.` call operators and any intervening whitespace or comments.
    while cursor.peek() == Some('&') || cursor.is_dot_call_operator() {
        cursor.at += 1;
        cursor.skip_leading_ws_and_comments()?;
    }

    let mut words = Vec::new();
    let mut has_trailing_syntax = false;
    loop {
        cursor.skip_inline_ws_and_comments()?;
        match cursor.peek() {
            None => break,
            Some('#') => {
                // Comment to end of line; check if further statements exist on later lines.
                while let Some(ch) = cursor.next_char() {
                    if ch == '\n' {
                        break;
                    }
                }
                cursor.skip_leading_ws_and_comments()?;
                has_trailing_syntax = cursor.peek().is_some();
                break;
            }
            Some('\n' | '\r') => {
                cursor.skip_leading_ws_and_comments()?;
                has_trailing_syntax = cursor.peek().is_some();
                break;
            }
            Some(';' | '|' | '&' | '<' | '>' | '(' | ')' | '{' | '}') => {
                has_trailing_syntax = true;
                break;
            }
            Some(_) => {
                let Some(word) = cursor.read_word()? else {
                    has_trailing_syntax = true;
                    break;
                };
                words.push(word);
                if words.len() > 4096 {
                    return Err(Unreadable("a PowerShell command has too many words"));
                }
            }
        }
    }

    Ok(PowerShellLeading {
        command: (!words.is_empty()).then_some(Command {
            words,
            ..Command::default()
        }),
        has_trailing_syntax,
    })
}
