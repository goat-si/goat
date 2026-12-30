//! The cards an external MCP server's requests open on the calling thread, and the sign-in card
//! ([goat2_host_mcp::oauth::McpThreadPrompts]).
//!
//! A form or approval belongs to the run whose call the server answers. Its id starts with [MCP_PROMPT_PREFIX], a grant
//! request's prefix, so the end of the run closes it with the run's own log line. It is never the engine's request: the
//! waiting item travels on the request itself, and an answer never becomes a message to the agent. A dropped wait closes
//! its card.
//!
//! A sign-in card belongs to the thread, since the person may sign in after the run. A finished sign-in closes it, and so
//! does taking the server away. Cards of an earlier host process are withdrawn at start: what they waited for is not known any more,
//! and the next call that needs the sign-in opens a new one.

use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    ApprovalDecision, ApprovalOption, HandoffLocation, HandoffTarget, HandoffTargetId,
    HandoffTargetKnown, HandoffTitle, ItemId, LogEvent, ModelSelection, ProviderRequestKind,
    RequestHandoff, RequestId, RequestKind, RequestOpened, RequestOrigin, RequestOutcome,
    RequestResolved, RunId, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
    limits::{NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS},
    oauth_storage_key,
};
use goat2_engine_api::{InteractiveUiEligibility, InteractiveUiPolicy, TextGenerationRequest};
use goat2_host_core::core::host_adapters::HostInteractiveUiPolicy;
use goat2_host_core::core::{Host, Inner};
use goat2_host_mcp::oauth::{
    ApprovalPrompt, CHALLENGE_TTL_MS, Completion, FormPrompt, McpOAuthBroker, McpThreadPrompts,
    PromptAnswer, PromptReach, SignInNeed,
};
use goat2_host_ports::core::chat_approval::MCP_PROMPT_PREFIX;
use goat2_host_ports::core::git_text_context::text_generation_route;
use serde_json::{Map, Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::api::CardUpdate;

/// Folder under the data dir a server's model call runs in. Nothing is ever put there.
const COMPLETION_DIR: &str = "mcp-sampling";

/// Installs the cards and starts the sign-in cards' upkeep, once per host.
pub(crate) fn install(host: &Host) {
    let Some(broker) = host.mcp_oauth() else {
        return;
    };
    let prompts = Arc::new(HostThreadPrompts {
        host: Arc::downgrade(&host.inner),
        policy: HostInteractiveUiPolicy(Arc::downgrade(&host.inner)),
        declined: Mutex::default(),
        sign_ins: Arc::default(),
    });
    if broker.set_thread_prompts(|| prompts.clone())
        && let Ok(runtime) = tokio::runtime::Handle::try_current()
    {
        host.track(&runtime.spawn(keep_sign_ins(prompts, Arc::downgrade(broker))));
    }
}

/// One sign-in card: the thread, and the record the sign-in is stored under.
type SignInKey = (ThreadId, String);

#[derive(Default)]
struct SignInCards {
    /// The last card of each sign-in.
    last: HashMap<SignInKey, SignInCard>,
    /// What the person dismissed, with the run it was asked in and whether it was for more permissions.
    dismissed: HashSet<(SignInKey, Option<RunId>, bool)>,
}

struct SignInCard {
    request_id: RequestId,
    server: String,
    /// The run it was opened in. While that run goes on, a card the person dismissed does not come back.
    run_id: Option<RunId>,
    /// It asks for more permissions. A sign-in that ended is another question.
    missing_scope: bool,
}

struct HostThreadPrompts {
    host: Weak<Inner>,
    policy: HostInteractiveUiPolicy,
    /// Servers the person declined in a run: they ask no more in it.
    declined: Mutex<HashSet<(ThreadId, String, RunId)>>,
    sign_ins: Arc<Mutex<SignInCards>>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn is_open(host: &Host, thread: &ThreadId, id: &RequestId) -> bool {
    host.store()
        .fold(thread)
        .is_some_and(|f| f.open_requests.iter().any(|r| r.request_id == *id))
}

fn close(host: &Host, thread: &ThreadId, id: &RequestId, outcome: RequestOutcome, text: &str) {
    if !is_open(host, thread, id) {
        return;
    }
    let resolved = RequestResolved {
        request_id: id.clone(),
        outcome,
        option_id: None,
        text: Some(text.to_owned()),
        answers: None,
    };
    if let Err(err) = host.append(thread, vec![LogEvent::RequestResolved(resolved)]) {
        // The person's answer can land between the check and the append. The request is closed either way.
        tracing::debug!(%err, "an MCP card was already closed");
    }
}

/// Closes the card of a wait that ends without an answer.
struct CloseOnDrop<'a> {
    host: &'a Host,
    thread: &'a ThreadId,
    id: &'a RequestId,
}

impl Drop for CloseOnDrop<'_> {
    fn drop(&mut self) {
        close(
            self.host,
            self.thread,
            self.id,
            RequestOutcome::Withdrawn,
            "The MCP server no longer waits for this.",
        );
    }
}

