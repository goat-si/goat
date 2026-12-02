use goat2_contracts::limits::BLOB_THRESHOLD_BYTES;
use goat2_contracts::{
    BotId, ChatAttachment, ChildStarted, EngineConfig, FollowUpMode, InputSource, ItemId, LogEvent,
    ModelSelection, ParentRef, RuntimeMode, ThreadCard, ThreadChanged, ThreadCreated, ThreadId,
    ThreadKind,
};
use tokio::sync::oneshot;

use crate::api::{Command, CommandError, CommandReply, CommandValue, Reason, command_error};
use crate::core::Host;
use crate::core::actor::{InputAck, Msg, NewInput, QueueEdit, Refusal};
use crate::providers::ProviderInstance;
use crate::store::StoreError;
use crate::thread_actions::OrganizeOp;
use crate::util::new_id;

use super::attachments::{resolve_attachments_in_place, settle_binding, store_error};
use super::dedupe::{Executed, Refused};

pub(in crate::core) fn admit_child(
    host: &Host,
    parent: ThreadId,
    request_id: &str,
) -> Result<(ParentRef, ThreadCard, crate::core::ChildReservation), Box<Refused>> {
    let card = host.inner.store.card(&parent).ok_or_else(|| {
        Box::new(Refused::from(command_error(
            Reason::ThreadNotFound,
            "parent not found",
        )))
    })?;
    if card.kind == ThreadKind::Worker {
        return Err(Box::new(Refused::from(command_error(
            Reason::NotAllowed,
            "a worker cannot have children (depth 1)",
        ))));
    }
    let reservation = host.reserve_child(&parent).ok_or_else(|| {
        Box::new(Refused::passing(
            Reason::ChildBudget,
            host.child_budget_message(),
        ))
    })?;
    Ok((
        ParentRef {
            thread_id: parent,
            by_item_id: ItemId::new(format!("ui:{request_id}")),
        },
        card,
        reservation,
    ))
}

pub(in crate::core) fn record_child_started(
    host: &Host,
    parent: &ParentRef,
    child: &ThreadId,
    task: String,
) -> Result<(), Box<CommandError>> {
    host.append(
        &parent.thread_id,
        vec![LogEvent::ChildStarted(ChildStarted {
            child_thread_id: child.clone(),
            task,
            by_item_id: parent.by_item_id.clone(),
        })],
    )
    .map_err(|error| Box::new(store_error(error)))?;
    Ok(())
}

/// Ask an actor and wait for its answer.
pub(crate) async fn ask<T>(
    host: &Host,
    id: &ThreadId,
    make: impl FnOnce(oneshot::Sender<Result<T, Refusal>>) -> Msg,
) -> Result<T, Refusal> {
    let (tx, rx) = oneshot::channel();
    if !host.send(id, make(tx)) {
        return Err(Refusal::new(
            Reason::ThreadNotFound,
            format!("thread {id} not found"),
        ));
    }
    rx.await
        .unwrap_or_else(|_| Err(Refusal::new(Reason::Internal, "the thread's actor stopped")))
}

/// Settings for a new thread.
pub(crate) struct NewThread {
    pub kind: ThreadKind,
    pub title: String,
    pub bot_id: Option<BotId>,
    pub parent: Option<ParentRef>,
    pub launched_by: Option<goat2_contracts::LaunchLineage>,
    pub side_chat_of: Option<ThreadId>,
    pub engine: EngineConfig,
    /// The project the thread belongs to (C5-22 `start_thread` projectId).
    pub project_id: Option<goat2_contracts::ProjectId>,
}

/// Create a thread; `id` = a derived id (idempotency key) or a new random one.
pub(crate) fn create_thread(
    host: &Host,
    id: Option<ThreadId>,
    t: NewThread,
) -> Result<ThreadCard, StoreError> {
    let id = id.unwrap_or_else(|| ThreadId::new(new_id("thr")));
    let follow_up_mode = match &t.kind {
        ThreadKind::Bot | ThreadKind::Unknown(_) => FollowUpMode::Followup,
        ThreadKind::Worker | ThreadKind::User => FollowUpMode::Steer,
    };
    let appended = host.create(
        &id,
        ThreadCreated {
            kind: t.kind,
            title: t.title,
            project_id: t.project_id,
            bot_id: t.bot_id,
            parent: t.parent,
            launched_by: t.launched_by,
            side_chat_of: t.side_chat_of,
            forked_from: None,
            engine_ref: None,
            workspace: None,
            client_request_id: None,
            request_hash: None,
            engine: t.engine,
            follow_up_mode,
        },
    )?;
    Ok(appended.card)
}

