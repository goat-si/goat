//! The 11 Part 1 MCP paths' effects ([McpHost] for [Host]). Authority comes from the caller
//! (token -> thread -> active run): a thread may only send to, read, wait on and stop its own
//! children; a worker may not start children (depth 1); a parent runs up to its configured
//! concurrent child budget (default `DEFAULT_MAX_CHILDREN_PER_PARENT` = 32).

use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::limits::{
    BLOB_THRESHOLD_BYTES, NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS,
};
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    ChildStarted, EngineConfig, InputSource, ItemId, LogEvent, ParentRef,
    REQUEST_SECRET_DEFAULT_TIMEOUT_MS, RequestId, RequestKind, RequestOpened, RequestOrigin,
    RequestOutcome, RequestResolved, RequestSecret, RequestSecretDelivery, RequestSecretInput,
    SecretDelivery, SecretRequestKind, SecretRequestKindKnown, StartMode, ThreadCard, ThreadId,
    ThreadKind, ThreadStatus, UserNotified,
};
use serde_json::json;

use super::actor::{InputAck, Msg, NewInput};
use super::commands::{NewThread, ask};
use super::{ChildOutcome, Host};
use crate::api::{
    AskKind, Caller, DecisionRequestArgs, ErrorCode, Handoff, HandoffObservation,
    HandoffWithdrawArgs, HtmlListArgs, HtmlRenderArgs, ListDetail, McpGrant, McpHost, NextCall,
    ProjectListArgs, QueuedRunStartArgs, ReportResultArgs, RequestAskArgs, SurfaceError,
    SurfaceResult, TaskCancelArgs, TaskReadArgs, ThreadListArgs, ThreadReadArgs, ThreadSearchArgs,
    ThreadSendArgs, ThreadStartMcpInput, ThreadStopArgs, ThreadUnwatchArgs, ThreadWaitArgs,
    UserSendArgs, WorkspaceListArgs, WorkspaceReadArgs, WorkspaceSearchArgs, WorkspaceWriteArgs,
};
use crate::mcp::outbound::MCP_LIST_PAGE_MAX_BYTES;
use crate::util::new_id;

// The rest of the MCP effects, by topic (PART_HOT W3 slice 2). Each module reads this one's names
// through `use super::*;` and its items are re-exported here, so `mcp_ops::<item>` paths hold.
mod access;
mod child_start;
mod child_wait;
mod inbox_watch;
mod organize;
mod screen_run;
mod summaries;
mod thread_list;
mod waits;
mod workspace;
pub(crate) use self::child_start::*;
#[cfg(test)]
use self::inbox_watch::*;
use self::screen_run::*;
use self::summaries::*;
use self::thread_list::*;
use self::workspace::*;

#[cfg(test)]
type PromotionRaceHook = (ThreadId, Box<dyn FnOnce() + Send>);
#[cfg(test)]
static PROMOTION_RACE_HOOK: std::sync::Mutex<Option<PromotionRaceHook>> =
    std::sync::Mutex::new(None);

#[cfg(test)]
fn run_promotion_race_hook(child: &ThreadId) {
    let hook = {
        let mut slot = PROMOTION_RACE_HOOK.lock().unwrap();
        if slot.as_ref().is_some_and(|(id, _)| id == child) {
            slot.take()
        } else {
            None
        }
    };
    if let Some((_, hook)) = hook {
        hook();
    }
}

fn mcp_command_key(caller: &Caller, path: &str, id: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(
        serde_json::to_vec(&(caller.thread_id.as_str(), path, id)).expect("serializable key"),
    );
    format!(
        "mcp-{}",
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

/// Closes a newly-opened waiting secret card if the `handoff.create` future is dropped before it
/// settles (v1 `SecretRequestTool.ts:194-199` `closeCard` on exit).
struct CloseSecretOnDrop<'a> {
    host: &'a Host,
    thread_id: &'a ThreadId,
    request_id: &'a RequestId,
    armed: bool,
}

impl Drop for CloseSecretOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed {
            super::secret_ledger::close_secret_request_if_open(
                self.host,
                self.thread_id,
                self.request_id,
                RequestOutcome::Cancel,
            );
        }
    }
}

// `outside_client_for_caller`, `is_plan_mode_key` and `is_plan_mode_option_id` live in goat2-host-ports (PART_HOT
// Wave 2 W2-ports): the MCP router checks external clients and Plan mode with them.
pub(crate) use goat2_host_ports::core::mcp_ops::outside_client_for_caller;

fn caller_bot_memory_scope(host: &Host, caller: &Caller) -> crate::memory::access::BotMemoryScope {
    let Some(card) = host.inner.store.card(&caller.thread_id) else {
        // Fail closed if a Bot/Worker caller's card cannot be loaded.
        return crate::memory::access::BotMemoryScope {
            bot_id: None,
            exclude_shared_memory: matches!(caller.kind, ThreadKind::Bot | ThreadKind::Worker),
        };
    };
    match super::actor::resolve_owning_bot_status(host, &card) {
        super::actor::OwningBotResolution::Found(bot) => {
            crate::memory::access::BotMemoryScope::for_bot(
                bot.bot_id.as_str(),
                !crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id)
                    .personal_memory,
            )
        }
        super::actor::OwningBotResolution::OrphanedBot => {
            // Fail closed for orphaned/deleted bot threads or workers whose bot lineage no longer
            // resolves to a live BotProfile.
            crate::memory::access::BotMemoryScope {
                bot_id: None,
                exclude_shared_memory: true,
            }
        }
        super::actor::OwningBotResolution::NotABot => {
            crate::memory::access::BotMemoryScope::default()
        }
    }
}

fn isolated_memory_denial(host: &Host, caller: &Caller) -> Option<SurfaceResult> {
    (!crate::bot::capabilities::personal_memory_access(host, &caller.thread_id)).then(|| {
        err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            "This thread cannot access personal memory.",
        )
    })
}

fn history_denial(host: &Host, caller: &Caller, target: &ThreadId) -> Option<SurfaceError> {
    (outside_client_for_caller(caller).is_none()
        && &caller.thread_id != target
        && !crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id)
            .history)
        .then(|| {
            SurfaceError::new(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot read other conversation history.",
                false,
            )
        })
}

fn command_surface(reply: crate::api::CommandReply) -> SurfaceResult {
    match reply {
        Ok(value) => SurfaceResult::ok(value),
        Err(error) => SurfaceError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: error.details,
        }
        .into(),
    }
}

fn err(code: ErrorCode, reason: &str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(code, reason, message, false)
}

/// Whether a thread's fold has nothing in flight for a reply wait: no run, and no input queued,
/// held for a resend, steering, steered, or starting a run.
fn fold_is_idle(fold: &goat2_contracts::Fold) -> bool {
    fold.active_run_id.is_none()
        && fold.queued_inputs.is_empty()
        && fold.held_inputs.is_empty()
        && fold.pending_steers.is_empty()
        && fold.steered_inputs.is_empty()
        && fold.starting_input_ids.is_empty()
}

fn internal(e: impl std::fmt::Display) -> SurfaceResult {
    err(ErrorCode::Internal, "internal", e.to_string())
}

/// A target actor's refusal of a `thread.send` (local or from a peer): an argument it could not
/// take is `invalid_params` / `invalid_request` / `payload_too_large` (nothing was written and the
/// thread still takes sends); anything else is `thread_not_sendable`.
pub(crate) fn thread_send_refusal(r: crate::core::actor::Refusal) -> SurfaceResult {
    use crate::api::Reason;
    match r.code {
        Reason::InvalidParams => err(ErrorCode::InvalidRequest, "invalid_params", r.message),
        Reason::InvalidRequest => err(ErrorCode::InvalidRequest, "invalid_request", r.message),
        Reason::PayloadTooLarge => err(ErrorCode::InvalidRequest, "payload_too_large", r.message),
        Reason::BrainFenced => err(ErrorCode::FailedPrecondition, "brain_fenced", r.message),
        _ => err(ErrorCode::Conflict, "thread_not_sendable", r.message),
    }
}

fn authorize_project_creator(caller: &Caller) -> Result<(), Box<SurfaceError>> {
    if caller.kind == ThreadKind::Bot {
        Ok(())
    } else {
        Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "bots_only",
            "Only bots can create projects",
            false,
        )))
    }
}

fn authorize_project_updater(caller: &Caller) -> Result<(), Box<SurfaceError>> {
    if caller.kind == ThreadKind::Bot {
        Ok(())
    } else {
        Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Only bots can update projects",
            false,
        )))
    }
}

/// The error inside an ownership refusal (ownership checks only return errors).
fn refusal(result: Box<SurfaceResult>) -> SurfaceError {
    match *result {
        SurfaceResult::Error { error } => error,
        _ => unreachable!("ownership checks only return errors"),
    }
}

fn outcome_json(o: &ChildOutcome) -> serde_json::Value {
    json!({
        "childThreadId": o.child_thread_id,
        "childRunId": o.child_run_id,
        "status": o.status,
        "summary": o.summary,
        "cursor": o.cursor,
    })
}

/// The thread an attachment call acts on: always the caller's own (an absent `threadId` or the
/// caller's). Any other thread, a child included, is not_available: moving an upload between
/// threads would take two thread locks, which the upload lock order forbids (lane E).
fn attachment_target(
    host: &Host,
    caller: &Caller,
    thread: Option<&ThreadId>,
) -> Result<ThreadId, Box<SurfaceError>> {
    if thread.is_some_and(|t| t != &caller.thread_id) {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::Unavailable,
            "not_available",
            "Attachments can be sent only to the calling thread; other threads are not available yet",
            false,
        )));
    }
    if host.inner.store.card(&caller.thread_id).is_none() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::NotFound,
            "thread_not_found",
            "calling thread not found",
            false,
        )));
    }
    Ok(caller.thread_id.clone())
}

const SUMMARY_LINE_MAX_CHARS: usize = 160;
/// Tries a reply inbox watch makes to read a thread log that fails (backing off 2, 4, 8 and 16 s)
/// before it files a `failed` delivery saying the reply could not be followed.
const INBOX_WATCH_ATTEMPTS: u32 = 5;
/// Initial and capped exponential backoff between remote Pen 2 `thread.wait` retries while a
/// remote thread is waiting in `needs_human`, preventing zero-backoff WS handshake hot-loops.
const REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_INITIAL: Duration = Duration::from_secs(2);
const REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_MAX: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug)]
struct RemoteMailboxWatchConfig {
    max_total: Duration,
    needs_human_initial_backoff: Duration,
    needs_human_max_backoff: Duration,
}

struct RemoteMailboxWatchTarget<'a> {
    peer_host: &'a str,
    peer_id: &'a str,
    remote_thread: &'a ThreadId,
    remote_input: &'a goat2_contracts::InputId,
    after_seq: u64,
    cfg: RemoteMailboxWatchConfig,
}

