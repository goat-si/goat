//! Durable bot proposals, adapted from GOAT 1 channelBotProposals.ts @ 916b5ccc1b2.
use crate::api::{BotProposeArgs, Caller, CardUpdate, ErrorCode, SurfaceResult};
use crate::core::Host;
use chrono::Duration;
use goat2_contracts::{
    BotFace, BotId, BotProposal, BotProposalStatus, BotRole, CommandError, CommandValue, ThreadKind,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::sync::Arc;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    request_hash: String,
    proposal: BotProposal,
}

fn path(host: &Host) -> std::path::PathBuf {
    // The registry reads every JSON file immediately inside bots/ as a bot profile.
    host.options().data_dir.join("bots/proposals/store.json")
}
fn read(host: &Host) -> Result<Vec<Entry>, String> {
    match std::fs::read(path(host)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.to_string()),
    }
}
fn save(host: &Host, entries: &[Entry]) -> Result<(), String> {
    let path = path(host);
    std::fs::create_dir_all(path.parent().expect("proposal directory"))
        .map_err(|e| e.to_string())?;
    #[cfg(unix)]
    std::fs::File::open(
        path.parent()
            .expect("proposal directory")
            .parent()
            .expect("bots directory"),
    )
    .and_then(|dir| dir.sync_all())
    .map_err(|e| e.to_string())?;
    let tmp = path.with_extension(format!("{}.tmp", crate::util::new_id("w")));
    let bytes = serde_json::to_vec_pretty(entries).map_err(|e| e.to_string())?;
    (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, &path)?;
        #[cfg(unix)]
        std::fs::File::open(path.parent().expect("proposal directory"))?.sync_all()?;
        Ok(())
    })()
    .inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
    .map_err(|e| e.to_string())
}
fn publish(host: &Host, proposal: &BotProposal) {
    let _ = host
        .inner
        .cards_tx
        .send(CardUpdate::BotProposalChanged(Arc::new(proposal.clone())));
}
fn sweep(host: &Host, entries: &mut [Entry]) -> Result<(), String> {
    let now = (host.options().proposal_clock)();
    let mut changed = Vec::new();
    for entry in entries.iter_mut() {
        if entry.proposal.status == BotProposalStatus::Pending {
            let expiry = chrono::DateTime::parse_from_rfc3339(&entry.proposal.expires_at)
                .map_err(|e| e.to_string())?;
            if expiry <= now {
                entry.proposal.status = BotProposalStatus::Expired;
                changed.push(entry.proposal.clone());
            }
        }
    }
    if !changed.is_empty() {
        save(host, entries)?;
        for proposal in changed {
            tracing::info!(proposal_id = %proposal.proposal_id, "bot proposal expired");
            publish(host, &proposal);
        }
    }
    Ok(())
}
fn command_err(code: ErrorCode, reason: &str, message: impl Into<String>) -> CommandError {
    CommandError {
        code,
        reason: reason.into(),
        message: message.into(),
        retryable: false,
        details: None,
    }
}
fn internal(e: String) -> CommandError {
    command_err(ErrorCode::Internal, "internal", e)
}

fn disabled() -> CommandError {
    command_err(
        ErrorCode::Unavailable,
        "not_available",
        "bot proposals are disabled",
    )
}

fn create_accepted(
    host: &Host,
    proposal: &BotProposal,
) -> Result<goat2_contracts::BotProfile, String> {
    let id = proposal
        .bot_id
        .clone()
        .ok_or_else(|| "accepted proposal has no bot ID".to_owned())?;
    super::registry::create_bot_with_id(
        host,
        id,
        proposal.name.clone(),
        proposal.purpose.clone(),
        proposal.face.clone(),
        super::registry::initial_main_bot_selection(host),
        BotRole::Member,
        proposal.instructions.clone(),
    )
    .map_err(|e| e.to_string())
}

fn reconcile_accepted_entries(host: &Host, entries: &[Entry]) -> usize {
    let mut recovered = 0usize;
    for entry in entries {
        if entry.proposal.status != BotProposalStatus::Accepted {
            continue;
        }
        let Some(bot_id) = entry.proposal.bot_id.as_ref() else {
            continue;
        };
        if host.bot(bot_id).is_some() {
            continue;
        }
        match create_accepted(host, &entry.proposal) {
            Ok(profile) => {
                recovered += 1;
                tracing::info!(
                    proposal_id = %entry.proposal.proposal_id,
                    bot_id = %profile.bot_id,
                    "reconciled accepted bot proposal missing from registry"
                );
            }
            Err(err) => {
                tracing::warn!(
                    proposal_id = %entry.proposal.proposal_id,
                    bot_id = %bot_id,
                    %err,
                    "failed to reconcile accepted bot proposal"
                );
            }
        }
    }
    if recovered > 0 {
        super::models::request(host);
    }
    recovered
}