/// v1 `DEFAULT_RUNTIME_MODE` (`packages/contracts/src/providerPolicy.ts:32`).
pub(crate) const DEFAULT_RUNTIME_MODE: RuntimeMode = RuntimeMode::FullAccess;

/// The runtime mode a new thread starts with (owner decision 2026-11-29, docs/DECISIONS.md):
/// the mode the start names, else the parent's when there is one (a child never starts above a
/// parent a person lowered), else full-access. A parent mode this build does not know counts as
/// approval-required, never as more.
pub(crate) fn start_runtime_mode(
    chosen: Option<RuntimeMode>,
    parent: Option<&RuntimeMode>,
) -> RuntimeMode {
    match (chosen, parent) {
        (Some(mode), _) => mode,
        (None, Some(RuntimeMode::Unknown(_))) => RuntimeMode::ApprovalRequired,
        (None, Some(parent)) => parent.clone(),
        (None, None) => DEFAULT_RUNTIME_MODE,
    }
}
/// v1 `DEFAULT_MODEL` for Codex (`packages/contracts/src/model.ts:126,143`).
pub(crate) const DEFAULT_CODEX_MODEL: &str = "gpt-6-astra";

pub(crate) fn engine_config(
    selection: &ModelSelection,
    runtime_mode: RuntimeMode,
    cwd: String,
) -> EngineConfig {
    EngineConfig {
        provider_instance_id: selection.instance_id.clone(),
        model_selection: selection.clone(),
        runtime_mode,
        cwd,
    }
}

pub(super) fn first_line_title(text: &str) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("New thread")
        .trim();
    goat2_contracts::text::clamp_chars(line, 80)
}
/// Run one command with the dedupe rule.
#[derive(Debug, Clone)]
pub(crate) struct CallerRun {
    pub thread_id: ThreadId,
    pub run_id: goat2_contracts::RunId,
    pub process_generation: u64,
}

impl CallerRun {
    /// Whether the thread's published runtime still names this run as live: its active run, the
    /// same process generation, not stopping, not fenced. The actor's `caller_live` check for a
    /// caller on another thread, and the pre-check of [send_with_attachments]; for its own
    /// thread's caller the actor also checks its phase and its own fence flag.
    pub(in crate::core) fn published_live(&self, runtime: Option<&crate::core::Runtime>) -> bool {
        runtime.is_some_and(|rt| {
            rt.active_run.as_ref() == Some(&self.run_id)
                && rt.process_generation == self.process_generation
                && !rt.stopping
                && rt.fenced.is_none()
        })
    }
}
pub(super) async fn send_input(host: &Host, thread_id: &ThreadId, input: NewInput) -> Executed {
    if input.text.len() > BLOB_THRESHOLD_BYTES {
        return Err(command_error(Reason::PayloadTooLarge, "message is larger than 64 KB").into());
    }
    let InputAck { input_id, run_id } = ask(host, thread_id, |tx| Msg::Input(input, tx)).await?;
    Ok(CommandValue {
        thread_id: Some(thread_id.clone()),
        input_id: Some(input_id),
        run_id,
        ..Default::default()
    })
}

