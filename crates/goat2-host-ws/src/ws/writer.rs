//! Writing to a client's socket: one queued frame, and the flow marks behind written bytes ([FlowMarks]).

use super::flow_marks::FlowMarks;
use super::transport_negotiation::ConnTransport;
use super::*;

/// What became of a queued frame.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Written {
    /// Written, with its bytes on the socket (after compression).
    Bytes(usize),
    /// Dropped unsent: its subscription ended, or its gate refused it.
    Dropped,
    /// The socket is gone.
    Closed,
}

/// The payload bytes of a message.
pub(super) fn wire_len(message: &Message) -> usize {
    match message {
        Message::Text(text) => text.len(),
        Message::Binary(bytes) => bytes.len(),
        _ => 0,
    }
}

/// Writes one frame of a connection's queue and takes it off the queue's count ([Tx::queued]).
pub(super) async fn write_queued<S, E>(
    sink: &mut S,
    tx: &Tx,
    transport: &ConnTransport,
    out: Outgoing,
) -> Written
where
    S: futures_util::Sink<Message, Error = E> + Unpin,
{
    let len = out.len();
    let written = write_frame(sink, transport, out).await;
    tx.release(len);
    written
}

async fn write_frame<S, E>(sink: &mut S, transport: &ConnTransport, out: Outgoing) -> Written
where
    S: futures_util::Sink<Message, Error = E> + Unpin,
{
    // An ended subscription's frame is not written; the client never asked for it.
    if out.retired() {
        return Written::Dropped;
    }
    let is_preview = matches!(out.body, Body::PreviewFrame { .. });
    let (text, expires, write_commit) = match out.body {
        // A relay request whose gate refuses is dropped unsent (its cell already ended it).
        Body::Relay {
            mut frame, gate, ..
        } => {
            let admitted = gate.admit(&mut frame).and_then(|deadline| {
                let text = serde_json::to_string(&frame).ok()?;
                Some((text, deadline))
            });
            match admitted {
                Some((text, deadline)) => (text, Some(deadline), None),
                None => return Written::Dropped,
            }
        }
        // A live preview frame slot pops its single newest event right before writing,
        // dropping any JPEG whose control-state generation changed since admission.
        Body::PreviewFrame { slot } => match slot.take_admitted() {
            Some((text, commit)) => (text, None, commit),
            None => return Written::Dropped,
        },
        body => (Outgoing { body, live: None }.into_text(), None, None),
    };
    let mode = transport.client_ws_zstd();
    let (bytes, sent) = if !is_preview && expires.is_none() && mode.is_enabled() {
        let message = match super::client_compression::encode_outbound_off_runtime(text, mode).await
        {
            Some((_, Some(packed))) => Message::Binary(packed.into()),
            Some((text, None)) => Message::Text(text.into()),
            None => return Written::Closed,
        };
        (wire_len(&message), sink.send(message).await.map_err(|_| ()))
    } else {
        let bytes = text.len();
        let write = sink.send(Message::Text(text.into()));
        let sent = match expires {
            // Expiry wins every poll (biased): a write that becomes ready after the
            // deadline is abandoned with the connection, never completed late.
            Some(deadline) => tokio::select! { biased;
                () = tokio::time::sleep_until(deadline) => Err(()),
                sent = write => sent.map_err(|_| ()),
            },
            None => write.await.map_err(|_| ()),
        };
        (bytes, sent)
    };
    if sent.is_err() {
        return Written::Closed;
    }
    if let Some(commit) = write_commit {
        commit.confirm();
    }
    Written::Bytes(bytes)
}

/// Counts `bytes` just written and writes the mark that is due behind them. False: the socket is gone.
pub(super) async fn count_written<S, E>(sink: &mut S, flow: &mut FlowMarks, bytes: usize) -> bool
where
    S: futures_util::Sink<Message, Error = E> + Unpin,
{
    flow.wrote(bytes, Instant::now());
    match flow.take_mark() {
        Some(ping) => sink.send(Message::Text(ping.into())).await.is_ok(),
        None => true,
    }
}
