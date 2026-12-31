//! Control-plane write authorization gate (`settings.write` with per-path policy).
//!
//! Policy per control-plane mutation path:
//! - `environment.settings_update`, `provider.set_enabled`, `provider.set_default`, provider.use,
//!   `provider.check`, `machine.connect`, `appearance.theme_set`, `machine.color_set`,
//!   `skill.set_enabled`:
//!   scope `settings.write`. Inside `RuntimeMode::FullAccess`,
//!   execute directly; outside `full-access`, open a person-only inline dock approval request
//!   (`grant_*`, `RequestKind::Approval`, `RequestOrigin::Engine`) with Approve / Always allow
//!   (person runs only) / Decline and return `SurfaceResult::NeedsHuman` without burning
//!   `clientRequestId`.
//! - `bot.create`, `bot.update`: dedicated single-call scope `bot.write`
//!   (`bot.write:create:<digest>` and `bot.write:update:<botId>:<digest>`). Inside
//!   `RuntimeMode::FullAccess`, executes directly for a run the person stands behind
//!   (`lifted_for_person_full_access`; respecting any prior same-run `Decline`); other runs and
//!   modes require explicit single-call person approval, offer `Accept` /
//!   `Decline` only (never `AcceptForSession`, and never silently covered by a prior
//!   `settings.write` "Always allow"), and name `botId` in the `bot.update` approval prompt.
//! - `goat_apps.manage`: like `bot.create`, with the scope `goat_apps.manage:<digest>` of the exact call. The prompt
//!   says what the call changes, such as the address an app is connected to and the secret that goes there.
//! - `machine.trust`, `machine.forget`, `storage.clean`, the mutating `pen.*` tools, and `workflow.run`
//!   with paths outside its workspace: an isolated scope for the exact target or call, `Accept` /
//!   `Decline` only, never covered by a prior "Always allow". `RuntimeMode::FullAccess` runs them
//!   directly for a run the person stands behind (owner decision 2026-12-31).
//! - `secret.fetch`: an isolated scope for the exact request, `Accept` / `Decline` only. In
//!   a person's full access an explicit ask rule of the secret opens a card. No rule and "use without
//!   asking" run directly. The card names the secret, the method and the host, and
//!   nothing else of the request.
//! - `machine.decommission`: a person approves the exact machine and plan in every runtime mode.

use std::collections::{HashMap, HashSet};

use goat2_contracts::{
    ApprovalDecision, ApprovalOption, InputSource, ItemId, LogEvent, ProviderRequestKind,
    RequestId, RequestKind, RequestOpened, RequestOrigin, RequestOutcome, RunId, RuntimeMode,
    ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};
use goat2_host_secrets::vault::goes_without_card;
use goat2_host_secrets::{ManagedSecretsVault, system_clock};
use tokio::sync::OwnedMutexGuard;

use crate::api::{Caller, ErrorCode, Handoff, NextCall, SurfaceResult};
use crate::core::Host;

const PREFIX: &str = "grant_";
const SETTINGS_WRITE_SCOPE: &str = "settings.write";
const MACHINE_FORGET_SCOPE: &str = "machine.forget";
const BOT_WRITE_SCOPE: &str = "bot.write";
const SECRET_FETCH_SCOPE: &str = "secret.fetch";

mod full_access;

/// The runtime mode as the composer picker names it.
fn runtime_mode_label(mode: &goat2_contracts::RuntimeMode) -> &'static str {
    match mode {
        goat2_contracts::RuntimeMode::ApprovalRequired => "Supervised",
        goat2_contracts::RuntimeMode::AutoAcceptEdits => "Auto-accept edits",
        goat2_contracts::RuntimeMode::Auto => "Auto",
        goat2_contracts::RuntimeMode::FullAccess => "Full access",
        goat2_contracts::RuntimeMode::Unknown(_) => "an unknown mode",
    }
}

#[derive(Debug, Clone)]
struct GatePolicy {
    scope: String,
    full_access_bypass: bool,
    allow_session: bool,
    summary: String,
    detail: String,
    handoff_title: String,
}