/// send_input's attachments and input, shared by a person's send_input and MCP
/// `thread.send_attachments`. C5-36: every attachment is a finished upload of this thread, sent as
/// the host recorded it, and is recorded as sent before the input line is written, so the upload
/// sweep never removes a blob a log line names. With `caller_run` (an agent run sending to its own
/// thread) the input is the system's, and the thread's actor admits it only while that run is
/// still its running run: the MCP caller cannot hold its run fence across this send, because that
/// actor takes the fence to end the run (MB-FENCE).
pub(super) async fn send_with_attachments(
    host: &Host,
    thread_id: ThreadId,
    text: String,
    mode: goat2_contracts::InputMode,
    attachments: Vec<ChatAttachment>,
    client_request_id: String,
    caller_run: Option<CallerRun>,
) -> Executed {
    // Before anything is marked sent: refuse writes onto an archived bot's session thread.
    if crate::bot::registry::bot_of_thread(host, &thread_id)
        .is_some_and(|b| b.archived_at.is_some())
    {
        return Err(command_error(
            Reason::NotAllowed,
            "this bot is archived; restore it before sending messages",
        )
        .into());
    }
    // Before anything is marked sent: a run that already ended, was stopped, fenced or belongs to
    // an earlier engine process writes nothing (the actor's check below is the one that holds;
    // this one keeps such a run from marking uploads sent at all). The same published-runtime
    // test as the actor's check for a caller on another thread (CallerRun::published_live).
    if let Some(caller) = &caller_run
        && !caller.published_live(host.runtime_of(&caller.thread_id).as_ref())
    {
        return Err(Refused::passing(
            Reason::NoActiveRun,
            "the calling run is no longer active, so nothing was written",
        ));
    }
    // send_input's own size check, before anything is marked sent.
    if text.len() > BLOB_THRESHOLD_BYTES {
        return Err(command_error(Reason::PayloadTooLarge, "message is larger than 64 KB").into());
    }
    let mut attachments = attachments;
    let mut bound = (Vec::new(), 0);
    let mut marked = (Vec::new(), 0);
    if let Some(refused) = resolve_attachments_in_place(
        host,
        &thread_id,
        &mut attachments,
        &mut bound,
        &mut marked,
        &client_request_id,
    ) {
        return Err(*refused);
    }
    let key = (!bound.0.is_empty()).then(|| client_request_id.clone());
    let mark_key = (!marked.0.is_empty()).then(|| client_request_id.clone());
    let (from, created_by, sender_thread_id, creation_source) = match &caller_run {
        Some(cr) => (
            InputSource::System,
            Some(goat2_contracts::Actor::Agent),
            Some(cr.thread_id.clone()),
            Some(goat2_contracts::CreationSource::Mcp),
        ),
        None => (InputSource::User, None, None, None),
    };
    let reply = send_input(
        host,
        &thread_id,
        NewInput {
            caller_run,
            from,
            created_by,
            sender_thread_id,
            creation_source,
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text,
            attachments,
            mode: Some(mode),
            client_request_id,
        },
    )
    .await;
    // Drafts this input bound are settled with it (C5-36 review r1 P1 on f4a969b03e).
    if let Some(key) = key {
        settle_binding(host, &thread_id, &bound, &key, reply.is_ok());
    }
    // Own uploads this call marked sent are pending again when the input was refused before its
    // line was written: only a passing refusal proves that ([Refused::passing]; the caller check,
    // the terminal UI hold). Any other refusal (unknown outcome, a failed or fenced write) keeps
    // them marked, as does a mark another input shares (AttachmentUploads::undo_sent).
    if let (Some(key), Err(refused)) = (mark_key, &reply)
        && refused.passing
    {
        host.inner
            .uploads
            .undo_sent(&thread_id, &marked.0, &key, marked.1);
    }
    reply
}

/// A send_input frame from an agent run to its own thread ([send_with_attachments]). Its own frame,
/// boxed by the caller, as the execute parts are.
#[inline(never)]
pub(super) async fn execute_send_for(
    host: &Host,
    frame: Command,
    caller_run: CallerRun,
) -> Executed {
    let Command::SendInput {
        client_request_id,
        thread_id,
        text,
        mode,
        attachments,
        workspace_strategy,
        ..
    } = frame
    else {
        unreachable!("only send_input reaches here")
    };
    if workspace_strategy.is_some() || thread_id != caller_run.thread_id {
        return Err(command_error(
            Reason::NotAvailable,
            "an agent sends attachments only to its own thread",
        )
        .into());
    }
    send_with_attachments(
        host,
        thread_id,
        text,
        mode,
        attachments.unwrap_or_default(),
        client_request_id,
        Some(caller_run),
    )
    .await
}
pub(super) fn thread_value(id: &ThreadId) -> CommandValue {
    CommandValue {
        thread_id: Some(id.clone()),
        ..Default::default()
    }
}
/// A thread action through the thread's actor; the reply names the thread.
// CommandError passes clippy's 128-byte limit once serde_json/preserve_order is unified (see
// [change]).
#[allow(clippy::result_large_err)]
pub(super) async fn organize(host: &Host, thread_id: &ThreadId, op: OrganizeOp) -> Executed {
    host.organize(thread_id, op).await?;
    Ok(thread_value(thread_id))
}

