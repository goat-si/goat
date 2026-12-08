//! One-shot structured text generation over ACP for all ACP flavors (Grok, Antigravity, fx, and
//! ACP Registry agents), ported from GOAT v1 `AcpRegistryTextGeneration.ts`,
//! `GrokTextGeneration.ts`, and `AntigravityTextGeneration.ts` at `916b5ccc1b2`.
//!
//! Runs an ephemeral read-only ACP session inside an empty private temporary directory:
//! - No GOAT MCP servers (`mcp.url` empty).
//! - Permission requests are immediately cancelled, elicitations declined, and client filesystem /
//!   terminal / extension tool requests refused with `-32601` (`text_generation` mode in
//!   `Shared::on_request`).
//! - Calls `session/delete` (when advertised) and `shutdown` on completion.
//! - Dropping the future immediately kills the agent's process group (`AcpSession::kill_now`) and
//!   deletes the temporary working directory.
//! - Errors are fixed text only: never quote the prompt, raw model output, stderr, credentials,
//!   `cwd`, or home paths.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use goat2_contracts::{
    ContentStreamKind, EngineConfig, InputId, ModelSelection, ProviderOptionSelection,
    ProviderOptionSelectionValue, RuntimeMode, ThreadId, TurnItemBody,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineInput, EngineSession, McpEndpoint, ProviderTarget,
    RefusalReason, SessionSpec, TextGenerationRequest, TurnOutcome, TurnSettings,
};
use serde_json::Value;

use crate::engine::{AcpEngineFactory, AcpSession};

/// Cap streamed output to match v1 `AntigravityTextGeneration.ts` `MAX_OUTPUT_CHARS` (128 KiB).
const MAX_OUTPUT_BYTES: usize = 128 * 1024;
const DELETE_SESSION_TIMEOUT: Duration = Duration::from_secs(5);

/// Private empty working directory for one ACP text generation call; removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn create() -> std::io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        use std::hash::{BuildHasher, Hasher};
        let mut random = std::collections::hash_map::RandomState::new().build_hasher();
        random.write_u64(NEXT.fetch_add(1, Ordering::Relaxed));
        let name = format!(
            "goat2-acp-text-{}-{:016x}",
            std::process::id(),
            random.finish()
        );
        let dir = std::env::temp_dir().join(name);
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Ensures dropping/cancelling the `generate_text` future synchronously kills the ACP agent's
/// process group if graceful shutdown has not completed yet.
struct KillOnDrop(Option<AcpSession>);

impl KillOnDrop {
    fn new(session: AcpSession) -> Self {
        Self(Some(session))
    }

    fn session(&self) -> &AcpSession {
        self.0.as_ref().expect("session still active")
    }

    fn take(&mut self) -> Option<AcpSession> {
        self.0.take()
    }
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Some(session) = self.0.take() {
            session.kill_now();
        }
    }
}

/// Port of v1 `extractJsonObject` (`packages/shared/src/schemaJson.ts:187-233`).
pub(crate) fn extract_json_object(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return trimmed;
    }
    let Some(start) = trimmed.find('{') else {
        return trimmed;
    };
    let slice = &trimmed[start..];
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaping = false;
    for (idx, ch) in slice.char_indices() {
        if in_string {
            if escaping {
                escaping = false;
            } else if ch == '\\' {
                escaping = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return &slice[..=idx];
                }
            }
            _ => {}
        }
    }
    slice
}

fn provider_label(driver: &str) -> &'static str {
    match driver {
        "grok" => "Grok Agent",
        "antigravity" => "Antigravity",
        "fx" => "fx",
        _ => "ACP agent",
    }
}

/// [goat2_engine_api::EngineFactory::generate_text] for all ACP flavors.
pub async fn generate(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    request: TextGenerationRequest,
) -> Result<Value, EngineError> {
    let label = provider_label(factory.flavor().driver());
    let timeout = request.timeout;
    tokio::time::timeout(timeout, run(factory, target, request, label))
        .await
        .unwrap_or_else(|_| {
            Err(EngineError::Transport(format!(
                "{label} text generation timed out."
            )))
        })
}

