//! Grok (xAI) Realtime Voice Agent WebSocket adapter (`wss://api.x.ai/v1/realtime`).
//!
//! Uses a manual `reqwest` HTTP/1.1 Upgrade with `Authorization: Bearer <XAI_API_KEY>`
//! marked `sensitive` (so `tungstenite` never traces the key) and emits the same
//! `gemini::Event` / `gemini::Command` stream consumed by Live v2's `Call` actor.

use std::path::Path;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    LIVE_V2_SERVER_MAX_BYTES, LiveV2Code as Code, LiveV2Id, LiveV2Input, LiveV2Offer,
    LiveV2Op as Op, LiveV2Role as Role, LiveV2Start, LiveVoiceByokProvider,
};
use reqwest::{Client, header::HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::client::generate_key,
        protocol::{Role as SocketRole, WebSocketConfig},
    },
};

use super::auth_guard::{ValidatedByokApiKey, auth_header_for_key};
use super::byok_vault::{DEFAULT_XAI_VOICE_ID, resolve_byok_api_key};
use super::gemini::{Command, Event, valid_upgrade};
use super::{ConversationTextRole, ThreadRealtimeInitialItem};

pub const XAI_REALTIME_ENDPOINT: &str = "wss://api.x.ai/v1/realtime";
const SETUP_TIMEOUT: Duration = Duration::from_secs(20);
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
const WORK_TOOL_NAME: &str = "request_work";

type Result<T> = std::result::Result<T, Code>;

pub(super) struct GrokRealtime<S = reqwest::Upgraded> {
    socket: WebSocketStream<S>,
    tools: bool,
}

pub(super) fn available(data_dir: &Path) -> bool {
    resolve_byok_api_key(data_dir, LiveVoiceByokProvider::Xai).is_ok()
}

pub(crate) fn valid_voice(voice: &str) -> bool {
    matches!(
        voice.to_ascii_lowercase().as_str(),
        "eve" | "ara" | "rex" | "sal" | "leo"
    )
}

pub(crate) fn session_update_payload(
    req: &LiveV2Start,
    tools: bool,
    saved_voice: Option<&str>,
) -> Result<Value> {
    if !matches!(&req.media, LiveV2Offer::XaiPcm { sample_rate_hz, .. } if sample_rate_hz.get() == 16000 || sample_rate_hz.get() == 24000)
    {
        return Err(Code::InvalidFrame);
    }
    let sample_rate_hz = match &req.media {
        LiveV2Offer::XaiPcm { sample_rate_hz, .. } => sample_rate_hz.get(),
        _ => return Err(Code::InvalidFrame),
    };
    let voice = match &req.voice {
        Some(v) => {
            let candidate = v.as_str().trim();
            if candidate.len() > 64
                || !candidate
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                return Err(Code::InvalidFrame);
            }
            if valid_voice(candidate) {
                candidate.to_ascii_lowercase()
            } else if super::DEFAULT_REALTIME_VOICES.contains(&candidate) {
                saved_voice
                    .map(str::trim)
                    .filter(|s| valid_voice(s))
                    .unwrap_or(DEFAULT_XAI_VOICE_ID)
                    .to_ascii_lowercase()
            } else {
                return Err(Code::InvalidFrame);
            }
        }
        None => saved_voice
            .map(str::trim)
            .filter(|s| valid_voice(s))
            .unwrap_or(DEFAULT_XAI_VOICE_ID)
            .to_ascii_lowercase(),
    };
    let mut session = json!({
        "voice": voice,
        "instructions": super::COORDINATOR_CONTEXT_PROMPT,
        "turn_detection": { "type": "server_vad" },
        "audio": {
            "input": { "format": { "type": "audio/pcm", "rate": sample_rate_hz } },
            "output": { "format": { "type": "audio/pcm", "rate": 24000 } }
        }
    });
    if tools {
        session["tools"] = json!([{
            "type": "function",
            "name": WORK_TOOL_NAME,
            "description": "Propose work in the current scope. Only host results establish what happened.",
            "parameters": {
                "type": "object",
                "properties": { "goal": { "type": "string" } },
                "required": ["goal"]
            }
        }]);
    }
    Ok(json!({
        "type": "session.update",
        "session": session
    }))
}

