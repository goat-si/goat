//! Thread creation: child admission, new threads, start runtime mode and engine config.

use super::*;
use goat2_host_ports::core::workspace_data::WorkspaceData as _;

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
        ParentRef::new(parent, ItemId::new(format!("ui:{request_id}"))),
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
pub async fn ask<T>(
    host: &Host,
    id: &ThreadId,
    make: impl FnOnce(oneshot::Sender<Result<T, Refusal>>) -> Msg,
) -> Result<T, Refusal> {
    ask_send(host, id, make, |_| {})?.await
}

/// [ask] for a caller that acts as soon as the actor answered: [ask] on a bot's thread returns only
/// after the Hub receipt, which waits for the whole turn. `answered` runs once, before that wait.
pub async fn ask_answered<T>(
    host: &Host,
    id: &ThreadId,
    make: impl FnOnce(oneshot::Sender<Result<T, Refusal>>) -> Msg,
    answered: impl FnOnce(&T),
) -> Result<T, Refusal> {
    ask_send(host, id, make, answered)?.await
}

const TOOL_RECEIPT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// [ask] in two steps: the message is in `id`'s mailbox when this returns, and the returned
/// future waits for the actor's answer. A caller that orders the send against something else
/// (under a lock) awaits the answer after letting go of it.
pub fn ask_send<T, F, A>(
    host: &Host,
    id: &ThreadId,
    make: F,
    answered: A,
) -> Result<impl std::future::Future<Output = Result<T, Refusal>> + use<T, F, A>, Refusal>
where
    F: FnOnce(oneshot::Sender<Result<T, Refusal>>) -> Msg,
    A: FnOnce(&T),
{
    let (tx, rx) = oneshot::channel();
    // The actor rechecks the MCP brain deadline at dequeue and before the effect.
    let deadline = goat2_host_ports::brain_deadline::call_brain_deadline();
    // A UI send acknowledges the actor's durable acceptance, not the end of its turn.
    let msg = make(tx);
    // MCP thread.send carries no caller run, only its host-set MCP source.
    let tool = matches!(&msg,
        Msg::Input(input, _) | Msg::TracedInput(input, ..)
        | Msg::InputWithCeiling(input, ..) | Msg::Wake(input, _)
        if input.caller_run.is_some()
            || input.creation_source == Some(goat2_contracts::CreationSource::Mcp));
    let bot = host.is_bot_conversation(id);
    let (msg, receipt) = if !matches!(msg, Msg::UiInput(..)) && bot {
        let (done, receipt) = oneshot::channel();
        let outer = crate::bot::runtime::BotWrite::current(host);
        (Msg::BotReceipt(done, outer, Box::new(msg)), Some(receipt))
    } else {
        (msg, None)
    };
    let msg = with_call_deadline(msg);
    if !host.enqueue_actor(id, msg) {
        return Err(Refusal::new(
            Reason::ThreadNotFound,
            format!("thread {id} not found"),
        ));
    }
    Ok(async move {
        let answer = rx.await.map_err(|_| match deadline {
            Some(d) if d.passed() => Refusal::new(Reason::BrainFenced, BRAIN_PERMIT_RAN_OUT),
            _ => Refusal::new(Reason::Internal, "the thread's actor stopped"),
        })??;
        answered(&answer);
        if let Some(receipt) = receipt {
            // The actor has accepted this input. Only another run waiting
            // on its tool needs a deadline for the retained Hub receipt.
            let result = if tool {
                tokio::time::timeout(TOOL_RECEIPT_TIMEOUT, receipt).await.map_err(|_| {
                    Refusal::new(Reason::UnknownOutcome,
                        "The thread accepted the message but the Hub has not confirmed it. Please read the thread before resending.")
                })?
            } else {
                receipt.await
            };
            result
                .map_err(|_| {
                    Refusal::new(
                        Reason::UnknownOutcome,
                        "Bot write stopped before Hub acknowledgment",
                    )
                })?
                .map_err(|why| Refusal::new(Reason::UnknownOutcome, why))?;
        }
        Ok(answer)
    })
}

/// `msg` carrying the brain deadline of the gated MCP call this task runs (the Pool's main bot,
/// GOAT2_POOL=1), as [ask] sends it: the actor drops it unhandled if it takes it after that
/// deadline, and runs it inside the deadline otherwise. Unchanged outside such a call.
pub(crate) fn with_call_deadline(msg: Msg) -> Msg {
    let msg = match goat2_host_ports::remote_symmetry::call_ceiling() {
        Some(ceiling) => Msg::Ceiling(ceiling, Box::new(msg)),
        None => msg,
    };
    match goat2_host_ports::brain_deadline::call_brain_deadline() {
        Some(deadline) => Msg::Fenced(deadline, Box::new(msg)),
        None => msg,
    }
}

