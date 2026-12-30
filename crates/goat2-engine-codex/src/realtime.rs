//! WebRTC V3 bridge over app-server JSON-RPC stdio. Codex owns authentication. GOAT receives SDP
//! answers and realtime notifications without handling consumer OAuth tokens.

mod bridge;
pub(crate) mod items;
mod protocol;
mod turns;

use crate::protocol::methods;
use crate::protocol::server::Notification;

pub use bridge::{
    CodexRealtimeBridge, CodexRealtimeError, CodexRealtimeHandshake, CodexRealtimeStartRequest,
    clamp_initial_items, is_sideband_unavailable, locked_down_ephemeral_thread_params,
    realtime_launch,
};
pub(crate) use protocol::parse_realtime_notification;
pub use protocol::{
    ConversationTextRole, DEFAULT_SDP_HANDSHAKE_TIMEOUT, MAX_REALTIME_INITIAL_ESTIMATED_TOKENS,
    MAX_REALTIME_INITIAL_ITEMS, RealtimeConversationVersion, RealtimeNotification,
    RealtimeOutputModality, RealtimeVoicesList, ThreadRealtimeAppendAudioParams,
    ThreadRealtimeAppendTextParams, ThreadRealtimeAudioChunk, ThreadRealtimeInitialItem,
    ThreadRealtimeListVoicesParams, ThreadRealtimeListVoicesResponse, ThreadRealtimeStartParams,
    ThreadRealtimeStartTransport, ThreadRealtimeStopParams,
};
pub use turns::{DelegatedTurn, TurnFault};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{Connection, TransportConfig};
    use serde_json::{Value, json};
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    #[test]
    fn wire_params_match_pinned_codex_schema() {
        let start = ThreadRealtimeStartParams {
            thread_id: "thr_1".into(),
            output_modality: RealtimeOutputModality::Audio,
            version: Some(RealtimeConversationVersion::V3),
            transport: Some(ThreadRealtimeStartTransport::Webrtc {
                sdp: "v=0\r\n".into(),
            }),
            voice: Some("marin".into()),
            model: None,
            prompt: None,
            realtime_session_id: None,
            voice_session_id: Some("vs_1".into()),
            initial_items: None,
            backend_reasoning_status: None,
            include_startup_context: Some(true),
        };
        let val = serde_json::to_value(&start).expect("serialize");
        assert_eq!(val["version"], "v3");
        assert_eq!(val["outputModality"], "audio");
        assert_eq!(val["transport"]["type"], "webrtc");
        assert_eq!(val["transport"]["sdp"], "v=0\r\n");
        // Non-nullable boolean must be omitted when None, never serialized as null.
        assert!(val.get("backendReasoningStatus").is_none());

        // listVoices MUST serialize as `{}` so protocol::with_params includes `"params": {}`.
        let list_params =
            serde_json::to_value(ThreadRealtimeListVoicesParams {}).expect("serialize");
        assert_eq!(list_params, json!({}));

        // Unknown future voices and omitted v3 array must decode cleanly.
        let decoded: ThreadRealtimeListVoicesResponse = serde_json::from_value(json!({
            "voices": {
                "defaultV1": "alloy",
                "defaultV2": "marin",
                "v1": ["alloy"],
                "v2": ["marin", "future_voice_2027"]
            }
        }))
        .expect("decode");
        assert!(decoded.voices.v3.is_empty());
        assert!(decoded.voices.v2.iter().any(|v| v == "future_voice_2027"));
    }

    #[test]
    fn clamp_initial_items_enforces_codex_v3_limits() {
        let items: Vec<_> = (0..200)
            .map(|i| ThreadRealtimeInitialItem {
                role: ConversationTextRole::User,
                text: format!("item {i}"),
            })
            .collect();
        let clamped = clamp_initial_items(items);
        assert_eq!(clamped.len(), MAX_REALTIME_INITIAL_ITEMS);

        let huge = vec![ThreadRealtimeInitialItem {
            role: ConversationTextRole::User,
            text: "a".repeat(MAX_REALTIME_INITIAL_ESTIMATED_TOKENS * 4 + 100),
        }];
        assert!(clamp_initial_items(huge).is_empty());
    }

    #[tokio::test]
    async fn bot_live_webrtc_v3_handshake_handles_early_sdp_and_declines_approvals() {
        let (client_to_server, server_read) = tokio::io::duplex(64 * 1024);
        let (server_write, server_to_client) = tokio::io::duplex(64 * 1024);
        let (conn, inbound) = Connection::start_with(
            client_to_server,
            server_to_client,
            None,
            TransportConfig::default(),
        );

        let server = tokio::spawn(async move {
            let mut reader = BufReader::new(server_read).lines();
            let mut writer = server_write;
            let mut saw_list_voices_empty_object = false;
            let mut saw_bot_lockdown = false;
            let mut saw_declined_approval = false;

            while let Ok(Some(line)) = reader.next_line().await {
                let frame: Value = serde_json::from_str(&line).expect("json");
                let method = frame.get("method").and_then(Value::as_str).unwrap_or("");
                let id = frame.get("id").cloned();

                match method {
                    "initialize" => {
                        assert_eq!(frame["params"]["capabilities"]["experimentalApi"], true);
                        let resp = json!({ "id": id, "result": { "userAgent": "codex-test" } });
                        writer
                            .write_all(format!("{resp}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "initialized" => {}
                    "thread/start" => {
                        assert_eq!(frame["params"]["ephemeral"], true);
                        assert_eq!(frame["params"]["sandbox"], "read-only");
                        assert_eq!(frame["params"]["approvalPolicy"], "untrusted");
                        assert_eq!(frame["params"]["config"]["features"]["shell_tool"], false);
                        assert_eq!(frame["params"]["config"]["features"]["unified_exec"], false);
                        saw_bot_lockdown = true;
                        let resp = json!({ "id": id, "result": { "thread": { "id": "codex_thr_bot_1" } } });
                        writer
                            .write_all(format!("{resp}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "thread/realtime/listVoices" => {
                        assert_eq!(frame.get("params"), Some(&json!({})));
                        saw_list_voices_empty_object = true;
                        let resp = json!({
                            "id": id,
                            "result": {
                                "voices": {
                                    "defaultV1": "alloy",
                                    "defaultV2": "marin",
                                    "v1": ["alloy"],
                                    "v2": ["marin"],
                                    "v3": ["marin", "cedar"]
                                }
                            }
                        });
                        writer
                            .write_all(format!("{resp}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "thread/realtime/start" => {
                        assert_eq!(frame["params"]["version"], "v3");
                        assert_eq!(frame["params"]["transport"]["type"], "webrtc");
                        assert_eq!(frame["params"]["outputModality"], "audio");
                        let approval = json!({
                            "id": 999,
                            "method": "item/commandExecution/requestApproval",
                            "params": {
                                "threadId": "codex_thr_bot_1",
                                "turnId": "t1",
                                "itemId": "i1",
                                "command": "rm -rf /"
                            }
                        });
                        writer
                            .write_all(format!("{approval}\n").as_bytes())
                            .await
                            .unwrap();
                        let started = json!({
                            "method": "thread/realtime/started",
                            "params": {
                                "threadId": "codex_thr_bot_1",
                                "realtimeSessionId": "rt_sess_42",
                                "version": "v3"
                            }
                        });
                        let sdp = json!({
                            "method": "thread/realtime/sdp",
                            "params": {
                                "threadId": "codex_thr_bot_1",
                                "sdp": "v=0\r\na=answer-v3\r\n"
                            }
                        });
                        let resp = json!({ "id": id, "result": {} });
                        for msg in [started, sdp, resp] {
                            writer
                                .write_all(format!("{msg}\n").as_bytes())
                                .await
                                .unwrap();
                        }
                    }
                    "thread/realtime/stop" => {
                        let resp = json!({ "id": id, "result": {} });
                        writer
                            .write_all(format!("{resp}\n").as_bytes())
                            .await
                            .unwrap();
                        break;
                    }
                    "" if id == Some(json!(999)) => {
                        assert_eq!(frame["result"]["decision"], "decline");
                        saw_declined_approval = true;
                    }
                    _ => {}
                }
            }
            (
                saw_list_voices_empty_object,
                saw_bot_lockdown,
                saw_declined_approval,
            )
        });

        let handshake = CodexRealtimeBridge::start_on_connection(
            conn,
            inbound,
            CodexRealtimeStartRequest {
                sdp_offer: "v=0\r\na=offer\r\n".into(),
                voice: Some("marin".into()),
                model: None,
                prompt: None,
                voice_session_id: "vs_bot_1".into(),
                initial_items: Vec::new(),
                client_version: "0.0.0-test".into(),
                sdp_timeout: Duration::from_secs(5),
            },
        )
        .await
        .expect("handshake");

        assert_eq!(handshake.codex_thread_id, "codex_thr_bot_1");
        assert_eq!(handshake.realtime_session_id.as_deref(), Some("rt_sess_42"));
        assert_eq!(handshake.sdp_answer, "v=0\r\na=answer-v3\r\n");
        assert_eq!(handshake.voices, vec!["marin", "cedar"]);

        handshake.bridge.stop().await;
        let (saw_list, saw_lockdown, saw_declined) = server.await.expect("server");
        assert!(saw_list);
        assert!(saw_lockdown);
        assert!(saw_declined);
    }

    #[tokio::test]
    async fn thread_live_context_opens_a_locked_down_thread_and_forwards_initial_items() {
        let (client_to_server, server_read) = tokio::io::duplex(64 * 1024);
        let (server_write, server_to_client) = tokio::io::duplex(64 * 1024);
        let (conn, inbound) = Connection::start_with(
            client_to_server,
            server_to_client,
            None,
            TransportConfig::default(),
        );

        let server = tokio::spawn(async move {
            let mut reader = BufReader::new(server_read).lines();
            let mut writer = server_write;
            while let Ok(Some(line)) = reader.next_line().await {
                let frame: Value = serde_json::from_str(&line).expect("json");
                let method = frame.get("method").and_then(Value::as_str).unwrap_or("");
                let id = frame.get("id").cloned();
                match method {
                    "initialize" => {
                        let resp = json!({ "id": id, "result": {} });
                        writer
                            .write_all(format!("{resp}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "thread/start" => {
                        assert_eq!(frame["params"]["ephemeral"], true);
                        let resp = json!({ "id": id, "result": { "thread": { "id": "codex_sidecar_1" } } });
                        writer
                            .write_all(format!("{resp}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "thread/realtime/listVoices" => {
                        let resp = json!({ "id": id, "result": { "voices": { "v1": [], "v2": [], "v3": ["cedar"] } } });
                        writer
                            .write_all(format!("{resp}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "thread/realtime/start" => {
                        assert_eq!(frame["params"]["threadId"], "codex_sidecar_1");
                        assert_eq!(
                            frame["params"]["initialItems"][0]["text"],
                            "Context from busy coding thread"
                        );
                        let resp = json!({ "id": id, "result": {} });
                        let sdp = json!({
                            "method": "thread/realtime/sdp",
                            "params": { "threadId": "codex_sidecar_1", "sdp": "v=0\r\na=sidecar\r\n" }
                        });
                        writer
                            .write_all(format!("{resp}\n{sdp}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                    "thread/realtime/stop" => {
                        let resp = json!({ "id": id, "result": {} });
                        writer
                            .write_all(format!("{resp}\n").as_bytes())
                            .await
                            .unwrap();
                        break;
                    }
                    _ => {}
                }
            }
        });

        let handshake = CodexRealtimeBridge::start_on_connection(
            conn,
            inbound,
            CodexRealtimeStartRequest {
                sdp_offer: "v=0\r\na=offer\r\n".into(),
                voice: Some("cedar".into()),
                model: None,
                prompt: None,
                voice_session_id: "vs_thread_1".into(),
                initial_items: vec![ThreadRealtimeInitialItem {
                    role: ConversationTextRole::User,
                    text: "Context from busy coding thread".into(),
                }],
                client_version: "0.0.0-test".into(),
                sdp_timeout: Duration::from_secs(5),
            },
        )
        .await
        .expect("sidecar handshake");

        assert_eq!(handshake.codex_thread_id, "codex_sidecar_1");
        assert_eq!(handshake.sdp_answer, "v=0\r\na=sidecar\r\n");
        handshake.bridge.stop().await;
        server.await.expect("server");
    }
}
