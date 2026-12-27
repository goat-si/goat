//! UniFFI exports of the Bots tab: the laid out roster, pin changes and shared rooms. Same versioned JSON envelopes as
//! the rest of `BotSessionStoreHandle`; the payload types are in `goat2_client_core::domains::bot_session`.

use goat2_client_core::domains::bot_session::{BotRoomsRequest, BotRosterViewRequest};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::bot_session::{
    BotSessionStoreHandle, FfiBotSessionEnvelope, FfiBotSessionError, default_schema_version,
    encode_envelope, validate_schema_version,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VersionedRequest<T> {
    #[serde(default = "default_schema_version")]
    schema_version: i32,
    #[serde(flatten)]
    request: T,
}

pub(super) fn decode_request<T: DeserializeOwned>(
    request_json: &str,
) -> Result<T, FfiBotSessionError> {
    let decoded: VersionedRequest<T> =
        serde_json::from_str(request_json).map_err(|error| FfiBotSessionError::InvalidJson {
            reason: error.to_string(),
        })?;
    validate_schema_version(decoded.schema_version)?;
    Ok(decoded.request)
}

#[uniffi::export]
impl BotSessionStoreHandle {
    /// The roster with its pinned, listed, folded and hidden sections and the badge totals. `request_json` is a
    /// `BotRosterViewRequest` with `schemaVersion`; the payload is a `BotRosterView`.
    pub fn project_roster_view(
        &self,
        request_json: String,
        now_ms: i64,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let request: BotRosterViewRequest = decode_request(&request_json)?;
        let state = self.lock_state()?;
        encode_envelope(&state.project_roster_view(&request, now_ms))
    }

    /// The pins to save after the person pins (`pinned`) or unpins the bot with this roster `key`. `request_json` is
    /// the request of the roster on screen; the payload is a `BotPinChange`.
    pub fn change_roster_pin(
        &self,
        request_json: String,
        key: String,
        pinned: bool,
        now_ms: i64,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let request: BotRosterViewRequest = decode_request(&request_json)?;
        let state = self.lock_state()?;
        encode_envelope(&state.change_roster_pin(&request, &key, pinned, now_ms))
    }

    /// The boards two or more different bots share. `request_json` is a `BotRoomsRequest` with `schemaVersion`; the
    /// payload is a `BotRoomsSnapshot`.
    pub fn list_bot_rooms(
        &self,
        request_json: String,
        now_ms: i64,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let request: BotRoomsRequest = decode_request(&request_json)?;
        let state = self.lock_state()?;
        encode_envelope(&state.list_bot_rooms(&request, now_ms))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn store() -> std::sync::Arc<BotSessionStoreHandle> {
        let handle = BotSessionStoreHandle::new();
        let host = json!({ "schemaVersion": 1, "environmentId": "mac", "machineLabel": "Mac", "isOnline": true });
        handle.set_host_state_json(host.to_string()).expect("host");
        for (id, role, color) in [("goat", "main", "zinc"), ("ada", "member", "wheat")] {
            let frame = json!({ "type": "bot_changed", "bot": {
                "botId": id, "name": id, "role": role, "sessionThreadId": format!("thr-{id}"),
                "face": { "shape": "cat", "color": color, "goat": false },
            } });
            handle
                .ingest_host_frame_json("mac".into(), frame.to_string(), NOW)
                .expect("bot");
        }
        handle
    }

    fn payload(answer: Result<FfiBotSessionEnvelope, FfiBotSessionError>) -> Value {
        serde_json::from_str(&answer.expect("answer").payload_json).expect("json")
    }

    #[test]
    fn roster_view_pins_and_rooms_cross_the_ffi_as_versioned_json() {
        let handle = store();
        let request = json!({ "pinnedKeys": [] }).to_string();
        let view = payload(handle.project_roster_view(request.clone(), NOW));
        assert_eq!(
            view["roster"]["machines"],
            json!({ "online": 1, "total": 1 })
        );
        assert_eq!(view["roster"]["entries"][1]["color"]["hex"], "#D6A23F");
        assert_eq!(view["sections"]["pinnedKeys"], json!(["goat"]));
        assert_eq!(view["sections"]["unpinnedKeys"], json!(["ada"]));

        let change = payload(handle.change_roster_pin(request, "ada".into(), true, NOW));
        assert_eq!(
            change,
            json!({ "schemaVersion": 1, "changed": true, "pinnedKeys": ["ada"] })
        );

        let member = |thread: &str, origin: &str, seq: i64| {
            json!({ "memberId": format!("bmb-{thread}"), "threadKey": thread, "origin": origin, "membershipGeneration": 1,
                "joinedAtSeq": seq, "active": true, "lastReadSeq": 0, "trustPartition": "personal" })
        };
        let rooms = payload(handle.list_bot_rooms(
            json!({ "schemaVersion": 1, "boards": [{
                "environmentId": "mac", "boardId": "brd_1", "ownerThreadId": "thr-ada", "highWater": 7, "readSeq": 5,
                "members": [member("thr-goat", "explicit_join", 2), member("thr-ada", "owner", 1)],
            }] })
            .to_string(),
            NOW,
        ));
        assert_eq!(rooms["rooms"][0]["title"], "ada, goat");
        assert_eq!(rooms["rooms"][0]["unreadCount"], 2);
        assert_eq!(rooms["rooms"][0]["faces"][0]["color"]["paletteId"], "wheat");
    }

    #[test]
    fn bad_requests_are_refused() {
        let handle = store();
        assert!(matches!(
            handle.project_roster_view("{\"schemaVersion\":9}".into(), NOW),
            Err(FfiBotSessionError::UnsupportedSchemaVersion { version: 9 })
        ));
        assert!(matches!(
            handle.list_bot_rooms("{\"schemaVersion\":1}".into(), NOW),
            Err(FfiBotSessionError::InvalidJson { .. })
        ));
    }
}
