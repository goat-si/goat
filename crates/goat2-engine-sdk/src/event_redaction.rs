//! Secret redaction for engine events and diagnostics.
//!
//! Combines per-session exact-match secrets (`spec.mcp.bearer_token`, `spec.external_mcp_servers`
//! redactable secrets including bare bearer tokens >= 8 chars, `target.server_password`, and
//! optional private `target.home`) with the shared `goat2-secret-redaction` ruleset via
//! [ToolRedaction], plus chunk-boundary-aware holdback for streaming `TextDelta` / `ContentDelta`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{
    CommandAction, ContentStreamKind, ItemId, ProviderFailure, TurnItem, TurnItemBody,
};
use goat2_engine_api::tool_redaction::scrub_unified_patch_with;
use goat2_engine_api::{
    EngineEvent, ResolvedExternalMcpServer, SessionSpec, SteerStatus, SubagentUpdateDetail,
    ToolRedaction, TurnOutcome,
};

/// Shared per-session secret redactor for engine replies, errors, logs, and events.
#[derive(Debug, Clone, Default)]
pub struct EngineRedaction {
    tool_redaction: ToolRedaction,
}

impl EngineRedaction {
    /// Collect all session-owned secrets (GOAT MCP bearer token, redactable external MCP secrets +
    /// bare bearer tokens >= 8 chars, external server password, and optional private instance home).
    pub fn from_spec(spec: &SessionSpec) -> Self {
        Self::from_spec_with(spec, &[])
    }

    /// [Self::from_spec] plus further exact-match secrets (the native Muse driver adds the launch
    /// environment's secret-named values the engine helper's own redactor collected, redact.ts).
    pub(crate) fn from_spec_with(spec: &SessionSpec, more: &[String]) -> Self {
        let mut extra: Vec<String> = more.to_vec();
        for value in spec
            .external_mcp_servers
            .iter()
            .flat_map(ResolvedExternalMcpServer::redactable_secret_values)
        {
            extra.push(value.to_owned());
            let trimmed = value.trim();
            // Byte 7 can fall inside a multibyte character: never slice there.
            if trimmed
                .get(..7)
                .is_some_and(|head| head.eq_ignore_ascii_case("bearer "))
                && let Some(token) = trimmed
                    .get(7..)
                    .and_then(|rest| rest.split_whitespace().next())
                && token.len() >= 8
            {
                extra.push(token.to_owned());
            }
        }
        if let Some(password) = spec
            .instance
            .as_ref()
            .and_then(|target| target.server_password.as_deref())
            .filter(|pw| !pw.is_empty())
        {
            extra.push(password.to_owned());
        }
        let bearer = if spec.mcp.bearer_token.trim().is_empty() {
            ""
        } else {
            spec.mcp.bearer_token.as_str()
        };
        let home = spec
            .instance
            .as_ref()
            .and_then(|target| target.home.as_deref());
        let tool_redaction =
            ToolRedaction::new(bearer, home).with_extra_secrets(extra.iter().map(String::as_str));
        Self { tool_redaction }
    }

    /// Redactor for non-session helper RPCs (`probe`, `generate_text`) that carry `server_password`.
    pub fn from_server_password(server_password: Option<&str>, home: Option<&Path>) -> Self {
        let extra = server_password.into_iter().filter(|pw| !pw.is_empty());
        let tool_redaction = ToolRedaction::new("", home).with_extra_secrets(extra);
        Self { tool_redaction }
    }