impl GatePolicy {
    #[allow(clippy::result_large_err)]
    fn for_call(path: &str, target: Option<&str>) -> Result<Self, SurfaceResult> {
        match path {
            "bot.create" => {
                let Some(digest) = target.map(str::trim).filter(|t| !t.is_empty()) else {
                    return Err(SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_request",
                        "bot.create requires a non-empty gate target.",
                        false,
                    ));
                };
                Ok(Self {
                    scope: format!("{BOT_WRITE_SCOPE}:create:{digest}"),
                    full_access_bypass: true,
                    allow_session: false,
                    summary: "Allow this agent to create a bot?".to_owned(),
                    detail: "The agent wants to create a new bot via bot.create. Approve only if you verified the requested bot configuration; approval applies only to this exact single call.".to_owned(),
                    handoff_title: "Creating a bot needs a person's explicit bot.write approval. GOAT asked them on the needs-you card; call again once they answer.".to_owned(),
                })
            }
            "bot.update" => {
                let Some((bot_id, digest)) = target.and_then(|t| t.split_once(':')) else {
                    return Err(SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_request",
                        "bot.update requires a target formatted as '<botId>:<digest>'.",
                        false,
                    ));
                };
                let bot_id = bot_id.trim();
                let digest = digest.trim();
                if bot_id.is_empty() || digest.is_empty() {
                    return Err(SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_request",
                        "bot.update requires a non-empty botId and digest target.",
                        false,
                    ));
                }
                // #4407: a runtime mode rides after the digest (`<digest>@<mode>`) so the card
                // names the approval policy the person grants the bot.
                // The digest binds this display suffix. A valid node id is never empty.
                let (with_mode, machine_detail) = match digest.split_once("#defaultWorkMachineId=")
                {
                    None => (digest, String::new()),
                    Some((base, "")) => (
                        base,
                        " It clears the bot's default work machine.".to_owned(),
                    ),
                    Some((base, id))
                        if goat2_contracts::execution_machine::is_machine_node_id(id) =>
                    {
                        (
                            base,
                            format!(" It sets the bot's default work machine to '{id}'."),
                        )
                    }
                    Some(_) => {
                        return Err(SurfaceResult::err(
                            ErrorCode::InvalidRequest,
                            "invalid_request",
                            "bot.update names an invalid default work machine.",
                            false,
                        ));
                    }
                };
                let mode = match with_mode.split_once('@') {
                    Some((_, mode)) => {
                        match serde_json::from_value::<goat2_contracts::RuntimeMode>(
                            serde_json::Value::String(mode.to_owned()),
                        )
                        .unwrap_or_else(|_| goat2_contracts::RuntimeMode::Unknown(mode.to_owned()))
                        {
                            goat2_contracts::RuntimeMode::Unknown(_) => {
                                return Err(SurfaceResult::err(
                                    ErrorCode::InvalidRequest,
                                    "invalid_request",
                                    "bot.update names an unknown runtime mode.",
                                    false,
                                ));
                            }
                            known => Some(known),
                        }
                    }
                    None => None,
                };
                let mode_detail = mode
                    .map(|mode| {
                        format!(
                            " It also sets the bot's runtime mode to {}: how its tool calls are approved from now on.",
                            runtime_mode_label(&mode)
                        )
                    })
                    .unwrap_or_default();
                Ok(Self {
                    scope: format!("{BOT_WRITE_SCOPE}:update:{bot_id}:{digest}"),
                    full_access_bypass: true,
                    allow_session: false,
                    summary: "Allow this agent to update bot configuration?".to_owned(),
                    detail: format!(
                        "The agent wants to modify bot '{bot_id}' via bot.update (including any name, purpose, model, face, instructions, or runtime mode changes).{mode_detail}{machine_detail} Approve only if you verified the requested changes."
                    ),
                    handoff_title: format!(
                        "Updating bot '{bot_id}' needs a person's explicit bot.write approval. GOAT asked them on the needs-you card; call again once they answer."
                    ),
                })
            }
            "secret.fetch" => {
                let Some(call) = target
                    .and_then(goat2_host_ports::mcp::secret_fetch::parse_secret_fetch_gate_target)
                else {
                    return Err(SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_request",
                        "secret.fetch requires its checked request.",
                        false,
                    ));
                };
                let (method, host) = (call.method, call.host);
                // Quoted and escaped, so a name cannot pass for the card's own words.
                let secret = format!("{:?}", call.secret);
                Ok(Self {
                    scope: format!("{SECRET_FETCH_SCOPE}:{}", call.digest),
                    // The secret's own rule decides ([may_use_secret_alone]).
                    full_access_bypass: false,
                    allow_session: false,
                    // Always the same title: a Decline earlier in the run is found by it.
                    summary: "Allow this agent to use a saved secret?".to_owned(),
                    detail: format!(
                        "The agent wants to send one {method} request to {host} with the saved secret {secret}. The agent does not see its value. Approve only if you expect this request."
                    ),
                    handoff_title: format!(
                        "Using the saved secret {secret} on {host} needs a person's explicit approval of this exact request. GOAT asked them on the needs-you card; call again with the same arguments once they answer."
                    ),
                })
            }
            "machine.trust" => {
                let Some((pen_node_id, device_id)) = target.and_then(|t| t.split_once(':')) else {
                    return Err(SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_request",
                        "machine.trust requires both penNodeId and deviceId.",
                        false,
                    ));
                };
                if !crate::control::machine::validate_pen_node_id(pen_node_id)
                    || !crate::control::machine::validate_device_id(device_id)
                {
                    return Err(SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_request",
                        "machine.trust requires valid penNodeId and deviceId.",
                        false,
                    ));
                }
                Ok(Self {
                    scope: format!("machine.trust:{pen_node_id}:{device_id}"),
                    full_access_bypass: true,
                    allow_session: false,
                    summary: "Trust changed machine identity?".to_owned(),
                    detail: format!(
                        "The agent wants to bind device '{device_id}' to Pen node '{pen_node_id}' via machine.trust, replacing any previous binding. Approve only if you verified this machine's identity on the alert."
                    ),
                    handoff_title: format!(
                        "Trusting device '{device_id}' with Pen node '{pen_node_id}' needs a person's explicit approval. GOAT asked them on the needs-you card; call again once they answer."
                    ),
                })
            }
            "machine.forget" => {
                let Some(node_id) = target
                    .map(str::trim)
                    .filter(|id| crate::control::machine::validate_device_id(id))
                else {
                    return Err(SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_request",
                        "machine.forget requires a valid nodeId.",
                        false,
                    ));
                };
                Ok(Self {
                    scope: format!("{MACHINE_FORGET_SCOPE}:{node_id}"),
                    full_access_bypass: true,
                    allow_session: false,
                    summary: "Allow this agent to forget a bound machine?".to_owned(),
                    detail: format!(
                        "The agent wants to run {path} to remove bound machine '{node_id}' from this host."
                    ),
                    handoff_title: format!(
                        "Forgetting machine '{node_id}' needs a person's {MACHINE_FORGET_SCOPE} approval for {path}. GOAT asked them on the needs-you card; call again once they answer."
                    ),
                })
            }
            "appearance.theme_set" | "theme.set" => Ok(Self {
                scope: SETTINGS_WRITE_SCOPE.to_owned(),
                full_access_bypass: true,
                allow_session: true,
                summary: "Allow this agent to update the appearance theme?".to_owned(),
                detail: format!(
                    "The agent wants to run {path} to publish or clear this host's environment theme."
                ),
                handoff_title: format!(
                    "This needs a person's {SETTINGS_WRITE_SCOPE} approval for {path}. GOAT asked them on the needs-you card; call again once they answer."
                ),
            }),
            "machine.color_set" => Ok(Self {
                scope: SETTINGS_WRITE_SCOPE.to_owned(),
                full_access_bypass: true,
                allow_session: true,
                summary: "Allow this agent to update the machine accent color?".to_owned(),
                detail: format!(
                    "The agent wants to run {path} to set or clear this machine's accent color."
                ),
                handoff_title: format!(
                    "This needs a person's {SETTINGS_WRITE_SCOPE} approval for {path}. GOAT asked them on the needs-you card; call again once they answer."
                ),
            }),
            "machine.cordon" | "machine.uncordon" | "machine.drain" | "machine.complete_drain" => {
                Ok(Self {
                    scope: SETTINGS_WRITE_SCOPE.to_owned(),
                    full_access_bypass: true,
                    allow_session: true,
                    summary: "Allow this agent to change machine drain state?".to_owned(),
                    detail: format!(
                        "The agent wants to run {path} to update machine cordon or drain state."
                    ),
                    handoff_title: format!(
                        "This needs a person's {SETTINGS_WRITE_SCOPE} approval for {path}. GOAT asked them on the needs-you card; call again once they answer."
                    ),
                })
            }
            // #4437: abort stops a decommission (the safe side): the usual settings.write policy.
            "machine.decommission" if target.is_some_and(|t| t.starts_with("abort:")) => Ok(Self {
                scope: SETTINGS_WRITE_SCOPE.to_owned(),
                full_access_bypass: true,
                allow_session: true,
                summary: "Allow this agent to abort a machine decommission?".to_owned(),
                detail: format!(
                    "The agent wants to run {path} to stop a machine decommission where it is; the machine stays drained."
                ),
                handoff_title: format!(
                    "This needs a person's {SETTINGS_WRITE_SCOPE} approval for {path}. GOAT asked them on the needs-you card; call again once they answer."
                ),
            }),
            // #4437: a decommission drains, wipes and detaches a machine: ALWAYS a person's explicit approval of this
            // exact machine and plan, in every runtime mode (never Always allow).
            "machine.decommission" => {
                // A second line holds the machine's name. It is shown and does not change the scope.
                let (bound, name) = target
                    .map(|t| t.split_once('\n').unwrap_or((t, "")))
                    .unwrap_or_default();
                let Some((node_id, plan)) = bound.split_once('|') else {
                    return Err(SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_request",
                        "machine.decommission requires the machine and its plan.",
                        false,
                    ));
                };
                if !crate::control::machine::validate_device_id(node_id) {
                    return Err(SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_request",
                        "machine.decommission requires a valid machine.",
                        false,
                    ));
                }
                let short: String = node_id.chars().take(8).collect();
                let machine = match name.trim() {
                    "" => format!("'{node_id}'"),
                    name => format!("'{}' ({short})", name.escape_debug()),
                };
                Ok(Self {
                    scope: format!("machine.decommission:{node_id}:{plan}"),
                    full_access_bypass: false,
                    allow_session: false,
                    summary: format!("Decommission machine {machine}?"),
                    detail: format!(
                        "The agent wants to retire this machine: stop its work, then tear it down.\nMachine: {node_id}\nPlan: {plan}\nIf the plan uninstalls it, takes it out of the mesh or forgets it, its OpenCodex links end too. Removed data cannot be restored."
                    ),
                    handoff_title: format!(
                        "Decommissioning {machine} always requires a person's explicit approval. GOAT asked them on the needs-you card; call again with the same arguments once they answer."
                    ),
                })
            }
            // The router's digest binds the (id, token) pairs and clientRequestId, so an approval
            // covers these exact items for this exact call.
            "storage.clean" => {
                let Some((digest, plan)) =
                    target.and_then(|t| t.split_once('|')).filter(|(d, p)| {
                        d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()) && !p.is_empty()
                    })
                else {
                    return Err(SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_request",
                        "storage.clean requires its checked items.",
                        false,
                    ));
                };
                Ok(Self {
                    scope: format!("storage.clean:{digest}"),
                    full_access_bypass: true,
                    allow_session: false,
                    summary: "Delete GOAT storage on this machine?".to_owned(),
                    detail: format!(
                        "The agent wants to run storage.clean to delete {plan}. Deleting cannot be undone. Approve only if these files should go."
                    ),
                    handoff_title: "Deleting GOAT storage requires a person's explicit approval of these exact items. GOAT asked them on the needs-you card; call again with the same arguments once they answer.".to_owned(),
                })
            }
            _ => {
                let spec = goat2_host_ports::mcp::provider_lifecycle::gate_policy_spec(
                    path,
                    target,
                    SETTINGS_WRITE_SCOPE,
                )
                .map_err(|msg| {
                    SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_request", msg, false)
                })?;
                Ok(Self {
                    scope: spec.scope,
                    full_access_bypass: spec.full_access_bypass,
                    allow_session: spec.allow_session,
                    summary: spec.summary,
                    detail: spec.detail,
                    handoff_title: spec.handoff_title,
                })
            }
        }
    }
}

