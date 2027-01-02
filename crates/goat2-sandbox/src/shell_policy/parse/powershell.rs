//! PowerShell leading-invocation classifier for [super::super::ShellPolicy].
//!
//! Strips leading `<# ... #>` block comments and `# ...` line comments, recognizes `&` and `.`
//! call operators, and unescapes single-quoted, double-quoted, curly-quoted, and backtick-escaped
//! executable names and arguments before rule evaluation.

use super::{Command, MAX_SCRIPT_BYTES, Read, Unreadable, Word};

/// Result of classifying the leading command in a PowerShell script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PowerShellLeading {
    pub command: Option<Command>,
    /// True when the script contains additional operators, pipelines, redirections, subexpressions,
    /// or statements beyond the leading invocation.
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

/// PowerShell accepts ASCII single quote and Unicode single curly quotes as literal string delimiters.
fn is_ps_single_quote(c: char) -> bool {
    matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}')
}

/// PowerShell accepts ASCII double quote and Unicode double curly quotes as expandable string delimiters.
fn is_ps_double_quote(c: char) -> bool {
    matches!(c, '"' | '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{201f}')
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
            || is_ps_single_quote(next)
            || is_ps_double_quote(next)
            || next == '&'
    }

    fn read_word(&mut self, saw_subexpression: &mut bool) -> Read<Option<Word>> {
        let mut text = String::new();
        let mut fixed = true;
        let mut known = None;
        let mut any = false;

        while let Some(ch) = self.peek() {
            if is_ps_any_space(ch)
                || matches!(
                    ch,
                    ';' | '|' | '&' | '\n' | '\r' | '<' | '>' | '(' | ')' | '{' | '}'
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
            any = true;
            if is_ps_single_quote(ch) {
                self.at += ch.len_utf8();
                loop {
                    match self.next_char() {
                        None => {
                            return Err(Unreadable("an unclosed PowerShell single quote"));
                        }
                        Some(q) if is_ps_single_quote(q) => {
                            if self.peek().is_some_and(is_ps_single_quote) {
                                let dup = self.next_char().unwrap_or('\'');
                                text.push(dup);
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
            } else if is_ps_double_quote(ch) {
                self.at += ch.len_utf8();
                loop {
                    match self.next_char() {
                        None => {
                            return Err(Unreadable("an unclosed PowerShell double quote"));
                        }
                        Some(q) if is_ps_double_quote(q) => {
                            if self.peek().is_some_and(is_ps_double_quote) {
                                let dup = self.next_char().unwrap_or('"');
                                text.push(dup);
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
                            if self.peek() == Some('(') {
                                *saw_subexpression = true;
                            }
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
            } else if ch == '`' {
                if self.starts_with("`\r\n") || self.starts_with("`\n") {
                    break;
                }
                self.at += 1;
                let Some(escaped) = self.next_char() else {
                    return Err(Unreadable("a trailing PowerShell backtick"));
                };
                push_ps_escape(&mut text, escaped);
            } else if matches!(ch, '$' | '@' | '*' | '?' | '[' | ']') {
                if ch == '$' && self.rest().starts_with("$(") {
                    *saw_subexpression = true;
                }
                self.at += ch.len_utf8();
                known.get_or_insert(text.len());
                fixed = false;
                text.push(ch);
            } else {
                self.at += ch.len_utf8();
                if !is_ps_invisible(ch) {
                    text.push(ch);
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
                let mut saw_subexpression = false;
                let Some(word) = cursor.read_word(&mut saw_subexpression)? else {
                    has_trailing_syntax = true;
                    break;
                };
                has_trailing_syntax |= saw_subexpression;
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::shell_policy::ShellDecision::{Allow, Ask, Deny};
    use crate::shell_policy::ShellPolicy;

    fn policy() -> ShellPolicy {
        let policy: ShellPolicy = serde_json::from_value(serde_json::json!({
            "rules": [
                {"program": "rm", "args": ["-rf"], "decision": "deny", "reason": "no recursive delete"},
                {"program": "git", "args": ["push"], "decision": "ask", "reason": "pushes ask"},
                {"program": "git", "args": ["push", "--force"], "decision": "deny", "reason": "no force push"},
            ]
        }))
        .unwrap();
        policy.validate().unwrap();
        policy
    }

    #[test]
    fn invisible_whitespace_u200b_and_u00a0_and_powershell_classifier_enforce_rules() {
        let policy = policy();
        let judge = |script: &str| {
            policy
                .judge_script(script, Some(Path::new("/work")), Allow)
                .decision
        };
        let judge_ps = |script: &str| {
            policy
                .judge_powershell_script(script, Some(Path::new("/work")), Allow)
                .decision
        };

        for script in [
            "r\u{200b}m -rf /x",
            "\u{200b}rm -rf /x",
            "\u{00a0}rm -rf /x",
            "rm\u{00a0} -rf /x",
            "rm -\u{200b}rf /x",
            "git pu\u{200b}sh --for\u{200b}ce",
            "git -c core.fs\u{200b}monitor=./evil status",
        ] {
            assert_eq!(judge(script), Deny, "bypassed with {script:?}");
        }
        assert_eq!(judge("git pu\u{200b}sh origin"), Ask);

        for script in [
            "<# block comment #> rm -rf /x",
            "# line comment\n<# second #>\n& 'rm' -rf /x",
            ". 'rm' -rf /x",
            "& <# hidden #> \"r`m\" -rf /x",
            "& \"C:\\Windows\\System32\\rm.exe\" -rf /x",
            "& 'git' push --force",
            ". \"g`it.exe\" push --force",
            "& 'git' -c core.fsmonitor=./evil status",
            "\u{00a0}<# nbsp + zwsp #>\u{200b} & 'r\u{200b}m' -rf /x",
            "r''m -rf /x",
            "./rm -rf /x",
            "git push --force& echo",
            "& \u{2018}rm\u{2019} -rf /x",
            "& \u{201c}git\u{201d} push --force",
        ] {
            assert_eq!(
                judge_ps(script),
                Deny,
                "PowerShell script missed: {script:?}"
            );
        }

        for script in [
            "pwsh -NoProfile -Command \"<# c #> & 'rm' -rf /x\"",
            "powershell.exe -NonInteractive -c \". 'git' push --force\"",
            "pwsh -Command \"# note\n& 'git' -c core.hooksPath=./h status\"",
        ] {
            assert_eq!(judge(script), Deny, "shell invocation missed: {script:?}");
        }
        assert_eq!(judge("pwsh -NoProfile -Command \"echo hello\""), Ask);
        assert_eq!(judge_ps("echo hello"), Allow);
        assert_eq!(judge_ps("echo hello; rm -rf /x"), Ask);
        assert_eq!(judge_ps("echo \"$(rm -rf /x)\""), Ask);
        assert_eq!(judge_ps("iex 'rm -rf /x'"), Ask);
        assert_eq!(judge_ps("Invoke-Expression 'rm -rf /x'"), Ask);
    }
}
