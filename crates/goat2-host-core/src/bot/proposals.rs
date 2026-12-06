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

/// The bot proposals switch. On by default since Wave 6 (owner 2026-12-06); an explicit "0",
/// "false", "off" or "no" is the kill switch (read like `GOAT2_BOT_WATCHDOG`).
pub const SWITCH_ENV: &str = "GOAT2_BOT_PROPOSALS";

/// Whether the switch is on in this process's environment ([switch_on]).
pub fn enabled() -> bool {
    switch_on(std::env::var(SWITCH_ENV).ok().as_deref())
}

/// The switch's value read: on when unset, off only for the kill switch values.
pub fn switch_on(value: Option<&str>) -> bool {
    super::watchdog::switch_on(value)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    request_hash: String,
    proposal: BotProposal,
    /// Set in the write that accepts the proposal, cleared once its bot is saved. A crash or a
    /// failed write between the two leaves it set, and the next sweep or accept finishes the bot
    /// ([finish_creations]). A bot deleted after a finished accept is never made again (its entry
    /// has this cleared). Absent in stores written before it: false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    creating: bool,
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
    finish_creations(host, entries)
}

/// Make the bot of every accepted proposal whose creation did not finish. The bot id is fixed per
/// proposal and `create_bot_with_id` returns an existing member bot (and reuses its thread card),
/// so a repeat never makes a second bot or thread. A failure stays marked for the next pass.
fn finish_creations(host: &Host, entries: &mut [Entry]) -> Result<(), String> {
    let mut finished = false;
    for entry in entries.iter_mut().filter(|e| e.creating) {
        match create_accepted(host, &entry.proposal) {
            Ok(_) => {
                entry.creating = false;
                finished = true;
            }
            Err(err) => tracing::warn!(
                proposal_id = %entry.proposal.proposal_id,
                %err,
                "accepted proposal's bot not created yet"
            ),
        }
    }
    if finished {
        save(host, entries)?;
        super::models::request(host);
    }
    Ok(())
}
/// Before a bot is deleted: clear the `creating` mark of the accepted proposal that names it, so a
/// later sweep never makes the deleted bot again ([finish_creations]). A mark left set after a
/// finished accept (its clearing write failed) would otherwise survive the delete. Only proposal
/// bots (`bot_proposal_*`) are looked up; a store that cannot be read or written refuses the
/// delete rather than risk the bot coming back.
pub(crate) async fn forget_creation(host: &Host, bot_id: &BotId) -> Result<(), String> {
    if !bot_id.as_str().starts_with("bot_proposal_") {
        return Ok(());
    }
    let _guard = host.inner.bot.proposals_lock.lock().await;
    let mut entries = read(host)?;
    let mut changed = false;
    for entry in entries
        .iter_mut()
        .filter(|e| e.creating && e.proposal.bot_id.as_ref() == Some(bot_id))
    {
        entry.creating = false;
        changed = true;
    }
    if changed {
        save(host, &entries)?;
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

pub(crate) async fn expire(host: &Host) -> Result<(), String> {
    let _guard = host.inner.bot.proposals_lock.lock().await;
    let mut entries = read(host)?;
    sweep(host, &mut entries)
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
        // An accept whose bot is not made yet stays past its expiry until it is.
        entries.retain(|e| {
            e.creating
                || chrono::DateTime::parse_from_rfc3339(&e.proposal.expires_at)
                    .expect("validated expiry")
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
            creating: false,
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
        // In the same write as Accepted: a crash before the bot is saved leaves it to finish.
        entry.creating = accept;
        save(host, &entries).map_err(internal)?;
        publish(host, &updated);
    }
    let mut value = CommandValue::default();
    if accept {
        let index = entries
            .iter()
            .position(|e| e.proposal.proposal_id == id)
            .expect("proposal retained");
        let profile = if entries[index].creating {
            let profile = create_accepted(host, &entries[index].proposal).map_err(internal)?;
            entries[index].creating = false;
            super::models::request(host);
            // The bot exists; a failed save leaves the mark, and the next pass only clears it.
            if let Err(err) = save(host, &entries) {
                tracing::warn!(proposal_id = %id, %err, "accepted proposal mark not cleared");
            }
            profile
        } else {
            entries[index]
                .proposal
                .bot_id
                .as_ref()
                .and_then(|id| host.bot(id))
                .ok_or_else(|| {
                    command_err(ErrorCode::NotFound, "not_found", "accepted bot not found")
                })?
        };
        value.bot_id = Some(profile.bot_id.clone());
        value.thread_id = Some(profile.session_thread_id.clone());
        value.bot = Some(Box::new(profile));
    }
    Ok(value)
}

#[cfg(test)]
mod switch_tests {
    #[test]
    fn bot_proposals_are_on_by_default_and_off_only_by_the_kill_switch() {
        assert!(super::switch_on(None), "unset: on");
        for on in ["1", "true", "yes", "", "anything"] {
            assert!(super::switch_on(Some(on)), "{on:?}");
        }
        for off in ["0", "false", "OFF", " no "] {
            assert!(!super::switch_on(Some(off)), "{off:?}");
        }
    }
}
