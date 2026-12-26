//! The control server: accept with 512 slots (a connection over the cap is closed at once), one request line per
//! connection within the limits, then Go's order with the switch contract's gates:
//!
//! 1. A bound-invite line (`boundOp`, before any decoding): the fail-closed refusal on a failed-closed node, else the
//!    bound handler (P2-G) or `unknown op`.
//! 2. A line that does not decode as a request: `{"error":"bad request"}`.
//! 3. `{"op":"status","continue":true}` on a fresh connection: the compact status (`impl` first), then exactly one
//!    more request line under the same limits, served as a verified request (its own `continue` is not looked at).
//! 4. Failed closed and not `status`, `stop` or `impl.yield`: the fail-closed refusal.
//! 5. The op: P2-A's own, a registered handler, or `unknown op "<op>"` (D9).
//!
//! Until Phase 4b a side effect on a connection without that check was refused (`impl_unverified`), so a host on Go never
//! acted through a Rust daemon left behind. Rust is the default now, and the `goat2-pen` people have installed is Go's
//! CLI, which knows no check: its `invite`, `join`, `revoke` or `down` has to work on this daemon as on Go's
//! (docs/design/devlog/2026-12-23-rust-pen-default-go-fallback.md). A host on Go still knows a Rust daemon by the `impl`
//! marker in `status`, `watch.snapshot`, `t=registered` and `t=ready`, and yields it.
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/control.go:200-290` (`serveControl`,
//! `handleControl`) and the daemon half of the blueprint's switch contract.

use std::future::Future;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use goat2_pen_proto::control::godecode::{GoDecode as _, field_index};
use goat2_pen_proto::control::{
    BAD_REQUEST_LINE, REQUEST_LINE_CAP, Request, error_line, gojson, is_bound_op, unknown_op,
};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use super::conn::{BoxedIo, ControlConn};
use super::listener::{ControlListener, Pending};
use super::ops;
use super::registry::{OpCall, Registry};
use crate::runtime::Core;

pub(crate) trait PendingConn: Send + 'static {
    fn into_io(self) -> io::Result<BoxedIo>;
}

impl PendingConn for Pending {
    fn into_io(self) -> io::Result<BoxedIo> {
        Pending::into_io(self)
    }
}

pub(crate) trait AcceptSource {
    type Pending: PendingConn;

    fn accept(&mut self) -> impl Future<Output = io::Result<Self::Pending>> + Send;
}

impl AcceptSource for ControlListener {
    type Pending = Pending;

    async fn accept(&mut self) -> io::Result<Self::Pending> {
        ControlListener::accept(self).await
    }
}

/// Accepts until the daemon stops; returns the running handlers for the shutdown drain.
pub(crate) async fn serve(
    core: Arc<Core>,
    registry: Arc<Registry>,
    listener: ControlListener,
) -> JoinSet<()> {
    serve_with(core, registry, listener).await
}

/// Initial backoff after an `accept()` error (e.g. `EMFILE`/`ENFILE`), doubling up to [`ACCEPT_BACKOFF_MAX`].
const ACCEPT_BACKOFF_INITIAL: Duration = Duration::from_millis(50);
/// Maximum backoff between repeated `accept()` errors so FD exhaustion cannot tight-spin CPU.
const ACCEPT_BACKOFF_MAX: Duration = Duration::from_secs(1);
/// Minimum interval between repeated `accept()` error log lines while consecutive errors persist.
const ACCEPT_LOG_THROTTLE: Duration = Duration::from_secs(30);

pub(crate) async fn serve_with<A: AcceptSource>(
    core: Arc<Core>,
    registry: Arc<Registry>,
    mut listener: A,
) -> JoinSet<()> {
    let limits = core.settings().limits.clone();
    let slots = Arc::new(Semaphore::new(limits.conn_cap));
    let mut handlers = JoinSet::new();
    let mut stop = core.stop_signal();
    let mut backoff = Duration::ZERO;
    let mut last_error_log: Option<tokio::time::Instant> = None;
    let mut suppressed_errors: u64 = 0;
    'accept: loop {
        tokio::select! {
            biased;
            _ = stop.stopped() => break 'accept,
            Some(_) = handlers.join_next(), if !handlers.is_empty() => {}
            r = listener.accept() => match r {
                Ok(pending) => {
                    backoff = Duration::ZERO;
                    last_error_log = None;
                    suppressed_errors = 0;
                    match Arc::clone(&slots).try_acquire_owned() {
                        Ok(slot) => match pending.into_io() {
                            Ok(io) => {
                                let conn = ControlConn::new(io, slot, limits.write_timeout);
                                handlers.spawn(handle(Arc::clone(&core), Arc::clone(&registry), conn));
                            }
                            Err(e) => core.log(&format!("control socket: {e}")),
                        },
                        // over the cap: closed at once, before anything is built for it
                        Err(_) => drop(pending),
                    }
                }
                Err(e) => {
                    let now = tokio::time::Instant::now();
                    if last_error_log.is_none_or(|t| now.saturating_duration_since(t) >= ACCEPT_LOG_THROTTLE) {
                        if suppressed_errors > 0 {
                            core.log(&format!(
                                "control socket: accept: {e} (suppressed {suppressed_errors} repeated errors)"
                            ));
                        } else {
                            core.log(&format!("control socket: accept: {e}"));
                        }
                        last_error_log = Some(now);
                        suppressed_errors = 0;
                    } else {
                        suppressed_errors = suppressed_errors.saturating_add(1);
                    }
                    backoff = if backoff.is_zero() {
                        ACCEPT_BACKOFF_INITIAL
                    } else {
                        (backoff * 2).min(ACCEPT_BACKOFF_MAX)
                    };
                    let sleep = tokio::time::sleep_until(now + backoff);
                    tokio::pin!(sleep);
                    loop {
                        tokio::select! {
                            biased;
                            _ = stop.stopped() => break 'accept,
                            Some(_) = handlers.join_next(), if !handlers.is_empty() => {}
                            () = &mut sleep => break,
                        }
                    }
                }
            },
        }
    }
    drop(listener);
    handlers
}

async fn handle(core: Arc<Core>, registry: Arc<Registry>, mut conn: ControlConn) {
    let Some(line) = read_request(&core, &mut conn).await else {
        return;
    };
    serve_request(Arc::clone(&core), registry, conn, line).await;
    // Any op may have changed what decides the zero-relay gate (Go's deferred pokeReach).
    core.poke_reach();
}

/// One request line under the limits; none when it is late, too long, cut short, or the daemon stops meanwhile.
async fn read_request(core: &Core, conn: &mut ControlConn) -> Option<Vec<u8>> {
    let timeout = core.settings().limits.request_timeout;
    let mut stop = core.stop_signal();
    tokio::select! {
        r = conn.reader.read_line(REQUEST_LINE_CAP, timeout) => r.ok(),
        _ = stop.stopped() => None,
    }
}

/// The fail-closed refusal.
pub fn fail_closed_line(reason: &str) -> Vec<u8> {
    error_line(&format!("this node failed closed: {reason}"))
}

/// The `op` of a line as encoding/json reads it (the last member named `op` in any case); "" when none.
fn op_of(line: &[u8]) -> String {
    let mut op = String::new();
    if let Ok(value) = gojson::parse(line)
        && let gojson::Value::Object(members) = &value
    {
        for (name, value) in members {
            if field_index(name, &["op"]).is_some() {
                let _ = op.go_decode(value);
            }
        }
    }
    op
}

async fn serve_request(
    core: Arc<Core>,
    registry: Arc<Registry>,
    mut conn: ControlConn,
    mut line: Vec<u8>,
) {
    let mut verified = false;
    loop {
        if is_bound_op(&line) {
            if let Some(r) = core.fail_closed() {
                let _ = conn.write(&fail_closed_line(&r)).await;
            } else if let Some(h) = registry.bound() {
                let request = Request {
                    op: op_of(&line),
                    ..Request::default()
                };
                h.serve(OpCall {
                    core,
                    request,
                    line,
                    conn,
                    verified,
                })
                .await;
            } else {
                let _ = conn.write(&unknown_op(&op_of(&line))).await;
            }
            return;
        }
        let Ok(req) = Request::decode(&line) else {
            let _ = conn.write(BAD_REQUEST_LINE).await;
            return;
        };
        if !verified && req.op == "status" && req.continue_ {
            if conn
                .write(&super::status::compact_line(&core))
                .await
                .is_err()
            {
                return;
            }
            verified = true;
            match read_request(&core, &mut conn).await {
                Some(next) => {
                    line = next;
                    continue;
                }
                None => return,
            }
        }
        if let Some(r) = core.fail_closed()
            && !matches!(req.op.as_str(), "status" | "stop" | "impl.yield")
        {
            let _ = conn.write(&fail_closed_line(&r)).await;
            return;
        }
        ops::serve(core, &registry, conn, req, line, verified).await;
        return;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use goat2_pen_proto::mesh::record;
    use goat2_pen_proto::wire::ChannelTag;
    use goat2_pen_store::Home;
    use goat2_pen_store::config::Config;
    use goat2_pen_store::mesh_file::MeshFile;
    use tokio::io::AsyncWriteExt as _;

    use super::*;
    use crate::runtime::{NodeKeys, Options, StopReason};

    struct FakePending(Option<tokio::io::DuplexStream>);

    impl PendingConn for FakePending {
        fn into_io(self) -> io::Result<BoxedIo> {
            match self.0 {
                Some(s) => Ok(Box::new(s)),
                None => Err(io::Error::other("no stream")),
            }
        }
    }

    enum Step {
        Err(io::Error),
        Ok(tokio::io::DuplexStream),
        Stop,
    }

    struct ScriptedAcceptor {
        steps: VecDeque<Step>,
        core: Arc<Core>,
        timestamps: Arc<Mutex<Vec<tokio::time::Instant>>>,
    }

    impl AcceptSource for ScriptedAcceptor {
        type Pending = FakePending;

        async fn accept(&mut self) -> io::Result<Self::Pending> {
            self.timestamps
                .lock()
                .unwrap()
                .push(tokio::time::Instant::now());
            match self.steps.pop_front() {
                Some(Step::Err(e)) => Err(e),
                Some(Step::Ok(s)) => Ok(FakePending(Some(s))),
                Some(Step::Stop) | None => {
                    self.core.stop(StopReason::Signal);
                    std::future::pending().await
                }
            }
        }
    }

    fn emfile_error() -> io::Error {
        #[cfg(unix)]
        {
            io::Error::from_raw_os_error(libc::EMFILE)
        }
        #[cfg(not(unix))]
        {
            io::Error::from_raw_os_error(10024)
        }
    }

    fn test_core() -> (tempfile::TempDir, Arc<Core>, Arc<Mutex<Vec<String>>>) {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::open_dir(ChannelTag::Dev, dir.path()).unwrap();
        let (id, _) = home.ensure_identity().unwrap();
        let mesh = MeshFile::found(&home, record::EPOCH_SHARED, &id, "test-node", 1).unwrap();
        let logs = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&logs);
        let mut opts = Options::new(home);
        opts.log = Arc::new(move |m: &str| sink.lock().unwrap().push(m.to_owned()));
        let keys = NodeKeys {
            node_id: id.node_id(),
            sign_pub: id.sign_pub_b64(),
            noise_pub: id.noise_pub_b64(),
            fingerprint: id.fingerprint(),
        };
        let core = Arc::new(Core::new(&opts, keys, Config::default(), mesh));
        (dir, core, logs)
    }

    #[tokio::test(start_paused = true)]
    async fn emfile_accept_errors_back_off_exponentially_and_throttle_logs() {
        let (_dir, core, logs) = test_core();
        let registry = Arc::new(Registry::default());
        let timestamps = Arc::new(Mutex::new(Vec::new()));

        let mut steps = VecDeque::new();
        // 40 consecutive EMFILE errors: exponential backoff 50ms -> 100ms -> 200ms -> 400ms -> 800ms -> 1s cap
        // spans > 35s total, so 30s log throttle should emit initial log + 1 throttled summary (~2 lines, not 40).
        for _ in 0..40 {
            steps.push_back(Step::Err(emfile_error()));
        }
        // Recovery on Ok resets backoff and throttle; next EMFILE logs immediately and starts at 50ms again.
        let (server_io, mut client_io) = tokio::io::duplex(64);
        client_io.shutdown().await.unwrap();
        steps.push_back(Step::Ok(server_io));
        steps.push_back(Step::Err(emfile_error()));
        steps.push_back(Step::Err(emfile_error()));
        steps.push_back(Step::Stop);

        let acceptor = ScriptedAcceptor {
            steps,
            core: Arc::clone(&core),
            timestamps: Arc::clone(&timestamps),
        };
        let mut handlers = serve_with(core, registry, acceptor).await;
        while handlers.join_next().await.is_some() {}

        let ts = timestamps.lock().unwrap().clone();
        // First 6 gaps between consecutive EMFILE attempts must double to 1s cap.
        let gaps: Vec<Duration> = ts
            .windows(2)
            .take(6)
            .map(|w| w[1].saturating_duration_since(w[0]))
            .collect();
        assert_eq!(
            gaps,
            vec![
                Duration::from_millis(50),
                Duration::from_millis(100),
                Duration::from_millis(200),
                Duration::from_millis(400),
                Duration::from_millis(800),
                Duration::from_secs(1),
            ],
            "expected exponential backoff capping at 1s"
        );
        // After Ok recovery (index 40 -> 41 is immediate accept, 41 -> 42 is first post-recovery EMFILE),
        // the gap after the first post-recovery EMFILE (41 -> 42) resets back to 50ms.
        let post_recovery_gap = ts[42].saturating_duration_since(ts[41]);
        assert_eq!(
            post_recovery_gap,
            Duration::from_millis(50),
            "backoff must reset to 50ms after a successful accept"
        );

        let lines = logs.lock().unwrap().clone();
        assert!(
            lines.len() <= 3,
            "expected <= 3 throttled log lines for 42 EMFILE errors, got {}: {lines:?}",
            lines.len()
        );
        assert!(
            lines.iter().any(|l| l.contains("suppressed")),
            "expected a throttled log line reporting suppressed repeats: {lines:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn stop_signal_exits_immediately_during_accept_backoff() {
        let (_dir, core, _logs) = test_core();
        let registry = Arc::new(Registry::default());
        let timestamps = Arc::new(Mutex::new(Vec::new()));

        struct StopDuringBackoff {
            sent: usize,
            core: Arc<Core>,
            timestamps: Arc<Mutex<Vec<tokio::time::Instant>>>,
        }
        impl AcceptSource for StopDuringBackoff {
            type Pending = FakePending;
            async fn accept(&mut self) -> io::Result<Self::Pending> {
                self.timestamps
                    .lock()
                    .unwrap()
                    .push(tokio::time::Instant::now());
                self.sent += 1;
                if self.sent == 6 {
                    // Backoff is now 1s; trigger stop after 10ms while sleeping.
                    let c = Arc::clone(&self.core);
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        c.stop(StopReason::Signal);
                    });
                }
                Err(emfile_error())
            }
        }

        let start = tokio::time::Instant::now();
        let mut handlers = serve_with(
            Arc::clone(&core),
            registry,
            StopDuringBackoff {
                sent: 0,
                core,
                timestamps,
            },
        )
        .await;
        while handlers.join_next().await.is_some() {}
        let elapsed = start.elapsed();
        // 50 + 100 + 200 + 400 + 800 = 1550ms + 10ms stop trigger = 1560ms (must not wait full 1000ms).
        assert!(
            elapsed >= Duration::from_millis(1550) && elapsed < Duration::from_millis(1700),
            "stop signal must wake 1s backoff immediately, elapsed={elapsed:?}"
        );
    }
}
