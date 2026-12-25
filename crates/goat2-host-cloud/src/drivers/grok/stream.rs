//! What a working agent said since the last look, read from the event stream of its run.
//!
//! Text is kept only as a whole message, which ends at a tool call or at the end of the run, and the position moves only there. So a
//! credential is always redacted together with the words around it, never in two halves.

use serde_json::Value;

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
    /// The latest whole message.
    pub(super) message: Option<String>,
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
        match event.name.as_str() {
            "assistant" => {
                if self.text.len() < MAX_MESSAGE {
                    self.text += data["text"].as_str().unwrap_or_default();
                }
                return;
            }
            "tool_call" => {}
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
            self.message = Some(text);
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
        assert_eq!((&story.message, &story.position), (&None, &None));
        story.push(said(2, "abcdefghijklmnopqrstuvwxyz").as_bytes());
        assert_eq!((&story.message, &story.position), (&None, &None));
        story.push(TOOL.as_bytes());
        let whole = "Authorization: Bearer abcdefghijklmnopqrstuvwxyz";
        assert_eq!(story.message.as_deref(), Some(whole));
        assert_eq!(story.position.as_deref(), Some("9"));
        assert!(!story.over);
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
            assert_eq!(story.message.as_deref(), Some("Done: ü"), "{size}");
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
