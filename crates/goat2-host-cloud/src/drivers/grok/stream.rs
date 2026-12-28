//! What a working agent said since the last look, read from the event stream of its run.
//!
//! Text is kept only as a whole message, which ends at a tool call or at the end of the run, and the position moves only there. So a
//! credential is always redacted together with the words around it, never in two halves.

use std::collections::HashSet;

use serde_json::Value;

use crate::drivers::Said;

/// More than this without an end is no event of Grok.
const MAX_EVENT: usize = 4 * 1024 * 1024;
const MAX_MESSAGE: usize = 256 * 1024;

#[derive(Debug, Default, PartialEq, Eq)]
struct Event {
    id: Option<String>,
    name: String,
    data: String,
}

#[derive(Default)]
pub(super) struct Story {
    bytes: Vec<u8>,
    text: String,
    /// Whole messages, and the tools used between them.
    pub(super) said: Vec<Said>,
    /// The tool calls counted so far. A later event of a call repeats its id.
    tools: HashSet<String>,
    /// The id of the event that ended it, or of a later end.
    pub(super) position: Option<String>,
    pub(super) over: bool,
}

/// The end of the first event and of the empty line after it.
fn event_end(bytes: &[u8]) -> Option<(usize, usize)> {
    let mut line = 0;
    for (at, byte) in bytes.iter().enumerate() {
        if *byte != b'\n' {
            continue;
        }
        if bytes[line..at].iter().all(|byte| *byte == b'\r') {
            return Some((line, at + 1));
        }
        line = at + 1;
    }
    None
}

fn parse(text: &str) -> Event {
    let mut event = Event::default();
    let mut data = Vec::new();
    for line in text.lines() {
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "id" => event.id = Some(value.to_owned()),
            "event" => event.name = value.to_owned(),
            "data" => data.push(value),
            _ => {}
        }
    }
    event.data = data.join("\n");
    event
}

impl Story {
    /// The latest whole message.
    pub(super) fn message(&self) -> Option<&str> {
        self.said.iter().rev().find_map(|said| match said {
            Said::Agent(text) => Some(text.as_str()),
            Said::Steps(_) => None,
        })
    }

    /// Only the latest message, when what came before it was read already.
    pub(super) fn keep_last(&mut self) {
        let last = self.message().map(str::to_owned);
        self.said = last.map(Said::Agent).into_iter().collect();
    }

    pub(super) fn push(&mut self, part: &[u8]) {
        self.bytes.extend_from_slice(part);
        while let Some((end, next)) = event_end(&self.bytes) {
            let event = parse(&String::from_utf8_lossy(&self.bytes[..end]));
            self.bytes.drain(..next);
            self.take(event);
        }
        if self.bytes.len() > MAX_EVENT {
            self.over = true;
        }
    }

    fn take(&mut self, event: Event) {
        let data: Value = serde_json::from_str(&event.data).unwrap_or_default();
        let mut tool = false;
        match event.name.as_str() {
            "assistant" => {
                if self.text.len() < MAX_MESSAGE {
                    self.text += data["text"].as_str().unwrap_or_default();
                }
                return;
            }
            "tool_call" => tool = true,
            "result" => {
                if let Some(text) = data["text"].as_str() {
                    self.text = text.to_owned();
                }
            }
            "done" | "error" => self.over = true,
            _ => return,
        }
        let text = std::mem::take(&mut self.text);
        if !text.trim().is_empty() {
            self.said.push(Said::Agent(text));
        }
        if tool {
            let call = data["callId"].as_str();
            let new = call.is_none_or(|call| self.tools.insert(call.to_owned()));
            match self.said.last_mut() {
                _ if !new => {}
                Some(Said::Steps(count)) => *count += 1,
                _ => self.said.push(Said::Steps(1)),
            }
        }
        // An event without an id is sent again after every reconnect.
        if event.id.as_ref().is_some_and(|id| !id.is_empty()) {
            self.position = event.id;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(id: u32, text: &str) -> String {
        let data = serde_json::json!({ "text": text });
        format!("id: {id}\nevent: assistant\ndata: {data}\n\n")
    }

    const TOOL: &str = "id: 9\r\nevent: tool_call\r\ndata: {\"callId\":\"a\"}\r\n\r\n";

    #[test]
    fn a_message_is_kept_when_it_is_whole() {
        let mut story = Story::default();
        story.push(b"event: status\ndata: {\"status\":\"RUNNING\"}\n\n");
        story.push(said(1, "Authorization: Bearer ").as_bytes());
        assert_eq!((story.message(), &story.position), (None, &None));
        story.push(said(2, "abcdefghijklmnopqrstuvwxyz").as_bytes());
        assert_eq!((story.message(), &story.position), (None, &None));
        story.push(TOOL.as_bytes());
        let whole = "Authorization: Bearer abcdefghijklmnopqrstuvwxyz";
        assert_eq!(story.message(), Some(whole));
        assert_eq!(story.position.as_deref(), Some("9"));
        assert!(!story.over);
        // The same call once more, then another one.
        story.push(TOOL.as_bytes());
        story.push(TOOL.replace("\"a\"", "\"b\"").as_bytes());
        story.push(said(3, "Done.").as_bytes());
        story.push(
            b"id: 4
event: done
data: {}

",
        );
        let said = [
            Said::Agent(whole.into()),
            Said::Steps(2),
            Said::Agent("Done.".into()),
        ];
        assert_eq!(story.said, said);
    }

    #[test]
    fn events_can_arrive_in_any_parts() {
        let end = "id: 10\nevent: result\ndata: {\"text\":\"Done: ü\"}\n\nid: 11\nevent: done\ndata: {}\n\n";
        let stream = format!(": note\n\n{}{TOOL}{end}", said(1, "Reading"));
        for size in [1, 2, 7, stream.len()] {
            let mut story = Story::default();
            for part in stream.as_bytes().chunks(size) {
                story.push(part);
            }
            assert_eq!(story.message(), Some("Done: ü"), "{size}");
            assert_eq!(story.position.as_deref(), Some("11"));
            assert!(story.over);
        }
    }

    #[test]
    fn a_stream_without_an_end_is_left() {
        let mut story = Story::default();
        story.push(&vec![b'a'; MAX_EVENT + 1]);
        assert!(story.over);
    }
}
