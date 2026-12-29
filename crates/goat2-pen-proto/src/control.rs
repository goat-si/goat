//! Control socket requests and replies (`pen/internal/daemon/control.go`, `clientops.go`,
//! `boundinvite.go`, `traffic.go`, `codejoin.go`, `servicedial.go`, `services.go`).
//! [gojson] follows `encoding/json` except where [strict] applies. Names match case-insensitively,
//! later scalar values win, `null` preserves scalars and invalid UTF-8 becomes U+FFFD.
//! [goencode] writes [reply] values and `{"error":"..."}` lines like Go's encoder.
//! For Rust's `impl`, `continue`, `impl.yield` and `code: impl_unverified` switch contract, see
//! `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`.

pub mod answers;
pub mod bound;
pub mod codejoin;
pub mod godecode;
pub mod goencode;
pub mod gojson;
pub mod goquote;
pub mod holder;
pub mod reply;
pub mod request;
pub mod secret;
pub mod snapshot;
pub mod strict;
pub mod traffic;

pub use bound::{is_bound_op, present_members};
pub use goquote::go_quote;
pub use request::{Account, DeleteAccountOptions, Line, LoginKey, Request, classify};
pub use secret::Secret;

/// The largest request line, LF included (control.go:268).
pub const REQUEST_LINE_CAP: usize = 64 << 10;
/// Control connections open at once (control.go:204).
pub const CONTROL_CONN_CAP: usize = 512;
/// Wait for a connection's request line, ms (control.go:205).
pub const REQUEST_TIMEOUT_MS: u64 = 10_000;
/// Bound on each reply write, ms (control.go:206).
pub const WRITE_TIMEOUT_MS: u64 = 5_000;
/// The answer to a line that is not a request (control.go:283-285).
pub const BAD_REQUEST_LINE: &[u8] = b"{\"error\":\"bad request\"}\n";

/// Before Phase 4b, unverified connections could only use these side-effect-free operations.
/// See `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md:298`.
pub fn side_effect_free(op: &str) -> bool {
    matches!(
        op,
        "status" | "ls" | "watch" | "watch.snapshot" | "impl.yield"
    )
}

/// What a Rust daemon from before Phase 4b answers to a side effect on an unverified connection; this one serves it.
pub const IMPL_UNVERIFIED: &[u8] =
    b"{\"error\":\"pen impl: unverified client\",\"code\":\"impl_unverified\"}\n";

/// Encode a control error as in `pen/internal/daemon/control.go:289`.
pub fn error_line(message: &str) -> Vec<u8> {
    let mut error = std::collections::BTreeMap::new();
    error.insert("error", message);
    goencode::encoder_line(&error)
}

/// A control error with a code beside its text (Go's `codedError`); no code encodes as [`error_line`].
pub fn coded_error_line(message: &str, code: &str) -> Vec<u8> {
    if code.is_empty() {
        return error_line(message);
    }
    let mut error = std::collections::BTreeMap::new();
    error.insert("error", message);
    error.insert("code", code);
    goencode::encoder_line(&error)
}

/// The error message of an op nobody serves: `fmt.Errorf("unknown op %q", op)` (control.go:588).
pub fn unknown_op_message(op: &str) -> String {
    format!("unknown op {}", go_quote(op.as_bytes()))
}

pub fn unknown_op(op: &str) -> Vec<u8> {
    error_line(&unknown_op_message(op))
}

/// Go control ops (control.go:291-590, boundinvite.go:84-93). For registration ops see [holder::CLIENTS_OP].
pub const GO_OPS: &[&str] = &[
    "join.code.watch",
    "pending.watch",
    "account.pending.watch",
    "phone.account.watch",
    "join.code",
    "watch",
    "service.register",
    "service.dial",
    "service.dial.direct",
    "service.dial.primary",
    "watch.snapshot",
    "traffic.report",
    "invite",
    "join.code.answer",
    "join.code.relay",
    "direct.set",
    "status",
    "ls",
    "push",
    "revoke",
    "leave",
    "join",
    "name",
    "owner",
    "reconnect",
    "stop",
    "login-bind",
    "account-unbind",
    "lock",
    "pending",
    "account.pending",
    "approve",
    "account.approve",
    "deny",
    "account.deny",
    "account.denied",
    "account.undeny",
    "account.join.cancel",
    "account.join.qr.refresh",
    "account.qr.inspect",
    "account.qr.approve",
    "temp_web.list",
    "temp_web.revoke",
    "phone.account.pending",
    "phone.account.answer",
    "account.room.key",
    "account.room.rotate",
    "adopt",
    "relays",
    "dashboard",
    "dashboard-stop",
    "account.status",
    "account.login",
    "account.login.complete",
    "account.fleet.reset.complete",
    "account.logout",
    "entitlement.set",
    "account.early_access.redeem",
    "account.delete",
    "revoke_jwt",
    "revocation_status",
    "invite.cancel",
    "invite.status",
    "invite.ack",
];
