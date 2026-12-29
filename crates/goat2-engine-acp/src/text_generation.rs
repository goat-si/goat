//! One-shot structured text generation over ACP for all ACP flavors (Grok, Antigravity, fx, and
//! ACP Registry agents), ported from GOAT v1 `AcpRegistryTextGeneration.ts`,
//! `GrokTextGeneration.ts`, and `AntigravityTextGeneration.ts` at `916b5ccc1b2`.
//!
//! Runs an ephemeral read-only ACP session inside an empty private temporary directory:
//! - No GOAT MCP servers (`mcp.url` empty).
//! - Permission requests are immediately cancelled, elicitations declined, and client filesystem /
//!   terminal / extension tool requests refused with `-32601` (`text_generation` mode in
//!   `Shared::on_request`).
//! - Calls `session/delete` (when advertised) and `shutdown` on completion, then removes what an agent
//!   without `session/delete` left on disk for the session ([crate::disposable]).
//! - Dropping the future immediately kills the agent's process group (`AcpSession::kill_now`) and
//!   deletes the temporary working directory; the session's files go in the background.
//! - Errors are fixed text only: never quote the prompt, raw model output, stderr, credentials,
//!   `cwd`, or home paths.

use std::path::PathBuf;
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

use crate::disposable::DisposableOwner;
use crate::engine::{AcpEngineFactory, AcpSession};

/// Cap streamed output to match v1 `AntigravityTextGeneration.ts` `MAX_OUTPUT_CHARS` (128 KiB).
const MAX_OUTPUT_BYTES: usize = 128 * 1024;
const DELETE_SESSION_TIMEOUT: Duration = Duration::from_secs(5);

/// Private empty working directory for one ACP text generation call; removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn create(owner: &DisposableOwner) -> std::io::Result<Self> {
        let dir = std::env::temp_dir().join(format!("goat2-acp-text-{}", owner.token()));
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
struct KillOnDrop {
    session: AcpSession,
    owner: DisposableOwner,
    armed: bool,
}

impl KillOnDrop {
    fn new(session: AcpSession, owner: DisposableOwner) -> Self {
        Self {
            session,
            owner,
            armed: true,
        }
    }
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if self.armed {
            self.session.abandon_disposable(&self.owner);
        }
    }
}

/// Port of v1 `extractJsonObject` (`packages/shared/src/schemaJson.ts:187-233`), hardened to:
/// 1. Return the full trimmed response immediately when it already parses as a JSON object (so a
///    markdown fence embedded inside a JSON string field is never misread as an outer wrapper).
/// 2. Next inspect fenced code blocks (` ```json ` / ` ``` `) and return the first valid JSON object.
/// 3. Finally scan top-level balanced `{...}` spans (skipping braces inside prose like `{ok}`) and
///    return the first valid JSON object.
pub(crate) fn extract_json_object(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return trimmed;
    }
    if trimmed.starts_with('{')
        && matches!(serde_json::from_str::<Value>(trimmed), Ok(Value::Object(_)))
    {
        return trimmed;
    }
    if let Some(fenced) = extract_fenced_json_object(trimmed) {
        return fenced;
    }
    if let Some(scanned) = scan_first_valid_json_object(trimmed) {
        return scanned;
    }
    let Some(start) = trimmed.find('{') else {
        return trimmed;
    };
    balanced_brace_span(&trimmed[start..]).unwrap_or(&trimmed[start..])
}

fn balanced_brace_span(slice: &str) -> Option<&str> {
    if !slice.starts_with('{') {
        return None;
    }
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
                    return Some(&slice[..=idx]);
                }
            }
            _ => {}
        }
    }
    None
}

fn extract_fenced_json_object(trimmed: &str) -> Option<&str> {
    let mut cursor = 0usize;
    while let Some(rel_open) = trimmed[cursor..].find("```") {
        let open_idx = cursor + rel_open;
        let after_ticks = open_idx + 3;
        let Some(nl_rel) = trimmed[after_ticks..].find('\n') else {
            break;
        };
        let body_start = after_ticks + nl_rel + 1;
        let Some(close_rel) = trimmed[body_start..].find("```") else {
            break;
        };
        let body = trimmed[body_start..body_start + close_rel].trim();
        if body.starts_with('{')
            && matches!(serde_json::from_str::<Value>(body), Ok(Value::Object(_)))
        {
            return Some(body);
        }
        if let Some(inner) = scan_first_valid_json_object(body) {
            return Some(inner);
        }
        cursor = body_start + close_rel + 3;
    }
    None
}

