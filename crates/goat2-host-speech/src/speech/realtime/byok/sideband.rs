//! Attach to the host-created WebRTC call before returning its SDP answer.
//! The multipart session accepts instructions, not conversation history.
//! <https://developers.openai.com/api/docs/guides/realtime-server-controls/>
use super::{ByokRealtimeError, ThreadRealtimeInitialItem, ValidatedByokApiKey};
use crate::speech::realtime::{ConversationTextRole, gemini};
use futures_util::{SinkExt, StreamExt};
use reqwest::header::HeaderValue;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::client::generate_key,
        protocol::{Role, WebSocketConfig},
    },
};

fn call_id(location: &str) -> Option<&str> {
    // Only extract the ID. Never follow a URL supplied by a response header.
    let path = location
        .strip_prefix("https://api.openai.com")
        .unwrap_or(location);
    let id = path.strip_prefix("/v1/realtime/calls/")?;
    (id.starts_with("rtc_")
        && (5..=256).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
    .then_some(id)
}

pub(super) async fn seed(
    key: &ValidatedByokApiKey,
    location: Option<&HeaderValue>,
    items: &[ThreadRealtimeInitialItem],
) -> Result<(), ByokRealtimeError> {
    let id = location
        .and_then(|v| v.to_str().ok())
        .and_then(call_id)
        .ok_or_else(|| ByokRealtimeError::InvalidResponse("missing realtime call ID".into()))?;
    let result = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let nonce = generate_key();
        // As for Gemini, keep the credential out of tungstenite handshake traces.
        let client = reqwest::Client::builder()
            .https_only(true)
            .http1_only()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .ok()?;
        let reply = client
            .get("https://api.openai.com/v1/realtime")
            .query(&[("call_id", id)])
            .bearer_auth(key.expose())
            .header("connection", "Upgrade")
            .header("upgrade", "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", &nonce)
            .send()
            .await
            .ok()?;
        if !gemini::valid_upgrade(reply.status(), reply.headers(), &nonce) {
            return None;
        }
        let io = reply.upgrade().await.ok()?;
        let limit = goat2_contracts::LIVE_V2_SERVER_MAX_BYTES;
        let config = WebSocketConfig::default()
            .max_message_size(Some(limit))
            .max_frame_size(Some(limit));
        let socket = WebSocketStream::from_raw_socket(io, Role::Client, Some(config)).await;
        send_history(socket, items).await
    })
    .await;
    match result {
        Ok(Some(())) => Ok(()),
        _ => Err(ByokRealtimeError::Transport(
            "could not seed realtime history".into(),
        )),
    }
}

async fn send_history<S: AsyncRead + AsyncWrite + Unpin>(
    mut socket: WebSocketStream<S>,
    items: &[ThreadRealtimeInitialItem],
) -> Option<()> {
    let mut pending = std::collections::HashSet::new();
    for item in items {
        let (role, kind) = match item.role {
            ConversationTextRole::User => ("user", "input_text"),
            ConversationTextRole::Assistant => ("assistant", "output_text"),
            ConversationTextRole::Developer => return None,
        };
        let id = uuid::Uuid::new_v4().simple().to_string();
        let frame = json!({"type":"conversation.item.create","item":{
            "id":id,"type":"message","role":role,"content":[{"type":kind,"text":item.text}]
        }});
        pending.insert(id);
        socket.send(Message::text(frame.to_string())).await.ok()?;
    }
    // A successful write alone does not establish that the conversation accepted the turns.
    while !pending.is_empty() {
        match socket.next().await?.ok()? {
            Message::Text(text) => {
                let event: Value = serde_json::from_str(&text).ok()?;
                match event["type"].as_str()? {
                    "error" => return None,
                    "conversation.item.added"
                    | "conversation.item.created"
                    | "conversation.item.done" => {
                        pending.remove(event["item"]["id"].as_str()?);
                    }
                    _ => {}
                }
            }
            Message::Ping(_) | Message::Pong(_) => {}
            _ => return None,
        }
    }
    socket.close(None).await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_call_ids_from_the_official_location_are_accepted() {
        assert_eq!(call_id("/v1/realtime/calls/rtc_123"), Some("rtc_123"));
        for value in [
            "https://example.org/v1/realtime/calls/rtc_1",
            "/v1/realtime/calls/rtc_1?x=y",
            "/v1/realtime/calls/rtc_",
        ] {
            assert_eq!(call_id(value), None);
        }
    }

    #[tokio::test]
    async fn seed_uses_message_roles_and_requires_acknowledgement() {
        for reject in [false, true] {
            let (a, b) = tokio::io::duplex(8192);
            let socket = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
            let mut peer = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
            let items = [ConversationTextRole::User, ConversationTextRole::Assistant].map(|role| {
                ThreadRealtimeInitialItem {
                    role,
                    text: "framed history".into(),
                }
            });
            let provider = async {
                for (role, kind) in [("user", "input_text"), ("assistant", "output_text")] {
                    let frame: Value =
                        serde_json::from_slice(&peer.next().await.unwrap().unwrap().into_data())
                            .unwrap();
                    assert_eq!(frame["type"], "conversation.item.create");
                    let item = &frame["item"];
                    assert_eq!(item["role"], role);
                    assert_eq!(
                        item["content"][0],
                        json!({"type":kind,"text":"framed history"})
                    );
                    let event = if reject && role == "assistant" {
                        json!({"type":"error"})
                    } else {
                        json!({"type":"conversation.item.added","item":{"id":item["id"]}})
                    };
                    peer.send(Message::text(event.to_string())).await.unwrap();
                }
            };
            let (sent, ()) = tokio::join!(send_history(socket, &items), provider);
            assert_eq!(sent.is_some(), !reject);
        }
    }
}