/// A thread write of the Pool's main bot taken after its MCP call's brain deadline (GOAT2_POOL=1).
pub const BRAIN_PERMIT_RAN_OUT: &str =
    "not done: this machine's Pool brain permit ran out before the thread took it";

/// The per-thread fence that serializes a thread's model changes (ChangeThread) and bot
/// reconciliation without making other threads wait.
pub(crate) fn change_fence(host: &Host, thread_id: &ThreadId) -> Arc<tokio::sync::Mutex<()>> {
    let mut fences = host.inner.change_fences.lock().expect("change fences");
    fences.retain(|_, lock| lock.strong_count() > 0);
    if let Some(lock) = fences.get(thread_id).and_then(std::sync::Weak::upgrade) {
        lock
    } else {
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        fences.insert(thread_id.clone(), Arc::downgrade(&lock));
        lock
    }
}

/// Refusal text for a `botWorkKind` argument from a caller that is not a bot's thread.
pub const BOT_WORK_KIND_NOT_A_BOT: &str =
    "botWorkKind is only for work a bot's thread starts; leave it out";

/// Whether `card` is a bot's thread for [bot_work_kind_for] (S1b), from provenance the host
/// itself recorded: a registered bot's own session thread; one of that bot's channel
/// conversations (a `kind: bot` thread whose parent is the same bot's session thread, as the
/// Slack runtime creates them; a person's `start_thread` gives a `bot` thread no parent); or a
/// thread the host stamped with a `botWorkKind` when a bot's thread started it (here or on a
/// peer that checked its caller). A card's `botId` alone does not count: a person's
/// `start_thread` may set it on a user thread.
pub fn is_bot_work_caller(host: &Host, card: &ThreadCard) -> bool {
    card.bot_work_kind.is_some()
        || crate::bot::registry::is_bot_thread(host, &card.id)
        || (card.kind == ThreadKind::Bot
            && card.parent.as_ref().is_some_and(|parent| {
                crate::bot::registry::bot_of_thread(host, &parent.thread_id)
                    .is_some_and(|bot| card.bot_id.as_ref() == Some(&bot.bot_id))
            }))
}

/// The `botWorkKind` a new thread records (S1b, owner decision D5); `bot_caller` is
/// [is_bot_work_caller] of the starting thread. For a bot, its explicit kind wins; without one
/// the host records GOAT 1's rule (goat `apps/server/src/mcp/ThreadLaunchMcpService.ts:400-412`,
/// `toolkits/ssh/handlers.ts:433-441` @916b5ccc1b2): `coding` when the thread gets its own
/// worktree (`worktree`, false for Scratch), else `general`. Another caller records nothing,
/// and naming a kind is refused with [BOT_WORK_KIND_NOT_A_BOT]. Never read from the title or
/// the provider.
pub fn bot_work_kind_for(
    bot_caller: bool,
    requested: Option<goat2_contracts::BotWorkKindKnown>,
    worktree: bool,
) -> Result<Option<goat2_contracts::BotWorkKind>, &'static str> {
    use goat2_contracts::BotWorkKind;
    match (bot_caller, requested) {
        (false, Some(_)) => Err(BOT_WORK_KIND_NOT_A_BOT),
        (false, None) => Ok(None),
        (true, Some(kind)) => Ok(Some(kind.into())),
        (true, None) if worktree => Ok(Some(BotWorkKind::Coding)),
        (true, None) => Ok(Some(BotWorkKind::General)),
    }
}

/// Create a thread; `id` = a derived id (idempotency key) or a new random one.
pub fn create_thread(
    host: &Host,
    id: Option<ThreadId>,
    t: NewThread,
) -> Result<ThreadCard, StoreError> {
    create_thread_with_workspace(host, id, t, None)
}

/// Create a thread with an optional workspace strategy recorded atomically on its initial card.
pub fn create_thread_with_workspace(
    host: &Host,
    id: Option<ThreadId>,
    t: NewThread,
    workspace: Option<(&std::path::Path, goat2_contracts::WorkspaceStrategy)>,
) -> Result<ThreadCard, StoreError> {
    create_thread_with_workspace_and_capabilities(host, id, t, workspace, None)
}