/// Strict single-call scope for an approval requested from inside a `goat_run` code cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeCellGateScope {
    pub lineage_id: String,
    pub step_index: u32,
    pub fingerprint: String,
}

impl CodeCellGateScope {
    pub fn from_active(active: &crate::api::ActiveCodeCellCall) -> Self {
        Self {
            lineage_id: active.lineage_id.clone(),
            step_index: active.step_index,
            fingerprint: active.fingerprint.clone(),
        }
    }
}

/// Request id for one policy scope in one thread and run; retries after a non-decisive close
/// append `_<attempt>`.
pub fn request_id_for_scope(thread: &ThreadId, run: &RunId, scope: &str) -> RequestId {
    RequestId::new(format!(
        "{PREFIX}{}",
        crate::util::stable_id(&[thread.as_str(), "grant", scope, run.as_str()])
    ))
}

/// Request id for one single `goat_run` code-cell call `(lineage_id, step_index, fingerprint)`
/// within one thread, run, and policy scope. Structured `stable_id` parts avoid delimiter
/// collisions and keep code-cell grants completely disjoint from session/run grants.
pub fn request_id_for_code_cell_scope(
    thread: &ThreadId,
    run: &RunId,
    base_scope: &str,
    cell: &CodeCellGateScope,
) -> RequestId {
    let step = cell.step_index.to_string();
    RequestId::new(format!(
        "{PREFIX}{}",
        crate::util::stable_id(&[
            thread.as_str(),
            "grant",
            base_scope,
            "codecell",
            cell.lineage_id.as_str(),
            step.as_str(),
            cell.fingerprint.as_str(),
            run.as_str(),
        ])
    ))
}