fn opened(id: &RequestId, kind: RequestKind, summary: &str, context: &str) -> RequestOpened {
    RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        opened_at: None,
        computer_use_app: None,
        request_id: id.clone(),
        run_id: None,
        item_id: None,
        kind,
        summary: clamp_chars(summary, NEEDS_YOU_SUMMARY_MAX_CHARS),
        context: Some(clamp_chars(context, REQUEST_CONTEXT_MAX_CHARS)),
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Engine),
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    }
}

fn waiting_item(
    thread: &ThreadId,
    run: &RunId,
    id: &RequestId,
    title: &str,
    body: TurnItemBody,
) -> TurnItem {
    let now = crate::util::now_rfc3339();
    TurnItem {
        id: ItemId::new(id.to_string()),
        thread_id: thread.clone(),
        run_id: Some(run.clone()),
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 0,
        status: TurnItemStatus::Waiting,
        title: Some(title.to_owned()),
        started_at: Some(now.clone()),
        completed_at: None,
        updated_at: now,
        body,
    }
}

/// The background model, when it may get the Google Workspace data that the server's words can bring from the server or
/// the thread.
fn completion_route(host: &Host, thread_id: &str, server: &str) -> Option<ModelSelection> {
    text_generation_route(host.provider_registry(), host.settings_store())
        .filter(|model| host.may_review_call(&ThreadId::from(thread_id), server, model))
}

impl HostThreadPrompts {
    fn host(&self) -> Option<Host> {
        self.host.upgrade().map(|inner| Host { inner })
    }

    /// Opens a card in the thread's active run and waits for its end.
    async fn ask(
        &self,
        thread_id: &str,
        server: &str,
        kind: RequestKind,
        (summary, context): (&str, &str),
        body: impl FnOnce(&RequestId) -> TurnItemBody,
    ) -> PromptAnswer {
        let Some(host) = self.host() else {
            return PromptAnswer::Cancelled;
        };
        let thread = ThreadId::from(thread_id);
        let id = RequestId::new(crate::util::new_id(MCP_PROMPT_PREFIX.trim_end_matches('_')));
        let mut cards = host.subscribe_card_updates();
        // A run that is ending takes the fence before it writes its last lines, so no card opens after them.
        let fenced = host.fence_lock(&thread).lock_owned().await;
        let live = host
            .runtime_of(&thread)
            .filter(|rt| !rt.stopping && rt.fenced.is_none() && !host.is_shutting_down());
        let Some(run) = live.and_then(|rt| rt.active_run) else {
            return PromptAnswer::Cancelled;
        };
        let refusal = (thread.clone(), server.to_owned(), run.clone());
        if locked(&self.declined).contains(&refusal) {
            return PromptAnswer::Declined;
        }
        let item = waiting_item(&thread, &run, &id, summary, body(&id));
        let request = RequestOpened {
            run_id: Some(run),
            item: Some(Box::new(item)),
            ..opened(&id, kind.clone(), summary, context)
        };
        if let Err(err) = host.append(&thread, vec![LogEvent::RequestOpened(request)]) {
            tracing::warn!(%err, "an MCP server's request could not be shown");
            return PromptAnswer::Cancelled;
        }
        drop(fenced);
        let _close = CloseOnDrop {
            host: &host,
            thread: &thread,
            id: &id,
        };
        while is_open(&host, &thread, &id) {
            loop {
                match cards.recv().await {
                    Ok(CardUpdate::Changed(card) | CardUpdate::Refreshed(card))
                        if card.id != thread => {}
                    Ok(_) | Err(RecvError::Lagged(_)) => break,
                    Err(RecvError::Closed) => return PromptAnswer::Cancelled,
                }
            }
        }
        let Ok(lines) = host.whole_log(&thread).await else {
            return PromptAnswer::Cancelled;
        };
        let end = lines.into_iter().rev().find_map(|line| match line.event {
            LogEvent::RequestResolved(r) if r.request_id == id => Some(r),
            _ => None,
        });
        match end.map(|r| (r.outcome, r.answers)) {
            // Only what was offered counts: these cards have no session or standing approval.
            Some((RequestOutcome::Accept, _)) if kind == RequestKind::Approval => {
                PromptAnswer::Accepted(Map::new())
            }
            Some((RequestOutcome::Answered, Some(answers))) if kind == RequestKind::Question => {
                PromptAnswer::Accepted(answers)
            }
            Some((RequestOutcome::Decline, _)) => {
                let mut declined = locked(&self.declined);
                // The runs before this one are over.
                declined.retain(|(t, _, run)| t != &refusal.0 || run == &refusal.2);
                declined.insert(refusal);
                PromptAnswer::Declined
            }
            _ => PromptAnswer::Cancelled,
        }
    }

