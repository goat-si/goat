//! Non-blocking callback offload, 20-host anti-starvation, and per-socket FIFO ordering tests.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;

use futures_util::SinkExt;
use goat2_mobile_transport::pen::client::{BoundedOutboundQueue, SocketNegotiationState};
use tokio::sync::{Notify, watch};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::protocol::Role;

use super::callback_dispatch::CallbackOrderGate;
use super::lifecycle::run_active_ws_session;
use super::manager::{ManagerInner, SlotPhase, SocketSlot};
use super::terminal_binary::TerminalBinaryNegotiation;
use super::{PenCloseEvent, PenListenerError, PenPathKind, PenSocketListener, PenTransportConfig};

fn make_active_slot(
    inner: &Arc<ManagerInner>,
    id: &str,
    listener: Arc<dyn PenSocketListener>,
) -> Arc<SocketSlot> {
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let (redial_tx, redial_rx) = watch::channel(false);
    let slot = Arc::new(SocketSlot {
        socket_id: id.into(),
        generation: 1,
        is_speech: false,
        is_device_stream: false,
        listener,
        phase: Mutex::new(SlotPhase::Active),
        path_kind: Mutex::new(PenPathKind::Direct),
        callback_gate: Mutex::new(CallbackOrderGate::default()),
        closed: AtomicBool::new(false),
        cancel: Arc::new(Notify::new()),
        canceled_flag: Arc::new(AtomicBool::new(false)),
        cancel_tx,
        cancel_rx,
        outbound: Arc::new(BoundedOutboundQueue::new()),
        outbound_write_lock: Mutex::new(()),
        negotiation: Arc::new(Mutex::new(SocketNegotiationState::default())),
        terminal_binary: Mutex::new(TerminalBinaryNegotiation::default()),
        inbound: Arc::default(),
        relay: Mutex::new(None),
        redial_tx,
        redial_rx,
        terminal: Mutex::new(None),
    });
    let mut st = inner.state.lock().unwrap();
    st.slots.insert(id.into(), Arc::clone(&slot));
    st.active_sockets += 1;
    slot
}

struct BlockingGate {
    state: Mutex<(usize, bool)>,
    cv: Condvar,
}

impl BlockingGate {
    fn new() -> Self {
        Self {
            state: Mutex::new((0, false)),
            cv: Condvar::new(),
        }
    }

    fn wait_released(&self) {
        let mut guard = self.state.lock().unwrap();
        guard.0 += 1;
        self.cv.notify_all();
        while !guard.1 {
            let (next, timeout) = self.cv.wait_timeout(guard, Duration::from_secs(3)).unwrap();
            guard = next;
            if timeout.timed_out() {
                break;
            }
        }
    }

    fn wait_entered_at_least(&self, count: usize, timeout: Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        let mut guard = self.state.lock().unwrap();
        while guard.0 < count {
            let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) else {
                return false;
            };
            if remaining.is_zero() {
                return false;
            }
            let (next, res) = self.cv.wait_timeout(guard, remaining).unwrap();
            guard = next;
            if res.timed_out() {
                return guard.0 >= count;
            }
        }
        true
    }

    fn release_all(&self) {
        let mut guard = self.state.lock().unwrap();
        guard.1 = true;
        self.cv.notify_all();
    }
}

struct SlowListener {
    gate: Arc<BlockingGate>,
    closed_tx: mpsc::Sender<String>,
}

impl PenSocketListener for SlowListener {
    fn on_open(&self, _: String, _: u64, _: PenPathKind) -> Result<(), PenListenerError> {
        Ok(())
    }
    fn on_text_frame(&self, _: String, _: u64, _: String) -> Result<(), PenListenerError> {
        self.gate.wait_released();
        Ok(())
    }
    fn on_binary_frame(&self, _: String, _: u64, _: Vec<u8>) -> Result<(), PenListenerError> {
        Ok(())
    }
    fn on_close(&self, ev: PenCloseEvent) -> Result<(), PenListenerError> {
        let _ = self.closed_tx.send(ev.socket_id);
        Ok(())
    }
}

