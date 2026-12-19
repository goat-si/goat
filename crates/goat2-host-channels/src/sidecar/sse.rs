//! Bounded, incremental Server-Sent Events (SSE) frame decoder.
//!
//! Implements the WHATWG EventSource line/field parsing rules with hard limits on
//! both single-line buffer size and total accumulated event payload size so a
//! misbehaving or hostile sidecar cannot cause unbounded memory growth.

use super::SidecarError;

/// Minimum allowed `retry:` reconnect hint (milliseconds).
pub const MIN_SSE_RETRY_MS: u64 = 100;
/// Maximum allowed `retry:` reconnect hint (milliseconds).
pub const MAX_SSE_RETRY_MS: u64 = 60_000;

const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// One decoded SSE event ready for host delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub id: Option<String>,
    /// True when an explicit `id:` field was committed for or before this event
    /// (including an explicit empty `id:` which resets `Last-Event-ID` to `None`).
    pub id_updated: bool,
    /// True only when this event's own frame carried an `id:` field (an id set by an earlier
    /// id-only frame is the stream's resume point, not this event's identity).
    pub id_in_frame: bool,
    pub event_type: String,
    pub data: String,
    pub retry_ms: Option<u64>,
}

/// Result of feeding one byte chunk into [`SseDecoder`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SseFeedOutput {
    pub events: Vec<SseEvent>,
    /// True if at least one comment line (e.g. `: keepalive`) was seen in this chunk.
    pub saw_comment: bool,
}

/// Incremental, memory-bounded SSE parser.
#[derive(Debug)]
pub struct SseDecoder {
    max_line_bytes: usize,
    max_event_bytes: usize,

    bom_resolved: bool,
    bom_buf: [u8; 3],
    bom_len: usize,

    line_buf: Vec<u8>,
    pending_cr: bool,

    event_type: Option<String>,
    data: String,
    has_data: bool,
    last_event_id: Option<String>,
    id_field_seen_in_frame: bool,
    committed_id_update: Option<Option<String>>,
    retry_ms: Option<u64>,
}

impl SseDecoder {
    pub fn new(max_line_bytes: usize, max_event_bytes: usize) -> Self {
        Self {
            max_line_bytes: max_line_bytes.max(1),
            max_event_bytes: max_event_bytes.max(1),
            bom_resolved: false,
            bom_buf: [0; 3],
            bom_len: 0,
            line_buf: Vec::new(),
            pending_cr: false,
            event_type: None,
            data: String::new(),
            has_data: false,
            last_event_id: None,
            id_field_seen_in_frame: false,
            committed_id_update: None,
            retry_ms: None,
        }
    }

    /// Returns the most recent valid non-empty `Last-Event-ID` observed on this stream.
    pub fn last_event_id(&self) -> Option<&str> {
        self.last_event_id.as_deref()
    }

    /// Returns any committed `id:` update that was not yet consumed by an emitted event
    /// (for example, an `id:` frame without a `data:` field).
    pub fn take_committed_id_update(&mut self) -> Option<Option<String>> {
        self.committed_id_update.take()
    }

    /// Feeds raw bytes from the HTTP response body into the decoder.
    pub fn feed(&mut self, chunk: &[u8]) -> Result<SseFeedOutput, SidecarError> {
        let mut output = SseFeedOutput::default();
        for &byte in chunk {
            if !self.bom_resolved {
                if byte == UTF8_BOM[self.bom_len] {
                    self.bom_buf[self.bom_len] = byte;
                    self.bom_len += 1;
                    if self.bom_len == UTF8_BOM.len() {
                        // Complete UTF-8 BOM at stream start: discard it.
                        self.bom_resolved = true;
                        self.bom_len = 0;
                    }
                    continue;
                }
                // Not a BOM; replay buffered prefix bytes and then process current byte.
                self.bom_resolved = true;
                let prefix_len = self.bom_len;
                let prefix = self.bom_buf;
                self.bom_len = 0;
                for &prefix_byte in &prefix[..prefix_len] {
                    self.process_byte(prefix_byte, &mut output)?;
                }
            }
            self.process_byte(byte, &mut output)?;
        }
        Ok(output)
    }

