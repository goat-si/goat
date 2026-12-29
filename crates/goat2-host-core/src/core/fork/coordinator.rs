//! Coordinate local fork creation and durable request reconciliation.

use goat2_contracts::{
    FollowUpMode, ForkWorktreeOptions, GitRefName, LogEvent, RunId, RuntimeMode, ThreadCreated,
    ThreadId, ThreadKind, WorkspaceStrategy,
};
use goat2_host_ports::core::workspace_data::WorkspaceData as _;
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

fn capped_mode(source: &RuntimeMode, parent: &RuntimeMode) -> RuntimeMode {
    let mode = if crate::bot::routing::rank(source).unwrap_or(0)
        <= crate::bot::routing::rank(parent).unwrap_or(0)
    {
        source
    } else {
        parent
    };
    crate::core::commands::start_runtime_mode(None, Some(mode))
}

async fn repair_parent(
    host: &Host,
    parent: &goat2_contracts::ParentRef,
    target_id: &ThreadId,
) -> Result<(), Refused> {
    let store = host.inner.store.clone();
    let parent_id = parent.thread_id.clone();
    let read = tokio::task::spawn_blocking(move || store.read_after(&parent_id, 0))
        .await
        .map_err(|err| {
            Refused::fork_reconcile(*command_error(
                Reason::Internal,
                format!("cannot read parent log: {err}"),
            ))
        })?;
    let lines = match read {
        Ok(lines) => lines,
        Err(crate::store::StoreError::ThreadMissing(_)) => return Ok(()),
        Err(err) => {
            return Err(Refused::fork_reconcile(*command_error(
                Reason::Internal,
                format!("cannot read parent log: {err}"),
            )));
        }
    };
    if !lines.iter().any(|line| matches!(&line.event, LogEvent::ChildStarted(started) if &started.child_thread_id == target_id))
        && let Err(error) = crate::core::commands::record_child_started(host, parent, target_id, String::new())
        && error.reason != Reason::ThreadNotFound.as_str()
    {
        return Err(Refused::fork_reconcile(*error));
    }
    Ok(())
}

/// The Workspace data a thread made from these threads starts with, or the refusal to make it.
pub(crate) fn inherited_or_refuse<'a>(
    host: &Host,
    sources: impl IntoIterator<Item = &'a ThreadId>,
) -> Result<Vec<String>, Box<Refused>> {
    host.inherited_workspace_data(sources).map_err(|_| {
        Box::new(Refused::passing(
            Reason::NotAvailable,
            "GOAT could not check this thread for Google Workspace data. Try again.",
        ))
    })
}

pub(crate) struct ForkRequest {
    pub request_id: String,
    pub source_id: ThreadId,
    pub parent: Option<ThreadId>,
    pub run_id: Option<RunId>,
    pub title: Option<String>,
    pub worktree: Option<ForkWorktreeOptions>,
    pub requested: Option<goat2_contracts::bot::BotSessionCapabilities>,
}