/// Completes bot creation for any durably `Accepted` proposal whose bot is absent from the
/// registry (e.g. after a crash between `save()` and `create_accepted()`).
pub(crate) async fn reconcile_accepted(host: &Host) -> Result<usize, String> {
    if !host.options().bot_proposals_enabled {
        return Ok(0);
    }
    let _guard = host.inner.bot.proposals_lock.lock().await;
    let entries = read(host)?;
    Ok(reconcile_accepted_entries(host, &entries))
}

/// Lightweight startup hook: if a durable proposals store exists, reconcile any orphaned
/// `Accepted` proposals whose bot creation was interrupted prior to restart.
pub(crate) fn start(host: &Host) {
    if !host.options().bot_proposals_enabled || !path(host).exists() {
        return;
    }
    let h = host.clone();
    let task = tokio::spawn(async move {
        if let Err(err) = reconcile_accepted(&h).await {
            tracing::warn!(%err, "startup bot proposal reconciliation failed");
        }
    });
    host.track(&task);
}

pub(crate) async fn expire(host: &Host) -> Result<(), String> {
    let _guard = host.inner.bot.proposals_lock.lock().await;
    let mut entries = read(host)?;
    sweep(host, &mut entries)?;
    let _ = reconcile_accepted_entries(host, &entries);
    Ok(())
}

#[allow(clippy::result_large_err)]
pub(crate) async fn propose(host: &Host, caller: &Caller, args: BotProposeArgs) -> SurfaceResult {
    if !host.options().bot_proposals_enabled {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_available",
            "bot proposals are disabled",
            false,
        );
    }
    if caller.kind != ThreadKind::Bot
        || super::registry::bot_of_thread(host, &caller.thread_id)
            .is_none_or(|b| b.archived_at.is_some())
    {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_a_bot",
            "only bot threads can propose bots",
            false,
        );
    }
    let name = args.name.trim();
    let reason = args.reason.trim();
    if goat2_host_ports::mcp::control_extended::validate_bot_name(name).is_err()
        || goat2_host_ports::mcp::control_extended::validate_bot_purpose(&args.purpose).is_err()
        || reason.is_empty()
        || reason.chars().count() > 1000
        || !goat2_host_ports::mcp::control_extended::valid_id(&args.client_request_id)
        || args.instructions.as_deref().is_some_and(|value| {
            goat2_host_ports::mcp::control_extended::validate_bot_instructions(value).is_err()
        })
    {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_input",
            "invalid proposal fields",
            false,
        );
    }
    let face = args.face.unwrap_or(BotFace {
        shape: "squircle".into(),
        color: "zinc".into(),
        goat: false,
    });
    if let Err(error) = goat2_host_ports::mcp::control_extended::validate_bot_face(&face, None) {
        return error;
    }
    let request_hash = request_hash(caller, &args.client_request_id);
    let _guard = host.inner.bot.proposals_lock.lock().await;
    let result = (|| -> Result<String, CommandError> {
        let mut entries = read(host).map_err(internal)?;
        sweep(host, &mut entries).map_err(internal)?;
        let now = (host.options().proposal_clock)();
        let previous_len = entries.len();
        for entry in &entries {
            chrono::DateTime::parse_from_rfc3339(&entry.proposal.expires_at)
                .map_err(|e| internal(e.to_string()))?;
        }
        entries.retain(|e| {
            chrono::DateTime::parse_from_rfc3339(&e.proposal.expires_at).expect("validated expiry")
                > now
        });
        if entries.len() != previous_len {
            save(host, &entries).map_err(internal)?;
        }
        if let Some(old) = entries.iter().find(|e| e.request_hash == request_hash) {
            let p = &old.proposal;
            if p.name != name
                || p.face != face
                || p.purpose != args.purpose
                || p.instructions != args.instructions
                || p.reason != reason
            {
                return Err(command_err(
                    ErrorCode::Conflict,
                    "idempotency_conflict",
                    "proposal fields changed",
                ));
            }
            return Ok(p.proposal_id.clone());
        }
        if entries.len() >= 50 {
            return Err(command_err(
                ErrorCode::ResourceExhausted,
                "bot_limit",
                "too many bot proposals",
            ));
        }
        let proposal = BotProposal {
            proposal_id: crate::util::new_token(),
            name: name.into(),
            face,
            purpose: args.purpose,
            instructions: args.instructions,
            reason: reason.into(),
            expires_at: (now + Duration::days(7))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            status: BotProposalStatus::Pending,
            bot_id: None,
        };
        let id = proposal.proposal_id.clone();
        entries.push(Entry {
            request_hash,
            proposal: proposal.clone(),
        });
        save(host, &entries).map_err(internal)?;
        publish(host, &proposal);
        Ok(id)
    })();
    match result {
        Ok(id) => SurfaceResult::ok(serde_json::json!({"proposalId": id})),
        Err(e) => SurfaceResult::err(e.code, e.reason, e.message, e.retryable),
    }
}

