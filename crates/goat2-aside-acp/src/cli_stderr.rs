//! Parser of the text the Aside CLI writes to stderr during a turn (NO_COLOR, without --json).

use crate::cli::CliStreamEvent;

/// Most bytes kept of one tool's arguments, and of its output.
const MAX_TOOL_TEXT_BYTES: usize = 16 * 1024;

/// Stateful parser for non-JSON `NO_COLOR=1` `aside` CLI `stderr` lines.
#[derive(Default)]
pub struct StderrLineParser {
    block: Block,
    active_tool_id: Option<String>,
    tool_seq: u64,
}

/// What a line without a marker of its own continues.
#[derive(Default)]
enum Block {
    #[default]
    None,
    Thinking,
    Call(OpenCall),
    Output(ToolOutput),
}

/// A tool call whose closing parenthesis has not arrived.
struct OpenCall {
    name: String,
    args: BoundedText,
    /// Open parentheses, the one of the call included.
    depth: i64,
    in_thinking: bool,
}

struct ToolOutput {
    id: String,
    text: BoundedText,
    /// Lines arrived after the last reported result.
    unreported: bool,
}

#[derive(Default)]
struct BoundedText {
    text: String,
    full: bool,
}

impl BoundedText {
    fn push(&mut self, text: &str) {
        if self.full {
            return;
        }
        let room = MAX_TOOL_TEXT_BYTES - self.text.len();
        self.full = text.len() > room;
        self.text.push_str(&text[..text.floor_char_boundary(room)]);
        if self.full {
            self.text.push('…');
        }
    }

    fn push_line(&mut self, line: &str) {
        self.push("\n");
        self.push(line);
    }
}

impl StderrLineParser {
    pub fn feed_line(&mut self, raw_line: &str) -> Vec<CliStreamEvent> {
        let line = raw_line.trim_end_matches(&['\r', '\n'][..]);
        let text = line.trim();
        if text.is_empty() {
            match &mut self.block {
                Block::Call(call) => call.args.push_line(""),
                Block::Output(output) => output.text.push_line(""),
                Block::None | Block::Thinking => self.block = Block::None,
            }
            return Vec::new();
        }

        // An empty line of output may have lost the space after its mark.
        if let Some(output) = line.strip_prefix(" > ").or((line == " >").then_some("")) {
            return self.output_line(output);
        }
        // Inside a tool's text an indented line is part of it, whatever it says.
        let in_tool_text = matches!(self.block, Block::Call(_) | Block::Output(_));
        if (!in_tool_text || !line.starts_with(char::is_whitespace))
            && let Some(events) = self.marker(line, text)
        {
            return events;
        }

        match &mut self.block {
            Block::Call(_) => self.call_line(line),
            Block::Output(output) => {
                output.text.push_line(line);
                output.unreported = true;
                Vec::new()
            }
            Block::Thinking => vec![CliStreamEvent::ThoughtDelta(format!("{line}\n"))],
            Block::None => Vec::new(),
        }
    }

    /// Reports what is still open when stderr ends.
    pub fn finish(&mut self) -> Vec<CliStreamEvent> {
        match std::mem::take(&mut self.block) {
            Block::Call(call) if call.in_thinking => {
                let text = format!("{}({}\n", call.name, call.args.text);
                vec![CliStreamEvent::ThoughtDelta(text)]
            }
            Block::Call(call) => vec![self.start_tool(call.name, &call.args.text, None)],
            Block::Output(output) if output.unreported => vec![CliStreamEvent::ToolResult {
                id: output.id,
                output: output.text.text.trim_end().to_owned(),
            }],
            Block::Output(_) | Block::Thinking | Block::None => Vec::new(),
        }
    }

