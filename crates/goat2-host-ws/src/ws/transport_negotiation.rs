//! Per-connection transport negotiation (Part 9 P9-1).
//!
//! A client that can speak SchemaBinary sends `{"type":"transport_negotiate","offer":[...]}` as a
//! text frame; the host answers `transport_negotiated` with the capabilities it grants
//! ([goat2_mobile_transport::capability::negotiate]). Until a grant that includes both
//! `codec/schema-binary-v1` and `flow/credit-window-v1` exists, a binary frame closes the
//! connection with 1003 ([super::codec]). Clients that never negotiate see no change.
//!
//! The host grants `transport/quic-v1` only when it serves a QUIC listener; this host does not yet,
//! so the grant never names it and the phone stays on the WebSocket path.

use super::client_compression::ClientWsZstdMode;
use crate::terminal::ws::binary::TERMINAL_WS_BINARY_CAP;
use goat2_contracts::{
    CLIENT_PING_CAP, CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP, CLIENT_WS_ZSTD_DICT_PREFIX,
    CLIENT_WS_ZSTD_DICT_SHA256_16, TERMINAL_SEQ_CAP, parse_dict_hash_token,
};
use goat2_mobile_transport::capability::{self, Capabilities};
use goat2_mobile_transport::flow::{
    ACK_WINDOW_FRAMES, AckTracker, CREDIT_WINDOW_BYTES, CreditWindow,
};
use goat2_mobile_transport::frame::MAX_DECODED_BYTES;
use serde_json::{Value, json};
use std::time::Instant;

/// The client's offer.
pub(super) const NEGOTIATE: &str = "transport_negotiate";
/// The host's answer.
pub(super) const NEGOTIATED: &str = "transport_negotiated";

/// What this host implements on its WebSocket connections.
pub(super) const HOST_SUPPORTED: Capabilities = Capabilities {
    quic: false,
    schema_binary: true,
    credit_window: true,
    zstd: true,
};

/// One connection's transport state.
#[derive(Debug, Default)]
pub(super) struct ConnTransport {
    /// What this connection may grant for SchemaBinary: [HOST_SUPPORTED], or nothing while the switch is off.
    supported: Capabilities,
    /// Whether this connection may grant `client_ws.zstd/1` (independent of `GOAT2_SCHEMA_BINARY`).
    client_ws_zstd_supported: bool,
    pub(super) granted: Option<Capabilities>,
    /// Negotiated `client_ws.zstd/1` mode for JSON frames (`Off`, `Raw`, or `Dict`).
    client_ws_zstd: ClientWsZstdMode,
    /// Granted tokens that are plain switches: `terminal_ws.binary/1` (raw binary PTY output framing
    /// `T1`, never combined with SchemaBinary), `client-ping/1` and `terminal_seq/1`.
    switches: Vec<&'static str>,
    /// Whether the client offered a dictionary hash that mismatched our pinned dictionary.
    dict_mismatch: bool,
    /// S2 frames this host sent and the client has not acknowledged.
    pub(super) vt_out: CreditWindow,
    /// S2 frames the client sent, for this host's acknowledgements.
    pub(super) vt_in: AckTracker,
    /// The clock of `vt_out`.
    started: Started,
}

#[derive(Debug)]
struct Started(Instant);

impl Default for Started {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl ConnTransport {
    #[cfg(test)]
    pub(super) fn new(enabled: bool) -> Self {
        Self::new_with(enabled, true)
    }

    pub(super) fn new_with(schema_binary: bool, client_ws_zstd: bool) -> Self {
        Self {
            supported: if schema_binary {
                HOST_SUPPORTED
            } else {
                Capabilities::default()
            },
            client_ws_zstd_supported: client_ws_zstd,
            ..Self::default()
        }
    }

    /// Lets the credit window follow the path ([crate::ws::WsOptions::terminal_adaptive_window]).
    pub(super) fn with_adaptive_window(mut self, adaptive: bool) -> Self {
        if adaptive {
            self.vt_out = CreditWindow::adaptive();
        }
        self
    }

