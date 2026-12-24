//! A strict parser for the part of the shell language every POSIX-like shell reads the same way.
//!
//! It finds each command a script starts, wherever it stands: in lists, pipes, groups, conditions, loops,
//! substitutions and here-documents. It never guesses. What it does not know, or what bash, dash and zsh read
//! differently, ends the parse with [Unreadable], and the caller treats the script as one it cannot judge.
//! Every byte is looked at a bounded number of times.

mod words;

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
        if copies {
            // A number, or "-" to close it. bash 3.2 expands the name of a file here once more.
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.at += 1;
            }
            self.eat("-");
            return if self.word_ends() {
                Ok(true)
            } else {
                Err(Unreadable("a file after \">&\" or \"<&\""))
            };
        }
        let target = self.word()?;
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
