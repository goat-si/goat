//! Server-sent events (WHATWG HTML "event stream" format) over a [reqwest::Response].
//!
//! OpenCode 1.x serves its bus on `GET /event` and OpenCode 2.x on `GET /api/event` (official
//! server docs, opencode.ai/docs/server; pinned SDKs `@opencode-ai/sdk@1.15.13` and
//! `@opencode/client@2.0.28`): one JSON object per `data:` field. The parser follows the spec:
//! lines end in LF, CRLF or CR; `:` starts a comment; `data` lines join with LF; a blank line
//! dispatches; an event with no data is dropped; `id` with a NUL is ignored. One event may hold at
//! most [MAX_EVENT_BYTES]; a larger one ends the stream with [HttpError::TooLarge].

use std::sync::Arc;

use super::http::HttpError;

/// The most bytes one event (its pending line plus data) may hold.
pub(crate) const MAX_EVENT_BYTES: usize = 16 * 1024 * 1024;
/// Maximum byte length of a single SSE `id:` field value.
pub(crate) const MAX_SSE_ID_BYTES: usize = 4 * 1024;
/// Maximum byte length of a single SSE `event:` field name.
pub(crate) const MAX_SSE_EVENT_NAME_BYTES: usize = 256;
/// Bounded queue capacity (event count) for background-pumped SSE events.
pub(crate) const PUMP_CHANNEL_CAPACITY: usize = 256;
/// Bounded aggregate queued payload bytes for background-pumped SSE events (32 MiB) so a slow
/// consumer cannot accumulate `PUMP_CHANNEL_CAPACITY * MAX_EVENT_BYTES` (~4 GiB) in memory.
pub(crate) const PUMP_MAX_QUEUED_BYTES: usize = 32 * 1024 * 1024;

/// One dispatched event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SseEvent {
    /// `event:` field; `"message"` when absent.
    pub event: String,
    pub data: String,
    pub id: Option<Arc<str>>,
    pub retry: Option<u64>,
}

impl SseEvent {
    /// The data as JSON.
    pub(crate) fn json(&self) -> Option<serde_json::Value> {
        serde_json::from_str(&self.data).ok()
    }
}

/// Incremental parser; feed bytes, take events.
#[derive(Debug, Default)]
pub(crate) struct SseParser {
    line: Vec<u8>,
    /// The previous chunk ended in CR: a leading LF of the next chunk belongs to that line end.
    after_cr: bool,
    event: Option<String>,
    data: String,
    has_data: bool,
    id: Option<Arc<str>>,
    retry: Option<u64>,
    started: bool,
}

