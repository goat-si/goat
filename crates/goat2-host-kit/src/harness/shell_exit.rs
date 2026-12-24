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
    Open,
    Close,
}

struct Unread;

/// What the exit status of `command` proves.
pub fn exit_proof(command: &str) -> ExitProof {
    proof_at(command, 0, false)
}

fn proof_at(command: &str, depth: u8, pipefail: bool) -> ExitProof {
    if command.len() > MAX_COMMAND_BYTES || depth >= MAX_SHELL_DEPTH {
        return ExitProof::Unproven(ExitDoubt::Unread);
    }
    match Lexer::new(command).nodes() {
        Ok(nodes) => judge(&nodes, depth, pipefail),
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
            self.nodes.push(Node::Open);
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
                    self.push('$');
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
                    self.skip_parens(2)?;
                    self.end_word();
                }
                '(' => self.nodes.push(Node::Open),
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
                    self.word.push('$');
                    self.skip_backticks()?;
                }
                c => self.word.push(c),
            }
        }
    }

    /// `$name` and `${name}` stay in the word; the text of a `$( )` does not decide the status.
    fn dollar(&mut self) -> Result<(), Unread> {
        self.push('$');
        if self.eat('(') {
            return self.skip_parens(1);
        }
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

// ---------------------------------------------------------------- judging

/// One `;`, newline or `&` separated part, as a range of nodes.
struct List {
    start: usize,
    end: usize,
    background: bool,
}

const CONTROL_WORDS: [&str; 12] = [
    "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "function",
];
/// Commands whose own status nobody checks.
const SETUP: [&str; 16] = [
    "cd", "export", "set", "source", ".", "pushd", "popd", "unset", "ulimit", "umask", "trap",
    "alias", "shopt", "sleep", "local", "declare",
];
const SHELLS: [&str; 5] = ["sh", "bash", "zsh", "dash", "ksh"];

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !name.as_bytes()[0].is_ascii_digit()
    })
}

/// The command without its `NAME=value` prefix.
fn program(words: &[String]) -> &[String] {
    let skip = words.iter().take_while(|w| is_assignment(w)).count();
    &words[skip..]
}

/// Ends with 0 whatever happened before it.
fn always_succeeds(words: &[String]) -> bool {
    match program(words) {
        [first, ..] if matches!(first.as_str(), "true" | ":" | "echo" | "printf") => true,
        [first, code] if matches!(first.as_str(), "exit" | "return") => code == "0",
        _ => false,
    }
}

/// Ends with a failure: `exit 1`, `false`, or `exit` with the failed status.
fn always_fails(words: &[String]) -> bool {
    match program(words) {
        [first] => matches!(first.as_str(), "false" | "exit" | "return"),
        [first, code] if matches!(first.as_str(), "exit" | "return") => {
            code == "$?" || code.parse::<u8>().is_ok_and(|c| c != 0)
        }
        _ => false,
    }
}

fn is_setup(words: &[String]) -> bool {
    program(words)
        .first()
        .is_none_or(|w| SETUP.contains(&w.as_str()))
}

/// An open `(` or `{` while the nodes are read.
#[derive(Default)]
struct Group {
    at: usize,
    /// It holds a check; a `;` ended one; another command followed that.
    check: bool,
    ended_check: bool,
    dropped: bool,
}

