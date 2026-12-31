// discipline-allow: pr-oversized-diff one new self-contained module decides which call owns which output, and shipping the parser without it would lose or misplace output
//! The calls of one step of the model and what they printed: which call owns which output.
//!
//! No output is lost. What has no certain owner is shown in a row of its own.

use std::time::SystemTime;

use goat2_engine_api::tool_redaction::unified_diff::line_counts;
use serde_json::{Map, Value, json};

use crate::cli::{CliStreamEvent, ResultImages};

/// Most bytes kept of one tool's arguments, and of its output. Aside itself ends an output near 16,000 characters,
/// which can take four bytes each.
pub(crate) const MAX_ARGUMENT_BYTES: usize = 16 * 1024;
const MAX_TOOL_TEXT_BYTES: usize = 64 * 1024;
/// About what the outputs of one step may take together, and what a row without an owner shows of them.
const MAX_BATCH_BYTES: usize = 4 * 1024 * 1024;
const MAX_APART_BYTES: usize = 256 * 1024;
const MAX_APART_PIECES: usize = 1024;
const MAX_APART_NAMES: usize = 8;

const READ_IMAGE: &str = "Read image file [";
pub(crate) const DISPLAYED: &str = "Displayed image saved to: ";

/// The start of texts that only one of Aside's tools prints, and that tool.
const SIGNATURES: &[(&str, &str)] = &[
    (READ_IMAGE, "read_file"),
    (DISPLAYED, "repl"),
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
    started: SystemTime,
    ended: bool,
}

impl Call {
    fn images(&self, output: &str) -> ResultImages {
        if self.name == "repl" {
            let saved = output
                .lines()
                .filter_map(|line| line.strip_prefix(DISPLAYED));
            let paths = saved.filter_map(|line| Some(line.rsplit_once(" [")?.0.to_owned()));
            return ResultImages::Displayed(paths.collect());
        }
        if self.name == "read_file" && output.starts_with(READ_IMAGE) {
            return ResultImages::Read(self.text("path").to_owned(), self.started);
        }
        ResultImages::None
    }

    /// The status of a result that starts like an error of the CLI, for a tool whose own row would hide the text.
    fn error_status(&self, output: &str) -> Option<&'static str> {
        let mut errors = ["Error: ", "EACCES: "].iter();
        match self.name.as_str() {
            _ if !errors.any(|error| output.starts_with(error)) => None,
            "write_file" | "edit_file" | "websearch" => Some("failed"),
            // A page can start like that.
            "webfetch" => Some("completed"),
            _ => None,
        }
    }

    /// The CLI prints "[image image/png 0 bytes]" for an image it leaves out, which reads like a broken one.
    fn shown(&self, output: &str) -> String {
        let line = |line: &str| match line.strip_suffix(" 0 bytes]") {
            Some(image) if self.name != "bash" && is_image_note(&format!("{image}]")) => {
                format!("{image}]")
            }
            _ => line.to_owned(),
        };
        output.split('\n').map(line).collect::<Vec<_>>().join("\n")
    }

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
        let edits = edits.map_or(&[][..], Vec::as_slice);
        let (path, expected, old, new) = match self.name.as_str() {
            "write_file" if has_only(&["file_path", "content"]) => {
                let (path, new) = (self.text("file_path"), self.text("content"));
                (path, format!("wrote '{path}'"), None, new.to_owned())
            }
            "edit_file" if has_only(&["path", "edits", "appendText"]) => {
                let (path, added) = (self.text("path"), self.text("appendText"));
                let (old, new) = edited(edits)?;
                match (edits.len(), added) {
                    (0, _) => (
                        path,
                        format!("appended to {path}."),
                        Some(old),
                        added.to_owned(),
                    ),
                    (count, "") => {
                        let expected = format!("replaced {count} block(s) in {path}.");
                        (path, expected, Some(old), new)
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

/// The old and the new lines of the edits of a file. None when a diff of them would surely count wrong. Only the edited
/// pieces are known, so for one inside a line the numbers can still be off.
fn edited(edits: &[Value]) -> Option<(String, String)> {
    let (mut old, mut new, mut sum) = (String::new(), String::new(), (0, 0));
    for edit in edits {
        let text = |key: &str| edit.get(key)?.as_str().filter(|text| !is_cut(text));
        let (before, after) = (text("oldText")?, text("newText")?);
        let whole = before.ends_with('\n');
        // The next line of the file would become a part of the last one.
        if whole != after.ends_with('\n') && !(whole && after.is_empty()) {
            return None;
        }
        let end = if whole { "" } else { "\n" };
        let (before, after) = (format!("{before}{end}"), format!("{after}{end}"));
        let (added, removed) = line_counts(&before, &after)?;
        sum = (sum.0 + added, sum.1 + removed);
        old += &before;
        new += &after;
    }
    // A line that one edit removes and another adds would count as kept.
    (line_counts(&old, &new) == Some(sum)).then_some((old, new))
}

/// "[image image/png]", which the CLI prints in place of an image.
pub(crate) fn is_image_note(line: &str) -> bool {
    let kind = line
        .strip_prefix("[image image/")
        .and_then(|line| line.strip_suffix(']'));
    kind.is_some_and(|kind| !kind.contains([' ', ']']))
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

/// No key is longer, so a longer word only loses its end.
const MAX_KEY_BYTES: usize = 4096;

/// A text that was cut, without its last word: a part of a key would not be known as a secret and stay visible.
pub(crate) fn without_broken_word(text: &str) -> &str {
    let word = text.trim_end_matches(|c: char| c.is_ascii_graphic()).len();
    &text[..word.max(text.floor_char_boundary(text.len().saturating_sub(MAX_KEY_BYTES)))]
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
        if arguments.cut == 0 {
            return arguments.text;
        }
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
            cut => {
                let whole = without_broken_word(&self.text);
                let cut = cut + self.text.len() - whole.len();
                format!("{whole}… [{cut} bytes not shown]")
            }
        }
    }
}

impl Batch {
    pub(crate) fn call(&mut self, id: String, name: String, fields: Map<String, Value>) {
        self.calls.push(Call {
            id,
            name,
            fields,
            started: SystemTime::now(),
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
                images: call.images(&output),
                error_status: call.error_status(&output),
                output: call.shown(&output),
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
        images: ResultImages::None,
        error_status: None,
    }
}
