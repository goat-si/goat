//! UniFFI exports of bot-to-bot conversations: the cards of a chat and the requests in the panel. Same versioned JSON
//! envelopes as the rest of \x60BotSessionStoreHandle\x60; the payload types are in \x60goat2_client_core::domains::bot_session\x60.

use goat2_client_core::domains::bot_session::{
    BotExchangeCardsInput, BotExchangeRowsInput, announces_bot_exchange,
    project_bot_exchange_cards, project_bot_exchange_rows,
};

use super::bot_roster::decode_request;
use super::bot_session::{
    BotSessionStoreHandle, FfiBotSessionEnvelope, FfiBotSessionError, encode_envelope,
};

#[uniffi::export]
impl BotSessionStoreHandle {
    /// The cards of a chat in the order they stand in it. \x60request_json\x60 is a \x60BotExchangeCardsInput\x60 with
    /// \x60schemaVersion\x60; the payload is a list of \x60BotExchangeCard\x60.
    pub fn project_bot_exchange_cards(
        &self,
        request_json: String,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let request: BotExchangeCardsInput = decode_request(&request_json)?;
        encode_envelope(&project_bot_exchange_cards(&request))
    }

    /// The requests of one conversation, the oldest first. \x60request_json\x60 is a \x60BotExchangeRowsInput\x60 with
    /// \x60schemaVersion\x60; the payload is a list of \x60BotExchangeRow\x60.
    pub fn project_bot_exchange_rows(
        &self,
        request_json: String,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let request: BotExchangeRowsInput = decode_request(&request_json)?;
        encode_envelope(&project_bot_exchange_rows(&request))
    }

    /// Whether a screen reader says the new state aloud. \x60shown\x60 is the state before it.
    pub fn announces_bot_exchange(&self, shown: Option<String>, state: String) -> bool {
        announces_bot_exchange(shown.as_deref(), &state)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn a_card_crosses_the_boundary_and_a_newer_schema_is_refused() {
        let handle = BotSessionStoreHandle::new();
        let goat = json!({ "botId": "goat", "name": "GOAT", "threadId": "thr-goat" });
        let scout = json!({ "botId": "scout", "name": "Scout", "threadId": "thr-scout" });
        let leg = json!({ "legId": "l", "hop": 1, "from": goat, "to": scout, "purpose": "handoff", "subject": "look it up", "state": "working", "createdAtMs": 1, "updatedAtMs": 1 });
        let exchange = json!({ "exchangeId": "x", "revision": 1, "origin": goat, "participants": [goat, scout], "participantCount": 2, "state": "active", "hop": 1, "maxHops": 4, "legCount": 1, "latestLeg": leg, "actions": ["stop"], "updatedAtMs": 1 });
        let request = json!({ "schemaVersion": 1, "machineId": "mac", "lines": [{ "seq": 3, "exchange": exchange }] });
        let envelope = (handle.project_bot_exchange_cards(request.to_string())).expect("cards");
        let cards: Value = serde_json::from_str(&envelope.payload_json).expect("payload");
        assert_eq!(cards[0]["key"], "mac::x");
        assert_eq!(cards[0]["buttons"][0]["action"], "stop");
        let rows = json!({ "schemaVersion": 1, "legs": [leg], "maxHops": 4 });
        let envelope = (handle.project_bot_exchange_rows(rows.to_string())).expect("rows");
        let rows: Value = serde_json::from_str(&envelope.payload_json).expect("payload");
        assert_eq!(rows[0]["tone"], "running");
        assert!(handle.announces_bot_exchange(Some("active".into()), "completed".into()));
        let newer = json!({ "schemaVersion": 99, "machineId": "mac" });
        assert!(
            handle
                .project_bot_exchange_cards(newer.to_string())
                .is_err()
        );
    }
}
