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
    /// Every byte that left `chunks`.
    trimmed: usize,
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
            trimmed: 0,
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
            let gone = &head[..head.len().min(remaining)];
            let room = self.head_limit - self.head.len();
            self.head.extend_from_slice(&gone[..gone.len().min(room)]);
            self.trimmed += gone.len();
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

    /// Everything still held, the kept start included, and how many bytes between it and the rest are
    /// gone.
    pub(super) fn held(&self) -> (Vec<u8>, usize) {
        let gone = self.trimmed - self.head.len();
        let mut all = Vec::with_capacity(self.head.len() + self.bytes + 64);
        all.extend_from_slice(&self.head);
        if gone > 0 {
            all.extend_from_slice(format!("\n[... {gone} bytes not kept ...]\n").as_bytes());
        }
        for chunk in &self.chunks {
            all.extend_from_slice(chunk);
        }
        (all, gone)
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
    text: String,
    gone: usize,
    ended: bool,
    files: Option<OutputFiles>,
    saved: &OnceCell<Option<String>>,
    number: &str,
) -> (String, bool) {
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
            format!("Secrets removed, {gone} bytes of the middle were not kept: {path}")
        }
        (Some(path), _) => format!("Full output, secrets removed: {path}"),
        (None, false) if files.is_some() => {
            "The command still runs; ask again after it exits for a file with the full output."
                .to_owned()
        }
        (None, _) => "The omitted part was not saved.".to_owned(),
    };
    match cut_middle(&text, ANSWER_HEAD_BYTES, ANSWER_TAIL_BYTES) {
        Some(cut) => (cut.render(&note), true),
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
