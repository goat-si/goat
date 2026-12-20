//! Gemini Live v1beta. The host owns the key and the socket. Provider tool
//! calls are proposals only, scoped by the host and never by model arguments.
use super::{ConversationTextRole, ThreadRealtimeInitialItem};
use std::path::Path;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    LIVE_V2_CLIENT_MAX_BYTES, LIVE_V2_SERVER_MAX_BYTES, LiveV2Code as Code, LiveV2Id, LiveV2Input,
    LiveV2Offer, LiveV2Op as Op, LiveV2Role as Role, LiveV2Start, LiveVoiceByokProvider,
};
use reqwest::{Client, StatusCode, header::HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::{client::generate_key, derive_accept_key},
        protocol::{Role as SocketRole, WebSocketConfig},
    },
};

const ENDPOINT: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
pub const DEFAULT_GEMINI_LIVE_MODEL: &str = "gemini-2.5-flash-native-audio-preview-12-2025";
const SETUP_TIMEOUT: Duration = Duration::from_secs(20);
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
const WORK: &str = "request_work";
type Result<T> = std::result::Result<T, Code>;

pub(super) enum Command {
    Typed(String),
    ToolResult { call_id: String, accepted: bool },
}

pub(super) enum Event {
    Caption {
        role: Role,
        item: String,
        response: Option<String>,
        op: Op,
        text: String,
    },
    Audio {
        response: String,
        pcm: Vec<u8>,
    },
    Interrupted,
    TurnComplete,
    Tool {
        call_id: LiveV2Id,
        goal: LiveV2Input,
    },
    Cancel(LiveV2Id),
}

pub(super) struct Gemini<S = reqwest::Upgraded> {
    socket: WebSocketStream<S>,
    tools: bool,
}

fn key_header(key: &str) -> Option<HeaderValue> {
    let suffix = key
        .strip_prefix("AIza")
        .or_else(|| key.strip_prefix("AQ."))?;
    if !(20..=512).contains(&key.len())
        || !suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    let mut header = HeaderValue::from_str(key).ok()?;
    header.set_sensitive(true);
    Some(header)
}

