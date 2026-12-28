//! A scripted OmO host that speaks the documented --mode rpc protocol, and helpers to read what the
//! driver wrote to it and showed for it. Each test binary uses its own part.
#![allow(dead_code)]
use goat2_contracts::{
    EngineConfig, EngineDriver, ModelSelection, ProviderInstanceId, ProviderOptionSelection,
    ProviderOptionSelectionValue, RequestKind, RequestOutcome, RuntimeMode, ThreadId, TurnItem,
    TurnItemBody,
};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineHandle, EngineInput, LaunchSpec, McpEndpoint, ProviderTarget,
    RequestAnswer, SessionSpec, TurnSettings, TurnStartResult,
};
use goat2_engine_sdk::pi::{PiFactory, PiProfile};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Logs its arguments, limits and every record it reads. The files start, turn and reply<n> in its
/// folder are written after get_state, after a prompt and after the n-th dialog answer.
/// HOST_STUBBORN ignores SIGTERM and the end of its input, with a child that does too. HOST_NO_SCOPE
/// refuses a scoped thinking level as an unknown parameter, HOST_NO_LEVEL refuses every level.
/// The file limits is the answer to get_subscription_limits, cancel the one to an extension request, which
/// is refused without it, and cancelled is written after that. The file aborted is written after an abort. The file state holds more get_state fields. While the file mute exists get_state gets no answer.
pub const HOST: &str = r#"#!/bin/sh
if [ "$1" = --version ]; then echo 5.1.0; exit 0; fi
if [ -n "$HOST_STUBBORN" ]; then trap '' TERM; sleep 600 & fi
for arg do printf '%s\n' "$arg" >> "$HOST_DIR/argv"; done
echo "idle=$SENPI_RPC_HOST_IDLE_EXIT_MS empty=$SENPI_RPC_HOST_EMPTY_EXIT_MS mode=$GOAT_PI_RUNTIME_MODE" >> "$HOST_DIR/env"
n=0
play() { if [ -f "$HOST_DIR/$1" ]; then cat "$HOST_DIR/$1"; fi; }
ok() { printf '{"type":"response","id":"%s","success":true,"data":%s}\n' "$id" "$1"; }
no() { printf '{"type":"response","id":"%s","success":false,"error":"%s"}\n' "$id" "$1"; }
while IFS= read -r line; do
    printf '%s\n' "$line" >> "$HOST_DIR/log"
    id=$(printf '%s\n' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
    case "$line" in
        *'"type":"get_protocol_info"'*|*'"type":"set_client_info"'*)
            if [ -n "$HOST_OLD" ]; then no 'Unknown command'; else
                more=''; if [ -f "$HOST_DIR/limits" ]; then more=',"subscription_limits"'; fi
                ok '{"protocolVersion":1,"mode":"classic","capabilities":["session_model_scope","set_permission_preset_v1"'"$more"']}'; fi ;;
        *'"type":"get_subscription_limits"'*) ok "$(cat "$HOST_DIR/limits")" ;;
        *'"type":"extension_request"'*)
            if [ -f "$HOST_DIR/cancel" ]; then ok "$(cat "$HOST_DIR/cancel")"; else no 'No handler'; fi
            play cancelled ;;
        *'"type":"set_permission_preset"'*)
            case "$line" in *"\"$HOST_REFUSES\""*) no 'invalid preset' ;; *) ok '{}' ;; esac ;;
        *'"type":"get_state"'*)
            if [ -f "$HOST_DIR/mute" ]; then continue; fi
            ok '{"sessionFile":"/s.jsonl","isStreaming":false,"thinkingLevel":"low","model":{"provider":"p","id":"a"}'"$(play state)"'}'
            play start; rm -f "$HOST_DIR/start" ;;
        *'"type":"get_available_models"'*)
            ok '{"models":[{"provider":"p","id":"a"},{"provider":"p","id":"b"}]}' ;;
        *'"type":"set_fast_mode"'*)
            if [ -n "$HOST_FAST" ]; then ok '{}'; else no 'Fast mode is not available'; fi ;;
        *'"type":"set_thinking_level"'*)
            if [ -n "$HOST_NO_LEVEL" ]; then no 'Unknown command: set_thinking_level'; continue; fi
            case "$HOST_NO_SCOPE$line" in 1*'"scope"'*) no 'Unknown parameter: scope' ;; *) ok '{}' ;; esac ;;
        *'"type":"get_last_assistant_text"'*) ok '{"text":"{}"}' ;;
        *'"message":"/'*) ok '{"disposition":"handled"}' ;;
        *'"message":"steer'*) ok '{"disposition":"queued"}' ;;
        *'"type":"prompt"'*) ok '{"disposition":"started"}'; echo '{"type":"agent_start"}'; play turn ;;
        *'"type":"abort"'*) ok '{}'; play aborted ;;
        *'"type":"extension_ui_response"'*) n=$((n + 1)); play "reply$n" ;;
        *) ok '{}' ;;
    esac
