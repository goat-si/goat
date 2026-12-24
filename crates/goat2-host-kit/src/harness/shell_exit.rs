//! Whether a shell command's exit status says anything about the checks in it.
//!
//! `cargo test || true` and `cargo test | tail` end with 0 whatever the tests did. [exit_proof] reads
//! a command once, left to right, and names such a mask. It never runs anything and knows no
//! program: only the shell's own rules for quotes, lists, pipelines and here-documents. What it cannot
//! read is [ExitProof::Unproven], never a mask.

use std::iter::Peekable;
use std::str::CharIndices;

/// Longer commands are not read.
const MAX_COMMAND_BYTES: usize = 256 * 1024;
/// `sh -c "sh -c ..."` is followed this deep.
const MAX_SHELL_DEPTH: u8 = 4;
/// Stands in a word for the text of a `$( )`.
const SUBSTITUTION: &str = "$()";

/// What a command's exit status proves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitProof {
    /// The status is the check's own.
    Direct,
    /// The status hides a failure of the check.
    Masked(ExitMask),
    /// The status may belong to something else, or the command could not be read.
    Unproven(ExitDoubt),
}

/// How a failure is hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitMask {
    /// `check || true`
    AlwaysTrue,
    /// `check | tail` without `pipefail`
    Pipe,
}

impl ExitMask {
    /// What to tell the agent that sent the command.
    pub fn advice(self) -> &'static str {
        match self {
            Self::AlwaysTrue => {
                "the command ends with 0 even when the check fails (`||` with a command that always succeeds); run it without the fallback"
            }
            Self::Pipe => {
                "a pipe hides the check's exit status; use `set -o pipefail` or write the output to a file"
            }
        }
    }
}

/// Why a status proves nothing by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitDoubt {
    /// A later command decides the status (`check; other`).
    Dropped,
    /// Another command may have succeeded instead (`check || other`).
    Fallback,
    /// The check runs in the background.
    Background,
    /// `! check`
    Negated,
    /// Shell syntax this parser does not follow.
    Unread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    And,
    Or,
    Pipe,
    Semi,
    Background,
}

#[derive(Debug, PartialEq, Eq)]
enum Node {
    Command(Vec<String>),
    Op(Op),
    /// `(` starts a shell of its own, `{` does not.
    Open {
        subshell: bool,
    },
    Close,
}

struct Unread;

/// What the exit status of `command` proves.
pub fn exit_proof(command: &str) -> ExitProof {
    proof_at(command, 0, false, false)
}

fn proof_at(command: &str, depth: u8, pipefail: bool, errexit: bool) -> ExitProof {
    if command.len() > MAX_COMMAND_BYTES || depth >= MAX_SHELL_DEPTH {
        return ExitProof::Unproven(ExitDoubt::Unread);
    }
    match Lexer::new(command).nodes() {
        Ok(nodes) => judge::judge(&nodes, depth, pipefail, errexit),
        Err(Unread) => ExitProof::Unproven(ExitDoubt::Unread),
    }
}

// ---------------------------------------------------------------- reading

struct Lexer<'a> {
    text: &'a str,
    chars: Peekable<CharIndices<'a>>,
    nodes: Vec<Node>,
    words: Vec<String>,
    word: String,
    in_word: bool,
    /// Inside `[[ ... ]]`, where `||` and `&&` are part of the test.
    in_test: bool,
    /// The next word names a redirection target.
    redirect: bool,
    /// Here-document delimiters whose bodies start after the next line break.
    heredocs: Vec<(String, bool)>,
    heredoc_next: Option<bool>,
}