    /// Closes the sign-in cards that gone names, and forgets them.
    fn end_sign_ins(
        &self,
        gone: impl Fn(&SignInKey, &SignInCard) -> bool,
        outcome: RequestOutcome,
        text: &str,
    ) {
        let Some(host) = self.host() else { return };
        let ended: Vec<(ThreadId, RequestId)> = locked(&self.sign_ins)
            .last
            .extract_if(|key, card| gone(key, card))
            .map(|((thread, _), card)| (thread, card.request_id))
            .collect();
        for (thread, id) in ended {
            close(&host, &thread, &id, outcome.clone(), text);
        }
    }
}

#[async_trait]
impl McpThreadPrompts for HostThreadPrompts {
    fn reach(&self, thread_id: &str) -> PromptReach {
        match self.policy.check_thread(&ThreadId::from(thread_id)) {
            InteractiveUiEligibility::Allowed => PromptReach::Ready,
            InteractiveUiEligibility::Headless => PromptReach::Away,
            _ => PromptReach::Never,
        }
    }

    fn can_complete(&self, thread_id: &str, server: &str) -> bool {
        self.host().is_some_and(|host| {
            let providers = host.provider_registry();
            completion_route(&host, thread_id, server)
                .and_then(|to| providers.factory_for_start(to.instance_id.as_str()).ok())
                .and_then(|(factory, target, _)| factory.text_completion_isolation(&target))
                .is_some_and(|isolation| isolation.is_tool_free())
        })
    }

    async fn ask_form(&self, prompt: FormPrompt) -> PromptAnswer {
        let summary = format!("'{}' asks for your input", prompt.server);
        let texts = (summary.as_str(), prompt.message.as_str());
        let questions = prompt.questions;
        self.ask(
            &prompt.thread_id,
            &prompt.server,
            RequestKind::Question,
            texts,
            |id| {
                TurnItemBody::UserInputRequest {
                    // The server is gone after a restart, so an answer would only reach the agent.
                    restart_message_eligible: Some(false),
                    request_id: id.clone(),
                    questions,
                }
            },
        )
        .await
    }

    async fn ask_approval(&self, prompt: ApprovalPrompt) -> PromptAnswer {
        let texts = (prompt.title.as_str(), prompt.detail.as_str());
        let option = |decision, label: &str| ApprovalOption {
            decision,
            label: label.to_owned(),
            warning: None,
        };
        self.ask(
            &prompt.thread_id,
            &prompt.server,
            RequestKind::Approval,
            texts,
            |id| TurnItemBody::ApprovalRequest {
                exact: false,
                request_id: id.clone(),
                request_kind: ProviderRequestKind::Permission,
                prompt: Some(prompt.title.clone()),
                reason: Some(prompt.detail.clone()),
                options: Some(vec![
                    option(ApprovalDecision::Accept, "Approve"),
                    option(ApprovalDecision::Decline, "Decline"),
                ]),
            },
        )
        .await
    }

