//! Socket roles and the observers Go calls `Hooks` (`relayserver.go:72-109`): tests and the load harness (P3-E)
//! watch the relay through them. Every method defaults to doing nothing, which is Go's nil hook. Go's unexported
//! hooks (`failWrite`, `counted`, `afterAccept`, `beforeAuthSwap`) are test seams inside one lane and stay there.
//!
//! Owner: P3-0, then the P3-A integrator.

use std::fmt;

/// What a socket is (`roleNode`, `roleClient`, `roleTunnel`), named as Go's `roleName` names it to the hooks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    /// An uplink, `/v1/node/<id>`.
    Node,
    /// A client session, `/v1/client/<id>`, and each logical stream of a tunnel: Go gives a stream `roleClient`
    /// (`tunnel.go:188`) and reports it to the hooks as `client` (`tunnel.go:222-224,254`), so stream code
    /// takes the client paths, the first-binary check included.
    Client,
    /// A `/v2/tunnel/<id>` socket itself.
    Tunnel,
}

impl Role {
    pub const fn as_str(self) -> &'static str {
        match self {
            Role::Node => "node",
            Role::Client => "client",
            Role::Tunnel => "tunnel",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The kind [`Hooks::on_read`] reports for a message (`reportRead`, `relayserver.go:2140-2180`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadKind {
    /// A text message.
    Text,
    /// An uplink's challenge answer, before it authenticated.
    Auth,
    /// A client's binary message, or an uplink's data frame.
    Data,
    /// An uplink's open frame.
    Open,
    /// An uplink's close frame.
    Close,
    /// An uplink frame shorter than a header (`None`), or of an unknown type.
    Frame(Option<u8>),
}

impl fmt::Display for ReadKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadKind::Text => f.write_str("text"),
            ReadKind::Auth => f.write_str("auth"),
            ReadKind::Data => f.write_str("data"),
            ReadKind::Open => f.write_str("open"),
            ReadKind::Close => f.write_str("close"),
            ReadKind::Frame(None) => f.write_str("frame"),
            ReadKind::Frame(Some(t)) => write!(f, "frame{t}"),
        }
    }
}

/// Observers of the relay. A hook that blocks holds the socket that called it, as in Go (tests hold forwarding or
/// pongs with [`Hooks::on_message`]).
pub trait Hooks: Send + Sync {
    /// An uplink authenticated.
    fn on_uplink(&self, _node_id: &str) {}
    /// An uplink's accepted ACK, with its running total.
    fn on_ack(&self, _node_id: &str, _total: u64) {}
    /// An ACK closed its uplink 4402.
    fn on_bad_ack(&self) {}
    /// A socket's handler, reader and writer have all ended.
    fn on_socket_done(&self, _node_id: &str, _role: Role) {}
    /// A message a socket sent, before the relay handles it.
    fn on_message(&self, _node_id: &str, _role: Role, _text: bool) {}
    /// An upgraded socket joined its node's room; `control` is a client's declared control channel.
    fn on_socket_start(&self, _node_id: &str, _role: Role, _control: bool) {}
    /// A message a socket sent, after [`Hooks::on_message`] and under the room's lock: its size, its session id (a
    /// client's own or an uplink frame's, 0 when none) and its kind.
    fn on_read(
        &self,
        _node_id: &str,
        _role: Role,
        _text: bool,
        _len: usize,
        _sid: u32,
        _kind: ReadKind,
    ) {
    }
    /// The relay ended a socket with a close code.
    fn on_end(&self, _role: Role, _code: u16) {}
    /// A socket's write failed or timed out.
    fn on_write_failed(&self, _role: Role) {}
}

/// No observers: Go's zero `Hooks`.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoHooks;

impl Hooks for NoHooks {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_go() {
        let roles = [Role::Node, Role::Client, Role::Tunnel].map(Role::as_str);
        assert_eq!(roles, ["node", "client", "tunnel"]);
        let kinds = [
            ReadKind::Text,
            ReadKind::Auth,
            ReadKind::Data,
            ReadKind::Open,
            ReadKind::Close,
            ReadKind::Frame(None),
            ReadKind::Frame(Some(9)),
        ]
        .map(|k| k.to_string());
        assert_eq!(
            kinds,
            ["text", "auth", "data", "open", "close", "frame", "frame9"]
        );
    }
}
