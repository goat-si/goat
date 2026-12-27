//! Thread changes: organize, change, provider switch, archive and queue edits.

use super::*;
use crate::core::queue_policy::runs_while_archived;
use goat2_host_kit::archive_teardown::DEFAULT_ARCHIVE_TEARDOWN_STEP_TIMEOUT as STEP_TIMEOUT;
pub(crate) use goat2_host_ports::core::driver_names::driver_display_name;

/// Why a chat with additional workspace folders cannot run on a provider.
pub(crate) const ADDITIONAL_FOLDERS_UNSUPPORTED: &str = "Additional workspace folders require Codex, Claude, Antigravity, Muse, OpenCode or an ACP agent that supports them";

/// Whether sessions of `driver` can work in a chat's additional workspace folders. Which ACP registry
/// agents can is only known once one runs, so its session start refuses the others
/// (goat2-engine-acp, `sessionCapabilities.additionalDirectories`). Grok's `agent stdio` (1.0.116) works
/// only in its cwd and drops `--add-dir` without a word.
pub(crate) fn takes_additional_workspace_roots(driver: &str) -> bool {
    matches!(
        driver,
        "codex" | "claudeAgent" | "antigravity" | "acpRegistry" | "muse" | "opencode" | "aside"
    )
}

/// A thread action through the thread's actor; the reply names the thread.
// CommandError passes clippy's 128-byte limit once serde_json/preserve_order is unified (see
// [change]).
#[allow(clippy::result_large_err)] // reason: large error type kept as is, moved unchanged from core/commands.rs
pub(super) async fn organize(host: &Host, thread_id: &ThreadId, op: OrganizeOp) -> Executed {
    host.organize(thread_id, op).await?;
    Ok(thread_value(thread_id))
}

/// A `thread.changed` decided on the thread's current card and committed only on that card;
/// decided again on a newer one. `Ok(None)` from `decide` = nothing to write; `Err(message)` refuses
/// (`not_allowed`).
// CommandError passes clippy's 128-byte limit once serde_json/preserve_order is unified (see
// [change]).
#[allow(clippy::result_large_err)] // reason: large error type kept as is, moved unchanged from core/commands.rs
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
#[allow(clippy::result_large_err)] // reason: large error type kept as is, moved unchanged from core/commands.rs
pub(super) fn change(host: &Host, thread_id: &ThreadId, changed: ThreadChanged) -> CommandReply {
    if host.inner.store.card(thread_id).is_none() {
        return Err(command_error(Reason::ThreadNotFound, "thread not found"));
    }
    host.append(thread_id, vec![LogEvent::ThreadChanged(Box::new(changed))])
        .map_err(store_error)?;
    Ok(thread_value(thread_id))
}

/// Applies a `ThreadChanged` update; when `runtime_mode` is being changed, routes the append
/// through the target thread actor (`Msg::ChangeThread`) so it serializes against any concurrent
/// `InterruptWithCeiling` / `InputWithCeiling` / `OrganizeWithCeiling`.
pub(crate) async fn change_maybe_serialized(
    host: &Host,
    thread_id: &ThreadId,
    changed: ThreadChanged,
) -> CommandReply {
    if changed.runtime_mode.is_none() {
        return change(host, thread_id, changed);
    }
    if host.inner.store.card(thread_id).is_none() {
        return Err(command_error(Reason::ThreadNotFound, "thread not found"));
    }
    ask(host, thread_id, |reply| {
        Msg::ChangeThread(Box::new(changed), reply)
    })
    .await
    .map_err(|r| command_error(r.code, r.message))?;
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
#[allow(clippy::result_large_err)] // reason: large error type kept as is, moved unchanged from core/commands.rs
pub fn provider_switch(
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
    if card
        .engine
        .additional_workspace_roots
        .as_ref()
        .is_some_and(|roots| !roots.is_empty())
        && !takes_additional_workspace_roots(&target.driver)
    {
        return Err(command_error(
            Reason::InvalidRequest,
            ADDITIONAL_FOLDERS_UNSUPPORTED,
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
#[allow(clippy::result_large_err)] // reason: large error type kept as is, moved unchanged from core/commands.rs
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
            Some(instance) => {
                if card
                    .engine
                    .additional_workspace_roots
                    .as_ref()
                    .is_some_and(|roots| !roots.is_empty())
                    && !takes_additional_workspace_roots(&instance.driver)
                {
                    return Err(command_error(
                        Reason::InvalidRequest,
                        ADDITIONAL_FOLDERS_UNSUPPORTED,
                    ));
                }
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
pub fn provider_names(host: &Host, own: &str, other: &str) -> (String, String) {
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

pub(crate) fn spawn_close_thread_terminals(host: &Host, thread_ids: Vec<ThreadId>) {
    for tid in thread_ids {
        host.inner.files.archive_teardown().schedule(tid.as_str());
    }
}

pub(crate) fn spawn_release_thread_devices(host: &Host, thread_ids: Vec<ThreadId>) {
    spawn_close_thread_terminals(host, thread_ids);
}

pub(crate) fn start_archive_teardown(host: &Host) {
    let weak = host.downgrade();
    let sched = host.inner.files.archive_teardown().clone();
    let task = sched.spawn_default_loop(move |item| {
        let weak = weak.clone();
        async move {
            let Some(h) = weak.upgrade() else { return };
            let (tid, store) = (ThreadId::from(item.target_id.clone()), &h.inner.store);
            let ok = || {
                !item.cancel.is_cancelled()
                    && store.card(&tid).is_some_and(|c| c.archived_at.is_some())
            };
            if !ok() {
                return;
            }
            let (t, d) = (h.inner.files.terminals(), h.inner.screen.devices());
            let _ = t
                .close_thread_with_timeout(tid.as_str(), STEP_TIMEOUT)
                .await;
            d.release_thread_if(tid.as_str(), ok).await;
        }
    });
    host.track(&task);
}

#[allow(clippy::result_large_err)] // reason: large error type kept as is, moved unchanged from core/commands.rs
pub fn archive_thread(host: &Host, thread_id: &ThreadId, archived: bool) -> CommandReply {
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
pub(super) fn cascade_stamp(at: &str) -> bool {
    at.split_once('.')
        .is_some_and(|(_, fraction)| fraction.bytes().take_while(u8::is_ascii_digit).count() == 9)
}

/// Why the queue of an archived bot or thread cannot be resumed before it is back.
pub(super) fn queue_closed(host: &Host, thread_id: &ThreadId) -> Option<&'static str> {
    if crate::bot::registry::bot_of_thread(host, thread_id).is_some_and(|b| b.archived_at.is_some())
    {
        return Some("this bot is archived; restore it before resuming its queue");
    }
    // What the person queued themselves still runs; the reports and wakes beside it stay.
    host.inner.store.card(thread_id)?.archived_at?;
    let queued = host.inner.store.fold(thread_id)?.queued_inputs;
    (!queued.iter().any(|q| runs_while_archived(q, &[])))
        .then_some("this thread is archived; unarchive it before resuming its queue")
}

pub(super) async fn queue(host: &Host, thread_id: &ThreadId, edit: QueueEdit) -> Executed {
    ask(host, thread_id, |tx| Msg::Queue(edit, tx)).await?;
    Ok(queue_command_value(host, thread_id))
}

#[cfg(test)]
#[path = "archive_teardown_tests.rs"]
mod archive_teardown_tests;