pub fn plan_mode_read_only(path: &str) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "plan_mode_read_only",
        format!("Tool '{path}' is blocked because this thread is in Plan mode (read-only)."),
        false,
    )
}

fn attempt_of(base: &RequestId, id: &RequestId) -> Option<u32> {
    let rest = id.as_str().strip_prefix(base.as_str())?;
    if rest.is_empty() {
        Some(0)
    } else {
        let digits = rest.strip_prefix('_')?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse::<u32>().ok().filter(|&n| n > 0)
    }
}

fn attempt_id(base: &RequestId, attempt: u32) -> RequestId {
    if attempt == 0 {
        base.clone()
    } else {
        RequestId::new(format!("{base}_{attempt}"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Standing {
    Allowed,
    Declined,
    Pending(RequestId),
    Ask(RequestId),
}

fn person_runs<'a>(events: impl IntoIterator<Item = &'a LogEvent>) -> HashSet<RunId> {
    let mut inputs = HashSet::new();
    let mut runs = HashSet::new();
    for event in events {
        match event {
            LogEvent::InputAccepted(input) if input.from == InputSource::User => {
                inputs.insert(input.input_id.clone());
            }
            LogEvent::RunStarted(started)
                if !started.input_ids.is_empty()
                    && started.input_ids.iter().all(|i| inputs.contains(i)) =>
            {
                runs.insert(started.run_id.clone());
            }
            _ => {}
        }
    }
    runs
}

fn standing_in(
    events: &[&LogEvent],
    thread: &ThreadId,
    run: &RunId,
    policy: &GatePolicy,
    cell_scope: Option<&CodeCellGateScope>,
) -> Standing {
    if let Some(cell) = cell_scope {
        let base = request_id_for_code_cell_scope(thread, run, &policy.scope, cell);
        let mut requests: HashSet<RequestId> = HashSet::new();
        let mut resolved_ids: HashSet<RequestId> = HashSet::new();
        let mut latest: Option<(u32, Standing)> = None;

        for event in events {
            match event {
                LogEvent::RequestOpened(opened)
                    if opened.origin == Some(RequestOrigin::Engine)
                        && opened.kind == RequestKind::Approval
                        && crate::grants::is_grant_request(&opened.request_id) =>
                {
                    if resolved_ids.contains(&opened.request_id) {
                        continue;
                    }
                    if let Some(n) = attempt_of(&base, &opened.request_id) {
                        requests.insert(opened.request_id.clone());
                        if latest.as_ref().is_none_or(|(m, _)| n > *m) {
                            latest = Some((n, Standing::Pending(opened.request_id.clone())));
                        }
                    }
                }
                LogEvent::RequestResolved(resolved) => {
                    if !requests.remove(&resolved.request_id) {
                        continue;
                    }
                    resolved_ids.insert(resolved.request_id.clone());
                    if let Some(n) = attempt_of(&base, &resolved.request_id)
                        && latest.as_ref().is_some_and(|(m, _)| *m == n)
                    {
                        // Strictly 1-call only (`allow_session = false`): only `Accept` allows.
                        let state = match resolved.outcome {
                            RequestOutcome::Accept => Standing::Allowed,
                            RequestOutcome::Decline => Standing::Declined,
                            _ => Standing::Ask(attempt_id(&base, n.saturating_add(1))),
                        };
                        latest = Some((n, state));
                    }
                }
                _ => {}
            }
        }

        return match latest {
            Some((_, state)) => state,
            None => Standing::Ask(base),
        };
    }

    let person = person_runs(events.iter().copied());
    let mut requests: HashMap<RequestId, RunId> = HashMap::new();
    let mut resolved_ids: HashSet<RequestId> = HashSet::new();
    let mut always = false;
    let mut latest: Option<(u32, Standing)> = None;
    let base = request_id_for_scope(thread, run, &policy.scope);

    for event in events {
        match event {
            LogEvent::RequestOpened(opened)
                if opened.origin == Some(RequestOrigin::Engine)
                    && opened.kind == RequestKind::Approval
                    && crate::grants::is_grant_request(&opened.request_id) =>
            {
                if resolved_ids.contains(&opened.request_id) {
                    continue;
                }
                let Some(opened_run) = &opened.run_id else {
                    continue;
                };
                if attempt_of(
                    &request_id_for_scope(thread, opened_run, &policy.scope),
                    &opened.request_id,
                )
                .is_some()
                {
                    requests
                        .entry(opened.request_id.clone())
                        .or_insert_with(|| opened_run.clone());
                }
                if let Some(n) = attempt_of(&base, &opened.request_id)
                    && latest.as_ref().is_none_or(|(m, _)| n > *m)
                {
                    latest = Some((n, Standing::Pending(opened.request_id.clone())));
                }
            }
            LogEvent::RequestResolved(resolved) => {
                let Some(opened_run) = requests.remove(&resolved.request_id) else {
                    continue;
                };
                resolved_ids.insert(resolved.request_id.clone());
                if policy.allow_session
                    && resolved.outcome == RequestOutcome::AcceptForSession
                    && person.contains(&opened_run)
                {
                    always = true;
                }
                if let Some(n) = attempt_of(&base, &resolved.request_id)
                    && latest.as_ref().is_some_and(|(m, _)| *m == n)
                {
                    let state = match resolved.outcome {
                        RequestOutcome::Accept => Standing::Allowed,
                        RequestOutcome::AcceptForSession if policy.allow_session => {
                            Standing::Allowed
                        }
                        RequestOutcome::Decline => Standing::Declined,
                        _ => Standing::Ask(attempt_id(&base, n.saturating_add(1))),
                    };
                    latest = Some((n, state));
                }
            }
            _ => {}
        }
    }

    if policy.allow_session && always && person.contains(run) {
        return Standing::Allowed;
    }
    match latest {
        Some((_, state)) => state,
        None => Standing::Ask(base),
    }
}

#[allow(clippy::result_large_err)]
fn check_preconditions(host: &Host, caller: &Caller) -> Result<RuntimeMode, SurfaceResult> {
    if !host.caller_live(caller) {
        return Err(no_active_run());
    }
    let Some(card) = host.store().card(&caller.thread_id) else {
        return Err(SurfaceResult::err(
            ErrorCode::NotFound,
            "thread_not_found",
            "calling thread not found",
            false,
        ));
    };
    if card.archived_at.is_some() {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "thread_archived",
            "the calling thread is archived",
            false,
        ));
    }
    if host.card_in_plan_mode(&card) {
        return Err(crate::core::plan_mode_read_only_error(
            "Control-plane write",
        ));
    }
    Ok(card.engine.runtime_mode)
}

fn standing_or_open(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    policy: &GatePolicy,
    active_code_cell: Option<&crate::api::ActiveCodeCellCall>,
) -> Result<Standing, ()> {
    let cell_scope = active_code_cell.map(CodeCellGateScope::from_active);
    let (standing, person_run) = host
        .gate_logs()
        .with_events(host.store().as_ref(), thread, |events| {
            (
                standing_in(events, thread, run, policy, cell_scope.as_ref()),
                person_runs(events.iter().copied()).contains(run),
            )
        })
        .map_err(|_| ())?;
    let Standing::Ask(id) = standing else {
        return Ok(standing);
    };
    let code_cell_approval =
        active_code_cell.map(|ctx| Box::new(host.code_cell_approval_for_request(thread, &id, ctx)));
    // Inside a goat_run code cell, approval is strictly 1-call only (never AcceptForSession).
    let offer_session = active_code_cell.is_none()
        && code_cell_approval.is_none()
        && policy.allow_session
        && person_run;
    let choices = if offer_session {
        "Approve: this run only. Always allow: this thread from now on, in runs a person starts, until revoked. Decline: not in this run."
    } else if !policy.allow_session || code_cell_approval.is_some() {
        "Approve: this exact single call only. Decline: not in this run."
    } else {
        "No person started this run, so an approval counts for this run only. Decline: not in this run."
    };
    let reason = format!("{} {choices}", policy.detail);
    let mut options = vec![ApprovalOption {
        decision: ApprovalDecision::Accept,
        label: "Approve".to_owned(),
        warning: None,
    }];
    if offer_session {
        options.push(ApprovalOption {
            decision: ApprovalDecision::AcceptForSession,
            label: "Always allow".to_owned(),
            warning: None,
        });
    }
    options.push(ApprovalOption {
        decision: ApprovalDecision::Decline,
        label: "Decline".to_owned(),
        warning: None,
    });
    let now = crate::util::now_rfc3339();
    let item = TurnItem {
        id: ItemId::new(id.to_string()),
        thread_id: thread.clone(),
        run_id: Some(run.clone()),
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 0,
        status: TurnItemStatus::Waiting,
        title: Some(policy.summary.clone()),
        started_at: Some(now.clone()),
        completed_at: None,
        updated_at: now,
        body: TurnItemBody::ApprovalRequest {
            request_id: id.clone(),
            request_kind: ProviderRequestKind::Permission,
            prompt: Some(policy.summary.clone()),
            reason: Some(reason.clone()),
            options: Some(options),
            exact: false,
        },
    };
    let opened = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        opened_at: None,
        computer_use_app: None,
        request_id: id.clone(),
        run_id: Some(run.clone()),
        item_id: None,
        kind: RequestKind::Approval,
        summary: policy.summary.clone(),
        context: Some(reason),
        options: None,
        recommended: None,
        item: Some(Box::new(item)),
        origin: Some(RequestOrigin::Engine),
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval,
    };
    host.append(thread, vec![LogEvent::RequestOpened(opened)])
        .map_err(|e| {
            tracing::warn!(target: "goat2_host::control", "control write approval request not opened: {e}");
        })?;
    Ok(Standing::Pending(id))
}