    fn process_byte(&mut self, byte: u8, output: &mut SseFeedOutput) -> Result<(), SidecarError> {
        if self.pending_cr {
            self.pending_cr = false;
            if byte == b'\n' {
                // Second half of CRLF already terminated the previous line.
                return Ok(());
            }
        }

        match byte {
            b'\r' => {
                self.pending_cr = true;
                self.process_completed_line(output)?;
            }
            b'\n' => {
                self.process_completed_line(output)?;
            }
            other => {
                if self.line_buf.len() >= self.max_line_bytes {
                    self.reset_frame_buffers();
                    return Err(SidecarError::FrameTooLarge {
                        kind: "line",
                        limit: self.max_line_bytes,
                    });
                }
                self.line_buf.push(other);
            }
        }
        Ok(())
    }

    fn process_completed_line(&mut self, output: &mut SseFeedOutput) -> Result<(), SidecarError> {
        let line_bytes = std::mem::take(&mut self.line_buf);
        if line_bytes.is_empty() {
            if let Some(event) = self.dispatch_event() {
                output.events.push(event);
            }
            return Ok(());
        }

        let line = String::from_utf8_lossy(&line_bytes);
        if line.starts_with(':') {
            output.saw_comment = true;
            return Ok(());
        }

        let (field, raw_value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line.as_ref(), ""),
        };

        match field {
            "event" => {
                self.event_type = Some(raw_value.to_owned());
                self.check_event_size()?;
            }
            "data" => {
                let extra = raw_value.len() + usize::from(self.has_data);
                let projected = self.accumulated_event_bytes().saturating_add(extra);
                if projected > self.max_event_bytes {
                    self.reset_frame_buffers();
                    return Err(SidecarError::FrameTooLarge {
                        kind: "event",
                        limit: self.max_event_bytes,
                    });
                }
                if self.has_data {
                    self.data.push('\n');
                }
                self.data.push_str(raw_value);
                self.has_data = true;
            }
            "id" if !raw_value.contains('\0') => {
                // Per WHATWG SSE spec: ignore `id` field if it contains U+0000 NULL.
                if raw_value.is_empty() {
                    self.last_event_id = None;
                } else {
                    if raw_value.len() > self.max_event_bytes {
                        self.reset_frame_buffers();
                        return Err(SidecarError::FrameTooLarge {
                            kind: "event",
                            limit: self.max_event_bytes,
                        });
                    }
                    self.last_event_id = Some(raw_value.to_owned());
                }
                self.id_field_seen_in_frame = true;
                self.check_event_size()?;
            }
            "retry" if !raw_value.is_empty() && raw_value.bytes().all(|b| b.is_ascii_digit()) => {
                let parsed = raw_value.parse::<u64>().unwrap_or(MAX_SSE_RETRY_MS);
                self.retry_ms = Some(parsed.clamp(MIN_SSE_RETRY_MS, MAX_SSE_RETRY_MS));
            }
            _ => {
                // Unknown fields are ignored per WHATWG SSE specification.
            }
        }

        Ok(())
    }

    fn accumulated_event_bytes(&self) -> usize {
        self.data.len()
            + self.event_type.as_ref().map_or(0, String::len)
            + self.last_event_id.as_ref().map_or(0, String::len)
    }

    fn check_event_size(&mut self) -> Result<(), SidecarError> {
        if self.accumulated_event_bytes() > self.max_event_bytes {
            self.reset_frame_buffers();
            return Err(SidecarError::FrameTooLarge {
                kind: "event",
                limit: self.max_event_bytes,
            });
        }
        Ok(())
    }

    fn dispatch_event(&mut self) -> Option<SseEvent> {
        let event_type = self.event_type.take();
        let retry_ms = self.retry_ms.take();
        let id_updated_in_frame = std::mem::take(&mut self.id_field_seen_in_frame);
        if id_updated_in_frame {
            self.committed_id_update = Some(self.last_event_id.clone());
        }
        if !self.has_data {
            return None;
        }
        self.has_data = false;
        let data = std::mem::take(&mut self.data);
        let id_updated = self.committed_id_update.take().is_some();
        Some(SseEvent {
            id: self.last_event_id.clone(),
            id_updated,
            id_in_frame: id_updated_in_frame,
            event_type: event_type.unwrap_or_else(|| "message".to_owned()),
            data,
            retry_ms,
        })
    }

    fn reset_frame_buffers(&mut self) {
        self.line_buf.clear();
        self.event_type = None;
        self.data.clear();
        self.has_data = false;
        self.id_field_seen_in_frame = false;
        self.retry_ms = None;
    }
}
