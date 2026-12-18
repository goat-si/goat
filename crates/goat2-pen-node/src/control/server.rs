//! The control server: accept with 512 slots (a connection over the cap is closed at once), one request line per
//! connection within the limits, then Go's order with the switch contract's gates:
//!
//! 1. A bound-invite line (`boundOp`, before any decoding) is a side effect: `impl_unverified` on an unverified
//!    connection, the fail-closed refusal on a failed-closed node, else the bound handler (P2-G) or `unknown op`.
//! 2. A line that does not decode as a request: `{"error":"bad request"}`.
//! 3. `{"op":"status","continue":true}` on a fresh connection: the compact status (`impl` first), then exactly one
//!    more request line under the same limits, served as a verified request (its own `continue` is not looked at).
//! 4. Unverified and not read-only (`status`, `ls`, `watch`, `watch.snapshot`, `impl.yield`):
//!    `{"error":"pen impl: unverified client","code":"impl_unverified"}`, before any registry lookup, so ops no lane
//!    serves yet are refused the same way.
//! 5. Failed closed and not `status`, `stop` or `impl.yield`: the fail-closed refusal.
//! 6. The op: P2-A's own, a registered handler, or `unknown op "<op>"` (D9).
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/control.go:200-290` (`serveControl`,
//! `handleControl`) and the daemon half of the blueprint's switch contract.

use std::sync::Arc;
use std::time::Duration;

use goat2_pen_proto::control::godecode::{GoDecode as _, field_index};
use goat2_pen_proto::control::{
    BAD_REQUEST_LINE, IMPL_UNVERIFIED, REQUEST_LINE_CAP, Request, error_line, gojson, is_bound_op,
    side_effect_free, unknown_op,
};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use super::conn::ControlConn;
use super::listener::ControlListener;
use super::ops;
use super::registry::{OpCall, Registry};
use crate::runtime::Core;

/// Accepts until the daemon stops; returns the running handlers for the shutdown drain.
pub(crate) async fn serve(
    core: Arc<Core>,
    registry: Arc<Registry>,
    listener: ControlListener,
) -> JoinSet<()> {
    let limits = core.settings().limits.clone();
    let slots = Arc::new(Semaphore::new(limits.conn_cap));
    let mut handlers = JoinSet::new();
    let mut stop = core.stop_signal();
    loop {
        tokio::select! {
            biased;
            _ = stop.stopped() => break,
            Some(_) = handlers.join_next(), if !handlers.is_empty() => {}
            r = listener.accept() => match r {
                Ok(pending) => match Arc::clone(&slots).try_acquire_owned() {
                    Ok(slot) => match pending.into_io() {
                        Ok(io) => {
                            let conn = ControlConn::new(io, slot, limits.write_timeout);
                            handlers.spawn(handle(Arc::clone(&core), Arc::clone(&registry), conn));
                        }
                        Err(e) => core.log(&format!("control socket: {e}")),
                    },
                    // over the cap: closed at once, before anything is built for it
                    Err(_) => drop(pending),
                },
                Err(e) => {
                    core.log(&format!("control socket: accept: {e}"));
                    tokio::time::sleep(Duration::from_millis(50)).await;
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
            if !verified {
                let _ = conn.write(IMPL_UNVERIFIED).await;
            } else if let Some(r) = core.fail_closed() {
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
        if !verified && !side_effect_free(&req.op) {
            let _ = conn.write(IMPL_UNVERIFIED).await;
            return;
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