done
while [ -n "$HOST_STUBBORN" ]; do sleep 1; done
"#;
pub const SETTLED: &str = r#"{"type":"agent_settled"}"#;

pub struct Host(pub PathBuf);

impl Host {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "goat2-omo-rpc-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("omo"), HOST).unwrap();
        std::fs::set_permissions(dir.join("omo"), std::fs::Permissions::from_mode(0o755)).unwrap();
        Self(dir)
    }

    /// The records the host writes at one point.
    pub fn plays(self, file: &str, records: &[Value]) -> Self {
        let lines: String = records.iter().map(|record| format!("{record}\n")).collect();
        std::fs::write(self.0.join(file), lines).unwrap();
        self
    }

    pub fn factory(&self) -> PiFactory {
        self.factory_for(PiProfile::Omo)
    }

    pub fn factory_for(&self, profile: PiProfile) -> PiFactory {
        PiFactory::new(profile).with_cache_dir(self.0.join("cache"))
    }

    pub fn target(&self, args: &[&str], env: &[(&str, &str)]) -> ProviderTarget {
        let mut env: std::collections::BTreeMap<String, String> = env
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        env.insert("HOST_DIR".into(), self.0.to_string_lossy().into_owned());
        ProviderTarget {
            instance_id: "omo".into(),
            launch: Some(LaunchSpec {
                binary: Some(self.0.join("omo")),
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                env,
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }
    }

    pub fn spec(&self, mode: RuntimeMode, args: &[&str], env: &[(&str, &str)]) -> SessionSpec {
        let mut spec = SessionSpec::new(
            ThreadId::from("omo"),
            engine(mode),
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "test-token".into(),
            },
        );
        spec.instance = Some(self.target(args, env));
        spec
    }

    pub async fn start(&self, mode: RuntimeMode, env: &[(&str, &str)]) -> EngineHandle {
        self.factory()
            .start(self.spec(mode, &[], env))
            .await
            .expect("the host starts")
    }

    pub fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap_or_default()
    }

    /// The records of one type the driver wrote, without their call ids.
    pub fn sent(&self, kind: &str) -> Vec<Value> {
        self.file("log")
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|record| record["type"] == kind)
            .map(|mut record| {
                if kind != "extension_ui_response" {
                    record.as_object_mut().unwrap().remove("id");
                }
                record
            })
            .collect()
    }

    /// The answers to one dialog, by either id a reply can name it with.
    pub fn answers(&self, id: &str) -> Vec<Value> {
        self.sent("extension_ui_response")
            .into_iter()
            .filter(|reply| reply["id"] == id || reply["uiRequestId"] == id)
            .collect()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn model(slug: &str, options: &[(&str, &str)]) -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::from("omo"),
        model: slug.into(),
        options: Some(
            options
                .iter()
                .map(|(id, value)| ProviderOptionSelection {
                    id: (*id).into(),
                    value: ProviderOptionSelectionValue::Text((*value).into()),
                })
                .collect(),
        ),
    }
}

