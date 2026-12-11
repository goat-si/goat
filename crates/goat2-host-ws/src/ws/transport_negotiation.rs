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

use goat2_mobile_transport::capability::{self, Capabilities};
use goat2_mobile_transport::flow::{
    ACK_WINDOW_FRAMES, AckTracker, CREDIT_WINDOW_BYTES, CreditWindow,
};
use goat2_mobile_transport::frame::MAX_DECODED_BYTES;
use serde_json::{Value, json};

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
    /// What this connection may grant: [HOST_SUPPORTED], or nothing while the switch is off.
    supported: Capabilities,
    pub(super) granted: Option<Capabilities>,
    /// S2 frames this host sent and the client has not acknowledged.
    pub(super) vt_out: CreditWindow,
    /// S2 frames the client sent, for this host's acknowledgements.
    pub(super) vt_in: AckTracker,
}

impl ConnTransport {
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            supported: if enabled {
                HOST_SUPPORTED
            } else {
                Capabilities::default()
            },
            ..Self::default()
        }
    }

    /// Binary frames are allowed on this connection.
    pub(super) fn binary(&self) -> bool {
        self.granted.is_some_and(|g| g.binary_allowed())
    }

    pub(super) fn zstd(&self) -> bool {
        self.binary() && self.granted.is_some_and(|g| g.zstd)
    }

    /// Answers a `transport_negotiate` frame. The first valid offer decides for the life of the
    /// connection; a later one gets the same grant back with an error, and a malformed one grants
    /// nothing (the client may send a valid one).
    pub(super) fn negotiate(&mut self, frame: &Value) -> Value {
        let req_id = frame
            .get("reqId")
            .and_then(Value::as_str)
            .filter(|id| id.len() <= 128);
        let reply = |granted: Capabilities, error: Option<&str>| {
            let mut out = json!({
                "type": NEGOTIATED,
                "granted": granted.tokens(),
                "creditWindowBytes": CREDIT_WINDOW_BYTES,
                "ackWindow": ACK_WINDOW_FRAMES,
                "maxFrameBytes": MAX_DECODED_BYTES,
            });
            if let Some(error) = error {
                out["error"] = json!(error);
            }
            if let Some(id) = req_id {
                out["reqId"] = json!(id);
            }
            out
        };
        if let Some(granted) = self.granted {
            return reply(granted, Some("already_negotiated"));
        }
        let Some(offer) = frame.get("offer").and_then(Value::as_array) else {
            return reply(Capabilities::default(), Some("bad_offer"));
        };
        let tokens: Option<Vec<&str>> = offer.iter().map(Value::as_str).collect();
        let Some(tokens) = tokens else {
            return reply(Capabilities::default(), Some("bad_offer"));
        };
        match Capabilities::from_tokens(tokens) {
            Ok(offer) => {
                let granted = capability::negotiate(offer, self.supported);
                self.granted = Some(granted);
                reply(granted, None)
            }
            Err(_) => reply(Capabilities::default(), Some("bad_offer")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
