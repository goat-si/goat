//! Webhook messages between this node's uplinks and the one host attached to it (goat2_pen_proto::webhook). The bridge
//! only passes them on: it knows no route, checks no signature and stores nothing.
//!
//! The protocol version in a Ready is the host's ([HostCommand::hello]), never the daemon's own: a relay that offers more
//! than the host understands would send it messages it refuses.

use super::mux::Mux;
use goat2_pen_proto::webhook::{
    EdgeAck, HostCommand, HostEvent, ToNode, ToRelay, attach_len, decode_frame, encode_attach,
    encode_frame,
};
use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

/// Deliveries that may wait for a host that reads slowly; further ones are refused with a retryable 503.
const MAX_WAITING_DELIVERIES: usize = 16;
/// Messages that may wait to be written on one uplink. Past it the uplink is stuck and is dropped.
const MAX_WAITING_WRITES: usize = 256;

#[derive(Default)]
struct State {
    last_id: u64,
    links: BTreeMap<u64, Entry>,
    host: Option<Host>,
}

struct Entry {
    relay: String,
    out: mpsc::Sender<Vec<u8>>,
    life: crate::clock::Cancel,
}

impl Entry {
    fn send(&self, id: u32, message: &ToRelay) {
        if let Some(frame) = encode_frame(id, message)
            && self.out.try_send(frame).is_err()
        {
            self.life.cancel();
        }
    }
}

struct Host {
    events: mpsc::UnboundedSender<HostEvent>,
    waiting: Arc<AtomicUsize>,
    /// The protocol version it speaks. 0 until it says so, which is also what an older host is.
    version: u32,
}

/// Connects the uplinks of one node with its attached host.
#[derive(Default)]
pub struct WebhookBridge {
    state: Mutex<State>,
}

impl std::fmt::Debug for WebhookBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebhookBridge").finish_non_exhaustive()
    }
}

impl WebhookBridge {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Attaches a host until its [HostCommands] is dropped. None while another host is attached.
    pub fn attach(self: &Arc<Self>) -> Option<(HostEvents, HostCommands)> {
        let (tx, rx) = mpsc::unbounded_channel();
        let waiting = Arc::new(AtomicUsize::new(0));
        let mut st = self.lock();
        if st.host.is_some() {
            return None;
        }
        for (link, entry) in &st.links {
            let _ = tx.send(HostEvent::Up {
                link: *link,
                relay: entry.relay.clone(),
            });
            entry.send(0, &ToRelay::Ready { ready: true });
        }
        st.host = Some(Host {
            events: tx,
            waiting: Arc::clone(&waiting),
            version: 0,
        });
        drop(st);
        Some((
            HostEvents { rx, waiting },
            HostCommands {
                bridge: Arc::clone(self),
            },
        ))
    }

    /// An uplink whose relay offered webhooks; it is down once the returned link is dropped.
    pub(super) fn link_up(self: &Arc<Self>, mux: &Arc<Mux>) -> BridgeLink {
        let (out, mut frames) = mpsc::channel::<Vec<u8>>(MAX_WAITING_WRITES);
        let (writer, life) = (Arc::clone(&mux.writer), mux.life.clone());
        tokio::spawn(async move {
            while let Some(frame) = frames.recv().await {
                if writer.send(Message::binary(frame), &life).await.is_err() {
                    return;
                }
            }
        });
        let mut st = self.lock();
        st.last_id += 1;
        let id = st.last_id;
        let entry = Entry {
            relay: mux.relay.clone(),
            out,
            life: mux.life.clone(),
        };
        if let Some(host) = &st.host {
            let _ = host.events.send(HostEvent::Up {
                link: id,
                relay: entry.relay.clone(),
            });
            entry.send(host.version, &ToRelay::Ready { ready: true });
        }
        st.links.insert(id, entry);
        drop(st);
        BridgeLink {
            bridge: Arc::clone(self),
            id,
        }
    }
}

pub(super) struct BridgeLink {
    bridge: Arc<WebhookBridge>,
    id: u64,
}