    /// Include additional runtime-generated credentials in exact-match redaction.
    pub fn with_extra_secrets<'a>(mut self, secrets: impl IntoIterator<Item = &'a str>) -> Self {
        self.tool_redaction = self.tool_redaction.with_extra_secrets(secrets);
        self
    }

    pub fn scrub_text(&self, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        self.tool_redaction.scrub_text(text)
    }

    pub fn scrub_string_in_place(&self, value: &mut String) {
        if value.is_empty() {
            return;
        }
        let scrubbed = self.scrub_text(value);
        if scrubbed != *value {
            *value = scrubbed;
        }
    }

    pub fn scrub_opt_string(&self, value: &mut Option<String>) {
        if let Some(text) = value.as_mut() {
            self.scrub_string_in_place(text);
        }
    }

    /// Replace only exact session secrets in an optional URL so OAuth authorize URLs keep their
    /// query parameters while never echoing session bearer tokens or server passwords.
    pub fn replace_exact_opt(&self, value: &mut Option<String>) {
        if let Some(text) = value.as_mut()
            && !text.is_empty()
            && !self.tool_redaction.needles().is_empty()
        {
            let replaced = self.tool_redaction.replace_all(text);
            if replaced != *text {
                *text = replaced;
            }
        }
    }

    /// A unified patch, whose `-` and `+` would hide a key at the start of a line from the rules.
    fn scrub_opt_patch(&self, patch: &mut Option<String>) {
        if let Some(text) = patch.as_mut() {
            *text = scrub_unified_patch_with(text, |part| self.scrub_text(part));
        }
    }

    fn scrub_failure(&self, failure: &mut ProviderFailure) {
        self.scrub_string_in_place(&mut failure.message);
        self.scrub_opt_string(&mut failure.code);
        self.scrub_opt_string(&mut failure.log);
    }

    /// The texts of a subagent's detail. Its ids stay as they are: the host finds the task by them.
    fn scrub_subagent_detail(&self, detail: &mut SubagentUpdateDetail) {
        self.scrub_opt_string(&mut detail.last_tool_name);
        self.scrub_opt_string(&mut detail.last_tool_summary);
        self.scrub_opt_string(&mut detail.transcript_path);
        if let Some(workflow) = detail.workflow.as_mut() {
            workflow.for_each_text(|text| self.scrub_string_in_place(text));
        }
    }

    pub fn scrub_turn_item(&self, item: &mut TurnItem) {
        self.scrub_opt_string(&mut item.title);
        match &mut item.body {
            TurnItemBody::UserMessage { text, .. }
            | TurnItemBody::AssistantMessage { text, .. }
            | TurnItemBody::Reasoning { text, .. } => self.scrub_string_in_place(text),
            TurnItemBody::ProposedPlan { markdown, .. } => self.scrub_string_in_place(markdown),
            TurnItemBody::TodoList {
                steps, explanation, ..
            } => {
                for step in steps {
                    self.scrub_string_in_place(&mut step.text);
                }
                self.scrub_opt_string(explanation);
            }
            TurnItemBody::UserInputRequest { questions, .. } => {
                for question in questions {
                    self.scrub_string_in_place(&mut question.header);
                    self.scrub_string_in_place(&mut question.question);
                    for option in &mut question.options {
                        self.scrub_string_in_place(&mut option.label);
                        self.scrub_string_in_place(&mut option.description);
                    }
                }
            }
            TurnItemBody::ApprovalRequest {
                prompt,
                reason,
                options,
                ..
            } => {
                self.scrub_opt_string(prompt);
                self.scrub_opt_string(reason);
                if let Some(options) = options.as_mut() {
                    for option in options {
                        self.scrub_string_in_place(&mut option.label);
                        self.scrub_opt_string(&mut option.warning);
                    }
                }
            }
            TurnItemBody::FileChange {
                file_name,
                diff_str,
                patch,
                changes,
                ..
            } => {
                self.scrub_string_in_place(file_name);
                self.scrub_opt_patch(diff_str);
                self.scrub_opt_patch(patch);
                if let Some(changes) = changes.as_mut() {
                    for change in changes {
                        self.scrub_string_in_place(&mut change.path);
                        self.scrub_opt_string(&mut change.old_path);
                    }
                }
            }
            TurnItemBody::CommandExecution {
                input,
                command_actions,
                output,
                ..
            } => {
                self.scrub_string_in_place(input);
                self.scrub_opt_string(output);
                if let Some(actions) = command_actions.as_mut() {
                    for action in actions {
                        match action {
                            CommandAction::Read { path } => self.scrub_string_in_place(path),
                            CommandAction::List { path } => self.scrub_opt_string(path),
                            CommandAction::Search { query, path } => {
                                self.scrub_opt_string(query);
                                self.scrub_opt_string(path);
                            }
                        }
                    }
                }
            }
            TurnItemBody::WebSearch {
                patterns, results, ..
            } => {
                if let Some(patterns) = patterns.as_mut() {
                    for pattern in patterns {
                        self.scrub_string_in_place(pattern);
                    }
                }
                if let Some(results) = results.as_mut() {
                    for result in results {
                        self.scrub_opt_string(&mut result.title);
                        self.scrub_opt_string(&mut result.url);
                        self.scrub_opt_string(&mut result.snippet);
                    }
                }
            }
            TurnItemBody::FileSearch {
                pattern, results, ..
            } => {
                self.scrub_opt_string(pattern);
                if let Some(results) = results.as_mut() {
                    for result in results {
                        self.scrub_string_in_place(&mut result.file_name);
                        self.scrub_opt_string(&mut result.preview);
                    }
                }
            }
            TurnItemBody::DynamicTool {
                input,
                output,
                tool_summary,
                output_meta,
                ..
            } => {
                self.tool_redaction.scrub_output_value(input);
                if let Some(output) = output.as_mut() {
                    self.tool_redaction.scrub_output_value(output);
                }
                self.tool_redaction.scrub_output_meta(output_meta);
                self.scrub_opt_string(tool_summary);
            }
            TurnItemBody::Compaction { summary, .. } | TurnItemBody::Handoff { summary, .. } => {
                self.scrub_opt_string(summary);
            }
            TurnItemBody::SystemNotice { message, .. } => self.scrub_string_in_place(message),
            TurnItemBody::Error { failure, .. } => self.scrub_failure(failure),
            TurnItemBody::Subagent {
                prompt,
                progress,
                result,
                workflow,
                ..
            } => {
                self.scrub_string_in_place(prompt);
                self.scrub_opt_string(progress);
                self.scrub_opt_string(result);
                if let Some(workflow) = workflow.as_mut() {
                    workflow.for_each_text(|text| self.scrub_string_in_place(text));
                }
            }
            TurnItemBody::WorkspacePreparation { error, log, .. } => {
                self.scrub_string_in_place(error);
                self.scrub_opt_string(log);
            }
            TurnItemBody::Unknown(unknown) => {
                for value in unknown.fields.values_mut() {
                    self.tool_redaction.scrub_output_value(value);
                }
            }
            TurnItemBody::Checkpoint { .. }
            | TurnItemBody::ThreadCreated { .. }
            | TurnItemBody::ScreenCell { .. } => {}
        }
    }
}

