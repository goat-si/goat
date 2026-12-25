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

pub(super) fn args_of(frame: &Command) -> Value {
    let mut value = serde_json::to_value(frame).unwrap_or(Value::Null);
    if let Some(obj) = value.as_object_mut() {
        obj.remove("reqId");
    }
    value
}

/// What the dedupe cache keeps of a command's arguments. A sign-in answer (an API key, terminal
/// input) and a set_provider_instance with environment values carry secrets: only a keyed
/// digest is kept, enough to tell a retry from a different request.
pub(super) fn dedupe_args(frame: &Command) -> Value {
    // Defense-in-depth (docs/structure/71 I-3): secret commands bypass the dedupe cache altogether
    // and must never even be serialized into a temporary JSON value here.
    if matches!(
        frame,
        Command::AnswerSecretRequest { .. }
            | Command::OpenSecretIntake { .. }
            | Command::AnswerSecretEnvelope { .. }
            | Command::RemoteVault { .. }
            | Command::MachineCheck { .. }
            | Command::SecretProviders { .. }
            | Command::ListSecrets { .. }
            | Command::CreateSecret { .. }
            | Command::RotateSecret { .. }
            | Command::RevokeSecret { .. }
            | Command::SlackChannel { .. }
            | Command::BotChannel { .. }
            | Command::ProactiveAction { .. }
    ) {
        return Value::Null;
    }
    let args = args_of(frame);
    let secret = match frame {
        // A sign-in answer, or the address a browser came back to (it holds the sign-in code).
        Command::ProviderAuthRespond { .. } | Command::ProviderAuthComplete { .. } => true,
        // A file save (lane P3-F): the cache never keeps the file's contents, only a digest.
        Command::WorkspaceWriteFile { .. } => true,
        // Environment values and secret config keys (e.g. Antigravity apiKey, OpenCode
        // serverPassword) are write-only secrets.
        Command::SetProviderInstance {
            driver,
            environment,
            config,
            ..
        } => {
            environment.iter().any(|e| e.value.is_some())
                || config.0.iter().any(|(k, v)| {
                    v.is_some()
                        && (crate::providers::settings::is_secret_config_key(driver, k)
                            || matches!(
                                k.as_str(),
                                crate::providers::settings::API_KEY
                                    | crate::providers::settings::SERVER_PASSWORD
                            ))
                })
        }
        // External MCP server upserts carry write-only env/header secrets: digest only.
        Command::UpsertMcpServer { .. } => true,
        // SSH host prepare may carry a Pen 2 join code secret: digest only.
        Command::SshHostPrepare {
            join_code: Some(_), ..
        } => true,
        // Machine join invite carries a single-use Pen 2 join token secret: digest only.
        Command::MachineJoinInvite { .. } => true,
        _ => false,
    };
    if secret { digest_of(&args) } else { args }
}

/// SHA-256 over a random per-process key and the arguments: a short answer (such as y) cannot be
/// recovered from the cache by trying candidates.
pub(super) fn digest_of(args: &Value) -> Value {
    use rand::RngCore;
    use sha2::Digest;
    static KEY: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    let key = KEY.get_or_init(|| {
        let mut key = [0u8; 32];
        rand::rng().fill_bytes(&mut key);
        key
    });
    let mut hasher = sha2::Sha256::new();
    hasher.update(key);
    hasher.update(serde_json::to_vec(args).unwrap_or_default());
    Value::String(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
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

/// A file save's reply without its path, for the dedupe cache.
#[allow(clippy::result_large_err)] // reason: large error type kept as is, moved unchanged from core/commands.rs
pub(super) fn without_saved_path(reply: &CommandReply) -> CommandReply {
    goat2_host_ports::core::command_receipts::without_folder_path(reply.clone()).map(|mut value| {
        if let Some(written) = value.workspace_file_written.as_mut() {
            written.relative_path.clear();
        }
        value
    })
}

/// A cached file save's reply with its path rebuilt from the retry's arguments (the same arguments,
/// so the same path); any other reply unchanged.
#[allow(clippy::result_large_err)] // reason: large error type kept as is, moved unchanged from core/commands.rs
pub(super) fn with_saved_path(reply: CommandReply, frame: &Command) -> CommandReply {
    let Command::WorkspaceWriteFile { relative_path, .. } = frame else {
        let args = serde_json::to_value(frame).unwrap_or_default();
        return goat2_host_ports::core::command_receipts::with_folder_path(reply, &args);
    };
    reply.map(|mut value| {
        if let Some(written) = value.workspace_file_written.as_mut()
            && written.relative_path.is_empty()
        {
            written.relative_path = crate::files::file_io::relative_display(relative_path);
        }
        value
    })
}

/// Rebuild the recent-id table from `input.accepted.clientRequestId` of active and recent
/// threads, so a UI resend after a lost reply is answered from the log.
pub(crate) async fn rebuild_dedupe(host: &Host) {
    let store = host.inner.store.clone();
    let mut cards = store.cards();
    cards.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    let ids: Vec<ThreadId> = cards
        .iter()
        .enumerate()
        .filter(|(i, c)| *i < 50 || c.status != ThreadStatus::Idle)
        // Sequence one is thread.created. It holds no input.accepted to restore.
        .filter(|(_, c)| c.applied_seq > 1)
        .map(|(_, c)| c.id.clone())
        .collect();
    let found = tokio::task::spawn_blocking(move || {
        let mut found = Vec::new();
        for id in ids {
            let Ok(lines) = store.read_after(&id, 0) else {
                continue;
            };
            let mut seen_input = false;
            let mut project_id = None;
            for line in lines {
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