/// A `thread.changed` decided on the thread's current card and committed only on that card;
/// decided again on a newer one. `Ok(None)` from `decide` = nothing to write; `Err(message)` refuses
/// (`not_allowed`).
// CommandError passes clippy's 128-byte limit once serde_json/preserve_order is unified (see
// [change]).
#[allow(clippy::result_large_err)]
pub(super) fn change_on_card(
    host: &Host,
    thread_id: &ThreadId,
    decide: impl Fn(&ThreadCard) -> Result<Option<ThreadChanged>, String>,
) -> CommandReply {
    if host.inner.store.card(thread_id).is_none() {
        return Err(command_error(Reason::ThreadNotFound, "thread not found"));
    }
    // Decided and appended as one step with the card read (no other write lands between).
    let mut refused = None;
    host.append_decided(thread_id, |card| match decide(card) {
        Ok(Some(changed)) => vec![LogEvent::ThreadChanged(Box::new(changed))],
        Ok(None) => Vec::new(),
        Err(refusal) => {
            refused = Some(refusal);
            Vec::new()
        }
    })
    .map_err(store_error)?;
    match refused {
        Some(refusal) => Err(command_error(Reason::NotAllowed, refusal)),
        None => Ok(thread_value(thread_id)),
    }
}

// CommandError passes clippy's 128-byte limit once serde_json/preserve_order is unified into the
// workspace (agent-client-protocol enables it); the reply type is the contract's, kept as is.
#[allow(clippy::result_large_err)]
pub(super) fn change(host: &Host, thread_id: &ThreadId, changed: ThreadChanged) -> CommandReply {
    if host.inner.store.card(thread_id).is_none() {
        return Err(command_error(Reason::ThreadNotFound, "thread not found"));
    }
    host.append(thread_id, vec![LogEvent::ThreadChanged(Box::new(changed))])
        .map_err(store_error)?;
    Ok(thread_value(thread_id))
}

/// G16 (v1 ChatView.logic.ts:959, ProviderSessionTransitionPolicy.ts @ 916b5ccc1b2): true when
/// `selection` moves this started thread to another provider instance through a context handoff,
/// allowed when this host delivers handoffs ([crate::core::HostOptions::provider_handoff]) and both
/// drivers report `supportsProviderSwitchingViaHandoff`. False otherwise, and [provider_change]
/// answers (G9's refusal for a started thread).
///
/// Gap against v1, recorded in PROVENANCE: v1's continuation key is per shared home
/// (CodexHomeLayout.ts:61/70 `codex:home:<path>`, Claude likewise), so two instances sharing a
/// home get `restart_and_resume` and keep the native session. Here every cross-instance move is
/// a summary handoff.
///
/// "Started" is the store's rule for both `thread.changed` and `provider.switched` (lane A,
/// 0c0e297e55a): an input, a run or an engine ref, so a native fork moves before its first input.
#[allow(clippy::result_large_err)]
pub(crate) fn provider_switch(
    host: &Host,
    thread_id: &ThreadId,
    selection: &goat2_contracts::ModelSelection,
) -> Result<bool, goat2_contracts::CommandError> {
    if !host.inner.opts.provider_handoff {
        return Ok(false);
    }
    let Some(card) = host.inner.store.card(thread_id) else {
        return Err(command_error(Reason::ThreadNotFound, "thread not found"));
    };
    let current = card.engine.provider_instance_id.to_string();
    let wanted = selection.instance_id.to_string();
    if wanted == current || !thread_started(host, &card) {
        return Ok(false);
    }
    let providers = &host.inner.providers;
    let Some(target) = providers.instance(&wanted) else {
        return Ok(false);
    };
    let handoff = |id: &str| {
        providers
            .capabilities_of(id)
            .is_some_and(|c| c.sessions.supports_provider_switching_via_handoff)
    };
    if !handoff(&current) || !handoff(&wanted) {
        return Ok(false);
    }
    if !target.enabled {
        return Err(command_error(
            Reason::InvalidRequest,
            format!("provider {wanted} is turned off in settings"),
        ));
    }
    // The move takes the model with it: one only another driver lists would run under the
    // wrong driver there (as for a move before the first input).
    if let Some(other) = providers.model_elsewhere(&wanted, &selection.model) {
        let (to, theirs) = provider_names(host, &wanted, &other);
        return Err(command_error(
            Reason::InvalidRequest,
            format!(
                "{} is a {theirs} model; pick a {to} model.",
                selection.model
            ),
        ));
    }
    Ok(true)
}

