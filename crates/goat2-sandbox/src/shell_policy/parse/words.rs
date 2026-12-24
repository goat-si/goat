//! Words: quoting, parameters and substitutions.

use super::*;

impl Parser<'_> {
    pub(super) fn word(&mut self) -> Read<Word> {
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
    pub(super) fn quoted(&mut self, text: &mut Vec<u8>, close: Option<u8>) -> Read<bool> {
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
                Some(b'\\') if self.next_is("\\\n") => return Err(JOINED),
                Some(b'\\') => self.at += 2,
                Some(b'$') => {
                    self.dollar(&mut ignored, true)?;
                }
                Some(b'`') => self.backquoted()?,
                // zsh expands much more here, such as "=(command)" and patterns that run code.
                Some(byte)
                    if byte.is_ascii_alphanumeric()
                        || byte >= 0x80
                        || b" \t_./:,@%+-*?".contains(&byte) =>
                {
                    self.at += 1;
                }
                Some(_) => return Err(Unreadable("an unusual character inside a parameter")),
            }
        }
    }
}