pub fn create_thread_with_workspace_and_capabilities(
    host: &Host,
    id: Option<ThreadId>,
    mut t: NewThread,
    workspace: Option<(&std::path::Path, goat2_contracts::WorkspaceStrategy)>,
    requested: Option<goat2_contracts::bot::BotSessionCapabilities>,
) -> Result<ThreadCard, StoreError> {
    let id = id.unwrap_or_else(|| ThreadId::new(new_id("thr")));
    let capability_ceiling = crate::bot::capabilities::spawn_ceiling(host, &id, &t, requested);
    // Before anything is staged: a thread made from others starts with their Workspace data.
    let launcher = t
        .launched_by
        .as_ref()
        .map(|launcher| ThreadId::from(launcher.thread_id.as_str()));
    let inherited = host
        .inherited_workspace_data(
            t.parent
                .iter()
                .map(|parent| &parent.thread_id)
                .chain(&t.side_chat_of)
                .chain(&launcher),
        )
        .map_err(|_| {
            StoreError::InvalidEvent(
                "GOAT could not check the source thread for Google Workspace data. Try again."
                    .into(),
            )
        })?;
    // Every new thread (a remote peer's launch too) is created here, on the host that runs it.
    crate::worktree::home_path::expand_engine_folder(&mut t.engine);
    let follow_up_mode = match &t.kind {
        ThreadKind::Bot | ThreadKind::Unknown(_) => FollowUpMode::Followup,
        ThreadKind::Worker | ThreadKind::User => FollowUpMode::Steer,
    };
    let mut staged_launch = false;
    let mut seeded_identity = None;
    let workspace = match workspace {
        Some((root, strategy)) => {
            let expand = crate::worktree::home_path::expand_home_path;
            let root = root.to_str().map_or_else(|| root.to_path_buf(), expand);
            seeded_identity = host
                .inner
                .forge
                .repository_keys()
                .seed_from_workspace_strategy(
                    &root.to_string_lossy(),
                    &strategy,
                    crate::projects::repository_identity::NEGATIVE_TTL,
                );
            let initial =
                crate::worktree::wiring::stage_initial_workspace(host, &id, &root, strategy)?;
            staged_launch = initial.preparation.is_some();
            Some(initial)
        }
        None => None,
    };
    // A fenced call's thread is never created after its brain deadline (staging may have waited).
    if goat2_host_ports::brain_deadline::call_brain_deadline_passed() {
        if staged_launch {
            crate::worktree::wiring::rollback_staged_workspace(host, &id);
        }
        return Err(StoreError::InvalidEvent(BRAIN_PERMIT_RAN_OUT.into()));
    }
    let appended = match host.create(
        &id,
        ThreadCreated {
            capability_ceiling,
            kind: t.kind,
            title: t.title,
            project_id: t.project_id,
            bot_id: t.bot_id,
            parent: t.parent,
            launched_by: t.launched_by,
            bot_work_kind: t.bot_work_kind,
            side_chat_of: t.side_chat_of,
            forked_from: None,
            engine_ref: None,
            workspace,
            client_request_id: None,
            request_hash: None,
            engine: t.engine,
            follow_up_mode,
            google_workspace_connectors: Some(inherited),
        },
    ) {
        Ok(appended) => appended,
        Err(err) => {
            if staged_launch && !matches!(err, StoreError::ThreadExists(_)) {
                crate::worktree::wiring::rollback_staged_workspace(host, &id);
            }
            return Err(err);
        }
    };
    let mut card = appended.card;
    if let Some((key, checkout)) = seeded_identity
        && host
            .inner
            .store
            .update_repository_metadata(&card.id, Some(key.clone()), None, Some(checkout.clone()))
            .is_ok_and(|changed| changed)
    {
        card.repository_key = Some(key);
        card.checkout = Some(checkout);
    }
    Ok(card)
}

/// v1 `DEFAULT_RUNTIME_MODE` (`packages/contracts/src/providerPolicy.ts:32`).
pub const DEFAULT_RUNTIME_MODE: RuntimeMode = RuntimeMode::FullAccess;

/// The runtime mode a new thread starts with (owner decision 2026-11-29, docs/DECISIONS.md):
/// the mode the start names, else the parent's when there is one (a child never starts above a
/// parent a person lowered), else full-access. A parent mode this build does not know counts as
/// approval-required, never as more.
pub fn start_runtime_mode(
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
pub(crate) const DEFAULT_CODEX_MODEL: &str = "gpt-6.3-astra";

pub fn engine_config(
    selection: &ModelSelection,
    runtime_mode: RuntimeMode,
    cwd: String,
) -> EngineConfig {
    EngineConfig::new(selection.clone(), runtime_mode, cwd)
}