/// Whether the caller's run may still write: it is live, its thread is not archived and not in Plan mode. For a write a
/// person approved in another way than this gate. Answers with the run fence, which nobody holds while a command or
/// another machine answers.
#[allow(clippy::result_large_err)] // reason: the SurfaceResult goes back to the MCP caller unchanged
pub async fn check_live_write(
    host: &Host,
    caller: &Caller,
    path: &str,
) -> Result<OwnedMutexGuard<()>, SurfaceResult> {
    let fenced = host.fence_lock(&caller.thread_id).lock_owned().await;
    check_preconditions(host, caller)?;
    if host.is_thread_in_plan_mode(&caller.thread_id) {
        return Err(plan_mode_read_only(path));
    }
    Ok(fenced)
}

/// Acquires the thread's run fence and verifies control-plane write authorization under that fence.
/// Returns the held fence guard on authorization so the caller's write commits atomically within
/// the active run.
#[allow(clippy::result_large_err)]
pub async fn fence_and_authorize_write(
    host: &Host,
    caller: &Caller,
    path: &str,
    target: Option<&str>,
) -> Result<OwnedMutexGuard<()>, SurfaceResult> {
    let passed = fence_and_authorize(host, caller, path, target).await;
    passed.map(|(fenced, _)| fenced)
}