/// The store's condition for a started thread (lane C, goat2_contracts_g9): an engine session
/// recorded, or an input or a run.
pub(crate) fn thread_started(host: &Host, card: &goat2_contracts::ThreadCard) -> bool {
    card.engine_ref.is_some()
        || host
            .inner
            .store
            .fold(&card.id)
            .as_ref()
            .is_none_or(|f| f.counters.inputs > 0 || f.counters.runs > 0)
}

/// Gap G9 (owner decision following v1 deriveLockedProvider, ChatView.logic.ts:910
/// @916b5ccc1b2): a model on another provider instance moves the thread to that instance only
/// before the thread's first input (the store refuses it later too); a started thread keeps its
/// provider and the change is refused, since its engine starts through
/// card.engine.providerInstanceId and would run the new model's name on the old driver.
/// Same-instance model and effort changes stay allowed. Ok(Some(instance)) = write the move.
#[allow(clippy::result_large_err)]
pub(crate) fn provider_change(
    host: &Host,
    thread_id: &ThreadId,
    selection: &goat2_contracts::ModelSelection,
) -> Result<Option<goat2_contracts::ProviderInstanceId>, goat2_contracts::CommandError> {
    let Some(card) = host.inner.store.card(thread_id) else {
        return Err(command_error(Reason::ThreadNotFound, "thread not found"));
    };
    let current = card.engine.provider_instance_id.to_string();
    let wanted = selection.instance_id.to_string();
    if wanted == current {
        // G9c: a model another provider lists and this instance does not would run under the
        // wrong driver too; ids nobody lists (custom models) stay allowed.
        if let Some(other) = host
            .inner
            .providers
            .model_elsewhere(&current, &selection.model)
        {
            let (thing, replacement) = if card.kind == goat2_contracts::ThreadKind::Bot {
                ("bot", "Create a new bot")
            } else {
                ("thread", "Start a new thread")
            };
            let (own, theirs) = provider_names(host, &current, &other);
            return Err(command_error(
                Reason::InvalidRequest,
                format!("This {thing} runs on {own}. {replacement} to use {theirs}."),
            ));
        }
        return Ok(None);
    }
    let to_instance = host.inner.providers.instance(&wanted);
    if !thread_started(host, &card) {
        return match &to_instance {
            None => Err(command_error(
                Reason::InvalidRequest,
                format!("No provider instance {wanted}."),
            )),
            // The same refusal its first start would give (Providers::start_target).
            Some(instance) if !instance.enabled => Err(command_error(
                Reason::InvalidRequest,
                format!("provider {wanted} is turned off in settings"),
            )),
            Some(_) => {
                // A move takes the model with it: one only another driver lists would run under
                // the wrong driver there too (custom ids stay allowed, as for same-instance
                // changes above).
                if let Some(other) = host
                    .inner
                    .providers
                    .model_elsewhere(&wanted, &selection.model)
                {
                    let (to, theirs) = provider_names(host, &wanted, &other);
                    return Err(command_error(
                        Reason::InvalidRequest,
                        format!(
                            "{} is a {theirs} model; pick a {to} model.",
                            selection.model
                        ),
                    ));
                }
                Ok(Some(selection.instance_id.clone()))
            }
        };
    }
    let (thing, replacement) = if card.kind == goat2_contracts::ThreadKind::Bot {
        ("bot", "Create a new bot")
    } else {
        ("thread", "Start a new thread")
    };
    let (own, theirs) = provider_names(host, &current, &wanted);
    let message = format!("This {thing} runs on {own}. {replacement} to use {theirs}.");
    Err(command_error(Reason::InvalidRequest, message))
}

/// How the provider lock names two instances: by driver ("Codex", "Claude") when the drivers
/// differ; two instances of one driver by the name given in Settings > Providers ("Codex
/// (Account 2)"), else by id, the driver's default instance (id = driver) as just "Codex".
pub(crate) fn provider_names(host: &Host, own: &str, other: &str) -> (String, String) {
    let instance = |id: &str| host.inner.providers.instance(id);
    let (own_i, other_i) = (instance(own), instance(other));
    let driver = |i: &Option<ProviderInstance>, id: &str| {
        i.as_ref()
            .map_or_else(|| id.to_owned(), |i| i.driver.clone())
    };
    let (own_d, other_d) = (driver(&own_i, own), driver(&other_i, other));
    if own_d != other_d {
        return (
            driver_display_name(&own_d).to_owned(),
            driver_display_name(&other_d).to_owned(),
        );
    }
    let label = |i: &Option<ProviderInstance>, id: &str, d: &str| {
        let shown = driver_display_name(d);
        match i.as_ref().and_then(|i| i.display_name.as_deref()) {
            Some(name) => format!("{shown} ({name})"),
            None if id == d => shown.to_owned(),
            None => format!("{shown} ({id})"),
        }
    };
    (label(&own_i, own, &own_d), label(&other_i, other, &other_d))
}