fn scan_first_valid_json_object(text: &str) -> Option<&str> {
    let mut offset = 0usize;
    while let Some(rel) = text[offset..].find('{') {
        let start = offset + rel;
        if let Some(span) = balanced_brace_span(&text[start..]) {
            if matches!(serde_json::from_str::<Value>(span), Ok(Value::Object(_))) {
                return Some(span);
            }
            offset = start + 1;
        } else {
            break;
        }
    }
    None
}

fn provider_label(driver: &str) -> &'static str {
    match driver {
        "grok" => "Grok Agent",
        "antigravity" => "Antigravity",
        "fx" => "fx",
        "aside" => "Aside",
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
    let owner = DisposableOwner::new();
    let scratch = Scratch::create(&owner).map_err(|_| {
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
            additional_workspace_roots: None,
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
        prompt_suggestions: false,
        vault_fence: None,
        skills: Default::default(),
    };

    let started = factory
        .clone()
        .for_text_generation()
        .for_disposable(&owner)
        .start_acp(spec)
        .await
        .map_err(|err| classify_start_error(err, label))?;

    let guard = KillOnDrop::new(started.session, owner);
    let mut events = started.events;

    let prompt_with_schema = format_prompt_with_schema(&request.prompt, &request.output_schema);
    let prompt_text = factory.flavor().text_generation_prompt(prompt_with_schema);

    let turn_result = guard
        .session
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
            teardown(guard).await;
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
    let mut refused = false;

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
                TurnItemBody::Error { failure, .. } => {
                    refused |= failure.code.as_deref() == Some(goat2_engine_api::POLICY_REFUSAL);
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
                    TurnOutcome::Failed { .. } if refused => {
                        outcome_error = Some(EngineError::Refused {
                            reason: RefusalReason::Policy,
                            message: goat2_engine_api::policy_refusal_message(label),
                        });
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

    teardown(guard).await;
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

async fn teardown(mut guard: KillOnDrop) {
    // Keep `KillOnDrop` armed across `delete_session` and `shutdown` so cancellation or
    // timeout during teardown still kills the live ACP process group on drop.
    let _ = guard.session.delete_session(DELETE_SESSION_TIMEOUT).await;
    guard.session.end_disposable(&guard.owner).await;
    guard.armed = false;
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

fn format_prompt_with_schema(prompt: &str, output_schema: &Value) -> String {
    if output_schema.as_object().is_some_and(|obj| !obj.is_empty())
        && let Ok(schema_json) = serde_json::to_string(output_schema)
    {
        format!(
            "{prompt}\n\nRequired JSON output schema (return ONLY a single valid JSON object conforming to this schema, with no extra keys):\n{schema_json}"
        )
    } else {
        prompt.to_owned()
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

        // Raw JSON object whose string field contains a markdown ```json``` fence MUST return
        // the outer JSON object intact, not the inner fence!
        let raw_with_embedded_fence = r##"{"files":[{"path":"playbooks/a.md","proposed_content":"# Guide\n```json\n{\"inner\":1}\n```\n"}]}"##;
        let extracted = extract_json_object(raw_with_embedded_fence);
        let parsed: Value = serde_json::from_str(extracted).expect("outer JSON parses");
        assert!(
            parsed.get("files").is_some(),
            "must keep outer object: {parsed}"
        );

        // Prose with an invalid `{brace}` noise before a valid fenced JSON block still extracts the block.
        let prose_then_fence =
            "I checked {some note} and produced:\n```json\n{\"files\":[]}\n```\nDone.";
        assert_eq!(extract_json_object(prose_then_fence), r#"{"files":[]}"#);

        // Prose followed by a bare JSON object (no fence) extracts the balanced JSON object.
        let prose_then_bare = "Here is the output ({not json}):\n{\"files\":[{\"path\":\"USER.md\",\"proposed_content\":\"# User\"}]}";
        let parsed_bare: Value =
            serde_json::from_str(extract_json_object(prose_then_bare)).expect("bare JSON parses");
        assert_eq!(parsed_bare["files"][0]["path"], "USER.md");
    }

    #[test]
    fn prompt_embeds_output_schema_when_provided() {
        let schema = serde_json::json!({
            "type": "object",
            "required": ["files"]
        });
        let prompt = format_prompt_with_schema("Consolidate memory.", &schema);
        assert!(prompt.contains("\"required\""));
        assert!(prompt.contains("\"files\""));

        let empty = format_prompt_with_schema("Plain prompt.", &serde_json::json!({}));
        assert_eq!(empty, "Plain prompt.");
    }
}