pub fn engine(mode: RuntimeMode) -> EngineConfig {
    EngineConfig {
        additional_workspace_roots: None,
        interaction_mode: None,
        provider_instance_id: ProviderInstanceId::from("omo"),
        model_selection: model("p/a", &[]),
        runtime_mode: mode,
        cwd: std::env::temp_dir().to_string_lossy().into_owned(),
    }
}

pub async fn turn(handle: &EngineHandle, mode: RuntimeMode) -> String {
    let settings = TurnSettings::new(model("p/a", &[]), mode);
    match handle
        .session
        .start_turn(vec![input("input", "go")], &settings)
        .await
    {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("turn not accepted: {other:?}"),
    }
}

pub fn input(id: &str, text: &str) -> EngineInput {
    EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::classify_input(&EngineDriver::Omo, text, false),
        input_id: id.into(),
        text: text.into(),
        attachments: vec![],
    }
}

pub async fn next(handle: &mut EngineHandle) -> EngineEvent {
    tokio::time::timeout(Duration::from_secs(20), handle.events.recv())
        .await
        .expect("an event before the deadline")
        .expect("the session is open")
}

pub struct Opened {
    pub key: String,
    pub kind: RequestKind,
    pub session: bool,
    pub item: TurnItem,
}

pub async fn opened(handle: &mut EngineHandle) -> Opened {
    loop {
        match next(handle).await {
            EngineEvent::RequestOpened {
                key, kind, item, ..
            } => {
                return Opened {
                    key,
                    kind,
                    session: false,
                    item: *item.unwrap(),
                };
            }
            EngineEvent::SessionRequestOpened {
                key, kind, item, ..
            } => {
                return Opened {
                    key,
                    kind,
                    session: true,
                    item: *item.unwrap(),
                };
            }
            EngineEvent::TurnFinished { outcome, .. } => {
                panic!("the turn ended without a request: {outcome:?}")
            }
            _ => {}
        }
    }
}

/// Every event up to and including the first that matches.
pub async fn until(
    handle: &mut EngineHandle,
    matches: impl Fn(&EngineEvent) -> bool,
) -> Vec<EngineEvent> {
    let mut events = Vec::new();
    loop {
        let event = next(handle).await;
        let done = matches(&event);
        events.push(event);
        if done {
            return events;
        }
    }
}

pub fn finished(event: &EngineEvent) -> bool {
    matches!(event, EngineEvent::TurnFinished { .. })
}

pub fn cards(events: &[EngineEvent]) -> usize {
    events
        .iter()
        .filter(|event| {
            matches!(
                event,
                EngineEvent::RequestOpened { .. } | EngineEvent::SessionRequestOpened { .. }
            )
        })
        .count()
}

pub fn notices(events: &[EngineEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::SystemNotice { message, .. } => Some(message.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

pub fn answer(outcome: RequestOutcome) -> RequestAnswer {
    RequestAnswer {
        outcome,
        text: None,
        answers: None,
    }
}

pub fn ui(id: &str, method: &str, fields: Value) -> Value {
    let mut record = json!({"type":"extension_ui_request","id":id,"method":method});
    record
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    record
}

pub fn permission(id: &str, call: &str, name: &str, pattern: &str, preview: Option<&str>) -> Value {
    let mut request = json!({
        "permission": name,
        "patterns": [pattern],
        "always": [pattern],
        "target": {"kind":"tool","values":[pattern]},
        "pendingRejectCount": 0,
    });
    if let Some(text) = preview {
        request["preview"] = json!({"language":"text","text":text});
    }
    ui(
        id,
        "select",
        json!({
            "title": format!("Permission required: {name}\n\nTarget: {pattern}\n\nPatterns:\n  - {pattern}"),
            "options": ["Allow once","Allow always","Deny","Deny with feedback"],
            "toolCallId": call,
            "permissionRequest": request,
        }),
    )
}

pub fn gate(on: bool) -> Value {
    let text = if on { json!("on") } else { Value::Null };
    ui(
        "gate",
        "setStatus",
        json!({"statusKey":"goat-approval-gate","statusText":text}),
    )
}

pub fn settled() -> Value {
    serde_json::from_str(SETTLED).unwrap()
}