impl SseParser {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Feed one chunk; returns the events it completed.
    pub(crate) fn feed(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>, HttpError> {
        let mut out = Vec::new();
        for &byte in chunk {
            if self.after_cr {
                self.after_cr = false;
                if byte == b'\n' {
                    continue;
                }
            }
            match byte {
                b'\n' => self.end_line(&mut out)?,
                b'\r' => {
                    self.after_cr = true;
                    self.end_line(&mut out)?;
                }
                other => {
                    self.line.push(other);
                    if self.line.len() + self.data.len() > MAX_EVENT_BYTES {
                        return Err(HttpError::TooLarge);
                    }
                }
            }
        }
        Ok(out)
    }

    fn end_line(&mut self, out: &mut Vec<SseEvent>) -> Result<(), HttpError> {
        let mut line = std::mem::take(&mut self.line);
        // A UTF-8 BOM may open the stream.
        if !self.started {
            self.started = true;
            if line.starts_with(&[0xEF, 0xBB, 0xBF]) {
                line.drain(..3);
            }
        }
        if line.is_empty() {
            self.dispatch(out);
            return Ok(());
        }
        let text = String::from_utf8_lossy(&line);
        if text.starts_with(':') {
            return Ok(());
        }
        let (field, value) = match text.find(':') {
            Some(at) => {
                let value = &text[at + 1..];
                (&text[..at], value.strip_prefix(' ').unwrap_or(value))
            }
            None => (text.as_ref(), ""),
        };
        match field {
            "event" => {
                if value.len() > MAX_SSE_EVENT_NAME_BYTES {
                    return Err(HttpError::TooLarge);
                }
                self.event = Some(value.to_owned());
            }
            "data" => {
                if self.has_data {
                    self.data.push('\n');
                }
                self.data.push_str(value);
                self.has_data = true;
            }
            "id" => {
                if value.len() > MAX_SSE_ID_BYTES {
                    return Err(HttpError::TooLarge);
                }
                if !value.contains('\0') {
                    self.id = Some(Arc::from(value));
                }
            }
            "retry" => {
                if let Ok(ms) = value.parse::<u64>() {
                    self.retry = Some(ms);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn dispatch(&mut self, out: &mut Vec<SseEvent>) {
        let event = self.event.take();
        let retry = self.retry.take();
        if !self.has_data {
            self.data.clear();
            return;
        }
        self.has_data = false;
        out.push(SseEvent {
            event: event
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "message".to_owned()),
            data: std::mem::take(&mut self.data),
            id: self.id.clone(),
            retry,
        });
    }
}

/// An open event stream. [SseStream::next] yields events until the server ends the stream
/// (`None`) or the connection fails (`Some(Err)`, then `None`).
pub(crate) struct SseStream {
    response: Option<reqwest::Response>,
    status: u16,
    content_type: Option<String>,
    parser: SseParser,
    ready: std::collections::VecDeque<SseEvent>,
}

impl std::fmt::Debug for SseStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SseStream")
            .field("open", &self.response.is_some())
            .field("ready", &self.ready.len())
            .finish()
    }
}

impl SseStream {
    pub(crate) fn new(
        response: reqwest::Response,
        status: u16,
        content_type: Option<String>,
    ) -> Self {
        Self {
            response: Some(response),
            status,
            content_type,
            parser: SseParser::new(),
            ready: std::collections::VecDeque::new(),
        }
    }

    /// The status the stream was opened with.
    pub(crate) fn status(&self) -> u16 {
        self.status
    }

    /// The answer's media type, lower-cased, without parameters.
    pub(crate) fn content_type(&self) -> Option<&str> {
        self.content_type.as_deref()
    }

    /// The next event. Cancel-safe at the event boundary: dropping the future between events
    /// loses nothing already parsed.
    pub(crate) async fn next(&mut self) -> Option<Result<SseEvent, HttpError>> {
        loop {
            if let Some(event) = self.ready.pop_front() {
                return Some(Ok(event));
            }
            let response = self.response.as_mut()?;
            match response.chunk().await {
                Ok(Some(chunk)) => match self.parser.feed(&chunk) {
                    Ok(events) => self.ready.extend(events),
                    Err(error) => {
                        self.response = None;
                        return Some(Err(error));
                    }
                },
                Ok(None) => {
                    self.response = None;
                    return None;
                }
                Err(error) => {
                    self.response = None;
                    return Some(Err(if error.is_timeout() {
                        HttpError::Timeout
                    } else {
                        HttpError::Connect
                    }));
                }
            }
        }
    }
}

/// Events read by a background task ([SseStream::pump]): the stream is drained continuously (as
/// the TS SDK's subscription does) and a silence bound counts from the last bytes received,
/// comments and keep-alives included (the helper's `onActivity` timer, opencode2/runtime.ts:322-327),
/// whether or not the consumer is polling. Dropping it stops the task and closes the connection.
type QueuedEvent = Result<(SseEvent, tokio::sync::OwnedSemaphorePermit), HttpError>;

pub(crate) struct PumpedEvents {
    events: tokio::sync::mpsc::Receiver<QueuedEvent>,
    task: tokio::task::JoinHandle<()>,
    #[cfg(test)]
    byte_budget: Arc<tokio::sync::Semaphore>,
}

impl std::fmt::Debug for PumpedEvents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PumpedEvents").finish_non_exhaustive()
    }
}