fn model_name(model: &str) -> Option<&str> {
    let name = model.strip_prefix("models/").unwrap_or(model);
    let live =
        name.split('-').any(|s| s == "live") || name.starts_with("gemini-2.5-flash-native-audio");
    (live
        && name.starts_with("gemini-")
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')))
    .then_some(name)
}

fn configuration(data_dir: &Path, model_override: Option<&str>) -> Option<(HeaderValue, String)> {
    let resolved =
        super::byok_vault::resolve_byok_api_key(data_dir, LiveVoiceByokProvider::Gemini).ok()?;
    let key = key_header(resolved.expose())?;
    let raw_model = std::env::var("GEMINI_LIVE_MODEL")
        .ok()
        .filter(|m| !m.trim().is_empty())
        .or_else(|| {
            model_override
                .map(str::to_owned)
                .filter(|m| !m.trim().is_empty())
        })
        .unwrap_or_else(|| DEFAULT_GEMINI_LIVE_MODEL.to_owned());
    Some((key, model_name(&raw_model)?.to_owned()))
}

pub(super) fn available(data_dir: &Path, model_override: Option<&str>) -> bool {
    configuration(data_dir, model_override).is_some()
}

fn setup_with_saved_voice(
    req: &LiveV2Start,
    model: &str,
    tools: bool,
    with_history: bool,
    saved_voice: Option<&str>,
) -> Result<Value> {
    if !matches!(&req.media, LiveV2Offer::GeminiPcm {sample_rate_hz, ..} if sample_rate_hz.get() == 16000)
    {
        return Err(Code::InvalidFrame);
    }
    if req
        .model
        .as_ref()
        .is_some_and(|m| model_name(m.as_str()) != Some(model))
    {
        return Err(Code::NotAllowed);
    }
    let mut setup = json!({
        "model": format!("models/{model}"),
        "generationConfig": {"responseModalities":["AUDIO"]},
        "inputAudioTranscription": {}, "outputAudioTranscription": {}
    });
    if with_history {
        setup["systemInstruction"] = json!({"parts":[{"text":super::COORDINATOR_CONTEXT_PROMPT}]});
        if model.starts_with("gemini-3.1-") || model.starts_with("gemini-3.8-") {
            setup["historyConfig"] = json!({"initialHistoryInClientContent":true});
        }
    }
    let resolved_voice: Option<&str> = match req.voice.as_ref().map(|v| v.as_str()) {
        Some(voice) => {
            if voice.len() > 64
                || !voice
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                return Err(Code::InvalidFrame);
            }
            // If client sent an OpenAI-only realtime voice name (e.g. default "marin"),
            // resolve to the user's saved Gemini voice or Gemini's default prebuilt voice.
            if super::DEFAULT_REALTIME_VOICES.contains(&voice) {
                Some(
                    saved_voice
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(super::byok_vault::DEFAULT_GEMINI_VOICE_ID),
                )
            } else {
                Some(voice)
            }
        }
        None => saved_voice.filter(|s| !s.trim().is_empty()),
    };
    if let Some(voice) = resolved_voice {
        setup["generationConfig"]["speechConfig"] = json!({
            "voiceConfig":{"prebuiltVoiceConfig":{"voiceName":voice}}
        });
    }
    if tools {
        let mut work = json!({
            "name":WORK,
            "description":concat!(
                "Propose work in the current scope. For a read, begin goal with the exact tool path ",
                "and include only the necessary query. Use thread.list, thread.read, repo.map, ",
                "host.status, memory.search, pull_request.list, pull_request.read or mcp_server.list. ",
                "For a requested device screen observation use device.screenshot. ",
                "The host checks permissions. Only host results establish what happened."
            ),
            "parameters":{"type":"OBJECT","properties":{"goal":{"type":"STRING"}},"required":["goal"]}
        });
        if matches!(
            model,
            "gemini-4-live" | "gemini-3.8-live" | "gemini-3.8-live-extended-thinking"
        ) || model.starts_with("gemini-2.5-flash-native-audio")
        {
            work["behavior"] = json!("NON_BLOCKING");
        }
        setup["tools"] = json!([{"functionDeclarations":[work]}]);
    }
    Ok(json!({"setup":setup}))
}

#[cfg(test)]
fn setup(req: &LiveV2Start, model: &str, tools: bool, with_history: bool) -> Result<Value> {
    setup_with_saved_voice(req, model, tools, with_history, None)
}

// tungstenite 0.28's client handshake traces the serialized HTTP request,
// bypassing HeaderValue::set_sensitive. Perform only the HTTP upgrade with
// reqwest and hand the upgraded TLS stream to tungstenite for framing.
fn upgrade_request(client: &Client, key: HeaderValue, nonce: &str) -> Result<reqwest::Request> {
    let mut url = reqwest::Url::parse(ENDPOINT).map_err(|_| Code::StartFailed)?;
    url.set_scheme("https").map_err(|_| Code::StartFailed)?;
    client
        .get(url)
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-key", nonce)
        .header("sec-websocket-version", "13")
        .header("x-goog-api-key", key)
        .build()
        .map_err(|_| Code::StartFailed)
}

pub(super) fn valid_upgrade(
    status: StatusCode,
    headers: &reqwest::header::HeaderMap,
    nonce: &str,
) -> bool {
    let matches = |name: &str, value: &str| {
        headers
            .get(name)
            .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(value.as_bytes()))
    };
    status == StatusCode::SWITCHING_PROTOCOLS
        && matches("upgrade", "websocket")
        && matches("connection", "upgrade")
        && headers
            .get("sec-websocket-accept")
            .is_some_and(|v| v == derive_accept_key(nonce.as_bytes()).as_str())
        && !headers.contains_key("sec-websocket-protocol")
        && !headers.contains_key("sec-websocket-extensions")
}

