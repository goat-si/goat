//! Serde types for every control-socket op and reply, and Go's error shape (`{"error":"..."}`).
//!
//! Owner: lane P1-A (proto). Ports: `pen/internal/daemon/control.go`, `clientops.go`, `boundinvite.go`, `traffic.go`,
//! `codejoin.go`, `servicedial.go`, `services.go`.
//!
//! Requests decode with encoding/json's rules over [gojson] (case-insensitive member names, the last duplicate wins,
//! null leaves a value unchanged, invalid UTF-8 becomes U+FFFD) and with strictjson's rules where Go uses it
//! ([strict]); replies encode as json.Encoder writes them ([goencode], [reply]). The Rust-only additions (`impl`,
//! `continue`, `impl.yield`, `code: impl_unverified`) follow the switch contract of the blueprint
//! (`docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`).

/// Answers of the one-shot ops not in [reply], and the pending watch lines.
pub mod answers;
/// Bound-invite ops.
pub mod bound;
/// The joiner's follow-up line of join.code.
pub mod codejoin;
/// Go encoding/json Unmarshal rules for typed fields.
pub mod godecode;
/// Go-compatible JSON encoder.
pub mod goencode;
/// Go-compatible JSON scanner and struct field name matching.
pub mod gojson;
/// Go's strconv.Quote.
pub mod goquote;
/// Ops on a service registration's connection.
pub mod holder;
/// Control replies.
pub mod reply;
/// The control Request.
pub mod request;
/// watch.snapshot frames.
pub mod snapshot;
/// strictjson over the Go scanner.
pub mod strict;
/// traffic.report.
pub mod traffic;

pub use bound::{is_bound_op, present_members};
pub use goquote::go_quote;
pub use request::{Account, DeleteAccountOptions, Line, LoginKey, Request, classify};

/// Debug of a reply or request: its JSON members (as json.Marshal writes them), with every member named in secrets,
/// at any depth, printed as "<redacted>".
pub(crate) fn debug_redacted<T: serde::Serialize>(
    f: &mut std::fmt::Formatter<'_>,
    name: &str,
    value: &T,
    secrets: &[&str],
) -> std::fmt::Result {
    fn redact(value: &mut serde_json::Value, secrets: &[&str]) {
        match value {
            serde_json::Value::Object(members) => {
                for (key, member) in members.iter_mut() {
                    if secrets.contains(&key.as_str()) && !member.is_null() {
                        *member = serde_json::Value::String("<redacted>".to_owned());
                    } else {
                        redact(member, secrets);
                    }
                }
            }
            serde_json::Value::Array(items) => {
                items.iter_mut().for_each(|item| redact(item, secrets))
            }
            _ => {}
        }
    }
    match serde_json::to_value(value) {
        Ok(mut json) => {
            redact(&mut json, secrets);
            write!(f, "{name} {json}")
        }
        Err(_) => write!(f, "{name} {{ <unprintable> }}"),
    }
}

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

/// Rust switch contract: operations allowed before the connection is verified.
/// See `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md:298`.
pub fn side_effect_free(op: &str) -> bool {
    matches!(
        op,
        "status" | "ls" | "watch" | "watch.snapshot" | "impl.yield"
    )
}

/// Refusal emitted before running an unverified side effect (switch contract, line 300).
pub const IMPL_UNVERIFIED: &[u8] =
    b"{\"error\":\"pen impl: unverified client\",\"code\":\"impl_unverified\"}\n";

/// Encode a control error as in `pen/internal/daemon/control.go:289`.
pub fn error_line(message: &str) -> Vec<u8> {
    let mut error = std::collections::BTreeMap::new();
    error.insert("error", message);
    goencode::encoder_line(&error)
}

/// The error message of an op nobody serves: `fmt.Errorf("unknown op %q", op)` (control.go:588).
pub fn unknown_op_message(op: &str) -> String {
    format!("unknown op {}", go_quote(op.as_bytes()))
}

/// The error line of an op nobody serves.
pub fn unknown_op(op: &str) -> Vec<u8> {
    error_line(&unknown_op_message(op))
}

/// The ops the Go daemon serves on the control socket: handleControl's streams and one-shot ops, do's ops
/// (control.go:291-590) and the bound-invite ops (boundinvite.go:84-93). The registration holder ops are
/// [holder::CLIENTS_OP] and its siblings.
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