impl<'a> Lexer<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            chars: text.char_indices().peekable(),
            nodes: Vec::new(),
            words: Vec::new(),
            word: String::new(),
            in_word: false,
            in_test: false,
            redirect: false,
            heredocs: Vec::new(),
            heredoc_next: None,
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.chars.peek().map(|(_, c)| *c)
    }

    fn eat(&mut self, want: char) -> bool {
        self.chars.next_if(|(_, c)| *c == want).is_some()
    }

    fn push(&mut self, c: char) {
        self.in_word = true;
        self.word.push(c);
    }

    fn end_word(&mut self) {
        if !std::mem::take(&mut self.in_word) {
            return;
        }
        let word = std::mem::take(&mut self.word);
        if let Some(strip_tabs) = self.heredoc_next.take() {
            self.heredocs.push((word, strip_tabs));
        } else if std::mem::take(&mut self.redirect) {
            // A file name or descriptor, no argument.
        } else if self.words.is_empty() && word == "{" {
            self.nodes.push(Node::Open { subshell: false });
        } else if self.words.is_empty() && word == "}" {
            self.nodes.push(Node::Close);
        } else {
            if word == "[[" && self.words.is_empty() {
                self.in_test = true;
            } else if word == "]]" {
                self.in_test = false;
            }
            self.words.push(word);
        }
    }

    fn end_command(&mut self) {
        self.end_word();
        self.redirect = false;
        if !self.words.is_empty() {
            self.nodes
                .push(Node::Command(std::mem::take(&mut self.words)));
        }
    }

    fn op(&mut self, op: Op) {
        self.end_command();
        self.nodes.push(Node::Op(op));
    }

    fn nodes(mut self) -> Result<Vec<Node>, Unread> {
        while let Some((_, c)) = self.chars.next() {
            match c {
                '\\' => match self.chars.next() {
                    Some((_, '\n')) => {}
                    Some((_, c)) => self.push(c),
                    None => return Err(Unread),
                },
                '\'' => {
                    self.in_word = true;
                    loop {
                        match self.chars.next() {
                            Some((_, '\'')) => break,
                            Some((_, c)) => self.word.push(c),
                            None => return Err(Unread),
                        }
                    }
                }
                '"' => self.double_quotes()?,
                '\x60' => {
                    self.in_word = true;
                    self.word.push_str(SUBSTITUTION);
                    self.skip_backticks()?;
                }
                '$' => self.dollar()?,
                ' ' | '\t' | '\r' => self.end_word(),
                '\n' => {
                    self.op(Op::Semi);
                    self.in_test = false;
                    self.skip_heredocs()?;
                }
                '#' if !self.in_word => while self.chars.next_if(|(_, c)| *c != '\n').is_some() {},
                '<' | '>' => self.redirection(c)?,
                '&' if self.peek() == Some('>') => {
                    self.end_word();
                    let _ = self.chars.next();
                    self.redirection('>')?;
                }
                '&' | '|' | ';' | '(' | ')' if self.in_test => self.push(c),
                '&' if self.eat('&') => self.op(Op::And),
                '&' => self.op(Op::Background),
                '|' if self.eat('|') => self.op(Op::Or),
                '|' => {
                    self.eat('&');
                    self.op(Op::Pipe);
                }
                ';' if self.peek() == Some(';') => return Err(Unread),
                ';' => self.op(Op::Semi),
                '(' if self.in_word || !self.words.is_empty() => return Err(Unread),
                '(' if self.eat('(') => {
                    self.push('0');
                    self.skip_parens(1)?;
                    // Without `))` this was a group in a group.
                    if !self.eat(')') {
                        return Err(Unread);
                    }
                    self.end_word();
                }
                '(' => self.nodes.push(Node::Open { subshell: true }),
                ')' => {
                    self.end_command();
                    self.nodes.push(Node::Close);
                }
                c => self.push(c),
            }
        }
        self.end_command();
        if self.in_test || !self.heredocs.is_empty() || self.heredoc_next.is_some() {
            return Err(Unread);
        }
        Ok(self.nodes)
    }

    fn double_quotes(&mut self) -> Result<(), Unread> {
        self.in_word = true;
        loop {
            match self.chars.next().ok_or(Unread)?.1 {
                '"' => return Ok(()),
                '\\' => match self.chars.next().ok_or(Unread)?.1 {
                    '\n' => {}
                    c @ ('"' | '\\' | '$' | '\x60') => self.word.push(c),
                    c => self.word.extend(['\\', c]),
                },
                '$' => self.dollar()?,
                '\x60' => {
                    self.word.push_str(SUBSTITUTION);
                    self.skip_backticks()?;
                }
                c => self.word.push(c),
            }
        }
    }

    /// `$name` and `${name}` stay in the word; the text of a `$( )` does not decide the status.
    fn dollar(&mut self) -> Result<(), Unread> {
        if self.eat('(') {
            self.in_word = true;
            self.word.push_str(SUBSTITUTION);
            return self.skip_parens(1);
        }
        self.push('$');
        if self.eat('{') {
            self.word.push('{');
            loop {
                match self.chars.next().ok_or(Unread)?.1 {
                    '}' => break,
                    // A default value can hold anything; only plain names are followed.
                    '"' | '\'' | '\\' | '$' | '\x60' | '{' => return Err(Unread),
                    c => self.word.push(c),
                }
            }
            self.word.push('}');
        }
        Ok(())
    }

    fn skip_backticks(&mut self) -> Result<(), Unread> {
        loop {
            match self.chars.next().ok_or(Unread)?.1 {
                '\x60' => return Ok(()),
                '\\' => {
                    self.chars.next();
                }
                _ => {}
            }
        }
    }

    /// Skips to the parenthesis that closes `open` ones, over quotes and nested substitutions.
    fn skip_parens(&mut self, open: usize) -> Result<(), Unread> {
        // '(' and '"' as they are open; a '(' inside '"' is a substitution.
        let mut stack = vec!['('; open];
        while let Some(top) = stack.last().copied() {
            match (self.chars.next().ok_or(Unread)?.1, top) {
                ('\\', _) => {
                    self.chars.next();
                }
                ('"', '"') => {
                    stack.pop();
                }
                ('$', '"') if self.eat('(') => stack.push('('),
                (_, '"') => {}
                ('"', _) => stack.push('"'),
                ('\'', _) => while self.chars.next().ok_or(Unread)?.1 != '\'' {},
                ('(', _) => stack.push('('),
                (')', _) => {
                    stack.pop();
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn redirection(&mut self, first: char) -> Result<(), Unread> {
        if self.in_test {
            self.push(first);
            return Ok(());
        }
        // `2>` names a descriptor; `a2>` ends a word.
        if self.in_word && self.word.bytes().all(|b| b.is_ascii_digit()) {
            self.word.clear();
            self.in_word = false;
        }
        self.end_word();
        if self.peek() == Some('(') {
            // Process substitution: an argument like any other.
            self.push('$');
            self.chars.next();
            return self.skip_parens(1);
        }
        if first == '<' && self.eat('<') {
            if self.eat('<') {
                self.redirect = true;
            } else {
                self.heredoc_next = Some(self.eat('-'));
            }
            return Ok(());
        }
        let _ = self.eat('>') || self.eat('&') || self.eat('|');
        self.redirect = true;
        Ok(())
    }

    fn skip_heredocs(&mut self) -> Result<(), Unread> {
        for (delimiter, strip_tabs) in std::mem::take(&mut self.heredocs) {
            loop {
                let start = self.chars.peek().ok_or(Unread)?.0;
                let line = self.text[start..].split('\n').next().unwrap_or("");
                let end = start + line.len();
                while self.chars.next_if(|(at, _)| *at <= end).is_some() {}
                let line = if strip_tabs {
                    line.trim_start_matches('\t')
                } else {
                    line
                };
                if line == delimiter {
                    break;
                }
            }
        }
        Ok(())
    }
}

#[path = "shell_exit/judge.rs"]
mod judge;

#[cfg(test)]
#[path = "shell_exit_tests.rs"]
mod tests;