pub(super) async fn connect(
    data_dir: &Path,
    model_override: Option<&str>,
    saved_voice: Option<&str>,
    req: &LiveV2Start,
    tools: bool,
    items: &[ThreadRealtimeInitialItem],
) -> Result<Gemini> {
    let (key, model) = configuration(data_dir, model_override).ok_or(Code::TransportUnavailable)?;
    let setup = setup_with_saved_voice(req, &model, tools, !items.is_empty(), saved_voice)?;
    timeout(SETUP_TIMEOUT, async {
        let client = Client::builder()
            .https_only(true)
            .http1_only()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| Code::StartFailed)?;
        let nonce = generate_key();
        let request = upgrade_request(&client, key, &nonce)?;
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
        let socket = WebSocketStream::from_raw_socket(io, SocketRole::Client, Some(config)).await;
        let mut live = Gemini::start(socket, setup, tools).await?;
        if !items.is_empty() {
            live.socket
                .send(Message::text(history(&model, items).to_string()))
                .await
                .map_err(|_| Code::StartFailed)?;
        }
        Ok(live)
    })
    .await
    .map_err(|_| Code::StartFailed)?
}

// BidiGenerateContent accepts history after setupComplete. A partial turn
// seeds context without asking the model to speak before the user does.
fn history(model: &str, items: &[ThreadRealtimeInitialItem]) -> Value {
    let turns: Vec<_> = items
        .iter()
        .map(|item| {
            let assistant = item.role == ConversationTextRole::Assistant;
            // gemini-live-1 accepts user turns only on this endpoint.
            let role = if assistant && !model.starts_with("gemini-live-1") {
                "model"
            } else {
                "user"
            };
            json!({"role":role,"parts":[{"text":item.text}]})
        })
        .collect();
    json!({"clientContent":{"turns":turns,"turnComplete":false}})
}

fn command(cmd: Command, tools: bool) -> Result<Value> {
    match cmd {
        Command::Typed(text) => {
            let text = LiveV2Input::new(text).ok_or(Code::InvalidFrame)?;
            Ok(json!({"realtimeInput":{"text":text}}))
        }
        Command::ToolResult { call_id, accepted } if tools => {
            let id = LiveV2Id::new(call_id).ok_or(Code::InvalidFrame)?;
            Ok(json!({"toolResponse":{"functionResponses":[{
                "id":id,"name":WORK,"response":{"accepted":accepted}
            }]}}))
        }
        Command::ToolResult { .. } => Err(Code::NotAllowed),
    }
}