impl BridgeLink {
    /// Passes a relay's frame to the host. False when it is malformed.
    pub(super) fn receive(&self, frame: &[u8]) -> bool {
        let Some((id, message)) = decode_frame::<ToNode>(frame) else {
            return false;
        };
        let st = self.bridge.lock();
        let is_delivery = matches!(message, ToNode::Deliver { .. });
        let refused = match &st.host {
            None => Some(EdgeAck::HubOffline),
            Some(host) => {
                if is_delivery
                    && host.waiting.fetch_add(1, Ordering::SeqCst) >= MAX_WAITING_DELIVERIES
                {
                    host.waiting.fetch_sub(1, Ordering::SeqCst);
                    Some(EdgeAck::Rejected(503))
                } else {
                    let link = self.id;
                    let _ = host.events.send(HostEvent::Message { link, id, message });
                    None
                }
            }
        };
        if let Some(ack) = refused.filter(|_| is_delivery)
            && let Some(entry) = st.links.get(&self.id)
        {
            entry.send(id, &ToRelay::Ack { ack, reason: None });
        }
        true
    }
}

impl Drop for BridgeLink {
    fn drop(&mut self) {
        let mut st = self.bridge.lock();
        st.links.remove(&self.id);
        if let Some(host) = &st.host {
            let _ = host.events.send(HostEvent::Down { link: self.id });
        }
    }
}

/// What the attached host reads.
pub struct HostEvents {
    rx: mpsc::UnboundedReceiver<HostEvent>,
    waiting: Arc<AtomicUsize>,
}

impl HostEvents {
    pub async fn next(&mut self) -> Option<HostEvent> {
        let event = self.rx.recv().await?;
        if let HostEvent::Message {
            message: ToNode::Deliver { .. },
            ..
        } = &event
        {
            self.waiting.fetch_sub(1, Ordering::SeqCst);
        }
        Some(event)
    }
}

/// What the attached host writes. Dropping it detaches the host, and every relay learns that at once.
pub struct HostCommands {
    bridge: Arc<WebhookBridge>,
}

impl HostCommands {
    /// Sends on a link; one that is down already is ignored, since its Down is on the way. False for a message that is
    /// not a host's to send.
    pub fn send(&self, command: HostCommand) -> bool {
        if matches!(command.message, ToRelay::Ready { .. }) {
            return false;
        }
        let mut st = self.bridge.lock();
        if command.link == 0 {
            // The host's hello. Relays that already welcomed it do so again, with what this version adds.
            if let Some(host) = &mut st.host {
                host.version = command.id;
            }
            for entry in st.links.values() {
                entry.send(command.id, &ToRelay::Ready { ready: true });
            }
        } else if let Some(entry) = st.links.get(&command.link) {
            entry.send(command.id, &command.message);
        }
        true
    }
}

impl Drop for HostCommands {
    fn drop(&mut self) {
        let mut st = self.bridge.lock();
        st.host = None;
        for entry in st.links.values() {
            entry.send(0, &ToRelay::Ready { ready: false });
        }
    }
}

/// Passes messages between an attached host's connection and the bridge until either side ends. A host that does not
/// take a message within write_timeout is detached.
pub async fn serve_attached(
    mut events: HostEvents,
    commands: HostCommands,
    reader: &mut (impl AsyncRead + Unpin),
    writer: &mut (impl AsyncWrite + Unpin),
    write_timeout: Duration,
) -> io::Result<()> {
    let tell = async {
        while let Some(event) = events.next().await {
            let bytes = encode_attach(&event).ok_or(io::ErrorKind::InvalidData)?;
            let write = async {
                writer.write_all(&bytes).await?;
                writer.flush().await
            };
            tokio::time::timeout(write_timeout, write)
                .await
                .map_err(|_| io::ErrorKind::TimedOut)??;
        }
        Ok(())
    };
    let hear = async {
        loop {
            let mut header = [0; 4];
            reader.read_exact(&mut header).await?;
            let len = attach_len(header).ok_or(io::ErrorKind::InvalidData)?;
            let mut body = vec![0; len];
            reader.read_exact(&mut body).await?;
            let command: HostCommand = serde_json::from_slice(&body)?;
            if !commands.send(command) {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
    };
    tokio::select! {
        r = tell => r,
        r = hear => r,
    }
}