fn judge(nodes: &[Node], depth: u8, mut pipefail: bool) -> ExitProof {
    let mut errexit = false;
    let mut lists = Vec::new();
    // For each node, the command that decides a group's status (the one before its end).
    let mut group_last: Vec<Option<usize>> = vec![None; nodes.len()];
    let mut open: Vec<Group> = Vec::new();
    let mut last_command = None;
    let mut start = 0;
    let mut doubt = None;
    for (at, node) in nodes.iter().enumerate() {
        match node {
            Node::Command(words) => {
                last_command = Some(at);
                if let Some(group) = open.last_mut() {
                    group.dropped |= group.ended_check;
                    group.check |= !is_setup(words) && !always_succeeds(words);
                }
                let words = program(words);
                let first = words.first().map(String::as_str).unwrap_or_default();
                if CONTROL_WORDS.contains(&first) {
                    return ExitProof::Unproven(ExitDoubt::Unread);
                }
                if first == "!" {
                    doubt = Some(ExitDoubt::Negated);
                }
                if first == "set" {
                    for pair in words.windows(2) {
                        if pair[1] == "pipefail" && pair[0].ends_with('o') {
                            pipefail = pair[0].starts_with('-');
                        }
                    }
                    for flags in words.iter().skip(1).filter(|w| w.contains('e')) {
                        if flags.starts_with('-') {
                            errexit = true;
                        } else if flags.starts_with('+') {
                            errexit = false;
                        }
                    }
                }
            }
            Node::Open => open.push(Group {
                at,
                ..Group::default()
            }),
            Node::Close => {
                let Some(group) = open.pop() else {
                    return ExitProof::Unproven(ExitDoubt::Unread);
                };
                group_last[group.at] = last_command;
                // What runs after `||` is no check: only how it ends matters.
                let fallback = group.at > 0 && nodes[group.at - 1] == Node::Op(Op::Or);
                if group.dropped && !fallback && !errexit {
                    doubt.get_or_insert(ExitDoubt::Dropped);
                }
            }
            Node::Op(Op::Semi | Op::Background) if !open.is_empty() => {
                if let Some(group) = open.last_mut() {
                    group.ended_check |= group.check;
                }
            }
            Node::Op(op @ (Op::Semi | Op::Background)) => {
                lists.push(List {
                    start,
                    end: at,
                    background: *op == Op::Background,
                });
                start = at + 1;
            }
            Node::Op(_) => {}
        }
    }
    if !open.is_empty() {
        return ExitProof::Unproven(ExitDoubt::Unread);
    }
    lists.push(List {
        start,
        end: nodes.len(),
        background: false,
    });
    let commands = |list: &List| {
        nodes[list.start..list.end].iter().filter_map(|n| match n {
            Node::Command(words) => Some(words.as_slice()),
            _ => None,
        })
    };
    lists.retain(|list| commands(list).next().is_some());
    let Some(last) = lists.len().checked_sub(1) else {
        return ExitProof::Unproven(ExitDoubt::Unread);
    };

    // The list whose status the command ends with, and whether its pipeline status is kept.
    let mut decisive = last;
    let mut pipe_status = false;
    if let Some(kept) = kept_status(&lists, &commands) {
        (decisive, pipe_status) = kept;
    } else {
        while decisive > 0 && commands(&lists[decisive]).all(always_succeeds) {
            decisive -= 1;
        }
        if decisive != last && !errexit {
            doubt.get_or_insert(ExitDoubt::Dropped);
        }
    }
    let list = &lists[decisive];
    if let Some(mask) = mask_of(nodes, list, &group_last, pipefail || pipe_status) {
        return match mask {
            Ok(mask) => ExitProof::Masked(mask),
            Err(doubt) => ExitProof::Unproven(doubt),
        };
    }
    for words in commands(list) {
        if let Some((script, inner_pipefail)) = nested_script(words) {
            let inner = proof_at(script, depth + 1, inner_pipefail);
            if inner != ExitProof::Direct {
                return inner;
            }
        }
    }
    if list.background {
        doubt.get_or_insert(ExitDoubt::Background);
    }
    let checks_dropped = lists[..decisive]
        .iter()
        .any(|l| commands(l).any(|w| !is_setup(w) && !always_succeeds(w)));
    if checks_dropped && !errexit {
        doubt.get_or_insert(ExitDoubt::Dropped);
    }
    doubt.map_or(ExitProof::Direct, ExitProof::Unproven)
}

