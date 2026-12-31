// discipline-allow: pr-oversized-diff one new self-contained module decides which call owns which output, and shipping the parser without it would lose or misplace output
//! The calls of one step of the model and what they printed: which call owns which output.
//!
//! No output is lost. What has no certain owner is shown in a row of its own.

use serde_json::{Map, Value, json};

use crate::cli::CliStreamEvent;

/// Most bytes kept of one tool's arguments, and of its output. Aside itself ends an output near 16,000 characters,
/// which can take four bytes each.
pub(crate) const MAX_ARGUMENT_BYTES: usize = 16 * 1024;
const MAX_TOOL_TEXT_BYTES: usize = 64 * 1024;
/// About what the outputs of one step may take together, and what a row without an owner shows of them.
const MAX_BATCH_BYTES: usize = 4 * 1024 * 1024;
const MAX_APART_BYTES: usize = 256 * 1024;
const MAX_APART_PIECES: usize = 1024;
const MAX_APART_NAMES: usize = 8;

/// The start of texts that only one of Aside's tools prints, and that tool.
const SIGNATURES: &[(&str, &str)] = &[
    ("Read image file [", "read_file"),
    ("Displayed image saved to: ", "repl"),
    ("Successfully wrote '", "write_file"),
    ("Successfully replaced ", "edit_file"),
    ("Successfully appended to ", "edit_file"),
    ("Todo list updated:", "write_todos"),
];

#[derive(Default)]
pub(crate) struct Batch {
    calls: Vec<Call>,
    pieces: Vec<Piece>,
    /// The calls have their results, and GOAT writes a row only once.
    shown: bool,
    /// The output may hold more than the results of these calls.
    pub(crate) doubt: bool,
}

struct Call {
    id: String,
    name: String,
    fields: Map<String, Value>,
    ended: bool,
}

impl Call {
    fn text(&self, field: &str) -> &str {
        let text = self.fields.get(field).and_then(Value::as_str);
        text.unwrap_or_default()
    }

    /// What the call changed, when the CLI says that it did so to this very file. None when a part is not known or
    /// has no place in a diff: the row then shows the arguments and the result as they are.
    fn change(&self, output: &str) -> Option<Value> {
        let done = output.trim().strip_prefix("Successfully ")?;
        let has_only = |own: &[&str]| self.fields.keys().all(|key| own.contains(&key.as_str()));
        let edits = self.fields.get("edits").and_then(Value::as_array);
        let texts = |key: &str| {
            let edits = edits.into_iter().flatten();
            let texts = edits.map(|edit| edit.get(key)?.as_str().filter(|text| !is_cut(text)));
            Some(texts.collect::<Option<Vec<_>>>()?.join("\n"))
        };
        let (path, expected, old, new) = match self.name.as_str() {
            "write_file" if has_only(&["file_path", "content"]) => {
                let (path, new) = (self.text("file_path"), self.text("content"));
                (path, format!("wrote '{path}'"), None, new.to_owned())
            }
            "edit_file" if has_only(&["path", "edits", "appendText"]) => {
                let (path, added) = (self.text("path"), self.text("appendText"));
                let (count, old) = (edits.map_or(0, Vec::len), Some(texts("oldText")?));
                match added {
                    "" => {
                        let expected = format!("replaced {count} block(s) in {path}.");
                        (path, expected, old, texts("newText")?)
                    }
                    _ if count == 0 => {
                        (path, format!("appended to {path}."), old, added.to_owned())
                    }
                    // The CLI was not seen to say that it did both.
                    _ => return None,
                }
            }
            _ => return None,
        };
        (done == expected && !path.is_empty() && !is_cut(&new))
            .then(|| json!({ "type": "diff", "path": path, "oldText": old, "newText": new }))
    }
}

/// Whether a text ends in the note of the CLI or of [BoundedText] about what is missing.
fn is_cut(text: &str) -> bool {
    let note = text.rsplit_once("… ").map_or("", |(_, note)| note);
    note.ends_with(" bytes not shown]") || note.ends_with(" more characters")
}

/// A part of the output, up to the next line that looks like the start of a result.
struct Piece {
    start: Start,
    text: BoundedText,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Start {
    /// The start of a result.
    Certain,
    /// Looks like one, but may be a line of the result before it.
    Possible,
    /// Text that no result announced.
    Unmarked,
}

impl Start {
    pub(crate) fn of_result(certain: bool) -> Self {
        if certain {
            Self::Certain
        } else {
            Self::Possible
        }
    }
}

pub(crate) struct BoundedText {
    text: String,
    limit: usize,
    cut: usize,
}

impl BoundedText {
    fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            limit,
            cut: 0,
        }
    }

    /// The arguments of a call, as far as they are kept.
    pub(crate) fn arguments(text: &str) -> String {
        let mut arguments = Self::new(MAX_ARGUMENT_BYTES);
        arguments.push(text);
        arguments.shown()
    }

    fn push(&mut self, text: &str) {
        if self.cut > 0 {
            self.limit = self.text.len();
        }
        let kept = text.floor_char_boundary(self.limit - self.text.len());
        self.text.push_str(&text[..kept]);
        self.cut += text.len() - kept;
    }

    fn append(&mut self, other: &Self) {
        self.push(&other.text);
        self.cut += other.cut;
    }

    fn shown(&self) -> String {
        match self.cut {
            0 => self.text.trim_end().to_owned(),
            cut => format!("{}… [{cut} bytes not shown]", self.text),
        }
    }
}