struct PendingDelta {
    turn_id: String,
    stream_kind: Option<ContentStreamKind>,
    text: String,
}

/// Stateful per-stream event redactor with chunk-boundary prefix holdback for streaming deltas.
pub struct EngineEventRedactor {
    redaction: Arc<EngineRedaction>,
    pending_deltas: HashMap<ItemId, PendingDelta>,
}

impl EngineEventRedactor {
    pub fn new(redaction: Arc<EngineRedaction>) -> Self {
        Self {
            redaction,
            pending_deltas: HashMap::new(),
        }
    }

    pub fn scrub_text(&self, text: &str) -> String {
        self.redaction.scrub_text(text)
    }

    pub fn apply(&mut self, event: EngineEvent) -> Vec<EngineEvent> {
        let mut out = Vec::with_capacity(2);
        match event {
            EngineEvent::TextDelta {
                turn_id,
                item_id,
                text,
            } => self.push_delta_event(turn_id, item_id, None, text, &mut out),
            EngineEvent::ContentDelta {
                turn_id,
                item_id,
                stream_kind,
                text,
            } => self.push_delta_event(turn_id, item_id, Some(stream_kind), text, &mut out),
            EngineEvent::ItemStarted { turn_id, mut item } => {
                self.redaction.scrub_turn_item(&mut item);
                out.push(EngineEvent::ItemStarted { turn_id, item });
            }
            EngineEvent::ItemCompleted {
                turn_id,
                mut item,
                locator,
            } => {
                self.flush_pending_delta(&item.id, &mut out);
                self.redaction.scrub_turn_item(&mut item);
                out.push(EngineEvent::ItemCompleted {
                    turn_id,
                    item,
                    locator,
                });
            }
            EngineEvent::RequestOpened {
                turn_id,
                key,
                item_id,
                kind,
                mut summary,
                mut item,
            } => {
                self.redaction.scrub_string_in_place(&mut summary);
                if let Some(item) = item.as_deref_mut() {
                    self.redaction.scrub_turn_item(item);
                }
                out.push(EngineEvent::RequestOpened {
                    turn_id,
                    key,
                    item_id,
                    kind,
                    summary,
                    item,
                });
            }
            EngineEvent::SessionRequestOpened {
                key,
                item_id,
                kind,
                mut summary,
                mut item,
            } => {
                self.redaction.scrub_string_in_place(&mut summary);
                if let Some(item) = item.as_deref_mut() {
                    self.redaction.scrub_turn_item(item);
                }
                out.push(EngineEvent::SessionRequestOpened {
                    key,
                    item_id,
                    kind,
                    summary,
                    item,
                });
            }
            EngineEvent::ContinuationRequested { key, mut text, .. } => {
                self.redaction.scrub_string_in_place(&mut text);
                out.push(EngineEvent::ContinuationRequested {
                    key,
                    text,
                    trigger: None,
                });
            }
            EngineEvent::AuthRequired {
                key,
                turn_id,
                mut url,
                mut message,
            } => {
                self.redaction.replace_exact_opt(&mut url);
                self.redaction.scrub_string_in_place(&mut message);
                out.push(EngineEvent::AuthRequired {
                    key,
                    turn_id,
                    url,
                    message,
                });
            }
            EngineEvent::SubagentUpdate {
                turn_id,
                subagent_id,
                status,
                mut title,
                mut progress,
                mut detail,
            } => {
                self.redaction.scrub_opt_string(&mut title);
                self.redaction.scrub_opt_string(&mut progress);
                if let Some(detail) = detail.as_deref_mut() {
                    self.redaction.scrub_subagent_detail(detail);
                }
                out.push(EngineEvent::SubagentUpdate {
                    turn_id,
                    subagent_id,
                    status,
                    title,
                    progress,
                    detail,
                });
            }
            EngineEvent::ProviderRetry {
                turn_id,
                mut failure,
                retry,
            } => {
                self.redaction.scrub_failure(&mut failure);
                out.push(EngineEvent::ProviderRetry {
                    turn_id,
                    failure,
                    retry,
                });
            }
            EngineEvent::SteerUpdated {
                turn_id,
                input_ids,
                mut status,
            } => {
                if let SteerStatus::Cancelled { reason } = &mut status {
                    self.redaction.scrub_string_in_place(reason);
                }
                out.push(EngineEvent::SteerUpdated {
                    turn_id,
                    input_ids,
                    status,
                });
            }
            EngineEvent::TurnFinished {
                turn_id,
                mut outcome,
            } => {
                self.flush_all_pending_deltas(&mut out);
                if let TurnOutcome::Failed { reason } = &mut outcome {
                    self.redaction.scrub_string_in_place(reason);
                }
                out.push(EngineEvent::TurnFinished { turn_id, outcome });
            }
            EngineEvent::UsageLimited {
                turn_id,
                mut message,
                reset_at,
            } => {
                self.redaction.scrub_string_in_place(&mut message);
                out.push(EngineEvent::UsageLimited {
                    turn_id,
                    message,
                    reset_at,
                });
            }
            EngineEvent::Exited { mut reason } => {
                self.flush_all_pending_deltas(&mut out);
                self.redaction.scrub_string_in_place(&mut reason);
                out.push(EngineEvent::Exited { reason });
            }
            // Model text shown to the person: scrubbed like any other output.
            EngineEvent::PromptSuggestion { turn_id, mut text } => {
                self.redaction.scrub_string_in_place(&mut text);
                out.push(EngineEvent::PromptSuggestion { turn_id, text });
            }
            EngineEvent::GoalUpdated { mut goal } => {
                if let Some(goal) = &mut goal {
                    self.redaction.scrub_string_in_place(&mut goal.objective);
                    self.redaction.scrub_opt_string(&mut goal.last_check);
                }
                out.push(EngineEvent::GoalUpdated { goal });
            }
            other => out.push(other),
        }
        out
    }