async fn run(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    request: TextGenerationRequest,
    label: &'static str,
) -> Result<Value, EngineError> {
    let scratch = Scratch::create().map_err(|_| {
        EngineError::StartFailed(format!(
            "Failed to create temporary directory for {label} text generation."
        ))
    })?;

    let model = {
        let trimmed = request.model.trim();
        if trimmed.is_empty() {
            "default".to_owned()
        } else {
            trimmed.to_owned()
        }
    };
    let options = request
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|effort| !effort.is_empty())
        .map(|effort| {
            vec![ProviderOptionSelection {
                id: "reasoningEffort".into(),
                value: ProviderOptionSelectionValue::Text(effort.to_owned()),
            }]
        });
    let model_selection = ModelSelection {
        instance_id: target.instance_id.clone(),
        model,
        options,
    };

    let spec = SessionSpec {
        provider_catalog_epoch: 0,
        thread_id: request
            .thread_id
            .unwrap_or_else(|| ThreadId::new("acp-text-generation")),
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: target.instance_id.clone(),
            model_selection: model_selection.clone(),
            runtime_mode: RuntimeMode::ApprovalRequired,
            cwd: scratch.0.to_string_lossy().into_owned(),
        },
        resume: None,
        mcp: McpEndpoint {
            url: String::new(),
            bearer_token: String::new(),
        },
        host_generation: 0,
        process_generation: 0,
        instructions: None,
        instance: Some(target.clone()),
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        skills: Default::default(),
    };

    let started = factory
        .clone()
        .for_text_generation()
        .start_acp(spec)
        .await
        .map_err(|err| classify_start_error(err, label))?;

    let mut guard = KillOnDrop::new(started.session);
    let mut events = started.events;

    let prompt_text = if factory.flavor().driver() == "antigravity" {
        format!(
            "Use only the input below. Do not use tools, read or write files, run commands, or ask questions.\nReturn only the requested JSON object.\n\n{}",
            request.prompt
        )
    } else {
        request.prompt
    };

    let turn_result = guard
        .session()
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: InputId::new("text-gen-1"),
                text: prompt_text,
                attachments: Vec::new(),
            }],
            &TurnSettings {
                interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
                model_selection,
                runtime_mode: RuntimeMode::ApprovalRequired,
                run_id: None,
            },
        )
        .await;

    let turn_id = match turn_result {
        goat2_engine_api::TurnStartResult::Accepted { turn_id } => turn_id,
        goat2_engine_api::TurnStartResult::Declined { .. }
        | goat2_engine_api::TurnStartResult::RefusedUnowned { .. }
        | goat2_engine_api::TurnStartResult::Unknown { .. } => {
            teardown(&mut guard).await;
            drop(scratch);
            return Err(EngineError::Transport(format!(
                "{label} text generation failed to start."
            )));
        }
    };

    let mut streamed = String::new();
    let mut final_messages: Vec<String> = Vec::new();
    let mut outcome_error: Option<EngineError> = None;
    let mut tool_attempted = false;

    loop {
        match events.recv().await {
            Some(EngineEvent::TextDelta { text, .. }) => {
                if streamed.len().saturating_add(text.len()) > MAX_OUTPUT_BYTES {
                    outcome_error = Some(EngineError::Transport(format!(
                        "{label} text generation exceeded the output limit."
                    )));
                    break;
                }
                streamed.push_str(&text);
            }
            Some(EngineEvent::ContentDelta {
                stream_kind: ContentStreamKind::AssistantText,
                text,
                ..
            }) => {
                if streamed.len().saturating_add(text.len()) > MAX_OUTPUT_BYTES {
                    outcome_error = Some(EngineError::Transport(format!(
                        "{label} text generation exceeded the output limit."
                    )));
                    break;
                }
                streamed.push_str(&text);
            }
            Some(EngineEvent::ItemCompleted { item, .. }) => match item.body {
                TurnItemBody::AssistantMessage { text, .. } if !text.trim().is_empty() => {
                    final_messages.push(text);
                }
                TurnItemBody::CommandExecution { .. } | TurnItemBody::FileChange { .. } => {
                    tool_attempted = true;
                }
                _ => {}
            },
            Some(EngineEvent::AuthRequired { .. }) => {
                outcome_error = Some(EngineError::Refused {
                    reason: RefusalReason::Auth,
                    message: format!("{label} requires sign-in for text generation."),
                });
                break;
            }
            Some(EngineEvent::TurnFinished {
                turn_id: finished_id,
                outcome,
            }) if finished_id == turn_id => {
                match outcome {
                    TurnOutcome::Done => {}
                    TurnOutcome::Interrupted => {
                        outcome_error = Some(EngineError::Transport(format!(
                            "{label} text generation was cancelled."
                        )));
                    }
                    TurnOutcome::Failed { .. } => {
                        outcome_error = Some(EngineError::Transport(format!(
                            "{label} text generation failed."
                        )));
                    }
                }
                break;
            }
            Some(EngineEvent::Exited { .. }) | None => {
                outcome_error = Some(EngineError::Transport(format!(
                    "{label} exited before text generation completed."
                )));
                break;
            }
            _ => {}
        }
    }

    teardown(&mut guard).await;
    drop(scratch);

    if let Some(err) = outcome_error {
        return Err(err);
    }
    if tool_attempted {
        return Err(EngineError::Transport(format!(
            "{label} attempted tool work during text generation."
        )));
    }

    // Prefer the last completed assistant message, falling back to joined messages or streamed deltas.
    let raw = final_messages
        .last()
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            let trimmed = streamed.trim();
            (!trimmed.is_empty()).then_some(trimmed)
        })
        .unwrap_or("");

    if raw.is_empty() {
        return Err(EngineError::Transport(format!(
            "{label} returned empty output."
        )));
    }

    if let Ok(value) = serde_json::from_str::<Value>(extract_json_object(raw)) {
        return Ok(value);
    }
    if final_messages.len() > 1 {
        let joined = final_messages.join("\n");
        if let Ok(value) = serde_json::from_str::<Value>(extract_json_object(&joined)) {
            return Ok(value);
        }
    }
    Err(EngineError::Transport(format!(
        "{label} returned invalid structured output."
    )))
}

async fn teardown(guard: &mut KillOnDrop) {
    if let Some(session) = guard.0.as_ref() {
        // Keep `KillOnDrop` armed across `delete_session` and `shutdown` so cancellation or
        // timeout during teardown still kills the live ACP process group on drop.
        let _ = session.delete_session(DELETE_SESSION_TIMEOUT).await;
        session.shutdown().await;
    }
    let _ = guard.take();
}

fn classify_start_error(err: EngineError, label: &'static str) -> EngineError {
    match err {
        EngineError::Refused { reason, .. } => EngineError::Refused {
            reason,
            message: format!("{label} refused text generation."),
        },
        EngineError::Unavailable(_) => {
            EngineError::Unavailable(format!("{label} is unavailable for text generation."))
        }
        _ => EngineError::Transport(format!("{label} text generation failed to start.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_json_from_fenced_and_prose_replies() {
        assert_eq!(
            extract_json_object(
                "Sure!\n```json\n{\"title\":\"ACP {ok}\",\"needsRefinement\":false}\n```"
            ),
            r#"{"title":"ACP {ok}","needsRefinement":false}"#
        );
    }
}
