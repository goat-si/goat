//! Capability tokens of the client WebSocket that are plain constants, offered in
//! `transport_negotiate` and granted in `transport_negotiated`.

/// The host answers `client_ping` with `client_pong`. Without the grant a client waits for the
/// host's own `ping` to learn that a connection is dead.
pub const CLIENT_PING_CAP: &str = "client-ping/1";
/// `terminal_output.seq` and `terminal_exited.finalSeq`, in JSON and in binary terminal frames.
/// Opt-in: shipped readers refuse unknown binary flags and stop merging JSON output that carries it.
pub const TERMINAL_SEQ_CAP: &str = "terminal_seq/1";