/// v1 PROVIDER_DISPLAY_NAMES (packages/contracts/src/model.ts:196 @916b5ccc1b2); other kinds
/// show as their slug.
pub(crate) fn driver_display_name(driver: &str) -> &str {
    match driver {
        "antigravity" => "Antigravity",
        "codex" => "Codex",
        "claudeAgent" => "Claude",
        "cursor" => "Cursor",
        "grok" => "Grok",
        "fx" => "fx",
        "muse" => "Muse Code",
        "acpRegistry" => "ACP Registry",
        "pi" => "Pi",
        "opencode" => "OpenCode",
        other => other,
    }
}

fn spawn_close_thread_terminals(host: &Host, thread_ids: Vec<ThreadId>) {
    if thread_ids.is_empty() {
        return;
    }
    let terminals = host.inner.terminals.clone();
    let cleanup = tokio::spawn(async move {
        for tid in thread_ids {
            if let Err(err) = terminals.close_thread(tid.as_str()).await {
                tracing::warn!(
                    thread_id = %tid,
                    error = %err,
                    "failed to close thread terminals after archive"
                );
            }
        }
    });
    host.track(&cleanup);
}

#[allow(clippy::result_large_err)]
pub(crate) fn archive_thread(host: &Host, thread_id: &ThreadId, archived: bool) -> CommandReply {
    if !archived
        && crate::bot::registry::bot_of_thread(host, thread_id)
            .is_some_and(|b| b.archived_at.is_some())
    {
        return Err(command_error(
            Reason::NotAllowed,
            "restore the bot before unarchiving its session thread",
        ));
    }
    let store = &host.inner.store;
    let card = store
        .card(thread_id)
        .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
    let set_archived = |id: &ThreadId, at: Option<String>| {
        change(
            host,
            id,
            ThreadChanged {
                archived_at: Some(at),
                ..Default::default()
            },
        )
    };
    if card.side_chat_of.is_some() {
        let reply = set_archived(thread_id, archived.then(crate::util::now_rfc3339))?;
        if archived {
            spawn_close_thread_terminals(host, vec![thread_id.clone()]);
        }
        return Ok(reply);
    }
    if card.archived_at.is_some() == archived {
        return Ok(thread_value(thread_id));
    }
    let sides = store
        .cards()
        .into_iter()
        .filter(|side| side.side_chat_of.as_ref() == Some(thread_id));
    if archived {
        // A direct side-chat archive uses milliseconds, so it cannot share this stamp.
        // Side chats go first: if a write fails, the parent stays open and a retry runs the whole
        // cascade again, restamping side chats an earlier failed attempt already archived.
        let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
        let mut to_close = Vec::new();
        for side in sides.filter(|side| side.archived_at.as_deref().is_none_or(cascade_stamp)) {
            set_archived(&side.id, Some(at.clone()))?;
            to_close.push(side.id);
        }
        let reply = set_archived(thread_id, Some(at))?;
        to_close.push(thread_id.clone());
        spawn_close_thread_terminals(host, to_close);
        Ok(reply)
    } else {
        // Release the cascade's side chats before clearing the timestamp needed to retry it.
        if let Some(at) = card.archived_at {
            for side in sides.filter(|side| side.archived_at.as_ref() == Some(&at)) {
                set_archived(&side.id, None)?;
            }
        }
        set_archived(thread_id, None)
    }
}

/// A parent cascade stamps nanoseconds; a direct archive (`now_rfc3339`) stamps milliseconds.
fn cascade_stamp(at: &str) -> bool {
    at.split_once('.')
        .is_some_and(|(_, fraction)| fraction.bytes().take_while(u8::is_ascii_digit).count() == 9)
}

pub(super) async fn queue(host: &Host, thread_id: &ThreadId, edit: QueueEdit) -> Executed {
    ask(host, thread_id, |tx| Msg::Queue(edit, tx)).await?;
    Ok(CommandValue {
        thread_id: Some(thread_id.clone()),
        ..Default::default()
    })
}
