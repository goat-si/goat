//! A client terminal's output: what is retained, what the agent gets of it, and the file with the whole.

use std::collections::VecDeque;
use std::sync::Arc;

use goat2_contracts::ThreadId;
use goat2_engine_api::output_cap::{ToolOutputSink, cut_middle};
use tokio::sync::OnceCell;

use crate::tool_redaction::ToolRedaction;

/// What `terminal/output` answers of a longer output's start and end when the agent named no limit. The
/// timeline keeps the retained output ([super::ClientTerminals::snapshot]).
pub(super) const ANSWER_HEAD_BYTES: usize = 16 * 1024;
pub(super) const ANSWER_TAIL_BYTES: usize = 24 * 1024;

/// v1 `OutputBufferState` with `appendOutput`, `trimOutputStart` and `readOutput` (:36-78).
#[derive(Debug)]
pub(super) struct OutputBuffer {
    chunks: VecDeque<Vec<u8>>,
    pub(super) bytes: usize,
    pub(super) truncated: bool,
    limit: usize,
    /// The first bytes of the output that left `chunks`, at most `head_limit`.
    head: Vec<u8>,
    head_limit: usize,
    /// Bytes that left `chunks` and are not in `head`, and the line breaks among them.
    gone: usize,
    gone_lines: usize,
    /// Reading stopped before the output ended: something the command left behind held its pipe.
    pub(super) incomplete: bool,
}

/// What a terminal still holds of its output.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Held {
    /// The start, a note for what is gone after it, and the end.
    pub(super) bytes: Vec<u8>,
    pub(super) gone: usize,
    pub(super) gone_lines: usize,
    pub(super) incomplete: bool,
}

fn gap(gone: usize) -> String {
    format!("\n[... {gone} bytes not kept ...]\n")
}

fn is_continuation(byte: u8) -> bool {
    byte & 0b1100_0000 == 0b1000_0000
}

/// The length of `bytes` without a UTF-8 character that its end cuts apart.
fn whole_chars(bytes: &[u8]) -> usize {
    let Some(back) = (1..=bytes.len().min(3)).find(|n| !is_continuation(bytes[bytes.len() - n]))
    else {
        return bytes.len();
    };
    let start = bytes.len() - back;
    let needs = match bytes[start] {
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => 1,
    };
    if needs > back { start } else { bytes.len() }
}

impl OutputBuffer {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            chunks: VecDeque::new(),
            bytes: 0,
            truncated: false,
            limit,
            head: Vec::new(),
            head_limit: 0,
            gone: 0,
            gone_lines: 0,
            incomplete: false,
        }
    }

    /// Keeps the output's first bytes past the limit too.
    pub(super) fn keeping_head(mut self, head_limit: usize) -> Self {
        self.head_limit = head_limit;
        self
    }

    pub(super) fn append(&mut self, chunk: Vec<u8>) {
        if chunk.is_empty() {
            return;
        }
        self.bytes += chunk.len();
        self.chunks.push_back(chunk);
        // The spec truncates from the beginning of the output.
        if self.bytes > self.limit {
            self.trim_start(self.bytes - self.limit);
        }
    }

    /// Drops up to `count` bytes from the start; returns how many went.
    pub(super) fn trim_start(&mut self, count: usize) -> usize {
        let mut remaining = count.min(self.bytes);
        let removed = remaining;
        while remaining > 0 {
            let Some(head) = self.chunks.front_mut() else {
                break;
            };
            let leaving = &head[..head.len().min(remaining)];
            let room = self.head_limit - self.head.len();
            let (kept, gone) = leaving.split_at(leaving.len().min(room));
            self.head.extend_from_slice(kept);
            self.gone += gone.len();
            self.gone_lines += gone.iter().filter(|b| **b == b'\n').count();
            if head.len() <= remaining {
                remaining -= head.len();
                self.bytes -= head.len();
                self.chunks.pop_front();
            } else {
                head.drain(..remaining);
                self.bytes -= remaining;
                remaining = 0;
            }
            self.truncated = true;
        }
        removed
    }

    /// The output as text; a truncated start begins at a UTF-8 character boundary.
    pub(super) fn read(&self) -> String {
        let mut all = Vec::with_capacity(self.bytes);
        for chunk in &self.chunks {
            all.extend_from_slice(chunk);
        }
        let start = if self.truncated {
            all.iter()
                .take_while(|b| (**b & 0b1100_0000) == 0b1000_0000)
                .count()
        } else {
            0
        };
        String::from_utf8_lossy(&all[start..]).into_owned()
    }

    /// Everything still held, the kept start included. A character the gap cut apart is gone whole.
    pub(super) fn held(&self) -> Held {
        let rest = self.chunks.iter().flatten();
        let (mut head, mut skip) = (self.head.len(), 0);
        if self.gone > 0 {
            head = whole_chars(&self.head);
            skip = rest
                .clone()
                .take(3)
                .take_while(|b| is_continuation(**b))
                .count();
        }
        let gone = self.gone + (self.head.len() - head) + skip;
        let mut all = Vec::with_capacity(self.head.len() + self.bytes + 64);
        all.extend_from_slice(&self.head[..head]);
        if gone > 0 {
            all.extend_from_slice(gap(gone).as_bytes());
        }
        all.extend(rest.skip(skip));
        Held {
            bytes: all,
            gone,
            gone_lines: self.gone_lines,
            incomplete: self.incomplete,
        }
    }
}