pub(crate) fn upgrade_request(
    client: &Client,
    auth_value: HeaderValue,
    nonce: &str,
) -> Result<reqwest::Request> {
    let mut url = reqwest::Url::parse(XAI_REALTIME_ENDPOINT).map_err(|_| Code::StartFailed)?;
    url.set_scheme("https").map_err(|_| Code::StartFailed)?;
    client
        .get(url)
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-key", nonce)
        .header("sec-websocket-version", "13")
        .header(reqwest::header::AUTHORIZATION, auth_value)
        .build()
        .map_err(|_| Code::StartFailed)
}

pub(super) async fn connect(
    data_dir: &Path,
    saved_voice: Option<&str>,
    req: &LiveV2Start,
    tools: bool,
    items: &[ThreadRealtimeInitialItem],
) -> Result<GrokRealtime> {
    let key: ValidatedByokApiKey = resolve_byok_api_key(data_dir, LiveVoiceByokProvider::Xai)
        .map_err(|_| Code::TransportUnavailable)?;
    let (_, auth_value) = auth_header_for_key(&key).map_err(|_| Code::StartFailed)?;
    let setup = session_update_payload(req, tools, saved_voice)?;
    timeout(SETUP_TIMEOUT, async {
        let client = Client::builder()
            .https_only(true)
            .http1_only()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| Code::StartFailed)?;
        let nonce = generate_key();
        let request = upgrade_request(&client, auth_value, &nonce)?;
        let reply = client
            .execute(request)
            .await
            .map_err(|_| Code::StartFailed)?;
        if !valid_upgrade(reply.status(), reply.headers(), &nonce) {
            return Err(Code::ProviderError);
        }
        let io = reply.upgrade().await.map_err(|_| Code::StartFailed)?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(LIVE_V2_SERVER_MAX_BYTES))
            .max_frame_size(Some(LIVE_V2_SERVER_MAX_BYTES))
            .max_write_buffer_size(2 * LIVE_V2_SERVER_MAX_BYTES);
        let mut socket =
            WebSocketStream::from_raw_socket(io, SocketRole::Client, Some(config)).await;
        socket
            .send(Message::text(setup.to_string()))
            .await
            .map_err(|_| Code::StartFailed)?;
        for item in items {
            let (role, content_type) = match item.role {
                ConversationTextRole::Assistant => ("assistant", "output_text"),
                ConversationTextRole::User | ConversationTextRole::Developer => {
                    ("user", "input_text")
                }
            };
            let seed = json!({
                "type": "conversation.item.create",
                "item": {
                    "type": "message",
                    "role": role,
                    "content": [{ "type": content_type, "text": item.text }]
                }
            });
            socket
                .send(Message::text(seed.to_string()))
                .await
                .map_err(|_| Code::StartFailed)?;
        }
        Ok(GrokRealtime { socket, tools })
    })
    .await
    .map_err(|_| Code::StartFailed)?
}

