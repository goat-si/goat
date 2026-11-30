//! Coordinate local fork creation and durable request reconciliation.

use goat2_contracts::{
    FollowUpMode, ForkWorktreeOptions, LogEvent, RunId, ThreadCreated, ThreadId, ThreadKind,
};
use sha2::{Digest, Sha256};

use super::{command_error, source};
use crate::core::commands::Refused;

const NATIVE_FORK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
use crate::api::Reason;
use crate::core::{Host, actor::acquire_fork_head};
use crate::engine::{EngineError, NativeForkSpec};

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) async fn fork_thread(
    host: &Host,
    request_id: String,
    source_id: ThreadId,
    run_id: Option<RunId>,
    title: Option<String>,
    worktree: Option<ForkWorktreeOptions>,
) -> Result<ThreadId, Refused> {
    let target_id = ThreadId::new(format!("thr_fork_{}", &hash(request_id.as_bytes())[..24]));
    let arguments = serde_json::json!({
        "domain": "fork_thread",
        "source": &source_id,
        "run": &run_id,
        "title": &title,
        "worktree": &worktree,
    });
    // The initial key-store open may block. Windows and other hosts without durable private
    // storage refuse the command; a memory-only digest cannot reconcile after restart.
    let key_host = host.clone();
    let request_hash = tokio::task::spawn_blocking(move || {
        let keys = key_host.keys();
        keys.durable()
            .map(|store| store.digest(&arguments))
            .ok_or_else(|| {
                command_error(
                    Reason::NotAvailable,
                    "durable fork request keys are unavailable",
                )
            })
    })
    .await
    .map_err(|err| {
        command_error(
            Reason::NotAvailable,
            format!("fork request key store unavailable: {err}"),
        )
    })??;

    // This lookup precedes every source access, including validation of worktree options.
    let store = host.inner.store.clone();
    let lookup_id = target_id.clone();
    let existing = tokio::task::spawn_blocking(move || {
        if store.card_checked(&lookup_id)?.is_none() {
            return Ok(None);
        }
        let (lines, _) = store.read_page(&lookup_id, 2, 1)?;
        Ok::<_, crate::store::StoreError>(Some(lines.into_iter().next()))
    })
    .await
    .map_err(|err| {
        command_error(
            Reason::Internal,
            format!("fork target lookup failed: {err}"),
        )
    })?
    .map_err(|err| {
        command_error(
            Reason::Internal,
            format!("fork target lookup failed: {err}"),
        )
    })?;
    if let Some(line) = existing {
        if line.as_ref().is_some_and(|line| {
            line.seq == 1
                && matches!(&line.event, LogEvent::ThreadCreated(created)
            if created.client_request_id.as_deref() == Some(request_id.as_str())
                && created.request_hash.as_deref() == Some(request_hash.as_str()))
        }) {
            return Ok(target_id);
        }
        return Err(command_error(
            Reason::IdempotencyConflict,
            "fork target belongs to a different request",
        )
        .into());
    }
    if worktree.is_some() {
        return Err(Refused::passing(
            Reason::NotAvailable,
            "worktree forks are not available",
        ));
    }

    let store = host.inner.store.clone();
    let read_id = source_id.clone();
    let (card, lines) = tokio::task::spawn_blocking(move || {
        let card = store
            .card_checked(&read_id)
            .map_err(|err| {
                command_error(Reason::Internal, format!("cannot read fork source: {err}"))
            })?
            .ok_or_else(|| command_error(Reason::ThreadNotFound, "fork source not found"))?;
        if card.side_chat_of.is_some() {
            return Ok((card, None));
        }
        let lines = source::read_source_lines(store.as_ref(), &read_id)?;
        Ok::<_, Box<crate::api::CommandError>>((card, Some(lines)))
    })
    .await
    .map_err(|err| command_error(Reason::Internal, format!("fork source read failed: {err}")))??;
    let Some(lines) = lines else {
        return Err(Refused::passing(
            Reason::NotAvailable,
            "side-chat forks are not available",
        ));
    };
    let point = source::resolve_source_point(&card, &lines, run_id.as_ref())?;
    let last_seq = lines
        .last()
        .map(|line| line.seq)
        .ok_or_else(|| command_error(Reason::Internal, "fork source has no log lines"))?;
    let (factory, target_instance) = host
        .inner
        .providers
        .factory_for_start(card.engine.provider_instance_id.as_str())
        .map_err(|err| command_error(Reason::NotAvailable, err))?;
    let caps = factory.capabilities();
    let busy = host.runtime_of(&source_id).is_some_and(|runtime| {
        runtime.busy || runtime.active_run.is_some() || runtime.start_gate.is_some()
    });
    let mut strategy = source::choose_strategy(&card, &point, busy, false, &caps)?;
    let mut held = None;
    let mut use_head = point.native_head && !busy;
    if strategy == source::ForkStrategy::Native && point.native_head && !busy {
        let mut actor = host.actor(&source_id);
        if actor.is_none() {
            host.send(&source_id, crate::core::actor::Msg::Tick);
            actor = host.actor(&source_id);
        }
        let acquired = match (actor, point.engine_ref.clone()) {
            (Some(tx), Some(expected)) => acquire_fork_head(tx, expected, last_seq).await.ok(),
            _ => None,
        };
        if acquired.is_none() {
            strategy = source::choose_strategy(&card, &point, true, false, &caps)?;
            use_head = false;
        }
        held = acquired;
    }
    let engine_ref = if strategy == source::ForkStrategy::Native {
        let source_ref = point.engine_ref.clone().ok_or_else(|| {
            command_error(Reason::NotAvailable, "native source reference unavailable")
        })?;
        let result = tokio::time::timeout(
            NATIVE_FORK_TIMEOUT,
            factory.fork(NativeForkSpec {
                request_id: request_id.clone(),
                source: source_ref.clone(),
                source_turn: if use_head {
                    None
                } else {
                    point.engine_turn_ref.clone()
                },
                target_thread_id: target_id.clone(),
                target_engine: card.engine.clone(),
                target_instance,
            }),
        )
        .await;
        drop(held);
        let result = result.map_err(|_| {
            command_error(
                Reason::UnknownOutcome,
                "native fork did not answer in time; a native thread may exist",
            )
        })?;
        match result {
            Ok(reference)
                if reference.driver == source_ref.driver && !reference.id.trim().is_empty() =>
            {
                Some(reference)
            }
            Ok(_) => {
                return Err(command_error(
                    Reason::UnknownOutcome,
                    "native fork returned an invalid engine reference",
                )
                .into());
            }
            Err(err) => match source::native_fork_fallback(err, &caps) {
                Ok(source::ForkStrategy::Portable) => None,
                Ok(source::ForkStrategy::Native) => unreachable!(),
                Err(err) if matches!(*err, EngineError::Unsupported(_)) => {
                    return Err(command_error(Reason::NotAvailable, err.to_string()).into());
                }
                Err(err) if matches!(*err, EngineError::Refused { .. }) => {
                    return Err(command_error(
                        Reason::NotAllowed,
                        "native fork was refused by the provider",
                    )
                    .into());
                }
                Err(err) => {
                    return Err(command_error(
                        Reason::UnknownOutcome,
                        format!("native fork outcome is unknown: {err}"),
                    )
                    .into());
                }
            },
        }
    } else {
        None
    };

    let native_created = engine_ref.is_some();
    host.create(
        &target_id,
        ThreadCreated {
            kind: ThreadKind::User,
            title: title.unwrap_or_else(|| format!("{} fork", card.title)),
            project_id: card.project_id,
            bot_id: None,
            parent: None,
            side_chat_of: None,
            forked_from: Some(point.forked_from),
            engine_ref,
            workspace: card.workspace,
            client_request_id: Some(request_id),
            request_hash: Some(request_hash),
            engine: card.engine,
            follow_up_mode: FollowUpMode::Steer,
        },
    )
    .map_err(|err| {
        let reason = if native_created {
            Reason::UnknownOutcome
        } else {
            Reason::Internal
        };
        command_error(reason, format!("cannot create fork: {err}"))
    })?;
    Ok(target_id)
}
