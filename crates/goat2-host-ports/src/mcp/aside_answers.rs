//! The answers this host gave to the GOAT tool calls of Aside turns, to know those calls in the thread.
//!
//! Aside reaches GOAT through a server of its own settings, so its tool rows carry whatever name that server has
//! there, and another server may have the same. A row is GOAT's only when it shows an answer this host gave to
//! the same tool in the same run ([super::aside_turns]). That changes how the row reads and allows nothing.

use std::collections::VecDeque;

use goat2_contracts::{CompactToolOutput, RunId, ThreadId, TurnItem, TurnItemBody};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Answers kept while their rows are not finished, all threads together.
const MAX_ANSWERS: usize = 256;
/// Compared of an answer whose output the bridge cut. It says how much is missing, so the length is compared too.
const START_BYTES: usize = 1024;
/// Another server could give a shorter answer by chance.
const MIN_ANSWER_BYTES: usize = 32;

pub struct AsideAnswer {
    pub thread: ThreadId,
    pub run: RunId,
    /// The tool as Aside called it, such as goat_call.
    pub tool: String,
    /// The path that ran, such as thread.read.
    pub path: String,
    pub text: String,
    pub meta: Option<Box<CompactToolOutput>>,
}

struct Noted {
    /// Its text is only the start.
    answer: AsideAnswer,
    len: usize,
    hash: [u8; 32],
}

impl Noted {
    fn is_shown_as(&self, shown: &str) -> bool {
        let shown = shown.trim();
        if shown.len() == self.len {
            return hash(shown) == self.hash;
        }
        let cut = shown.strip_suffix(" bytes not shown]");
        cut.and_then(|cut| cut.rsplit_once("… ["))
            .is_some_and(|(kept, missing)| {
                let missing = missing.parse().ok();
                kept.len() >= START_BYTES
                    && kept.starts_with(&self.answer.text)
                    && missing.and_then(|missing| kept.len().checked_add(missing)) == Some(self.len)
            })
    }
}

fn hash(text: &str) -> [u8; 32] {
    Sha256::digest(text).into()
}

#[derive(Default)]
pub(super) struct AsideAnswers(VecDeque<Noted>);

impl AsideAnswers {
    pub(super) fn note(&mut self, mut answer: AsideAnswer) {
        let text = answer.text.trim();
        let (len, hash) = (text.len(), hash(text));
        if len < MIN_ANSWER_BYTES {
            return;
        }
        if self.0.len() >= MAX_ANSWERS {
            self.0.pop_front();
        }
        answer.text = text[..text.floor_char_boundary(START_BYTES)].to_owned();
        self.0.push_back(Noted { answer, len, hash });
    }

    pub(super) fn end_run(&mut self, thread: &ThreadId, run: &RunId) {
        self.0
            .retain(|a| (&a.answer.thread, &a.answer.run) != (thread, run));
    }

    /// Gives a finished row that shows one of the answers the name and the facts of a GOAT call.
    pub(super) fn recognise(&mut self, thread: &ThreadId, run: &RunId, item: &mut TurnItem) {
        let TurnItemBody::DynamicTool {
            tool_name: Some(tool_name),
            input,
            output: Some(output),
            output_meta,
            ..
        } = &mut item.body
        else {
            return;
        };
        // How goat2-engine-acp names a call of Aside to an MCP server.
        let of_server = (tool_name.strip_prefix("aside(")).and_then(|name| name.strip_suffix(')'));
        let Some((_, tool)) = of_server.and_then(|name| name.rsplit_once('.')) else {
            return;
        };
        let Value::String(text) = &*output else {
            return;
        };
        let mut same = self.0.iter().enumerate().filter(|(_, noted)| {
            let a = &noted.answer;
            (&a.thread, &a.run, a.tool.as_str()) == (thread, run, tool) && noted.is_shown_as(text)
        });
        let Some((at, first)) = same.next() else {
            return;
        };
        // An answer whose row had no certain owner still waits, so equal answers may be of different calls.
        if same.any(|(_, noted)| noted.answer.path != first.answer.path) {
            return;
        }
        let Some(Noted { answer, .. }) = self.0.remove(at) else {
            return;
        };
        *tool_name = match answer.path.as_str() {
            "code.run" => "goat_run".to_owned(),
            "screen.run" => "goat_screen_run".to_owned(),
            _ => format!("goat.{tool}"),
        };
        *input = json!({ "path": answer.path });
        *output = json!({ "content": [{ "type": "text", "text": text }] });
        *output_meta = answer.meta;
        item.title = None;
    }
}