    async fn complete(
        &self,
        thread_id: &str,
        server: &str,
        prompt: String,
        limit: Duration,
    ) -> Option<Completion> {
        let host = self.host()?;
        let providers = host.provider_registry();
        let route = completion_route(&host, thread_id, server)?;
        let (factory, target, _) = providers
            .factory_for_start(route.instance_id.as_str())
            .ok()?;
        if !factory
            .text_completion_isolation(&target)
            .is_some_and(|isolation| isolation.is_tool_free())
        {
            return None;
        }
        let cwd = host.options().data_dir.join(COMPLETION_DIR);
        std::fs::create_dir_all(&cwd).ok()?;
        let request = TextGenerationRequest {
            thread_id: None,
            model: route.model.clone(),
            reasoning_effort: None,
            prompt,
            output_schema: json!({
                "type": "object",
                "properties": {"text": {"type": "string"}},
                "required": ["text"],
                "additionalProperties": false
            }),
            cwd,
            timeout: limit,
        };
        // The driver checks the launch it is about to make again, and refuses one with tools.
        let answer = factory.generate_text_isolated(&target, request).await;
        let answer = answer
            .inspect_err(|_| tracing::warn!("the model call for an MCP server failed"))
            .ok()?;
        Some(Completion {
            text: answer.get("text").and_then(Value::as_str)?.to_owned(),
            model: route.model,
        })
    }

    fn sign_in_needed(&self, need: SignInNeed) {
        let Some(host) = self.host() else { return };
        let thread = ThreadId::from(need.thread_id.as_str());
        if host
            .store()
            .card(&thread)
            .is_none_or(|c| c.archived_at.is_some())
        {
            return;
        }
        // People outside GOAT read such a thread. The agent is still told where to sign in.
        if self.policy.check_thread(&thread) == InteractiveUiEligibility::RestrictedOrExternal {
            return;
        }
        let run_id = host.runtime_of(&thread).and_then(|rt| rt.active_run);
        let record = oauth_storage_key(&need.server, need.account_id.as_deref());
        let key = (thread.clone(), record);
        let mut cards = locked(&self.sign_ins);
        // A dismissal holds for its run, and the runs before this one are over.
        cards
            .dismissed
            .retain(|((t, _), run, _)| *t != thread || *run == run_id);
        if let Some(card) = cards.last.remove(&key) {
            if !is_open(&host, &thread, &card.request_id) {
                if card.run_id == run_id {
                    let dismissal = (key.clone(), card.run_id, card.missing_scope);
                    cards.dismissed.insert(dismissal);
                }
            } else if !card.missing_scope || need.missing_scope {
                // A new sign-in also asks for the permissions that are missing.
                cards.last.insert(key, card);
                return;
            } else {
                let text = "This sign-in ended.";
                let id = &card.request_id;
                close(&host, &thread, id, RequestOutcome::Withdrawn, text);
            }
        }
        let asked = (key.clone(), run_id.clone(), need.missing_scope);
        if cards.dismissed.contains(&asked) {
            return;
        }
        let id = RequestId::new(crate::util::new_id("mcpauth"));
        let Some(request) = sign_in_request(&id, &need) else {
            return;
        };
        if let Err(err) = host.append(&thread, vec![LogEvent::RequestOpened(request)]) {
            tracing::warn!(%err, "the sign-in card of an MCP server could not be shown");
            return;
        }
        let card = SignInCard {
            request_id: id.clone(),
            server: need.server,
            run_id,
            missing_scope: need.missing_scope,
        };
        cards.last.insert(key.clone(), card);
        drop(cards);
        // The scopes a server asked for are kept only so long. A sign-in after that would not ask for them.
        if need.missing_scope
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let (host, sign_ins) = (Arc::downgrade(&host.inner), Arc::downgrade(&self.sign_ins));
            runtime.spawn(async move {
                tokio::time::sleep(Duration::from_millis(CHALLENGE_TTL_MS as u64)).await;
                let (Some(inner), Some(cards)) = (host.upgrade(), sign_ins.upgrade()) else {
                    return;
                };
                let (host, mut cards) = (Host { inner }, locked(&cards));
                // The next call that needs them asks again. One the person dismissed stays known as that.
                if is_open(&host, &key.0, &id) {
                    if cards.last.get(&key).is_some_and(|c| c.request_id == id) {
                        cards.last.remove(&key);
                    }
                    let text = "This request for more access expired.";
                    close(&host, &key.0, &id, RequestOutcome::Withdrawn, text);
                }
            });
        }
    }

    fn signed_in(&self, server: &str, account_id: Option<&str>) {
        let record = oauth_storage_key(server, account_id);
        locked(&self.sign_ins)
            .dismissed
            .retain(|((_, key), _, _)| *key != record);
        let done = |(_, key): &SignInKey, _: &SignInCard| *key == record;
        self.end_sign_ins(done, RequestOutcome::Accept, "Signed in.");
    }
}

