//! Command receipts and dedupe: refusal replay, receipt lookup and recording, dedupe arguments
//! and digests, saved-path replies and the startup rebuild.

use super::*;

/// True when the reply is a refusal marked passing ([Refused::passing], [Refusal::passing]): a
/// refusal of a condition that can pass, given before the command wrote or sent anything. The
/// dedupe then only reserves the clientRequestId with its arguments, and a repeat (the UI's
/// Resend) runs again instead of getting the refusal back (P3-T). It reads the mark only: an
/// unmarked refusal is replayed, whatever its reason or message.
///
/// The marked sites:
/// - the terminal UI hold, `not_allowed` while it holds the thread or `not_available` when the
///   terminal core cannot tell (actor `check_tui_free`: send_input, resume_queue,
///   terminal_open_tui);
/// - terminal_open_tui: `not_allowed` while work runs and its `not_available` refusals before it
///   stops the engine session (no terminal UI for the engine, no usable native id, working
///   directory or provider instance unavailable, launch not prepared). Preparing the launch may
///   lay out the instance's home first: repeating that is harmless;
/// - `not_available` for a workspace strategy and for commands whose host module has not landed
///   (the ACP registry included when this host has none);
/// - start_thread's `child_budget`, before the child is created;
/// - refresh_providers' "provider settings are being saved", before it probes;
/// - a provider sign-in command (auth start, cancel, respond, logout) the driver does not support.
///   auth_logout starts a provider re-probe before it returns that refusal: repeating it is
///   harmless;
/// - the ACP registry's `registry_unavailable` from its index refresh (search, prepare before it
///   installs).
///
/// start_thread with text unmarks a refusal of its first send_input: the thread exists by then.
pub(super) fn passing_refusal(executed: &Executed) -> bool {
    matches!(executed, Err(refused) if refused.passing)
}

#[inline(never)]
pub(super) fn box_record_command_receipt<'a>(
    host: &'a Host,
    key: &'a str,
    args: &'a Value,
    reply: Result<&'a CommandValue, &'a crate::api::CommandError>,
    best_effort: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), ()>> + Send + 'a>> {
    Box::pin(async move {
        let key_host = host.clone();
        let keys = match tokio::task::spawn_blocking(move || key_host.keys()).await {
            Ok(keys) => keys,
            Err(_) => return if best_effort { Ok(()) } else { Err(()) },
        };
        match crate::core::command_receipts::record_parts(&keys, key, args, reply).await {
            Ok(()) => Ok(()),
            Err(()) if best_effort => Ok(()),
            Err(()) => Err(()),
        }
    })
}

/// Returns `true` when a persisted `ForkThread` `Ok(thread_id)` receipt must fall through to
/// `fork::coordinator::fork_thread` instead of short-circuiting:
/// - the target card is absent while a saved `worktree-launch/<id>.json` still exists (crash or
///   deletion before card creation must restore the card and snapshot from the saved launch), or
/// - this is a worktree fork whose workspace preparation is not yet `Ready` (retry must still
///   verify the saved launch file exists and fail closed if it is missing).
pub(super) fn fork_replay_needs_recovery(
    host: &Host,
    has_worktree: bool,
    target_id: &ThreadId,
) -> bool {
    let card = match host.inner.store.card_checked(target_id) {
        Ok(card) => card,
        Err(_) => return true,
    };
    match card {
        None => match crate::worktree::wiring::load_launch(&host.inner.opts.data_dir, target_id) {
            Ok(Some(_)) | Err(_) => true,
            Ok(None) => false,
        },
        Some(card) => {
            if !has_worktree {
                return false;
            }
            card.workspace.as_ref().is_none_or(|ws| {
                ws.preparation.is_some()
                    && ws.preparation != Some(goat2_contracts::WorktreePreparation::Ready)
            })
        }
    }
}

#[inline(never)]
pub(super) fn box_find_command_receipt<'a>(
    host: &'a Host,
    key: &'a str,
    args: &'a Value,
    best_effort: bool,
    fork_worktree: Option<bool>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<Box<CommandReply>>> + Send + 'a>> {
    Box::pin(find_command_receipt(
        host,
        key,
        args,
        best_effort,
        fork_worktree,
    ))
}

