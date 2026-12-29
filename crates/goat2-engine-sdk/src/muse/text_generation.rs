//! One-shot structured generation in a read-only Muse session.
use super::{
    launch::{MuseLaunch, ServeMode, spawn_and_initialize},
    wire::{CommandOptions, MspInbound, mint_command_id},
};
use goat2_engine_api::{
    EngineError, RefusalReason, TextGenerationRequest, agent_memory_limit::MemoryLimit,
};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

struct Scratch(PathBuf);
impl Scratch {
    fn create() -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!("goat2-muse-text-{}", uuid::Uuid::new_v4()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn transport(message: &str) -> EngineError {
    EngineError::Transport(message.into())
}
fn refused(reason: RefusalReason, message: &str) -> EngineError {
    EngineError::Refused {
        reason,
        message: message.into(),
    }
}
fn auth() -> EngineError {
    refused(
        RefusalReason::Auth,
        "Muse Code is not signed in. Run `muse login` on this GOAT host.",
    )
}
fn turn_failure(error: &Value) -> EngineError {
    if super::failure::is_policy_refusal(error) {
        let message = goat2_engine_api::policy_refusal_message("Muse Code");
        return refused(RefusalReason::Policy, &message);
    }
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let compact: String = message
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    if error.get("quota").is_some()
        || compact.contains("quota")
        || compact.contains("usagelimit")
        || compact.contains("ratelimit")
    {
        return refused(
            RefusalReason::Quota,
            "Muse Code usage limit reached. Try again after it resets.",
        );
    }
    if error.get("kind").and_then(Value::as_str) == Some("authRequired")
        || compact.contains("auth")
        || compact.contains("login")
        || compact.contains("signin")
        || compact.contains("unauthor")
    {
        return auth();
    }
    if error.get("kind").and_then(Value::as_str) == Some("modelError") {
        return transport(
            "Muse Code's model request failed. Try again or choose another Muse model.",
        );
    }
    transport("Muse Code text generation failed.")
}
fn parse_reply(raw: &str) -> Result<Value, EngineError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(transport("Muse returned empty output."));
    }
    let candidate = if let Some(start) = trimmed.find('{') {
        let mut depth = 0usize;
        let mut string = false;
        let mut escape = false;
        let mut end = trimmed.len();
        for (offset, ch) in trimmed[start..].char_indices() {
            if string {
                if escape {
                    escape = false;
                } else if ch == '\\' {
                    escape = true;
                } else if ch == '"' {
                    string = false;
                }
                continue;
            }
            match ch {
                '"' => string = true,
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = start + offset + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        &trimmed[start..end]
    } else {
        trimmed
    };
    serde_json::from_str::<Value>(candidate)
        .ok()
        .filter(|v| !v.is_null())
        .ok_or_else(|| transport("Muse returned invalid structured output."))
}

pub(crate) async fn generate_text(
    launch: &MuseLaunch,
    request: TextGenerationRequest,
) -> Result<Value, EngineError> {
    let scratch = Scratch::create().map_err(|_| transport("Muse Code text generation failed."))?;
    let launch = launch.clone().with_cwd(Some(scratch.0.clone()));
    let timeout = request.timeout;
    let result = tokio::time::timeout(timeout, async {
        let mut host = spawn_and_initialize(
            &launch,
            ServeMode::ReadOnly {
                session_logging: true,
            },
            MemoryLimit::default(),
            timeout.clamp(Duration::from_secs(1), Duration::from_secs(20)),
        )
        .await
        .map_err(|e| {
            if let Some(cause) = e.startup_cause() {
                transport(&format!("Muse Code text generation failed: {cause}"))
            } else if e.looks_like_auth() {
                auth()
            } else {
                transport("Muse Code text generation failed.")
            }
        })?;
        let provider_id = super::probe::resolve_provider(&host.client, &launch).await;
        let result = generate_in_host(&mut host, &scratch, &request, &provider_id).await;
        host.close().await;
        result
    })
    .await;
    match result {
        Ok(result) => result,
        Err(_) => Err(transport("muse text generation timed out.")),
    }
}

async fn generate_in_host(
    host: &mut super::launch::MuseHost,
    scratch: &Scratch,
    request: &TextGenerationRequest,
    provider_id: &str,
) -> Result<Value, EngineError> {
    let mut params =
        json!({"workspaceRoot":scratch.0,"providerId":provider_id,"approvalMode":"denyUnmatched"});
    let model = request.model.trim();
    if !model.is_empty() && model != "default" {
        params["modelId"] = json!(model);
    }
    let Some(params) = params.as_object().cloned() else {
        return Err(transport("Muse Code text generation failed."));
    };
    let session = host
        .client
        .command(
            "session/start",
            params,
            CommandOptions::once(request.timeout),
        )
        .await
        .map_err(|e| {
            if e.looks_like_auth() {
                auth()
            } else {
                transport("Muse Code text generation failed.")
            }
        })?;
    let session = session
        .pointer("/session/sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| transport("Muse session/start returned no sessionId."))?;
    let turn = mint_command_id();
    let prompt = format!(
        "{}\n\nReturn only a JSON object matching this schema, with no markdown fences. Do not use tools or ask questions.\n{}",
        request.prompt, request.output_schema
    );
    let effort = request
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("low");
    let params = json!({"sessionId":session,"input":[{"type":"text","text":prompt}],"reasoningEffort":effort});
    let Some(params) = params.as_object().cloned() else {
        return Err(transport("Muse turn/start failed."));
    };
    let mut opts = CommandOptions::once(request.timeout);
    opts.command_id = Some(turn.clone());
    host.client
        .command("turn/start", params, opts)
        .await
        .map_err(|_| transport("Muse turn/start failed."))?;
    let mut messages: Vec<(String, Value)> = Vec::new();
    loop {
        match host.inbound.recv().await {
            Some(MspInbound::ProtocolError(_)) => {
                return Err(transport("Muse protocol error during text generation."));
            }
            // textGeneration.ts `onServerRequest`: the wire already refused it.
            Some(MspInbound::ServerRequest { .. }) => {
                return Err(transport(
                    "GOAT text generation cannot approve interactive requests.",
                ));
            }
            Some(MspInbound::Closed(_)) | None => {
                return Err(transport(
                    "Muse connection closed before text generation completed.",
                ));
            }
            Some(MspInbound::Notification { method, params: p }) => {
                if method == "view/gap" {
                    return Err(transport("Muse text generation lost part of its response."));
                }
                if p.get("sessionId").and_then(Value::as_str) != Some(session) {
                    continue;
                }
                if method == "approval/requested" || method == "userInput/requested" {
                    let action = if method == "approval/requested" {
                        p.get("availableChoices").and_then(Value::as_array).and_then(|choices| choices.iter().find(|c| c.get("decision").and_then(Value::as_str) == Some("denied"))).map(|c| ("approval/decide", json!({"sessionId":session,"approvalId":p.get("approvalId"),"requirementId":p.get("currentRequirementId"),"choiceId":c.get("choiceId")})))
                    } else {
                        Some((
                            "userInput/cancel",
                            json!({"sessionId":session,"userInputId":p.get("userInputId"),"reason":"GOAT text generation cannot request user input."}),
                        ))
                    };
                    if let Some((method, payload)) = action
                        && let Some(map) = payload.as_object()
                    {
                        let _ = host
                            .client
                            .command(
                                method,
                                map.clone(),
                                CommandOptions::once(Duration::from_secs(2)),
                            )
                            .await;
                    }
                    return Err(transport(
                        "Muse requested an interactive action during text generation.",
                    ));
                }
                if method == "item/updated" || method == "item/completed" {
                    let Some(item) = p.get("item") else {
                        continue;
                    };
                    if item.get("turnId").and_then(Value::as_str) != Some(&turn)
                        || item.get("kind").and_then(Value::as_str) != Some("agentMessage")
                    {
                        continue;
                    }
                    let Some(id) = item.get("itemId").and_then(Value::as_str) else {
                        continue;
                    };
                    if let Some((_, previous)) = messages.iter_mut().find(|(key, _)| key == id) {
                        if item
                            .get("revision")
                            .and_then(Value::as_i64)
                            .is_some_and(|n| {
                                n > previous
                                    .get("revision")
                                    .and_then(Value::as_i64)
                                    .unwrap_or(-1)
                            })
                        {
                            *previous = item.clone();
                        }
                    } else {
                        messages.push((id.to_owned(), item.clone()));
                    }
                } else if method == "turn/completed"
                    && p.get("turnId").and_then(Value::as_str) == Some(&turn)
                {
                    if p.get("terminal").and_then(Value::as_str) != Some("completed") {
                        return Err(turn_failure(
                            p.get("error")
                                .unwrap_or(&json!({"message":p.get("reason")})),
                        ));
                    }
                    let answer = messages
                        .iter()
                        .rev()
                        .map(|(_, v)| v)
                        .find(|v| v.get("retracted").and_then(Value::as_bool) != Some(true));
                    if answer
                        .and_then(|v| v.get("truncated"))
                        .and_then(Value::as_bool)
                        == Some(true)
                    {
                        return Err(transport(
                            "Muse text generation returned a truncated response.",
                        ));
                    }
                    return parse_reply(
                        answer
                            .and_then(|v| v.get("text"))
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_json_ignores_fences_and_handles_quotes() {
        assert_eq!(
            parse_reply("before {\"x\":\"}\\\"{\"} after").unwrap(),
            json!({"x":"}\"{"})
        );
        assert!(parse_reply("{bad}").is_err());
        assert!(parse_reply("null").is_err());
    }
    #[test]
    fn failure_messages_are_classified() {
        assert!(matches!(
            turn_failure(&json!({"code":"content_filter", "message":"quota"})),
            EngineError::Refused {
                reason: RefusalReason::Policy,
                ..
            }
        ));
        assert!(matches!(
            turn_failure(&json!({"message":"rate-limit reached"})),
            EngineError::Refused {
                reason: RefusalReason::Quota,
                ..
            }
        ));
        assert!(matches!(
            turn_failure(&json!({"kind":"authRequired"})),
            EngineError::Refused {
                reason: RefusalReason::Auth,
                ..
            }
        ));
    }
    #[tokio::test]
    async fn fake_turns_cover_text_and_interactive_failures() {
        let executable = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join(if cfg!(windows) {
                "goat2-fake-muse.exe"
            } else {
                "goat2-fake-muse"
            });
        let dir = std::env::temp_dir().join(format!("muse-text-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let scenario = dir.join("scenario.json");
        let log = dir.join("log.jsonl");
        let launch = MuseLaunch {
            binary: Some(executable),
            env: vec![
                (
                    "GOAT2_FAKE_MUSE_SCENARIO".into(),
                    scenario.to_string_lossy().into_owned(),
                ),
                (
                    "GOAT2_FAKE_MUSE_LOG".into(),
                    log.to_string_lossy().into_owned(),
                ),
            ],
            ..Default::default()
        };
        let request = TextGenerationRequest {
            thread_id: None,
            model: "default".into(),
            reasoning_effort: None,
            prompt: "hello".into(),
            output_schema: json!({"type":"object"}),
            cwd: dir.clone(),
            timeout: Duration::from_secs(20),
        };
        let cases = [
            (
                json!([{"method":"item/completed","params":{"sessionId":"$sessionId","item":{"turnId":"$turnId","itemId":"i","kind":"agentMessage","text":"{\"ok\":true}"}}},{"method":"turn/completed","params":{"sessionId":"$sessionId","turnId":"$turnId","terminal":"completed"}}]),
                None,
            ),
            (
                json!([{"method":"item/completed","params":{"sessionId":"$sessionId","item":{"turnId":"$turnId","itemId":"i","kind":"agentMessage","text":"bad"}}},{"method":"turn/completed","params":{"sessionId":"$sessionId","turnId":"$turnId","terminal":"completed"}}]),
                Some("invalid structured output"),
            ),
            (
                json!([{"method":"approval/requested","params":{"sessionId":"$sessionId","approvalId":"a","currentRequirementId":"r","availableChoices":[{"choiceId":"no","decision":"denied"}]}}]),
                Some("interactive action"),
            ),
            (
                json!([{"method":"userInput/requested","params":{"sessionId":"$sessionId","userInputId":"u"}}]),
                Some("interactive action"),
            ),
            (
                json!([{"method":"turn/completed","params":{"sessionId":"$sessionId","turnId":"$turnId","terminal":"failed","error":{"kind":"authRequired"}}}]),
                Some("not signed in"),
            ),
            (
                json!([{"method":"turn/completed","params":{"sessionId":"$sessionId","turnId":"$turnId","terminal":"failed","error":{"quota":{}}}}]),
                Some("usage limit"),
            ),
        ];
        for (frames, error) in cases {
            std::fs::write(
                &scenario,
                json!({"after":{"turn/start":[frames]}}).to_string(),
            )
            .unwrap();
            let result = generate_text(&launch, request.clone()).await;
            if let Some(error) = error {
                assert!(result.unwrap_err().to_string().contains(error));
            } else {
                assert_eq!(result.unwrap(), json!({"ok":true}));
            }
        }
        let frames = std::fs::read_to_string(&log).unwrap();
        assert!(frames.contains("approval/decide"));
        assert!(frames.contains("userInput/cancel"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
