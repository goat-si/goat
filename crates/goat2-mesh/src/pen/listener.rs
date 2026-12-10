//! The loopback listener a program registers with its Pen 2 node: every accepted connection is proved
//! (proof.rs) before anything else reads it, within the program's limits (pen/protocol/CONTRACT.md "Local
//! delivery", rules for the program): at most 64 connections in the handshake at once, the 65th closed at
//! accept; after the proof at most 32 live connections per calling node id and 512 in total, extras
//! closed at once. Ported from v1 `apps/server/src/pen/penHandshake.ts` callers @ 916b5ccc1b2 (v1 ran
//! the proof per connection without these caps). The idle rule (120 s with no open request and no
//! WebSocket) needs the HTTP layer and stays with the consumer, which holds the [`Delivery`] for as long
//! as the connection lives.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc, watch};

use super::proof::{DeliveryPin, prove_delivery};
use super::service::ServiceIdentity;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub handshakes: usize,
    pub per_node: usize,
    pub total: usize,
}

const LIMITS: Limits = Limits {
    handshakes: 64,
    per_node: 32,
    total: 512,
};

/// One proved connection: the caller, the stream, and the caller's bytes that came with line 3. The live
/// place belongs to the stream, so it is freed only when the connection itself is dropped, wherever the
/// stream was moved (review of 045623595e5, P1).
#[derive(Debug)]
pub struct Delivery {
    pub identity: ServiceIdentity,
    pub stream: LiveStream,
    pub rest: Vec<u8>,
}

/// A delivered connection holding its live place: read and write it as the TcpStream it wraps.
#[derive(Debug)]
pub struct LiveStream {
    stream: TcpStream,
    _slot: LiveSlot,
}

impl tokio::io::AsyncRead for LiveStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for LiveStream {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.stream).poll_write(cx, data)
    }
    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

/// A running listener. `port` is what the program registers; dropping it stops accepting.
pub struct DeliveryListener {
    pub port: u16,
    pub deliveries: mpsc::Receiver<Delivery>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for DeliveryListener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Binds `127.0.0.1:0` and proves every connection against the current pin. The pin is a watch so the
/// host can follow its node into another mesh without re-binding.
pub async fn listen_deliveries(
    pin: watch::Receiver<DeliveryPin>,
) -> std::io::Result<DeliveryListener> {
    listen_with(pin, LIMITS).await
}

pub(crate) async fn listen_with(
    pin: watch::Receiver<DeliveryPin>,
    limits: Limits,
) -> std::io::Result<DeliveryListener> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let (tx, deliveries) = mpsc::channel(limits.total);
    let task = tokio::spawn(accept_loop(listener, pin, limits, tx));
    Ok(DeliveryListener {
        port,
        deliveries,
        task,
    })
}

async fn accept_loop(
    listener: TcpListener,
    pin: watch::Receiver<DeliveryPin>,
    limits: Limits,
    tx: mpsc::Sender<Delivery>,
) {
    let handshakes = Arc::new(Semaphore::new(limits.handshakes));
    let live = Arc::new(Mutex::new(Live::default()));
    loop {
        let (mut stream, accepted) = match listener.accept().await {
            Ok((s, _)) => (s, tokio::time::Instant::now()),
            // EMFILE and the like: give the process a moment instead of spinning on accept.
            Err(_) => {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                continue;
            }
        };
        if tx.is_closed() {
            return;
        }
        let Ok(permit) = handshakes.clone().try_acquire_owned() else {
            continue; // the 17th: closed at accept
        };
        let mut current = pin.clone();
        let pin = current.borrow_and_update().clone();
        let (live, tx) = (live.clone(), tx.clone());
        tokio::spawn(async move {
            let proved = prove_delivery(&mut stream, &pin, accepted).await;
            drop(permit);
            let Ok(proved) = proved else { return }; // closed with no reply
            // The host moved its node to another mesh or key during the handshake: the proof was
            // against the old pin (review of 045623595e5, P2 3).
            if current.has_changed().unwrap_or(true) && !same_pin(&current.borrow(), &pin) {
                return;
            }
            let Some(slot) = LiveSlot::take(&live, &proved.identity.cap_key(), limits) else {
                return; // over a live cap: closed at once
            };
            let _ = tx
                .send(Delivery {
                    identity: proved.identity,
                    stream: LiveStream {
                        stream,
                        _slot: slot,
                    },
                    rest: proved.rest,
                })
                .await;
        });
    }
}

fn same_pin(a: &DeliveryPin, b: &DeliveryPin) -> bool {
    a.channel == b.channel
        && a.key.bytes() == b.key.bytes()
        && a.name == b.name
        && a.mesh == b.mesh
        && a.self_id == b.self_id
}

#[derive(Default)]
struct Live {
    total: usize,
    per_node: HashMap<String, usize>,
}

/// One live place, counted per calling node id and in total; freed on drop.
#[derive(Debug)]
struct LiveSlot {
    live: Arc<Mutex<Live>>,
    node: String,
}

impl LiveSlot {
    /// The counts. The sections below only add, subtract and insert, so a poisoned lock still
    /// holds whole counts: recovering it keeps one panic elsewhere from refusing every later place.
    fn lock(live: &Mutex<Live>) -> std::sync::MutexGuard<'_, Live> {
        live.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn take(live: &Arc<Mutex<Live>>, node: &str, limits: Limits) -> Option<LiveSlot> {
        let mut l = Self::lock(live);
        let n = l.per_node.get(node).copied().unwrap_or(0);
        if l.total >= limits.total || n >= limits.per_node {
            return None;
        }
        l.total += 1;
        l.per_node.insert(node.to_owned(), n + 1);
        Some(LiveSlot {
            live: live.clone(),
            node: node.to_owned(),
        })
    }
}

impl Drop for LiveSlot {
    fn drop(&mut self) {
        let mut l = Self::lock(&self.live);
        l.total -= 1;
        if let Some(n) = l.per_node.get_mut(&self.node) {
            *n -= 1;
            if *n == 0 {
                l.per_node.remove(&self.node);
            }
        }
    }
}

impl std::fmt::Debug for Live {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Live({})", self.total)
    }
}

#[cfg(test)]
#[path = "listener_tests.rs"]
mod tests;