pub(super) async fn find_command_receipt(
    host: &Host,
    key: &str,
    args: &Value,
    best_effort: bool,
    fork_worktree: Option<bool>,
) -> Option<Box<CommandReply>> {
    if host.inner.dedupe.lock().expect("dedupe").get(key).is_some() {
        return None;
    }
    let key_host = host.clone();
    let Ok(keys) = tokio::task::spawn_blocking(move || key_host.keys()).await else {
        return if best_effort {
            None
        } else {
            Some(Box::new(Err(command_error(
                Reason::NotAvailable,
                "command receipt store unavailable",
            ))))
        };
    };
    match crate::core::command_receipts::lookup(&keys, key, args).await {
        Ok(None) => None,
        Ok(Some(crate::core::command_receipts::Found::Conflict)) => {
            Some(Box::new(Err(command_error(
                Reason::IdempotencyConflict,
                "clientRequestId was already used with different arguments",
            ))))
        }
        Ok(Some(crate::core::command_receipts::Found::Replay(reply))) => {
            if let Some(has_worktree) = fork_worktree
                && let Ok(val) = reply.as_ref()
                && let Some(target_id) = val.thread_id.clone()
            {
                let check_host = host.clone();
                let needs_recovery = tokio::task::spawn_blocking(move || {
                    fork_replay_needs_recovery(&check_host, has_worktree, &target_id)
                })
                .await
                .unwrap_or(true);
                if needs_recovery {
                    return None;
                }
            }
            host.inner.dedupe.lock().expect("dedupe").insert(
                key.to_owned(),
                DedupeEntry {
                    args: Some(args.clone()),
                    rebuilt: None,
                    reply: (*reply).clone(),
                    rerun: false,
                },
            );
            Some(Box::new(reply.map(|mut value| {
                value.deduped = Some(true);
                value
            })))
        }
        Err(()) if best_effort => None,
        Err(()) => Some(Box::new(Err(command_error(
            Reason::NotAvailable,
            "command receipt store unavailable",
        )))),
    }
}

/// Keep a command's reply under its clientRequestId and answer it. A refusal of a passing
/// condition only reserves the key with its arguments ([passing_refusal]): a repeat with the same
/// arguments runs again, one with other arguments is a conflict. Only a new key may evict, so a
/// repeat never clears the cache.
// The reply type is the contract's (see [change] for clippy's 128-byte limit).
#[allow(clippy::result_large_err)] // reason: large error type kept as is, moved unchanged from core/commands.rs
pub(super) fn remember(
    host: &Host,
    key: String,
    args: Value,
    executed: Executed,
    pathless_cache: bool,
    read_only: bool,
) -> CommandReply {
    // A read-only command (get_turn_item) keeps no reply: the key and arguments only, rerun.
    let rerun = read_only || passing_refusal(&executed);
    let reply = executed.map_err(|refused| refused.error);
    let cached = if read_only {
        Ok(CommandValue::default())
    } else if pathless_cache {
        without_saved_path(&reply)
    } else {
        reply.clone()
    };
    let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
    let entry = DedupeEntry {
        args: Some(args),
        rebuilt: None,
        reply: cached,
        rerun,
    };
    if read_only
        && matches!(
            entry
                .args
                .as_ref()
                .and_then(|a| a.get("type"))
                .and_then(Value::as_str),
            Some(
                "get_turn_item"
                    | "memory_turn_receipt"
                    | "create_asset_url"
                    | "browse_directory"
                    | "list_bot_notes"
                    | "list_bot_proposals"
                    | "search_acp_registry"
                    | "computer_use_permissions"
                    | "list_queued"
            )
        )
    {
        dedupe.insert_read(key, entry);
    } else {
        dedupe.insert(key, entry);
    }
    reply
}

/// create_phone_invite's refusals: fixed text, never the QR; nothing was made, so a resend runs again.
pub(super) fn invite_refusal(e: crate::phones::InviteError) -> Refused {
    use crate::phones::InviteError;
    match e {
        InviteError::Full => Refused::passing(
            Reason::PhonesFull,
            "this machine lists the most phones it can",
        ),
        InviteError::NotAvailable => Refused::passing(
            Reason::NotAvailable,
            "this machine's Pen service is not running",
        ),
        InviteError::NoRelay => Refused::passing(
            Reason::NotAvailable,
            "none of this machine's relays is one a phone may dial",
        ),
        InviteError::NoPath => Refused::passing(
            Reason::NotAvailable,
            "this machine has no relay a phone may dial and no private or Tailscale address",
        ),
        InviteError::Node => {
            Refused::passing(Reason::NotAvailable, "the Pen node did not take the invite")
        }
    }
}

pub(super) fn store_error(e: StoreError) -> crate::api::CommandError {
    match e {
        StoreError::ThreadMissing(id) => {
            command_error(Reason::ThreadNotFound, format!("thread {id} not found"))
        }
        other => command_error(Reason::Internal, other.to_string()),
    }
}