    fn flush_pending_delta(&mut self, item_id: &ItemId, out: &mut Vec<EngineEvent>) {
        if let Some(pending) = self.pending_deltas.remove(item_id) {
            let text = self.redaction.scrub_text(&pending.text);
            if !text.is_empty() {
                emit_delta(
                    pending.turn_id,
                    item_id.clone(),
                    pending.stream_kind,
                    text,
                    out,
                );
            }
        }
    }

    fn flush_all_pending_deltas(&mut self, out: &mut Vec<EngineEvent>) {
        let keys: Vec<ItemId> = self.pending_deltas.keys().cloned().collect();
        for key in keys {
            self.flush_pending_delta(&key, out);
        }
    }

    fn push_delta_event(
        &mut self,
        turn_id: String,
        item_id: ItemId,
        stream_kind: Option<ContentStreamKind>,
        text: String,
        out: &mut Vec<EngineEvent>,
    ) {
        if is_sign_of_life(stream_kind.as_ref(), &text) {
            emit_delta(turn_id, item_id, stream_kind, text, out);
            return;
        }
        let needles = self.redaction.tool_redaction.needles();
        if needles.is_empty() {
            let scrubbed = self.redaction.scrub_text(&text);
            if !scrubbed.is_empty() {
                emit_delta(turn_id, item_id, stream_kind, scrubbed, out);
            }
            return;
        }
        let entry = self
            .pending_deltas
            .entry(item_id.clone())
            .or_insert_with(|| PendingDelta {
                turn_id: turn_id.clone(),
                stream_kind,
                text: String::new(),
            });
        if entry.stream_kind != stream_kind {
            let prev = std::mem::replace(
                entry,
                PendingDelta {
                    turn_id: turn_id.clone(),
                    stream_kind,
                    text: String::new(),
                },
            );
            let flushed = self.redaction.scrub_text(&prev.text);
            if !flushed.is_empty() {
                emit_delta(
                    prev.turn_id,
                    item_id.clone(),
                    prev.stream_kind,
                    flushed,
                    out,
                );
            }
        }
        let mut combined = String::with_capacity(entry.text.len() + text.len());
        combined.push_str(&entry.text);
        combined.push_str(&text);
        // Replace exact session needles first, then hold back any suffix matching a proper prefix
        // of an exact needle before applying generic pattern redaction to the emitted prefix.
        let replaced = self.redaction.tool_redaction.replace_all(&combined);
        let hold = secret_prefix_holdback(&replaced, needles);
        let emit_len = replaced.len() - hold;
        let emit_text = if emit_len > 0 {
            goat2_secret_redaction::redact_text(&replaced[..emit_len])
        } else {
            String::new()
        };
        if let Some(entry) = self.pending_deltas.get_mut(&item_id) {
            entry.turn_id = turn_id.clone();
            entry.text = replaced[emit_len..].to_owned();
            if entry.text.is_empty() {
                self.pending_deltas.remove(&item_id);
            }
        }
        if !emit_text.is_empty() {
            emit_delta(turn_id, item_id, stream_kind, emit_text, out);
        }
    }
}

