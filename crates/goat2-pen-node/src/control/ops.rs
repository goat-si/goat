//! P2-A's own ops: `status`, `ls`, `watch`, `watch.snapshot`, `stop` and the Rust-only `impl.yield`; any other op
//! goes to the registry or gets `unknown op "<op>"` (D9).
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/control.go` (the `status`, `ls` and `stop` cases
//! of `do` and `handleControl`'s stop tail, `controlWatch` at `:873-925`) and `snapshot.go` (`controlSnapshot`).

use std::sync::Arc;

use goat2_pen_proto::control::reply::STOP_LINE;
use goat2_pen_proto::control::snapshot::TOO_MANY_SNAPSHOT_WATCHERS;
use goat2_pen_proto::control::{Request, error_line, unknown_op};
use goat2_pen_store::dirs::DOWN_MARKER;

use super::conn::ControlConn;
use super::registry::{OpCall, Registry};
use super::server::fail_closed_line;
use super::status;
use crate::runtime::hub::WatchRefused;
use crate::runtime::{Core, StopReason};

/// The answer to `impl.yield` (P1-C: any answer without `error` is success).
pub const YIELDING_LINE: &[u8] = b"{\"t\":\"yielding\"}\n";

pub(crate) async fn serve(
    core: Arc<Core>,
    registry: &Registry,
    mut conn: ControlConn,
    request: Request,
    line: Vec<u8>,
    verified: bool,
) {
    match request.op.as_str() {
        "status" => {
            let _ = conn.write(&status::status_line(&core)).await;
        }
        "ls" => {
            let _ = conn.write(&status::ls_line(&core)).await;
        }
        "watch" => watch(core, conn).await,
        "watch.snapshot" => watch_snapshot(core, conn).await,
        "stop" => {
            // Go writes the marker after the op and before the answer, then stops (control.go:335-342).
            if let Err(e) = core.home().write_atomic(DOWN_MARKER, b"", 0o600) {
                core.log(&format!("down marker: {e}"));
            }
            let _ = conn.write(STOP_LINE).await;
            core.stop(StopReason::Stopped);
        }
        "impl.yield" => {
            let _ = conn.write(YIELDING_LINE).await;
            core.stop(StopReason::Yielded);
        }
        op => match registry.get(op) {
            Some(h) => {
                h.serve(OpCall {
                    core,
                    request,
                    line,
                    conn,
                    verified,
                })
                .await;
            }
            None => {
                let _ = conn.write(&unknown_op(op)).await;
            }
        },
    }
}

struct Unwatch<'a>(&'a Core, u64);

impl Drop for Unwatch<'_> {
    fn drop(&mut self) {
        self.0.hub.lock().remove_watcher(self.1);
    }
}

/// Answers a refused watch registration.
async fn refuse(conn: &mut ControlConn, why: WatchRefused) {
    let line = match why {
        WatchRefused::FailClosed(r) => fail_closed_line(&r),
        WatchRefused::Full => error_line(TOO_MANY_SNAPSHOT_WATCHERS),
        WatchRefused::Stopping => return,
    };
    let _ = conn.write(&line).await;
}

/// `controlWatch`: the current view at once, then one line per published view. On stop, what is queued is passed on.
async fn watch(core: Arc<Core>, mut conn: ControlConn) {
    let backlog = core.settings().limits.watcher_backlog;
    let added = {
        let mut st = core.hub.lock();
        st.add_view_watcher(backlog).map(|(k, rx)| {
            (
                k,
                rx,
                crate::runtime::watch_line_of(&st.last_view, core.now_ms()),
            )
        })
    };
    let (key, mut rx, first) = match added {
        Ok(a) => a,
        Err(why) => return refuse(&mut conn, why).await,
    };
    let _unwatch = Unwatch(&core, key);
    // The parts keep the control slot until the stream ends.
    let mut parts = conn.into_parts();
    let (reader, writer) = (&mut parts.reader, &mut parts.writer);
    if writer.write(&first).await.is_err() {
        return;
    }
    let mut stop = core.stop_signal();
    loop {
        tokio::select! {
            line = rx.recv() => match line {
                Some(l) => if writer.write(&l).await.is_err() { return },
                None => return,
            },
            () = reader.gone() => return,
            _ = stop.stopped() => {
                while let Ok(l) = rx.try_recv() {
                    if writer.write(&l).await.is_err() {
                        return;
                    }
                }
                return;
            }
        }
    }
}

/// `controlSnapshot`: the current snapshot at once, then one per publication; at most the cap of watchers.
async fn watch_snapshot(core: Arc<Core>, mut conn: ControlConn) {
    let limits = core.settings().limits.clone();
    let added = {
        let mut st = core.hub.lock();
        st.add_snap_watcher(limits.snapshot_watchers, limits.watcher_backlog)
            .map(|(k, rx)| (k, rx, core.snapshot_line(&st)))
    };
    let (key, mut rx, first) = match added {
        Ok(a) => a,
        Err(why) => return refuse(&mut conn, why).await,
    };
    let _unwatch = Unwatch(&core, key);
    let mut parts = conn.into_parts();
    let (reader, writer) = (&mut parts.reader, &mut parts.writer);
    if writer.write(&first).await.is_err() {
        return;
    }
    let mut stop = core.stop_signal();
    loop {
        tokio::select! {
            line = rx.recv() => match line {
                Some(l) => if writer.write(&l).await.is_err() { return },
                None => return,
            },
            () = reader.gone() => return,
            _ = stop.stopped() => return,
        }
    }
}