#[allow(clippy::result_large_err)] // reason: large error type kept as is, moved unchanged from core/commands.rs
pub(super) fn replay_client_settings(host: &Host, reply: CommandReply) -> CommandReply {
    let mut value = reply?;
    host.inner
        .appearance
        .verify_client_disk_exists()
        .map_err(|e| command_error(Reason::NotAvailable, e))?;
    let current = host
        .inner
        .appearance
        .read_preferences()
        .map_err(|e| command_error(Reason::NotAvailable, e))?;
    value.onboarding_started_at = current.onboarding_started_at;
    value.onboarding_completed_at = current.onboarding_completed_at;
    value.default_model_selection = current.default_model_selection;
    value.main_bot_model_chosen_by_person = WsHost::main_bot_model_chosen_by_person(host);
    value.deduped = Some(true);
    Ok(value)
}

/// Bounded tail read per thread when rebuilding startup send de-duplication: keeps recovery on the
/// active tail segment without decompressing sealed `.zst` history on long threads.
const REBUILD_DEDUPE_PAGE_LINES: usize = 256;
const REBUILD_DEDUPE_MAX_PAGES: usize = 2;

/// Rebuild the recent-id table from `input.accepted.clientRequestId` of active and recent
/// threads, so a UI resend after a lost reply is answered from the log.
pub(crate) async fn rebuild_dedupe(host: &Host) {
    let store = host.inner.store.clone();
    let mut cards = store.cards();
    cards.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    let targets: Vec<(ThreadId, Option<goat2_contracts::ProjectId>)> = cards
        .iter()
        .enumerate()
        .filter(|(i, c)| *i < 50 || c.status != ThreadStatus::Idle)
        // Sequence one is thread.created. It holds no input.accepted to restore.
        .filter(|(_, c)| c.applied_seq > 1)
        .map(|(_, c)| (c.id.clone(), c.project_id.clone()))
        .collect();
    let found = tokio::task::spawn_blocking(move || {
        let mut found = Vec::new();
        for (id, card_project_id) in targets {
            let mut before = u64::MAX;
            let mut pages = Vec::with_capacity(REBUILD_DEDUPE_MAX_PAGES);
            let mut truncated = false;
            let mut read_failed = false;
            for _ in 0..REBUILD_DEDUPE_MAX_PAGES {
                let Ok((page, more, first)) =
                    store.read_page_cursor(&id, before, REBUILD_DEDUPE_PAGE_LINES)
                else {
                    read_failed = true;
                    break;
                };
                let has_human_input = page.iter().any(|line| {
                    matches!(&line.event, LogEvent::InputAccepted(input) if input.from.is_human())
                });
                pages.push(page);
                truncated = more;
                if !more || has_human_input {
                    break;
                }
                match first {
                    Some(next) if next < before => before = next,
                    _ => {
                        truncated = false;
                        break;
                    }
                }
            }
            if read_failed && pages.is_empty() {
                continue;
            }
            // If older lines precede the bounded tail window, we cannot prove an in-window
            // input is the thread's very first input (`StartThread` dedupe stays conservative).
            let mut seen_input = truncated;
            let mut project_id = card_project_id;
            for page in pages.into_iter().rev() {
                for line in page {
                    if let LogEvent::ThreadCreated(created) = &line.event {
                        project_id = created.project_id.clone();
                    }
                    if let LogEvent::InputAccepted(input) = line.event {
                        let first_input = !seen_input;
                        seen_input = true;
                        if input.from.is_human() {
                            let rebuilt = RebuiltInput {
                                thread_id: id.clone(),
                                text: input.text,
                                attachments: input.attachments,
                                context_records: input.context_records,
                                first_input,
                                project_id: project_id.clone(),
                                model_override: input.model_override,
                                quoted_message: input.quoted_message,
                            };
                            found.push((
                                line.at,
                                input.client_request_id,
                                id.clone(),
                                input.input_id,
                                rebuilt,
                            ));
                        }
                    }
                }
            }
        }
        // Oldest first so the newest DEDUPE_KEEP entries remain in the bounded cache.
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    })
    .await
    .unwrap_or_default();
    let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
    for (_, key, thread_id, input_id, rebuilt) in found {
        dedupe.insert_if_absent(
            key,
            DedupeEntry {
                args: None,
                rebuilt: Some(rebuilt),
                rerun: false,
                reply: Ok(CommandValue {
                    thread_id: Some(thread_id),
                    input_id: Some(input_id),
                    ..Default::default()
                }),
            },
        );
    }
}