#[derive(Deserialize)]
struct ServerEnvelope {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    response_id: Option<String>,
    #[serde(default)]
    item_id: Option<String>,
    #[serde(default)]
    delta: Option<String>,
    #[serde(default)]
    transcript: Option<String>,
    #[serde(default)]
    call_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

pub(super) fn translate_server_message(
    raw: &str,
    generation: &mut u64,
    tools: bool,
) -> Result<Option<Event>> {
    let env: ServerEnvelope = serde_json::from_str(raw).map_err(|_| Code::ProviderError)?;
    match env.kind.as_str() {
        "response.output_audio.delta" | "response.audio.delta" => {
            let b64 = env.delta.ok_or(Code::ProviderError)?;
            let pcm = STANDARD.decode(b64).map_err(|_| Code::ProviderError)?;
            if pcm.is_empty() || !pcm.len().is_multiple_of(2) {
                return Err(Code::ProviderError);
            }
            let response = env
                .response_id
                .unwrap_or_else(|| format!("xai-output-{}", *generation));
            Ok(Some(Event::Audio { response, pcm }))
        }
        "response.output_audio_transcript.delta" | "response.audio_transcript.delta" => {
            let text = env.delta.unwrap_or_default();
            if text.is_empty() {
                return Ok(None);
            }
            let response = env
                .response_id
                .unwrap_or_else(|| format!("xai-output-{}", *generation));
            Ok(Some(Event::Caption {
                role: Role::Assistant,
                item: response.clone(),
                response: Some(response),
                op: Op::Append,
                text,
            }))
        }
        "response.output_audio_transcript.done" | "response.audio_transcript.done" => {
            let response = env
                .response_id
                .unwrap_or_else(|| format!("xai-output-{}", *generation));
            Ok(Some(Event::Caption {
                role: Role::Assistant,
                item: response.clone(),
                response: Some(response),
                op: Op::Final,
                text: String::new(),
            }))
        }
        "conversation.item.input_audio_transcription.completed" => {
            let text = env.transcript.unwrap_or_default();
            if text.trim().is_empty() {
                return Ok(None);
            }
            let item = env
                .item_id
                .unwrap_or_else(|| format!("xai-input-{}", *generation));
            Ok(Some(Event::Caption {
                role: Role::User,
                item,
                response: None,
                op: Op::Final,
                text,
            }))
        }
        "input_audio_buffer.speech_started" => Ok(Some(Event::Interrupted)),
        "response.done" => {
            *generation = generation.saturating_add(1);
            Ok(Some(Event::TurnComplete))
        }
        "response.function_call_arguments.done" => {
            if !tools {
                return Err(Code::NotAllowed);
            }
            if env.name.as_deref() != Some(WORK_TOOL_NAME) {
                return Ok(None);
            }
            let call_id = env
                .call_id
                .and_then(LiveV2Id::new)
                .ok_or(Code::ProviderError)?;
            let args: Value = env
                .arguments
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok())
                .ok_or(Code::ProviderError)?;
            let goal = args["goal"]
                .as_str()
                .and_then(LiveV2Input::new)
                .ok_or(Code::ProviderError)?;
            Ok(Some(Event::Tool { call_id, goal }))
        }
        "error" => Err(Code::ProviderError),
        _ => Ok(None),
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> GrokRealtime<S> {
    pub(super) async fn run(
        mut self,
        mut pcm: mpsc::Receiver<Vec<u8>>,
        mut commands: mpsc::Receiver<Command>,
        events: mpsc::Sender<Event>,
    ) -> Result<()> {
        let mut generation: u64 = 1;
        loop {
            tokio::select! {
                chunk = pcm.recv() => {
                    let Some(bytes) = chunk else { break };
                    let frame = json!({
                        "type": "input_audio_buffer.append",
                        "audio": STANDARD.encode(bytes)
                    });
                    timeout(SEND_TIMEOUT, self.socket.send(Message::text(frame.to_string())))
                        .await
                        .map_err(|_| Code::Disconnected)?
                        .map_err(|_| Code::Disconnected)?;
                }
                cmd = commands.recv() => {
                    let Some(cmd) = cmd else { break };
                    let frames: Vec<Value> = match cmd {
                        Command::Typed(text) => vec![
                            json!({
                                "type": "conversation.item.create",
                                "item": {
                                    "type": "message",
                                    "role": "user",
                                    "content": [{ "type": "input_text", "text": text }]
                                }
                            }),
                            json!({ "type": "response.create" }),
                        ],
                        Command::ToolResult { call_id, accepted } => {
                            if !self.tools {
                                return Err(Code::NotAllowed);
                            }
                            vec![
                                json!({
                                    "type": "conversation.item.create",
                                    "item": {
                                        "type": "function_call_output",
                                        "call_id": call_id,
                                        "output": json!({ "accepted": accepted }).to_string()
                                    }
                                }),
                                json!({ "type": "response.create" }),
                            ]
                        }
                    };
                    for frame in frames {
                        timeout(SEND_TIMEOUT, self.socket.send(Message::text(frame.to_string())))
                            .await
                            .map_err(|_| Code::Disconnected)?
                            .map_err(|_| Code::Disconnected)?;
                    }
                }
                msg = self.socket.next() => {
                    let Some(msg) = msg else { return Err(Code::Disconnected) };
                    match msg.map_err(|_| Code::Disconnected)? {
                        Message::Text(text) => {
                            if let Some(ev) =
                                translate_server_message(&text, &mut generation, self.tools)?
                            {
                                events.send(ev).await.map_err(|_| Code::Disconnected)?;
                            }
                        }
                        Message::Ping(payload) => {
                            timeout(SEND_TIMEOUT, self.socket.send(Message::Pong(payload)))
                                .await
                                .map_err(|_| Code::Disconnected)?
                                .map_err(|_| Code::Disconnected)?;
                        }
                        Message::Close(_) => return Err(Code::Disconnected),
                        _ => {}
                    }
                }
            }
        }
        let _ = self.socket.close(None).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::LiveV2Format;

    fn sample_start(voice: Option<&str>) -> LiveV2Start {
        LiveV2Start {
            target_ref: LiveV2Id::new("bot:main").expect("target"),
            model: None,
            voice: voice.and_then(LiveV2Id::new),
            locale: None,
            media: LiveV2Offer::XaiPcm {
                format: LiveV2Format::Pcm16,
                sample_rate_hz: 16_000.try_into().expect("rate"),
            },
        }
    }

    #[test]
    fn upgrade_pins_official_xai_realtime_origin_with_sensitive_bearer() {
        let client = Client::builder().no_proxy().build().expect("client");
        let key = super::super::auth_guard::validate_byok_api_key(
            LiveVoiceByokProvider::Xai,
            "xai-1234567890abcdefghij1234567890",
        )
        .expect("valid xai key");
        let (_, auth) = auth_header_for_key(&key).expect("auth");
        let req = upgrade_request(&client, auth, "nonce").expect("req");
        assert_eq!(req.url().as_str(), "https://api.x.ai/v1/realtime");
        assert_eq!(req.headers()["upgrade"], "websocket");
        assert!(req.headers()[reqwest::header::AUTHORIZATION].is_sensitive());
        assert!(!format!("{req:?}").contains("xai-1234567890"));
    }

    #[test]
    fn session_update_validates_voices_and_translates_realtime_events() {
        let payload =
            session_update_payload(&sample_start(Some("Ara")), true, None).expect("setup");
        assert_eq!(payload["type"], "session.update");
        assert_eq!(payload["session"]["voice"], "ara");
        assert_eq!(payload["session"]["tools"][0]["name"], "request_work");

        let fallback = session_update_payload(&sample_start(Some("marin")), false, Some("rex"))
            .expect("openai default resolves to saved xai voice");
        assert_eq!(fallback["session"]["voice"], "rex");

        assert!(matches!(
            session_update_payload(&sample_start(Some("invalid_voice")), false, None),
            Err(Code::InvalidFrame)
        ));

        let mut generation = 1;
        let audio = translate_server_message(
            &json!({
                "type": "response.output_audio.delta",
                "response_id": "resp-1",
                "delta": STANDARD.encode([1u8, 2u8, 3u8, 4u8])
            })
            .to_string(),
            &mut generation,
            true,
        )
        .expect("audio");
        assert!(
            matches!(audio, Some(Event::Audio { response, pcm }) if response == "resp-1" && pcm == vec![1, 2, 3, 4])
        );

        let interrupted = translate_server_message(
            &json!({"type": "input_audio_buffer.speech_started"}).to_string(),
            &mut generation,
            true,
        )
        .expect("interrupt");
        assert!(matches!(interrupted, Some(Event::Interrupted)));

        let unsolicited = translate_server_message(
            &json!({
                "type": "response.function_call_arguments.done",
                "name": "request_work",
                "call_id": "call-1",
                "arguments": "{\"goal\":\"run\"}"
            })
            .to_string(),
            &mut generation,
            false,
        );
        assert!(matches!(unsolicited, Err(Code::NotAllowed)));
    }
}
