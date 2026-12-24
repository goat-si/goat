//! A strict parser for the part of the shell language every POSIX-like shell reads the same way.
//!
//! It finds each command a script starts, wherever it stands: in lists, pipes, groups, conditions, loops,
//! substitutions and here-documents. It never guesses. What it does not know, or what bash, dash and zsh read
//! differently, ends the parse with [Unreadable], and the caller treats the script as one it cannot judge.
//! Every byte is looked at a bounded number of times.

/// Longest script that is read.
pub const MAX_SCRIPT_BYTES: usize = 64 * 1024;
/// Deepest nesting of groups and substitutions.
const MAX_DEPTH: usize = 32;
/// Most words a script may have.
const MAX_WORDS: usize = 16 * 1024;

/// Why a script cannot be judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable(pub &'static str);

type Read<T> = Result<T, Unreadable>;

/// One word. "text" is what the shell passes on when "fixed" is true. Otherwise the word has a part that only
/// the running shell knows, such as a variable or a file pattern, and "text" holds the rest of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Word {
    pub text: String,
    pub fixed: bool,
    /// How many bytes of "text" stand before the first unknown part.
    pub known: usize,
    /// The shell may make several words of it, or none.
    pub splits: bool,
    /// A parameter that is always a number, such as "$?".
    pub number: bool,
}

impl Word {
    pub fn literal(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            fixed: true,
            known: text.len(),
            ..Self::default()
        }
    }
}

/// What a redirection does to its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Read,
    Write,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redirect {
    pub direction: Direction,
    pub target: Word,
}

/// One simple command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Command {
    /// Names of the variables set in front of it.
    pub assignments: Vec<String>,
    pub words: Vec<Word>,
    pub redirects: Vec<Redirect>,
    /// Its standard input is a pipe or a here-document.
    pub fed: bool,
}

/// All commands of "script", in the order they stand there.
pub fn parse(script: &str) -> Read<Vec<Command>> {
    if script.len() > MAX_SCRIPT_BYTES {
        return Err(Unreadable("the script is too long"));
    }
    if script
        .bytes()
        .any(|b| (b < b' ' && !matches!(b, b'\n' | b'\t')) || b == 0x7f)
    {
        return Err(Unreadable("the script has control characters"));
    }
    let mut parser = Parser {
        bytes: script.as_bytes(),
        at: 0,
        depth: 0,
        words: 0,
        substitutions: 0,
        commands: Vec::new(),
        documents: Vec::new(),
    };
    parser.list(None)?;
    if !parser.documents.is_empty() {
        return Err(Unreadable("a here-document has no body"));
    }
    Ok(parser.commands)
}

/// Words that only mean something to the shell where a command starts.
const RESERVED: &[&str] = &[
    "if", "then", "elif", "else", "fi", "while", "until", "for", "do", "done", "{", "}", "!",
    "time",
];
/// Words that start something this parser does not read.
const UNSUPPORTED: &[&str] = &[
    "case",
    "esac",
    "function",
    "select",
    "coproc",
    "[[",
    "repeat",
    "foreach",
    "end",
    "always",
    "in",
    "nocorrect",
    "noglob",
];

struct Document {
    delimiter: String,
    strip_tabs: bool,
    expands: bool,
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
    depth: usize,
    words: usize,
    /// How many substitutions are open. Old versions of bash look for the end of one without reading what is in
    /// it, so quotes in comments and here-documents mislead them.
    substitutions: usize,
    commands: Vec<Command>,
    documents: Vec<Document>,
}