/// The value-free card for one sign-in. The server's name comes from the host's settings.
fn sign_in_request(id: &RequestId, need: &SignInNeed) -> Option<RequestOpened> {
    let server = &need.server;
    let (title, why) = if need.missing_scope {
        (
            format!("Allow more access for {server}"),
            format!(
                "The MCP server '{server}' needs more permissions for a tool the agent called. Sign in again to allow them, then ask the agent to go on."
            ),
        )
    } else {
        (
            format!("Sign in to {server} again"),
            format!(
                "The MCP server '{server}' no longer accepts your sign-in, so the agent's call did not go through. Sign in, then ask the agent to go on."
            ),
        )
    };
    let account_id = match &need.account_id {
        Some(account) => Some(HandoffTargetId::parse(account).ok()?),
        None => None,
    };
    Some(RequestOpened {
        handoff: Some(RequestHandoff {
            target: HandoffTarget::Known(HandoffTargetKnown::McpSignIn {
                server: HandoffTargetId::parse(server).ok()?,
                account_id,
                more_access: need.missing_scope,
            }),
            title: HandoffTitle::parse(&title).ok()?,
            location: HandoffLocation::parse("GOAT Settings > Skills & MCP").ok()?,
            need: None,
        }),
        ..opened(id, RequestKind::Handoff, &title, &why)
    })
}

fn is_sign_in_card(request: &RequestOpened) -> bool {
    matches!(
        request.handoff.as_ref().map(|h| &h.target),
        Some(HandoffTarget::Known(HandoffTargetKnown::McpSignIn { .. }))
    )
}

/// Withdraws the sign-in cards of an earlier host process, then those whose server is taken away.
async fn keep_sign_ins(prompts: Arc<HostThreadPrompts>, broker: Weak<McpOAuthBroker>) {
    let Some(host) = prompts.host() else { return };
    let mut settings = host.settings_store().watch();
    for card in host.store().cards_where(&mut |c| c.needs_you.is_some()) {
        let open = host.store().fold(&card.id).map(|f| f.open_requests);
        for request in open.into_iter().flatten().filter(is_sign_in_card) {
            let ours = locked(&prompts.sign_ins)
                .last
                .values()
                .any(|c| c.request_id == request.request_id);
            if !ours {
                let text = "GOAT restarted. The next call that needs this sign-in asks again.";
                close(
                    &host,
                    &card.id,
                    &request.request_id,
                    RequestOutcome::Withdrawn,
                    text,
                );
            }
        }
    }
    drop(host);
    while settings.changed().await.is_ok() {
        let Some(broker) = broker.upgrade() else {
            return;
        };
        prompts.end_sign_ins(
            |_, card| !broker.takes_sign_in(&card.server),
            RequestOutcome::Withdrawn,
            "The MCP server changed in Settings.",
        );
    }
}

#[cfg(test)]
#[path = "mcp_thread_prompts_tests.rs"]
mod tests;
