//! The control socket: framing (one request line of at most 64 KiB read within 10 s, 5 s per reply write), 512
//! control slots and a separate pool of 512 `service.dial*` slots, Go's error shapes and
//! `{"error":"unknown op \"<op>\""}` for every op Rust lacks (D9), the `features` it advertises, the `status`,
//! `ls`, `watch`, `watch.snapshot` and `stop` ops, and the daemon half of the host switch (the `continue` reply, the
//! `impl` marker, the `impl_unverified` gate and `impl.yield`,
//! `docs/design/devlog/2026-12-18-pen-host-rust-p1-c-cli-switch.md`). Other lanes register their ops through
//! [`crate::runtime::Install::op`] and serve them with [`ControlConn`].
//!
//! Ports: `pen/internal/daemon/control.go`, `snapshot.go`.
//!
//! Owner: lane P2-A (runtime + control).

pub mod conn;
pub mod listener;
mod ops;
pub mod registry;
pub(crate) mod server;
pub mod status;
#[cfg(windows)]
mod windows;

pub use conn::{BoxedIo, ConnParts, ConnReader, ConnWriter, ControlConn, Slot};
pub use ops::YIELDING_LINE;
pub use registry::{BUILT_IN_OPS, OpCall, OpFuture, OpHandler, Registry};
pub use server::fail_closed_line;
pub use status::{COMPACT_STATUS_MAX, MemberJson};