const JOINED: Unreadable = Unreadable("a joined line that is not between blanks");

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn next_is(&self, text: &str) -> bool {
        self.bytes[self.at..].starts_with(text.as_bytes())
    }

    fn eat(&mut self, text: &str) -> bool {
        let found = self.next_is(text);
        if found {
            self.at += text.len();
        }
        found
    }

    fn deeper<T>(&mut self, body: impl FnOnce(&mut Self) -> Read<T>) -> Read<T> {
        if self.depth == MAX_DEPTH {
            return Err(Unreadable("the script is nested too deeply"));
        }
        self.depth += 1;
        let result = body(self);
        self.depth -= 1;
        result
    }

    /// Blanks, lines joined between blanks, and a comment. Any other joined line is refused: the shell removes it
    /// before it reads words, so it can put an operator, a reserved word or an assignment together.
    fn blanks(&mut self) -> Read<()> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t') => self.at += 1,
                Some(b'\\') if self.next_is("\\\n") => {
                    let blank = |at: usize| matches!(self.bytes.get(at), Some(b' ' | b'\t'));
                    if self.at == 0
                        || !blank(self.at - 1)
                        || !blank(self.at + 2)
                        || !self.documents.is_empty()
                    {
                        return Err(JOINED);
                    }
                    self.at += 2;
                }
                Some(b'#') => {
                    if self.substitutions > 0 {
                        return Err(Unreadable("a comment in a substitution"));
                    }
                    while self.peek().is_some_and(|b| b != b'\n') {
                        self.at += 1;
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn newline(&mut self) -> Read<bool> {
        if self.peek() != Some(b'\n') {
            return Ok(false);
        }
        self.at += 1;
        for document in std::mem::take(&mut self.documents) {
            self.here_document(&document)?;
        }
        Ok(true)
    }

    fn separators(&mut self) -> Read<()> {
        loop {
            self.blanks()?;
            if !self.newline()? {
                return Ok(());
            }
        }
    }

    /// The reserved word that stands here, if one does.
    fn reserved(&self) -> Option<&'static str> {
        let rest = &self.bytes[self.at..];
        let end = rest
            .iter()
            .position(|b| b" \t\n;&|()<>".contains(b))
            .unwrap_or(rest.len());
        RESERVED
            .iter()
            .chain(UNSUPPORTED)
            .find(|word| word.as_bytes() == &rest[..end])
            .copied()
    }

    fn keyword(&mut self, word: &'static str) -> Read<()> {
        self.separators()?;
        if self.reserved() != Some(word) {
            return Err(Unreadable("a compound command is not complete"));
        }
        self.at += word.len();
        Ok(())
    }

    /// Commands up to "close", which is left unread, or to the end. There must be one at least, except at the top.
    fn list(&mut self, close: Option<&[&str]>) -> Read<()> {
        let mut any = false;
        loop {
            self.separators()?;
            let closed = match close {
                None => self.peek().is_none(),
                Some([")"]) => self.peek() == Some(b')'),
                Some(words) => self.reserved().is_some_and(|word| words.contains(&word)),
            };
            if closed {
                return if any || close.is_none() {
                    Ok(())
                } else {
                    Err(Unreadable("an empty list"))
                };
            }
            if self.peek().is_none() {
                return Err(Unreadable("something is not closed"));
            }
            self.chain()?;
            any = true;
            self.blanks()?;
            if self.next_is(";;") || self.next_is(";&") {
                return Err(Unreadable("a case pattern"));
            }
            match self.peek() {
                Some(b';') => self.at += 1,
                Some(b'&') if !self.next_is("&&") && !self.next_is("&|") && !self.next_is("&!") => {
                    self.at += 1;
                }
                None | Some(b'\n' | b')') => {}
                _ => return Err(Unreadable("commands are joined in an unknown way")),
            }
        }
    }

    /// Pipelines joined by && and ||.
    fn chain(&mut self) -> Read<()> {
        loop {
            self.pipeline()?;
            self.blanks()?;
            if !self.eat("&&") && !self.eat("||") {
                return Ok(());
            }
            self.separators()?;
        }
    }

    fn pipeline(&mut self) -> Read<()> {
        self.blanks()?;
        while let Some(word @ ("!" | "time")) = self.reserved() {
            self.at += word.len();
            self.blanks()?;
            // Its options and an empty pipeline differ between shells.
            if word == "time"
                && matches!(
                    self.peek(),
                    None | Some(b'-' | b'\n' | b';' | b'&' | b'|' | b')')
                )
            {
                return Err(Unreadable("options of time"));
            }
        }
        let mut fed = false;
        loop {
            self.command(fed)?;
            self.blanks()?;
            if self.next_is("||") || !self.eat("|") {
                return Ok(());
            }
            // "|&" also passes errors on.
            self.eat("&");
            self.separators()?;
            fed = true;
        }
    }

    fn command(&mut self, fed: bool) -> Read<()> {
        self.blanks()?;
        if self.next_is("((") {
            return Err(Unreadable("arithmetic"));
        }
        let first = self.commands.len();
        if self.eat("(") {
            self.deeper(|p| p.list(Some(&[")"])))?;
            self.at += 1;
        } else {
            match self.reserved() {
                None => return self.simple(fed),
                Some("{") => {
                    self.at += 1;
                    self.deeper(|p| p.list(Some(&["}"])))?;
                    self.at += 1;
                }
                Some("if") => {
                    self.at += 2;
                    self.deeper(Self::rest_of_if)?;
                }
                Some(word @ ("while" | "until")) => {
                    self.at += word.len();
                    self.deeper(|p| {
                        p.list(Some(&["do"]))?;
                        p.rest_of_loop()
                    })?;
                }
                Some("for") => {
                    self.at += 3;
                    self.deeper(Self::rest_of_for)?;
                }
                Some(_) => return Err(Unreadable("a compound command this parser does not read")),
            }
        }
        // Redirections of a group belong to every command in it.
        let mut own = Command::default();
        loop {
            self.blanks()?;
            if !self.redirect(&mut own)? {
                break;
            }
        }
        if !matches!(self.peek(), None | Some(b'\n' | b';' | b'&' | b'|' | b')')) {
            return Err(Unreadable("a word follows a group"));
        }
        for command in &mut self.commands[first..] {
            command.fed |= fed || own.fed;
        }
        if !own.redirects.is_empty() {
            self.commands.push(own);
        }
        Ok(())
    }

    fn rest_of_if(&mut self) -> Read<()> {
        self.list(Some(&["then"]))?;
        loop {
            self.keyword("then")?;
            self.list(Some(&["elif", "else", "fi"]))?;
            match self.reserved() {
                Some("elif") => {
                    self.at += 4;
                    self.list(Some(&["then"]))?;
                }
                Some("else") => {
                    self.at += 4;
                    self.list(Some(&["fi"]))?;
                    return self.keyword("fi");
                }
                _ => return self.keyword("fi"),
            }
        }
    }

    fn rest_of_loop(&mut self) -> Read<()> {
        self.keyword("do")?;
        self.list(Some(&["done"]))?;
        self.keyword("done")
    }

    fn rest_of_for(&mut self) -> Read<()> {
        self.blanks()?;
        let from = self.at;
        while self
            .peek()
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            self.at += 1;
        }
        // The loop sets the variable, like an assignment does.
        let name = String::from_utf8_lossy(&self.bytes[from..self.at]).into_owned();
        if name.is_empty() || name.as_bytes()[0].is_ascii_digit() {
            return Err(Unreadable("the variable of a loop"));
        }
        self.commands.push(Command {
            assignments: vec![name],
            ..Command::default()
        });
        self.separators()?;
        if self.reserved() == Some("in") {
            self.at += 2;
            loop {
                self.blanks()?;
                if matches!(
                    self.peek(),
                    None | Some(b'\n' | b';' | b'&' | b'|' | b'(' | b')' | b'<' | b'>')
                ) {
                    break;
                }
                self.word()?;
            }
            if self.peek() != Some(b';') && self.peek() != Some(b'\n') {
                return Err(Unreadable("the words of a loop"));
            }
        }
        self.eat(";");
        self.rest_of_loop()
    }

    fn simple(&mut self, fed: bool) -> Read<()> {
        let mut command = Command {
            fed,
            ..Command::default()
        };
        // Whether "&>" stood in it. dash ends the command there and starts another one.
        let mut split = false;
        loop {
            self.blanks()?;
            let both = self.next_is("&>");
            if self.redirect(&mut command)? {
                split |= both;
                continue;
            }
            match self.peek() {
                None | Some(b'\n' | b';' | b'&' | b'|' | b')') => break,
                // "name()" defines a function, "word(" is a pattern of zsh.
                Some(b'(') => return Err(Unreadable("a parenthesis after a word")),
                _ => {}
            }
            if command.words.is_empty()
                && !split
                && let Some(name) = self.assignment()?
            {
                command.assignments.push(name);
                continue;
            }
            if split {
                return Err(Unreadable(
                    "a word after \"&>\", which is a new command in dash",
                ));
            }
            // zsh knows these also behind a redirection, and braces everywhere.
            if matches!(self.reserved(), Some("{" | "}"))
                || (self.reserved().is_some()
                    && command.words.is_empty()
                    && !(command.redirects.is_empty() && command.assignments.is_empty()))
            {
                return Err(Unreadable("a reserved word where only some shells see one"));
            }
            let from = self.at;
            let mut word = self.word()?;
            if command.words.is_empty() && matches!(self.bytes[from], b'{' | b'}') {
                word.fixed = false;
            }
            // "{name}>file" sets a variable in bash.
            if matches!(self.peek(), Some(b'<' | b'>'))
                && self.bytes[from] == b'{'
                && self.bytes[self.at - 1] == b'}'
                && self.at - from > 2
            {
                return Err(Unreadable("a redirection that sets a variable"));
            }
            command.words.push(word);
        }
        if command
            == (Command {
                fed,
                ..Command::default()
            })
        {
            return Err(Unreadable("a command is missing"));
        }
        self.commands.push(command);
        Ok(())
    }

    /// "name=value" or "name+=value" in front of a command. Arrays are not read.
    fn assignment(&mut self) -> Read<Option<String>> {
        let rest = &self.bytes[self.at..];
        let end = rest
            .iter()
            .position(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
            .unwrap_or(rest.len());
        if end == 0 || rest[0].is_ascii_digit() {
            return Ok(None);
        }
        if rest[end..].starts_with(b"[") {
            return Err(Unreadable("an array"));
        }
        let sign = if rest[end..].starts_with(b"+=") { 2 } else { 1 };
        if !rest[end..].starts_with(b"=") && sign == 1 {
            return Ok(None);
        }
        let name = String::from_utf8_lossy(&rest[..end]).into_owned();
        self.at += end + sign;
        if self.peek() == Some(b'(') {
            return Err(Unreadable("an array"));
        }
        if !self.word_ends() {
            self.word()?;
        }
        Ok(Some(name))
    }

    fn word_ends(&self) -> bool {
        self.peek().is_none_or(|b| b" \t\n;&|()<>".contains(&b))
    }

    /// One redirection with its target, if one stands here.
    fn redirect(&mut self, command: &mut Command) -> Read<bool> {
        let from = self.at;
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.at += 1;
        }
        // "&>" and "&>>" are bash and zsh; dash reads "&" and then ">". Both open the file.
        let both = self.at == from && (self.next_is("&>") || self.next_is("&>>"));
        if !both && !matches!(self.peek(), Some(b'<' | b'>')) {
            self.at = from;
            return Ok(false);
        }
        if self.next_is("<(") || self.next_is(">(") {
            // Process substitution is a word, handled there. A digit in front makes it something else.
            if self.at != from {
                return Err(Unreadable("a number before a process substitution"));
            }
            return Ok(false);
        }
        if both {
            self.at += 1;
        }
        if self.eat("<<<") {
            self.blanks()?;
            self.word()?;
            command.fed = true;
            return Ok(true);
        }
        if self.eat("<<") {
            let strip_tabs = self.eat("-");
            self.blanks()?;
            let document = self.end_mark(strip_tabs)?;
            self.documents.push(document);
            command.fed = true;
            return Ok(true);
        }
        // A range of numbers in zsh, which matches file names.
        if self.next_is("<") {
            let rest = &self.bytes[self.at + 1..];
            let end = rest
                .iter()
                .position(|b| !(b.is_ascii_digit() || *b == b'-'))
                .unwrap_or(rest.len());
            if rest[..end].contains(&b'-') && rest.get(end) == Some(&b'>') {
                return Err(Unreadable("a pattern only zsh knows"));
            }
        }
        let direction = if ["<>", ">>", ">|", ">"].iter().any(|mark| self.eat(mark)) {
            Direction::Write
        } else {
            self.at += 1;
            Direction::Read
        };
        let copies = self.eat("&");
        // In zsh a mark that belongs to the operator, elsewhere the first letter of the file.
        if self.peek() == Some(b'!') {
            return Err(Unreadable("an exclamation mark after a redirection"));
        }
        if both && copies {
            return Err(Unreadable("an unknown redirection"));
        }
        self.blanks()?;
        if self.word_ends() {
            return Err(Unreadable("a redirection without a target"));
        }
        let target = self.word()?;
        if copies && target.fixed && !target.text.is_empty() {
            let number = target.text.strip_suffix('-').unwrap_or(&target.text);
            if number.bytes().all(|b| b.is_ascii_digit()) {
                return Ok(true);
            }
        }
        command.redirects.push(Redirect { direction, target });
        Ok(true)
    }

    /// The end mark of a here-document. Shells differ in how they read unusual ones, so it is a plain name, quoted as a
    /// whole or not at all.
    fn end_mark(&mut self, strip_tabs: bool) -> Read<Document> {
        let odd = Unreadable("the end mark of a here-document");
        let quote = self.peek().filter(|b| matches!(b, b'\'' | b'"'));
        self.at += usize::from(quote.is_some());
        let from = self.at;
        while self
            .peek()
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            self.at += 1;
        }
        let delimiter = String::from_utf8_lossy(&self.bytes[from..self.at]).into_owned();
        if delimiter.is_empty() || (quote.is_some() && self.peek() != quote) {
            return Err(odd);
        }
        self.at += usize::from(quote.is_some());
        if !self.word_ends() {
            return Err(odd);
        }
        Ok(Document {
            delimiter,
            strip_tabs,
            expands: quote.is_none(),
        })
    }

    fn word(&mut self) -> Read<Word> {
        self.words += 1;
        if self.words > MAX_WORDS {
            return Err(Unreadable("the script has too many words"));
        }
        let mut text = Vec::new();
        let mut fixed = true;
        let mut splits = false;
        let mut known = None;
        let start = self.at;
        if self.next_is("=(") {
            return Err(Unreadable("a substitution only zsh knows"));
        }
        while let Some(byte) = self.peek() {
            let before = (self.at, text.len());
            let was_fixed = std::mem::replace(&mut fixed, true);
            match byte {
                b' ' | b'\t' | b'\n' | b';' | b'&' | b'|' | b')' => {
                    fixed = was_fixed;
                    break;
                }
                b'<' | b'>' if self.next_is("<(") || self.next_is(">(") => {
                    self.at += 2;
                    self.substitution()?;
                    fixed = false;
                }
                b'<' | b'>' => {
                    fixed = was_fixed;
                    break;
                }
                b'(' => return Err(Unreadable("a parenthesis inside a word")),
                b'\\' => {
                    self.at += 1;
                    match self.peek() {
                        Some(b'\n') => return Err(JOINED),
                        Some(escaped) => text.push(escaped),
                        None => return Err(Unreadable("a backslash at the end")),
                    }
                    self.at += 1;
                }
                b'\'' => {
                    let from = self.at + 1;
                    let end = self.bytes[from..]
                        .iter()
                        .position(|b| *b == b'\'')
                        .ok_or(Unreadable("a quote is not closed"))?;
                    text.extend_from_slice(&self.bytes[from..from + end]);
                    self.at = from + end + 1;
                }
                b'"' => {
                    self.at += 1;
                    fixed = self.quoted(&mut text, Some(b'"'))?;
                }
                b'$' => fixed = self.dollar(&mut text, false)?,
                b'`' => {
                    self.backquoted()?;
                    fixed = false;
                }
                // File patterns, brace lists, home folders, and zsh's "=command" and "^" and "#" patterns.
                b'*' | b'?' | b'[' | b'{' | b'}' | b'^' => {
                    text.push(byte);
                    fixed = false;
                    self.at += 1;
                }
                b'~' | b'=' if self.at == start => {
                    text.push(byte);
                    fixed = false;
                    self.at += 1;
                }
                b'~' if matches!(self.bytes[self.at - 1], b'=' | b':') => {
                    text.push(byte);
                    fixed = false;
                    self.at += 1;
                }
                _ => {
                    text.push(byte);
                    self.at += 1;
                }
            }
            if !fixed {
                known.get_or_insert(before.1);
                // In double quotes only "$@" and its forms become several words.
                splits |= byte != b'"' || self.bytes[before.0..self.at].contains(&b'@');
            }
            fixed &= was_fixed;
        }
        let raw = &self.bytes[start..self.at];
        if raw.is_empty() {
            return Err(Unreadable("a word is missing"));
        }
        // Shells read the here-document of this line at different line ends then.
        if !self.documents.is_empty() && raw.contains(&b'\n') {
            return Err(Unreadable(
                "a line end inside a word before a here-document",
            ));
        }
        // A pair of braces, a bracket or an equals sign on its own is the word itself.
        if matches!(raw, b"{}" | b"[" | b"=") {
            (fixed, splits, known) = (true, false, None);
        }
        let bare = raw
            .strip_prefix(b"\"")
            .and_then(|raw| raw.strip_suffix(b"\""))
            .unwrap_or(raw);
        let number = matches!(bare, b"$?" | b"$#" | b"$$" | b"$!");
        Ok(Word {
            known: known.unwrap_or(text.len()),
            text: String::from_utf8_lossy(&text).into_owned(),
            fixed,
            splits,
            number,
        })
    }

    /// Text in double quotes, or a here-document without a closing mark. Returns whether it is fixed.
    fn quoted(&mut self, text: &mut Vec<u8>, close: Option<u8>) -> Read<bool> {
        let mut fixed = true;
        loop {
            match self.peek() {
                None if close.is_none() => return Ok(fixed),
                None => return Err(Unreadable("a quote is not closed")),
                byte if byte == close => {
                    self.at += 1;
                    return Ok(fixed);
                }
                Some(b'\\') => {
                    self.at += 1;
                    match self.peek() {
                        Some(b'\n') => return Err(JOINED),
                        Some(escaped @ (b'$' | b'`' | b'"' | b'\\')) => text.push(escaped),
                        Some(other) => text.extend_from_slice(&[b'\\', other]),
                        None if close.is_none() => return Ok(fixed),
                        None => return Err(Unreadable("a quote is not closed")),
                    }
                    self.at += 1;
                }
                Some(b'$') => fixed &= self.dollar(text, true)?,
                Some(b'`') => {
                    self.backquoted()?;
                    fixed = false;
                }
                Some(byte) => {
                    text.push(byte);
                    self.at += 1;
                }
            }
        }
    }

    /// Everything that starts with a dollar sign. Returns whether it is fixed text.
    fn dollar(&mut self, text: &mut Vec<u8>, in_quotes: bool) -> Read<bool> {
        let fixed = self.expansion(text, in_quotes)?;
        // zsh reads a subscript after every form of parameter, also in quotes, and evaluates it.
        if !fixed && self.peek() == Some(b'[') {
            return Err(Unreadable("an array"));
        }
        Ok(fixed)
    }

    fn expansion(&mut self, text: &mut Vec<u8>, in_quotes: bool) -> Read<bool> {
        self.at += 1;
        match self.peek() {
            Some(b'(') => {
                if self.next_is("((") {
                    return Err(Unreadable("arithmetic"));
                }
                self.at += 1;
                self.substitution()?;
                Ok(false)
            }
            Some(b'{') => {
                self.at += 1;
                self.deeper(Self::parameter)?;
                Ok(false)
            }
            Some(b'\'' | b'"') if !in_quotes => Err(Unreadable("a quote only some shells know")),
            Some(b'[') => Err(Unreadable("arithmetic")),
            Some(byte) if byte.is_ascii_alphabetic() || byte == b'_' => {
                while self
                    .peek()
                    .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    self.at += 1;
                }
                Ok(false)
            }
            Some(b'0'..=b'9' | b'@' | b'*' | b'#' | b'?' | b'$' | b'!' | b'-') => {
                self.at += 1;
                // "$#name" is a length in zsh, and "$$(" is read in two ways.
                if self
                    .peek()
                    .is_some_and(|b| b.is_ascii_alphanumeric() || b"_({@*#?$!-".contains(&b))
                {
                    return Err(Unreadable("a parameter only some shells know"));
                }
                Ok(false)
            }
            // A dollar sign that cannot begin anything.
            None | Some(b' ' | b'\t' | b'\n') => {
                text.push(b'$');
                Ok(true)
            }
            Some(b'"') if in_quotes => {
                text.push(b'$');
                Ok(true)
            }
            _ => Err(Unreadable("a parameter only some shells know")),
        }
    }

    /// The commands of a substitution whose opening parenthesis was read.
    fn substitution(&mut self) -> Read<()> {
        // Here-documents of the line outside wait until that line ends.
        let outside = std::mem::take(&mut self.documents);
        self.substitutions += 1;
        self.deeper(|p| p.list(Some(&[")"])))?;
        self.substitutions -= 1;
        if !self.documents.is_empty() {
            return Err(Unreadable("a here-document has no body"));
        }
        self.documents = outside;
        self.at += 1;
        Ok(())
    }

    /// Commands in backquotes. Inside, a backslash hides itself, a dollar sign and a backquote.
    fn backquoted(&mut self) -> Read<()> {
        self.at += 1;
        let mut inner = Vec::new();
        loop {
            match self.peek() {
                None => return Err(Unreadable("a backquote is not closed")),
                Some(b'`') => break,
                Some(b'\\') => {
                    self.at += 1;
                    match self.peek() {
                        // Nested ones are read differently inside double quotes.
                        Some(b'`' | b'"') => return Err(Unreadable("nested backquotes")),
                        Some(b'\\' | b'$') => {}
                        _ => inner.push(b'\\'),
                    }
                }
                Some(_) => {}
            }
            inner.extend(self.peek());
            self.at += 1;
        }
        self.at += 1;
        let (depth, words) = (self.depth, self.words);
        if depth == MAX_DEPTH {
            return Err(Unreadable("the script is nested too deeply"));
        }
        let mut parser = Parser {
            bytes: &inner,
            at: 0,
            depth: depth + 1,
            words,
            substitutions: self.substitutions + 1,
            commands: std::mem::take(&mut self.commands),
            documents: Vec::new(),
        };
        parser.list(None)?;
        if !parser.documents.is_empty() {
            return Err(Unreadable("a here-document has no body"));
        }
        self.words = parser.words;
        self.commands = std::mem::take(&mut parser.commands);
        Ok(())
    }

    /// The inside of a braced parameter: a name, and at most an operator that every shell knows with a word that
    /// may hold substitutions. Subscripts, lengths of slices and "@" operators evaluate their operands.
    fn parameter(&mut self) -> Read<()> {
        let length = self.eat("#");
        let from = self.at;
        while self
            .peek()
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            self.at += 1;
        }
        if self.at == from && !(self.eat("@") || self.eat("*") || self.eat("?")) {
            return Err(Unreadable("a parameter only some shells know"));
        }
        let name = String::from_utf8_lossy(&self.bytes[from..self.at]).into_owned();
        if self.eat("}") {
            return Ok(());
        }
        if length {
            return Err(Unreadable("a parameter only some shells know"));
        }
        // "${name:=word}" is an assignment.
        if self.next_is("=") || self.next_is(":=") {
            self.commands.push(Command {
                assignments: vec![name],
                ..Command::default()
            });
        }
        let known = [
            ":-", ":=", ":?", ":+", "-", "=", "?", "+", "##", "#", "%%", "%",
        ];
        if !known.iter().any(|operator| self.eat(operator)) {
            return Err(Unreadable("a parameter only some shells know"));
        }
        let mut ignored = Vec::new();
        loop {
            match self.peek() {
                None => return Err(Unreadable("a brace is not closed")),
                Some(b'}') => {
                    self.at += 1;
                    return Ok(());
                }
                Some(b'"') => {
                    self.at += 1;
                    self.quoted(&mut ignored, Some(b'"'))?;
                }
                // Quotes and process substitutions mean different things inside and outside double quotes.
                Some(b'\'' | b'<' | b'>' | b'{') => {
                    return Err(Unreadable("a quote inside a parameter"));
                }
                Some(b'\\') if self.next_is("\\\n") => return Err(JOINED),
                Some(b'\\') => self.at += 2,
                Some(b'$') => {
                    self.dollar(&mut ignored, true)?;
                }
                Some(b'`') => self.backquoted()?,
                Some(_) => self.at += 1,
            }
        }
    }

    fn here_document(&mut self, document: &Document) -> Read<()> {
        let mut body = Vec::new();
        loop {
            if self.at >= self.bytes.len() {
                return Err(Unreadable("a here-document is not closed"));
            }
            let rest = &self.bytes[self.at..];
            let end = rest.iter().position(|b| *b == b'\n');
            let line = &rest[..end.unwrap_or(rest.len())];
            self.at += line.len() + usize::from(end.is_some());
            let tabs = line.iter().take_while(|b| **b == b'\t').count();
            let line = if document.strip_tabs {
                &line[tabs..]
            } else {
                line
            };
            if line == document.delimiter.as_bytes() {
                break;
            }
            if self.substitutions > 0
                && (line.starts_with(document.delimiter.as_bytes())
                    || line.iter().any(|b| b"'\"\\`()#$".contains(b)))
            {
                return Err(Unreadable("a here-document in a substitution"));
            }
            body.extend_from_slice(line);
            body.push(b'\n');
        }
        if !document.expands {
            return Ok(());
        }
        // A joined line could hide the end mark from one of the two readings.
        if body.windows(2).any(|pair| pair == b"\\\n") {
            return Err(Unreadable("a joined line in a here-document"));
        }
        let mut parser = Parser {
            bytes: &body,
            at: 0,
            depth: self.depth,
            words: self.words,
            substitutions: self.substitutions,
            commands: std::mem::take(&mut self.commands),
            documents: Vec::new(),
        };
        parser.quoted(&mut Vec::new(), None)?;
        self.words = parser.words;
        self.commands = std::mem::take(&mut parser.commands);
        Ok(())
    }
}