/// [fence_and_authorize_write], and whether nobody was asked because the owner of the secret lets agents use it.
#[allow(clippy::result_large_err)] // reason: the SurfaceResult goes back to the MCP caller unchanged
pub async fn fence_and_authorize(
    host: &Host,
    caller: &Caller,
    path: &str,
    target: Option<&str>,
) -> Result<(OwnedMutexGuard<()>, bool), SurfaceResult> {
    // Capture task-local Code Mode call context BEFORE spawning blocking work so concurrent outer
    // calls on the same thread never inherit it, and scope approvals strictly to this single call
    // `(lineage_id, step_index, fingerprint)` with `allow_session = false` without mutating
    // `policy.scope`.
    let active_code_cell = crate::mcp::code_run::current_active_code_cell();
    let policy = GatePolicy::for_call(path, target)?;
    let fenced = host.fence_lock(&caller.thread_id).lock_owned().await;
    let runtime_mode = check_preconditions(host, caller)?;
    let turn_key = format!("{}:{}", caller.thread_id, caller.run_id);
    let runtime_mode = crate::control::exec_approval::global_control_exec_policy_gate()
        .effective_turn_mode(&turn_key, &runtime_mode);
    if host.is_thread_in_plan_mode(&caller.thread_id) {
        return Err(plan_mode_read_only(path));
    }
    if policy.full_access_bypass
        && matches!(runtime_mode, RuntimeMode::FullAccess)
        && (!full_access::lifted_for_person(path, target)
            || crate::grants::full_access_person_run(host, caller).await)
    {
        return Ok((
            full_access::shortcut(host, caller, path, &policy, fenced).await?,
            false,
        ));
    }

    if path == "secret.fetch"
        && matches!(runtime_mode, RuntimeMode::FullAccess)
        && may_use_secret_alone(host, caller, target).await
    {
        let passed = full_access::shortcut(host, caller, path, &policy, fenced).await?;
        // The owner can change the rule while the log was read.
        if may_use_secret_alone(host, caller, target).await {
            return Ok((passed, true));
        }
        return Err(crate::grants::mode_changed());
    }

    let cloned_host = host.clone();
    let thread = caller.thread_id.clone();
    let run = caller.run_id.clone();
    let policy_for_task = policy.clone();
    let active_for_task = active_code_cell.clone();
    let (fenced, standing) = tokio::task::spawn_blocking(move || {
        let standing = standing_or_open(
            &cloned_host,
            &thread,
            &run,
            &policy_for_task,
            active_for_task.as_ref(),
        );
        (fenced, standing)
    })
    .await
    .map_err(|_| unavailable())?;
    let standing = standing.map_err(|_| unavailable())?;

    match standing {
        Standing::Allowed => Ok((fenced, false)),
        Standing::Declined => Err(declined(&policy.scope)),
        Standing::Pending(id) | Standing::Ask(id) => {
            Err(needs_human(&id, path, &policy.handoff_title))
        }
    }
}