struct FastRpcListener {
    rx_tx: mpsc::Sender<String>,
    closed_tx: mpsc::Sender<PenCloseEvent>,
}

impl PenSocketListener for FastRpcListener {
    fn on_open(&self, _: String, _: u64, _: PenPathKind) -> Result<(), PenListenerError> {
        Ok(())
    }
    fn on_text_frame(&self, _: String, _: u64, text: String) -> Result<(), PenListenerError> {
        let _ = self.rx_tx.send(text);
        Ok(())
    }
    fn on_binary_frame(&self, _: String, _: u64, _: Vec<u8>) -> Result<(), PenListenerError> {
        Ok(())
    }
    fn on_close(&self, ev: PenCloseEvent) -> Result<(), PenListenerError> {
        let _ = self.closed_tx.send(ev);
        Ok(())
    }
}

#[test]
fn blocking_callbacks_do_not_starve_concurrent_rpc_socket_on_two_thread_runtime() {
    let inner = Arc::new(ManagerInner::build(
        PenTransportConfig::default(),
        None,
        None,
    ));
    let handle = inner.ensure_runtime_handle().expect("runtime");

    let gate = Arc::new(BlockingGate::new());
    let (slow_close_tx, slow_close_rx) = mpsc::channel();
    let mut slow_servers = Vec::new();

    // Launch 4 slow sockets (2x the 2 async I/O workers on `"goat-pen-rs"`).
    for i in 0..4 {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let slot = make_active_slot(
            &inner,
            &format!("slow-{i}"),
            Arc::new(SlowListener {
                gate: Arc::clone(&gate),
                closed_tx: slow_close_tx.clone(),
            }),
        );
        let inner_c = Arc::clone(&inner);
        handle.spawn(async move {
            let client_ws = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
            run_active_ws_session(inner_c, slot, client_ws, None).await;
        });
        let mut server_ws = handle.block_on(WebSocketStream::from_raw_socket(
            server_io,
            Role::Server,
            None,
        ));
        handle
            .block_on(server_ws.send(WsMessage::Text(
                format!(r#"{{"type":"card_changed","card":{{"id":"c-{i}"}}}}"#).into(),
            )))
            .expect("send slow frame");
        slow_servers.push(server_ws);
    }

    // Wait until ALL 4 slow callbacks are actively blocked inside `on_text_frame` (2x the 2
    // Tokio I/O workers on `"goat-pen-rs"`). On the old inline path, this saturates BOTH worker
    // threads and deadlocks/starves socket #5.
    assert!(
        gate.wait_entered_at_least(4, Duration::from_secs(2)),
        "all 4 slow sockets must enter their offloaded blocking callbacks concurrently"
    );

    let (rpc_tx, rpc_rx) = mpsc::channel();
    let (rpc_close_tx, rpc_close_rx) = mpsc::channel();
    let (rpc_client_io, rpc_server_io) = tokio::io::duplex(64 * 1024);
    let rpc_slot = make_active_slot(
        &inner,
        "fast-rpc",
        Arc::new(FastRpcListener {
            rx_tx: rpc_tx,
            closed_tx: rpc_close_tx,
        }),
    );
    let inner_rpc = Arc::clone(&inner);
    handle.spawn(async move {
        let client_ws = WebSocketStream::from_raw_socket(rpc_client_io, Role::Client, None).await;
        run_active_ws_session(inner_rpc, rpc_slot, client_ws, None).await;
    });

    let rpc_frame = r#"{"type":"command_result","reqId":"rpc-42","ok":true,"result":{}}"#;
    let mut rpc_server_ws = handle.block_on(WebSocketStream::from_raw_socket(
        rpc_server_io,
        Role::Server,
        None,
    ));
    handle
        .block_on(rpc_server_ws.send(WsMessage::Text(rpc_frame.into())))
        .expect("send rpc frame");

    // Fast RPC socket MUST receive its response promptly while all 4 slow sockets are blocked!
    let delivered = rpc_rx.recv_timeout(Duration::from_millis(750));
    gate.release_all();
    assert_eq!(
        delivered.ok().as_deref(),
        Some(rpc_frame),
        "blocking callbacks on slow sockets must NEVER starve concurrent RPC sockets on the 2-thread runtime"
    );

    // Close all sockets cleanly and assert terminal on_close fires for each.
    handle.block_on(async move {
        let _ = rpc_server_ws.close(None).await;
        for mut s in slow_servers {
            let _ = s.close(None).await;
        }
    });
    assert!(rpc_close_rx.recv_timeout(Duration::from_secs(2)).is_ok());
    for _ in 0..4 {
        assert!(slow_close_rx.recv_timeout(Duration::from_secs(2)).is_ok());
    }
    if let Some(rt) = inner.state.lock().unwrap().runtime.take() {
        rt.shutdown_timeout(Duration::from_millis(500));
    }
}

#[test]
fn per_socket_1000_frame_burst_preserves_strict_fifo_order_and_single_terminal_close() {
    let inner = Arc::new(ManagerInner::build(
        PenTransportConfig::default(),
        None,
        None,
    ));
    let handle = inner.ensure_runtime_handle().expect("runtime");

    struct StrictOrderListener {
        received: Mutex<Vec<String>>,
        closed_count: AtomicUsize,
        post_close_frames: AtomicUsize,
        done_tx: mpsc::Sender<()>,
    }
    impl PenSocketListener for StrictOrderListener {
        fn on_open(&self, _: String, _: u64, _: PenPathKind) -> Result<(), PenListenerError> {
            Ok(())
        }
        fn on_text_frame(&self, _: String, _: u64, text: String) -> Result<(), PenListenerError> {
            if self.closed_count.load(Ordering::Acquire) > 0 {
                self.post_close_frames.fetch_add(1, Ordering::Relaxed);
            }
            self.received.lock().unwrap().push(text);
            Ok(())
        }
        fn on_binary_frame(&self, _: String, _: u64, _: Vec<u8>) -> Result<(), PenListenerError> {
            Ok(())
        }
        fn on_close(&self, _: PenCloseEvent) -> Result<(), PenListenerError> {
            self.closed_count.fetch_add(1, Ordering::AcqRel);
            let _ = self.done_tx.send(());
            Ok(())
        }
    }

    let (done_tx, done_rx) = mpsc::channel();
    let listener = Arc::new(StrictOrderListener {
        received: Mutex::new(Vec::new()),
        closed_count: AtomicUsize::new(0),
        post_close_frames: AtomicUsize::new(0),
        done_tx,
    });
    let (client_io, server_io) = tokio::io::duplex(256 * 1024);
    let slot = make_active_slot(
        &inner,
        "burst-order",
        Arc::clone(&listener) as Arc<dyn PenSocketListener>,
    );
    let inner_c = Arc::clone(&inner);
    handle.spawn(async move {
        let client_ws = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
        run_active_ws_session(inner_c, slot, client_ws, None).await;
    });

    handle.block_on(async move {
        let mut server_ws = WebSocketStream::from_raw_socket(server_io, Role::Server, None).await;
        for i in 0..1_000usize {
            server_ws
                .send(WsMessage::Text(format!("frame-{i}").into()))
                .await
                .expect("send frame");
        }
        server_ws
            .send(WsMessage::Text(
                r#"{"type":"command_result","reqId":"r-final","ok":true}"#.into(),
            ))
            .await
            .expect("send rpc");
        let _ = server_ws.close(None).await;
    });

    done_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("on_close must complete");

    let got = listener.received.lock().unwrap();
    assert_eq!(got.len(), 1_001);
    for (idx, frame) in got.iter().take(1_000).enumerate() {
        assert_eq!(
            frame,
            &format!("frame-{idx}"),
            "FIFO order violated at {idx}"
        );
    }
    assert_eq!(
        got[1_000],
        r#"{"type":"command_result","reqId":"r-final","ok":true}"#
    );
    assert_eq!(listener.closed_count.load(Ordering::Acquire), 1);
    assert_eq!(listener.post_close_frames.load(Ordering::Acquire), 0);

    if let Some(rt) = inner.state.lock().unwrap().runtime.take() {
        rt.shutdown_timeout(Duration::from_millis(500));
    }
}