pub(crate) async fn list(host: &Host) -> Result<CommandValue, CommandError> {
    if !host.options().bot_proposals_enabled {
        return Err(disabled());
    }
    let _guard = host.inner.bot.proposals_lock.lock().await;
    let mut entries = read(host).map_err(internal)?;
    sweep(host, &mut entries).map_err(internal)?;
    Ok(CommandValue {
        bot_proposals: Some(
            entries
                .into_iter()
                .map(|e| e.proposal)
                .filter(|p| p.status == BotProposalStatus::Pending)
                .collect(),
        ),
        ..Default::default()
    })
}

/// The bot's reconciliation view includes decisions on still-live proposals.
fn request_hash(caller: &Caller, key: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!("{}\0{}", caller.thread_id, key).as_bytes())
    )
}

pub(crate) async fn list_for_bot(
    host: &Host,
    caller: &Caller,
    key: &str,
) -> Result<Vec<BotProposal>, CommandError> {
    if !host.options().bot_proposals_enabled {
        return Err(disabled());
    }
    if !goat2_host_ports::mcp::control_extended::valid_id(key) {
        return Err(command_err(
            ErrorCode::InvalidRequest,
            "invalid_input",
            "invalid request id",
        ));
    }
    let wanted = request_hash(caller, key);
    let _guard = host.inner.bot.proposals_lock.lock().await;
    let mut entries = read(host).map_err(internal)?;
    sweep(host, &mut entries).map_err(internal)?;
    let now = (host.options().proposal_clock)();
    let mut proposals = Vec::new();
    for entry in entries {
        let expires = chrono::DateTime::parse_from_rfc3339(&entry.proposal.expires_at)
            .map_err(|e| internal(e.to_string()))?;
        if expires > now && entry.request_hash == wanted {
            proposals.push(entry.proposal);
        }
    }
    Ok(proposals)
}