fn audio(bytes: &[u8]) -> Result<Value> {
    if bytes.is_empty() || !bytes.len().is_multiple_of(2) || bytes.len() > LIVE_V2_CLIENT_MAX_BYTES
    {
        return Err(Code::InvalidFrame);
    }
    Ok(
        json!({"realtimeInput":{"audio":{"mimeType":"audio/pcm;rate=16000","data":STANDARD.encode(bytes)}}}),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Server {
    setup_complete: Option<serde_json::Map<String, Value>>,
    server_content: Option<Content>,
    tool_call: Option<Calls>,
    tool_call_cancellation: Option<Cancellation>,
    go_away: Option<serde::de::IgnoredAny>,
    error: Option<serde::de::IgnoredAny>,
}

fn decode(frame: Message) -> Result<Option<Server>> {
    match frame {
        Message::Ping(_) | Message::Pong(_) => return Ok(None),
        Message::Text(_) | Message::Binary(_) => {}
        _ => return Err(Code::Disconnected),
    }
    let server: Server =
        serde_json::from_slice(&frame.into_data()).map_err(|_| Code::ProviderError)?;
    if server.go_away.is_some() {
        return Err(Code::Disconnected);
    }
    let variants = [
        server.setup_complete.is_some(),
        server.server_content.is_some(),
        server.tool_call.is_some(),
        server.tool_call_cancellation.is_some(),
    ];
    if server.error.is_some() || variants.into_iter().filter(|v| *v).count() > 1 {
        return Err(Code::ProviderError);
    }
    Ok(Some(server))
}

impl<S: AsyncRead + AsyncWrite + Unpin> Gemini<S> {
    async fn start(mut socket: WebSocketStream<S>, setup: Value, tools: bool) -> Result<Self> {
        socket
            .send(Message::text(setup.to_string()))
            .await
            .map_err(|_| Code::StartFailed)?;
        loop {
            let frame = socket
                .next()
                .await
                .ok_or(Code::StartFailed)?
                .map_err(|_| Code::StartFailed)?;
            if let Some(server) = decode(frame)? {
                if server.setup_complete.is_none() {
                    return Err(Code::ProviderError);
                }
                return Ok(Self { socket, tools });
            }
        }
    }

    pub(super) async fn run(
        self,
        mut pcm: mpsc::Receiver<Vec<u8>>,
        mut commands: mpsc::Receiver<Command>,
        events: mpsc::Sender<Event>,
    ) -> Result<()> {
        let (mut sink, mut stream) = self.socket.split();
        // Poll both halves independently so a slow write cannot stall barge-in.
        let read = async {
            let mut state = State::default();
            while let Some(frame) = stream.next().await {
                if let Some(server) = decode(frame.map_err(|_| Code::Disconnected)?)? {
                    state.receive(server, self.tools, &events)?;
                }
            }
            Err(Code::Disconnected)
        };
        let write = async {
            loop {
                let payload = tokio::select! {
                    biased;
                    cmd = commands.recv() => command(cmd.ok_or(Code::Disconnected)?, self.tools)?,
                    chunk = pcm.recv() => audio(&chunk.ok_or(Code::Disconnected)?)?,
                };
                let send = sink.send(Message::text(payload.to_string()));
                if !matches!(timeout(SEND_TIMEOUT, send).await, Ok(Ok(()))) {
                    return Err(Code::Disconnected);
                }
            }
        };
        tokio::select! {
            _ = events.closed() => Ok(()),
            result = read => result,
            result = write => result,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Calls {
    function_calls: Vec<Call>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    id: LiveV2Id,
    name: String,
    args: Arguments,
}
// Externally tagged to require exactly {"goal": ...}, never positional args.
#[derive(Deserialize)]
enum Arguments {
    #[serde(rename = "goal")]
    Goal(LiveV2Input),
}
#[derive(Deserialize)]
struct Cancellation {
    ids: Vec<LiveV2Id>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Content {
    interrupted: bool,
    turn_complete: bool,
    input_transcription: Option<Transcript>,
    interim_input_transcription: Option<Transcript>,
    output_transcription: Option<Transcript>,
    model_turn: Option<ModelTurn>,
}
#[derive(Deserialize)]
struct Transcript {
    #[serde(default)]
    text: String,
    finished: Option<bool>,
}
#[derive(Deserialize)]
struct ModelTurn {
    #[serde(default)]
    parts: Vec<Part>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Part {
    inline_data: Option<Blob>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Blob {
    mime_type: String,
    data: String,
}

fn emit(tx: &mpsc::Sender<Event>, event: Event) -> Result<()> {
    tx.try_send(event).map_err(|err| match err {
        mpsc::error::TrySendError::Full(_) => Code::Overloaded,
        mpsc::error::TrySendError::Closed(_) => Code::Disconnected,
    })
}

#[derive(Default)]
struct State {
    input: u64,
    partial_input: bool,
    generation: u64,
    output_open: bool,
    interrupted: bool,
}

impl State {
    fn receive(&mut self, server: Server, tools: bool, tx: &mpsc::Sender<Event>) -> Result<()> {
        if server.setup_complete.is_some() {
            return Err(Code::ProviderError);
        }
        if let Some(content) = server.server_content {
            self.content(content, tx)?;
        }
        if let Some(Calls { function_calls }) = server.tool_call {
            if !tools
                || function_calls.is_empty()
                || function_calls.iter().any(|call| call.name != WORK)
            {
                return Err(Code::NotAllowed);
            }
            for call in function_calls {
                let Arguments::Goal(goal) = call.args;
                emit(
                    tx,
                    Event::Tool {
                        call_id: call.id,
                        goal,
                    },
                )?;
            }
        }
        if let Some(cancel) = server.tool_call_cancellation {
            if !tools {
                return Err(Code::NotAllowed);
            }
            for id in cancel.ids {
                emit(tx, Event::Cancel(id))?;
            }
        }
        Ok(())
    }

    fn content(&mut self, content: Content, tx: &mpsc::Sender<Event>) -> Result<()> {
        if content.interrupted && !self.interrupted {
            self.interrupted = true;
            self.output_open = false;
            emit(tx, Event::Interrupted)?;
        }
        // Input has no ordering relationship with the model's turn, even
        // after interruption. A committed segment supersedes its preview.
        if let Some(input) = content.input_transcription {
            self.input_caption(input, true, tx)?;
        } else if let Some(interim) = content.interim_input_transcription {
            self.input_caption(interim, false, tx)?;
        }
        if !self.interrupted {
            self.output(
                content.model_turn,
                content.output_transcription,
                content.turn_complete,
                tx,
            )?;
        }
        if content.turn_complete {
            self.interrupted = false;
            self.generation += 1;
            emit(tx, Event::TurnComplete)?;
        }
        Ok(())
    }

    fn output(
        &mut self,
        turn: Option<ModelTurn>,
        transcript: Option<Transcript>,
        done: bool,
        tx: &mpsc::Sender<Event>,
    ) -> Result<()> {
        let response = format!("gemini-output-{}", self.generation);
        if let Some(turn) = turn {
            for blob in turn.parts.into_iter().filter_map(|p| p.inline_data) {
                let pcm = STANDARD
                    .decode(blob.data)
                    .map_err(|_| Code::ProviderError)?;
                if blob.mime_type != "audio/pcm;rate=24000"
                    || pcm.is_empty()
                    || !pcm.len().is_multiple_of(2)
                {
                    return Err(Code::ProviderError);
                }
                emit(
                    tx,
                    Event::Audio {
                        response: response.clone(),
                        pcm,
                    },
                )?;
            }
        }
        if let Some(transcript) = transcript
            && !transcript.text.is_empty()
        {
            self.output_open = true;
            emit(
                tx,
                Event::Caption {
                    role: Role::Assistant,
                    item: response.clone(),
                    response: Some(response.clone()),
                    op: Op::Append,
                    text: transcript.text,
                },
            )?;
        }
        if self.output_open && done {
            self.output_open = false;
            emit(
                tx,
                Event::Caption {
                    role: Role::Assistant,
                    item: response.clone(),
                    response: Some(response),
                    op: Op::Final,
                    text: String::new(),
                },
            )?;
        }
        Ok(())
    }

    fn input_caption(
        &mut self,
        input: Transcript,
        committed: bool,
        tx: &mpsc::Sender<Event>,
    ) -> Result<()> {
        let item = format!("gemini-input-{}", self.input);
        let send = |op, text| {
            emit(
                tx,
                Event::Caption {
                    role: Role::User,
                    item: item.clone(),
                    response: None,
                    op,
                    text,
                },
            )
        };
        // Some providers of the v1beta schema send finished=false chunks.
        // Once authoritative text starts, previews cannot overwrite it.
        if !committed && self.partial_input {
            return Ok(());
        }
        if !self.partial_input && input.text.trim().is_empty() {
            // A discard seals this ID in the recorder. The next piece must
            // get a fresh ID, even if the empty preview was only transient.
            self.input += 1;
            return send(Op::Discard, String::new());
        }
        if !committed {
            return send(Op::Replace, input.text);
        }
        let done = input.finished != Some(false);
        if self.partial_input {
            if !input.text.is_empty() {
                send(Op::Append, input.text)?;
            }
            if done {
                send(Op::Final, String::new())?;
            }
        } else if !done {
            send(Op::Replace, input.text)?;
        } else {
            send(Op::Final, input.text)?;
        }
        self.partial_input = !done;
        if done {
            self.input += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "gemini_tests.rs"]
mod tests;
