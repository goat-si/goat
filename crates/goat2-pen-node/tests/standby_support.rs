//! A loopback TCP front for a relay (included with `#[path]` by the standby tests): it counts connections, can go down
//! and come back, and reads the code of the close frame a client ends with (plain WebSocket, so the bytes are readable).
#![allow(dead_code)]
#![cfg(unix)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

pub struct Front {
    pub url: String,
    up: Arc<AtomicBool>,
    stalled: Arc<AtomicBool>,
    dropped: Arc<Notify>,
    dials: Arc<AtomicUsize>,
    closes: Arc<Mutex<Vec<u16>>>,
}

/// The code of a masked close frame without a reason at the end of what a client sent.
fn close_of(tail: &[u8]) -> Option<u16> {
    let f = tail.last_chunk::<8>()?;
    (f[0] == 0x88 && f[1] == 0x82).then(|| u16::from_be_bytes([f[6] ^ f[2], f[7] ^ f[3]]))
}

impl Front {
    /// A front for the relay at `relay` (`http://<addr>`).
    pub async fn start(relay: &str) -> Self {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let me = Self {
            url: format!("http://{}", l.local_addr().unwrap()),
            up: Arc::new(AtomicBool::new(true)),
            stalled: Arc::default(),
            dropped: Arc::default(),
            dials: Arc::default(),
            closes: Arc::default(),
        };
        let relay = relay.trim_start_matches("http://").to_owned();
        let (up, stalled, dropped) = (me.up.clone(), me.stalled.clone(), me.dropped.clone());
        let (dials, closes) = (me.dials.clone(), me.closes.clone());
        tokio::spawn(async move {
            while let Ok((client, _)) = l.accept().await {
                if !up.load(Ordering::SeqCst) {
                    continue;
                }
                dials.fetch_add(1, Ordering::SeqCst);
                let (relay, dropped, closes) = (relay.clone(), dropped.clone(), closes.clone());
                let stall = stalled.load(Ordering::SeqCst);
                tokio::spawn(async move {
                    if stall {
                        let _held = client;
                        return dropped.notified().await;
                    }
                    let server = TcpStream::connect(&relay).await.unwrap();
                    let (mut cr, mut cw) = client.into_split();
                    let (mut sr, mut sw) = server.into_split();
                    let to_relay = async {
                        let (mut buf, mut tail) = (vec![0u8; 16 << 10], Vec::new());
                        while let Ok(n) = cr.read(&mut buf).await {
                            if n == 0 {
                                break;
                            }
                            tail.extend_from_slice(&buf[..n]);
                            if let Some(code) = close_of(&tail) {
                                closes.lock().unwrap().push(code);
                            }
                            tail.drain(..tail.len().saturating_sub(16));
                            if sw.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                        let _ = sw.shutdown().await;
                    };
                    let to_client = async {
                        let _ = tokio::io::copy(&mut sr, &mut cw).await;
                        let _ = cw.shutdown().await;
                    };
                    tokio::select! {
                        _ = async { tokio::join!(to_relay, to_client) } => {}
                        () = dropped.notified() => {}
                    }
                });
            }
        });
        me
    }

    /// Drops every connection and refuses new ones.
    pub fn down(&self) {
        self.up.store(false, Ordering::SeqCst);
        self.dropped.notify_waiters();
    }

    /// New connections open and hear nothing.
    pub fn stall(&self) {
        self.stalled.store(true, Ordering::SeqCst);
    }

    pub fn back(&self) {
        self.up.store(true, Ordering::SeqCst);
    }

    /// Connections made while it was up.
    pub fn dials(&self) -> usize {
        self.dials.load(Ordering::SeqCst)
    }

    /// The codes clients closed with, in order.
    pub fn closes(&self) -> Vec<u16> {
        self.closes.lock().unwrap().clone()
    }
}