pub(crate) async fn resolve(
    host: &Host,
    id: &str,
    accept: bool,
) -> Result<CommandValue, CommandError> {
    if !host.options().bot_proposals_enabled {
        return Err(disabled());
    }
    let _guard = host.inner.bot.proposals_lock.lock().await;
    let mut entries = read(host).map_err(internal)?;
    sweep(host, &mut entries).map_err(internal)?;
    let entry = entries
        .iter_mut()
        .find(|e| e.proposal.proposal_id == id)
        .ok_or_else(|| command_err(ErrorCode::NotFound, "not_found", "proposal not found"))?;
    let p = &mut entry.proposal;
    let wanted = if accept {
        BotProposalStatus::Accepted
    } else {
        BotProposalStatus::Dismissed
    };
    if p.status != BotProposalStatus::Pending && p.status != wanted {
        return Err(command_err(
            ErrorCode::NotFound,
            "not_found",
            "proposal not found",
        ));
    }
    let changed = p.status != wanted;
    if changed {
        // v1 commits the decision with bot creation (channelBotProposals.ts:141-153).
        // Persist first; an interrupted create never allows this decision to be dismissed.
        if accept {
            p.bot_id = Some(BotId::new(format!("bot_proposal_{}", p.proposal_id)));
        }
        p.status = wanted;
        let updated = p.clone();
        save(host, &entries).map_err(internal)?;
        publish(host, &updated);
    } else if accept && p.bot_id.is_none() {
        p.bot_id = Some(BotId::new(format!("bot_proposal_{}", p.proposal_id)));
        save(host, &entries).map_err(internal)?;
    }
    let mut value = CommandValue::default();
    if accept {
        let proposal = entries
            .iter()
            .find(|e| e.proposal.proposal_id == id)
            .expect("proposal retained");
        // If a crash or transient error occurred between `save()` and `create_accepted()`,
        // recover idempotently via `create_accepted` (`create_bot_with_id` is idempotent).
        let existing_profile = if changed {
            None
        } else {
            proposal
                .proposal
                .bot_id
                .as_ref()
                .and_then(|bot_id| host.bot(bot_id))
        };
        let (profile, created_now) = match existing_profile {
            Some(profile) => (profile, false),
            None => (
                create_accepted(host, &proposal.proposal).map_err(internal)?,
                true,
            ),
        };
        if created_now {
            super::models::request(host);
        }
        value.bot_id = Some(profile.bot_id.clone());
        value.thread_id = Some(profile.session_thread_id.clone());
        value.bot = Some(Box::new(profile));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;

    async fn test_host(dir: &std::path::Path) -> Host {
        let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
        let mut opts = HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
        opts.bot_proposals_enabled = true;
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host
    }

    #[tokio::test]
    async fn resolve_recovers_accepted_proposal_when_bot_creation_was_interrupted() {
        let dir = tempfile::tempdir().unwrap();
        let host = test_host(dir.path()).await;
        let main_bot = host.bot(&BotId::new("goat")).expect("main bot");
        let caller = Caller {
            thread_id: main_bot.session_thread_id.clone(),
            run_id: goat2_contracts::RunId::new("run-proposal-recovery"),
            process_generation: 1,
            kind: ThreadKind::Bot,
        };
        let proposed = propose(
            &host,
            &caller,
            BotProposeArgs {
                name: "Recovery Bot".into(),
                purpose: "Verify crash recovery after save".into(),
                reason: "Needed for resilience".into(),
                client_request_id: "req-recovery-1".into(),
                face: None,
                instructions: Some("Be helpful.".into()),
            },
        )
        .await;
        let SurfaceResult::Ok { value, .. } = proposed else {
            panic!("expected SurfaceResult::Ok, got {proposed:?}");
        };
        let proposal_id = value["proposalId"].as_str().unwrap().to_owned();

        // Simulate a crash right after `save()` persisted `status = Accepted` + `bot_id`
        // but before `create_accepted()` created the bot profile in the registry.
        let mut entries = read(&host).unwrap();
        assert_eq!(entries.len(), 1);
        let expected_bot_id = BotId::new(format!("bot_proposal_{proposal_id}"));
        entries[0].proposal.status = BotProposalStatus::Accepted;
        entries[0].proposal.bot_id = Some(expected_bot_id.clone());
        save(&host, &entries).unwrap();
        assert!(
            host.bot(&expected_bot_id).is_none(),
            "bot does not exist yet before recovery"
        );

        // Retrying resolve(accept=true) MUST recover cleanly instead of returning NotFound forever.
        let resolved = resolve(&host, &proposal_id, true)
            .await
            .expect("retry after interrupted accept must recover and create the bot");
        assert_eq!(resolved.bot_id.as_ref(), Some(&expected_bot_id));
        assert!(
            host.bot(&expected_bot_id).is_some(),
            "bot must now exist in registry"
        );

        // A second idempotent retry returns the exact same bot and session thread.
        let resolved_again = resolve(&host, &proposal_id, true).await.unwrap();
        assert_eq!(resolved_again.bot_id, resolved.bot_id);
        assert_eq!(resolved_again.thread_id, resolved.thread_id);

        host.shutdown().await;
    }

    #[tokio::test]
    async fn reconcile_accepted_recovers_orphaned_accepted_proposals() {
        let dir = tempfile::tempdir().unwrap();
        let host = test_host(dir.path()).await;
        let main_bot = host.bot(&BotId::new("goat")).expect("main bot");
        let caller = Caller {
            thread_id: main_bot.session_thread_id.clone(),
            run_id: goat2_contracts::RunId::new("run-proposal-reconcile"),
            process_generation: 1,
            kind: ThreadKind::Bot,
        };
        let proposed = propose(
            &host,
            &caller,
            BotProposeArgs {
                name: "Sweep Bot".into(),
                purpose: "Verify startup/periodic reconciliation".into(),
                reason: "Ensure orphaned proposals recover automatically".into(),
                client_request_id: "req-reconcile-1".into(),
                face: None,
                instructions: None,
            },
        )
        .await;
        let SurfaceResult::Ok { value, .. } = proposed else {
            panic!("expected SurfaceResult::Ok, got {proposed:?}");
        };
        let proposal_id = value["proposalId"].as_str().unwrap().to_owned();
        let expected_bot_id = BotId::new(format!("bot_proposal_{proposal_id}"));

        let mut entries = read(&host).unwrap();
        entries[0].proposal.status = BotProposalStatus::Accepted;
        entries[0].proposal.bot_id = Some(expected_bot_id.clone());
        save(&host, &entries).unwrap();
        assert!(host.bot(&expected_bot_id).is_none());

        let recovered = reconcile_accepted(&host).await.unwrap();
        assert_eq!(recovered, 1);
        assert!(host.bot(&expected_bot_id).is_some());

        // Subsequent sweep is a clean no-op.
        let recovered_again = reconcile_accepted(&host).await.unwrap();
        assert_eq!(recovered_again, 0);

        host.shutdown().await;
    }
}