pub(crate) async fn fork_thread(host: &Host, request: ForkRequest) -> Result<ThreadId, Refused> {
    let ForkRequest {
        request_id,
        source_id,
        parent,
        run_id,
        title,
        worktree,
        requested,
    } = request;
    // Held until the fork exists: a disconnect waits for it and then finds the new thread.
    let _change = host.purge_changes().await;
    if host.purge_fences(&source_id) {
        return Err(command_error(
            Reason::NotAllowed,
            "This conversation is being cleared after a disconnect. Try again in a moment.",
        )
        .into());
    }
    let target_id = ThreadId::new(format!("thr_fork_{}", &hash(request_id.as_bytes())[..24]));
    let mut arguments = serde_json::json!({
        "domain": "fork_thread",
        "source": &source_id,
        "run": &run_id,
        "title": &title,
        "worktree": &worktree,
    });
    if let Some(parent) = &parent {
        arguments["parent"] = serde_json::json!(parent);
    }
    if let Some(requested) = requested {
        arguments["capabilities"] = serde_json::json!(requested);
    }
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
        if let Some(line) = line
            && line.seq == 1
            && let LogEvent::ThreadCreated(created) = line.event
            && created.client_request_id.as_deref() == Some(request_id.as_str())
            && created.request_hash.as_deref() == Some(request_hash.as_str())
        {
            if worktree.is_some() {
                let card = host
                    .inner
                    .store
                    .card_checked(&target_id)
                    .map_err(|e| {
                        command_error(Reason::Internal, format!("cannot read fork target: {e}"))
                    })?
                    .ok_or_else(|| command_error(Reason::Internal, "fork target is missing"))?;
                let workspace = card.workspace.as_ref().ok_or_else(|| command_error(Reason::NotAvailable, "This fork's saved worktree launch is missing; its uncommitted changes cannot be recovered."))?;
                if workspace.preparation.is_some() && workspace.preparation != Some(goat2_contracts::WorktreePreparation::Ready)
                    && crate::worktree::wiring::load_launch(&host.inner.opts.data_dir, &target_id).map_err(|_| command_error(Reason::NotAvailable, "This fork's saved worktree launch is missing; its uncommitted changes cannot be recovered."))?.is_none()
                {
                    return Err(command_error(Reason::NotAvailable, "This fork's saved worktree launch is missing; its uncommitted changes cannot be recovered.").into());
                }
            }
            if let Some(parent) = &created.parent {
                repair_parent(host, parent, &target_id).await?;
            }
            return Ok(target_id);
        }
        return Err(command_error(
            Reason::IdempotencyConflict,
            "fork target belongs to a different request",
        )
        .into());
    }
    let saved = crate::worktree::wiring::load_launch(&host.inner.opts.data_dir, &target_id)
        .map_err(|_| command_error(Reason::Internal, "cannot read saved fork launch"))?;
    if let Some(launch) = &saved {
        let admission = launch.fork_admission.as_ref().ok_or_else(|| {
            command_error(
                Reason::IdempotencyConflict,
                "fork target belongs to a different request",
            )
        })?;
        if admission.created.client_request_id.as_deref() != Some(request_id.as_str())
            || admission.created.request_hash.as_deref() != Some(request_hash.as_str())
        {
            return Err(command_error(
                Reason::IdempotencyConflict,
                "fork target belongs to a different request",
            )
            .into());
        }
    }
    let child = match parent {
        Some(parent) => Some(crate::core::commands::admit_child(
            host,
            parent,
            &request_id,
        )?),
        None => None,
    };
    if let Some(launch) = saved {
        let admission = launch
            .fork_admission
            .as_ref()
            .expect("validated saved admission");
        // The source was cleared after a disconnect since: the saved fork still names what went.
        let moved = admission
            .created
            .forked_from
            .as_ref()
            .and_then(|fork| fork.epoch.as_ref())
            .is_some_and(|epoch| host.inner.store.thread_epoch(&source_id).as_ref() != Some(epoch));
        if moved {
            return Err(command_error(
                Reason::NotAvailable,
                "the source conversation changed; fork it again",
            )
            .into());
        }
        let created = host
            .create(&target_id, admission.created.clone())
            .map_err(|_| command_error(Reason::Internal, "cannot restore fork card"))?;
        crate::worktree::wiring::record_workspace_with(
            host,
            &created.card,
            launch.strategy,
            launch.extras,
        )
        .map_err(|_| Refused::passing(Reason::Internal, "cannot record fork workspace"))?;
        if let Some(parent) = &admission.created.parent {
            repair_parent(host, parent, &target_id).await?;
        }
        return Ok(target_id);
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
    let mut target_engine = card.engine.clone();
    target_engine.model_selection = target_engine.model_selection.without_persistence();
    if let Some((_, parent_card, _)) = &child {
        target_engine.runtime_mode = capped_mode(
            &target_engine.runtime_mode,
            &parent_card.engine.runtime_mode,
        );
    }
    let mut snapshot = None;
    let mut snapshot_repository = None;
    let fork_workspace = if let Some(options) = &worktree {
        let git = crate::worktree::git::Git::default();
        let cwd = card.resolved_cwd();
        let cwd = std::path::Path::new(cwd);
        let head = git
            .stdout("fork", cwd, &["rev-parse", "--verify", "HEAD^{commit}"])
            .await
            .map_err(|_| {
                Refused::passing(
                    Reason::NotAvailable,
                    "worktree fork requires a git checkout",
                )
            })?;
        let head = if options.include_uncommitted {
            let common = git
                .stdout(
                    "fork snapshot repository",
                    cwd,
                    &["rev-parse", "--path-format=absolute", "--git-common-dir"],
                )
                .await
                .map_err(|_| {
                    command_error(Reason::Internal, "cannot identify fork snapshot repository")
                })?;
            crate::worktree::wiring::register_snapshot_repository(
                &host.inner.opts.data_dir,
                std::path::Path::new(&common),
            )
            .map_err(|_| command_error(Reason::Internal, "cannot save fork snapshot repository"))?;
            snapshot_repository = Some(common);
            let captured = crate::worktree::carry::capture::capture_snapshot(&git, cwd)
                .await
                .map_err(|e| {
                    if e.reason == crate::worktree::git::GitFailureReason::WorkspaceBusy {
                        // Refused before anything was written (the shared hold): a same-key retry
                        // after the cleanup runs again (P5-K).
                        Refused::passing(
                            Reason::NotAvailable,
                            "this worktree is being cleaned up; retry the fork when it finishes",
                        )
                    } else if e.detail == "The uncommitted changes changed during snapshot capture. Retry the fork." {
                        Refused::passing(Reason::NotAvailable, e.detail)
                    } else {
                        command_error(Reason::NotAvailable, format!("cannot capture uncommitted changes: {}", e.detail)).into()
                    }
                })?;
            let head = captured.base_commit.clone();
            snapshot = Some(captured);
            head
        } else {
            head
        };
        let branch = format!("goat/fork-{}", uuid::Uuid::new_v4());
        Some(WorkspaceStrategy::Worktree {
            base_ref: Some(GitRefName::parse(&head).expect("git returned a nonempty HEAD")),
            branch: GitRefName::parse(&branch),
            start_from_origin: Some(false),
            submodules: None,
            repo_url: None,
            github_repo: None,
        })
    } else {
        None
    };
    let point = source::resolve_source_point(&card, &lines, run_id.as_ref())?;
    let last_seq = lines
        .last()
        .map(|line| line.seq)
        .ok_or_else(|| command_error(Reason::Internal, "fork source has no log lines"))?;
    let (factory, target_instance, _driver) = host
        .inner
        .providers
        .factory_for_start(card.engine.provider_instance_id.as_str())
        .map_err(|err| command_error(Reason::NotAvailable, err))?;
    let caps = factory.capabilities();
    let busy = host.runtime_of(&source_id).is_some_and(|runtime| {
        runtime.busy || runtime.active_run.is_some() || runtime.start_gate.is_some()
    });
    let target_cwd_changed = fork_workspace.is_some();
    let mut strategy = source::choose_strategy(&card, &point, busy, target_cwd_changed, &caps)?;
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
            strategy = source::choose_strategy(&card, &point, true, target_cwd_changed, &caps)?;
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
                target_engine: target_engine.clone(),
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
    let source_root = snapshot_repository.unwrap_or_else(|| card.resolved_cwd().to_owned());
    let snapshot_oid = snapshot.as_ref().map(|s| s.commit_oid.clone());
    let initial_workspace = if let Some(strategy) = &fork_workspace {
        let cwd = card.resolved_cwd();
        Some(crate::worktree::prepare::initial_workspace(
            std::path::Path::new(cwd),
            strategy,
        ))
    } else {
        card.workspace.clone()
    };
    let capability_fence = host.inner.secrets.memory().send_fence_read().await;
    let mut capability_ceiling =
        crate::bot::capabilities::effective_thread_capabilities(host, &card.id);
    if let Some((parent, _, _)) = &child {
        capability_ceiling = capability_ceiling.intersect(
            crate::bot::capabilities::effective_thread_capabilities(host, &parent.thread_id),
        );
    }
    if let Some(requested) = requested {
        capability_ceiling = capability_ceiling.intersect(requested);
    }
    // Read just before creation: the source may have received data since the fork began.
    let inherited = inherited_or_refuse(
        host,
        std::iter::once(&source_id).chain(child.as_ref().map(|(parent, _, _)| &parent.thread_id)),
    )?;
    let thread_created = ThreadCreated {
        capability_ceiling: Some(capability_ceiling),
        kind: if child.is_some() {
            ThreadKind::Worker
        } else {
            ThreadKind::User
        },
        title: title.unwrap_or_else(|| format!("{} fork", card.title)),
        project_id: card.project_id,
        bot_id: child
            .as_ref()
            .and_then(|(_, parent, _)| parent.bot_id.clone()),
        parent: child.as_ref().map(|(parent, _, _)| parent.clone()),
        launched_by: None,
        side_chat_of: None,
        forked_from: Some(point.forked_from),
        engine_ref,
        workspace: initial_workspace,
        client_request_id: Some(request_id),
        request_hash: Some(request_hash),
        engine: target_engine,
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: Some(inherited),
    };
    if let Some(strategy) = &fork_workspace {
        crate::worktree::wiring::save_launch(
            &host.inner.opts.data_dir,
            &target_id,
            &crate::worktree::wiring::StoredLaunch {
                strategy: strategy.clone(),
                extras: crate::worktree::prepare::PrepareExtras {
                    skip_setup: false,
                    carry_snapshot: snapshot.as_ref().map(|s| s.ref_name.clone()),
                    carry_snapshot_oid: snapshot_oid.clone(),
                },
                planned_branch: None,
                created: None,
                fork_admission: Some(crate::worktree::wiring::ForkAdmission {
                    created: thread_created.clone(),
                    source_root: source_root.into(),
                    snapshot_oid,
                }),
            },
        )
        .map_err(|_| command_error(Reason::Internal, "cannot save fork workspace"))?;
        if let Some(snapshot) = snapshot.take() {
            snapshot.into_published();
        }
    }
    let created = host.create(&target_id, thread_created).map_err(|err| {
        let reason = if native_created {
            Reason::UnknownOutcome
        } else {
            Reason::Internal
        };
        command_error(reason, format!("cannot create fork: {err}"))
    })?;
    drop(capability_fence);
    if let Some(strategy) = fork_workspace {
        let launch = crate::worktree::wiring::load_launch(&host.inner.opts.data_dir, &target_id)
            .map_err(|e| {
                command_error(Reason::Internal, format!("cannot read fork workspace: {e}"))
            })?
            .ok_or_else(|| command_error(Reason::Internal, "fork workspace launch is missing"))?;
        crate::worktree::wiring::record_workspace_with(
            host,
            &created.card,
            strategy,
            launch.extras,
        )
        .map_err(|e| {
            Refused::passing(
                Reason::Internal,
                format!("cannot record fork workspace: {e}"),
            )
        })?;
    }
    if let Some((parent, _, _)) = &child {
        crate::core::commands::record_child_started(host, parent, &target_id, String::new())
            .map_err(|error| Refused::fork_reconcile(*error))?;
    }
    Ok(target_id)
}