/// `check; rc=$?; ...; exit $rc` ends with the check's status: its list, and whether the pipeline's own
/// status was kept.
fn kept_status<'n, I: Iterator<Item = &'n [String]>>(
    lists: &[List],
    commands: &impl Fn(&List) -> I,
) -> Option<(usize, bool)> {
    let last = lists.len().checked_sub(1)?;
    let [exit, code] = program(commands(&lists[last]).last()?) else {
        return None;
    };
    let name = code
        .strip_prefix('$')
        .filter(|_| matches!(exit.as_str(), "exit" | "return"))?;
    let name = name
        .strip_prefix('{')
        .and_then(|n| n.strip_suffix('}'))
        .unwrap_or(name);
    if name == "?" || name.starts_with("PIPESTATUS") {
        return Some((last.checked_sub(1)?, name != "?"));
    }
    let set_at = lists[..last].iter().rposition(|list| {
        commands(list).any(|w| {
            w.iter()
                .any(|w| w.strip_prefix(name).is_some_and(|v| v.starts_with("=$")))
        })
    })?;
    let value = commands(&lists[set_at])
        .flatten()
        .find_map(|w| w.strip_prefix(name)?.strip_prefix("=$"))?;
    if value == "?" || value.starts_with("{PIPESTATUS") {
        Some((set_at.checked_sub(1)?, value != "?"))
    } else {
        None
    }
}

/// The mask (or the doubt a fallback leaves) of one list.
fn mask_of(
    nodes: &[Node],
    list: &List,
    group_last: &[Option<usize>],
    pipefail: bool,
) -> Option<Result<ExitMask, ExitDoubt>> {
    // Read backwards: whether everything after a node only succeeds.
    let mut only_success_after = true;
    let mut fallback = None;
    let mut at = list.end;
    while at > list.start {
        at -= 1;
        match &nodes[at] {
            Node::Command(words) => {
                let after_pipe = at > list.start && nodes[at - 1] == Node::Op(Op::Pipe);
                let after_or = at > list.start && nodes[at - 1] == Node::Op(Op::Or);
                if after_pipe && !pipefail && !fed_by_text(nodes, list, at) {
                    return Some(Ok(ExitMask::Pipe));
                }
                if after_or && !always_fails(words) {
                    if always_succeeds(words) && only_success_after {
                        return Some(Ok(ExitMask::AlwaysTrue));
                    }
                    fallback = Some(Err(ExitDoubt::Fallback));
                }
                only_success_after &= always_succeeds(words);
            }
            Node::Open => {
                let before = at.checked_sub(1).filter(|b| *b >= list.start);
                match before.map(|b| &nodes[b]) {
                    Some(Node::Op(Op::Or)) => {
                        let last = group_last[at].and_then(|i| match &nodes[i] {
                            Node::Command(words) => Some(words.as_slice()),
                            _ => None,
                        });
                        if last.is_some_and(always_succeeds) {
                            return Some(Ok(ExitMask::AlwaysTrue));
                        }
                        if !last.is_some_and(always_fails) {
                            fallback = Some(Err(ExitDoubt::Fallback));
                        }
                    }
                    Some(Node::Op(Op::Pipe)) if !pipefail => return Some(Ok(ExitMask::Pipe)),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    fallback
}

/// The pipeline before `at` only feeds text (`echo x | check`): the last command is the check.
fn fed_by_text(nodes: &[Node], list: &List, at: usize) -> bool {
    let Some(from) = at.checked_sub(2).filter(|f| *f >= list.start) else {
        return false;
    };
    let first = from == list.start || nodes[from - 1] != Node::Op(Op::Pipe);
    match &nodes[from] {
        Node::Command(words) => {
            first
                && program(words).first().is_some_and(|w| {
                    matches!(w.as_str(), "echo" | "printf" | "cat" | "yes" | "true")
                })
        }
        _ => false,
    }
}

/// The script of `bash -c "..."`, also behind `env`, `timeout` and the like.
fn nested_script(words: &[String]) -> Option<(&str, bool)> {
    let shell = words.iter().position(|w| {
        let name = w.rsplit('/').next().unwrap_or(w);
        SHELLS.contains(&name)
    })?;
    let args = &words[shell + 1..];
    let flag = args
        .iter()
        .position(|w| w.starts_with('-') && !w.starts_with("--") && w.contains('c'))?;
    let pipefail = args[..=flag].iter().any(|w| w == "pipefail")
        || args.get(flag + 1).is_some_and(|w| w == "pipefail");
    let script = args[flag + 1..].iter().find(|w| *w != "pipefail")?;
    Some((script, pipefail))
}

#[cfg(test)]
#[path = "shell_exit_tests.rs"]
mod tests;
