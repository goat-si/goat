//! Arguments of a tool call as the Aside CLI prints them: "key: value" pairs of JavaScript literals.

use serde_json::{Map, Value, json};

use crate::cli_batch::{BoundedText, MAX_ARGUMENT_BYTES};

const MAX_DEPTH: usize = 32;

/// The arguments between the parentheses of a call, or None when the text is anything else.
pub(crate) fn parse(text: &str) -> Option<Map<String, Value>> {
    Reader { rest: text }.fields(None, 0)
}

struct Reader<'a> {
    rest: &'a str,
}

impl<'a> Reader<'a> {
    fn eat(&mut self, token: &str) -> bool {
        self.rest = self.rest.trim_start();
        let rest = self.rest.strip_prefix(token);
        self.rest = rest.unwrap_or(self.rest);
        rest.is_some()
    }

    fn at_end(&mut self, close: Option<&str>) -> bool {
        match close {
            Some(close) => self.eat(close),
            None => self.rest.trim().is_empty(),
        }
    }

    fn fields(&mut self, close: Option<&str>, depth: usize) -> Option<Map<String, Value>> {
        let mut fields = Map::new();
        while !self.at_end(close) {
            if !fields.is_empty() && !self.eat(",") {
                return None;
            }
            self.rest = self.rest.trim_start();
            let key = match self.quoted()? {
                Some(key) => key,
                None => self
                    .word(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))?
                    .to_owned(),
            };
            if !self.eat(":") {
                return None;
            }
            let value = self.value(depth + 1)?;
            fields.insert(key, value);
        }
        Some(fields)
    }

    fn items(&mut self, depth: usize) -> Option<Vec<Value>> {
        let mut items = Vec::new();
        while !self.eat("]") {
            if !items.is_empty() && !self.eat(",") {
                return None;
            }
            items.push(match self.left_out("item") {
                Some(note) => Value::String(note),
                None => self.value(depth + 1)?,
            });
        }
        Some(items)
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.rest = self.rest.trim_start();
        if let Some(mut text) = self.quoted()? {
            // A long string is printed as several, joined with "+".
            while self.eat("+") {
                self.rest = self.rest.trim_start();
                text.push_str(&self.quoted()??);
            }
            if let Some(note) = self.left_out("character") {
                text.push_str(&note);
            }
            return Some(Value::String(text));
        }
        for cut in ["[Object]", "[Array]"] {
            if self.eat(cut) {
                return Some(Value::String(cut.to_owned()));
            }
        }
        if self.eat("{") {
            return self.fields(Some("}"), depth).map(Value::Object);
        }
        if self.eat("[") {
            return self.items(depth).map(Value::Array);
        }
        match self.word(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.'))? {
            "undefined" | "null" => Some(Value::Null),
            "true" => Some(Value::Bool(true)),
            "false" => Some(Value::Bool(false)),
            number => serde_json::from_str(number).ok().map(Value::Number),
        }
    }

    fn word(&mut self, part: impl Fn(char) -> bool) -> Option<&'a str> {
        let end = self.rest.find(|c| !part(c)).unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        (!word.is_empty()).then_some(word)
    }

    /// "... 3 more items", which stands for what the CLI did not print.
    fn left_out(&mut self, unit: &str) -> Option<String> {
        let (count, rest) = self
            .rest
            .trim_start()
            .strip_prefix("... ")?
            .split_once(" more ")?;
        let rest = rest.strip_prefix(unit)?;
        let count: u64 = count.parse().ok()?;
        self.rest = rest.strip_prefix('s').unwrap_or(rest);
        Some(format!("… {count} more {unit}s"))
    }

    /// Some(None) when no string starts here, None when one is broken.
    fn quoted(&mut self) -> Option<Option<String>> {
        let mut chars = self.rest.chars();
        let Some(quote) = chars.next().filter(|c| matches!(c, '\'' | '"' | '\x60')) else {
            return Some(None);
        };
        let mut text = String::new();
        loop {
            match chars.next()? {
                c if c == quote => break,
                '\n' => return None,
                '\\' => text.push(match chars.next()? {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'v' => '\u{b}',
                    'x' => code(&mut chars, 2)?,
                    'u' => code(&mut chars, 4)?,
                    other => other,
                }),
                c => text.push(c),
            }
        }
        self.rest = chars.as_str();
        Some(Some(text))
    }
}

fn code(chars: &mut std::str::Chars<'_>, digits: usize) -> Option<char> {
    let hex = chars.as_str().get(..digits)?;
    let code = u32::from_str_radix(hex, 16).ok()?;
    chars.nth(digits - 1);
    Some(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER))
}

/// The fields with long texts cut. None when another value is as long.
pub(crate) fn bounded(fields: Map<String, Value>) -> Option<Map<String, Value>> {
    let bounded = fields.into_iter().map(|(key, value)| match value {
        Value::String(text) => Some((key, Value::String(BoundedText::arguments(&text)))),
        value => (value.to_string().len() <= MAX_ARGUMENT_BYTES).then_some((key, value)),
    });
    bounded.collect()
}

/// What the row of a call is called: the title the agent gave it, else the name of the tool. A command shows itself.
pub(crate) fn row_title(name: &str, fields: Option<&Map<String, Value>>) -> String {
    let text = |key: &str| {
        let text = fields?.get(key)?.as_str()?.lines().next()?.trim();
        (!text.is_empty()).then(|| text.chars().take(120).collect::<String>())
    };
    match name {
        // The name of the tool first: the words after it are the agent's.
        "repl" => text("title").map_or_else(|| name.to_owned(), |title| format!("Repl: {title}")),
        "search_tools" => text("query").map_or_else(
            || "Searched tools".to_owned(),
            |query| format!("Searched tools: {query}"),
        ),
        _ => name.to_owned(),
    }
}

/// The kind and the input of a call, in the fields other agents use.
pub(crate) fn tool_input(
    name: &str,
    printed: &str,
    fields: Option<&Map<String, Value>>,
) -> (&'static str, Value) {
    let is_shown = |fields: &&Map<String, Value>| {
        name != "bash" || fields.get("command").is_some_and(Value::is_string)
    };
    let input = match fields.filter(is_shown) {
        Some(fields) => json!(fields),
        // A command is always shown, if need be as it was printed.
        None if name == "bash" => json!({ "command": printed }),
        None if printed.is_empty() => json!({}),
        None => json!({ "args": printed }),
    };
    // A file counts as changed only when the result says so.
    let kind = match name {
        "bash" => "execute",
        "websearch" => "search",
        "webfetch" => "fetch",
        _ => "other",
    };
    (kind, input)
}