/// Where a session keeps whole outputs its agent got cut.
#[derive(Clone)]
pub(super) struct OutputFiles {
    pub(super) thread: ThreadId,
    pub(super) sink: ToolOutputSink,
    /// The session's own secrets; the sink removes the host's.
    pub(super) redaction: Arc<ToolRedaction>,
    /// Terminal numbers start again with each session, file names must not.
    pub(super) session: String,
}

/// An output as the agent gets it, and whether it was cut.
pub(super) async fn answer(
    held: Held,
    ended: bool,
    files: Option<OutputFiles>,
    saved: &OnceCell<Option<String>>,
    number: &str,
) -> (String, bool) {
    let gone = held.gone;
    let text = String::from_utf8_lossy(&held.bytes).into_owned();
    if cut_middle(&text, ANSWER_HEAD_BYTES, ANSWER_TAIL_BYTES).is_none() {
        return (text, gone > 0);
    }
    let text = Arc::new(text);
    let path = match (&files, ended) {
        (Some(files), true) => {
            let write = || save(files.clone(), Arc::clone(&text), number);
            saved.get_or_init(write).await.clone()
        }
        _ => None,
    };
    let note = match (&path, ended) {
        (Some(path), _) if gone > 0 => {
            format!("Output without {gone} bytes of its middle, secrets removed: {path}")
        }
        (Some(path), _) if held.incomplete => {
            format!("Output until reading stopped after the exit, secrets removed: {path}")
        }
        (Some(path), _) => format!("Full output, secrets removed: {path}"),
        (None, false) if files.is_some() => {
            "The command still runs; ask again after it exits for a file with its output."
                .to_owned()
        }
        (None, _) => "The omitted part was not saved.".to_owned(),
    };
    match cut_middle(&text, ANSWER_HEAD_BYTES, ANSWER_TAIL_BYTES) {
        Some(mut cut) => {
            if gone > 0 {
                // Count what is gone, not the note that stands for it. The note lies in the omitted
                // part, or at its edge.
                let note = gap(gone);
                let at = text.find(&note).unwrap_or(cut.head.len());
                let left_out = cut.head.len()..text.len() - cut.tail.len();
                let hidden = (at + note.len())
                    .min(left_out.end)
                    .saturating_sub(at.max(left_out.start));
                let hidden_lines = if hidden == note.len() { 2 } else { 0 };
                cut.original_bytes = cut.original_bytes + gone - note.len();
                cut.omitted_bytes = cut.omitted_bytes + gone - hidden;
                cut.original_lines = (cut.original_lines + held.gone_lines).saturating_sub(2);
                cut.omitted_lines =
                    (cut.omitted_lines + held.gone_lines).saturating_sub(hidden_lines);
            }
            (cut.render(&note), true)
        }
        None => (text.as_str().to_owned(), gone > 0),
    }
}

async fn save(files: OutputFiles, text: Arc<String>, number: &str) -> Option<String> {
    let name = format!("command-{}-{number}.log", files.session);
    // Redaction and the write take a while for megabytes of output.
    tokio::task::spawn_blocking(move || {
        let text = files.redaction.scrub_text(&text);
        (files.sink)(&files.thread, &name, text)
    })
    .await
    .ok()
    .flatten()
    .map(|path| path.display().to_string())
}

#[cfg(all(test, unix))]
#[path = "output_tests.rs"]
mod tests;