    /// The events of a line that starts something new.
    fn marker(&mut self, line: &str, text: &str) -> Option<Vec<CliStreamEvent>> {
        let after = |prefix: &str| {
            text.strip_prefix(prefix)
                .map(str::trim)
                .filter(|rest| !rest.is_empty())
                .map(str::to_owned)
        };
        if let Some(id) =
            after("created new session:").or_else(|| after("continuing existing session:"))
        {
            return Some(self.replace_block(Block::None, CliStreamEvent::SessionId(id)));
        }
        if let Some(rest) = line.strip_prefix("Thinking:") {
            let mut events = self.finish();
            self.block = Block::Thinking;
            let thought = rest.trim_start();
            if !thought.is_empty() {
                events.push(CliStreamEvent::ThoughtDelta(format!("{thought}\n")));
            }
            return Some(events);
        }
        if let Some(message) = after("• Error").or_else(|| after("Error:")) {
            return Some(self.replace_block(Block::None, CliStreamEvent::ErrorLine(message)));
        }

        let (name, rest) = split_call(text)?;
        let depth = 1 + parenthesis_balance(rest);
        if let Some((args, id)) = split_call_id(rest)
            // Inside another call, "g(a)) [id]" is the end of that call.
            && !(depth < 0 && matches!(self.block, Block::Call(_)))
        {
            let mut events = self.finish();
            events.push(self.start_tool(name.to_owned(), args, Some(id.to_owned())));
            return Some(events);
        }
        if matches!(self.block, Block::Call(_)) {
            return None;
        }
        if depth <= 0
            && let Some(args) = rest.strip_suffix(')')
        {
            let mut events = self.finish();
            events.push(self.start_tool(name.to_owned(), args, None));
            return Some(events);
        }
        if depth <= 0 {
            return None;
        }
        let in_thinking = matches!(self.block, Block::Thinking);
        let events = self.finish();
        let mut args = BoundedText::default();
        args.push(rest);
        self.block = Block::Call(OpenCall {
            name: name.to_owned(),
            args,
            depth,
            in_thinking,
        });
        Some(events)
    }

    fn replace_block(&mut self, block: Block, event: CliStreamEvent) -> Vec<CliStreamEvent> {
        let mut events = self.finish();
        self.block = block;
        events.push(event);
        events
    }

    fn output_line(&mut self, line: &str) -> Vec<CliStreamEvent> {
        if let Block::Output(output) = &mut self.block {
            output.text.push_line(line);
            output.unreported = true;
            return Vec::new();
        }
        // Output proves that an unfinished call was one, also after a thought.
        if let Block::Call(call) = &mut self.block {
            call.in_thinking = false;
        }
        let mut events = self.finish();
        if let Some(id) = self.active_tool_id.clone() {
            let mut text = BoundedText::default();
            text.push(line);
            events.push(CliStreamEvent::ToolResult {
                id: id.clone(),
                output: text.text.clone(),
            });
            self.block = Block::Output(ToolOutput {
                id,
                text,
                unreported: false,
            });
        }
        events
    }

    /// Adds a line to the open call, which it may end.
    fn call_line(&mut self, line: &str) -> Vec<CliStreamEvent> {
        let Block::Call(call) = &mut self.block else {
            return Vec::new();
        };
        call.depth += parenthesis_balance(line);
        let (rest, id) = match split_call_id(line.trim_end()) {
            Some((rest, id)) => (rest, Some(id.to_owned())),
            None => match line.trim_end().strip_suffix(')') {
                Some(rest) if call.depth <= 0 => (rest, None),
                _ => {
                    call.args.push_line(line);
                    return Vec::new();
                }
            },
        };
        call.args.push_line(rest);
        let (name, args) = (
            std::mem::take(&mut call.name),
            std::mem::take(&mut call.args.text),
        );
        self.block = Block::None;
        vec![self.start_tool(name, &args, id)]
    }

    fn start_tool(&mut self, name: String, args: &str, id: Option<String>) -> CliStreamEvent {
        let id = id.unwrap_or_else(|| {
            self.tool_seq += 1;
            format!("cli-tool-{}", self.tool_seq)
        });
        self.active_tool_id = Some(id.clone());
        let mut preview = BoundedText::default();
        preview.push(args.trim());
        CliStreamEvent::ToolStart {
            id,
            name,
            args_preview: preview.text,
        }
    }
}

/// "name(rest" of a line that starts like a tool call.
fn split_call(line: &str) -> Option<(&str, &str)> {
    let (name, rest) = line.split_once('(')?;
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'));
    valid.then_some((name, rest))
}

/// The text before ") [id]" and the id, when the line ends so.
fn split_call_id(line: &str) -> Option<(&str, &str)> {
    let (args, id) = line.strip_suffix(']')?.rsplit_once(") [")?;
    (!id.is_empty() && !id.contains(char::is_whitespace)).then_some((args, id))
}

/// Open minus closed parentheses, those inside quotes left out. A line whose quotes do not pair up
/// (an apostrophe, a string over several lines) counts all of them.
fn parenthesis_balance(line: &str) -> i64 {
    let (mut all, mut outside) = (0, 0);
    let mut quote = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        let step = match c {
            '(' => 1,
            ')' => -1,
            '\\' if quote.is_some() => {
                chars.next();
                0
            }
            '"' | '\'' | '`' => {
                match quote {
                    None => quote = Some(c),
                    Some(open) if open == c => quote = None,
                    Some(_) => {}
                }
                0
            }
            _ => 0,
        };
        all += step;
        if quote.is_none() {
            outside += step;
        }
    }
    if quote.is_none() { outside } else { all }
}