    /// Milliseconds since this connection's start.
    pub(super) fn now_ms(&self) -> u64 {
        u64::try_from(self.started.0.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// SchemaBinary frames are allowed on this connection.
    pub(super) fn binary(&self) -> bool {
        self.granted.is_some_and(|g| g.binary_allowed())
    }

    pub(super) fn zstd(&self) -> bool {
        self.binary() && self.granted.is_some_and(|g| g.zstd)
    }

    /// Negotiated `client_ws.zstd/1` mode for Browser/Phone <-> Host JSON frames.
    pub(super) fn client_ws_zstd(&self) -> ClientWsZstdMode {
        self.client_ws_zstd
    }

    /// Negotiated `terminal_ws.binary/1` raw binary PTY output framing (`T1`).
    pub(super) fn terminal_ws_binary(&self) -> bool {
        self.switches.contains(&TERMINAL_WS_BINARY_CAP)
    }

    /// Terminal frames carry sequence numbers ([TERMINAL_SEQ_CAP]).
    pub(super) fn terminal_seq(&self) -> bool {
        self.switches.contains(&TERMINAL_SEQ_CAP)
    }

    /// Answers a `transport_negotiate` frame. The first valid offer decides for the life of the
    /// connection; a later one gets the same grant back with an error, and a malformed one grants
    /// nothing (the client may send a valid one).
    pub(super) fn negotiate(&mut self, frame: &Value) -> Value {
        let req_id = frame
            .get("reqId")
            .and_then(Value::as_str)
            .filter(|id| id.len() <= 128);
        let reply = |granted: Capabilities,
                     zstd_mode: ClientWsZstdMode,
                     switches: &[&'static str],
                     dict_mismatch: bool,
                     error: Option<&str>| {
            let mut tokens: Vec<&'static str> = granted.tokens();
            match zstd_mode {
                ClientWsZstdMode::Off => {}
                ClientWsZstdMode::Raw => tokens.push(CLIENT_WS_ZSTD_CAP),
                ClientWsZstdMode::Dict => {
                    tokens.push(CLIENT_WS_ZSTD_CAP);
                    tokens.push(CLIENT_WS_ZSTD_DICT_CAP);
                }
            }
            tokens.extend_from_slice(switches);
            let mut out = json!({
                "type": NEGOTIATED,
                "granted": tokens,
                "creditWindowBytes": CREDIT_WINDOW_BYTES,
                "ackWindow": ACK_WINDOW_FRAMES,
                "maxFrameBytes": MAX_DECODED_BYTES,
            });
            if zstd_mode == ClientWsZstdMode::Dict {
                out["zstdDictHash"] = json!(CLIENT_WS_ZSTD_DICT_SHA256_16);
            }
            if dict_mismatch {
                out["dictMismatch"] = json!(true);
            }
            if let Some(error) = error {
                out["error"] = json!(error);
            }
            if let Some(id) = req_id {
                out["reqId"] = json!(id);
            }
            out
        };
        if let Some(granted) = self.granted {
            return reply(
                granted,
                self.client_ws_zstd,
                &self.switches,
                self.dict_mismatch,
                Some("already_negotiated"),
            );
        }
        let Some(offer) = frame.get("offer").and_then(Value::as_array) else {
            return reply(
                Capabilities::default(),
                ClientWsZstdMode::Off,
                &[],
                false,
                Some("bad_offer"),
            );
        };
        let tokens: Option<Vec<&str>> = offer.iter().map(Value::as_str).collect();
        let Some(tokens) = tokens else {
            return reply(
                Capabilities::default(),
                ClientWsZstdMode::Off,
                &[],
                false,
                Some("bad_offer"),
            );
        };
        match Capabilities::from_tokens(tokens.iter().copied()) {
            Ok(offer_caps) => {
                let granted = capability::negotiate(offer_caps, self.supported);
                let (zstd_mode, dict_mismatch) =
                    negotiate_client_ws_zstd(&tokens, self.client_ws_zstd_supported);
                // Do not grant `terminal_ws.binary/1` alongside SchemaBinary S2 framing.
                let switches: Vec<&'static str> =
                    [TERMINAL_WS_BINARY_CAP, CLIENT_PING_CAP, TERMINAL_SEQ_CAP]
                        .into_iter()
                        .filter(|cap| tokens.contains(cap))
                        .filter(|cap| *cap != TERMINAL_WS_BINARY_CAP || !granted.binary_allowed())
                        .collect();
                let answer = reply(granted, zstd_mode, &switches, dict_mismatch, None);
                self.granted = Some(granted);
                self.client_ws_zstd = zstd_mode;
                self.switches = switches;
                self.dict_mismatch = dict_mismatch;
                answer
            }
            Err(_) => reply(
                Capabilities::default(),
                ClientWsZstdMode::Off,
                &[],
                false,
                Some("bad_offer"),
            ),
        }
    }
}

/// Evaluates `client_ws.zstd/1` + optional `dict:<sha256-16>` independently of SchemaBinary.
/// If a client offers a `dict:` token whose hash does not match our pinned dictionary, falls back
/// cleanly to identity UTF-8 JSON (`ClientWsZstdMode::Off`, `dict_mismatch = true`).
fn negotiate_client_ws_zstd(tokens: &[&str], supported: bool) -> (ClientWsZstdMode, bool) {
    if !supported || !tokens.contains(&CLIENT_WS_ZSTD_CAP) {
        return (ClientWsZstdMode::Off, false);
    }
    let mut saw_dict = false;
    let mut matched_dict = false;
    for &token in tokens {
        if token.starts_with(CLIENT_WS_ZSTD_DICT_PREFIX) {
            saw_dict = true;
            match parse_dict_hash_token(token) {
                Some(hash) if hash == CLIENT_WS_ZSTD_DICT_SHA256_16 => matched_dict = true,
                _ => return (ClientWsZstdMode::Off, true),
            }
        }
    }
    if saw_dict && matched_dict {
        (ClientWsZstdMode::Dict, false)
    } else {
        (ClientWsZstdMode::Raw, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_ping_and_sequence_numbers_only_when_offered() {
        let mut old = ConnTransport::new_with(false, true);
        let reply = old.negotiate(&json!({"type": NEGOTIATE, "offer": [TERMINAL_WS_BINARY_CAP]}));
        assert_eq!(reply["granted"], json!([TERMINAL_WS_BINARY_CAP]));
        assert!(!old.terminal_seq());

        let mut new = ConnTransport::new_with(false, true);
        let offer = [TERMINAL_SEQ_CAP, CLIENT_PING_CAP, TERMINAL_WS_BINARY_CAP];
        let reply = new.negotiate(&json!({"type": NEGOTIATE, "offer": offer}));
        assert_eq!(
            reply["granted"],
            json!([TERMINAL_WS_BINARY_CAP, CLIENT_PING_CAP, TERMINAL_SEQ_CAP])
        );
        assert!(new.terminal_seq() && new.terminal_ws_binary());
    }

    #[test]
    fn grants_binary_only_with_the_credit_window_and_never_quic() {
        let mut t = ConnTransport::new(true);
        let reply = t.negotiate(&json!({"type": NEGOTIATE, "reqId": "n1", "offer": [
            "transport/quic-v1", "codec/schema-binary-v1", "flow/credit-window-v1", "codec/zstd-v1", "x/future"
        ]}));
        assert_eq!(
            reply["granted"],
            json!([
                "codec/schema-binary-v1",
                "flow/credit-window-v1",
                "codec/zstd-v1"
            ])
        );
        assert_eq!(reply["reqId"], "n1");
        assert_eq!(reply["creditWindowBytes"], 262_144);
        assert_eq!(reply["ackWindow"], 4);
        assert!(t.binary() && t.zstd());

        let again = t.negotiate(&json!({"type": NEGOTIATE, "offer": []}));
        assert_eq!(again["error"], "already_negotiated");
        assert!(t.binary(), "the first grant stands");

        let mut codec_only = ConnTransport::new(true);
        let reply =
            codec_only.negotiate(&json!({"type": NEGOTIATE, "offer": ["codec/schema-binary-v1"]}));
        assert_eq!(reply["granted"], json!([]));
        assert!(
            !codec_only.binary(),
            "binary without backpressure is never granted"
        );
    }

    #[test]
    fn malformed_offers_grant_nothing() {
        for bad in [
            json!({"type": NEGOTIATE}),
            json!({"type": NEGOTIATE, "offer": [1]}),
            json!({"type": NEGOTIATE, "offer": vec!["a"; 17]}),
        ] {
            let mut t = ConnTransport::new(true);
            let reply = t.negotiate(&bad);
            assert_eq!(reply["error"], "bad_offer", "{bad}");
            assert_eq!(reply["granted"], json!([]));
            assert!(!t.binary() && t.granted.is_none());
        }
    }

    #[test]
    fn the_switch_off_grants_nothing() {
        assert!(
            !crate::ws::schema_binary_from_env(None),
            "off unless asked for"
        );
        assert!(!crate::ws::schema_binary_from_env(Some("0")));
        for on in ["1", "true", " ON "] {
            assert!(crate::ws::schema_binary_from_env(Some(on)), "{on:?}");
        }
        let mut t = ConnTransport::new(false);
        let reply = t.negotiate(&json!({"type": NEGOTIATE, "offer": ["codec/schema-binary-v1", "flow/credit-window-v1"]}));
        assert_eq!(reply["granted"], json!([]));
        assert!(!t.binary());
    }

    #[test]
    fn client_ws_zstd_negotiates_dict_raw_and_mismatch_fallback_independently() {
        // 1. Dict match works even when SchemaBinary is off (default browser case).
        let mut t = ConnTransport::new_with(false, true);
        let reply = t.negotiate(&json!({
            "type": NEGOTIATE,
            "reqId": "c1",
            "offer": [CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP]
        }));
        assert_eq!(
            reply["granted"],
            json!([CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP])
        );
        assert_eq!(reply["zstdDictHash"], CLIENT_WS_ZSTD_DICT_SHA256_16);
        assert!(reply.get("dictMismatch").is_none());
        assert_eq!(t.client_ws_zstd(), ClientWsZstdMode::Dict);
        assert!(!t.binary());
        // A second negotiate preserves the first grant and reports already_negotiated.
        let again = t.negotiate(&json!({"type": NEGOTIATE, "offer": []}));
        assert_eq!(again["error"], "already_negotiated");
        assert_eq!(
            again["granted"],
            json!([CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP])
        );
        assert_eq!(t.client_ws_zstd(), ClientWsZstdMode::Dict);

        // 2. Dict hash mismatch falls back cleanly to identity UTF-8 JSON (Off).
        let mut mismatch = ConnTransport::new_with(false, true);
        let reply = mismatch.negotiate(&json!({
            "type": NEGOTIATE,
            "offer": [CLIENT_WS_ZSTD_CAP, "dict:0000000000000000"]
        }));
        assert_eq!(reply["granted"], json!([]));
        assert_eq!(reply["dictMismatch"], json!(true));
        assert_eq!(mismatch.client_ws_zstd(), ClientWsZstdMode::Off);

        // 3. Raw mode without a dict token grants client_ws.zstd/1 only.
        let mut raw = ConnTransport::new_with(false, true);
        let reply = raw.negotiate(&json!({
            "type": NEGOTIATE,
            "offer": [CLIENT_WS_ZSTD_CAP]
        }));
        assert_eq!(reply["granted"], json!([CLIENT_WS_ZSTD_CAP]));
        assert_eq!(raw.client_ws_zstd(), ClientWsZstdMode::Raw);

        // 4. Coexists with SchemaBinary when both are enabled and offered.
        let mut both = ConnTransport::new_with(true, true);
        let reply = both.negotiate(&json!({
            "type": NEGOTIATE,
            "offer": [
                "codec/schema-binary-v1",
                "flow/credit-window-v1",
                "codec/zstd-v1",
                CLIENT_WS_ZSTD_CAP,
                CLIENT_WS_ZSTD_DICT_CAP,
            ]
        }));
        assert!(both.binary() && both.zstd());
        assert_eq!(both.client_ws_zstd(), ClientWsZstdMode::Dict);
        assert_eq!(
            reply["granted"],
            json!([
                "codec/schema-binary-v1",
                "flow/credit-window-v1",
                "codec/zstd-v1",
                CLIENT_WS_ZSTD_CAP,
                CLIENT_WS_ZSTD_DICT_CAP,
            ])
        );

        // 5. Env switch off grants nothing.
        assert!(crate::ws::client_ws_zstd_from_env(None));
        assert!(!crate::ws::client_ws_zstd_from_env(Some("0")));
        let mut disabled = ConnTransport::new_with(false, false);
        let reply = disabled.negotiate(&json!({
            "type": NEGOTIATE,
            "offer": [CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP]
        }));
        assert_eq!(reply["granted"], json!([]));
        assert_eq!(disabled.client_ws_zstd(), ClientWsZstdMode::Off);
    }
}