#[async_trait]
impl McpHost for Host {
    fn bot_proposals_enabled(&self) -> bool {
        self.options().bot_proposals_enabled
    }
    fn artifacts_enabled(&self) -> bool {
        self.artifact_store().is_some()
    }
    async fn provider_list(
        &self,
        caller: &Caller,
        args: crate::api::ProviderListArgs,
    ) -> SurfaceResult {
        use goat2_contracts::{
            ProviderOptionDescriptor, ServerProviderAuthStatus, ServerProviderState,
        };

        let search = match args.search.as_deref() {
            Some(value) if value.trim().is_empty() || value.trim().encode_utf16().count() > 200 => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "search must contain 1 to 200 characters",
                );
            }
            Some(value) => value.trim().to_lowercase(),
            None => String::new(),
        };
        let remote_target =
            match crate::control::remote_settings::resolve_target(self, args.host.as_deref()) {
                Ok(target) => target,
                Err(res) => return res,
            };
        let Some(card) = self.inner.store.card(&caller.thread_id) else {
            return err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            );
        };
        let (providers, remote_machine) = if let Some(remote) = remote_target {
            match crate::control::remote_settings::fetch_remote_providers(self, &remote).await {
                Ok((list, machine)) => (list, Some(machine)),
                Err(res) => return res,
            }
        } else {
            let Some(providers) = self
                .providers_ready(crate::providers::FIRST_LIST_WAIT)
                .await
            else {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "providers_unavailable",
                    "Provider checks are still running; call again in a minute",
                    true,
                );
            };
            (providers, None)
        };
        // Stored provider secrets. Values of at least MIN_SECRET_CHARS are redacted as
        // substrings everywhere in the answer. Shorter ones (saved before saves refused them)
        // would corrupt normal text as needles, so they are masked per field instead: a model,
        // option, choice or inherited value whose whole id, label or value EQUALS one is left
        // out (exact equality, never substrings), so a short secret is never echoed verbatim.
        let (mut secrets, short): (Vec<_>, Vec<_>) = self
            .inner
            .providers
            .redaction_values()
            .into_iter()
            .partition(|value| value.chars().count() >= crate::providers::MIN_SECRET_CHARS);
        secrets.sort_unstable_by_key(|value| std::cmp::Reverse(value.len()));
        let safe = |value: &str| {
            !short.iter().any(|s| s == value) && provider_redact(value, &secrets) == value
        };
        let inherited = &card.engine.model_selection;
        let descriptors = providers
            .iter()
            .find(|p| p.instance_id == inherited.instance_id)
            .and_then(|p| p.probe.models.iter().find(|m| m.slug == inherited.model))
            .and_then(|m| m.capabilities.as_ref())
            .and_then(|c| c.option_descriptors.as_ref());
        let inherited_options: Vec<_> = inherited
            .options
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|selection| {
                if !safe(&selection.id) || matches!(&selection.value, goat2_contracts::ProviderOptionSelectionValue::Text(value) if !safe(value)) { return false; }
                descriptors.is_some_and(|descriptors| {
                    descriptors.iter().any(|descriptor| match descriptor {
                        ProviderOptionDescriptor::Select { id, .. }
                        | ProviderOptionDescriptor::Boolean { id, .. } => id == &selection.id,
                    })
                })
            })
            .collect();
        let terms: Vec<_> = search.split_whitespace().collect();
        let rows: Vec<_> = providers.iter().filter(|provider| safe(provider.instance_id.as_str()) && safe(&provider.driver)).map(|provider| {
            let display_name = provider
                .display_name
                .as_deref()
                .filter(|name| !short.iter().any(|s| s == *name))
                .map(|name| provider_redact(name, &secrets));
            let provider_text = format!("{} {} {}", provider.instance_id, provider.driver, display_name.as_deref().unwrap_or("")).to_lowercase();
            let provider_words: Vec<_> = provider_text.split(|c: char| !c.is_alphanumeric()).chain(provider_text.split_whitespace()).collect();
            let model_safe = |model: &goat2_contracts::ServerProviderModel| {
                safe(&model.slug) && !short.iter().any(|s| s == &model.name)
            };
            let model_text = |model: &goat2_contracts::ServerProviderModel| {
                let name = provider_redact(&model.name, &secrets);
                let sub = model
                    .sub_provider
                    .as_deref()
                    .filter(|sp| !short.iter().any(|s| s == *sp))
                    .map(|sp| provider_redact(sp, &secrets))
                    .unwrap_or_default();
                format!("{} {} {}", model.slug, name, sub).to_lowercase()
            };
            let model_terms: Vec<_> = terms.iter().copied().filter(|term| {
                !provider_words.contains(term) && (!provider_text.contains(term) || provider.probe.models.iter().any(|model| model_safe(model) && model_text(model).contains(term)))
            }).collect();
            let mut listed = Vec::new();
            let mut omitted = if model_terms.is_empty() {
                let full = matches!(provider.driver.as_str(), "codex" | "claudeAgent" | "muse" | "grok");
                let mut current = 0;
                for model in &provider.probe.models {
                    let show_current = if model.is_legacy.unwrap_or(false) { false } else { current += 1; full || current <= 8 };
                    if show_current || model.is_custom || (provider.instance_id == inherited.instance_id && model.slug == inherited.model) {
                        listed.push(model);
                    }
                }
                provider.probe.models.len() - listed.len()
            } else {
                let matches: Vec<_> = provider.probe.models.iter().filter(|model| model_safe(model) && model_terms.iter().all(|term| model_text(model).contains(term))).collect();
                let exact = |model: &&goat2_contracts::ServerProviderModel| terms.iter().any(|term| model.slug.to_lowercase() == *term);
                listed.extend(matches.iter().copied().filter(exact));
                listed.extend(matches.iter().copied().filter(|model| !exact(model)).take(8));
                matches.len() - listed.len()
            };
            let before = listed.len();
            // The label is redacted as text below; a label equal to a short secret drops the model.
            listed.retain(|model| model_safe(model));
            omitted += before - listed.len();
            let models: Vec<_> = listed.iter().map(|model| {
                let mut row = json!({"id": model.slug});
                if model.name.to_lowercase() != model.slug.to_lowercase() { row["label"] = json!(model.name); }
                if model.is_custom { row["custom"] = json!(true); }
                if let Some(descriptors) = model.capabilities.as_ref().and_then(|c| c.option_descriptors.as_ref()).filter(|d| !d.is_empty()) {
                    let options: Vec<_> = descriptors.iter().filter(|descriptor| match descriptor {
                        ProviderOptionDescriptor::Select { id, options, .. } => safe(id) && options.iter().all(|choice| safe(&choice.id)),
                        ProviderOptionDescriptor::Boolean { id, .. } => safe(id),
                    }).map(|descriptor| match descriptor {
                        ProviderOptionDescriptor::Select { id, options, current_value, .. } => {
                            let mut value = json!({"id": id, "values": options.iter().map(|choice| &choice.id).collect::<Vec<_>>()});
                            if let Some(default) = current_value.as_ref().filter(|v| !v.is_empty() && options.iter().any(|choice| &choice.id == *v)).or_else(|| options.iter().find(|choice| choice.is_default == Some(true)).map(|choice| &choice.id)) { value["default"] = json!(default); }
                            value
                        }
                        ProviderOptionDescriptor::Boolean { id, current_value, .. } => {
                            let mut value = json!({"id": id, "values": [false, true]});
                            if let Some(default) = current_value { value["default"] = json!(default); }
                            value
                        }
                    }).collect();
                    row["options"] = json!(options);
                }
                row
            }).collect();
            let mut constraints = Vec::new();
            if remote_machine.is_none()
                && self.inner.providers.check_listed(provider.instance_id.as_str()).is_err()
            {
                constraints.push("Provider instance is not available.");
            }
            if !provider.enabled { constraints.push("Provider instance is disabled."); }
            else {
                if remote_machine.is_none()
                    && self.inner.providers.factory_for_start(provider.instance_id.as_str()).is_err()
                {
                    constraints.push("Provider driver is unavailable.");
                }
                if !provider.probe.installed { constraints.push("Provider executable is not installed."); }
                if provider.probe.status != ServerProviderState::Ready { constraints.push("Provider is not ready."); }
                if provider.probe.auth.status == ServerProviderAuthStatus::Unauthenticated { constraints.push("Provider is not authenticated."); }
            }
            if caller.kind == ThreadKind::Worker { constraints.push("A worker thread cannot start children."); }
            let can_run = constraints.is_empty();
            let mut row = json!({
                "providerInstanceId": provider.instance_id, "driverKind": provider.driver,
                "displayName": display_name, "models": models,
                "executionLocation": provider.capabilities.sessions.execution_location,
                "followUp": {"supported": provider.capabilities.sessions.follow_up.supported},
                "planMode": provider.plan_mode,
                "canRunChildTask": can_run, "canRunCrossProviderChildTask": can_run,
                "constraints": constraints,
            });
            if let Some(raw_reason) = &provider.capabilities.sessions.follow_up.reason
                && !short.iter().any(|s| s == raw_reason)
            {
                // Redact stored secrets first (before generic log redaction can chop them and
                // before truncation can cut through a secret and leave a prefix).
                let reason = crate::worktree::redact::redact_log_text(&provider_redact(
                    raw_reason, &secrets,
                ));
                let mut units = 0;
                let reason: String = reason
                    .chars()
                    .take_while(|c| {
                        units += c.len_utf16();
                        units <= 1000
                    })
                    .collect();
                if !short.contains(&reason) {
                    row["followUp"]["reason"] = json!(reason);
                }
            }
            if omitted > 0 { row["omittedModels"] = json!(omitted); }
            row
        }).collect();
        let mut answer = json!({
            "parentThreadId": card.id,
            "inheritedProviderInstanceId": safe(inherited.instance_id.as_str()).then_some(&inherited.instance_id),
            "inheritedModel": safe(&inherited.model).then_some(&inherited.model),
            "inheritedOptions": inherited_options,
            "runtimeMode": card.engine.runtime_mode,
            "interactionMode": if self.is_thread_in_plan_mode(&card.id) { "plan" } else { "default" },
            "providers": rows,
            "features": {"appOwnedSubagents": true, "asyncPolling": true, "cancellation": false,
                "batchThreadCreation": false, "threadManagement": true, "incrementalThreadRead": false,
                "scheduledTasks": false, "maxBatchThreads": 0, "taskForceStop": false}
        });
        if let Some(machine) = remote_machine {
            answer["machine"] = json!(machine);
        }
        redact_provider_value(&mut answer, &secrets);
        SurfaceResult::ok(answer)
    }

    async fn authorize_terminal_operate(
        &self,
        caller: &Caller,
        path: &str,
        handle: Option<&str>,
    ) -> Result<(), SurfaceResult> {
        super::mcp_terminal::authorize_operate(self, caller, path, handle).await
    }

    async fn terminal_list(
        &self,
        caller: &Caller,
        args: crate::api::TerminalListArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::list(self, caller, args).await
    }

    async fn terminal_read(
        &self,
        caller: &Caller,
        args: crate::api::TerminalReadArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::read(self, caller, args).await
    }

    async fn terminal_open(
        &self,
        caller: &Caller,
        args: crate::api::TerminalOpenArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::open(self, caller, args).await
    }

    async fn terminal_write(
        &self,
        caller: &Caller,
        args: crate::api::TerminalWriteArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::write(self, caller, args).await
    }

    async fn terminal_clear(
        &self,
        caller: &Caller,
        args: crate::api::TerminalHandleKeyedArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::clear(self, caller, args).await
    }

    async fn terminal_restart(
        &self,
        caller: &Caller,
        args: crate::api::TerminalHandleKeyedArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::restart(self, caller, args).await
    }

    async fn terminal_close(
        &self,
        caller: &Caller,
        args: crate::api::TerminalHandleKeyedArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::close(self, caller, args).await
    }

    async fn worktree_list(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeListArgs,
    ) -> SurfaceResult {
        // Only the caller's own thread or its own child (as workspace_root and thread.read):
        // another thread is refused before its card, project or worktree is read or git runs.
        let card = if outside_client_for_caller(caller).is_some() {
            let Some(id) = args.thread_id.as_ref() else {
                return err(
                    ErrorCode::InvalidRequest,
                    "target_required",
                    "Pass threadId: this MCP client is not running inside a GOAT thread.",
                );
            };
            match self.inner.store.card(id) {
                Some(card) => card,
                None => {
                    return err(ErrorCode::NotFound, "thread_not_found", "Thread not found");
                }
            }
        } else {
            match args.thread_id.as_ref() {
                Some(id) if id != &caller.thread_id => match self.own_child(caller, id) {
                    Ok(card) => card,
                    Err(refusal) => return *refusal,
                },
                _ => match self.inner.store.card(&caller.thread_id) {
                    Some(card) => card,
                    None => {
                        return err(ErrorCode::NotFound, "thread_not_found", "Thread not found");
                    }
                },
            }
        };
        let Some(project_id) = card.project_id.as_ref() else {
            return err(
                ErrorCode::NotFound,
                "project_not_found",
                "Project not found",
            );
        };
        let projects = match &self.inner.projects {
            Ok(projects) => projects,
            Err(_) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    "Projects service unavailable",
                );
            }
        };
        let Some(project) = projects.get(project_id, false) else {
            return err(
                ErrorCode::NotFound,
                "project_not_found",
                "Project not found",
            );
        };
        let root = project.workspace_root.as_str().to_owned();
        let has_worktree = card.workspace.as_ref().is_some_and(|w| {
            w.mode == goat2_contracts::ThreadEnvMode::Worktree
                || w.worktree_path
                    .as_deref()
                    .is_some_and(|p| !p.trim().is_empty())
        });
        let cwd = if has_worktree {
            match crate::worktree::wiring::resolve_thread_cwd(&card).await {
                Ok(path) => path,
                Err(e @ crate::worktree::wiring::WorktreeCwdError::WorktreeMissing { .. }) => {
                    return err(ErrorCode::Unavailable, "worktree_missing", e.to_string());
                }
                Err(e) => {
                    return err(
                        ErrorCode::Unavailable,
                        "workspace_unavailable",
                        e.to_string(),
                    );
                }
            }
        } else {
            root
        };
        let request = crate::vcs_refs::ListRefsRequest {
            cwd,
            query: args.query.map(|q| q.as_str().to_owned()),
            cursor: args.cursor,
            limit: args.limit,
            ref_kind: args.ref_kind,
            include_matching_remote_refs: args.include_matching_remote_refs.unwrap_or(false),
        };
        let listing_cwd = request.cwd.clone();
        match tokio::task::spawn_blocking(move || crate::vcs_refs::list_refs(&request)).await {
            Ok(Ok(result)) => {
                let mut value = json!(result);
                if result.is_repo {
                    let records = match crate::worktree::list::list_worktrees(
                        &crate::worktree::git::Git::default(),
                        "worktree.list",
                        std::path::Path::new(&listing_cwd),
                    )
                    .await
                    {
                        Ok(records) => records,
                        Err(error) => {
                            return err(
                                ErrorCode::Unavailable,
                                "refs_unavailable",
                                error.to_string(),
                            );
                        }
                    };
                    if let Some(refs) = value["refs"].as_array_mut() {
                        for reference in refs {
                            if reference["isRemote"] == true {
                                continue;
                            }
                            let Some(name) = reference["name"].as_str() else {
                                continue;
                            };
                            if let Some(record) = records.iter().find(|r| {
                                !r.prunable && r.branch.as_deref() == Some(name) && r.path.exists()
                            }) {
                                reference["worktreePath"] = json!(record.path);
                            }
                        }
                    }
                }
                SurfaceResult::ok(value)
            }
            Ok(Err(e)) => err(ErrorCode::Unavailable, "refs_unavailable", e.to_string()),
            Err(e) => err(ErrorCode::Unavailable, "refs_unavailable", e.to_string()),
        }
    }
    async fn worktree_inventory(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeInventoryArgs,
    ) -> SurfaceResult {
        let repo = args.repo.as_deref().map(std::path::Path::new);
        let ctx = match self.caller_inventory_context(caller, repo) {
            Ok(ctx) => ctx,
            Err(refusal) => return *refusal,
        };
        let git = crate::worktree::git::Git::default();
        match crate::worktree::inventory::scan(&git, &ctx, repo).await {
            Ok(facts) => {
                let entries: Vec<_> = facts.into_iter().map(|f| f.entry).collect();
                // Sent as the host serializes it: WorktreeMcpInventoryResult's ProjectText would
                // trim a real path that ends in a space (review P2). tests/mcp_worktree.rs checks
                // the shape still decodes as the contract type.
                SurfaceResult::ok(json!({"worktrees": entries}))
            }
            Err(error) => inventory_error(error),
        }
    }
    async fn authorize_worktree_remove(
        &self,
        caller: &Caller,
        _: &crate::api::WorktreeRemoveArgs,
    ) -> Result<(), SurfaceError> {
        self.authorize_worktree_remover(caller)
            .map_err(|error| *error)
    }
    async fn worktree_remove(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeRemoveArgs,
    ) -> SurfaceResult {
        use crate::worktree::remove_host::{
            RemoveRefusal, RemoveRequest, host_remove_worktree_with_path,
        };
        let _guard = match self.fence(caller).await {
            Ok(g) => g,
            Err(e) => return *e,
        };
        if let Err(e) = self.authorize_worktree_remover(caller) {
            return (*e).into();
        }
        let explicit_path = args.path.is_some();
        let mut selected_path = args.path;
        if let Some(id) = &args.thread_id {
            let target = self
                .inner
                .store
                .card(&ThreadId::from(id.as_str()))
                .and_then(|card| card.workspace)
                .and_then(|workspace| workspace.worktree_path);
            let Some(target) = target else {
                return err(
                    ErrorCode::NotFound,
                    "not_a_worktree",
                    "Thread has no worktree",
                );
            };
            let ctx = match crate::worktree::inventory::host_context(self) {
                Ok(ctx) => ctx,
                Err(error) => {
                    return err(
                        ErrorCode::Unavailable,
                        "not_available",
                        format!("{error:?}"),
                    );
                }
            };
            if !crate::worktree::directory::is_managed_worktree_path(
                std::path::Path::new(&target),
                &ctx.managed_roots,
            ) {
                return err(
                    ErrorCode::NotFound,
                    "not_a_worktree",
                    "Thread worktree is outside managed worktrees",
                );
            }
            selected_path = Some(target);
        }
        let ctx = match crate::worktree::inventory::host_context(self) {
            Ok(ctx) => ctx,
            Err(error) => {
                return err(
                    ErrorCode::Unavailable,
                    "not_available",
                    format!("{error:?}"),
                );
            }
        };
        let target = selected_path.as_deref().map(std::path::Path::new);
        let facts = match crate::worktree::inventory::scan(
            &crate::worktree::git::Git::default(),
            &ctx,
            None,
        )
        .await
        {
            Ok(facts) => facts,
            Err(error) => {
                return err(
                    ErrorCode::Unavailable,
                    "not_available",
                    format!("{error:?}"),
                );
            }
        };
        let real =
            |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let selected =
            target.and_then(|path| facts.iter().find(|f| real(&f.entry.path) == real(path)));
        if selected.is_none() {
            return err(
                ErrorCode::NotFound,
                "not_a_worktree",
                "Not a worktree of a GOAT project",
            );
        }
        if explicit_path
            && let (Some(path), Some(facts)) = (target, selected)
            && path != facts.entry.path
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_request",
                format!(
                    "{} is an alias of the worktree at {}. Pass the worktree's own path.",
                    path.display(),
                    facts.entry.path.display()
                ),
            );
        }
        let bound: Vec<_> = selected
            .into_iter()
            .flat_map(|f| &f.entry.threads)
            .filter(|t| !t.archived)
            .map(|t| t.thread_id.clone())
            .collect();
        let request = RemoveRequest {
            path: selected.map(|facts| facts.entry.path.clone()),
            thread_id: None,
            force: args.force.unwrap_or(false),
            delete_branch: args.delete_branch.unwrap_or(false),
            delete_unsaved_branch: args.delete_unsaved_branch.unwrap_or(false),
            cleanup: false,
            // P5-W's host receipt is for the UI's keyed command; MCP settles through its own
            // durable router key (a removal stopped mid-way replays as unknown from that row).
            pending: None,
        };
        // Right before the removal: the Pool brain deadline of this call still holds.
        if let Some(refusal) = crate::bot::pool_brain::call_deadline_refusal() {
            return refusal;
        }
        match host_remove_worktree_with_path(self, &request).await {
            Ok((path, result)) => {
                let mut value = json!(result);
                value["path"] = json!(path);
                if !bound.is_empty() {
                    let branch = if result.branch_deleted {
                        "was deleted"
                    } else if result.branch.is_some() {
                        "was kept"
                    } else {
                        "was absent"
                    };
                    let ids = bound.join(", ");
                    let subject = if ids.encode_utf16().count() > 700 {
                        format!("{} bound threads still point", bound.len())
                    } else {
                        format!("Thread {ids} still points")
                    };
                    value["notes"].as_array_mut().expect("notes array").push(json!(format!(
                        "{subject} at this path; the removed worktree's branch {branch}. Restore the checkout before running the thread again."
                    )));
                }
                SurfaceResult::ok(value)
            }
            Err(e) => {
                let (code, reason, message) = match e {
                    e @ RemoveRefusal::RemoteBranchDeletionUnsupported => (
                        ErrorCode::FailedPrecondition,
                        "remote_branch_delete_unsupported",
                        e.message().to_owned(),
                    ),
                    RemoveRefusal::Busy(m) => (ErrorCode::FailedPrecondition, "busy", m),
                    RemoveRefusal::MainCheckout(m) => {
                        (ErrorCode::FailedPrecondition, "main_checkout", m)
                    }
                    RemoveRefusal::ProjectFolder(m) => {
                        (ErrorCode::FailedPrecondition, "project_folder", m)
                    }
                    RemoveRefusal::UnsavedWork(m) => {
                        (ErrorCode::FailedPrecondition, "unsaved_work", m)
                    }
                    RemoveRefusal::InUse(m) => (ErrorCode::Conflict, "in_use", m),
                    RemoveRefusal::NotAWorktree(m) => (ErrorCode::NotFound, "not_a_worktree", m),
                    RemoveRefusal::Unavailable(m) => (ErrorCode::Unavailable, "not_available", m),
                    RemoveRefusal::DefaultBranch(m) => {
                        (ErrorCode::FailedPrecondition, "default_branch", m)
                    }
                    // Only P5-W's keyed host receipt raises this (a reused receipt key with other
                    // arguments); the MCP path is unkeyed there, so it is mapped as the UI maps it.
                    RemoveRefusal::Conflict(m) => (ErrorCode::Conflict, "idempotency_conflict", m),
                    RemoveRefusal::Unknown(m) => (ErrorCode::UnknownOutcome, "unknown_outcome", m),
                    RemoveRefusal::BrainFenced(m) => {
                        (ErrorCode::FailedPrecondition, "brain_fenced", m)
                    }
                };
                err(code, reason, message)
            }
        }
    }
    async fn authorize_worktree_cleanup(
        &self,
        caller: &Caller,
        args: &crate::api::WorktreeCleanupArgs,
    ) -> Result<(), SurfaceError> {
        if args.dry_run {
            Ok(())
        } else {
            self.authorize_worktree_remover(caller)
                .map_err(|error| *error)
        }
    }
    async fn worktree_cleanup(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeCleanupArgs,
    ) -> SurfaceResult {
        let _guard = if args.dry_run {
            None
        } else {
            if let Err(error) = self.authorize_worktree_remover(caller) {
                return (*error).into();
            }
            match self.fence(caller).await {
                Ok(guard) => Some(guard),
                Err(error) => return *error,
            }
        };
        let repo = args.repo.as_deref().map(std::path::Path::new);
        let ctx = match self.caller_inventory_context(caller, repo) {
            Ok(ctx) => ctx,
            Err(refusal) => return *refusal,
        };
        let git = crate::worktree::git::Git::default();
        let swept = if args.dry_run {
            crate::worktree::inventory::cleanup_preview(&git, &ctx, repo).await
        } else {
            if let Some(refusal) = crate::bot::pool_brain::call_deadline_refusal() {
                return refusal;
            }
            crate::worktree::remove_host::host_cleanup_sweep(self, &ctx, repo).await
        };
        match swept {
            Ok(preview) => {
                // Unconverted for the same reason as worktree_inventory.
                SurfaceResult::ok(json!({
                    "dryRun": args.dry_run,
                    "removed": preview.removed,
                    "kept": preview.kept,
                    "remaining": 0,
                }))
            }
            Err(error) => inventory_error(error),
        }
    }
    async fn workspace_search(&self, caller: &Caller, args: WorkspaceSearchArgs) -> SurfaceResult {
        use crate::mcp::workspace_path::{
            AgentPathError, agent_workspace_path, valid_agent_relative_path,
        };
        use goat2_contracts::project_search::{
            ProjectSearchContentsInput, ProjectSearchEntriesInput,
        };
        if !args.valid() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Invalid workspace search",
            );
        }
        let (root, known) = match self
            .workspace_root(caller, args.thread_id.as_ref(), args.project_id.as_ref())
            .await
        {
            Ok(v) => v,
            Err(e) => return *e,
        };
        if let Err(refusal) = workspace_root_answers(&root).await {
            return refusal;
        }
        let data_dir = self.inner.opts.data_dir.clone();
        match tokio::task::spawn_blocking(move || {
            if !crate::files::file_io::known_workspace(&root, &known) {
                return err(
                    ErrorCode::PermissionDenied,
                    "workspace_path_outside_root",
                    "Unknown workspace",
                );
            }
            let cwd = match goat2_contracts::ProjectText::parse(&root) {
                Ok(cwd) => cwd,
                Err(_) => return internal("Invalid workspace root"),
            };
            let private = match private_data(&data_dir) {
                Ok(private) => private,
                Err(refusal) => return *refusal,
            };
            let Ok(root_real) = std::fs::canonicalize(&root) else {
                return agent_path_refusal(AgentPathError::Invalid);
            };
            // A workspace in the private part of the data folder (its worktrees/ container and
            // project folders included) is never searched.
            if private.contains(&root_real, &root_real) {
                return err(
                    ErrorCode::FailedPrecondition,
                    "workspace_contains_host_data",
                    "Search is not available in GOAT's data folder; pick a narrower workspace",
                );
            }
            // The walk itself never enters the data folder (files::search ..._excluding, by path
            // and identity), so neither matches nor the truncated flag depend on what it holds.
            // This filter stays as a second guard; what it drops for being private does not set
            // truncated, so the flag still says nothing about the data folder.
            enum Keep {
                Yes,
                Private,
                Other,
            }
            let keep = |path: &str| {
                if !valid_agent_relative_path(path, false) {
                    return Keep::Other;
                }
                let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
                let resolve = |relative: &str| {
                    agent_workspace_path(std::path::Path::new(&root), relative, false)
                };
                match (resolve(path), parent.is_empty()) {
                    (Err(_), _) => Keep::Other,
                    (Ok(target), _) if private.contains(&root_real, &target.path) => Keep::Private,
                    (Ok(_), true) => Keep::Yes,
                    (Ok(_), false) => match resolve(parent) {
                        Ok(folder) if private.contains(&root_real, &folder.path) => Keep::Private,
                        Ok(_) => Keep::Yes,
                        Err(_) => Keep::Other,
                    },
                }
            };
            let internal_dir = Some(data_dir.as_path());
            let service = crate::files::FilesService::shared();
            let limit = u64::from(args.limit.unwrap_or(100));
            if args.kind.as_deref() == Some("content") {
                let input = ProjectSearchContentsInput {
                    cwd,
                    query: args.query,
                    limit,
                    case_sensitive: args.case_sensitive.unwrap_or(false),
                    whole_word: args.whole_word.unwrap_or(false),
                    use_regex: args.use_regex.unwrap_or(false),
                };
                match service.search_contents_excluding(&input, internal_dir) {
                    Ok(mut result) => {
                        let mut dropped = false;
                        result
                            .matches
                            .retain(|item| match keep(item.path.as_str()) {
                                Keep::Yes => true,
                                Keep::Private => false,
                                Keep::Other => {
                                    dropped = true;
                                    false
                                }
                            });
                        result.truncated |= dropped;
                        SurfaceResult::ok(json!(result))
                    }
                    Err(failure) => {
                        let e = failure.to_command_error();
                        SurfaceResult::err(e.code, &e.reason, e.message, e.retryable)
                    }
                }
            } else {
                let input = ProjectSearchEntriesInput {
                    cwd,
                    query: args.query,
                    limit,
                    kind: None,
                    image_only: None,
                };
                match service.search_entries_excluding(&input, internal_dir) {
                    Ok(mut result) => {
                        let mut dropped = false;
                        result
                            .entries
                            .retain(|item| match keep(item.path.as_str()) {
                                Keep::Yes => true,
                                Keep::Private => false,
                                Keep::Other => {
                                    dropped = true;
                                    false
                                }
                            });
                        result.truncated |= dropped;
                        result
                            .entries
                            .sort_by(|a, b| a.path.as_str().cmp(b.path.as_str()));
                        SurfaceResult::ok(json!(result))
                    }
                    Err(failure) => {
                        let e = failure.to_command_error();
                        SurfaceResult::err(e.code, &e.reason, e.message, e.retryable)
                    }
                }
            }
        })
        .await
        {
            Ok(result) => result,
            Err(_) => internal("Workspace search failed"),
        }
    }

    async fn authorize_workspace_write(
        &self,
        caller: &Caller,
        args: &WorkspaceWriteArgs,
    ) -> Result<(), SurfaceError> {
        self.workspace_write_root(caller, args)
            .await
            .map(|_| ())
            .map_err(|failure| match *failure {
                SurfaceResult::Error { error } => error,
                _ => SurfaceError::new(
                    ErrorCode::Internal,
                    "internal",
                    "Authorization failed",
                    false,
                ),
            })
    }

    async fn workspace_write(&self, caller: &Caller, args: WorkspaceWriteArgs) -> SurfaceResult {
        use crate::files::file_io::{self, FileFailure};
        use crate::mcp::workspace_path::{
            AgentPathError, agent_workspace_path, valid_agent_relative_path,
        };
        if !args.valid()
            || args.client_request_id.is_empty()
            || args.contents.len() > 32768
            || args.path.len() > 4096
            || args.path.trim().is_empty()
            || !valid_agent_relative_path(&args.path, false)
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Invalid workspace write",
            );
        }
        let (root, known) = match self.workspace_write_root(caller, &args).await {
            Ok(root) => root,
            Err(e) => return *e,
        };
        if let Err(refusal) = workspace_root_answers(&root).await {
            return refusal;
        }
        let internal_dir = self.inner.opts.data_dir.clone();
        // Captured here: the blocking thread below does not see this task's call deadline.
        let brain_deadline = goat2_host_ports::brain_deadline::call_brain_deadline();
        match tokio::task::spawn_blocking(move || {
            if !file_io::known_workspace(&root, &known) {
                return err(
                    ErrorCode::PermissionDenied,
                    "workspace_path_outside_root",
                    "Unknown workspace",
                );
            }
            let target = match agent_workspace_path(std::path::Path::new(&root), &args.path, true) {
                Ok(target) => target,
                Err(e) => return agent_path_refusal(e),
            };
            match private_data(&internal_dir) {
                Ok(private) if private.contains(&target.root, &target.path) => {
                    return private_data_refusal();
                }
                Ok(_) => {}
                Err(refusal) => return *refusal,
            }
            let Some(relative) = target
                .path
                .strip_prefix(&target.root)
                .ok()
                .and_then(|p| p.to_str())
                .map(|p| p.replace(std::path::MAIN_SEPARATOR, "/"))
                .filter(|p| !p.is_empty())
            else {
                return agent_path_refusal(AgentPathError::Invalid);
            };
            let Some(cwd) = target.root.to_str() else {
                return agent_path_refusal(AgentPathError::Invalid);
            };
            let format = if let Some(version) = args.expected_version.as_deref() {
                let range = goat2_contracts::workspace_files::WorkspaceFileRange {
                    offset: 0,
                    length: 32768,
                };
                match file_io::read_anchored(
                    &target.root,
                    &relative,
                    Some(range),
                    Some(&internal_dir),
                    256 * 1024 - 4096,
                ) {
                    Ok(file) if file.version.as_deref() == Some(version) => {
                        if file.text_format.as_ref().is_some_and(|format| {
                            format.encoding
                                != goat2_contracts::workspace_files::WorkspaceTextEncoding::Utf8
                                || format.line_ending
                                    == goat2_contracts::workspace_files::WorkspaceLineEnding::Mixed
                        }) {
                            return err(
                                ErrorCode::FailedPrecondition,
                                "unsupported_text_format",
                                "This text format cannot be saved safely",
                            );
                        }
                        args.text_format.clone().or(file.text_format)
                    }
                    Ok(_) | Err(FileFailure::DeletedOnDisk) => {
                        return err(
                            ErrorCode::Conflict,
                            "changed_on_disk",
                            "The file changed or was deleted. Read it again before saving.",
                        );
                    }
                    Err(failure) => {
                        let e = failure.to_command_error();
                        return err(e.code, &e.reason, e.message);
                    }
                }
            } else {
                args.text_format.clone()
            };
            let encoded_size = match &format {
                None => args.contents.len(),
                Some(format) => {
                    let normalized = args.contents.replace("\r\n", "\n").replace('\r', "\n");
                    let extra = if format.line_ending
                        == goat2_contracts::workspace_files::WorkspaceLineEnding::Crlf
                    {
                        normalized.bytes().filter(|b| *b == b'\n').count()
                    } else {
                        0
                    };
                    normalized.len() + extra + if format.bom { 3 } else { 0 }
                }
            };
            if encoded_size > 32768 {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "Encoded contents exceed 32768 bytes",
                );
            }
            // Right before the write: the Pool brain deadline of this call still holds.
            if brain_deadline.is_some_and(|d| d.passed()) {
                return crate::bot::pool_brain::deadline_refusal();
            }
            let result = match args.expected_version.as_deref() {
                None => file_io::create(cwd, &relative, &args.contents, format.as_ref()),
                Some(version) => file_io::write(
                    cwd,
                    &relative,
                    &args.contents,
                    Some(version),
                    format.as_ref(),
                ),
            };
            // The Files tab's name search walks this workspace again (lane P3-F).
            if result.is_ok() {
                crate::files::FilesService::shared().search_written(cwd);
            }
            match result {
                Ok(written) => match written.version {
                    Some(version) => SurfaceResult::ok(
                        json!({"path": written.relative_path, "version": version}),
                    ),
                    None => err(
                        ErrorCode::Internal,
                        "outcome_unknown",
                        "The saved file has no version",
                    ),
                },
                Err(failure) => {
                    let conflict = matches!(
                        failure,
                        FileFailure::ChangedOnDisk | FileFailure::DeletedOnDisk
                    );
                    let e = failure.to_command_error();
                    err(
                        if conflict {
                            ErrorCode::Conflict
                        } else {
                            e.code
                        },
                        &e.reason,
                        e.message,
                    )
                }
            }
        })
        .await
        {
            Ok(result) => result,
            Err(_) => internal("Workspace write failed"),
        }
    }

    async fn workspace_read(&self, caller: &Caller, args: WorkspaceReadArgs) -> SurfaceResult {
        use crate::files::file_io::{self, FileFailure};
        use crate::mcp::workspace_path::{
            AgentPathError, agent_workspace_path, valid_agent_relative_path,
        };
        if !valid_agent_relative_path(&args.path, false)
            || args.path.len() > 4096
            || args.path.trim().is_empty()
            || args.max_bytes.is_some_and(|n| !(1..=32768).contains(&n))
            || args.offset.is_some_and(|n| n > 9_007_199_254_740_991)
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Invalid workspace path or page range",
            );
        }
        let (root, known) = match self
            .workspace_root(caller, args.thread_id.as_ref(), args.project_id.as_ref())
            .await
        {
            Ok(v) => v,
            Err(e) => return *e,
        };
        if let Err(refusal) = workspace_root_answers(&root).await {
            return refusal;
        }
        let internal_dir = self.inner.opts.data_dir.clone();
        let result = tokio::task::spawn_blocking(move || {
            if !file_io::known_workspace(&root, &known) {
                return err(
                    ErrorCode::PermissionDenied,
                    "workspace_path_outside_root",
                    "Unknown workspace",
                );
            }
            let target = match agent_workspace_path(std::path::Path::new(&root), &args.path, true) {
                Ok(target) => target,
                Err(e) => return agent_path_refusal(e),
            };
            // read_anchored allows the whole worktrees/ folder; only an individual managed
            // worktree that is the workspace itself may be read (pre-merge review).
            match private_data(&internal_dir) {
                Ok(private) if private.contains(&target.root, &target.path) => {
                    return private_data_refusal();
                }
                Ok(_) => {}
                Err(refusal) => return *refusal,
            }
            if !target.exists {
                return err(ErrorCode::NotFound, "not_found", "File not found");
            }
            // Read the resolved file the check approved, as a path inside the resolved root.
            let Some(resolved) = target
                .path
                .strip_prefix(&target.root)
                .ok()
                .and_then(|p| p.to_str())
                .map(|p| p.replace(std::path::MAIN_SEPARATOR, "/"))
                .filter(|p| !p.is_empty())
            else {
                return agent_path_refusal(AgentPathError::Invalid);
            };
            // The read holds the resolved root and opens the file one name at a time without
            // following links (file_io::read_anchored), so a link swapped in after the check above
            // fails the read instead of leading outside the workspace or into .git (review r3 P1).
            let range = goat2_contracts::workspace_files::WorkspaceFileRange {
                offset: args.offset.unwrap_or(0),
                length: args.max_bytes.unwrap_or(8192),
            };
            match file_io::read_anchored(
                &target.root,
                &resolved,
                Some(range),
                Some(&internal_dir),
                256 * 1024 - 4096,
            ) {
                Ok(file) => {
                    let mut value = json!({
                        "path": file.relative_path,
                        "contents": file.contents,
                        "byteLength": file.byte_length,
                        "offset": file.offset.unwrap_or(0),
                        "nextOffset": file.next_offset.unwrap_or(0),
                        "eof": !file.truncated,
                        "exists": true,
                    });
                    if let Some(format) = file.text_format {
                        value["textFormat"] = json!(format);
                    }
                    if let Some(version) = file.version {
                        value["version"] = json!(version);
                    }
                    SurfaceResult::ok(value)
                }
                // Removed after the check: the same not_found a missing file gets.
                Err(FileFailure::DeletedOnDisk) => {
                    err(ErrorCode::NotFound, "not_found", "File not found")
                }
                Err(failure) => {
                    let e = failure.to_command_error();
                    err(e.code, &e.reason, e.message)
                }
            }
        })
        .await;
        match result {
            Ok(value) => value,
            Err(_) => internal(FileFailure::OperationFailed.to_command_error().message),
        }
    }

    async fn workspace_list(&self, caller: &Caller, args: WorkspaceListArgs) -> SurfaceResult {
        use crate::mcp::workspace_path::{agent_workspace_path, valid_agent_relative_path};
        let path = args.path.unwrap_or_default();
        if !valid_agent_relative_path(&path, true)
            || path.len() > 4096
            || args.limit.is_some_and(|n| !(1..=200).contains(&n))
            || args.cursor.as_ref().is_some_and(|c| c.len() > 8192)
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Invalid workspace path or page",
            );
        }
        let (root, known) = match self
            .workspace_root(caller, args.thread_id.as_ref(), args.project_id.as_ref())
            .await
        {
            Ok(v) => v,
            Err(e) => return *e,
        };
        if let Err(refusal) = workspace_root_answers(&root).await {
            return refusal;
        }
        let data_dir = self.inner.opts.data_dir.clone();
        let result = tokio::task::spawn_blocking(move || {
            if !crate::files::file_io::known_workspace(&root, &known) {
                return err(
                    ErrorCode::PermissionDenied,
                    "workspace_path_outside_root",
                    "Unknown workspace",
                );
            }
            // Resolve a missing folder too, so the data-folder guard answers before not_found and
            // a missing private folder cannot be told from an existing one (review B P2).
            let target = match agent_workspace_path(std::path::Path::new(&root), &path, true) {
                Ok(target) => target,
                Err(e) => return agent_path_refusal(e),
            };
            // Never list the host data folder or anything in it, even when the workspace contains
            // it (review r6 P1); a managed worktree that is itself the workspace lists normally.
            let private = match private_data(&data_dir) {
                Ok(private) => private,
                Err(refusal) => return *refusal,
            };
            if private.contains(&target.root, &target.path) {
                return private_data_refusal();
            }
            if !target.exists {
                return err(ErrorCode::NotFound, "not_found", "Path not found");
            }
            use sha2::{Digest, Sha256};
            let target_hash = format!(
                "{:x}",
                Sha256::digest(format!("{}\0{}", target.root.display(), path).as_bytes())
            );
            #[derive(serde::Serialize, serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Cursor {
                target: String,
                after: String,
            }
            let after = match args.cursor.as_deref() {
                Some(cursor) => match serde_json::from_str::<Cursor>(cursor) {
                    Ok(cursor) if cursor.target == target_hash => Some(cursor.after),
                    _ => {
                        return err(
                            ErrorCode::InvalidRequest,
                            "invalid_params",
                            "The cursor is invalid or belongs to another workspace or directory",
                        );
                    }
                },
                None => None,
            };
            let mut listing = match crate::files::FilesService::shared().list(&root, &path) {
                Ok(listing) => listing,
                Err(failure) => {
                    let e = failure.to_command_error();
                    return err(e.code, &e.reason, e.message);
                }
            };
            listing.entries.retain(|entry| {
                valid_agent_relative_path(&entry.path, false)
                    && agent_workspace_path(std::path::Path::new(&root), &entry.path, false)
                        .is_ok_and(|entry| !private.contains(&target.root, &entry.path))
            });
            listing.entries.sort_by(|a, b| a.path.cmp(&b.path));
            let basename = |path: &str| path.rsplit('/').next().unwrap_or("").to_owned();
            let ordered: Vec<_> = listing
                .entries
                .into_iter()
                .filter(|entry| {
                    after
                        .as_ref()
                        .is_none_or(|after| basename(&entry.path) > *after)
                })
                .collect();
            let mut page = Vec::new();
            for entry in &ordered {
                if page.len() >= args.limit.unwrap_or(100) as usize {
                    break;
                }
                page.push(entry.clone());
                let cursor = serde_json::to_string(&Cursor {
                    target: target_hash.clone(),
                    after: basename(&entry.path),
                })
                .expect("cursor serialization");
                if serde_json::to_vec(
                    &json!({"entries": page, "truncated": true, "nextCursor": cursor}),
                )
                .expect("listing serialization")
                .len()
                    > 256 * 1024
                {
                    page.pop();
                    break;
                }
            }
            let truncated = listing.truncated || page.len() < ordered.len();
            let next = if truncated {
                page.last().map(|entry| {
                    serde_json::to_string(&Cursor {
                        target: target_hash.clone(),
                        after: basename(&entry.path),
                    })
                    .expect("cursor serialization")
                })
            } else {
                None
            };
            SurfaceResult::ok(json!({"entries": page, "truncated": truncated, "nextCursor": next}))
        })
        .await;
        match result {
            Ok(value) => value,
            Err(e) => internal(e),
        }
    }

    async fn project_list(&self, _: &Caller, args: ProjectListArgs) -> SurfaceResult {
        if args.input.host.is_some() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "host is not supported",
            );
        }
        let projects = match &self.inner.projects {
            Ok(projects) => projects.list(false),
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        let detail = args.detail.unwrap_or_default();
        let total = projects.len();
        let start = usize::try_from(args.input.cursor.unwrap_or(0)).unwrap_or(usize::MAX);
        let limit = args.input.limit.unwrap_or(20) as usize;
        let candidates: Vec<_> = projects.iter().skip(start).take(limit).collect();
        let candidate_count = candidates.len();

        let build_payload = |packed: &[serde_json::Value]| {
            let returned = packed.len();
            let end = start.saturating_add(returned);
            let has_more = end < total;
            let next_cursor = has_more.then_some(end as u64);
            let truncated_by_budget = returned < candidate_count;
            json!({
                "projects": packed,
                "nextCursor": next_cursor,
                "detail": detail.as_str(),
                "returned": returned,
                "total": total,
                "hasMore": has_more,
                "truncatedByBudget": truncated_by_budget,
            })
        };

        let mut packed: Vec<serde_json::Value> = Vec::with_capacity(candidate_count);
        // Reserve envelope bytes plus small integer/boolean headroom for fast incremental packing.
        let mut used_bytes = build_payload(&[]).to_string().len() + 32;
        for project in candidates {
            let item = match detail {
                ListDetail::Summary => project_summary_json(project),
                ListDetail::Full => serde_json::to_value(project).expect("project serialization"),
            };
            let item_bytes = item.to_string().len();
            let added = item_bytes + usize::from(!packed.is_empty());
            if !packed.is_empty() && used_bytes + added > MCP_LIST_PAGE_MAX_BYTES {
                break;
            }
            used_bytes += added;
            packed.push(item);
        }
        let mut payload = build_payload(&packed);
        while packed.len() > 1 && payload.to_string().len() > MCP_LIST_PAGE_MAX_BYTES {
            packed.pop();
            payload = build_payload(&packed);
        }
        SurfaceResult::ok(payload)
    }

    async fn authorize_project_create(
        &self,
        caller: &Caller,
        _: &crate::api::ProjectCreateArgs,
    ) -> Result<(), SurfaceError> {
        authorize_project_creator(caller).map_err(|error| *error)
    }

    async fn project_create(
        &self,
        caller: &Caller,
        args: crate::api::ProjectCreateArgs,
    ) -> SurfaceResult {
        use crate::projects::frames::{FrameAnswer, HostThreads, ProjectFrame};
        use sha2::{Digest, Sha256};
        if let Err(error) = authorize_project_creator(caller) {
            return (*error).into();
        }
        let projects = match &self.inner.projects {
            Ok(projects) => projects.clone(),
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        let digest = Sha256::digest(
            serde_json::to_vec(&(
                caller.thread_id.as_str(),
                "project.create",
                &args.client_request_id,
            ))
            .expect("serializable key"),
        );
        let key = format!(
            "mcp-{}",
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let mut frame = serde_json::to_value(&args.input).expect("serializable input");
        let fields = frame.as_object_mut().expect("project input object");
        fields.insert("type".into(), json!("create_project"));
        fields.insert("clientRequestId".into(), json!(key));
        let decoded = match ProjectFrame::decode(&frame).expect("create frame") {
            Ok(decoded) => decoded,
            Err(error) => {
                return SurfaceError {
                    code: error.code,
                    reason: error.reason,
                    message: error.message,
                    retryable: error.retryable,
                    details: error.details,
                }
                .into();
            }
        };
        let threads = HostThreads::new(self.clone());
        match tokio::task::spawn_blocking(move || decoded.run(&projects, &threads)).await {
            Ok(Ok(FrameAnswer::Created(result))) => SurfaceResult::ok(result),
            Ok(Err(error)) => SurfaceError {
                code: error.code,
                reason: error.reason,
                message: error.message,
                retryable: error.retryable,
                details: error.details,
            }
            .into(),
            Ok(Ok(_)) => internal("unexpected project frame answer"),
            Err(error) => internal(error),
        }
    }

    async fn authorize_project_update(
        &self,
        caller: &Caller,
        args: &crate::api::ProjectUpdateArgs,
    ) -> Result<(), SurfaceError> {
        if args.input.repository_actions_enabled.is_some() {
            return Err(SurfaceError::new(
                ErrorCode::PermissionDenied,
                "person_only",
                "Only a person can change repository actions",
                false,
            ));
        }
        authorize_project_updater(caller).map_err(|error| *error)
    }

    async fn project_update(
        &self,
        caller: &Caller,
        args: crate::api::ProjectUpdateArgs,
    ) -> SurfaceResult {
        use crate::projects::frames::{FrameAnswer, HostThreads, ProjectFrame};
        use sha2::{Digest, Sha256};
        if args.input.repository_actions_enabled.is_some() {
            return err(
                ErrorCode::PermissionDenied,
                "person_only",
                "Only a person can change repository actions",
            );
        }
        if let Err(error) = authorize_project_updater(caller) {
            return (*error).into();
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(error) = authorize_project_updater(caller) {
            return (*error).into();
        }
        let projects = match &self.inner.projects {
            Ok(projects) => projects.clone(),
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        let digest = Sha256::digest(
            serde_json::to_vec(&(
                caller.thread_id.as_str(),
                "project.update",
                &args.client_request_id,
            ))
            .expect("serializable key"),
        );
        let key = format!(
            "mcp-{}",
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let mut frame = serde_json::to_value(&args.input).expect("serializable input");
        let fields = frame.as_object_mut().expect("project input object");
        fields.insert("type".into(), json!("update_project"));
        fields.insert("clientRequestId".into(), json!(key));
        let decoded = match ProjectFrame::decode(&frame).expect("update frame") {
            Ok(decoded) => decoded,
            Err(error) => {
                return SurfaceError {
                    code: error.code,
                    reason: error.reason,
                    message: error.message,
                    retryable: error.retryable,
                    details: error.details,
                }
                .into();
            }
        };
        let threads = HostThreads::new(self.clone());
        match tokio::task::spawn_blocking(move || {
            let _fenced = _fenced;
            decoded.run(&projects, &threads)
        })
        .await
        {
            Ok(Ok(FrameAnswer::Project(result))) => SurfaceResult::ok(result),
            Ok(Err(error)) => SurfaceError {
                code: error.code,
                reason: if error.reason == "project_not_found" {
                    "not_found".into()
                } else {
                    error.reason
                },
                message: error.message,
                retryable: error.retryable,
                details: error.details,
            }
            .into(),
            Ok(Ok(_)) => internal("unexpected project frame answer"),
            Err(error) => internal(error),
        }
    }

    async fn project_read(
        &self,
        _: &Caller,
        args: goat2_contracts::ProjectReadInput,
    ) -> SurfaceResult {
        if args.host.is_some() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "host is not supported",
            );
        }
        let projects = match &self.inner.projects {
            Ok(projects) => projects,
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        match projects.get(&args.project_id, false) {
            Some(project) => SurfaceResult::ok(goat2_contracts::ProjectReadResult {
                project,
                host: None,
            }),
            None => err(ErrorCode::NotFound, "not_found", "Project not found"),
        }
    }

    async fn handoff_read(
        &self,
        thread: &ThreadId,
        handoff_id: &str,
    ) -> Result<HandoffObservation, SurfaceError> {
        let store = self.inner.store.clone();
        let thread = thread.clone();
        let request_id = RequestId::new(handoff_id.to_owned());
        tokio::task::spawn_blocking(move || -> Result<_, Box<SurfaceError>> {
            if store.fold(&thread).is_some_and(|fold| {
                fold.open_requests
                    .iter()
                    .any(|request| request.request_id == request_id)
            }) {
                return Ok(HandoffObservation::Pending);
            }
            // No request-id history index exists. Search backwards only after the fold says it is
            // closed or missing; never ask the actor, which may be busy or have no active run.
            let mut before = store.last_seq(&thread).unwrap_or(0).saturating_add(1);
            let mut outcome = None;
            while before > 1 {
                let page = store.read_page_cursor(&thread, before, 256).map_err(|_| {
                    Box::new(SurfaceError::new(
                        ErrorCode::Unavailable,
                        "log_unreadable",
                        "Cannot read the handoff",
                        true,
                    ))
                })?;
                let (lines, has_more, first_seq) = page;
                let first = first_seq.filter(|first| *first < before);
                for line in lines.into_iter().rev() {
                    match line.event {
                        LogEvent::RequestResolved(resolved)
                            if resolved.request_id == request_id && outcome.is_none() =>
                        {
                            outcome = Some(resolved.outcome)
                        }
                        LogEvent::RequestOpened(opened) if opened.request_id == request_id => {
                            return Ok(match outcome {
                                None => HandoffObservation::Pending,
                                Some(
                                    goat2_contracts::RequestOutcome::Decline
                                    | goat2_contracts::RequestOutcome::Cancel
                                    | goat2_contracts::RequestOutcome::Expired
                                    | goat2_contracts::RequestOutcome::Withdrawn,
                                ) => HandoffObservation::Cancelled,
                                Some(_) => HandoffObservation::Unknown,
                            });
                        }
                        _ => {}
                    }
                }
                match first {
                    Some(first) if has_more => before = first,
                    _ => break,
                }
            }
            Err(Box::new(SurfaceError::new(
                ErrorCode::NotFound,
                "not_found",
                "This thread has no handoff with that id",
                false,
            )))
        })
        .await
        .map_err(|_| {
            SurfaceError::new(
                ErrorCode::Unavailable,
                "log_unreadable",
                "Cannot read the handoff",
                true,
            )
        })?
        .map_err(|error| *error)
    }
    fn data_dir(&self) -> Option<std::path::PathBuf> {
        Some(self.inner.opts.data_dir.clone())
    }

    fn keys(&self) -> Option<crate::mcp::keys::KeysHandle> {
        Some(Host::keys(self))
    }

    fn grant(&self, token: &str) -> Option<McpGrant> {
        let matched = {
            let tokens = self.inner.tokens.lock().expect("tokens");
            // Scan all registered tokens without short-circuiting so map position does not leak via timing.
            let mut matched: Option<McpGrant> = None;
            for (expected, grant) in tokens.iter() {
                if crate::util::token_eq(token, expected) {
                    matched = Some(grant.clone());
                }
            }
            matched
        };
        if matched.is_some() {
            return matched;
        }
        if let Some(client_grant) = self.inner.client_tokens.verify(token) {
            self.inner.client_tokens.mark_used(&client_grant.token_id);
            return Some(McpGrant::outside_client(client_grant));
        }
        None
    }

    async fn caller(&self, grant: &McpGrant) -> Result<Caller, SurfaceError> {
        if self.is_shutting_down() {
            return Err(SurfaceError::new(
                ErrorCode::Unavailable,
                "host_shutting_down",
                "host is shutting down",
                false,
            ));
        }
        if let Some(remote) = crate::auth::active_remote_mcp() {
            let expected_id = format!("remote:{}", remote.grant_id);
            if !self.inner.remote_mcp.config().enabled
                || grant
                    .client
                    .as_ref()
                    .is_none_or(|c| c.token_id != expected_id)
            {
                return Err(SurfaceError::new(
                    ErrorCode::Unauthenticated,
                    "token_revoked",
                    "Remote MCP Connect has been disabled or revoked.",
                    false,
                ));
            }
            return Ok(Caller {
                thread_id: ThreadId::from(format!("client:{expected_id}")),
                run_id: goat2_contracts::RunId::from("client:none"),
                process_generation: 0,
                kind: ThreadKind::User,
            });
        }
        if let Some(client) = &grant.client {
            if !self.inner.client_tokens.is_active(&client.token_id) {
                return Err(SurfaceError::new(
                    ErrorCode::Unauthenticated,
                    "token_revoked",
                    "This GOAT MCP client token has been revoked or expired.",
                    false,
                ));
            }
            return Ok(Caller {
                thread_id: ThreadId::from(format!("client:{}", client.token_id)),
                run_id: goat2_contracts::RunId::from("client:none"),
                process_generation: 0,
                kind: ThreadKind::User,
            });
        }
        if grant.host_generation != self.inner.opts.host_generation {
            return Err(SurfaceError::new(
                ErrorCode::Unauthenticated,
                "stale_host_generation",
                "token from an older host start",
                false,
            ));
        }
        let stale = || {
            SurfaceError::new(
                ErrorCode::Unauthenticated,
                "stale_process_generation",
                "token from an older engine process of this thread",
                false,
            )
        };
        let mut rt = self.runtime_of(&grant.thread_id).unwrap_or_default();
        if rt.process_generation != grant.process_generation || !rt.session_alive {
            return Err(stale());
        }
        // A start in flight on an engine that reports TurnStarted: the call may have raced
        // ahead of the event, so it waits (bounded) for the turn to be bound or refused.
        if rt.active_run.is_none() && rt.start_gate.is_some() {
            self.await_start_gate(&grant.thread_id, grant.process_generation)
                .await;
            rt = self.runtime_of(&grant.thread_id).unwrap_or_default();
            if rt.process_generation != grant.process_generation || !rt.session_alive {
                return Err(stale());
            }
        }
        let Some(run_id) = rt.active_run else {
            return Err(SurfaceError::new(
                ErrorCode::FailedPrecondition,
                "no_active_run",
                "no run is active in this thread, so nothing was written",
                false,
            ));
        };
        Ok(Caller {
            thread_id: grant.thread_id.clone(),
            run_id,
            process_generation: grant.process_generation,
            kind: rt.kind.unwrap_or(ThreadKind::User),
        })
    }

    async fn is_plan_mode(&self, caller: &Caller) -> bool {
        if outside_client_for_caller(caller).is_some() {
            return false;
        }
        self.is_thread_in_plan_mode(&caller.thread_id)
    }

    async fn caller_in_plan_mode(&self, caller: &Caller) -> bool {
        if outside_client_for_caller(caller).is_some() {
            return false;
        }
        self.is_thread_in_plan_mode(&caller.thread_id)
    }

    async fn brain_fence(&self, caller: &Caller, _path: &str) -> Result<(), SurfaceResult> {
        // An outside MCP client has no bot thread; with the Pool off the gate is one atomic load.
        if caller.kind != ThreadKind::Bot || outside_client_for_caller(caller).is_some() {
            return Ok(());
        }
        crate::bot::output_allowed(self, &caller.thread_id)
            .await
            .map_err(|why| err(ErrorCode::FailedPrecondition, "brain_fenced", why))
    }

    fn brain_deadline(
        &self,
        caller: &Caller,
    ) -> Result<Option<goat2_host_ports::brain_deadline::BrainDeadline>, SurfaceResult> {
        if caller.kind != ThreadKind::Bot || outside_client_for_caller(caller).is_some() {
            return Ok(None);
        }
        // Right after brain_fence passed: the permit it confirmed (gone already: refused).
        crate::bot::pool_brain::output_permit(self, &caller.thread_id)
            .map(|permit| {
                permit.map(|p| goat2_host_ports::brain_deadline::BrainDeadline {
                    until: p.until,
                    until_wall_ms: p.until_wall_ms,
                })
            })
            .map_err(|why| {
                err(
                    ErrorCode::FailedPrecondition,
                    "brain_fenced",
                    why.to_string(),
                )
            })
    }

    async fn screen_run(
        &self,
        caller: &Caller,
        args: goat2_contracts::ScreenRunRequest,
        screen_capable: bool,
    ) -> SurfaceResult {
        // The owned task outlives a disconnected MCP caller, so it can persist an in-flight
        // effect before releasing the run fence.
        let host = self.clone();
        let caller = caller.clone();
        match tokio::spawn(
            async move { host.screen_run_owned(&caller, args, screen_capable).await },
        )
        .await
        {
            Ok(result) => result,
            Err(_) => err(
                ErrorCode::Unavailable,
                "unknown_outcome",
                "The screen cell ended unexpectedly; its effects may have landed.",
            ),
        }
    }

    async fn thread_start(&self, caller: &Caller, args: ThreadStartMcpInput) -> SurfaceResult {
        if args.interaction_mode == Some(goat2_contracts::ChildInteractionMode::Plan)
            && !self.inner.opts.plan_mode_enabled
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "Plan mode is not enabled",
            );
        }
        if args.mode == Some(StartMode::Wait)
            && crate::mcp::code_run::current_active_code_cell().is_some()
        {
            return err(
                ErrorCode::InvalidRequest,
                "wait_forbidden",
                "mode 'wait' is forbidden for thread.start inside an active goat_run code cell; use mode 'async' and let GOAT wake you.",
            );
        }
        if caller.kind == ThreadKind::Worker {
            return err(
                ErrorCode::PermissionDenied,
                "depth_limit",
                "a worker thread cannot start children (depth 1)",
            );
        }
        if crate::bot::registry::bot_of_thread(self, &caller.thread_id)
            .is_some_and(|b| b.archived_at.is_some())
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "this bot is archived; restore it before starting a thread",
            );
        }
        if args.task.trim().is_empty() {
            return err(ErrorCode::InvalidRequest, "invalid_params", "task is empty");
        }
        if args.task.len() > BLOB_THRESHOLD_BYTES {
            return err(
                ErrorCode::InvalidRequest,
                "payload_too_large",
                "task is larger than 64 KB",
            );
        }
        // The parent's `child.started` and the child's first input each carry the task as one
        // JSON log line: a task the log cannot take is refused before anything is made, where it
        // used to leave a child half made (GOAT 1 #3599, P0-03.3 orphaned children).
        let first_text = task_with_role_prefix(&args.task, args.role);
        // The key names the child in `child.started` (`by_item_id`), escaped like the task.
        let key_room = args.client_request_id.as_deref().map_or(0, |key| {
            serde_json::to_vec(key).map_or(BLOB_THRESHOLD_BYTES, |line| line.len())
        });
        if [args.task.as_str(), first_text.as_str()]
            .into_iter()
            .any(|text| {
                serde_json::to_vec(text).map_or(true, |line| {
                    line.len() + key_room + TASK_LOG_LINE_ROOM > BLOB_THRESHOLD_BYTES
                })
            })
        {
            return err(
                ErrorCode::InvalidRequest,
                "payload_too_large",
                "task is larger than 64 KB once written to the log (quotes, backslashes and control characters count twice or more)",
            );
        }
        // S1b: refuse a kind from a caller that is not a bot's thread before anything starts.
        // A continued round keeps the kind its child recorded when it was created.
        let caller_card = self.inner.store.card(&caller.thread_id);
        let bot_work_kind = match crate::core::commands::bot_work_kind_for(
            caller_card
                .as_ref()
                .is_some_and(|card| crate::core::commands::is_bot_work_caller(self, card)),
            args.bot_work_kind,
            args.isolation == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree),
        ) {
            Ok(kind) => kind,
            Err(message) => return err(ErrorCode::InvalidRequest, "invalid_params", message),
        };
        if let Some(continue_from) = args.continue_from.clone() {
            return self.continue_child_round(caller, args, continue_from).await;
        }
        if let Some(machine) = args.machine.as_ref()
            && let Some(peer_host) =
                crate::mcp::remote_dispatch::resolve_target_machine(self, machine)
        {
            let target = args.target.map(|t| crate::api::TaskCreateTarget {
                host: None,
                provider_instance_id: t.provider_instance_id,
                model: t.model,
                options: t.options,
            });
            return crate::mcp::remote_dispatch::task_create(
                self,
                caller,
                crate::api::TaskCreateArgs {
                    capabilities: args.capabilities,
                    interaction_mode: args.interaction_mode,
                    task: args.task,
                    title: args.title,
                    cwd: args.cwd,
                    host: Some(peer_host),
                    model: args.model,
                    target,
                    runtime_mode: args.runtime_mode,
                    role: args.role,
                    continue_from: None,
                    isolation: args.isolation,
                    mode: args.mode,
                    timeout_ms: args.timeout_ms,
                    client_request_id: args.client_request_id,
                    machine: args.machine,
                    bot_work_kind: args.bot_work_kind,
                    attachments: args.attachments,
                },
            )
            .await;
        }
        // Every attachment is admitted before anything is made (lane AT).
        // A refusal waits until a first input must be sent: a replay of a start that already sent
        // its task answers as before even when a file has moved since.
        let mut admitted = Some(
            crate::mcp::agent_attachments::admit_for_caller(
                self,
                caller,
                args.attachments.as_deref(),
            )
            .await,
        );
        // Probe outside the run fence; resolve and validate the selection again inside it.
        if let Some(parent) = self.inner.store.card(&caller.thread_id)
            && let Ok(mode) = crate::core::child_interaction_mode(
                self.is_thread_in_plan_mode(&parent.id),
                args.interaction_mode,
                "Child task",
            )
            && let Ok(selection) = child_selection(self, &parent, &args)
        {
            let _ = crate::core::check_child_plan_support(self, &selection, &mode).await;
        }
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        // A key names the child: a retry, also after a host restart, finds the same thread.
        let child_id = args.client_request_id.as_deref().map(|key| {
            ThreadId::new(format!(
                "thr_{}",
                crate::util::stable_id(&[caller.thread_id.as_str(), "thread.start", key])
            ))
        });
        if let Some(existing) = child_id.as_ref().and_then(|id| self.inner.store.card(id)) {
            if let Some(requested) = args.capabilities {
                let saved = crate::bot::capabilities::stored_spawn_ceiling(self, &existing.id)
                    .unwrap_or(goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES);
                if !saved.is_subset_of(requested) {
                    return err(
                        ErrorCode::Conflict,
                        "idempotency_conflict",
                        "The existing child has a wider capability ceiling than this request.",
                    );
                }
            }
            let Some(parent) = self.inner.store.card(&caller.thread_id) else {
                return internal("caller thread missing");
            };
            let parent_is_plan = self.is_thread_in_plan_mode(&parent.id);
            if parent_is_plan {
                if !crate::core::is_plan_mode_card(&existing) {
                    return crate::core::interaction_mode_escalation_denied_error("Child task");
                }
                if args.isolation == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree) {
                    return crate::core::plan_mode_read_only_error("thread.start (worktree)");
                }
            }
            if let Err(e) = crate::core::child_interaction_mode(
                parent_is_plan,
                args.interaction_mode,
                "Child task",
            ) {
                return *e;
            }
            // A crash may have stopped an earlier attempt between its steps (child created,
            // workspace bound, parent `child.started`, child's first input). Finish the missing
            // ones before answering, so a retry never reports a start that did not happen.
            //
            // A child slot of this parent is held while deciding: the orphan watchdog leaves a
            // child alone while its parent has a start in flight, so it cannot settle this child
            // between the reads below and the first input (P0-03.3). A full budget only refuses
            // when the input still has to be sent.
            let held = self.reserve_child(&caller.thread_id);
            let parent_log = match self.whole_log(&caller.thread_id).await {
                Ok(lines) => lines,
                Err(e) => return *e,
            };
            #[cfg(test)]
            super::commands::pause_test_memory(&format!("thread-start-replay:{}", existing.id))
                .await;
            let recorded = parent_log.iter().any(|l| {
                matches!(&l.event, LogEvent::ChildStarted(c) if c.child_thread_id == existing.id)
            });
            let start_key = format!("mcp:{}:start", existing.id);
            let input = match self.input_with_key(&existing.id, &start_key).await {
                Ok(input) => input,
                Err(e) => return *e,
            };
            // A child that never got its task and was settled `not_started` (by the parent's
            // report, or by its own failed preparation with no input ever accepted: the orphan
            // watchdog, a restart) is dead: the replay answers that and sends nothing into it
            // (GOAT 1 records the failed attempt, `Orchestrator.ts:9160-9253`).
            if input.is_none()
                && let Some(answer) = settled_not_started(self, &parent_log, &existing.id)
            {
                return SurfaceResult::ok(json!({
                    "started": started_json(&existing, None),
                    "deduplicated": true,
                    "released": "completed",
                    "result": outcome_json(&answer),
                }));
            }
            // A bot's child that still has to get its task takes a lane of the bot's work ledger
            // first (GOAT2_BOT_WATCHDOG), unless it holds one: a replay never bypasses it.
            let mut lane = if input.is_none() {
                match crate::bot::work_ledger::admit_replayed_child(
                    self,
                    &caller.thread_id,
                    &existing,
                    &args.task,
                    args.client_request_id.as_deref(),
                ) {
                    Ok(lane) => lane,
                    Err(answer) => return *answer,
                }
            } else {
                None
            };
            // A child slot is held before anything is written: a full budget refuses the retry
            // with nothing registered, never a registered child with no task.
            let reservation = if input.is_none() {
                let Some(reservation) = held else {
                    if let Some(lane) = lane {
                        lane.failed();
                    }
                    return SurfaceResult::err(
                        ErrorCode::ResourceExhausted,
                        "child_budget",
                        self.child_budget_message(),
                        true,
                    );
                };
                Some(reservation)
            } else {
                drop(held);
                None
            };
            let mut completed = Vec::new();
            if args.isolation == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree)
                && existing.workspace.is_none()
            {
                let parent_card = self.inner.store.card(&caller.thread_id);
                let strategy = child_worktree_strategy(parent_card.as_ref());
                if let Err(e) = crate::worktree::wiring::record_workspace(self, &existing, strategy)
                {
                    if let Some(lane) = lane {
                        lane.failed();
                    }
                    return internal(e);
                }
            }
            if !recorded {
                let by_item_id = existing
                    .parent
                    .as_ref()
                    .map(|p| p.by_item_id.clone())
                    .unwrap_or_else(|| ItemId::new(format!("mcp:{}:thread.start", caller.run_id)));
                if let Err(e) = self.append(
                    &caller.thread_id,
                    vec![LogEvent::ChildStarted(ChildStarted {
                        child_thread_id: existing.id.clone(),
                        task: args.task.clone(),
                        by_item_id,
                    })],
                ) {
                    if let Some(lane) = lane {
                        lane.failed();
                    }
                    return internal(e);
                }
                completed.push("child.started");
            }
            if input.is_none() {
                let _reservation = reservation;
                let first = NewInput {
                    context_records: Vec::new(),
                    caller_run: None,
                    from: InputSource::System,
                    created_by: Some(goat2_contracts::Actor::Agent),
                    sender_thread_id: Some(caller.thread_id.clone()),
                    creation_source: Some(goat2_contracts::CreationSource::Mcp),
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                    text: task_with_role_prefix(&args.task, args.role),
                    attachments: Vec::new(),
                    mode: None,
                    client_request_id: start_key,
                    model_override: None,
                };
                if let Some(lane) = lane.as_mut() {
                    lane.sending();
                }
                let files = match admitted.take() {
                    Some(Ok(files)) => files,
                    Some(Err(refusal)) => {
                        if let Some(lane) = lane {
                            lane.failed();
                        }
                        return refusal;
                    }
                    None => Vec::new(),
                };
                let attachments =
                    match upload_start_attachments(self, caller, &existing.id, files).await {
                        Ok(attachments) => attachments,
                        Err(refusal) => {
                            if let Some(lane) = lane {
                                lane.failed();
                            }
                            return refusal;
                        }
                    };
                match crate::mcp::agent_attachments::deliver(
                    self,
                    &existing.id,
                    first,
                    attachments,
                    crate::mcp::agent_attachments::Delivery::Input,
                )
                .await
                {
                    Ok(_) => {}
                    Err(crate::mcp::agent_attachments::DeliverError::Surface(refusal)) => {
                        if let Some(lane) = lane {
                            lane.failed();
                        }
                        return refusal;
                    }
                    Err(crate::mcp::agent_attachments::DeliverError::Refused(r)) => {
                        record_child_not_started(self, &caller.thread_id, &existing, &r.message);
                        if let Some(lane) = lane {
                            lane.failed();
                        }
                        return internal(r.message);
                    }
                }
                if let Some(lane) = lane {
                    lane.started();
                }
                completed.push("first input");
            }
            // The child's own engine, as a new start reports it (C5-41 started metadata).
            let started = started_json(&existing, None);
            if args.mode != Some(StartMode::Wait) {
                return SurfaceResult::ok(json!({
                    "started": started,
                    "deduplicated": true,
                    "completedSteps": completed,
                }));
            }
            // A wait-mode retry keeps wait-mode semantics: this run owns the child (Stop
            // cascades to it) and the call waits for its result like the first attempt.
            self.record_wait_mode(&caller.run_id, &existing.id);
            drop(fenced);
            // Clamped like a new start's wait (C5-41).
            let waited = self
                .wait_child(
                    caller,
                    &existing.id,
                    args.timeout_ms.map(|ms| ms.min(60_000)),
                )
                .await;
            return match waited {
                SurfaceResult::Ok { value, meta, .. } => SurfaceResult::Ok {
                    value: json!({
                        "started": started,
                        "deduplicated": true,
                        "completedSteps": completed,
                        "wait": value,
                    }),
                    meta,
                    images: Vec::new(),
                },
                other => other,
            };
        }
        // Held until the child's first input made it busy, so parallel starts cannot pass the cap.
        let Some(parent_card) = self.inner.store.card(&caller.thread_id) else {
            return internal("caller thread missing");
        };
        let parent_is_plan = self.is_thread_in_plan_mode(&parent_card.id);
        // A new child: an attachment that cannot be sent refuses the start before it is made.
        if let Some(Err(refusal)) = admitted.take_if(|a| a.is_err()) {
            return refusal;
        }
        let child_interaction_mode = match crate::core::child_interaction_mode(
            parent_is_plan,
            args.interaction_mode,
            "Child task",
        ) {
            Ok(mode) => mode,
            Err(e) => return *e,
        };
        if parent_is_plan
            && args.isolation == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree)
        {
            return crate::core::plan_mode_read_only_error("thread.start (worktree)");
        }
        let selection = match child_selection(self, &parent_card, &args) {
            Ok(selection) => selection,
            Err(e) => return *e,
        };
        // v1 task.create runtimeMode: a child never runs above this thread (an unknown mode on
        // either side counts as above). v1 resolveRuntimeMode, OrchestratorMcpService.ts:409-440.
        if let Some(mode) = &args.runtime_mode
            && crate::bot::routing::exceeds(&parent_card.engine.runtime_mode, mode)
        {
            return err(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                format!(
                    "Child runtime mode {} is broader than parent mode {}.",
                    mode.as_str(),
                    parent_card.engine.runtime_mode.as_str()
                ),
            );
        }
        if let Err(error) =
            crate::core::check_child_plan_support_now(self, &selection, &child_interaction_mode)
        {
            return *error;
        }
        let title = args
            .title
            .clone()
            .unwrap_or_else(|| clamp_chars(args.task.lines().next().unwrap_or("Task").trim(), 80));
        // A bot's own delegation (GOAT2_BOT_WATCHDOG, on by default): its work ledger decides first
        // (maxLanes FIFO, STOPPED_AGAIN, JOINED_NOTE, fan-out pause). The lane is freed on any
        // return before the child accepted its task.
        let mut lane = match crate::bot::work_ledger::admit_child_start(
            self,
            &caller.thread_id,
            &title,
            &args.task,
            args.client_request_id.as_deref(),
        ) {
            Ok(lane) => lane,
            Err(answer) => return *answer,
        };
        let Some(reservation) = self.reserve_child(&caller.thread_id) else {
            return SurfaceResult::err(
                ErrorCode::ResourceExhausted,
                "child_budget",
                format!(
                    "this thread already runs {} children; wait for one to finish",
                    self.inner.opts.max_children
                ),
                true,
            );
        };
        let Some(parent) = self.inner.store.card(&caller.thread_id) else {
            return internal("caller thread missing");
        };
        let by_item_id = ItemId::new(format!(
            "mcp:{}:thread.start:{}",
            caller.run_id,
            args.client_request_id
                .clone()
                .unwrap_or_else(|| new_id("call"))
        ));
        let child_cwd = match args.cwd.clone() {
            Some(explicit) => explicit,
            None => match crate::worktree::wiring::resolve_thread_cwd(&parent).await {
                Ok(cwd) => cwd,
                Err(e) => {
                    return err(ErrorCode::Unavailable, "worktree_missing", e.to_string());
                }
            },
        };
        let child_root = std::path::PathBuf::from(&child_cwd);
        // An explicit cwd files the child under the project that holds it (MCP-T3 S6).
        let child_project =
            match crate::mcp::remote_dispatch::place_project(self, None, args.cwd.as_deref()) {
                Ok(None) if args.cwd.is_none() => parent.project_id.clone(),
                Ok(placed) => placed,
                Err(refused) => return *refused,
            };
        let child_strategy = (args.isolation
            == Some(goat2_contracts::ThreadStartMcpIsolation::Worktree))
        .then(|| (child_root.as_path(), child_worktree_strategy(Some(&parent))));
        let capability_fence = self.inner.memory.send_fence_read().await;
        let child = match crate::core::commands::create_thread_with_workspace_and_capabilities(
            self,
            child_id,
            NewThread {
                project_id: child_project,
                kind: ThreadKind::Worker,
                side_chat_of: None,
                title,
                bot_id: parent.bot_id.clone(),
                parent: Some(ParentRef {
                    thread_id: caller.thread_id.clone(),
                    by_item_id: by_item_id.clone(),
                }),
                launched_by: None,
                engine: EngineConfig {
                    interaction_mode: Some(child_interaction_mode),
                    provider_instance_id: selection.instance_id.clone(),
                    model_selection: selection,
                    runtime_mode: crate::core::commands::start_runtime_mode(
                        args.runtime_mode.clone(),
                        Some(&parent.engine.runtime_mode),
                    ),
                    cwd: child_cwd,
                },
                bot_work_kind,
            },
            child_strategy,
            args.capabilities,
        ) {
            Ok(card) => card,
            Err(e) => return internal(e),
        };
        drop(capability_fence);
        if let Some(lane) = lane.as_mut() {
            lane.bind(&child.id);
        }
        if let Err(e) = self.append(
            &caller.thread_id,
            vec![LogEvent::ChildStarted(ChildStarted {
                child_thread_id: child.id.clone(),
                task: args.task.clone(),
                by_item_id,
            })],
        ) {
            if let Some(lane) = lane {
                lane.failed();
            }
            return internal(e);
        }
        if self
            .inner
            .scheduled_tasks
            .is_scheduled_task_origin(self, &caller.thread_id, &caller.run_id)
            .await
            .unwrap_or(false)
        {
            self.inner
                .scheduled_tasks
                .mark_scheduled_descendant(child.id.clone());
        }
        let wait = args.mode == Some(StartMode::Wait);
        // Register the waiter before the child can finish; the run owns this child as a
        // wait-mode child until it ends, even if the wait times out.
        let rx = wait.then(|| {
            self.record_wait_mode(&caller.run_id, &child.id);
            let (guard, promotion) = self.register_inflight_wait(
                &caller.thread_id,
                &caller.run_id,
                super::wait_promotion::InflightWaitKind::StartWait,
                Some(&child.id),
            );
            (
                self.add_waiter_with_detached(
                    &child.id,
                    &caller.thread_id,
                    caller.run_id.clone(),
                    guard.detached_flag(),
                    false,
                ),
                guard,
                promotion,
            )
        });
        let input = NewInput {
            context_records: Vec::new(),
            caller_run: None,
            from: InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: Some(caller.thread_id.clone()),
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text: task_with_role_prefix(&args.task, args.role),
            attachments: Vec::new(),
            mode: None,
            client_request_id: format!("mcp:{}:start", child.id),
            model_override: None,
        };
        // Never fires for a child made above: bot_of_thread matches a bot's session thread
        // (bot/registry.rs), and a new Worker child is none. Kept as is (coordinator).
        if crate::bot::registry::bot_of_thread(self, &child.id)
            .is_some_and(|b| b.archived_at.is_some())
        {
            if let Some(lane) = lane {
                lane.failed();
            }
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "this bot is archived; restore it before sending messages",
            );
        }
        if let Some(lane) = lane.as_mut() {
            lane.sending();
        }
        let attachments = match upload_start_attachments(
            self,
            caller,
            &child.id,
            match admitted.take() {
                Some(Ok(files)) => files,
                _ => Vec::new(),
            },
        )
        .await
        {
            Ok(attachments) => attachments,
            Err(refusal) => {
                // Left unstarted: a retry with the same key replays the start and sends again.
                if let Some(lane) = lane {
                    lane.failed();
                }
                return refusal;
            }
        };
        match crate::mcp::agent_attachments::deliver(
            self,
            &child.id,
            input,
            attachments,
            crate::mcp::agent_attachments::Delivery::Input,
        )
        .await
        {
            Ok(_) => {}
            Err(crate::mcp::agent_attachments::DeliverError::Surface(refusal)) => {
                // Left unstarted: a retry with the same key replays the start and sends again.
                if let Some(lane) = lane {
                    lane.failed();
                }
                return refusal;
            }
            Err(crate::mcp::agent_attachments::DeliverError::Refused(r)) => {
                record_child_not_started(self, &caller.thread_id, &child, &r.message);
                if let Some(lane) = lane {
                    lane.failed();
                }
                return internal(r.message);
            }
        }
        if let Some(lane) = lane {
            lane.started();
        }
        drop(reservation);
        drop(fenced);
        let started = started_json(
            &child,
            Some(if wait {
                StartMode::Wait
            } else {
                StartMode::Async
            }),
        );
        let Some((rx, _guard, promotion)) = rx else {
            return SurfaceResult::ok(json!({
                "started": started,
                "next": "The child's result wakes this thread when it finishes; do not poll.",
            }));
        };
        let max = self.inner.opts.max_wait;
        // C5-41: a wait above 60000 ms is clamped, never refused.
        let timeout = args
            .timeout_ms
            .map_or(max, |ms| Duration::from_millis(ms.min(60_000)).min(max));
        let mut result = self
            .wait_started_child(caller, &child.id, timeout, rx, promotion)
            .await;
        if let SurfaceResult::Ok { value, .. } = &mut result {
            value["started"] = started;
        }
        result
    }

    async fn thread_send(&self, caller: &Caller, mut args: ThreadSendArgs) -> SurfaceResult {
        // waitForReply (lane goat2_mcp_reply_delivery S1): send without it, so the fence and any
        // child reservation end with the send, then wait for the reply to that input.
        if args.wait_for_reply == Some(true) {
            args.wait_for_reply = None;
            let (host, timeout_ms) = (args.host.clone(), args.wait_timeout_ms.take());
            let sent = Box::pin(self.thread_send(caller, args)).await;
            return self.attach_reply(caller, host, timeout_ms, sent).await;
        }
        if args.wait_timeout_ms.is_some() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "waitTimeoutMs needs waitForReply: true",
            );
        }
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if let Some(peer_host) = remote_host {
            if outside_client_for_caller(caller).is_none() {
                if self.is_thread_in_plan_mode(&caller.thread_id)
                    && caller.kind == ThreadKind::Worker
                {
                    return err(
                        ErrorCode::PermissionDenied,
                        "read_only_worker_parent_only",
                        "A worker in Plan mode may only message its direct parent.",
                    );
                }
                if crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                    != goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES
                {
                    return err(
                        ErrorCode::PermissionDenied,
                        "cross_context_capability_denied",
                        "A restricted context cannot verify a remote recipient's capability ceiling.",
                    );
                }
            }
            // Attachments (lane AT): the files are this machine's, admitted against this thread's
            // boundary; the peer gets their bytes on the stream that carries the message.
            let requested = args.attachments.as_ref().is_some_and(|a| !a.is_empty());
            let admitted = if requested {
                Some(
                    crate::mcp::agent_attachments::admit_for_caller(
                        self,
                        caller,
                        args.attachments.as_deref(),
                    )
                    .await,
                )
            } else {
                None
            };
            let _attachment_guard = match (requested, &args.client_request_id) {
                (true, Some(key)) => match crate::mcp::agent_attachments::guard(
                    self,
                    &format!("send:{}:{peer_host}:{key}", caller.thread_id),
                ) {
                    Ok(guard) => Some(guard),
                    Err(refusal) => return refusal,
                },
                _ => None,
            };
            return crate::mcp::remote_dispatch::thread_send_remote(
                self, caller, &peer_host, args, admitted,
            )
            .await;
        }
        let child = match self.readable_local_thread(&args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        let outside_client = outside_client_for_caller(caller);
        let verified_reply_to = if let Some(ref peer_id) = args.reply_to {
            let Some(ref client) = outside_client else {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "replyTo is only supported for outside MCP clients",
                );
            };
            match self
                .inner
                .external_mailboxes
                .verify_peer_for_token_async(
                    client.token_id.clone(),
                    peer_id.clone(),
                    crate::core::external_mailbox::now_unix_ms(),
                )
                .await
            {
                Ok(meta) => Some(meta),
                Err(e) => {
                    return SurfaceResult::Error {
                        error: e.into_surface_error(),
                    };
                }
            }
        } else {
            None
        };
        if outside_client.is_none() {
            let Some(sender) = self.inner.store.card(&caller.thread_id) else {
                return err(
                    ErrorCode::NotFound,
                    "thread_not_found",
                    "calling thread not found",
                );
            };
            // Only a run directly started by a local person counts as interactive.
            let interactive = matches!(sender.kind, ThreadKind::User | ThreadKind::Bot)
                && self
                    .inner
                    .store
                    .read_after(&sender.id, 0)
                    .ok()
                    .is_some_and(|lines| {
                        let ids = lines.iter().find_map(|line| match &line.event {
                            LogEvent::RunStarted(start) if start.run_id == caller.run_id => {
                                Some(&start.input_ids)
                            }
                            _ => None,
                        });
                        ids.is_some_and(|ids| {
                            !ids.is_empty()
                                && ids.iter().all(|id| {
                                    lines.iter().any(|line| match &line.event {
                                        LogEvent::InputAccepted(input) => {
                                            id == &input.input_id
                                                && matches!(input.from, InputSource::User)
                                                && !matches!(
                                                    input.created_by,
                                                    Some(
                                                        goat2_contracts::Actor::Agent
                                                            | goat2_contracts::Actor::System
                                                    )
                                                )
                                                && !matches!(
                                            input.creation_source,
                                            Some(
                                                goat2_contracts::CreationSource::Mcp
                                                    | goat2_contracts::CreationSource::Server
                                            )
                                        )
                                        }
                                        _ => false,
                                    })
                                })
                        })
                    })
                && !self
                    .inner
                    .scheduled_tasks
                    .is_scheduled_task_origin(self, &sender.id, &caller.run_id)
                    .await
                    .unwrap_or(true);
            let sender_caps =
                crate::bot::capabilities::effective_thread_capabilities(self, &sender.id);
            let recipient_caps =
                crate::bot::capabilities::effective_thread_capabilities(self, &child.id);
            let sender_bot = super::actor::resolve_owning_bot(self, &sender);
            let recipient_bot = super::actor::resolve_owning_bot(self, &child);
            let verdict = crate::bot::capabilities::evaluate_message_escalation(
                &sender,
                &child,
                &caller.run_id,
                &args.text,
                sender_caps,
                recipient_caps,
                sender_bot.as_ref().and_then(|b| b.tools.as_ref()),
                recipient_bot.as_ref().and_then(|b| b.tools.as_ref()),
                self.supplied_card_in_plan_mode(&sender),
                interactive,
            );
            match verdict {
                crate::bot::capabilities::EscalationVerdict::Allow => {}
                crate::bot::capabilities::EscalationVerdict::HardBlock { reason, message } => {
                    if reason != "cross_context_capability_denied"
                        || !crate::bot::routing::exceeds(
                            &sender.engine.runtime_mode,
                            &child.engine.runtime_mode,
                        )
                    {
                        return err(ErrorCode::PermissionDenied, reason, message);
                    }
                }
                crate::bot::capabilities::EscalationVerdict::NeedsHumanApproval(request) => {
                    // The approval carries the text only: files are never dropped silently.
                    if args.attachments.as_ref().is_some_and(|a| !a.is_empty()) {
                        return err(
                            ErrorCode::PermissionDenied,
                            "approval_needed",
                            "This message needs the person's approval, which cannot carry attachments; send it without them",
                        );
                    }
                    if !sender_caps.chats {
                        return err(
                            ErrorCode::PermissionDenied,
                            "capability_denied",
                            "This thread cannot send chats.",
                        );
                    }
                    if args.text.len() > BLOB_THRESHOLD_BYTES {
                        return err(
                            ErrorCode::InvalidRequest,
                            "payload_too_large",
                            "text is larger than 64 KB",
                        );
                    }
                    let _approval_lock = crate::bot::escalation::transaction().await;
                    let _fenced = match self.fence(caller).await {
                        Ok(guard) => guard,
                        Err(error) => return *error,
                    };
                    let _policy_fence = self.inner.memory.send_fence_read().await;
                    if !crate::bot::capabilities::effective_thread_capabilities(self, &sender.id)
                        .chats
                    {
                        return err(
                            ErrorCode::PermissionDenied,
                            "capability_denied",
                            "This thread cannot send chats.",
                        );
                    }
                    return match crate::bot::escalation::open(
                        self,
                        caller,
                        &child.id,
                        &args.text,
                        args.mode.clone(),
                        request.escalated_axes,
                        request.approval_digest,
                    ) {
                        Ok(result) => result,
                        Err(message) => err(
                            ErrorCode::PermissionDenied,
                            "escalation_approval_unavailable",
                            message,
                        ),
                    };
                }
            }
            let direct_parent = sender.kind == ThreadKind::Worker
                && sender
                    .parent
                    .as_ref()
                    .is_some_and(|parent| parent.thread_id == child.id);
            if !sender_caps.chats
                && !direct_parent
                && !crate::bot::routing::exceeds(
                    &sender.engine.runtime_mode,
                    &child.engine.runtime_mode,
                )
            {
                return err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "This thread cannot send chats.",
                );
            }
        }
        #[cfg(test)]
        super::commands::pause_test_memory(&format!("send-capability-pause:{}", caller.thread_id))
            .await;
        // Any thread on this host takes a message from a thread whose runtime mode covers its own
        // (GOAT 1 OrchestratorMcpService.ts:3428-3433, docs/lanes/MCP-T3.md section 1); the parent
        // path (child budget, child round, scheduled mark) stays for the caller's own children.
        let foreign =
            outside_client.is_none() && !self.is_owned_child_or_launch(&caller.thread_id, &child);
        if foreign && child.id == caller.thread_id {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "a thread cannot send to itself",
            );
        }
        let escalated = |card: &ThreadCard| {
            let client = outside_client.as_ref()?;
            let mode = &card.engine.runtime_mode;
            (client.runtime_mode_ceiling())
                .is_none_or(|c| crate::bot::routing::exceeds(&c, mode))
                .then(|| {
                    err(
                        ErrorCode::PermissionDenied,
                        "runtime_mode_escalation_denied",
                        format!(
                            "Thread {} runs in {} mode, above this client token's {} mode.",
                            card.id,
                            mode.as_str(),
                            client.mode.as_str()
                        ),
                    )
                })
        };
        if let Some(refused) = escalated(&child) {
            return refused;
        }
        if crate::bot::registry::bot_of_thread(self, &child.id)
            .is_some_and(|b| b.archived_at.is_some())
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "this bot is archived; restore it before sending messages",
            );
        }
        if args.text.len() > BLOB_THRESHOLD_BYTES {
            return err(
                ErrorCode::InvalidRequest,
                "payload_too_large",
                "text is larger than 64 KB",
            );
        }
        // Attachments (lane AT): every path admitted before anything moves; one call per key at a
        // time, so the keyed lookup below runs under the guard (design "Order and retry contract").
        // A refusal is answered only after the keyed lookup: a retry whose first call went through
        // gets that answer even when a file has moved since.
        let requested = args.attachments.as_ref().is_some_and(|a| !a.is_empty());
        let admitted = crate::mcp::agent_attachments::admit_for_caller(
            self,
            caller,
            args.attachments.as_deref(),
        )
        .await;
        let _attachment_guard = match (requested, &args.client_request_id) {
            (true, Some(key)) => match crate::mcp::agent_attachments::guard(
                self,
                &format!("send:{}:{key}", caller.thread_id),
            ) {
                Ok(guard) => Some(guard),
                Err(refusal) => return refusal,
            },
            _ => None,
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if outside_client.is_some() {
            let fresh_child = match self.own_child_or_launch(caller, &args.thread_id) {
                Ok(c) => c,
                Err(e) => return *e,
            };
            if let Some(refused) = escalated(&fresh_child) {
                return refused;
            }
        }
        // Keyed per (parent thread, key): a retry after a lost reply or a host restart finds the
        // input it already made.
        let key = args
            .client_request_id
            .as_deref()
            .map(|k| format!("mcp:{}:send:{k}", caller.thread_id));
        let found = match &key {
            Some(key) => match self.input_with_key(&child.id, key).await {
                Ok(found) => found,
                Err(e) => return *e,
            },
            None => None,
        };
        if let Some(input_id) = found {
            let mut value = json!({
                "threadId": child.id,
                "inputId": input_id,
                "messageId": input_id,
                "deduplicated": true,
            });
            self.add_baseline(&mut value, &child.id, &input_id, 0).await;
            // S3: a retry (after a lost answer or a restart that dropped the watch) watches the
            // message if nothing does, and says where its reply stands.
            if outside_client.is_some() {
                let state = self.inbox_state(caller, &child.id, &input_id, &value);
                value["inbox"] = json!(state);
                if let Some(ref meta) = verified_reply_to {
                    let _ = self
                        .inner
                        .external_mailboxes
                        .grant_reply_async(
                            child.id.as_str().to_owned(),
                            meta.peer_id.clone(),
                            crate::core::external_mailbox::now_unix_ms(),
                        )
                        .await;
                    value["replyTo"] = json!(meta.peer_id);
                    if let Some(after) = value["baselineSeq"].as_u64() {
                        self.watch_for_external_mailbox(
                            meta.peer_id.clone(),
                            child.id.clone(),
                            input_id.clone(),
                            after,
                        );
                    }
                }
            }
            return SurfaceResult::ok(value);
        }
        let child_busy = self.runtime_of(&child.id).is_some_and(|rt| rt.busy);
        // GOAT 1 checks the target's runtime mode on every send, a parent's to its own child
        // included (OrchestratorMcpService.ts:3457, resolveRuntimeMode :410-421 @9a305e95e5b): a
        // thread never messages a thread whose mode is broader than its own. Checked on the current
        // card before anything below registers a child round; the target's actor checks it again
        // under its own lock, against the card and the mode its running turn started with.
        let caller_ceiling = if outside_client.is_some() {
            None
        } else {
            let Some(mine) = self.inner.store.card(&caller.thread_id) else {
                return err(
                    ErrorCode::NotFound,
                    "thread_not_found",
                    "calling thread not found",
                );
            };
            let ceiling = mine.engine.runtime_mode;
            let current = self
                .inner
                .store
                .card(&child.id)
                .unwrap_or_else(|| child.clone());
            if crate::bot::routing::exceeds(&ceiling, &current.engine.runtime_mode) {
                return err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    format!(
                        "Thread {} runs in {} mode, above this thread's {} mode.",
                        current.id,
                        current.engine.runtime_mode.as_str(),
                        ceiling.as_str()
                    ),
                );
            }
            // An agent's send never reaches an archived thread, its own child included (GOAT 1
            // ThreadManagementService.ts:1326-1327 @9a305e95e5b); refused here too, before a child
            // round is registered.
            if current.archived_at.is_some() {
                return thread_send_refusal(crate::core::actor::Refusal::new(
                    crate::api::Reason::NotAllowed,
                    "the thread is archived",
                ));
            }
            Some(ceiling)
        };
        let attachments = if !requested {
            Vec::new()
        } else {
            let admitted = match admitted {
                Ok(admitted) => admitted,
                Err(refusal) => return refusal,
            };
            let scope = format!(
                "agent:{}:send:{}:{}",
                caller.thread_id,
                child.id,
                args.client_request_id
                    .clone()
                    .unwrap_or_else(|| new_id("call"))
            );
            match crate::mcp::agent_attachments::upload_into(
                self,
                Some(&child.id),
                admitted,
                &scope,
            )
            .await
            {
                Ok(attachments) => attachments,
                Err(refusal) => return refusal,
            }
        };
        let _reservation = if child_busy || outside_client.is_some() || foreign {
            None
        } else {
            match self.reserve_child(&caller.thread_id) {
                Some(r) => Some(r),
                None => {
                    return SurfaceResult::err(
                        ErrorCode::ResourceExhausted,
                        "child_budget",
                        self.child_budget_message(),
                        true,
                    );
                }
            }
        };
        // Register a new round before admitting its input; a retry sees the parent's folded
        // registration if a crash interrupts admission.
        if !child_busy
            && let Some(parent) = &child.parent
            && parent.thread_id == caller.thread_id
        {
            let _registration = self
                .inner
                .child_registrations
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(parent_fold) = self.inner.store.fold(&parent.thread_id)
                && !parent_fold.running_child_ids.contains(&child.id)
            {
                let child_fold = self.inner.store.fold(&child.id);
                let accepted_inputs_before = child_fold.as_ref().map(|fold| fold.counters.inputs);
                if child_fold.is_some_and(|fold| fold.report.is_some())
                    && let Err(e) = self.append(
                        &child.id,
                        vec![LogEvent::ThreadChanged(Box::new(
                            goat2_contracts::ThreadChanged {
                                report: Some(None),
                                ..Default::default()
                            },
                        ))],
                    )
                {
                    return internal(e);
                }
                let by_item_id = ItemId::new(format!(
                    "mcp:{}:thread.send:{}:{}",
                    caller.run_id,
                    child.id,
                    args.client_request_id
                        .clone()
                        .unwrap_or_else(|| new_id("call"))
                ));
                if let Err(e) = self.append(
                    &parent.thread_id,
                    vec![
                        LogEvent::ThreadChanged(Box::new(goat2_contracts::ThreadChanged {
                            child_registration: Some(goat2_contracts::ChildRegistration {
                                child_thread_id: child.id.clone(),
                                accepted_inputs_before,
                            }),
                            ..Default::default()
                        })),
                        LogEvent::ChildStarted(ChildStarted {
                            child_thread_id: child.id.clone(),
                            task: args.text.clone(),
                            by_item_id,
                        }),
                    ],
                ) {
                    return internal(e);
                }
            }
        }
        if outside_client.is_none()
            && !foreign
            && self
                .inner
                .scheduled_tasks
                .is_scheduled_task_origin(self, &caller.thread_id, &caller.run_id)
                .await
                .unwrap_or(false)
        {
            self.inner
                .scheduled_tasks
                .mark_scheduled_descendant(child.id.clone());
        }
        let admitted_text = if let Some(ref meta) = verified_reply_to {
            let banner = crate::core::external_mailbox::format_external_provenance(
                &meta.peer_id,
                &meta.label,
            );
            format!("{banner}\n{}", args.text)
        } else {
            args.text
        };
        let input = NewInput {
            context_records: Vec::new(),
            caller_run: None,
            from: InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: if outside_client.is_some() {
                None
            } else {
                Some(caller.thread_id.clone())
            },
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text: admitted_text,
            attachments: Vec::new(),
            // MCP and agent-to-agent messages always steer into an active turn unless
            // interrupting; unknown modes remain untouched so validation rejects them.
            mode: crate::core::actor::agent_send_mode(args.mode),
            client_request_id: key
                .unwrap_or_else(|| format!("mcp:{}:send:{}", caller.thread_id, new_id("call"))),
            model_override: None,
        };
        // Every sender carries a ceiling the target actor checks under its own lock: a thread its
        // own runtime mode, an outside client its token's (none for a read-only token).
        let ceiling = match caller_ceiling {
            Some(ceiling) => ceiling,
            None => {
                let Some(ceiling) = outside_client
                    .as_ref()
                    .and_then(|client| client.runtime_mode_ceiling())
                else {
                    return SurfaceResult::err(
                        ErrorCode::PermissionDenied,
                        "capability_denied",
                        "This tool changes the environment, and this MCP client was approved for read-only access.",
                        false,
                    );
                };
                ceiling
            }
        };
        // Where to look for this input's line afterwards (`baselineSeq`).
        let before_send = self
            .inner
            .store
            .card(&child.id)
            .map_or(0, |c| c.applied_seq);
        let admit = match crate::mcp::agent_attachments::deliver(
            self,
            &child.id,
            input,
            attachments,
            crate::mcp::agent_attachments::Delivery::InputWithCeiling(ceiling),
        )
        .await
        {
            Ok(ack) => Ok(ack),
            Err(crate::mcp::agent_attachments::DeliverError::Refused(refusal)) => Err(refusal),
            Err(crate::mcp::agent_attachments::DeliverError::Surface(refusal)) => return refusal,
        };
        match admit {
            Ok(InputAck { input_id, run_id }) => {
                let mut value = json!({
                    "threadId": child.id,
                    "inputId": input_id,
                    "messageId": input_id,
                    "steeredInto": run_id,
                    "runId": run_id,
                });
                self.add_baseline(&mut value, &child.id, &input_id, before_send)
                    .await;
                // S3: an outside client's message gets its reply filed in that client's inbox.
                if outside_client.is_some() {
                    let state = self.inbox_state(caller, &child.id, &input_id, &value);
                    value["inbox"] = json!(state);
                    if let Some(ref meta) = verified_reply_to {
                        let _ = self
                            .inner
                            .external_mailboxes
                            .grant_reply_async(
                                child.id.as_str().to_owned(),
                                meta.peer_id.clone(),
                                crate::core::external_mailbox::now_unix_ms(),
                            )
                            .await;
                        value["replyTo"] = json!(meta.peer_id);
                        if let Some(after) = value["baselineSeq"].as_u64() {
                            self.watch_for_external_mailbox(
                                meta.peer_id.clone(),
                                child.id.clone(),
                                input_id.clone(),
                                after,
                            );
                        }
                    }
                }
                SurfaceResult::ok(value)
            }
            Err(r) if r.code == crate::api::Reason::RuntimeModeEscalationDenied => {
                SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    r.message,
                    false,
                )
            }
            Err(r) if r.code == crate::api::Reason::InteractionModeEscalationDenied => {
                SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "interaction_mode_escalation_denied",
                    r.message,
                    false,
                )
            }
            Err(r)
                if matches!(
                    r.code,
                    crate::api::Reason::CrossContextCapabilityDenied
                        | crate::api::Reason::ReadOnlyWorkerParentOnly
                        | crate::api::Reason::CapabilityDenied
                ) =>
            {
                SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    r.code.as_str(),
                    r.message,
                    false,
                )
            }
            Err(r) => thread_send_refusal(r),
        }
    }

    async fn thread_replies_read(&self, caller: &Caller, thread_id: ThreadId) -> SurfaceResult {
        if let Some(denied) = history_denial(self, caller, &thread_id) {
            return denied.into();
        }
        // thread.read's authorization: any thread of this machine (readable_local_thread); the MCP
        // edge checks a client token's scope.
        let card = match self.readable_local_thread(&thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        let lines = match self.log_after(&card.id, 0).await {
            Ok(lines) => lines,
            Err(e) => return *e,
        };
        let running = self
            .inner
            .store
            .card_and_fold(&card.id)
            .is_some_and(|(_, fold)| fold.active_run_id.is_some());
        match serde_json::to_value(crate::api::replies_snapshot(&card.id, &lines, running)) {
            Ok(value) => SurfaceResult::ok(value),
            Err(e) => internal(e),
        }
    }

    fn thread_replies_watch(
        &self,
        caller: &Caller,
        thread_id: &ThreadId,
    ) -> Result<tokio::sync::mpsc::Receiver<()>, Box<SurfaceError>> {
        if let Some(denied) = history_denial(self, caller, thread_id) {
            return Err(Box::new(denied));
        }
        use tokio::sync::broadcast::error::RecvError;
        if self.is_shutting_down() {
            return Err(Box::new(SurfaceError::new(
                ErrorCode::Unavailable,
                "host_shutting_down",
                "host is shutting down",
                false,
            )));
        }
        let card = self.readable_local_thread(thread_id).map_err(|e| {
            Box::new(match *e {
                SurfaceResult::Error { error } => error,
                _ => SurfaceError::new(
                    ErrorCode::Internal,
                    "internal",
                    "cannot watch the thread",
                    false,
                ),
            })
        })?;
        let (mut live, _) = self.watch(&card.id);
        // One slot: changes in a burst coalesce into one update, and a slow listener never
        // backs up the thread's broadcast.
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tx.closed() => return,
                    msg = live.recv() => match msg {
                        Ok(crate::api::ThreadLive::Line(line))
                            if matches!(
                                line.event,
                                LogEvent::RunStarted(_)
                                    | LogEvent::RunFinished(_)
                                    | LogEvent::RequestOpened(_)
                                    | LogEvent::RequestResolved(_)
                            ) =>
                        {
                            let _ = tx.try_send(());
                        }
                        Ok(_) => {}
                        // Missed lines may hold a change: say so, the reader rereads.
                        Err(RecvError::Lagged(_)) => {
                            let _ = tx.try_send(());
                        }
                        Err(RecvError::Closed) => return,
                    },
                }
            }
        });
        self.track(&task);
        if self.is_shutting_down() {
            task.abort();
            return Err(Box::new(SurfaceError::new(
                ErrorCode::Unavailable,
                "host_shutting_down",
                "host is shutting down",
                false,
            )));
        }
        Ok(rx)
    }

    async fn thread_replies_inbox(
        &self,
        caller: &Caller,
        args: crate::api::ThreadRepliesInboxArgs,
    ) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none() {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "thread.replies_inbox is for outside MCP clients: a thread gets its children's results as wakes and waits for other replies with thread.wait",
            );
        }
        let now = self.inbox_now();
        let read = self
            .inner
            .reply_inbox
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .read(
                caller.thread_id.as_str(),
                args.after_delivery_id.as_deref(),
                args.limit.map_or(50, |n| n as usize),
                now,
            );
        let read = match read {
            Ok(read) => read,
            Err(crate::api::BadCursor) => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "afterDeliveryId is not a delivery id this host gave out: pass a nextAfterDeliveryId or deliveryId as it was returned, or leave it out to read from the start",
                );
            }
        };
        match serde_json::to_value(read) {
            Ok(value) => SurfaceResult::ok(value),
            Err(e) => internal(e),
        }
    }

    async fn mailbox_register(
        &self,
        caller: &Caller,
        args: crate::api::MailboxRegisterArgs,
    ) -> SurfaceResult {
        let Some(client) = outside_client_for_caller(caller) else {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "mailbox.register is only for outside MCP clients",
            );
        };
        let now_ms = crate::core::external_mailbox::now_unix_ms();
        match self
            .inner
            .external_mailboxes
            .register_async(
                client.token_id.clone(),
                args.label,
                args.session_hint,
                args.ttl_sec,
                now_ms,
            )
            .await
        {
            Ok(res) => match serde_json::to_value(res) {
                Ok(v) => SurfaceResult::ok(v),
                Err(e) => internal(e),
            },
            Err(e) => SurfaceResult::Error {
                error: e.into_surface_error(),
            },
        }
    }

    async fn mailbox_send(
        &self,
        caller: &Caller,
        args: crate::api::MailboxSendArgs,
    ) -> SurfaceResult {
        if outside_client_for_caller(caller).is_some() {
            return SurfaceResult::err(
                ErrorCode::Unauthenticated,
                "thread_credential_required",
                "mailbox.send requires a live GOAT thread",
                false,
            );
        }
        let mut grant_candidates = vec![caller.thread_id.as_str().to_owned()];
        if let Some(card) = self.inner.store.card(&caller.thread_id)
            && let Some(parent) = card.parent
        {
            grant_candidates.push(parent.thread_id.as_str().to_owned());
        }
        let now_ms = crate::core::external_mailbox::now_unix_ms();
        match self
            .inner
            .external_mailboxes
            .send_async(
                args.peer_id,
                caller.thread_id.as_str().to_owned(),
                "local".to_owned(),
                args.kind.unwrap_or_default(),
                args.text,
                args.in_reply_to_input_id,
                args.client_request_id,
                Some(grant_candidates),
                now_ms,
            )
            .await
        {
            Ok(res) => match serde_json::to_value(res) {
                Ok(v) => SurfaceResult::ok(v),
                Err(e) => internal(e),
            },
            Err(e) => SurfaceResult::Error {
                error: e.into_surface_error(),
            },
        }
    }

    async fn mailbox_read(
        &self,
        caller: &Caller,
        args: crate::api::MailboxReadArgs,
    ) -> SurfaceResult {
        let Some(client) = outside_client_for_caller(caller) else {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "mailbox.read is only for outside MCP clients",
            );
        };
        let now_ms = crate::core::external_mailbox::now_unix_ms();
        match self
            .inner
            .external_mailboxes
            .read_async(
                client.token_id.clone(),
                args.peer_id,
                args.mailbox_token,
                args.after_seq.unwrap_or(0),
                args.limit,
                crate::core::external_mailbox::MAILBOX_PAGE_MAX_BYTES,
                now_ms,
            )
            .await
        {
            Ok(res) => match serde_json::to_value(res) {
                Ok(v) => SurfaceResult::ok(v),
                Err(e) => internal(e),
            },
            Err(e) => SurfaceResult::Error {
                error: e.into_surface_error(),
            },
        }
    }

    async fn mailbox_wait(
        &self,
        caller: &Caller,
        args: crate::api::MailboxWaitArgs,
    ) -> SurfaceResult {
        let Some(client) = outside_client_for_caller(caller) else {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "mailbox.wait is only for outside MCP clients",
            );
        };
        match self
            .inner
            .external_mailboxes
            .wait(
                &client.token_id,
                &args.peer_id,
                &args.mailbox_token,
                args.after_seq.unwrap_or(0),
                args.timeout_ms,
                args.limit,
                crate::core::external_mailbox::MAILBOX_PAGE_MAX_BYTES,
                crate::core::external_mailbox::now_unix_ms,
            )
            .await
        {
            Ok(res) => match serde_json::to_value(res) {
                Ok(v) => SurfaceResult::ok(v),
                Err(e) => internal(e),
            },
            Err(e) => SurfaceResult::Error {
                error: e.into_surface_error(),
            },
        }
    }

    async fn mailbox_close(
        &self,
        caller: &Caller,
        args: crate::api::MailboxCloseArgs,
    ) -> SurfaceResult {
        let Some(client) = outside_client_for_caller(caller) else {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "mailbox.close is only for outside MCP clients",
            );
        };
        let now_ms = crate::core::external_mailbox::now_unix_ms();
        match self
            .inner
            .external_mailboxes
            .close_async(
                client.token_id.clone(),
                args.peer_id,
                args.mailbox_token,
                now_ms,
            )
            .await
        {
            Ok(res) => match serde_json::to_value(res) {
                Ok(v) => SurfaceResult::ok(v),
                Err(e) => internal(e),
            },
            Err(e) => SurfaceResult::Error {
                error: e.into_surface_error(),
            },
        }
    }

    async fn refresh_send_inbox(
        &self,
        caller: &Caller,
        mut result: SurfaceResult,
    ) -> SurfaceResult {
        let Some(outside_client) = outside_client_for_caller(caller) else {
            return result;
        };
        let SurfaceResult::Ok { value, .. } = &mut result else {
            return result;
        };
        let thread = value["threadId"].as_str().map(ThreadId::new);
        let input = value["inputId"].as_str().map(goat2_contracts::InputId::new);
        let baseline_seq = value["baselineSeq"].as_u64();

        // P2-2: Re-attach external mailbox auto-mirroring when a keyed `thread.send { replyTo }`
        // replays after restart, covering both local sends and remote sends (which omit `inbox`).
        if let (Some(peer_id), Some(thread_ref), Some(input_ref), Some(after_seq)) = (
            value["replyTo"].as_str(),
            thread.as_ref(),
            input.as_ref(),
            baseline_seq,
        ) {
            let now_ms = crate::core::external_mailbox::now_unix_ms();
            if self
                .inner
                .external_mailboxes
                .verify_peer_for_token_async(
                    outside_client.token_id.clone(),
                    peer_id.to_owned(),
                    now_ms,
                )
                .await
                .is_ok()
            {
                match crate::mcp::remote_dispatch::resolve_target_host(self, value["host"].as_str())
                {
                    Ok(Some(peer_host)) => {
                        self.watch_remote_for_external_mailbox(
                            caller.clone(),
                            peer_host,
                            peer_id.to_owned(),
                            thread_ref.clone(),
                            input_ref.clone(),
                            after_seq,
                        );
                    }
                    Ok(None) if self.readable_local_thread(thread_ref).is_ok() => {
                        let _ = self
                            .inner
                            .external_mailboxes
                            .grant_reply_async(
                                thread_ref.as_str().to_owned(),
                                peer_id.to_owned(),
                                now_ms,
                            )
                            .await;
                        self.watch_for_external_mailbox(
                            peer_id.to_owned(),
                            thread_ref.clone(),
                            input_ref.clone(),
                            after_seq,
                        );
                    }
                    Ok(None) | Err(_) => {}
                }
            }
        }

        // Only a local send's answer has `inbox` (a send with `host` has none).
        if value.get("inbox").is_none() {
            return result;
        }
        let (Some(thread), Some(input)) = (thread, input) else {
            return result;
        };
        let state = if self.readable_local_thread(&thread).is_ok() {
            self.inbox_state(caller, &thread, &input, value)
        } else {
            "unavailable"
        };
        value["inbox"] = json!(state);
        result
    }

    // v1 `ThreadDiffMcpService.ts:38-56`: authorize before checking the range.
    async fn thread_turn_diff(
        &self,
        caller: &Caller,
        args: crate::api::ThreadTurnDiffArgs,
    ) -> SurfaceResult {
        if let Some(denied) = history_denial(self, caller, &args.thread_id) {
            return denied.into();
        }
        let card = match self.readable_local_thread(&args.thread_id) {
            Ok(card) => card,
            Err(e) => return *e,
        };
        if args.from_turn_count > args.to_turn_count {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_request",
                "fromTurnCount must be at most toTurnCount.",
            );
        }
        if args.from_turn_count == 0 && args.to_turn_count == 0 {
            return SurfaceResult::ok(json!({"threadId": args.thread_id, "fromTurnCount": 0,
                "toTurnCount": 0, "diff": "", "truncated": false}));
        }
        let (patch, source_truncated) = match self
            .inner
            .checkpoints
            .turn_range_patch(
                &args.thread_id,
                card.resolved_cwd(),
                args.from_turn_count,
                args.to_turn_count,
                args.ignore_whitespace.unwrap_or(true),
            )
            .await
        {
            Ok(patch) => patch,
            Err(e) => {
                return err(
                    ErrorCode::Unavailable,
                    "orchestration_error",
                    format!("Unable to read the thread's diff: {e}"),
                );
            }
        };
        // v1 `readBudget.ts:43-56`: cap JSON-escaped bytes, preserving UTF-8 boundaries.
        let mut value = json!({"threadId": args.thread_id, "fromTurnCount": args.from_turn_count,
            "toTurnCount": args.to_turn_count, "diff": "", "truncated": false});
        let budget =
            (256 * 1024usize).saturating_sub(serde_json::to_vec(&value).expect("JSON value").len());
        let mut used = 0;
        let mut end = 0;
        for (at, ch) in patch.char_indices() {
            let size = serde_json::to_string(&ch.to_string())
                .expect("string")
                .len()
                - 2;
            if used + size > budget {
                break;
            }
            used += size;
            end = at + ch.len_utf8();
        }
        value["diff"] = json!(&patch[..end]);
        value["truncated"] = json!(source_truncated || end < patch.len());
        SurfaceResult::ok(value)
    }

    async fn thread_read(&self, caller: &Caller, args: ThreadReadArgs) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none()
            && (args.thread_id != caller.thread_id || args.host.is_some())
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot read other conversation history.",
            );
        }
        let view = match args.view.as_deref().map(str::trim) {
            None => ThreadReadView::Default,
            Some("messages") => ThreadReadView::Messages,
            Some("activity") => ThreadReadView::Activity,
            Some("summary") => ThreadReadView::Summary,
            Some(other) => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    format!(
                        "invalid view '{other}'; expected 'messages', 'activity', or 'summary'"
                    ),
                );
            }
        };
        if args.limit == Some(0) || args.tail == Some(0) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "limit and tail must be at least 1",
            );
        }
        if args.run_limit == Some(0) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "runLimit must be at least 1",
            );
        }
        if args.max_chars_per_item == Some(0) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "maxCharsPerItem must be at least 1",
            );
        }
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if let Some(peer_host) = remote_host {
            return crate::mcp::remote_dispatch::thread_read_remote(self, caller, &peer_host, args)
                .await;
        }
        let card = match self.readable_local_thread(&args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        if view == ThreadReadView::Summary {
            let rt = self.runtime_of(&card.id);
            let busy = rt.as_ref().is_some_and(|r| r.busy);
            let report_json = rt.and_then(|r| r.report).map(|(outcome, summary)| {
                json!({
                    "outcome": outcome,
                    "summary": summary,
                })
            });
            let fenced = self.with_fence(card);
            let card_val = card_json(&fenced);
            return SurfaceResult::ok(json!({
                "view": "summary",
                "card": card_val,
                "thread": card_val,
                "lines": [],
                "hasMore": false,
                "nextBefore": serde_json::Value::Null,
                "summaryDigest": {
                    "status": fenced.status,
                    "running": busy,
                    "activeRunId": fenced.active_run_id,
                    "openAsks": fenced.open_asks,
                    "latestAnswerExcerpt": fenced.latest_answer_excerpt,
                    "result": report_json,
                },
            }));
        }
        let limit = args.limit.or(args.tail).unwrap_or(20).clamp(1, 100) as usize;
        let before = args.before.unwrap_or(u64::MAX);
        let after_position = args.after_position;
        let run_limit = args.run_limit.map(|n| n.clamp(1, 50) as usize);
        let max_chars_per_item = args.max_chars_per_item.map(|n| n.clamp(1, 20_000) as usize);
        let store = self.inner.store.clone();
        let id = card.id.clone();
        let page = tokio::task::spawn_blocking(move || store.read_page(&id, before, limit)).await;
        match page {
            Ok(Ok((mut lines, mut store_has_more))) => {
                if let Some(after) = after_position {
                    if lines.first().is_some_and(|l| l.seq <= after) {
                        store_has_more = false;
                    }
                    lines.retain(|l| l.seq > after);
                }
                if view == ThreadReadView::Messages {
                    lines.retain(|l| is_message_view_event(&l.event));
                } else if view == ThreadReadView::Activity {
                    lines.retain(|l| is_activity_view_event(&l.event));
                }
                let mut trimmed_by_runs = false;
                if let Some(max_runs) = run_limit {
                    let mut kept_runs = std::collections::HashSet::new();
                    for line in lines.iter().rev() {
                        if let Some(rid) = log_event_run_id(&line.event)
                            && kept_runs.len() < max_runs
                        {
                            kept_runs.insert(rid);
                        }
                    }
                    let before_len = lines.len();
                    lines.retain(|line| {
                        log_event_run_id(&line.event).is_none_or(|rid| kept_runs.contains(&rid))
                    });
                    if lines.len() < before_len {
                        trimmed_by_runs = true;
                    }
                }
                if let Some(max_chars) = max_chars_per_item {
                    for line in &mut lines {
                        truncate_log_line_text(line, max_chars);
                    }
                }
                let (lines, trimmed_by_bytes) =
                    cap_thread_read_lines(lines, THREAD_READ_PAGE_MAX_BYTES);
                let has_more = store_has_more || trimmed_by_bytes || trimmed_by_runs;
                let next_before = lines.first().map(|l| l.seq);
                let card_val = card_json(&self.with_fence(card));
                let mut response = json!({
                    "card": card_val,
                    "thread": card_val,
                    "lines": lines,
                    "hasMore": has_more,
                    "nextBefore": if has_more { next_before } else { None },
                });
                if let Some(view_name) = view.as_str() {
                    response["view"] = json!(view_name);
                }
                SurfaceResult::ok(response)
            }
            Ok(Err(e)) => internal(e),
            Err(e) => internal(e),
        }
    }

    async fn thread_list(&self, caller: &Caller, args: ThreadListArgs) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot list conversation history.",
            );
        }
        self.thread_list_peer_authorized(caller, args).await
    }

    async fn thread_wait(&self, caller: &Caller, args: ThreadWaitArgs) -> SurfaceResult {
        if args.host.is_some()
            && outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot read remote conversation history.",
            );
        }
        if let Some(denied) = history_denial(self, caller, &args.thread_id) {
            return denied.into();
        }
        if let Some(ref run_id) = args.run_id
            && run_id.as_str().trim().is_empty()
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "runId must not be empty",
            );
        }
        if args.reply_mode() {
            return self.thread_wait_reply(caller, args).await;
        }
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if let Some(peer_host) = remote_host {
            return err(
                ErrorCode::Unavailable,
                "not_supported",
                format!(
                    "Remote thread.wait on host '{peer_host}' waits only for a reply: pass afterSeq (thread.send's baselineSeq), inputId or returnReply"
                ),
            );
        }
        let card = match self.readable_local_thread(&args.thread_id) {
            Ok(c) if c.id != caller.thread_id => c,
            Ok(_) => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "cannot wait on itself",
                );
            }
            Err(e) => return *e,
        };
        let max_wait = self.inner.opts.max_wait;
        let total_budget = args
            .timeout_ms
            .map_or(max_wait, |ms| Duration::from_millis(ms).min(max_wait));
        let deadline = tokio::time::Instant::now() + total_budget;

        let mut base_result = if let Some(ref wanted_run) = args.run_id {
            let active_matches = self
                .runtime_of(&card.id)
                .and_then(|rt| rt.active_run)
                .as_ref()
                == Some(wanted_run);
            if active_matches {
                let budget = Some(total_budget.as_millis() as u64);
                self.wait_run_end(caller, &card.id, Some(wanted_run), budget)
                    .await
            } else {
                let lines = match self.whole_log(&card.id).await {
                    Ok(lines) => lines,
                    Err(e) => return *e,
                };
                if let Some(finished) = lines.iter().rev().find_map(|l| match &l.event {
                    LogEvent::RunFinished(f) if f.run_id == *wanted_run => Some(f),
                    _ => None,
                }) {
                    SurfaceResult::ok(json!({
                        "released": "completed",
                        "runId": wanted_run,
                        "outcome": finished.outcome,
                        "card": card_json(&self.with_fence(card.clone())),
                    }))
                } else if lines
                    .iter()
                    .any(|l| matches!(&l.event, LogEvent::RunStarted(s) if s.run_id == *wanted_run))
                {
                    SurfaceResult::ok(json!({
                        "released": "unknown",
                        "runId": wanted_run,
                        "card": card_json(&self.with_fence(card.clone())),
                    }))
                } else {
                    return err(
                        ErrorCode::NotFound,
                        "run_not_found",
                        format!("no run {} on thread {}", wanted_run, card.id),
                    );
                }
            }
        } else {
            self.wait_run_end(caller, &card.id, None, args.timeout_ms)
                .await
        };

        if args.until_delegated_work_settled == Some(true) {
            loop {
                let SurfaceResult::Ok { ref mut value, .. } = base_result else {
                    return base_result;
                };
                if value.get("waitTimedOut") == Some(&json!(true))
                    || value.get("released") == Some(&json!("promoted_to_background"))
                {
                    value["delegatedWorkSettled"] = json!(false);
                    return base_result;
                }
                // The caller never waits on its own run (it may be a busy child of the target).
                let busy_child = self.inner.store.cards().into_iter().find(|c| {
                    c.id != caller.thread_id
                        && self.is_owned_child_or_launch(&card.id, c)
                        && self.runtime_of(&c.id).is_some_and(|rt| rt.busy)
                });
                let wait_target = if let Some(child) = busy_child {
                    Some(child.id)
                } else if self.runtime_of(&card.id).is_some_and(|rt| rt.busy) {
                    Some(card.id.clone())
                } else {
                    None
                };
                let Some(next_target) = wait_target else {
                    value["delegatedWorkSettled"] = json!(true);
                    return base_result;
                };
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return SurfaceResult::ok(json!({
                        "released": "timeout",
                        "waitTimedOut": true,
                        "delegatedWorkSettled": false,
                        "childThreadId": card.id,
                        "next": "Do not poll: delegated work wakes this thread when it settles.",
                    }));
                }
                base_result = self
                    .wait_run_end(
                        caller,
                        &next_target,
                        None,
                        Some(remaining.as_millis() as u64),
                    )
                    .await;
            }
        }

        base_result
    }

    async fn authorize_thread_interrupt(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadInterruptArgs,
    ) -> Result<(), SurfaceError> {
        // A thread on another machine is authorized there, against its launch binding.
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {}
            Err(SurfaceResult::Error { error }) => return Err(error),
            Err(_) => {
                return Err(SurfaceError::new(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "invalid host",
                    false,
                ));
            }
        }
        let card = self
            .own_child_or_launch(caller, &args.thread_id)
            .map_err(refusal)?;
        if let Some(client) = outside_client_for_caller(caller)
            && client.runtime_mode_ceiling().is_none_or(|ceiling| {
                crate::bot::routing::exceeds(&ceiling, &card.engine.runtime_mode)
            })
        {
            return Err(SurfaceError::new(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                format!(
                    "Thread {} runs in {} mode, above this client token's {} mode.",
                    card.id,
                    card.engine.runtime_mode.as_str(),
                    client.mode.as_str()
                ),
                false,
            ));
        }
        Ok(())
    }

    async fn thread_interrupt(
        &self,
        caller: &Caller,
        args: crate::api::ThreadInterruptArgs,
    ) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(peer_host)) => {
                return crate::mcp::remote_dispatch::thread_interrupt_remote(
                    self, caller, &peer_host, args,
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        if let Err(error) = self.authorize_thread_interrupt(caller, &args).await {
            return error.into();
        }
        if args.stop_cascade {
            return err(
                ErrorCode::Unavailable,
                "not_available",
                "stopCascade is not available yet",
            );
        }
        // Held across the interrupt as thread_stop holds it across Msg::Stop: a call whose run
        // has ended (or was fenced by a person's Stop) interrupts nothing (lane E P2).
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(error) = self.authorize_thread_interrupt(caller, &args).await {
            return error.into();
        }
        let id = args.thread_id.clone();
        let input = crate::api::InterruptArgs {
            thread_id: args.thread_id,
            run_id: args.run_id,
            reason: args.reason,
            stopped_by: None,
            stop_cascade: false,
            client_request_id: Some(mcp_command_key(
                caller,
                "thread.interrupt",
                &args.client_request_id,
            )),
        };
        let interrupt_result = if let Some(client) = outside_client_for_caller(caller) {
            let Some(ceiling) = client.runtime_mode_ceiling() else {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "This tool changes the environment, and this MCP client was approved for read-only access.",
                    false,
                );
            };
            self.interrupt_thread_with_ceiling(input, false, ceiling)
                .await
        } else {
            self.interrupt_thread(input, false).await
        };
        match interrupt_result {
            // v1's result shape (entries/thread.ts thread.interrupt): stopCascade and
            // childrenStopped are echoed so v1 callers reading them keep working.
            Ok(outcome) => SurfaceResult::ok(json!({
                "threadId": id,
                "runId": outcome.run_id,
                "status": outcome.status,
                "stopCascade": outcome.stop_cascade,
                "childrenStopped": outcome.children_stopped,
            })),
            Err(r) => {
                let e = crate::api::command_error(r.code, r.message);
                SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
            }
        }
    }

    async fn thread_stop(&self, caller: &Caller, args: ThreadStopArgs) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(peer_host)) => {
                return crate::mcp::remote_dispatch::thread_stop_remote(
                    self,
                    caller,
                    &peer_host,
                    args.thread_id,
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        let card = match self.own_child_or_launch(caller, &args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        match ask(self, &card.id, |tx| Msg::Stop {
            hold: false,
            reply: Some(tx),
        })
        .await
        {
            Ok(run) => SurfaceResult::ok(json!({ "threadId": card.id, "stoppedRunId": run })),
            Err(r) => internal(r.message),
        }
    }

    async fn report_result(&self, caller: &Caller, args: ReportResultArgs) -> SurfaceResult {
        if caller.kind != ThreadKind::Worker {
            return err(
                ErrorCode::FailedPrecondition,
                "not_a_worker",
                "only a worker thread reports a result to its parent",
            );
        }
        if let Some(ref target_run) = args.run_id {
            if target_run.as_str().trim().is_empty() {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "runId must not be empty",
                );
            }
            if target_run != &caller.run_id {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_run",
                    format!(
                        "runId '{}' does not match active run '{}'",
                        target_run, caller.run_id
                    ),
                );
            }
        }
        let branch = if let Some(ref raw) = args.branch {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.chars().count() > 512 {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "branch must be 1 to 512 characters",
                );
            }
            Some(trimmed.to_owned())
        } else {
            None
        };
        let commits = if let Some(ref raw_commits) = args.commits {
            if raw_commits.len() > 100 {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "commits accepts at most 100 entries",
                );
            }
            let mut cleaned = Vec::with_capacity(raw_commits.len());
            for c in raw_commits {
                let trimmed = c.trim();
                if !(4..=64).contains(&trimmed.len())
                    || !trimmed.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        format!("invalid commit SHA '{c}'"),
                    );
                }
                cleaned.push(trimmed.to_owned());
            }
            Some(cleaned)
        } else {
            None
        };
        let pull_requests = if let Some(ref raw_prs) = args.pull_requests {
            if raw_prs.len() > 20 {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "pullRequests accepts at most 20 entries",
                );
            }
            let mut cleaned = Vec::with_capacity(raw_prs.len());
            for pr in raw_prs {
                let trimmed = pr.trim();
                let Ok(parsed) = url::Url::parse(trimmed) else {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        format!("invalid pull request URL '{pr}'"),
                    );
                };
                if !matches!(parsed.scheme(), "http" | "https")
                    || parsed.host_str().is_none_or(str::is_empty)
                {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        format!("pull request URL must use http or https: '{pr}'"),
                    );
                }
                cleaned.push(trimmed.to_owned());
            }
            Some(cleaned)
        } else {
            None
        };
        let tests = if let Some(ref raw_tests) = args.tests {
            if raw_tests.len() > 100 {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "tests accepts at most 100 entries",
                );
            }
            let mut cleaned = Vec::with_capacity(raw_tests.len());
            for t in raw_tests {
                let trimmed = t.trim();
                if trimmed.is_empty() {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "test entries must not be empty",
                    );
                }
                cleaned.push(trimmed.to_owned());
            }
            Some(cleaned)
        } else {
            None
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let mut full_summary = args.summary;
        if let Some(ref b) = branch {
            full_summary.push_str(&format!("\nBranch: {b}"));
        }
        if let Some(ref c) = commits
            && !c.is_empty()
        {
            full_summary.push_str(&format!("\nCommits: {}", c.join(", ")));
        }
        if let Some(ref prs) = pull_requests
            && !prs.is_empty()
        {
            full_summary.push_str(&format!("\nPull requests: {}", prs.join(", ")));
        }
        if let Some(ref ts) = tests
            && !ts.is_empty()
        {
            full_summary.push_str(&format!("\nTests: {}", ts.join("; ")));
        }
        let summary = goat2_contracts::text::clamp_bytes(
            &full_summary,
            goat2_contracts::limits::CHILD_SUMMARY_MAX_BYTES,
        );
        let outcome = match args.outcome {
            crate::api::ReportOutcome::Succeeded => goat2_contracts::ThreadReportOutcome::Succeeded,
            crate::api::ReportOutcome::Failed => goat2_contracts::ThreadReportOutcome::Failed,
            crate::api::ReportOutcome::Blocked => goat2_contracts::ThreadReportOutcome::Blocked,
            crate::api::ReportOutcome::Cancelled => goat2_contracts::ThreadReportOutcome::Cancelled,
        };
        if let Err(e) = self.append(
            &caller.thread_id,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    report: Some(Some(goat2_contracts::ThreadReport {
                        run_id: caller.run_id.clone(),
                        outcome,
                        summary: summary.clone(),
                    })),
                    ..Default::default()
                },
            ))],
        ) {
            return internal(e);
        }
        self.runtime_update(&caller.thread_id, |rt| {
            rt.report = Some((args.outcome, summary))
        });
        let mut out = json!({
            "recorded": true,
            "runId": caller.run_id,
            "next": "The parent receives it when this run ends.",
        });
        if let Some(b) = branch {
            out["branch"] = json!(b);
        }
        if let Some(c) = commits {
            out["commits"] = json!(c);
        }
        if let Some(prs) = pull_requests {
            out["pullRequests"] = json!(prs);
        }
        if let Some(ts) = tests {
            out["tests"] = json!(ts);
        }
        SurfaceResult::ok(out)
    }

    async fn thread_launch(
        &self,
        caller: &Caller,
        args: crate::api::ThreadLaunchArgs,
    ) -> SurfaceResult {
        crate::mcp::remote_dispatch::thread_launch(self, caller, args).await
    }

    async fn task_create(
        &self,
        caller: &Caller,
        args: crate::api::TaskCreateArgs,
    ) -> SurfaceResult {
        crate::mcp::remote_dispatch::task_create(self, caller, args).await
    }

    async fn thread_status(
        &self,
        caller: &Caller,
        args: crate::api::ThreadStatusArgs,
    ) -> SurfaceResult {
        if args.host.is_some()
            && outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot read remote conversation history.",
            );
        }
        if let Some(denied) = history_denial(self, caller, &args.thread_id) {
            return denied.into();
        }
        crate::mcp::remote_dispatch::thread_status(self, caller, args).await
    }

    async fn origin_report(
        &self,
        caller: &Caller,
        args: crate::api::OriginReportArgs,
    ) -> SurfaceResult {
        crate::mcp::remote_dispatch::origin_report(self, caller, args).await
    }

    async fn artifact_pull(
        &self,
        caller: &Caller,
        args: crate::api::ArtifactPullArgs,
    ) -> SurfaceResult {
        crate::mcp::remote_dispatch::artifact_transfer::pull(self, caller, args).await
    }

    async fn artifact_push(
        &self,
        caller: &Caller,
        args: crate::api::ArtifactPushArgs,
    ) -> SurfaceResult {
        crate::mcp::remote_dispatch::artifact_transfer::push(self, caller, args).await
    }

    async fn memory_search(
        &self,
        caller: &Caller,
        args: crate::api::MemorySearchArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_search_with_scope(&self.inner.memory, caller, args, &bot_scope)
            .await
    }

    async fn memory_read(
        &self,
        caller: &Caller,
        args: crate::api::MemoryReadArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_read_with_scope(&self.inner.memory, caller, args, &bot_scope)
            .await
    }

    async fn memory_edit(
        &self,
        caller: &Caller,
        args: crate::api::MemoryEditArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_edit_with_scope(&self.inner.memory, caller, args, &bot_scope)
            .await
    }

    async fn memory_remember(
        &self,
        caller: &Caller,
        args: crate::api::MemoryRememberArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let card = self.inner.store.card(&caller.thread_id);
        let default_project = Some(crate::memory::mcp::derive_project_key(
            card.as_ref()
                .and_then(|c| c.project_id.as_ref().map(|p| p.as_str())),
            card.as_ref().map(|c| c.engine.cwd.as_str()),
            &caller.thread_id,
        ));
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_remember_with_scope(
            &self.inner.memory,
            caller,
            args,
            default_project,
            &bot_scope,
        )
        .await
    }

    async fn memory_forget(
        &self,
        caller: &Caller,
        args: crate::api::MemoryForgetArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_forget_with_scope(&self.inner.memory, caller, args, &bot_scope)
            .await
    }

    async fn memory_source(
        &self,
        caller: &Caller,
        args: crate::api::MemorySourceArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_source_with_scope(&self.inner.memory, caller, args, &bot_scope)
            .await
    }

    async fn memory_status(
        &self,
        caller: &Caller,
        _args: crate::api::MemoryStatusArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_status_with_scope(&self.inner.memory, caller, &bot_scope).await
    }

    async fn authorize_schedule_write(
        &self,
        caller: &Caller,
        path: &str,
        target_task_id: Option<&str>,
        mutates_execution: bool,
    ) -> Result<(), SurfaceResult> {
        crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            path,
            target_task_id,
            mutates_execution,
        )
        .await
        .map(|_fenced| ())
    }

    async fn schedule_create(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleCreateArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_create(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        if args.fresh_session == Some(true) {
            return err(
                ErrorCode::Unavailable,
                "not_available",
                "freshSession is not available yet; use bindToCurrentThread: false for a fresh thread per run",
            );
        }
        if args.schedule.kind == crate::mcp::schedule::ScheduleTriggerKind::Webhook {
            return err(
                ErrorCode::Unavailable,
                "not_available",
                "webhook scheduled tasks are not available yet; use interval or fixed_time schedules",
            );
        }
        let _fenced = match crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            "schedule.create",
            None,
            true,
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let card = self.inner.store.card(&caller.thread_id);
        let caller_project_id = card
            .as_ref()
            .and_then(|c| c.project_id.as_ref())
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());
        let target_project_id = args
            .project_id
            .as_deref()
            .map(str::trim)
            .map(str::to_owned)
            .unwrap_or_else(|| caller_project_id.clone());

        if let Some(explicit_pid) = args.project_id.as_deref().map(str::trim)
            && explicit_pid != caller_project_id
            && let Ok(projects) = &self.inner.projects
        {
            let listed = projects.list(false);
            if !listed.is_empty() && !listed.iter().any(|p| p.id.as_str() == explicit_pid) {
                return err(
                    ErrorCode::NotFound,
                    "project_not_found",
                    format!("project '{explicit_pid}' not found"),
                );
            }
        }

        let same_project = target_project_id == caller_project_id;
        if !same_project && args.bind_to_current_thread == Some(true) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "bindToCurrentThread cannot be true when targeting another project",
            );
        }
        let bind = args.bind_to_current_thread.unwrap_or(same_project);
        let bound_thread_id = if bind {
            Some(caller.thread_id.as_str().to_owned())
        } else {
            None
        };

        let title = args
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| derive_schedule_title(&args.prompt));

        let (schedule, webhook_secret, webhook_signature_secret_ref) =
            convert_schedule_trigger(&args.schedule);

        let policy = args
            .notification_policy
            .map(convert_notification_policy)
            .unwrap_or(crate::scheduled_tasks::StoredNotificationPolicy::AllRuns);

        let (creator_model_selection, creator_runtime_mode, creator_cwd) = match card.as_ref() {
            Some(c) => (
                Some(c.engine.model_selection.clone()),
                Some(normalize_runtime_mode(&c.engine.runtime_mode)),
                Some(c.resolved_cwd().to_owned()),
            ),
            None => (
                None,
                Some(goat2_contracts::RuntimeMode::ApprovalRequired),
                None,
            ),
        };

        let req = crate::scheduled_tasks::CreateTaskRequest {
            project_id: target_project_id,
            title,
            prompt: args.prompt,
            enabled: args.enabled.unwrap_or(true),
            bound_thread_id,
            fresh_session: false,
            schedule,
            notification_policy: policy,
            webhook_secret,
            webhook_signature_secret_ref,
            creator_model_selection,
            creator_runtime_mode,
            creator_cwd,
        };
        match self.inner.scheduled_tasks.create_task(req) {
            Ok(view) => {
                if caller.kind == ThreadKind::Bot {
                    crate::bot::guards::schedule_created(self, &caller.run_id);
                }
                SurfaceResult::ok(view)
            }
            Err(e) => schedule_error_to_surface(e),
        }
    }

    async fn schedule_list(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleListArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_list(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        let card = self.inner.store.card(&caller.thread_id);
        let caller_project_id = card
            .as_ref()
            .and_then(|c| c.project_id.as_ref())
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());
        let filter_project = args
            .project_id
            .as_deref()
            .map(str::trim)
            .map(str::to_owned)
            .unwrap_or(caller_project_id);

        match self
            .inner
            .scheduled_tasks
            .list_tasks(Some(filter_project.as_str()))
        {
            Ok(tasks) => SurfaceResult::ok(json!({ "tasks": tasks })),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    async fn schedule_update(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleUpdateArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_update(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        if args.fresh_session == Some(true) {
            return err(
                ErrorCode::Unavailable,
                "not_available",
                "freshSession is not available yet; use bindToCurrentThread: false for a fresh thread per run",
            );
        }
        if args
            .schedule
            .as_ref()
            .is_some_and(|s| s.kind == crate::mcp::schedule::ScheduleTriggerKind::Webhook)
        {
            return err(
                ErrorCode::Unavailable,
                "not_available",
                "webhook scheduled tasks are not available yet; use interval or fixed_time schedules",
            );
        }
        let mutates_execution = args.prompt.is_some()
            || args.schedule.is_some()
            || args.bind_to_current_thread.is_some()
            || args.enabled == Some(true);
        let _fenced = match crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            "schedule.update",
            Some(&args.scheduled_task_id),
            mutates_execution,
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let Some(card) = self.inner.store.card(&caller.thread_id) else {
            return err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            );
        };
        let caller_project_id = card
            .project_id
            .as_ref()
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());
        let caller_mode = normalize_runtime_mode(&card.engine.runtime_mode);

        // Enforce privilege ceiling before modifying prompt, schedule, binding, or enabling:
        // a restricted thread must never escalate by editing a higher-privilege task.
        let existing = match self.inner.scheduled_tasks.get_task(&args.scheduled_task_id) {
            Ok(Some(task)) => task,
            Ok(None) => {
                return err(
                    ErrorCode::NotFound,
                    "scheduled_task_not_found",
                    format!("scheduled task '{}' not found", args.scheduled_task_id),
                );
            }
            Err(e) => return schedule_error_to_surface(e),
        };
        if existing.project_id != caller_project_id {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                format!(
                    "scheduled task '{}' belongs to a different project",
                    args.scheduled_task_id
                ),
            );
        }

        let effective_mode = if let Some(bound_id) = existing.bound_thread_id.as_deref() {
            self.inner
                .store
                .card(&ThreadId::new(bound_id.to_owned()))
                .map(|c| normalize_runtime_mode(&c.engine.runtime_mode))
                .unwrap_or(goat2_contracts::RuntimeMode::FullAccess)
        } else {
            existing
                .creator_runtime_mode
                .as_ref()
                .map(normalize_runtime_mode)
                .unwrap_or(goat2_contracts::RuntimeMode::FullAccess)
        };

        let mutates_execution = args.prompt.is_some()
            || args.schedule.is_some()
            || args.bind_to_current_thread.is_some()
            || args.enabled == Some(true);
        if mutates_execution && runtime_mode_rank(&caller_mode) < runtime_mode_rank(&effective_mode)
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "caller runtime mode cannot modify a higher-privilege scheduled task",
            );
        }

        let title = match args.title {
            None => None,
            Some(Some(t)) => Some(t),
            Some(None) => {
                // Explicit null title: re-derive from updated or existing prompt.
                let base_prompt = args
                    .prompt
                    .as_deref()
                    .unwrap_or(&existing.prompt)
                    .to_owned();
                Some(derive_schedule_title(&base_prompt))
            }
        };

        let bound_thread_id = match args.bind_to_current_thread {
            None => None,
            Some(true) => Some(Some(caller.thread_id.as_str().to_owned())),
            Some(false) => Some(None),
        };

        // When unbinding to fresh-thread mode, never exceed the caller's or existing task's mode.
        let updated_creator_runtime_mode = if args.bind_to_current_thread == Some(false) {
            let capped = if runtime_mode_rank(&caller_mode) <= runtime_mode_rank(&effective_mode) {
                caller_mode
            } else {
                effective_mode
            };
            Some(capped)
        } else {
            None
        };

        let (
            schedule,
            preserve_webhook_filters,
            preserve_webhook_dedupe,
            webhook_secret,
            webhook_signature_secret_ref,
        ) = match &args.schedule {
            None => (None, false, false, None, None),
            Some(trigger) => {
                let (sched, secret, secret_ref) = convert_schedule_trigger(trigger);
                let is_wh = matches!(
                    trigger.kind,
                    crate::mcp::schedule::ScheduleTriggerKind::Webhook
                );
                let preserve_filters = is_wh && trigger.filters.is_none();
                let preserve_dedupe = is_wh && trigger.dedupe.is_none();
                let sig_cleared = is_wh
                    && match &trigger.signature {
                        None | Some(None) => true,
                        Some(Some(_)) => false,
                    };
                let (wh_secret, wh_secret_ref) = if sig_cleared {
                    (Some(None), Some(None))
                } else {
                    (secret.map(Some), secret_ref.map(Some))
                };
                (
                    Some(sched),
                    preserve_filters,
                    preserve_dedupe,
                    wh_secret,
                    wh_secret_ref,
                )
            }
        };

        let req = crate::scheduled_tasks::UpdateTaskRequest {
            id: args.scheduled_task_id,
            caller_project_id: Some(caller_project_id),
            title,
            prompt: args.prompt,
            enabled: args.enabled,
            bound_thread_id,
            fresh_session: args.fresh_session,
            schedule,
            notification_policy: args.notification_policy.map(convert_notification_policy),
            webhook_filters: None,
            preserve_webhook_filters,
            preserve_webhook_dedupe,
            webhook_secret,
            webhook_signature_secret_ref,
            creator_runtime_mode: updated_creator_runtime_mode,
        };
        match self.inner.scheduled_tasks.update_task(req) {
            Ok(view) => SurfaceResult::ok(view),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    async fn schedule_delete(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleDeleteArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_delete(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        let _fenced = match crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            "schedule.delete",
            Some(&args.scheduled_task_id),
            true,
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let caller_project_id = self
            .inner
            .store
            .card(&caller.thread_id)
            .and_then(|c| c.project_id)
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());

        match self
            .inner
            .scheduled_tasks
            .delete_task(&args.scheduled_task_id, Some(&caller_project_id))
        {
            Ok(true) => SurfaceResult::ok(json!({
                "scheduledTaskId": args.scheduled_task_id,
                "deleted": true,
            })),
            Ok(false) => err(
                ErrorCode::NotFound,
                "scheduled_task_not_found",
                format!("scheduled task '{}' not found", args.scheduled_task_id),
            ),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    async fn schedule_run(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleRunArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_run(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        // Fence and authorize before dispatching; drop the fence guard BEFORE awaiting `run_now`
        // so dispatching into a task bound to `caller.thread_id` can never deadlock with the
        // calling thread's actor (which acquires `fence_lock` when finishing runs).
        let fenced = match crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            "schedule.run",
            Some(&args.task_id),
            true,
        )
        .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };
        let Some(card) = self.inner.store.card(&caller.thread_id) else {
            return err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            );
        };
        if !matches!(
            card.engine.runtime_mode,
            goat2_contracts::RuntimeMode::FullAccess
        ) {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "schedule.run requires full-access runtime mode",
            );
        }
        let caller_project_id = card
            .project_id
            .as_ref()
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());
        drop(fenced);

        match self
            .inner
            .scheduled_tasks
            .run_now(self, &args.task_id, Some(&caller_project_id))
            .await
        {
            Ok(outcome) => SurfaceResult::ok(outcome.to_mcp_json()),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    async fn schedule_delivery_list(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleDeliveryListArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_delivery_list(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        let caller_project_id = self
            .inner
            .store
            .card(&caller.thread_id)
            .and_then(|c| c.project_id)
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());

        match self
            .inner
            .scheduled_tasks
            .list_deliveries(&args.scheduled_task_id, Some(&caller_project_id))
        {
            Ok(deliveries) => SurfaceResult::ok(json!({ "deliveries": deliveries })),
            Err(e) => schedule_error_to_surface(e),
        }
    }

    async fn scheduler_status(
        &self,
        _caller: &Caller,
        args: crate::mcp::schedule::SchedulerStatusArgs,
    ) -> SurfaceResult {
        crate::mcp::schedule::execute_scheduler_status(self, args).await
    }

    async fn user_send(&self, caller: &Caller, args: UserSendArgs) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        // Nothing awaits from here to the write: the brain confirmation must still be good now.
        if caller.kind == ThreadKind::Bot
            && let Err(why) = crate::bot::output_still_valid(self, &caller.thread_id)
        {
            return err(ErrorCode::FailedPrecondition, "brain_fenced", why);
        }
        let mut first = false;
        if caller.kind == ThreadKind::Bot {
            // A bot run can carry several messages: one ack per message and one to three result
            // messages per message (guards::MAX_RESULT_BUBBLES).
            first = crate::bot::guards::may_send(self, &caller.run_id, args.kind.clone());
            if first {
                self.runtime_update(&caller.thread_id, |rt| {
                    rt.notified.insert(args.kind.clone());
                });
            }
        } else {
            self.runtime_update(&caller.thread_id, |rt| {
                first = rt.notified.insert(args.kind.clone())
            });
        }
        if !first {
            if caller.kind == ThreadKind::Bot && args.kind == goat2_contracts::NotifyKind::Result {
                return err(
                    ErrorCode::Conflict,
                    "already_sent",
                    "this reply already has its result messages (at most 3 per message from the person)",
                );
            }
            return err(
                ErrorCode::Conflict,
                "already_sent",
                "this run already sent that kind of message",
            );
        }
        match self.append(
            &caller.thread_id,
            vec![LogEvent::UserNotified(UserNotified {
                stall: None,
                run_id: Some(caller.run_id.clone()),
                kind: args.kind.clone(),
                text: args.text.clone(),
                // Written by the agent's own session (v1 ChannelLedger source "session").
                source: Some(goat2_contracts::NotificationSource::Session),
            })],
        ) {
            Ok(_) => {
                if caller.kind == ThreadKind::Bot {
                    crate::bot::guards::sent(self, &caller.run_id, args.kind, &args.text);
                }
                SurfaceResult::ok(json!({ "sent": true }))
            }
            Err(e) => internal(e),
        }
    }

    async fn authorize_thread_fork(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadForkArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_fork_target(caller, args.thread_id.as_ref())
            .map_err(|e| *e)
    }

    async fn thread_fork(
        &self,
        caller: &Caller,
        args: crate::api::ThreadForkArgs,
    ) -> SurfaceResult {
        if let Err(error) = self.authorize_thread_fork(caller, &args).await {
            return error.into();
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(e) = self.mcp_fork_target(caller, args.thread_id.as_ref()) {
            return (*e).into();
        }
        if self.is_thread_in_plan_mode(&caller.thread_id) {
            if fork_worktree_options(args.workspace.clone()).is_some() {
                return crate::core::plan_mode_read_only_error("thread.fork (worktree)");
            }
            let source_id = args.thread_id.as_ref().unwrap_or(&caller.thread_id);
            if !self.is_thread_in_plan_mode(source_id) {
                return crate::core::interaction_mode_escalation_denied_error("thread.fork");
            }
        }
        // The coordinator asks the source actor only when that source is idle. If it is the
        // caller, this fence keeps its active run published, so that actor is never awaited.
        let run_id = match args.source_point {
            crate::api::MergeBackSourcePoint::LatestStable => None,
            crate::api::MergeBackSourcePoint::Run { run_id } => Some(run_id),
            crate::api::MergeBackSourcePoint::Checkpoint { .. } => {
                return err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "checkpoint fork is not available yet",
                );
            }
        };
        let worktree = fork_worktree_options(args.workspace);
        let command = crate::api::Command::ForkThread {
            capabilities: args.capabilities,
            req_id: "mcp".into(),
            client_request_id: mcp_command_key(caller, "thread.fork", &args.client_request_id),
            thread_id: args.thread_id.unwrap_or_else(|| caller.thread_id.clone()),
            parent: Some(caller.thread_id.clone()),
            run_id,
            // v1 decodes the title as TrimmedNonEmptyString (baseSchemas.ts:10-19): stored trimmed.
            title: args.title.map(|title| title.trim().to_string()),
            worktree,
            machine: None,
        };
        command_surface(super::commands::handle(self, command).await)
    }

    async fn authorize_thread_merge_back(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadMergeBackArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_fork_target(caller, args.source_thread_id.as_ref())
            .map_err(|e| *e)?;
        self.mcp_fork_target(caller, Some(&args.target_thread_id))
            .map_err(|e| *e)
    }

    async fn thread_merge_back(
        &self,
        caller: &Caller,
        args: crate::api::ThreadMergeBackArgs,
    ) -> SurfaceResult {
        if let Err(error) = self.authorize_thread_merge_back(caller, &args).await {
            return error.into();
        }
        let run_id = match args.source_point {
            crate::api::MergeBackSourcePoint::LatestStable => None,
            crate::api::MergeBackSourcePoint::Run { run_id } => Some(run_id),
            crate::api::MergeBackSourcePoint::Checkpoint { .. } => {
                return err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "checkpoint merge-back is not available yet",
                );
            }
        };
        let command = crate::api::Command::MergeBack {
            machine: None,
            req_id: "mcp".into(),
            client_request_id: mcp_command_key(
                caller,
                "thread.merge_back",
                &args.client_request_id,
            ),
            thread_id: args
                .source_thread_id
                .unwrap_or_else(|| caller.thread_id.clone()),
            target_thread_id: args.target_thread_id,
            run_id,
        };
        command_surface(
            super::commands::handle_merge_back_for(
                self,
                command,
                Some(super::commands::CallerRun {
                    thread_id: caller.thread_id.clone(),
                    run_id: caller.run_id.clone(),
                    process_generation: caller.process_generation,
                }),
            )
            .await,
        )
    }

    async fn authorize_thread_resend(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadResendArgs,
    ) -> Result<(), crate::api::SurfaceError> {
        // A thread on another machine is authorized there (its launch binding, or a full peer).
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {}
            Err(SurfaceResult::Error { error }) => return Err(error),
            Err(_) => {
                return Err(SurfaceError::new(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "invalid host",
                    false,
                ));
            }
        }
        self.resend_target(caller, &args.thread_id)
            .map(|_| ())
            .map_err(refusal)
    }

    /// `thread.resend` (GOAT 2; GOAT 1 had no agent answer to a failed start, its resend was
    /// automatic and bounded: SelectRecoveryResends.ts:24-90 @ 916b5ccc1b2). Answers the target's
    /// "The engine could not start. Retry or drop?" on this machine, or with `host` on the
    /// machine that owns it.
    async fn thread_resend(
        &self,
        caller: &Caller,
        args: crate::api::ThreadResendArgs,
    ) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(peer_host)) => {
                return crate::mcp::remote_dispatch::thread_resend_remote(
                    self, caller, &peer_host, args,
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        if let Err(error) = self.resend_target(caller, &args.thread_id) {
            return *error;
        }
        // The caller's run must still be live while the answer is applied.
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let (card, ceiling) = match self.resend_target(caller, &args.thread_id) {
            Ok(target) => target,
            Err(error) => return *error,
        };
        self.apply_thread_resend(&card.id, args.choice, ceiling, self.caller_label(caller))
            .await
    }

    async fn authorize_thread_organize(
        &self,
        caller: &Caller,
        args: &goat2_contracts::ThreadOrganizeInput,
    ) -> Result<(), crate::api::SurfaceError> {
        // A thread on another machine is authorized there (its launch binding, or a full peer),
        // as for thread.interrupt and thread.send.
        match crate::mcp::remote_dispatch::resolve_target_host(
            self,
            args.host().map(|h| h.as_str()),
        ) {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {}
            Err(SurfaceResult::Error { error }) => return Err(error),
            Err(_) => {
                return Err(SurfaceError::new(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "invalid host",
                    false,
                ));
            }
        }
        self.organize_target(caller, args)
            .map(|_| ())
            .map_err(refusal)
    }

    /// v1 `goat_thread_organize` (apps/server/src/mcp/toolkits/thread/handlers.ts:452-491).
    /// Settling the caller during its turn arms an end-of-turn settle and answers
    /// `settlesWhenTurnEnds` (v1 ThreadManagementService.ts:1661-1673); other actions
    /// return the card's `appliedSeq` as `sequence`.
    async fn thread_organize(
        &self,
        caller: &Caller,
        args: goat2_contracts::ThreadOrganizeInput,
    ) -> SurfaceResult {
        use crate::thread_actions::OrganizeOp;
        use goat2_contracts::ThreadOrganizeInput as In;
        match crate::mcp::remote_dispatch::resolve_target_host(
            self,
            args.host().map(|h| h.as_str()),
        ) {
            Ok(Some(peer_host)) => {
                return crate::mcp::remote_dispatch::thread_organize_remote(
                    self, caller, &peer_host, args,
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        let (id, own) = match self.organize_target(caller, &args) {
            Ok(target) => target,
            Err(error) => return *error,
        };
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let outside_client = outside_client_for_caller(caller);
        if outside_client.is_some() {
            if let Err(error) = self.organize_target(caller, &args) {
                return *error;
            }
        } else if !own && let Err(error) = self.own_child_or_launch(caller, &id) {
            return *error;
        }
        // The caller's own actor takes this fence to end its run: waiting on that actor while
        // holding it would deadlock with a run that is ending. Its own thread's actions are
        // ordered by that actor instead (an end-of-turn settle checks the run there).
        let _fenced = if own {
            drop(fenced);
            None
        } else {
            Some(fenced)
        };
        let refused = |r: super::actor::Refusal| {
            let e = crate::api::command_error(r.code, r.message);
            SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
        };
        let sequence =
            |card: &ThreadCard| SurfaceResult::ok(json!({ "sequence": card.applied_seq }));
        let op = match args {
            In::Settle { .. } if own => {
                match ask(self, &id, |tx| Msg::ArmSettleAfter {
                    run_id: caller.run_id.clone(),
                    reply: tx,
                })
                .await
                {
                    Ok(true) => return SurfaceResult::ok(json!({ "settlesWhenTurnEnds": true })),
                    // The actor knows nothing of the calling run (a later run already ended).
                    Ok(false) => {
                        return err(
                            ErrorCode::FailedPrecondition,
                            "run_not_active",
                            "the calling run is no longer the thread's latest run",
                        );
                    }
                    Err(r) => return refused(r),
                }
            }
            In::Settle { .. } => OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
            In::Unsettle { .. } => OrganizeOp::Unsettle,
            In::Snooze { snoozed_until, .. } => OrganizeOp::Snooze {
                snoozed_until: snoozed_until.0,
            },
            In::Unsnooze { .. } => OrganizeOp::Unsnooze,
            In::MarkUnread { .. } => {
                // Read state is the screens' own (lane F readState; lane C C5-2c).
                return err(
                    ErrorCode::FailedPrecondition,
                    "not_available",
                    "mark_unread is not available in this host build yet",
                );
            }
            other => {
                let archiving = matches!(other, In::Archive { .. });
                if let Some(ref client) = outside_client {
                    let Some(ceiling) = client.runtime_mode_ceiling() else {
                        return SurfaceResult::err(
                            ErrorCode::PermissionDenied,
                            "capability_denied",
                            "This tool changes the environment, and this MCP client was approved for read-only access.",
                            false,
                        );
                    };
                    let result = self.apply_outside_client_organize(&id, other, &ceiling);
                    if archiving && matches!(result, SurfaceResult::Ok { .. }) {
                        self.drop_resends_on_archive(&id, &self.caller_label(caller), ceiling)
                            .await;
                    }
                    return result;
                }
                let key = format!("mcp:{}:organize:{}", caller.thread_id, new_id("call"));
                let frame = match other {
                    In::Pin { .. } => crate::api::Command::PinThread {
                        machine: None,
                        req_id: key.clone(),
                        client_request_id: key,
                        thread_id: id.clone(),
                        order_key: None,
                    },
                    In::Unpin { .. } => crate::api::Command::UnpinThread {
                        machine: None,
                        req_id: key.clone(),
                        client_request_id: key,
                        thread_id: id.clone(),
                    },
                    In::Archive { .. } | In::Unarchive { .. } => {
                        crate::api::Command::ArchiveThread {
                            req_id: key.clone(),
                            client_request_id: key,
                            thread_id: id.clone(),
                            archived: matches!(other, In::Archive { .. }),
                            machine: None,
                        }
                    }
                    _ => unreachable!("handled above"),
                };
                return match super::commands::handle(self, frame).await {
                    Ok(_) => {
                        // The caller's own runtime mode bounds what it may discard.
                        if archiving
                            && let Some(ceiling) = self
                                .inner
                                .store
                                .card(&caller.thread_id)
                                .map(|c| c.engine.runtime_mode)
                        {
                            self.drop_resends_on_archive(&id, &self.caller_label(caller), ceiling)
                                .await;
                        }
                        match self.inner.store.card(&id) {
                            Some(card) => sequence(&card),
                            None => {
                                err(ErrorCode::NotFound, "thread_not_found", "thread not found")
                            }
                        }
                    }
                    Err(e) => SurfaceResult::err(e.code, e.reason, e.message, e.retryable),
                };
            }
        };
        let organized = if let Some(ref client) = outside_client {
            let Some(ceiling) = client.runtime_mode_ceiling() else {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "This tool changes the environment, and this MCP client was approved for read-only access.",
                    false,
                );
            };
            self.organize_with_ceiling(&id, op, ceiling).await
        } else {
            self.organize(&id, op).await
        };
        match organized {
            Ok(card) => sequence(&card),
            Err(r) => refused(r),
        }
    }

    /// v1 apps/server/src/mcp/toolkits/html/handlers.ts:26-50, 80-95 @916b5ccc1b2: the caller's
    /// own thread only; exactly one of html and path; a path only from a full-access thread
    /// (the host reads the file for the caller, so a supervised thread passes the HTML its
    /// provider already let it read).
    async fn html_list(&self, caller: &Caller, args: HtmlListArgs) -> SurfaceResult {
        if args.limit.is_some_and(|n| !(1..=100).contains(&n)) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_request",
                "limit must be between 1 and 100.",
            );
        }
        let assets = self.inner.assets.clone();
        let thread = caller.thread_id.clone();
        match tokio::task::spawn_blocking(move || {
            assets.list_html(&thread, args.cursor.as_deref(), args.limit.unwrap_or(20))
        })
        .await
        {
            Ok(Ok(pages)) => SurfaceResult::ok(pages),
            _ => SurfaceResult::err(
                ErrorCode::Internal,
                "orchestration_error",
                "The saved HTML pages could not be listed.",
                false,
            ),
        }
    }

    async fn html_render(&self, caller: &Caller, args: HtmlRenderArgs) -> SurfaceResult {
        let source = match (args.html, args.path) {
            (Some(html), None) => crate::html_render::Source::Html(html),
            (None, Some(path)) => {
                let full_access = self
                    .inner
                    .store
                    .card(&caller.thread_id)
                    .is_some_and(|card| {
                        card.engine.runtime_mode == goat2_contracts::RuntimeMode::FullAccess
                    });
                if !full_access {
                    return err(
                        ErrorCode::PermissionDenied,
                        "capability_denied",
                        "Pass html instead of path: only full-access threads may pass a path.",
                    );
                }
                crate::html_render::Source::Path(path)
            }
            _ => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_request",
                    "Pass exactly one of html or path.",
                );
            }
        };
        // A run that already ended reads nothing (the fence below stays the real check; lane E).
        let active = self
            .runtime_of(&caller.thread_id)
            .and_then(|rt| rt.active_run);
        if active.as_ref() != Some(&caller.run_id) {
            return err(
                ErrorCode::FailedPrecondition,
                "no_active_run",
                "the calling run has ended, so nothing was written",
            );
        }
        // Path B live widget delta: stream inline fragment to connected subscribers under
        // `ContentStreamKind::WidgetHtml` so clients can paint while asset persistence finishes.
        let widget_stream_id = if let crate::html_render::Source::Html(ref html) = source {
            let stream_item_id = ItemId::new(format!("widget-{:016x}", rand::random::<u64>()));
            let limit = goat2_contracts::limits::WIDGET_STREAM_MAX_BYTES;
            let mut end = html.len().min(limit);
            while end > 0 && !html.is_char_boundary(end) {
                end -= 1;
            }
            self.stream_text(
                &caller.thread_id,
                &stream_item_id,
                goat2_contracts::ContentStreamKind::WidgetHtml,
                &html[..end],
            );
            Some(stream_item_id)
        } else {
            None
        };
        // Read and prepare outside the run lock: a slow or hung read must never hold up the
        // run's end (finish_run, Stop). Only the commit below holds it. At most
        // RENDERS_AT_ONCE pages are prepared at once (each can hold ~80 MiB while inlining),
        // and a call gives up after RENDER_DEADLINE (a read on a hung mount); the permit stays
        // with the blocking work until it really ends, so hung reads cannot pile up.
        let data_dir = self.inner.opts.data_dir.clone();
        let prepared = tokio::time::timeout(crate::html_render::RENDER_DEADLINE, async move {
            let permit = render_permits()
                .clone()
                .acquire_owned()
                .await
                .expect("render permits are never closed");
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                crate::html_render::render(source, Some(&data_dir))
            })
            .await
        })
        .await;
        let page = match prepared {
            Ok(Ok(Ok(page))) => page,
            Ok(Ok(Err(e))) => {
                if let Some(stream_item_id) = widget_stream_id {
                    self.stream_done(&caller.thread_id, &stream_item_id);
                }
                return e.into_result();
            }
            Ok(Err(e)) => {
                if let Some(stream_item_id) = widget_stream_id {
                    self.stream_done(&caller.thread_id, &stream_item_id);
                }
                return internal(e);
            }
            Err(_) => {
                if let Some(stream_item_id) = widget_stream_id {
                    self.stream_done(&caller.thread_id, &stream_item_id);
                }
                tracing::warn!(
                    "html.render gave up after {:?}: pages being prepared are slow or stuck",
                    crate::html_render::RENDER_DEADLINE
                );
                return SurfaceResult::err(
                    ErrorCode::Timeout,
                    "render_timeout",
                    "The page could not be prepared in time: GOAT is busy preparing other pages, or a file it reads is on a slow disk. Nothing was published; retry with the same clientRequestId.",
                    true,
                );
            }
        };
        // Commit only while the calling run is still active; the guard moves into the blocking
        // write, so a call dropped mid-write still holds the lock until the write ends and a call
        // dropped before it never writes.
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => {
                if let Some(stream_item_id) = widget_stream_id {
                    self.stream_done(&caller.thread_id, &stream_item_id);
                }
                return *e;
            }
        };
        let assets = self.inner.assets.clone();
        let thread = caller.thread_id.clone();
        let mode = args.mode.unwrap_or_default();
        let published = tokio::task::spawn_blocking(move || {
            let _fenced = fenced;
            crate::html_render::keep(&assets, &thread, &page, &args.title, args.height, mode)
        })
        .await;
        if let Some(stream_item_id) = widget_stream_id {
            self.stream_done(&caller.thread_id, &stream_item_id);
        }
        match published {
            Ok(Ok(reference)) => {
                // Kept for an engine that replaces the result with a summary (Antigravity): its
                // row takes the page back by title and optional height (html_render/recover.rs).
                self.inner.html_renders.record(
                    &caller.thread_id,
                    &caller.run_id,
                    reference.clone(),
                );
                SurfaceResult::ok(json!({
                    "htmlRender": reference,
                    "message": crate::html_render::MESSAGE,
                }))
            }
            Ok(Err(e)) => e.into_result(),
            Err(e) => internal(e),
        }
    }

    async fn request_ask(&self, caller: &Caller, args: RequestAskArgs) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let kind = match args.kind {
            AskKind::Question => RequestKind::Question,
            AskKind::Approval => RequestKind::Approval,
            AskKind::Decision => RequestKind::Decision,
        };
        if kind == RequestKind::Decision && args.options.len() < 2 {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "a decision needs at least two options",
            );
        }
        let summary = clamp_chars(&args.summary, NEEDS_YOU_SUMMARY_MAX_CHARS);
        let handoff = |request_id: &RequestId, state: &str| SurfaceResult::NeedsHuman {
            handoff: Handoff {
                handoff_id: request_id.to_string(),
                approval: None,
                kind: format!("{kind:?}").to_lowercase(),
                title: summary.clone(),
                state: state.to_owned(),
                expires_at: None,
                target_path: "request.ask".to_owned(),
            },
            next: None,
            cell_abort: None,
        };
        let expires_at = match args.expires_at.as_deref().map(crate::bot::asks::expiry) {
            Some(Err(message)) => {
                return err(ErrorCode::InvalidRequest, "invalid_params", message);
            }
            Some(Ok(at)) => Some(at),
            None => None,
        };
        // A key names the request: a retry, also after a restart, returns the same handoff.
        let request_id = match &args.client_request_id {
            Some(key) => RequestId::new(format!(
                "ask_{}",
                crate::util::stable_id(&[caller.thread_id.as_str(), "request.ask", key])
            )),
            None => RequestId::new(new_id("req")),
        };
        if args.client_request_id.is_some() {
            if self
                .inner
                .store
                .fold(&caller.thread_id)
                .is_some_and(|f| f.open_requests.iter().any(|r| r.request_id == request_id))
            {
                return handoff(&request_id, "open");
            }
            let seen = match self.whole_log(&caller.thread_id).await {
                Ok(lines) => lines.iter().any(
                    |l| matches!(&l.event, LogEvent::RequestOpened(r) if r.request_id == request_id),
                ),
                Err(e) => return *e,
            };
            if seen {
                return handoff(&request_id, "resolved");
            }
        }
        // Questions with choices: the waiting item goes into the timeline first, so the card
        // renders them (as for an engine's user_input_request), and the request points at it.
        let mut events = if kind == RequestKind::Question {
            let open = self
                .inner
                .store
                .fold(&caller.thread_id)
                .map(|fold| fold.open_requests)
                .unwrap_or_default();
            super::restart_recovery_helpers::supersede_message_questions(&open)
        } else {
            Vec::new()
        };
        let item_id = (!args.questions.is_empty()).then(|| {
            let item = crate::bot::asks::question_item(
                &caller.thread_id,
                &caller.run_id,
                &request_id,
                args.questions.clone(),
            );
            let id = item.id.clone();
            events.push(LogEvent::ItemCompleted(Box::new(
                goat2_contracts::ItemCompleted {
                    run_id: caller.run_id.clone(),
                    item,
                    engine_locator: None,
                    blob: None,
                },
            )));
            id
        });
        let opened = RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: request_id.clone(),
            // An agent's own ask is thread-level (runId null), like P2-E's decision asks: it stays
            // answerable after a restart, and it is no evidence that the current run reached the
            // engine (the call may come from an older turn the driver is still waiting out, or
            // land while start_turn has not answered).
            run_id: None,
            item_id,
            kind: kind.clone(),
            summary: summary.clone(),
            // `detail` is what the person needs to know to decide (v1 DecisionItem.context).
            context: args
                .detail
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(|d| clamp_chars(d, goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS)),
            options: (kind == RequestKind::Decision).then(|| args.options.clone()),
            recommended: if kind == RequestKind::Decision {
                args.recommended.clone()
            } else {
                None
            },
            item: None,
            // Typed (contracts step 3h-2, I-8): the agent's own ask, answered as an input.
            origin: Some(goat2_contracts::RequestOrigin::Agent),
            expires_at,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        };
        events.push(LogEvent::RequestOpened(opened.clone()));
        if let Err(e) = self.append(&caller.thread_id, events) {
            return internal(e);
        }
        crate::bot::guards::child_reports_answered_by_thread(self, &caller.thread_id);
        // A worker's ask goes to the thread that started it first (O-1, v1 DecisionRouting).
        if caller.kind == ThreadKind::Worker {
            tokio::spawn(crate::bot::routing::opened(
                self.clone(),
                caller.thread_id.clone(),
                opened,
            ));
        }
        handoff(&request_id, "open")
    }

    async fn bot_notes_read(
        &self,
        caller: &Caller,
        args: crate::api::BotNotesReadArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        crate::bot::mcp::notes_read(self, caller, args).await
    }

    async fn bot_wait_until(
        &self,
        caller: &Caller,
        args: crate::api::BotWaitUntilArgs,
    ) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::waits::wait_until(self, caller, args).await
    }
    async fn bot_list_waits(
        &self,
        caller: &Caller,
        args: crate::api::BotListWaitsArgs,
    ) -> SurfaceResult {
        crate::bot::waits::list_waits(self, caller, args)
    }
    async fn bot_cancel_wait(
        &self,
        caller: &Caller,
        args: crate::api::BotCancelWaitArgs,
    ) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::waits::cancel_wait(self, caller, args)
    }

    async fn bot_proposals(
        &self,
        caller: &Caller,
        args: crate::api::BotProposalsArgs,
    ) -> SurfaceResult {
        if !self.options().bot_proposals_enabled {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "not_available",
                "bot proposals are disabled",
                false,
            );
        }
        if caller.kind != goat2_contracts::ThreadKind::Bot
            || crate::bot::registry::bot_of_thread(self, &caller.thread_id).is_none()
        {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_a_bot",
                "only bot threads can read proposals",
                false,
            );
        }
        match crate::bot::proposals::list_for_bot(self, caller, &args.client_request_id).await {
            Ok(value) => SurfaceResult::ok(serde_json::json!({"botProposals": value})),
            Err(e) => SurfaceResult::err(e.code, e.reason, e.message, e.retryable),
        }
    }
    async fn bot_propose(
        &self,
        caller: &Caller,
        args: crate::api::BotProposeArgs,
    ) -> SurfaceResult {
        if !self.options().bot_proposals_enabled {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "not_available",
                "bot proposals are disabled",
                false,
            );
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::proposals::propose(self, caller, args).await
    }

    async fn bot_notes_change(
        &self,
        caller: &Caller,
        args: crate::api::BotNotesChangeArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::mcp::notes_change(self, caller, args).await
    }

    async fn authorize_attachment_prepare_upload(
        &self,
        caller: &Caller,
        _: &crate::api::AttachmentPrepareUploadArgs,
    ) -> Result<(), SurfaceError> {
        attachment_target(self, caller, None)
            .map(|_| ())
            .map_err(|e| *e)
    }

    /// v1 `goat_attachment_prepare_upload` (toolkits/attachment/handlers.ts:131-143): the upload is
    /// the calling thread's, made by it. Its record keeps the caller-namespaced key, so the same
    /// key and arguments answer the same claim (after a restart too; a discarded one with
    /// `expiresAt` 0), other arguments are a conflict.
    async fn attachment_prepare_upload(
        &self,
        caller: &Caller,
        args: crate::api::AttachmentPrepareUploadArgs,
    ) -> SurfaceResult {
        use crate::assets::uploads::CreateError;
        if let Err(error) = attachment_target(self, caller, None) {
            return (*error).into();
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let thread = match attachment_target(self, caller, None) {
            Ok(thread) => thread,
            Err(error) => return (*error).into(),
        };
        let key = mcp_command_key(caller, "attachment.prepare_upload", &args.client_request_id);
        let uploads = self.inner.uploads.clone();
        let made = tokio::task::spawn_blocking(move || {
            uploads.create_for_caller(&thread, &thread, &key, args.upload)
        })
        .await;
        match made {
            Ok(Ok(url)) => match serde_json::to_value(url) {
                Ok(value) => SurfaceResult::ok(value),
                Err(e) => internal(e),
            },
            Ok(Err(CreateError::ThreadNotFound)) => err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            ),
            Ok(Err(CreateError::Conflict)) => err(
                ErrorCode::Conflict,
                "idempotency_mismatch",
                "Key already used with different arguments",
            ),
            // Nothing was kept: a retry with the same key runs again.
            Ok(Err(CreateError::Storage)) | Err(_) => SurfaceResult::err(
                ErrorCode::Internal,
                "internal",
                "the upload could not be prepared",
                true,
            ),
        }
    }

    /// v1 `goat_attachment_pending_list` (handlers.ts:144-158): the caller's unsent uploads in its
    /// own thread, whether their bytes arrived, and no URL or token.
    async fn attachment_pending_list(
        &self,
        caller: &Caller,
        _: crate::api::AttachmentPendingListArgs,
    ) -> SurfaceResult {
        let uploads = self.inner.uploads.clone();
        let thread = caller.thread_id.clone();
        let pending =
            match tokio::task::spawn_blocking(move || uploads.pending(&thread, &thread)).await {
                Ok(pending) => pending,
                Err(e) => return internal(e),
            };
        let mut entries = Vec::with_capacity(pending.len());
        for upload in pending {
            let mut entry = match serde_json::to_value(&upload.metadata) {
                Ok(value) => value,
                Err(e) => return internal(e),
            };
            entry["attachmentId"] = json!(upload.attachment_id);
            entry["expiresAt"] = json!(upload.expires_at);
            entry["uploaded"] = json!(upload.uploaded);
            entries.push(entry);
        }
        SurfaceResult::ok(json!({ "uploads": entries }))
    }

    /// v1 `goat_attachment_discard` (handlers.ts:159-188): only the caller that prepared it; a
    /// failed removal leaves the record, so discarding again works.
    async fn attachment_discard(
        &self,
        caller: &Caller,
        args: crate::api::AttachmentDiscardArgs,
    ) -> SurfaceResult {
        use crate::assets::uploads::DiscardError;
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let thread = match attachment_target(self, caller, None) {
            Ok(thread) => thread,
            Err(error) => return (*error).into(),
        };
        let uploads = self.inner.uploads.clone();
        let id = args.attachment_id;
        let discarded =
            tokio::task::spawn_blocking(move || uploads.discard(&thread, &thread, &id)).await;
        let failed = |code, reason: &str, message: &str| err(code, reason, message);
        match discarded {
            Ok(Ok(())) => SurfaceResult::ok(json!({})),
            Ok(Err(DiscardError::NotFound)) => failed(
                ErrorCode::NotFound,
                "attachment_not_found",
                "This caller has no pending upload with that attachmentId.",
            ),
            // v1 handlers.ts:166-170.
            Ok(Err(DiscardError::NotOwner)) => failed(
                ErrorCode::PermissionDenied,
                "not_owner",
                "Only the caller that prepared a pending upload can discard it.",
            ),
            Ok(Err(DiscardError::Sent)) => failed(
                ErrorCode::FailedPrecondition,
                "already_sent",
                "The upload was sent to the thread; delivered attachments are never deleted.",
            ),
            Ok(Err(DiscardError::Swept)) => failed(
                ErrorCode::FailedPrecondition,
                "swept",
                "The upload was removed after a day unsent.",
            ),
            Ok(Err(DiscardError::Discarded)) => failed(
                ErrorCode::FailedPrecondition,
                "discarded",
                "The upload was already discarded.",
            ),
            // v1 handlers.ts:173-180.
            Ok(Err(DiscardError::Storage)) | Err(_) => SurfaceResult::err(
                ErrorCode::Internal,
                "attachment_remove_failed",
                "The pending upload could not be removed. Discard it again.",
                true,
            ),
        }
    }

    async fn authorize_thread_send_attachments(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadSendAttachmentsArgs,
    ) -> Result<(), SurfaceError> {
        attachment_target(self, caller, args.thread_id.as_ref())
            .map(|_| ())
            .map_err(|e| *e)
    }

    /// v1 `goat_thread_send_attachments` (handlers.ts:189-245) through the person's send_input path
    /// (validation, binding and the command's dedupe are that path's), to the caller's own thread.
    async fn thread_send_attachments(
        &self,
        caller: &Caller,
        args: crate::api::ThreadSendAttachmentsArgs,
    ) -> SurfaceResult {
        if let Err(error) = attachment_target(self, caller, args.thread_id.as_ref()) {
            return (*error).into();
        }
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let thread = match attachment_target(self, caller, args.thread_id.as_ref()) {
            Ok(thread) => thread,
            Err(error) => return (*error).into(),
        };
        // The send goes to the caller's own actor, which takes this fence to end its run: waiting
        // on that actor while holding it could deadlock with a run that is ending. The actor checks
        // the calling run when it admits the input instead (CallerRun, as merge_back does).
        drop(fenced);
        let command = crate::api::Command::SendInput {
            context_records: None,
            req_id: "mcp".into(),
            client_request_id: mcp_command_key(
                caller,
                "thread.send_attachments",
                &args.client_request_id,
            ),
            thread_id: thread.clone(),
            machine: None,
            text: args.message.unwrap_or_default(),
            // v1 steer_when_ready (handlers.ts:215): into the running turn, or the next one.
            mode: goat2_contracts::InputMode::Steer,
            attachments: Some(args.attachments.into_iter().map(Into::into).collect()),
            workspace_strategy: None,
            model_override: None,
        };
        let reply = super::commands::handle_merge_back_for(
            self,
            command,
            Some(super::commands::CallerRun {
                thread_id: caller.thread_id.clone(),
                run_id: caller.run_id.clone(),
                process_generation: caller.process_generation,
            }),
        )
        .await;
        match reply {
            Ok(value) => SurfaceResult::ok(json!({
                "threadId": value.thread_id.unwrap_or(thread),
                "inputId": value.input_id,
                "runId": value.run_id,
            })),
            Err(error) => command_surface(Err(error)),
        }
    }

    async fn mcp_host_status(
        &self,
        _caller: &Caller,
        args: crate::api::HostStatusArgs,
    ) -> SurfaceResult {
        crate::mcp::host_status::execute(self, args).await
    }

    async fn mcp_host_diagnostics(
        &self,
        _caller: &Caller,
        args: crate::api::HostDiagnosticsArgs,
    ) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(peer_host)) => {
                return err(
                    ErrorCode::Unavailable,
                    "not_supported",
                    format!("Remote host.diagnostics on host '{peer_host}' is not available yet"),
                );
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        let log_limit = match args.log_limit {
            Some(limit) if !(1..=crate::diagnostics::DEFAULT_RING_CAPACITY).contains(&limit) => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    format!(
                        "logLimit must be between 1 and {} (got {limit})",
                        crate::diagnostics::DEFAULT_RING_CAPACITY
                    ),
                    false,
                );
            }
            Some(limit) => limit,
            None => 100,
        };
        if args
            .log_category
            .as_deref()
            .is_some_and(|category| category.trim().is_empty())
        {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "logCategory must be a non-empty string when provided",
                false,
            );
        }
        let opts = crate::diagnostics::HostDiagnosticsOptions {
            include_logs: args.include_logs.unwrap_or(true),
            log_limit,
            min_log_level: args.min_log_level,
            log_category: args.log_category,
            rescan_strays: args.rescan_strays.unwrap_or(false),
            rescan_storage: args.rescan_storage.unwrap_or(false),
        };
        let Some(snapshot) = crate::api::WsHost::diagnostics_snapshot(self, opts).await else {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "diagnostics_unavailable",
                "Host diagnostics are not available on this host",
                false,
            );
        };
        match serde_json::to_value(&snapshot) {
            Ok(val) => SurfaceResult::ok(val),
            Err(_) => SurfaceResult::err(
                ErrorCode::Internal,
                "serialization_failed",
                "failed to serialize host diagnostics snapshot",
                false,
            ),
        }
    }

    async fn authorize_queued_run_start(
        &self,
        caller: &Caller,
        args: &QueuedRunStartArgs,
    ) -> Result<(), SurfaceError> {
        self.own_child(caller, &args.thread_id)
            .map(|_| ())
            .map_err(refusal)
    }

    async fn queued_run_start(&self, caller: &Caller, args: QueuedRunStartArgs) -> SurfaceResult {
        match self.own_child(caller, &args.thread_id) {
            Ok(_) => self.probe_queued_start_plan(&args.thread_id).await,
            Err(e) => return *e,
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let card = match self.own_child(caller, &args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        match self
            .start_queued_input_after_probe(&card.id, &args.queued_run_id)
            .await
        {
            Ok(started) => SurfaceResult::ok(json!({
                "accepted": true,
                "threadId": card.id,
                "queuedRunId": args.queued_run_id,
                "runId": started.run_id,
            })),
            Err(r) => {
                let e = crate::api::command_error(r.code, r.message);
                SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
            }
        }
    }

    /// `handoff.create` / `request_secret` (`goat_handoff_create`): opens a value-free secret
    /// request card (`RequestOpened` kind `secret`) in the caller's thread, or reports the
    /// status of an existing card named by `clientRequestId`. No secret value is ever stored in
    /// the log or returned here.
    async fn handoff_create(&self, caller: &Caller, args: RequestSecretInput) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .personal_vaults
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot access personal vaults.",
            );
        }
        // Cross-field checks from GOAT v1 `SecretRequestTool.ts:56-73`.
        if args.wait == Some(false) && args.client_request_id.is_none() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Pass clientRequestId with wait:false; call again with the same id to collect the answer.",
            );
        }
        let origin = match args.origin.as_deref() {
            None => None,
            Some(raw) => match crate::secrets::normalize_secret_origin(raw) {
                Some(normalized) => Some(normalized),
                None => {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "origin must be an http(s) URL or origin.",
                    );
                }
            },
        };
        if matches!(
            args.kind,
            Some(SecretRequestKindKnown::Login | SecretRequestKindKnown::Card)
        ) && origin.is_none()
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "A login or card request requires an http(s) origin.",
            );
        }
        if origin.is_some() && args.delivery == Some(RequestSecretDelivery::File) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "A sign-in secret goes to the browser page, not a file. Drop origin or delivery.",
            );
        }

        let mut secret_rx = self.subscribe_secret_events();
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };

        let request_id = match &args.client_request_id {
            Some(key) => RequestId::new(format!(
                "sec_{}",
                crate::util::stable_id(&[caller.thread_id.as_str(), "handoff.create", key])
            )),
            None => RequestId::new(new_id("sec")),
        };
        let summary = clamp_chars(&args.label, NEEDS_YOU_SUMMARY_MAX_CHARS);
        let context = clamp_chars(&args.reason, REQUEST_CONTEXT_MAX_CHARS);
        let secret_kind = match args.kind {
            Some(SecretRequestKindKnown::Login) => SecretRequestKind::Login,
            Some(SecretRequestKindKnown::Card) => SecretRequestKind::Card,
            Some(SecretRequestKindKnown::Code) => SecretRequestKind::Code,
            Some(SecretRequestKindKnown::Secret) | None => SecretRequestKind::Secret,
        };
        let delivery = match args.delivery {
            Some(RequestSecretDelivery::File) => Some(SecretDelivery::File),
            Some(RequestSecretDelivery::SecretRef) | None => None,
        };
        let expected_secret = RequestSecret {
            kind: secret_kind,
            label: args.label,
            reason: args.reason,
            placeholder: args.placeholder,
            delivery: delivery.clone(),
            site_origin: origin,
        };
        let handoff =
            |id: &RequestId, title: String, expires_at: Option<String>| SurfaceResult::NeedsHuman {
                handoff: Handoff {
                    handoff_id: id.to_string(),
                    approval: None,
                    kind: "secret".to_owned(),
                    title,
                    state: "open".to_owned(),
                    expires_at,
                    target_path: "handoff.create".to_owned(),
                },
                next: Some(NextCall {
                    after: "input".to_owned(),
                    path: "handoff.create".to_owned(),
                    args: None,
                }),
                cell_abort: None,
            };

        let mut owns_card = false;
        let mut opened_card: Option<RequestOpened> = None;
        if args.client_request_id.is_some() {
            if let Some(open) = self.inner.store.fold(&caller.thread_id).and_then(|f| {
                f.open_requests
                    .into_iter()
                    .find(|r| r.request_id == request_id)
            }) {
                if open.secret.as_ref() != Some(&expected_secret) {
                    return err(
                        ErrorCode::Conflict,
                        "idempotency_mismatch",
                        "Key already used with different arguments",
                    );
                }
                if super::secret_ledger::is_expired_at(&open, self.secret_now_ms()) {
                    drop(fenced);
                    super::secret_ledger::close_secret_request_if_open(
                        self,
                        &caller.thread_id,
                        &request_id,
                        RequestOutcome::Expired,
                    );
                    let outcome = match self
                        .resolved_secret_outcome(&caller.thread_id, &request_id)
                        .await
                    {
                        Ok(Some(RequestOutcome::Saved)) => {
                            self.wait_for_secret_answer_confirm(
                                &caller.thread_id,
                                &request_id,
                                &mut secret_rx,
                            )
                            .await;
                            RequestOutcome::Saved
                        }
                        Ok(Some(outcome)) => outcome,
                        Ok(None) => RequestOutcome::Expired,
                        Err(e) => return *e,
                    };
                    return self
                        .finish_secret_handoff(caller, &request_id, delivery, &outcome)
                        .await;
                }
                if args.wait == Some(false) {
                    return handoff(&open.request_id, open.summary, open.expires_at);
                }
                opened_card = Some(open);
            } else {
                let lines = match self.whole_log(&caller.thread_id).await {
                    Ok(lines) => lines,
                    Err(e) => return *e,
                };
                let original = lines.iter().rev().find_map(|l| match &l.event {
                    LogEvent::RequestOpened(r) if r.request_id == request_id => Some(r),
                    _ => None,
                });
                if let Some(opened) = original
                    && opened.secret.as_ref() != Some(&expected_secret)
                {
                    return err(
                        ErrorCode::Conflict,
                        "idempotency_mismatch",
                        "Key already used with different arguments",
                    );
                }
                if let Some(resolved) = lines.iter().rev().find_map(|l| match &l.event {
                    LogEvent::RequestResolved(r) if r.request_id == request_id => Some(r),
                    _ => None,
                }) {
                    if original.is_none() {
                        return err(
                            ErrorCode::Conflict,
                            "idempotency_mismatch",
                            "Key already used with different arguments",
                        );
                    }
                    drop(fenced);
                    if resolved.outcome == RequestOutcome::Saved {
                        self.wait_for_secret_answer_confirm(
                            &caller.thread_id,
                            &request_id,
                            &mut secret_rx,
                        )
                        .await;
                    }
                    return self
                        .finish_secret_handoff(caller, &request_id, delivery, &resolved.outcome)
                        .await;
                }
            }
        }

        let timeout_ms = args
            .timeout_ms
            .unwrap_or(REQUEST_SECRET_DEFAULT_TIMEOUT_MS)
            .min(goat2_contracts::REQUEST_SECRET_MAX_TIMEOUT_MS);
        let opened = match opened_card {
            Some(existing) => existing,
            None => {
                let expires_at = chrono::DateTime::from_timestamp_millis(
                    self.secret_now_ms() + timeout_ms as i64,
                )
                .unwrap_or_else(chrono::Utc::now)
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                let opened = RequestOpened {
                    response_mode: None,
                    restart_questions: None,
                    resumed_after_restart: None,
                    computer_use_app: None,
                    opened_at: None,
                    request_id: request_id.clone(),
                    // Agent-initiated request: thread-level (`runId` null), like `request.ask`, so
                    // it does not mark `active_run_reached_engine` on a racing MCP call.
                    run_id: None,
                    item_id: None,
                    kind: RequestKind::Secret,
                    summary: summary.clone(),
                    context: Some(context),
                    options: None,
                    recommended: None,
                    item: None,
                    origin: Some(RequestOrigin::Agent),
                    expires_at: Some(expires_at),
                    secret: Some(expected_secret),
                    handoff: None,
                    code_cell_approval: None,
                };
                if let Err(e) = self.append(
                    &caller.thread_id,
                    vec![LogEvent::RequestOpened(opened.clone())],
                ) {
                    return internal(e);
                }
                owns_card = true;
                opened
            }
        };
        drop(fenced);

        if args.wait == Some(false) {
            return handoff(&opened.request_id, opened.summary, opened.expires_at);
        }

        // Wait event-driven for the person's answer, withdrawal, expiry, or run end (v1
        // `SecretRequestTool.ts:194-230`), with zero polling or sleeps.
        let _parked = self.park_caller(caller);
        let mut close_on_drop = CloseSecretOnDrop {
            host: self,
            thread_id: &caller.thread_id,
            request_id: &request_id,
            armed: owns_card,
        };
        let wait_ms =
            match super::secret_ledger::remaining_until_expiry_ms(&opened, self.secret_now_ms()) {
                Some(remaining) => timeout_ms.min(remaining),
                None => timeout_ms,
            };
        let wait_result = tokio::time::timeout(std::time::Duration::from_millis(wait_ms), async {
            loop {
                if let Some(outcome) = self
                    .resolved_secret_outcome(&caller.thread_id, &request_id)
                    .await?
                {
                    if outcome == RequestOutcome::Saved
                        && self.has_in_flight_secret_answer(&caller.thread_id, &request_id)
                    {
                        // Wait for `SecretRequests::answer` to clear `unconfirmed` and drop its
                        // in-flight guard before handing out `saved_ref` / `save_to_file`.
                    } else {
                        return Ok::<RequestOutcome, Box<SurfaceResult>>(outcome);
                    }
                } else if self.is_shutting_down() || !self.is_caller_run_active(caller) {
                    super::secret_ledger::close_secret_request_if_open(
                        self,
                        &caller.thread_id,
                        &request_id,
                        RequestOutcome::Cancel,
                    );
                    return Ok(RequestOutcome::Cancel);
                } else if super::secret_ledger::is_expired_at(&opened, self.secret_now_ms()) {
                    super::secret_ledger::close_secret_request_if_open(
                        self,
                        &caller.thread_id,
                        &request_id,
                        RequestOutcome::Expired,
                    );
                    return Ok(RequestOutcome::Expired);
                }
                match secret_rx.recv().await {
                    Ok(Some(tid)) if tid == caller.thread_id => {}
                    Ok(Some(_)) => {}
                    Ok(None) | Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        super::secret_ledger::close_secret_request_if_open(
                            self,
                            &caller.thread_id,
                            &request_id,
                            RequestOutcome::Cancel,
                        );
                        return Ok(RequestOutcome::Cancel);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                }
            }
        })
        .await;

        let outcome = match wait_result {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(e)) => {
                close_on_drop.armed = false;
                return *e;
            }
            Err(_elapsed) => {
                if owns_card || super::secret_ledger::is_expired_at(&opened, self.secret_now_ms()) {
                    super::secret_ledger::close_secret_request_if_open(
                        self,
                        &caller.thread_id,
                        &request_id,
                        RequestOutcome::Expired,
                    );
                }
                match self
                    .resolved_secret_outcome(&caller.thread_id, &request_id)
                    .await
                {
                    Ok(Some(RequestOutcome::Saved)) => {
                        self.wait_for_secret_answer_confirm(
                            &caller.thread_id,
                            &request_id,
                            &mut secret_rx,
                        )
                        .await;
                        RequestOutcome::Saved
                    }
                    Ok(Some(outcome)) => outcome,
                    _ => RequestOutcome::Expired,
                }
            }
        };
        close_on_drop.armed = false;
        self.finish_secret_handoff(caller, &request_id, delivery, &outcome)
            .await
    }

    /// `handoff.withdraw` / `goat_handoff_withdraw` (v1 `Handoffs.withdraw`,
    /// `openHandoffEnds.ts:22-27`): withdraws an open request this thread asked for, leaving
    /// browser/computer-use handoffs and already-resolved requests untouched.
    async fn handoff_withdraw(&self, caller: &Caller, args: HandoffWithdrawArgs) -> SurfaceResult {
        let handoff_id = args.handoff_id.trim();
        if handoff_id.is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "handoffId is blank",
            );
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let request_id = RequestId::new(handoff_id);
        let check_withdrawable = |req: &RequestOpened| -> Result<&'static str, Box<SurfaceResult>> {
            if req.kind == RequestKind::Handoff {
                return Err(Box::new(err(
                    ErrorCode::InvalidRequest,
                    "invalid_request",
                    "Computer use and browser tab requests keep their own flows and cannot be withdrawn here.",
                )));
            }
            let allowed_kind = matches!(
                req.kind,
                RequestKind::Secret
                    | RequestKind::Approval
                    | RequestKind::Question
                    | RequestKind::Decision
            );
            let allowed_origin = req.origin.is_none() || req.origin == Some(RequestOrigin::Agent);
            if !allowed_kind || !allowed_origin || req.run_id.is_some() || req.item_id.is_some() {
                return Err(Box::new(err(
                    ErrorCode::InvalidRequest,
                    "invalid_request",
                    "Only an open request this thread asked for can be withdrawn here.",
                )));
            }
            Ok(match req.kind {
                RequestKind::Secret => "handoff.create",
                _ => "request.ask",
            })
        };

        if let Some(open) = self.inner.store.fold(&caller.thread_id).and_then(|f| {
            f.open_requests
                .into_iter()
                .find(|r| r.request_id == request_id)
        }) {
            let target_path = match check_withdrawable(&open) {
                Ok(path) => path,
                Err(refused) => return *refused,
            };
            let resolved = RequestResolved {
                request_id: open.request_id.clone(),
                outcome: RequestOutcome::Withdrawn,
                option_id: None,
                text: Some("Withdrawn by the agent.".to_owned()),
                answers: None,
            };
            if let Err(e) =
                self.append(&caller.thread_id, vec![LogEvent::RequestResolved(resolved)])
            {
                return internal(e);
            }
            return SurfaceResult::ok(json!({
                "handoff": {
                    "handoffId": open.request_id,
                    "kind": open.kind.as_str(),
                    "title": open.summary,
                    "state": "cancelled",
                    "targetPath": target_path,
                }
            }));
        }

        let lines = match self.whole_log(&caller.thread_id).await {
            Ok(lines) => lines,
            Err(e) => return *e,
        };
        if let Some(opened) = lines.iter().rev().find_map(|l| match &l.event {
            LogEvent::RequestOpened(r) if r.request_id == request_id => Some(r),
            _ => None,
        }) {
            if let Err(refused) = check_withdrawable(opened) {
                return *refused;
            }
            return err(
                ErrorCode::Conflict,
                "conflict",
                "This handoff was already resolved and cannot be withdrawn.",
            );
        }

        err(
            ErrorCode::NotFound,
            "not_found",
            "No handoff with that handoffId exists in this thread.",
        )
    }

    async fn decision_list(
        &self,
        caller: &Caller,
        args: crate::bot::decisions::DecisionListArgs,
    ) -> SurfaceResult {
        crate::bot::decisions::list(self, caller, args).await
    }

    async fn decision_read(
        &self,
        caller: &Caller,
        args: crate::bot::decisions::DecisionReadArgs,
    ) -> SurfaceResult {
        crate::bot::decisions::read(self, caller, args).await
    }

    async fn decision_answer(
        &self,
        caller: &Caller,
        args: goat2_contracts::DecisionAnswerInput,
    ) -> SurfaceResult {
        // A worker this thread launched on another machine is answered there; no fence is held
        // across the network (the caller's run is checked live before the call, as for a remote
        // send).
        match crate::mcp::remote_dispatch::decision_machine(
            self,
            caller,
            &args.id,
            args.host.as_deref(),
        ) {
            Err(e) => return e,
            Ok(Some(machine)) => {
                return crate::mcp::remote_dispatch::decision_answer_remote(
                    self, caller, &machine, args,
                )
                .await;
            }
            Ok(None) => {}
        }
        // Fenced like every MCP write: an answer from a run that has already ended is refused,
        // and the run cannot end while the answer is being committed.
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::decisions::answer(self, caller, args).await
    }

    async fn decision_escalate(
        &self,
        caller: &Caller,
        args: goat2_contracts::DecisionEscalateInput,
    ) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::decisions::escalate(self, caller, args).await
    }

    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    async fn authorize_control_write(
        &self,
        caller: &Caller,
        path: &str,
        target: Option<&str>,
    ) -> Result<(), SurfaceResult> {
        Host::authorize_control_write(self, caller, path, target).await
    }

    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    async fn precheck_appearance_write(
        &self,
        _caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceResult> {
        crate::appearance::mcp::precheck(self, path, args)
    }

    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    async fn precheck_control_extended_write(
        &self,
        _caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceResult> {
        crate::mcp::control_extended::precheck_write(self, path, args)
    }

    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    async fn authorize_extra_write(
        &self,
        caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceResult> {
        crate::mcp::extra_dispatch::authorize_extra_write(self, caller, path, args).await
    }

    async fn environment_settings_read(
        &self,
        caller: &Caller,
        args: crate::api::EnvironmentSettingsReadArgs,
    ) -> SurfaceResult {
        crate::control::settings::read(self, caller, args).await
    }

    async fn environment_settings_update(
        &self,
        caller: &Caller,
        args: crate::api::EnvironmentSettingsUpdateArgs,
    ) -> SurfaceResult {
        crate::control::settings::update(self, caller, args).await
    }

    async fn environment_usage(
        &self,
        _caller: &Caller,
        args: crate::api::EnvironmentUsageArgs,
    ) -> SurfaceResult {
        use crate::pen_links::PeerStatusError;
        use crate::providers::usage_ledger::fleet::{
            FleetHostUsageEntry, FleetUsageReachability, build_fleet_rollup,
        };

        if args.fleet == Some(true) && args.host.is_some() {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_arguments",
                "fleet cannot be combined with host",
                false,
            );
        }

        fn select_bucket(
            snapshot: &goat2_contracts::UsageLedgerSnapshot,
            window: goat2_contracts::UsageLedgerWindow,
        ) -> goat2_contracts::UsageLedgerBucket {
            match window {
                goat2_contracts::UsageLedgerWindow::Today => snapshot.today.clone(),
                goat2_contracts::UsageLedgerWindow::Week7d => snapshot.week_7d.clone(),
                goat2_contracts::UsageLedgerWindow::Month30d => snapshot.month_30d.clone(),
                goat2_contracts::UsageLedgerWindow::Quarter90d => {
                    snapshot.quarter_90d.clone().unwrap_or_else(|| {
                        crate::providers::usage_ledger::empty_wire_bucket(
                            goat2_contracts::UsageLedgerWindow::Quarter90d,
                        )
                    })
                }
                goat2_contracts::UsageLedgerWindow::All => snapshot.all.clone(),
            }
        }

        fn snapshot_response(
            snapshot: &goat2_contracts::UsageLedgerSnapshot,
            window: Option<goat2_contracts::UsageLedgerWindow>,
        ) -> SurfaceResult {
            let payload = match window {
                Some(w) => serde_json::json!({
                    "generatedAt": snapshot.generated_at,
                    "window": w,
                    "bucket": select_bucket(snapshot, w),
                }),
                None => match serde_json::to_value(snapshot) {
                    Ok(v) => v,
                    Err(_) => {
                        return SurfaceResult::err(
                            ErrorCode::Internal,
                            "serialization_failed",
                            "failed to serialize usage ledger snapshot",
                            false,
                        );
                    }
                },
            };
            SurfaceResult::ok(payload)
        }

        // Targeted single remote host query over Pen 2.
        if let Some(target_raw) = args.host.as_deref() {
            let target = target_raw.trim();
            if target.is_empty()
                || target.encode_utf16().count() > 256
                || target.chars().any(char::is_control)
            {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_arguments",
                    "host must be a non-empty machine identifier",
                    false,
                );
            }
            let local_machine = crate::api::WsHost::this_machine(self);
            if target.eq_ignore_ascii_case("local")
                || local_machine.as_ref().is_some_and(|m| m.node_id == target)
            {
                let snapshot = self
                    .inner
                    .usage_ledger
                    .query(args.refresh.unwrap_or(false))
                    .await;
                return snapshot_response(&snapshot, args.window);
            }
            let links = self.inner.pen_links.lock().expect("pen links").clone();
            let Some(links) = links else {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "remote_hosts_unavailable",
                    "Remote machines over Pen 2 are not available on this host",
                    false,
                );
            };
            let (pen_node_id, device_id) = match links.resolve_host_target(target) {
                Ok(resolved) => resolved,
                Err(PeerStatusError::NotFound) => {
                    return SurfaceResult::err(
                        ErrorCode::NotFound,
                        "machine_not_found",
                        "No authorized remote machine matches the requested host",
                        false,
                    );
                }
                Err(PeerStatusError::Ambiguous) => {
                    return SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "ambiguous_host",
                        "More than one remote machine matches that name; pass the device id",
                        false,
                    );
                }
                Err(_) => {
                    return SurfaceResult::err(
                        ErrorCode::Unavailable,
                        "remote_hosts_unavailable",
                        "Remote host lookup failed",
                        true,
                    );
                }
            };
            return match links
                .fetch_host_usage_for_member_with_refresh(
                    &pen_node_id,
                    &device_id,
                    args.refresh.unwrap_or(false),
                )
                .await
            {
                Ok(remote) => snapshot_response(&remote.snapshot, args.window),
                Err(PeerStatusError::IdentityMismatch) => SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "machine_identity_mismatch",
                    "Remote machine failed Pen 2 identity verification",
                    false,
                ),
                Err(PeerStatusError::NotFound) => SurfaceResult::err(
                    ErrorCode::NotFound,
                    "machine_not_found",
                    "Remote machine is no longer a member of this mesh",
                    false,
                ),
                Err(PeerStatusError::VersionMismatch | PeerStatusError::Unsupported(_)) => {
                    SurfaceResult::err(
                        ErrorCode::Unavailable,
                        "remote_usage_unsupported",
                        "Remote machine does not support usage ledger RPC",
                        false,
                    )
                }
                Err(PeerStatusError::Unreachable(msg)) => {
                    SurfaceResult::err(ErrorCode::Unavailable, "remote_host_unreachable", msg, true)
                }
                Err(PeerStatusError::Ambiguous) => SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "ambiguous_host",
                    "Ambiguous remote host",
                    false,
                ),
            };
        }

        let local_snapshot = self
            .inner
            .usage_ledger
            .query(args.refresh.unwrap_or(false))
            .await;

        if args.fleet != Some(true) {
            return snapshot_response(&local_snapshot, args.window);
        }

        // Pen fleet multi-host usage rollup: local + bounded concurrent Pen 2 peer fan-out.
        const MAX_FANOUT_CONCURRENCY: usize = 8;
        const MAX_FANOUT_REMOTES: usize = 32;
        const FANOUT_TOTAL_BUDGET: std::time::Duration = std::time::Duration::from_secs(8);

        let local_machine =
            crate::api::WsHost::this_machine(self).unwrap_or_else(|| goat2_contracts::MachineRef {
                node_id: "local".to_owned(),
                name: goat2_fleet::label::machine_label(),
            });
        let local_entry = FleetHostUsageEntry {
            host: None,
            machine: local_machine.clone(),
            reachability: FleetUsageReachability::Reachable,
            error: None,
            generated_at: Some(local_snapshot.generated_at.clone()),
            bucket: args.window.map(|w| select_bucket(&local_snapshot, w)),
            snapshot: args.window.is_none().then_some(local_snapshot.clone()),
        };

        let mut host_entries = vec![local_entry];
        let mut omitted_hosts: usize = 0;

        let pen_links = self.inner.pen_links.lock().expect("pen links").clone();
        if let Some(links) = pen_links {
            let mut members: Vec<(String, String, String)> = links
                .bound_members()
                .into_iter()
                .filter(|(_, device_id, _)| local_machine.node_id != *device_id)
                .collect();
            if members.len() > MAX_FANOUT_REMOTES {
                omitted_hosts = members.len() - MAX_FANOUT_REMOTES;
                members.truncate(MAX_FANOUT_REMOTES);
            }
            let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_FANOUT_CONCURRENCY));
            let deadline = tokio::time::Instant::now() + FANOUT_TOTAL_BUDGET;
            let mut futures = Vec::with_capacity(members.len());
            let refresh_peers = args.refresh.unwrap_or(false);
            for (pen_node_id, device_id, name) in members {
                let links = links.clone();
                let sem = sem.clone();
                futures.push(async move {
                    let res = match tokio::time::timeout_at(deadline, sem.acquire_owned()).await {
                        Ok(Ok(_permit)) => match tokio::time::timeout_at(
                            deadline,
                            links.fetch_host_usage_for_member_with_refresh(
                                &pen_node_id,
                                &device_id,
                                refresh_peers,
                            ),
                        )
                        .await
                        {
                            Ok(res) => res,
                            Err(_) => Err(PeerStatusError::Unreachable(
                                "environment.usage fleet fan-out budget exceeded".into(),
                            )),
                        },
                        _ => Err(PeerStatusError::Unreachable(
                            "environment.usage fleet fan-out budget exceeded".into(),
                        )),
                    };
                    (device_id, name, res)
                });
            }
            let results = futures_util::future::join_all(futures).await;
            for (device_id, name, res) in results {
                let fallback_machine = goat2_contracts::MachineRef {
                    node_id: device_id.clone(),
                    name,
                };
                let entry = match res {
                    Ok(remote) => FleetHostUsageEntry {
                        host: Some(device_id),
                        machine: remote.machine,
                        reachability: FleetUsageReachability::Reachable,
                        error: None,
                        generated_at: Some(remote.snapshot.generated_at.clone()),
                        bucket: args.window.map(|w| select_bucket(&remote.snapshot, w)),
                        snapshot: args.window.is_none().then_some(remote.snapshot),
                    },
                    Err(PeerStatusError::VersionMismatch) => FleetHostUsageEntry {
                        host: Some(device_id),
                        machine: fallback_machine,
                        reachability: FleetUsageReachability::Unsupported,
                        error: Some("incompatible mesh protocol version".into()),
                        generated_at: None,
                        bucket: None,
                        snapshot: None,
                    },
                    Err(PeerStatusError::Unsupported(msg)) => FleetHostUsageEntry {
                        host: Some(device_id),
                        machine: fallback_machine,
                        reachability: FleetUsageReachability::Unsupported,
                        error: Some(msg),
                        generated_at: None,
                        bucket: None,
                        snapshot: None,
                    },
                    Err(PeerStatusError::IdentityMismatch) => FleetHostUsageEntry {
                        host: Some(device_id),
                        machine: fallback_machine,
                        reachability: FleetUsageReachability::Unreachable,
                        error: Some("remote machine failed Pen 2 identity verification".into()),
                        generated_at: None,
                        bucket: None,
                        snapshot: None,
                    },
                    Err(PeerStatusError::Unreachable(msg)) => FleetHostUsageEntry {
                        host: Some(device_id),
                        machine: fallback_machine,
                        reachability: FleetUsageReachability::Unreachable,
                        error: Some(msg),
                        generated_at: None,
                        bucket: None,
                        snapshot: None,
                    },
                    Err(PeerStatusError::NotFound | PeerStatusError::Ambiguous) => continue,
                };
                host_entries.push(entry);
            }
        }

        let rollup = build_fleet_rollup(
            local_snapshot.generated_at,
            args.window,
            host_entries,
            omitted_hosts,
        );
        match serde_json::to_value(&rollup) {
            Ok(v) => SurfaceResult::ok(v),
            Err(_) => SurfaceResult::err(
                ErrorCode::Internal,
                "serialization_failed",
                "failed to serialize fleet usage rollup",
                false,
            ),
        }
    }

    async fn provider_set_enabled(
        &self,
        caller: &Caller,
        args: crate::api::ProviderSetEnabledArgs,
    ) -> SurfaceResult {
        crate::control::provider::set_enabled(self, caller, args).await
    }

    async fn provider_update(
        &self,
        caller: &Caller,
        args: crate::api::ProviderUpdateArgs,
    ) -> SurfaceResult {
        crate::control::provider::update(self, caller, args).await
    }

    async fn resolve_code_mode_exposed(&self, grant: &McpGrant) -> bool {
        if grant.client.is_some() {
            return false;
        }
        let gate_reason = self.inner.sandbox_probe.gate_reason();
        self.inner
            .code_mode_probes
            .resolve_exposed_with_sandbox(
                grant,
                crate::mcp::code_mode::DEFAULT_PROBE_WAIT,
                gate_reason.as_deref(),
            )
            .await
    }

    fn sandbox_gate_reason(&self) -> Option<String> {
        self.inner.sandbox_probe.gate_reason()
    }

    fn is_code_mode_disabled_live(&self, grant: &McpGrant) -> bool {
        if grant.code_mode_setting == goat2_contracts::ProviderCodeMode::Off {
            return true;
        }
        grant
            .provider_instance_id
            .as_deref()
            .and_then(|id| self.inner.providers.instance(id))
            .is_some_and(|inst| {
                crate::providers::settings::code_mode_of(&inst.config)
                    == goat2_contracts::ProviderCodeMode::Off
            })
    }

    fn provider_version(&self, grant: &McpGrant) -> Option<String> {
        grant
            .provider_instance_id
            .as_deref()
            .and_then(|id| self.inner.providers.probe_version(id))
    }

    fn record_mcp_initialize(
        &self,
        grant: &McpGrant,
        client_name: Option<&str>,
        has_native_code_mode: bool,
    ) {
        if grant.client.is_some() {
            return;
        }
        self.inner.code_mode_probes.record_mcp_initialize(
            &grant.thread_id,
            grant.process_generation,
            client_name,
            has_native_code_mode,
        );
    }

    fn screen_supervisor(&self) -> Option<std::sync::Arc<crate::screen::supervisor::Supervisor>> {
        Some(self.inner.screen.clone())
    }

    fn cell_journals(&self) -> Option<std::sync::Arc<crate::screen::journal::CellJournalStore>> {
        Some(self.inner.cell_journals.clone())
    }

    fn ephemeral_scripts(
        &self,
    ) -> Option<std::sync::Arc<crate::screen::journal::EphemeralScriptStore>> {
        Some(self.inner.ephemeral_scripts.clone())
    }

    fn turn_code_task_count(
        &self,
        caller: &Caller,
    ) -> std::sync::Arc<std::sync::atomic::AtomicU32> {
        self.inner
            .turn_code_task_counts
            .lock()
            .expect("turn_code_task_counts")
            .entry(caller.thread_id.clone())
            .or_insert_with(|| std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)))
            .clone()
    }

    fn redact_text(&self, text: &str) -> String {
        let without_live = self.inner.approval_values.redact(text);
        let without_secrets = crate::secrets::redact::redact_text(&without_live);
        crate::auth::redact_client_tokens(&without_secrets)
    }

    async fn record_code_cell_item(
        &self,
        caller: &Caller,
        cell_id: &str,
        status: goat2_contracts::ScreenRunStatus,
        action: goat2_contracts::ScreenCellActionKind,
        started_at: String,
        duration_ms: u64,
    ) {
        let Ok(_guard) = self.fence(caller).await else {
            return;
        };
        let screen_turn_id = self
            .runtime_of(&caller.thread_id)
            .and_then(|rt| rt.screen_turn_id);
        let completed_at = crate::util::now_rfc3339();
        let item = goat2_contracts::TurnItem {
            id: ItemId::from(cell_id),
            thread_id: caller.thread_id.clone(),
            run_id: Some(caller.run_id.clone()),
            provider_thread_id: None,
            provider_turn_id: screen_turn_id,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: goat2_contracts::TurnItemStatus::Completed,
            title: None,
            started_at: Some(started_at),
            completed_at: Some(completed_at.clone()),
            updated_at: completed_at,
            body: goat2_contracts::TurnItemBody::ScreenCell {
                cell_status: status,
                action,
                engine: None,
                duration_ms,
                images: Vec::new(),
            },
        };
        let _ = self.append(
            &caller.thread_id,
            vec![LogEvent::ItemCompleted(Box::new(
                goat2_contracts::ItemCompleted {
                    run_id: caller.run_id.clone(),
                    item,
                    engine_locator: None,
                    blob: None,
                },
            ))],
        );
    }

    async fn update_code_run_progress(
        &self,
        caller: &Caller,
        cell_id: &str,
        title: Option<String>,
        inner_calls: Vec<goat2_contracts::CodeRunInnerCall>,
        total: u32,
    ) {
        let tool_summary =
            goat2_contracts::format_code_run_summary(&inner_calls, Some(total), title.as_deref());
        let snapshot = crate::mcp::cell_recover::CodeRunSnapshot {
            cell_id: cell_id.to_owned(),
            title,
            inner_calls,
            inner_calls_total: total,
            tool_summary,
        };
        self.inner.cell_recovery.set_active_code(
            &caller.thread_id,
            &caller.run_id,
            snapshot.clone(),
        );
        self.rebroadcast_code_run_progress(&caller.thread_id, &caller.run_id, &snapshot);
    }

    async fn finish_code_run_progress(
        &self,
        caller: &Caller,
        cell_id: &str,
        title: Option<String>,
        inner_calls: Vec<goat2_contracts::CodeRunInnerCall>,
        total: u32,
    ) {
        let tool_summary =
            goat2_contracts::format_code_run_summary(&inner_calls, Some(total), title.as_deref());
        let snapshot = crate::mcp::cell_recover::CodeRunSnapshot {
            cell_id: cell_id.to_owned(),
            title,
            inner_calls,
            inner_calls_total: total,
            tool_summary,
        };
        self.inner
            .cell_recovery
            .clear_active_code(&caller.thread_id, &caller.run_id);
        self.inner.cell_recovery.record_completed_code(
            &caller.thread_id,
            &caller.run_id,
            snapshot.clone(),
        );
        self.rebroadcast_code_run_progress(&caller.thread_id, &caller.run_id, &snapshot);
    }

    async fn provider_set_default(
        &self,
        caller: &Caller,
        args: crate::api::ProviderSetDefaultArgs,
    ) -> SurfaceResult {
        crate::control::provider::set_default(self, caller, args).await
    }

    async fn provider_diagnose(
        &self,
        _caller: &Caller,
        args: crate::api::ProviderDiagnoseArgs,
    ) -> SurfaceResult {
        crate::control::provider_diagnosis::diagnose(self, args).await
    }

    async fn provider_addable_list(
        &self,
        _caller: &Caller,
        args: crate::api::ProviderAddableListArgs,
    ) -> SurfaceResult {
        crate::control::provider_diagnosis::addable_list(self, args).await
    }

    async fn provider_check(
        &self,
        caller: &Caller,
        args: crate::api::ProviderCheckArgs,
    ) -> SurfaceResult {
        crate::control::provider::check(self, caller, args).await
    }

    async fn machine_status(
        &self,
        caller: &Caller,
        args: crate::api::MachineStatusArgs,
    ) -> SurfaceResult {
        crate::control::machine::status(self, caller, args).await
    }

    async fn machine_connect(
        &self,
        caller: &Caller,
        args: crate::api::MachineConnectArgs,
    ) -> SurfaceResult {
        crate::control::machine::connect(self, caller, args).await
    }

    async fn machine_trust(
        &self,
        caller: &Caller,
        args: crate::api::MachineTrustArgs,
    ) -> SurfaceResult {
        crate::control::machine::trust(self, caller, args).await
    }

    async fn machine_forget(
        &self,
        caller: &Caller,
        args: crate::api::MachineForgetArgs,
    ) -> SurfaceResult {
        crate::control::machine::forget(self, caller, args).await
    }

    async fn machine_cordon(
        &self,
        caller: &Caller,
        args: crate::api::MachineCordonArgs,
    ) -> SurfaceResult {
        crate::control::machine::cordon(self, caller, args).await
    }

    async fn machine_uncordon(
        &self,
        caller: &Caller,
        args: crate::api::MachineUncordonArgs,
    ) -> SurfaceResult {
        crate::control::machine::uncordon(self, caller, args).await
    }

    async fn machine_drain(
        &self,
        caller: &Caller,
        args: crate::api::MachineDrainArgs,
    ) -> SurfaceResult {
        crate::control::machine::drain(self, caller, args).await
    }

    async fn machine_complete_drain(
        &self,
        caller: &Caller,
        args: crate::api::MachineCompleteDrainArgs,
    ) -> SurfaceResult {
        crate::control::machine::complete_drain(self, caller, args).await
    }

    async fn machine_placement(
        &self,
        caller: &Caller,
        args: crate::api::MachinePlacementArgs,
    ) -> SurfaceResult {
        crate::control::machine::placement(self, caller, args).await
    }

    async fn decision_request(&self, caller: &Caller, args: DecisionRequestArgs) -> SurfaceResult {
        const VALID_PROFILES: &[&str] =
            &["observer", "worker", "manager", "merge-manager", "owner"];
        let title = args.title.trim();
        if title.is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "title must not be empty",
            );
        }
        let context_raw = args.context.trim();
        if context_raw.is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "context must not be empty",
            );
        }
        if args.options.is_empty() || args.options.len() > 20 {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "options must contain between 1 and 20 items",
            );
        }
        let mut seen_ids = std::collections::HashSet::with_capacity(args.options.len());
        for option in &args.options {
            let opt_id = option.id.trim();
            if opt_id.is_empty() {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "every decision option must have a non-empty id",
                );
            }
            if option.label.trim().is_empty() {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "every decision option must have a non-empty label",
                );
            }
            if !seen_ids.insert(opt_id.to_owned()) {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    format!("duplicate decision option id '{opt_id}'"),
                );
            }
        }
        if let Some(ref rec) = args.recommended
            && !seen_ids.contains(rec.trim())
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                format!("recommended option '{rec}' does not match any option id"),
            );
        }
        let required_profile = match args.required_profile.as_deref() {
            Some(raw) => {
                let trimmed = raw.trim();
                if !VALID_PROFILES.contains(&trimmed) {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        format!(
                            "unknown requiredProfile '{raw}'; expected one of: {}",
                            VALID_PROFILES.join(", ")
                        ),
                    );
                }
                Some(trimmed.to_owned())
            }
            None => None,
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let expires_at = match args.expires_at.as_deref().map(crate::bot::asks::expiry) {
            Some(Err(message)) => {
                return err(ErrorCode::InvalidRequest, "invalid_params", message);
            }
            Some(Ok(at)) => Some(at),
            None => None,
        };
        let summary = clamp_chars(title, NEEDS_YOU_SUMMARY_MAX_CHARS);
        let full_context = match required_profile.as_deref() {
            Some(profile) => format!("{context_raw}\n\nRequired profile: {profile}"),
            None => context_raw.to_owned(),
        };
        let expected_context = Some(clamp_chars(&full_context, REQUEST_CONTEXT_MAX_CHARS));
        let build_ok = |request_id: &RequestId, state: &str| {
            let decision_id = format!("decision:{}:{request_id}", caller.thread_id);
            let item = if state == "open" {
                self.inner
                    .store
                    .card(&caller.thread_id)
                    .and_then(|c| crate::bot::decisions::items_of(self, &c, None).ok())
                    .and_then(|items| items.into_iter().find(|it| it.id == decision_id))
                    .map(|mut it| {
                        it.clamp_for_wire();
                        it
                    })
            } else {
                None
            };
            let mut payload = json!({
                "id": decision_id,
                "requestId": request_id,
                "status": state,
                "title": summary,
                "expiresAt": expires_at,
                "item": item,
            });
            if let Some(ref profile) = required_profile {
                payload["requiredProfile"] = json!(profile);
            }
            SurfaceResult::ok(payload)
        };
        let request_id = match &args.client_request_id {
            Some(key) => RequestId::new(format!(
                "dec_{}",
                crate::util::stable_id(&[caller.thread_id.as_str(), "decision.request", key])
            )),
            None => RequestId::new(new_id("req")),
        };
        let matches_existing = |existing: &RequestOpened| {
            existing.summary == summary
                && existing.context == expected_context
                && existing.options.as_ref() == Some(&args.options)
                && existing.recommended == args.recommended
                && existing.expires_at == expires_at
        };
        if args.client_request_id.is_some() {
            if let Some(existing) = self.inner.store.fold(&caller.thread_id).and_then(|f| {
                f.open_requests
                    .into_iter()
                    .find(|r| r.request_id == request_id)
            }) {
                if matches_existing(&existing) {
                    return build_ok(&request_id, "open");
                }
                return err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "clientRequestId was already used with different decision arguments",
                );
            }
            let existing = match self.whole_log(&caller.thread_id).await {
                Ok(lines) => lines.into_iter().find_map(|l| match l.event {
                    LogEvent::RequestOpened(r) if r.request_id == request_id => Some(r),
                    _ => None,
                }),
                Err(e) => return *e,
            };
            if let Some(existing) = existing {
                if matches_existing(&existing) {
                    return build_ok(&request_id, "resolved");
                }
                return err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "clientRequestId was already used with different decision arguments",
                );
            }
        }
        let opened = RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: request_id.clone(),
            run_id: None,
            item_id: None,
            kind: RequestKind::Decision,
            summary: summary.clone(),
            context: expected_context,
            options: Some(args.options),
            recommended: args.recommended,
            item: None,
            origin: Some(RequestOrigin::Agent),
            expires_at: expires_at.clone(),
            secret: None,
            handoff: None,
            code_cell_approval: None,
        };
        if let Err(e) = self.append(
            &caller.thread_id,
            vec![LogEvent::RequestOpened(opened.clone())],
        ) {
            return internal(e);
        }
        if caller.kind == ThreadKind::Worker {
            tokio::spawn(crate::bot::routing::opened(
                self.clone(),
                caller.thread_id.clone(),
                opened,
            ));
        }
        build_ok(&request_id, "open")
    }

    async fn task_read(&self, caller: &Caller, args: TaskReadArgs) -> SurfaceResult {
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if remote_host.is_some() {
            let status_res = crate::mcp::remote_dispatch::thread_status(
                self,
                caller,
                crate::api::ThreadStatusArgs {
                    thread_id: args.task_id.clone(),
                    host: args.host,
                },
            )
            .await;
            return match status_res {
                SurfaceResult::Ok {
                    mut value,
                    meta,
                    images,
                } => {
                    if let Some(obj) = value.as_object_mut() {
                        obj.entry("taskId".to_owned())
                            .or_insert_with(|| json!(args.task_id));
                    }
                    SurfaceResult::Ok {
                        value,
                        meta,
                        images,
                    }
                }
                other => other,
            };
        }
        let card = match if args.task_id == caller.thread_id {
            self.readable_local_thread(&args.task_id)
        } else {
            self.own_child_or_launch(caller, &args.task_id)
        } {
            Ok(c) => c,
            Err(e) => return *e,
        };
        let store = self.inner.store.clone();
        let id = card.id.clone();
        let lines =
            match tokio::task::spawn_blocking(move || store.read_page(&id, u64::MAX, 20)).await {
                Ok(Ok((lines, _))) => cap_thread_read_lines(lines, THREAD_READ_PAGE_MAX_BYTES).0,
                Ok(Err(e)) => return internal(e),
                Err(e) => return internal(e),
            };
        let rt = self.runtime_of(&card.id);
        let busy = rt.as_ref().is_some_and(|r| r.busy);
        let report_json = rt.and_then(|r| r.report).map(|(outcome, summary)| {
            json!({
                "outcome": outcome,
                "summary": summary,
            })
        });
        let status = if busy {
            json!("running")
        } else {
            json!(card.status)
        };
        let fenced_card = self.with_fence(card);
        SurfaceResult::ok(json!({
            "taskId": fenced_card.id,
            "threadId": fenced_card.id,
            "status": status,
            "running": busy,
            "card": card_json(&fenced_card),
            "lines": lines,
            "result": report_json,
        }))
    }

    async fn task_cancel(&self, caller: &Caller, args: TaskCancelArgs) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(peer_host)) => {
                return err(
                    ErrorCode::Unavailable,
                    "not_supported",
                    format!("Remote task.cancel on host '{peer_host}' is not available yet"),
                );
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        let reason = match args.reason.as_deref() {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "reason must not be blank",
                    );
                }
                if trimmed.encode_utf16().count() > 2000 {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "reason exceeds 2000 characters",
                    );
                }
                Some(trimmed.to_owned())
            }
            None => None,
        };
        if let Some(ref req_id) = args.client_request_id
            && (req_id.trim().is_empty() || req_id.encode_utf16().count() > 256)
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "clientRequestId must be 1 to 256 non-blank characters",
            );
        }
        let card = match self.own_child_or_launch(caller, &args.task_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        if let Err(result) = crate::mcp::extra_dispatch::authorize_task_cancel(self, caller).await {
            return result;
        }
        let reserved_key = if let Some(ref req_id) = args.client_request_id {
            let key = crate::mcp::keys::key_for(caller.thread_id.as_str(), "task.cancel", req_id);
            let key_args = json!({
                "taskId": args.task_id,
                "reason": reason,
            });
            let handle = self.keys();
            match &handle.0 {
                crate::mcp::keys::Keys::Durable(store) => {
                    let store_c = store.clone();
                    let k_c = key.clone();
                    let a_c = key_args.clone();
                    match tokio::task::spawn_blocking(move || {
                        store_c.reserve(&k_c, &a_c, crate::mcp::keys::now_ms())
                    })
                    .await
                    {
                        Ok(Ok(crate::mcp::keys::Found::Reserved)) => Some((store.clone(), key)),
                        Ok(Ok(crate::mcp::keys::Found::Replay(prev))) => return *prev,
                        Ok(Ok(crate::mcp::keys::Found::Mismatch)) => {
                            return err(
                                ErrorCode::Conflict,
                                "idempotency_mismatch",
                                "Key already used with different arguments",
                            );
                        }
                        Ok(Ok(crate::mcp::keys::Found::Unknown)) => {
                            return err(
                                ErrorCode::UnknownOutcome,
                                "outcome_unknown",
                                "The original call did not complete",
                            );
                        }
                        Ok(Err(_)) | Err(_) => {
                            return SurfaceResult::err(
                                ErrorCode::Unavailable,
                                "storage_failed",
                                "The call could not be recorded, so nothing ran",
                                true,
                            );
                        }
                    }
                }
                crate::mcp::keys::Keys::Unavailable => {
                    return SurfaceResult::err(
                        ErrorCode::Unavailable,
                        "storage_failed",
                        "The call could not be recorded, so nothing ran",
                        true,
                    );
                }
                crate::mcp::keys::Keys::Memory => None,
            }
        } else {
            None
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => {
                if let Some((store, key)) = reserved_key {
                    let _ = tokio::task::spawn_blocking(move || store.release(&key)).await;
                }
                return *e;
            }
        };
        let result = match ask(self, &card.id, |tx| Msg::CancelTask {
            reason: reason.clone(),
            stopped_by: None,
            reply: tx,
        })
        .await
        {
            Ok(outcome) => SurfaceResult::ok(json!({
                "taskId": card.id,
                "threadId": card.id,
                "cancelled": outcome.cancelled,
                "status": outcome.status,
                "stoppedRunId": outcome.stopped_run_id,
                "reason": reason,
            })),
            Err(r) => {
                let e = crate::api::command_error(r.code, r.message);
                SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
            }
        };
        if let Some((store, key)) = reserved_key {
            let res_clone = result.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if res_clone.is_ok() {
                    store.complete(&key, &res_clone, crate::mcp::keys::now_ms())
                } else {
                    store.release(&key)
                }
            })
            .await;
        }
        result
    }

    async fn thread_search(&self, caller: &Caller, args: ThreadSearchArgs) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot search conversation history.",
            );
        }
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(peer_host)) => {
                return err(
                    ErrorCode::Unavailable,
                    "not_supported",
                    format!("Remote thread.search on host '{peer_host}' is not available yet"),
                );
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        let query = args.query.trim();
        if query.is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "query must not be empty",
            );
        }
        if query.chars().count() > goat2_contracts::THREAD_SEARCH_QUERY_MAX_CHARS {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                format!(
                    "query exceeds {} characters",
                    goat2_contracts::THREAD_SEARCH_QUERY_MAX_CHARS
                ),
            );
        }
        if args.project_id.is_some() && args.all_projects == Some(true) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Cannot pass both projectId and allProjects: true",
            );
        }
        let offset = match args.cursor.as_deref() {
            Some(raw) => match raw.trim().parse::<usize>() {
                Ok(n) => n,
                Err(_) => {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "Invalid cursor",
                    );
                }
            },
            None => 0,
        };
        let detail = args.detail.unwrap_or_default();
        let limit = args
            .limit
            .unwrap_or(20)
            .clamp(1, goat2_contracts::THREAD_SEARCH_LIMIT_MAX) as usize;
        let caller_card = self.inner.store.card(&caller.thread_id);
        let caller_project = caller_card.as_ref().and_then(|c| c.project_id.clone());
        let is_bot_caller = caller.kind == ThreadKind::Bot
            || caller_card
                .as_ref()
                .is_some_and(|c| c.kind == ThreadKind::Bot);
        let effective_project_id = if args.all_projects == Some(true) {
            None
        } else if args.project_id.is_some() {
            args.project_id.clone()
        } else if args.all_projects == Some(false) {
            caller_project
        } else if is_bot_caller {
            None
        } else {
            caller_project
        };
        let scope = if effective_project_id.is_some() {
            "project"
        } else {
            "all_projects"
        };

        let pack_search_page = |candidates: Vec<(serde_json::Value, serde_json::Value)>,
                                total: usize,
                                upstream_next_offset: Option<usize>,
                                upstream_truncated: bool| {
            let candidate_count = candidates.len();
            let build_payload = |packed: &[(serde_json::Value, serde_json::Value)]| {
                let returned = packed.len();
                let truncated_by_budget = returned < candidate_count;
                let next_offset = if truncated_by_budget {
                    Some(offset.saturating_add(returned))
                } else {
                    upstream_next_offset
                };
                let next_cursor = next_offset.map(|n| n.to_string());
                let has_more = next_cursor.is_some();
                let hits: Vec<serde_json::Value> = packed.iter().map(|(h, _)| h.clone()).collect();
                let threads: Vec<serde_json::Value> =
                    packed.iter().map(|(_, t)| t.clone()).collect();
                let mut value = json!({
                    "scope": scope,
                    "detail": detail.as_str(),
                    "hits": hits,
                    "threads": threads,
                    "returned": returned,
                    "total": total,
                    "hasMore": has_more,
                    "truncated": upstream_truncated || has_more,
                    "truncatedByBudget": truncated_by_budget,
                    "nextCursor": next_cursor,
                });
                if scope == "project" && total == 0 {
                    value["hint"] = json!(
                        "Showing matches in current project only (0 matches). Pass allProjects: true to search across all projects."
                    );
                }
                value
            };

            let mut packed: Vec<(serde_json::Value, serde_json::Value)> =
                Vec::with_capacity(candidate_count);
            let mut used_bytes = build_payload(&[]).to_string().len() + 48;
            for (hit, thread) in candidates {
                let hit_bytes = hit.to_string().len();
                let thread_bytes = thread.to_string().len();
                let comma = usize::from(!packed.is_empty()) * 2;
                let added = hit_bytes + thread_bytes + comma;
                if !packed.is_empty() && used_bytes + added > MCP_LIST_PAGE_MAX_BYTES {
                    break;
                }
                used_bytes += added;
                packed.push((hit, thread));
            }
            let mut payload = build_payload(&packed);
            while packed.len() > 1 && payload.to_string().len() > MCP_LIST_PAGE_MAX_BYTES {
                packed.pop();
                payload = build_payload(&packed);
            }
            SurfaceResult::ok(payload)
        };

        if let Some(search_result) = self
            .search_threads(crate::search::SearchRequest {
                query: query.to_owned(),
                project_ids: effective_project_id.clone().map(|p| vec![p]),
                limit,
                offset,
                ..Default::default()
            })
            .await
        {
            return match search_result {
                Ok(res) => {
                    let candidates: Vec<(serde_json::Value, serde_json::Value)> = res
                        .matches
                        .iter()
                        .map(|m| {
                            let snippet = match detail {
                                ListDetail::Summary => {
                                    compact_single_line(&m.snippet, SUMMARY_LINE_MAX_CHARS)
                                        .unwrap_or_default()
                                }
                                ListDetail::Full => m.snippet.clone(),
                            };
                            let mut hit = json!({
                                "threadId": m.thread_id,
                                "title": match detail {
                                    ListDetail::Summary => compact_single_line(&m.title, SUMMARY_LINE_MAX_CHARS).unwrap_or_default(),
                                    ListDetail::Full => m.title.clone(),
                                },
                                "status": m.status,
                                "updatedAt": m.updated_at,
                                "source": m.source,
                                "snippet": snippet,
                            });
                            if detail == ListDetail::Full || m.archived {
                                hit["archived"] = json!(m.archived);
                            }
                            if let Some(ref h) = m.host {
                                hit["host"] = json!(h);
                            }
                            if let Some(pid) = &m.project_id {
                                hit["projectId"] = json!(pid);
                            }
                            if let Some(mid) = &m.message_id {
                                hit["messageId"] = json!(mid);
                            }
                            if detail == ListDetail::Full
                                && let Some(at) = &m.message_created_at
                            {
                                hit["messageCreatedAt"] = json!(at);
                            }
                            if let Some(rid) = &m.run_id {
                                hit["runId"] = json!(rid);
                            }
                            let thread = if let Some(ref h) = m.host {
                                let mut entry = json!({
                                    "threadId": m.thread_id,
                                    "host": h,
                                    "title": match detail {
                                        ListDetail::Summary => compact_single_line(&m.title, SUMMARY_LINE_MAX_CHARS).unwrap_or_default(),
                                        ListDetail::Full => m.title.clone(),
                                    },
                                    "status": m.status,
                                    "updatedAt": m.updated_at,
                                });
                                if let Some(pid) = &m.project_id {
                                    entry["projectId"] = json!(pid);
                                }
                                entry
                            } else {
                                match self.inner.store.card(&m.thread_id) {
                                    Some(card) => {
                                        let busy = self
                                            .runtime_of(&card.id)
                                            .is_some_and(|rt| rt.busy);
                                        let fenced = self.with_fence(card);
                                        match detail {
                                            ListDetail::Summary => {
                                                thread_summary_json(&fenced, busy)
                                            }
                                            ListDetail::Full => thread_full_json(&fenced, busy),
                                        }
                                    }
                                    None => json!({
                                        "threadId": m.thread_id,
                                        "title": m.title,
                                        "status": m.status,
                                        "updatedAt": m.updated_at,
                                    }),
                                }
                            };
                            (hit, thread)
                        })
                        .collect();
                    pack_search_page(candidates, res.total, res.next_offset, res.truncated)
                }
                Err(e) => internal(e),
            };
        }
        let needle = query.to_lowercase();
        let mut matches: Vec<_> = self
            .inner
            .store
            .cards()
            .into_iter()
            .filter(|c| {
                effective_project_id
                    .as_ref()
                    .is_none_or(|pid| c.project_id.as_ref() == Some(pid))
            })
            .filter(|c| c.title.to_lowercase().contains(&needle))
            .collect();
        matches.sort_by(|a, b| {
            thread_card_order(&a.updated_at, a.id.as_str(), &b.updated_at, b.id.as_str())
        });
        let total = matches.len();
        let page: Vec<_> = matches.into_iter().skip(offset).take(limit).collect();
        let next_offset = offset.saturating_add(page.len());
        let upstream_next_offset = (next_offset < total).then_some(next_offset);
        let candidates: Vec<(serde_json::Value, serde_json::Value)> = page
            .into_iter()
            .map(|c| {
                let busy = self.runtime_of(&c.id).is_some_and(|rt| rt.busy);
                let snippet = match detail {
                    ListDetail::Summary => {
                        compact_single_line(&c.title, SUMMARY_LINE_MAX_CHARS).unwrap_or_default()
                    }
                    ListDetail::Full => c.title.clone(),
                };
                let mut hit = json!({
                    "threadId": c.id,
                    "title": snippet,
                    "status": c.status,
                    "updatedAt": c.updated_at,
                    "source": "title",
                    "snippet": snippet,
                });
                if detail == ListDetail::Full || c.archived_at.is_some() {
                    hit["archived"] = json!(c.archived_at.is_some());
                }
                if let Some(pid) = &c.project_id {
                    hit["projectId"] = json!(pid);
                }
                let fenced = self.with_fence(c);
                let thread = match detail {
                    ListDetail::Summary => thread_summary_json(&fenced, busy),
                    ListDetail::Full => thread_full_json(&fenced, busy),
                };
                (hit, thread)
            })
            .collect();
        pack_search_page(candidates, total, upstream_next_offset, false)
    }

    async fn thread_unwatch(&self, caller: &Caller, args: ThreadUnwatchArgs) -> SurfaceResult {
        // Honest refusal: completion watch bindings live in `remote_dispatch.rs` (owned by another
        // lane), so claiming `unwatched: true` without cancelling the watcher would mislead callers.
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "thread.unwatch is not supported yet because completion watch cancellation is not wired in remote_dispatch.",
            false,
        )
    }

    async fn dispatch_extra(
        &self,
        caller: &Caller,
        path: &str,
        args: serde_json::Value,
    ) -> Option<SurfaceResult> {
        if crate::mcp::artifacts::handles(path) {
            return crate::mcp::artifacts::handle_host(self, caller, path, args).await;
        }
        if crate::mcp::device_dispatch::handles(path) {
            return crate::mcp::device_dispatch::handle_host(self, caller, path, args).await;
        }
        if crate::mcp::control_extended::handles(path) {
            return crate::mcp::control_extended::handle_host(self, caller, path, args).await;
        }
        crate::mcp::extra_dispatch::handle_host(self, caller, path, args).await
    }

    async fn authorize_device_open(&self, caller: &Caller) -> Result<(), SurfaceResult> {
        crate::mcp::device_dispatch::authorize_device_access(self, caller).await
    }

    async fn authorize_part5(
        &self,
        caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceError> {
        crate::mcp::part5_ops::authorize_host(self, caller, path, args).await
    }

    async fn dispatch_part5(
        &self,
        caller: &Caller,
        path: &str,
        args: serde_json::Value,
    ) -> Option<SurfaceResult> {
        crate::mcp::part5_ops::handle_host(self, caller, path, args).await
    }

    async fn appearance_theme_read(
        &self,
        _caller: &Caller,
        _args: crate::api::AppearanceThemeReadArgs,
    ) -> SurfaceResult {
        crate::appearance::mcp::theme_read(self).await
    }

    async fn appearance_theme_set(
        &self,
        caller: &Caller,
        args: goat2_contracts::AppearanceThemeSetInput,
    ) -> SurfaceResult {
        crate::appearance::mcp::theme_set(self, caller, args).await
    }

    async fn machine_color_set(
        &self,
        caller: &Caller,
        args: goat2_contracts::MachineColorSetInput,
    ) -> SurfaceResult {
        crate::appearance::mcp::machine_color_set(self, caller, args).await
    }
}

/// Pages prepared at once across the host (html.render; lane E review of 8c583c014a).
pub(crate) fn render_permits() -> &'static std::sync::Arc<tokio::sync::Semaphore> {
    static PERMITS: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::OnceLock::new();
    PERMITS.get_or_init(|| {
        std::sync::Arc::new(tokio::sync::Semaphore::new(
            crate::html_render::RENDERS_AT_ONCE,
        ))
    })
}

#[cfg(test)]
mod handoff_tests;

#[cfg(test)]
mod fork_workspace_tests;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ThreadListCursor {
    updated_at: String,
    id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThreadReadView {
    Default,
    Messages,
    Activity,
    Summary,
}

impl ThreadReadView {
    fn as_str(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Messages => Some("messages"),
            Self::Activity => Some("activity"),
            Self::Summary => Some("summary"),
        }
    }
}

#[cfg(test)]
mod paging_tests;

#[cfg(test)]
mod mcp3b_contract_tests;