/// An empty reasoning delta carries nothing to redact and shows that the model still thinks. Text
/// that is held back stays held.
fn is_sign_of_life(kind: Option<&ContentStreamKind>, text: &str) -> bool {
    text.is_empty() && kind == Some(&ContentStreamKind::ReasoningText)
}

fn emit_delta(
    turn_id: String,
    item_id: ItemId,
    stream_kind: Option<ContentStreamKind>,
    text: String,
    out: &mut Vec<EngineEvent>,
) {
    out.push(match stream_kind {
        None => EngineEvent::TextDelta {
            turn_id,
            item_id,
            text,
        },
        Some(stream_kind) => EngineEvent::ContentDelta {
            turn_id,
            item_id,
            stream_kind,
            text,
        },
    });
}

/// Byte length of the longest suffix of `text` that matches a proper prefix of any needle.
fn secret_prefix_holdback(text: &str, needles: &[(String, &'static str)]) -> usize {
    let mut hold = 0usize;
    let text_bytes = text.as_bytes();
    for (needle, _) in needles {
        let needle_bytes = needle.as_bytes();
        let max_len = text_bytes.len().min(needle_bytes.len().saturating_sub(1));
        for len in (hold + 1..=max_len).rev() {
            let start = text_bytes.len() - len;
            if text.is_char_boundary(start) && text_bytes[start..] == needle_bytes[..len] {
                hold = len;
                break;
            }
        }
    }
    hold
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_secrets_are_redacted_from_logs_and_split_streams() {
        let secret = "random-server-password-12345";
        let redaction = Arc::new(EngineRedaction::default().with_extra_secrets([secret]));
        assert!(!redaction.scrub_text(secret).contains(secret));
        let mut redactor = EngineEventRedactor::new(redaction);
        let event = |text: &str| EngineEvent::TextDelta {
            turn_id: "turn".into(),
            item_id: "item".into(),
            text: text.into(),
        };
        let mut output = redactor.apply(event("random-server-"));
        output.extend(redactor.apply(event("password-12345")));
        output.extend(redactor.apply(EngineEvent::TurnFinished {
            turn_id: "turn".into(),
            outcome: TurnOutcome::Done,
        }));
        let text: String = output
            .into_iter()
            .filter_map(|event| match event {
                EngineEvent::TextDelta { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert!(!text.contains(secret));
        assert!(text.contains("[redacted]"));
    }

    /// Muse and OpenCode both send their stream through this redactor.
    #[test]
    fn an_empty_reasoning_delta_passes_and_keeps_held_text() {
        let secret = "random-server-password-12345";
        for redaction in [
            EngineRedaction::default(),
            EngineRedaction::default().with_extra_secrets([secret]),
        ] {
            let mut redactor = EngineEventRedactor::new(Arc::new(redaction));
            let reasoning = |text: &str| EngineEvent::ContentDelta {
                turn_id: "turn".into(),
                item_id: "item".into(),
                stream_kind: ContentStreamKind::ReasoningText,
                text: text.into(),
            };
            assert_eq!(redactor.apply(reasoning("")), vec![reasoning("")]);
            let mut out = redactor.apply(reasoning("random-server-"));
            out.extend(redactor.apply(reasoning("")));
            out.extend(redactor.apply(reasoning("password-1234 no")));
            let text: String = out
                .iter()
                .map(|event| match event {
                    EngineEvent::ContentDelta { text, .. } => text.as_str(),
                    other => panic!("{other:?}"),
                })
                .collect();
            assert_eq!(text, "random-server-password-1234 no");
            let empty = EngineEvent::TextDelta {
                turn_id: "turn".into(),
                item_id: "text".into(),
                text: String::new(),
            };
            assert!(redactor.apply(empty).is_empty(), "only reasoning says so");
        }
    }

    #[test]
    fn a_multibyte_external_secret_does_not_break_the_bearer_split() {
        use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer};
        let mut headers = std::collections::BTreeMap::new();
        headers.insert("Authorization".to_string(), "é".repeat(8));
        let mut spec = SessionSpec::new(
            goat2_contracts::ThreadId::from("t"),
            goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "muse".into(),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: "muse".into(),
                    model: "m".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                cwd: "/tmp".into(),
            },
            goat2_engine_api::McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "tok".into(),
            },
        );
        spec.external_mcp_servers.push(ResolvedExternalMcpServer {
            name: "ext".into(),
            provider_name: "ext".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://e".into(),
                headers,
            },
        });
        let redaction = EngineRedaction::from_spec(&spec);
        assert!(!redaction.scrub_text(&"é".repeat(8)).contains('é'));
    }

    #[test]
    fn scrub_event_redacts_secrets_in_usage_limited() {
        let secret = "super-secret-helper-token-1234";
        let redaction = Arc::new(EngineRedaction::from_server_password(Some(secret), None));
        let mut redactor = EngineEventRedactor::new(redaction);
        let ev = EngineEvent::UsageLimited {
            turn_id: Some("turn-1".into()),
            message: format!("Usage limit reached for {secret}"),
            reset_at: Some("2027-01-15T10:00:00.000Z".into()),
        };
        let out = redactor.apply(ev);
        assert_eq!(out.len(), 1);
        let EngineEvent::UsageLimited {
            message, reset_at, ..
        } = &out[0]
        else {
            panic!("expected UsageLimited");
        };
        assert!(!message.contains(secret), "{message}");
        assert_eq!(reset_at.as_deref(), Some("2027-01-15T10:00:00.000Z"));
    }

    /// OmO reports a subagent's detail; every driver can report a retry.
    #[test]
    fn a_retry_and_a_subagents_detail_pass_without_their_secrets() {
        let secret = "random-server-password-12345";
        let redaction = EngineRedaction::default().with_extra_secrets([secret]);
        let mut redactor = EngineEventRedactor::new(Arc::new(redaction));
        let mut workflow = goat2_contracts::WorkflowRunSnapshot::new(
            "task-1",
            goat2_contracts::WorkflowRunStatus::Running,
        );
        workflow.workflow_name = Some(format!("deploy {secret}"));
        let detail = SubagentUpdateDetail {
            parent_task_id: Some("task-0".into()),
            workflow: Some(workflow),
            last_tool_summary: Some(format!("curl {secret}")),
            tokens: Some(7),
            ..Default::default()
        };
        let mut out = redactor.apply(EngineEvent::SubagentUpdate {
            turn_id: None,
            subagent_id: "sub".into(),
            status: goat2_contracts::TurnItemStatus::Running,
            title: None,
            progress: None,
            detail: Some(Box::new(detail)),
        });
        let EngineEvent::SubagentUpdate {
            detail: Some(detail),
            ..
        } = &out[0]
        else {
            panic!("{out:?}");
        };
        assert_eq!(detail.parent_task_id.as_deref(), Some("task-0"));
        assert_eq!(detail.tokens, Some(7));
        assert_eq!(detail.last_tool_summary.as_deref(), Some("curl [redacted]"));
        out.extend(redactor.apply(EngineEvent::ProviderRetry {
            turn_id: "turn".into(),
            failure: ProviderFailure {
                class: goat2_contracts::ProviderFailureClass::ProviderError,
                message: format!("refused {secret}"),
                code: Some("overloaded".into()),
                retryable: Some(true),
                reset_at: None,
                log: Some(secret.into()),
            },
            retry: goat2_contracts::ProviderRetry {
                attempt: 1,
                max_attempts: None,
                retry_delay_ms: None,
            },
        }));
        let shown = format!("{out:?}");
        assert!(!shown.contains(secret), "{shown}");
        assert!(
            shown.contains("deploy [redacted]") && shown.contains("overloaded"),
            "{shown}"
        );
    }

    /// The rules do not match a key right after a dash, so a deleted line needs its prefix off.
    #[test]
    fn a_key_on_a_deleted_patch_line_is_redacted() {
        let key = "sk-proj-abcdefghijklmnopqrstuvwxyz0123456789";
        let mut patch = Some(format!("@@ -1 +1 @@\n-{key}\n+gone"));
        EngineRedaction::default().scrub_opt_patch(&mut patch);
        let patch = patch.unwrap();
        assert!(!patch.contains(key), "{patch}");
        assert!(
            patch.starts_with("@@ -1 +1 @@\n-") && patch.ends_with("\n+gone"),
            "{patch}"
        );
    }
}