impl Batch {
    pub(crate) fn call(&mut self, id: String, name: String, fields: Map<String, Value>) {
        self.calls.push(Call {
            id,
            name,
            fields,
            ended: false,
        });
    }

    pub(crate) fn has_output(&self) -> bool {
        self.shown || !self.pieces.is_empty()
    }

    /// The first line of what may be a result, or text that none announced.
    pub(crate) fn start(&mut self, start: Start, line: &str) {
        let parts = self.calls.len() + self.pieces.len() + 1;
        if start == Start::Possible && self.pieces.len() > 4 * self.calls.len() + 64 {
            return self.line(&format!(" > {line}"));
        }
        let mut text = BoundedText::new(MAX_TOOL_TEXT_BYTES.min(MAX_BATCH_BYTES / parts));
        text.push(line);
        self.pieces.push(Piece { start, text });
    }

    /// A further line of the output.
    pub(crate) fn line(&mut self, line: &str) {
        match self.pieces.last_mut() {
            Some(piece) => {
                piece.text.push("\n");
                piece.text.push(line);
            }
            None if line.is_empty() => {}
            None => self.unmarked(line),
        }
    }

    /// Text outside of a result.
    pub(crate) fn unmarked(&mut self, line: &str) {
        match self.pieces.last() {
            Some(piece) if piece.start == Start::Unmarked => self.line(line),
            _ => self.start(Start::Unmarked, line),
        }
    }

    /// Shows the results in their calls. None when the owner of one is in doubt.
    pub(crate) fn show_owned(&mut self) -> Option<Vec<CliStreamEvent>> {
        if self.pieces.is_empty() {
            return Some(Vec::new());
        }
        let unmarked = |piece: &Piece| piece.start == Start::Unmarked;
        if self.shown || self.doubt || self.pieces.iter().any(unmarked) {
            return None;
        }
        let mut results: Vec<BoundedText> = Vec::new();
        for piece in &self.pieces {
            match results.last_mut() {
                Some(result) if piece.start != Start::Certain => {
                    result.push("\n > ");
                    result.append(&piece.text);
                }
                _ => {
                    let mut result = BoundedText::new(MAX_TOOL_TEXT_BYTES);
                    result.append(&piece.text);
                    results.push(result);
                }
            }
        }
        let fits = |(call, result): (&Call, &BoundedText)| {
            let mut signatures = SIGNATURES.iter();
            let signature = signatures.find(|(start, _)| result.text.starts_with(start));
            self.calls.len() == 1 || signature.is_none_or(|(_, name)| call.name == *name)
        };
        if results.len() != self.calls.len() || !self.calls.iter().zip(&results).all(fits) {
            return None;
        }
        self.shown = true;
        self.pieces.clear();
        let shown = self.calls.iter_mut().zip(results).map(|(call, text)| {
            call.ended = true;
            let output = text.shown();
            CliStreamEvent::ToolResult {
                id: call.id.clone(),
                change: call.change(&output),
                output,
            }
        });
        Some(shown.collect())
    }

    /// Shows what is left in a row of its own, which names the calls.
    pub(crate) fn show_apart(&self, number: u64) -> Vec<CliStreamEvent> {
        if self.pieces.is_empty() {
            return Vec::new();
        }
        let mut names: Vec<&str> = Vec::new();
        for call in &self.calls {
            if names.len() < MAX_APART_NAMES && !names.contains(&call.name.as_str()) {
                names.push(&call.name);
            }
        }
        let names = names.join(", ");
        let (pieces, left_out) = self
            .pieces
            .split_at(self.pieces.len().min(MAX_APART_PIECES));
        let mut text = String::new();
        for piece in pieces {
            let mut share = BoundedText::new(MAX_APART_BYTES / pieces.len());
            share.append(&piece.text);
            if !text.is_empty() {
                text.push('\n');
                if piece.start != Start::Unmarked {
                    text.push_str("\n > ");
                }
            }
            text.push_str(&share.shown());
        }
        if !left_out.is_empty() {
            text.push_str(&format!("\n\n[{} more outputs not shown]", left_out.len()));
        }
        let id = format!("cli-output-{number}");
        vec![
            CliStreamEvent::ToolStart {
                id: id.clone(),
                name: match self.calls.len() {
                    0 => "Output of an earlier call".to_owned(),
                    1 => format!("Output of a call ({names})"),
                    count => format!("Output of {count} parallel calls ({names})"),
                },
                args_preview: String::new(),
                fields: None,
            },
            result(&id, text),
        ]
    }

    /// Ends the calls that printed nothing, or nothing that is surely theirs.
    pub(crate) fn close(&self) -> impl Iterator<Item = CliStreamEvent> {
        let open = self.calls.iter().filter(|call| !call.ended);
        open.map(|call| result(&call.id, String::new()))
    }
}

fn result(id: &str, output: String) -> CliStreamEvent {
    CliStreamEvent::ToolResult {
        id: id.to_owned(),
        output,
        change: None,
    }
}