impl PumpedEvents {
    /// The next event; `Some(Err(HttpError::Timeout))` when the server stayed silent past the
    /// bound, `Some(Err(_))` on a failed connection, `None` when the server ended the stream.
    /// Nothing follows an error.
    pub(crate) async fn next(&mut self) -> Option<Result<SseEvent, HttpError>> {
        match self.events.recv().await {
            Some(Ok((event, permit))) => {
                drop(permit);
                Some(Ok(event))
            }
            Some(Err(error)) => Some(Err(error)),
            None => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn available_byte_budget(&self) -> usize {
        self.byte_budget.available_permits()
    }
}

impl Drop for PumpedEvents {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl SseStream {
    /// Read the next chunk, failing with [HttpError::Timeout] after `silence` without bytes.
    async fn chunk_within(
        &mut self,
        silence: Option<std::time::Duration>,
    ) -> Option<Result<(), HttpError>> {
        let response = self.response.as_mut()?;
        let read = match silence {
            Some(bound) => match tokio::time::timeout(bound, response.chunk()).await {
                Ok(read) => read,
                Err(_) => {
                    self.response = None;
                    return Some(Err(HttpError::Timeout));
                }
            },
            None => response.chunk().await,
        };
        match read {
            Ok(Some(chunk)) => match self.parser.feed(&chunk) {
                Ok(events) => {
                    self.ready.extend(events);
                    Some(Ok(()))
                }
                Err(error) => {
                    self.response = None;
                    Some(Err(error))
                }
            },
            Ok(None) => {
                self.response = None;
                None
            }
            Err(error) => {
                self.response = None;
                Some(Err(if error.is_timeout() {
                    HttpError::Timeout
                } else {
                    HttpError::Connect
                }))
            }
        }
    }

    /// Drain this stream on a background task with a silence bound counted from the last bytes
    /// received (None = no bound) and bounded count ([PUMP_CHANNEL_CAPACITY]) plus aggregate byte
    /// ([PUMP_MAX_QUEUED_BYTES]) backpressure. See [PumpedEvents].
    pub(crate) fn pump(self, silence: Option<std::time::Duration>) -> PumpedEvents {
        self.pump_with_bounds(silence, PUMP_CHANNEL_CAPACITY, PUMP_MAX_QUEUED_BYTES)
    }

    pub(crate) fn pump_with_bounds(
        mut self,
        silence: Option<std::time::Duration>,
        capacity: usize,
        max_queued_bytes: usize,
    ) -> PumpedEvents {
        let budget_cap = max_queued_bytes.clamp(1, u32::MAX as usize);
        let budget = Arc::new(tokio::sync::Semaphore::new(budget_cap));
        #[cfg(test)]
        let byte_budget = Arc::clone(&budget);
        let (tx, events) = tokio::sync::mpsc::channel(capacity.max(1));
        let task = tokio::spawn(async move {
            loop {
                while let Some(event) = self.ready.pop_front() {
                    let charge = event_queued_bytes(&event).min(budget_cap) as u32;
                    let Ok(permit) = budget.clone().acquire_many_owned(charge).await else {
                        return;
                    };
                    if tx.send(Ok((event, permit))).await.is_err() {
                        return;
                    }
                }
                match self.chunk_within(silence).await {
                    Some(Ok(())) => {}
                    Some(Err(error)) => {
                        let _ = tx.send(Err(error)).await;
                        return;
                    }
                    None => return,
                }
            }
        });
        PumpedEvents {
            events,
            task,
            #[cfg(test)]
            byte_budget,
        }
    }
}

fn event_queued_bytes(event: &SseEvent) -> usize {
    event
        .data
        .len()
        .saturating_add(event.event.len())
        .saturating_add(event.id.as_deref().map_or(0, str::len))
        .max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(chunks: &[&[u8]]) -> Vec<SseEvent> {
        let mut parser = SseParser::new();
        chunks
            .iter()
            .flat_map(|chunk| parser.feed(chunk).unwrap())
            .collect()
    }

    #[test]
    fn data_lines_join_and_blank_lines_dispatch() {
        let events = all(&[b"data: {\"a\":1}\n\nevent: x\ndata: one\ndata: two\nid: 7\n\n"]);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].event, "message");
        assert_eq!(events[0].json(), Some(serde_json::json!({"a": 1})));
        assert_eq!(events[1].event, "x");
        assert_eq!(events[1].data, "one\ntwo");
        assert_eq!(events[1].id.as_deref(), Some("7"));
    }

    #[test]
    fn crlf_cr_and_split_chunks() {
        let events = all(&[b"data: a\r", b"\n\r\ndata", b": b\r\r", b"data:c\n", b"\n"]);
        let data: Vec<&str> = events.iter().map(|e| e.data.as_str()).collect();
        assert_eq!(data, ["a", "b", "c"]);
    }

    #[test]
    fn comments_bom_and_empty_events_are_skipped() {
        let events = all(&[b"\xEF\xBB\xBF: hello\n\nevent: ping\n\nretry: 10\ndata: x\n\n"]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "x");
        assert_eq!(events[0].retry, Some(10));
    }

    #[test]
    fn utf8_split_across_chunks_survives() {
        let text = "data: 한국어\n\n".as_bytes();
        let (a, b) = text.split_at(9);
        let events = all(&[a, b]);
        assert_eq!(events[0].data, "한국어");
    }

    #[test]
    fn an_oversized_event_fails() {
        let mut parser = SseParser::new();
        let big = vec![b'x'; MAX_EVENT_BYTES + 1];
        assert!(matches!(parser.feed(&big), Err(HttpError::TooLarge)));
    }

    #[test]
    fn oversized_id_and_event_fields_are_rejected() {
        let mut parser = SseParser::new();
        let big_id = format!("id: {}\ndata: ok\n\n", "a".repeat(4 * 1024 + 1));
        assert!(
            matches!(parser.feed(big_id.as_bytes()), Err(HttpError::TooLarge)),
            "id field above 4 KiB must fail with TooLarge"
        );

        let mut parser = SseParser::new();
        let big_id_with_nul = format!("id: {}\0x\ndata: ok\n\n", "a".repeat(4 * 1024));
        assert!(
            matches!(
                parser.feed(big_id_with_nul.as_bytes()),
                Err(HttpError::TooLarge)
            ),
            "oversized NUL-bearing id field must also fail with TooLarge"
        );

        let mut parser = SseParser::new();
        let big_event = format!("event: {}\ndata: ok\n\n", "e".repeat(257));
        assert!(
            matches!(parser.feed(big_event.as_bytes()), Err(HttpError::TooLarge)),
            "event field above 256 B must fail with TooLarge"
        );
    }

    #[test]
    fn sticky_id_shares_arc_allocation_across_events() {
        let events = all(&[b"id: sticky-42\ndata: one\n\ndata: two\n\n"]);
        assert_eq!(events.len(), 2);
        let id0 = events[0].id.as_ref().expect("first id");
        let id1 = events[1].id.as_ref().expect("second id");
        assert_eq!(id0.as_ref(), "sticky-42");
        assert!(
            Arc::ptr_eq(id0, id1),
            "repeated SSE events must share the sticky id Arc<str> allocation"
        );
    }
}