/// Whether this agent uses the secret of this request without a card: a person stands behind its full-access run, and the
/// owner's rule for the secret allows it (owner 2026-12-31). The Vault fence is not needed.
async fn may_use_secret_alone(host: &Host, caller: &Caller, target: Option<&str>) -> bool {
    if !crate::grants::full_access_person_run(host, caller).await {
        return false;
    }
    let dir = host.options().data_dir.join("secrets");
    let target = target.map(str::to_owned);
    let allowed = tokio::task::spawn_blocking(move || owner_allows_alone(&dir, target.as_deref()));
    allowed.await.unwrap_or(false)
}

/// Whether the owner lets agents use the secret of this request without asking, by its sealed rule.
fn owner_allows_alone(secrets_dir: &std::path::Path, target: Option<&str>) -> bool {
    target
        .and_then(goat2_host_ports::mcp::secret_fetch::parse_secret_fetch_gate_target)
        .and_then(|target| {
            let vault = ManagedSecretsVault::open(secrets_dir, system_clock()).ok()?;
            vault.agent_access(target.secret).ok()
        })
        .is_some_and(|rule| goes_without_card(rule.as_ref()))
}

/// Pre-key authorization check for control-plane mutations.
#[allow(clippy::result_large_err)] // reason: the SurfaceResult goes back to the MCP caller unchanged
pub async fn authorize_control_write(
    host: &Host,
    caller: &Caller,
    path: &str,
    target: Option<&str>,
) -> Result<(), SurfaceResult> {
    use crate::control::remote_settings as rs;
    use goat2_host_ports::mcp::provider_lifecycle::{ParsedGateTarget as P, parse_gate_target};
    let resolved = match parse_gate_target(target) {
        P::Plain(t) => t.map(str::to_owned),
        P::McpHost(h) => rs::resolve_target(host, Some(h))?.map(|m| rs::gate_target(&m)),
        P::InstanceMcpHost { instance, host: h } => {
            Some(rs::resolve_target(host, Some(h))?.map_or_else(
                || format!("instance:{instance}"),
                |m| format!("instance:{instance}|{}", rs::gate_target(&m)),
            ))
        }
        P::RemoveInstanceMcpHost { instance, host: h } => {
            Some(rs::resolve_target(host, Some(h))?.map_or_else(
                || format!("remove:instance:{instance}"),
                |m| format!("remove:instance:{instance}|{}", rs::gate_target(&m)),
            ))
        }
        P::AsideMcpHost { instance, host: h } => {
            Some(rs::resolve_target(host, Some(h))?.map_or_else(
                || format!("aside:local:{instance}"),
                |m| format!("aside:{}:{instance}", m.node_id),
            ))
        }
    };
    fence_and_authorize_write(host, caller, path, resolved.as_deref())
        .await
        .map(|_fenced| ())
}

fn no_active_run() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::FailedPrecondition,
        "no_active_run",
        "the calling run has ended, so nothing was written",
        false,
    )
}

fn declined(scope: &str) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "capability_denied",
        format!("A person declined {scope} for this run. Ask again in a later run."),
        false,
    )
}

fn needs_human(id: &RequestId, path: &str, title: &str) -> SurfaceResult {
    SurfaceResult::NeedsHuman {
        handoff: Handoff {
            handoff_id: id.to_string(),
            approval: None,
            kind: "approval".to_owned(),
            title: title.to_owned(),
            state: "pending".to_owned(),
            expires_at: None,
            target_path: path.to_owned(),
        },
        next: Some(NextCall {
            after: "approval".to_owned(),
            path: path.to_owned(),
            args: None,
        }),
        cell_abort: None,
    }
}

fn unavailable() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Unavailable,
        "unavailable",
        "The control-plane approval could not be checked; nothing ran. Try again.",
        true,
    )
}

#[cfg(test)]
mod view_tests;
