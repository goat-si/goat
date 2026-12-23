//! `thread_event_batch` frames of a replay: how its lines are packed, and why a line with a secret marker travels
//! alone (SN-H4a).

use super::client_compression::contains_secret_marker;
use super::*;

/// Sends a replay's lines, oldest first, in batches of at most [limits::REPLAY_BATCH_MAX_EVENTS] lines and about
/// [limits::REPLAY_BATCH_MAX_BYTES] raw bytes (always at least one line).
pub(super) fn send_batches(tx: &Tx, sub: &str, id: &ThreadId, lines: Vec<(LogLine, usize)>) {
    let mut chunk: Vec<LogLine> = Vec::new();
    let mut chunk_bytes = 0usize;
    for (line, line_bytes) in lines {
        if !chunk.is_empty()
            && (chunk.len() >= limits::REPLAY_BATCH_MAX_EVENTS
                || chunk_bytes + line_bytes > limits::REPLAY_BATCH_MAX_BYTES)
        {
            send_batch(tx, sub, id, std::mem::take(&mut chunk));
            chunk_bytes = 0;
        }
        chunk_bytes += line_bytes;
        chunk.push(line);
    }
    if !chunk.is_empty() {
        send_batch(tx, sub, id, chunk);
    }
}

/// Sends one batch. A frame with a secret marker is never compressed
/// ([super::client_compression::is_compressible_outbound_frame]), so a batch that holds one is split: each marked
/// line goes alone, uncompressed as before, and the lines between them stay together and compress. The marked text
/// never shares a compressed frame with anything, which is what the marker rule protects.
fn send_batch(tx: &Tx, sub: &str, id: &ThreadId, lines: Vec<LogLine>) {
    let frame = |lines| HostFrame::ThreadEventBatch {
        machine: None,
        sub_id: sub.into(),
        thread_id: id.clone(),
        lines,
    };
    let whole = frame(lines);
    let Ok(text) = serde_json::to_string(&whole) else {
        tracing::error!("a frame failed to serialize and was not sent");
        return;
    };
    // The usual batch has no marker and is serialized once.
    let HostFrame::ThreadEventBatch { lines, .. } = whole else {
        return;
    };
    if lines.len() < 2 || !contains_secret_marker(&text) {
        send_text(tx, text);
        return;
    }
    let mut parts: Vec<Vec<LogLine>> = Vec::new();
    let mut after_marked = true;
    for line in lines {
        // A line that does not serialize is treated as marked.
        let marked =
            serde_json::to_string(&line).map_or(true, |text| contains_secret_marker(&text));
        match parts.last_mut() {
            Some(part) if !marked && !after_marked => part.push(line),
            _ => parts.push(vec![line]),
        }
        after_marked = marked;
    }
    if parts.len() == 1 {
        // The marker is in the frame around the lines (the subscription id): splitting would help nothing.
        send_text(tx, text);
        return;
    }
    for part in parts {
        send(tx, frame(part));
    }
}
