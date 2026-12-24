//! The op registry: lanes serve their control ops without editing the server. A handler gets the whole connection
//! (it may answer once, stream, or hand the connection to a holder) and the decoded request with its raw line (some
//! ops decode the line again with strictjson, as Go does).
//!
//! The server applies the switch contract's gates before any handler runs: an unverified connection reaches a handler
//! only for the read-only ops (`status`, `ls`, `watch`, `watch.snapshot`) and `impl.yield`, all P2-A's own, so
//! every lane op runs only on a connection that passed the `continue` check; a failed-closed node reaches no lane op.
//!
//! Owner: lane P2-A (runtime + control). Ports the dispatch of `pen/internal/daemon/control.go:280-590`.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use goat2_pen_proto::control::Request;

use super::conn::ControlConn;
use crate::runtime::Core;

/// The ops P2-A serves itself; no lane may register them.
pub const BUILT_IN_OPS: &[&str] = &[
    "status",
    "ls",
    "watch",
    "watch.snapshot",
    "stop",
    "impl.yield",
];

/// A handler's future.
pub type OpFuture = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// One op to serve.
pub struct OpCall {
    pub core: Arc<Core>,
    /// The decoded request (for a bound-invite line, only its `op`).
    pub request: Request,
    /// The request line as received, LF included.
    pub line: Vec<u8>,
    pub conn: ControlConn,
    /// Whether the connection passed the `continue` check. Informational since Phase 4b: every client is served.
    pub verified: bool,
}

/// Serves one op.
pub trait OpHandler: Send + Sync {
    fn serve(&self, call: OpCall) -> OpFuture;
}

impl<F> OpHandler for F
where
    F: Fn(OpCall) -> OpFuture + Send + Sync,
{
    fn serve(&self, call: OpCall) -> OpFuture {
        self(call)
    }
}

/// The registered ops.
#[derive(Default)]
pub struct Registry {
    ops: HashMap<String, Arc<dyn OpHandler>>,
    bound: Option<Arc<dyn OpHandler>>,
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut ops: Vec<&String> = self.ops.keys().collect();
        ops.sort();
        f.debug_struct("Registry")
            .field("ops", &ops)
            .field("bound", &self.bound.is_some())
            .finish()
    }
}

impl Registry {
    /// Registers `op`; a built-in op or one already registered is refused.
    pub fn register(&mut self, op: &str, handler: Arc<dyn OpHandler>) -> Result<(), String> {
        if BUILT_IN_OPS.contains(&op) || self.ops.contains_key(op) {
            return Err(format!("op {op:?} is already served"));
        }
        self.ops.insert(op.to_owned(), handler);
        Ok(())
    }

    /// Registers the bound-invite handler (once).
    pub fn set_bound(&mut self, handler: Arc<dyn OpHandler>) -> Result<(), String> {
        if self.bound.is_some() {
            return Err("the bound-invite ops are already served".into());
        }
        self.bound = Some(handler);
        Ok(())
    }

    /// The handler of `op`.
    pub fn get(&self, op: &str) -> Option<Arc<dyn OpHandler>> {
        self.ops.get(op).cloned()
    }

    /// The bound-invite handler.
    pub fn bound(&self) -> Option<Arc<dyn OpHandler>> {
        self.bound.clone()
    }
}
