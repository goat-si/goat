//! Opt-in thread auto-resume scheduler backed by `LimitAutoResumeQueue` (Spec L1-P2-03).
//!
//! Schedules automatic resumption of usage-limited threads ONLY when the thread has explicitly
//! opted in, waits until the provider's reset timestamp has passed, and re-verifies BOTH account
//! standing and device standing at fire time before dispatching a resume turn.

use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use goat2_contracts::{MachineState, RequestKind, ThreadCard, ThreadId};
use goat2_host_ports::core::usage_limit::{active_usage_limit_request, parse_usage_limit_run_id};
use goat2_host_ports::thread_rules::parse_ms;
use goat2_thread_store::limit_auto_resume::{
    LimitAutoResumeError, LimitAutoResumeHold, LimitAutoResumeQueue, NewLimitAutoResumeHold,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, broadcast};

use crate::api::{CardUpdate, Reason};
use crate::core::Host;
use crate::core::actor::Msg;
use crate::core::actor::usage_limit::AutoResumeOutcome;

/// Persisted opt-in thread set inside the host data directory.
pub const AUTO_RESUME_OPT_IN_FILE: &str = "thread-auto-resume-opt-in.json";
/// Lease duration while verifying standing and dispatching a due auto-resume hold.
pub const AUTO_RESUME_LEASE_TTL_MS: i64 = 30_000;
/// Maximum sleep between wall-clock rechecks (protects against host sleep / lid close).
const WAKE_RECHECK: Duration = Duration::from_secs(30);
/// Transient backoff when standing is temporarily deferred (e.g. remote link reconnecting).
const TRANSIENT_RETRY_BACKOFF_MS: i64 = 30_000;

/// Account standing evaluated freshly at fire time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountStanding {
    Valid,
    DisabledOrPolicyDenied(String),
    PausedOrClosed(String),
    SignedOut(String),
    StillCoolingDown { until_unix_ms: Option<i64> },
}

/// Device / machine standing evaluated freshly at fire time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceStanding {
    Valid,
    HostShuttingDown,
    DeviceRevokedOrDisabled(String),
    RemoteMachineOffline(String),
}

/// Complete fire-time standing inputs for a due auto-resume hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoResumeStandingSnapshot {
    pub opt_in_enabled: bool,
    pub now_unix_ms: i64,
    pub resets_at_unix_ms: i64,
    pub thread_active_and_waiting: bool,
    pub account_standing: AccountStanding,
    pub device_standing: DeviceStanding,
}

/// Outcome of fire-time standing verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StandingDecision {
    Fire,
    Cancel {
        reason: String,
    },
    Defer {
        retry_at_unix_ms: i64,
        reason: String,
    },
}

/// Response returned after toggling per-thread auto-resume opt-in on a host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoResumeToggleStatus {
    pub thread_id: String,
    pub enabled: bool,
    pub scheduled: bool,
    pub resets_at: Option<String>,
}

/// Pure, deterministic fire-time gate: returns [`StandingDecision::Fire`] ONLY when opt-in is
/// enabled, the reset timestamp has passed, the thread is still waiting, and both account and
/// device standing are valid.
pub fn evaluate_fire_standing(snapshot: &AutoResumeStandingSnapshot) -> StandingDecision {
    if !snapshot.opt_in_enabled {
        return StandingDecision::Cancel {
            reason: "thread auto-resume opt-in is off".to_owned(),
        };
    }
    if !snapshot.thread_active_and_waiting {
        return StandingDecision::Cancel {
            reason: "thread is no longer waiting on this usage limit".to_owned(),
        };
    }
    if snapshot.now_unix_ms < snapshot.resets_at_unix_ms {
        return StandingDecision::Defer {
            retry_at_unix_ms: snapshot.resets_at_unix_ms,
            reason: "usage-limit reset timestamp has not passed yet".to_owned(),
        };
    }
    match &snapshot.device_standing {
        DeviceStanding::Valid => {}
        DeviceStanding::HostShuttingDown => {
            return StandingDecision::Defer {
                retry_at_unix_ms: snapshot
                    .now_unix_ms
                    .saturating_add(TRANSIENT_RETRY_BACKOFF_MS),
                reason: "host is shutting down".to_owned(),
            };
        }
        DeviceStanding::DeviceRevokedOrDisabled(why) => {
            return StandingDecision::Cancel {
                reason: format!("device standing invalid: {why}"),
            };
        }
        DeviceStanding::RemoteMachineOffline(why) => {
            return StandingDecision::Defer {
                retry_at_unix_ms: snapshot
                    .now_unix_ms
                    .saturating_add(TRANSIENT_RETRY_BACKOFF_MS),
                reason: format!("remote device offline: {why}"),
            };
        }
    }
    match &snapshot.account_standing {
        AccountStanding::Valid => StandingDecision::Fire,
        AccountStanding::DisabledOrPolicyDenied(why)
        | AccountStanding::PausedOrClosed(why)
        | AccountStanding::SignedOut(why) => StandingDecision::Cancel {
            reason: format!("account standing invalid: {why}"),
        },
        AccountStanding::StillCoolingDown { until_unix_ms } => StandingDecision::Defer {
            retry_at_unix_ms: until_unix_ms
                .filter(|at| *at > snapshot.now_unix_ms)
                .unwrap_or_else(|| {
                    snapshot
                        .now_unix_ms
                        .saturating_add(TRANSIENT_RETRY_BACKOFF_MS)
                }),
            reason: "account is still cooling down".to_owned(),
        },
    }
}

/// Result of processing one claimed hold during a scheduler tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoResumeTickOutcome {
    Resumed {
        thread_id: ThreadId,
    },
    Cancelled {
        thread_id: ThreadId,
        reason: String,
    },
    Deferred {
        thread_id: ThreadId,
        retry_at_unix_ms: i64,
        reason: String,
    },
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OptInFile {
    #[serde(default)]
    threads: BTreeSet<String>,
}

/// Durable per-thread opt-in store (strictly opt-in: default `false` for every thread).
pub struct ThreadAutoResumeOptInStore {
    path: PathBuf,
    threads: BTreeSet<String>,
}

impl ThreadAutoResumeOptInStore {
    pub fn open_in_data_dir(data_dir: &Path) -> Self {
        let path = data_dir.join(AUTO_RESUME_OPT_IN_FILE);
        let threads = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<OptInFile>(&bytes).ok())
            .map(|f| f.threads)
            .unwrap_or_default();
        Self { path, threads }
    }

    pub fn is_opted_in(&self, thread_id: &ThreadId) -> bool {
        self.threads.contains(thread_id.as_str())
    }

    pub fn opted_in_threads(&self) -> Vec<String> {
        self.threads.iter().cloned().collect()
    }

    pub fn set_opted_in(&mut self, thread_id: &ThreadId, enabled: bool) -> std::io::Result<bool> {
        let previous = self.threads.clone();
        let changed = if enabled {
            self.threads.insert(thread_id.as_str().to_owned())
        } else {
            self.threads.remove(thread_id.as_str())
        };
        if changed && let Err(err) = self.save() {
            // Roll back in-memory state so memory never diverges from disk.
            self.threads = previous;
            return Err(err);
        }
        Ok(changed)
    }

    fn save(&self) -> std::io::Result<()> {
        let payload = serde_json::to_vec_pretty(&OptInFile {
            threads: self.threads.clone(),
        })
        .map_err(std::io::Error::other)?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).truncate(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(&payload)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

/// Coordinates opt-in toggles, durable SQLite holds, and fire-time standing checks.
pub struct AutoResumeController {
    queue: LimitAutoResumeQueue,
    opt_in: ThreadAutoResumeOptInStore,
}

impl AutoResumeController {
    pub fn open_in_data_dir(data_dir: &Path) -> Result<Self, LimitAutoResumeError> {
        let mut queue = LimitAutoResumeQueue::open_in_data_dir(data_dir)?;
        let _ = queue.release_all_leases()?;
        let opt_in = ThreadAutoResumeOptInStore::open_in_data_dir(data_dir);
        Ok(Self { queue, opt_in })
    }

    pub fn is_thread_opted_in(&self, thread_id: &ThreadId) -> bool {
        self.opt_in.is_opted_in(thread_id)
    }

    pub fn opted_in_threads(&self) -> Vec<String> {
        self.opt_in.opted_in_threads()
    }

    /// Toggles opt-in for `thread_id`. Persistence errors are returned and never discarded;
    /// turning opt-in off cancels any pending hold immediately.
    pub fn set_thread_opt_in(
        &mut self,
        thread_id: &ThreadId,
        enabled: bool,
    ) -> Result<(), LimitAutoResumeError> {
        self.opt_in
            .set_opted_in(thread_id, enabled)
            .map_err(|err| {
                LimitAutoResumeError::InvalidPayload(format!("failed to persist opt-in: {err}"))
            })?;
        if !enabled {
            let _ = self.queue.cancel_thread(thread_id)?;
        }
        Ok(())
    }

    /// Schedules a durable auto-resume hold ONLY if `thread_id` is opted in.
    pub fn schedule_if_opted_in(
        &mut self,
        hold: NewLimitAutoResumeHold,
    ) -> Result<Option<LimitAutoResumeHold>, LimitAutoResumeError> {
        if !self.opt_in.is_opted_in(&hold.thread_id) {
            return Ok(None);
        }
        self.queue.enqueue(hold).map(Some)
    }

    pub fn cancel_thread(&mut self, thread_id: &ThreadId) -> Result<bool, LimitAutoResumeError> {
        self.queue.cancel_thread(thread_id)
    }

    pub fn next_due_unix_ms(&self) -> Result<Option<i64>, LimitAutoResumeError> {
        self.queue.next_due_unix_ms()
    }

    /// Claims due holds and processes each with a fresh fire-time standing verification.
    pub fn process_due_sync<V, D>(
        &mut self,
        now_unix_ms: i64,
        lease_ttl_ms: i64,
        mut verify: V,
        mut dispatch: D,
    ) -> Result<Vec<AutoResumeTickOutcome>, LimitAutoResumeError>
    where
        V: FnMut(&LimitAutoResumeHold, bool) -> AutoResumeStandingSnapshot,
        D: FnMut(&LimitAutoResumeHold) -> bool,
    {
        let claimed = self.queue.claim_due(now_unix_ms, 64, lease_ttl_ms)?;
        let mut outcomes = Vec::with_capacity(claimed.len());
        for hold in claimed {
            let lease_token = hold.lease_token.as_deref().unwrap_or_default().to_owned();
            let opted_in = self.opt_in.is_opted_in(&hold.thread_id);
            let snapshot = verify(&hold, opted_in);
            match evaluate_fire_standing(&snapshot) {
                StandingDecision::Fire => {
                    if dispatch(&hold) {
                        let _ = self.queue.ack_resumed(&hold.thread_id, &lease_token)?;
                        outcomes.push(AutoResumeTickOutcome::Resumed {
                            thread_id: hold.thread_id,
                        });
                    } else {
                        let retry_at = now_unix_ms.saturating_add(TRANSIENT_RETRY_BACKOFF_MS);
                        let _ = self
                            .queue
                            .nack_retry(&hold.thread_id, &lease_token, retry_at)?;
                        outcomes.push(AutoResumeTickOutcome::Deferred {
                            thread_id: hold.thread_id,
                            retry_at_unix_ms: retry_at,
                            reason: "resume dispatch transiently failed".to_owned(),
                        });
                    }
                }
                StandingDecision::Cancel { reason } => {
                    let _ = self.queue.cancel_thread(&hold.thread_id)?;
                    outcomes.push(AutoResumeTickOutcome::Cancelled {
                        thread_id: hold.thread_id,
                        reason,
                    });
                }
                StandingDecision::Defer {
                    retry_at_unix_ms,
                    reason,
                } => {
                    let _ =
                        self.queue
                            .nack_retry(&hold.thread_id, &lease_token, retry_at_unix_ms)?;
                    outcomes.push(AutoResumeTickOutcome::Deferred {
                        thread_id: hold.thread_id,
                        retry_at_unix_ms,
                        reason,
                    });
                }
            }
        }
        Ok(outcomes)
    }
}

/// Shared runtime handle binding the background auto-resume loop and host HTTP toggle endpoints.
pub struct AutoResumeHandle {
    controller: Mutex<AutoResumeController>,
    wake: Notify,
}

impl AutoResumeHandle {
    pub fn opted_in_threads(&self) -> Vec<String> {
        self.controller
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .opted_in_threads()
    }
}

fn registry() -> &'static Mutex<HashMap<PathBuf, Arc<AutoResumeHandle>>> {
    static HANDLES: OnceLock<Mutex<HashMap<PathBuf, Arc<AutoResumeHandle>>>> = OnceLock::new();
    HANDLES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Opens or reuses the shared [`AutoResumeHandle`] for `data_dir`.
pub fn handle_for_data_dir(data_dir: &Path) -> Result<Arc<AutoResumeHandle>, LimitAutoResumeError> {
    let key = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let mut map = registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(existing) = map.get(&key) {
        return Ok(Arc::clone(existing));
    }
    let controller = AutoResumeController::open_in_data_dir(data_dir)?;
    let handle = Arc::new(AutoResumeHandle {
        controller: Mutex::new(controller),
        wake: Notify::new(),
    });
    map.insert(key, Arc::clone(&handle));
    Ok(handle)
}

/// Lists all thread IDs opted in for auto-resume on `host`.
pub fn list_opted_in_threads_for_host(host: &Host) -> Result<Vec<String>, LimitAutoResumeError> {
    Ok(handle_for_data_dir(&host.options().data_dir)?.opted_in_threads())
}

/// Toggles per-thread auto-resume opt-in on `host`. When enabling on a thread already stopped at
/// a usage limit, schedules its durable hold immediately and wakes the background loop; when
/// disabling, cancels any pending hold immediately.
pub fn set_thread_opt_in_for_host(
    host: &Host,
    thread_id: &ThreadId,
    enabled: bool,
) -> Result<AutoResumeToggleStatus, LimitAutoResumeError> {
    if enabled && host.store().card(thread_id).is_none() {
        return Err(LimitAutoResumeError::InvalidThreadId(format!(
            "thread {} not found",
            thread_id.as_str()
        )));
    }
    let handle = handle_for_data_dir(&host.options().data_dir)?;
    let now = goat2_engine_api::now_ms();
    let (scheduled, resets_at) = {
        let mut ctrl = handle
            .controller
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ctrl.set_thread_opt_in(thread_id, enabled)?;
        if enabled {
            if let Some(card) = host.store().card(thread_id)
                && let Some(hold) = hold_from_card(host, &card, now)
            {
                let resets_at = Some(goat2_engine_api::rfc3339_ms(hold.resets_at_unix_ms));
                let enqueued = ctrl.schedule_if_opted_in(hold)?.is_some();
                (enqueued, resets_at)
            } else {
                (false, None)
            }
        } else {
            (false, None)
        }
    };
    handle.wake.notify_one();
    Ok(AutoResumeToggleStatus {
        thread_id: thread_id.as_str().to_owned(),
        enabled,
        scheduled,
        resets_at,
    })
}

/// Evaluates live account & device standing for a persisted hold against `host`.
pub fn evaluate_live_standing(
    host: &Host,
    hold: &LimitAutoResumeHold,
    opt_in_enabled: bool,
    now_unix_ms: i64,
) -> AutoResumeStandingSnapshot {
    let card = host.store().card(&hold.thread_id);
    let fold = host.store().fold(&hold.thread_id);
    let active_req = fold
        .as_ref()
        .and_then(|f| active_usage_limit_request(&f.open_requests));
    let only_usage_limit_requests = fold.as_ref().is_some_and(|f| {
        !f.open_requests.is_empty()
            && f.open_requests
                .iter()
                .all(|r| r.kind == RequestKind::UsageLimit)
    });
    let thread_active_and_waiting = card.as_ref().is_some_and(|c| {
        c.archived_at.is_none()
            && c.active_run_id.is_none()
            && !host.is_queue_held(&hold.thread_id)
            && only_usage_limit_requests
            && active_req.is_some_and(|req| {
                hold.request_id
                    .as_ref()
                    .is_none_or(|expected| expected == &req.request_id)
            })
    });

    let device_standing = evaluate_device_standing(host, card.as_ref());

    let model = card
        .as_ref()
        .map(|c| c.engine.model_selection.model.as_str());
    let providers = host.provider_registry();
    let account_standing = if let Err((_, msg)) =
        providers.validate_instance_enabled_and_allowed(&hold.provider_instance_id)
    {
        AccountStanding::DisabledOrPolicyDenied(msg)
    } else if let Err(refusal) = providers.check_named_account(&hold.provider_instance_id) {
        AccountStanding::PausedOrClosed(refusal.message)
    } else if let Err(refusal) = providers.check_signed_in(&hold.provider_instance_id) {
        AccountStanding::SignedOut(refusal.message)
    } else if !providers.can_take_over(&hold.provider_instance_id, model) {
        AccountStanding::StillCoolingDown {
            until_unix_ms: None,
        }
    } else {
        AccountStanding::Valid
    };

    AutoResumeStandingSnapshot {
        opt_in_enabled,
        now_unix_ms,
        resets_at_unix_ms: hold.resets_at_unix_ms,
        thread_active_and_waiting,
        account_standing,
        device_standing,
    }
}

fn evaluate_device_standing(host: &Host, card: Option<&ThreadCard>) -> DeviceStanding {
    if host.is_shutting_down() {
        return DeviceStanding::HostShuttingDown;
    }
    let Some(machine) = card.and_then(|c| c.machine.as_ref()) else {
        return DeviceStanding::Valid;
    };
    let node_id = machine.node_id.as_str();
    let drain = goat2_host_core::control::machine::machine_drain_state(host, node_id);
    if !drain.is_accepting_placements() {
        return DeviceStanding::DeviceRevokedOrDisabled(format!(
            "machine {node_id} is {}",
            drain.as_str()
        ));
    }
    let Some(links) = host.mesh_state().pen_links() else {
        return DeviceStanding::RemoteMachineOffline(format!(
            "machine {node_id} has no active Pen service"
        ));
    };
    if !links.is_bound_device(node_id) {
        return DeviceStanding::DeviceRevokedOrDisabled(format!(
            "machine {node_id} binding was revoked"
        ));
    }
    if links.machine_enabled(node_id) == Some(false) {
        return DeviceStanding::DeviceRevokedOrDisabled(format!("machine {node_id} is disabled"));
    }
    let fleet = links.fleet_machines();
    match fleet
        .into_iter()
        .find(|m| m.status.machine.node_id == node_id)
    {
        None => DeviceStanding::DeviceRevokedOrDisabled(format!(
            "machine {node_id} is no longer in fleet"
        )),
        Some(m) if m.status.state != MachineState::Online => DeviceStanding::RemoteMachineOffline(
            format!("machine {node_id} is {:?}", m.status.state),
        ),
        Some(_) => DeviceStanding::Valid,
    }
}

fn hold_from_card(host: &Host, card: &ThreadCard, now_ms: i64) -> Option<NewLimitAutoResumeHold> {
    if card.archived_at.is_some()
        || card.active_run_id.is_some()
        || card
            .needs_you
            .as_ref()
            .is_none_or(|n| n.kind != RequestKind::UsageLimit)
    {
        return None;
    }
    let fold = host.store().fold(&card.id)?;
    let req = active_usage_limit_request(&fold.open_requests)?;
    let resets_at_unix_ms = req.expires_at.as_deref().and_then(parse_ms)?;
    let payload_json = serde_json::json!({
        "requestId": req.request_id.as_str(),
        "expiresAt": req.expires_at,
    })
    .to_string();
    let origin_run_id = req
        .run_id
        .clone()
        .or_else(|| parse_usage_limit_run_id(&req.request_id));
    Some(NewLimitAutoResumeHold {
        thread_id: card.id.clone(),
        run_id: origin_run_id,
        request_id: Some(req.request_id.clone()),
        provider_instance_id: card.engine.provider_instance_id.as_str().to_owned(),
        resets_at_unix_ms,
        enqueued_at_unix_ms: now_ms,
        reason: req.summary.clone(),
        payload_json,
    })
}

/// Resumes a verified, opted-in usage-limited thread via `Msg::RetryPreparation(false, ...)`,
/// which replays the stopped run directly without requiring the host-wide
/// `HostSettings.auto_resume_limited_threads` switch to be enabled.
async fn dispatch_resume_to_actor(host: &Host, hold: &LimitAutoResumeHold) -> AutoResumeOutcome {
    let Some(tx) = host.actor(&hold.thread_id) else {
        return AutoResumeOutcome::Done;
    };
    let expected_run_id = hold
        .run_id
        .clone()
        .or_else(|| hold.request_id.as_ref().and_then(parse_usage_limit_run_id));
    let (reply, rx) = tokio::sync::oneshot::channel();
    if tx
        .send(Msg::RetryPreparation(false, expected_run_id, reply))
        .is_err()
    {
        return AutoResumeOutcome::Retry;
    }
    match rx.await {
        Ok(Ok(())) => AutoResumeOutcome::Done,
        Ok(Err(refusal)) => {
            if refusal.passing || matches!(refusal.code, Reason::Internal | Reason::NotAvailable) {
                tracing::warn!(
                    thread = %hold.thread_id,
                    code = ?refusal.code,
                    "opt-in usage-limit auto-resume transiently refused; retrying later"
                );
                AutoResumeOutcome::Retry
            } else {
                AutoResumeOutcome::Done
            }
        }
        Err(_) => AutoResumeOutcome::Retry,
    }
}

/// Spawns the opt-in durable auto-resume loop tracked by `host.track(...)`.
pub fn start(host: &Host) {
    if host.is_shutting_down() {
        return;
    }
    let handle = match handle_for_data_dir(&host.options().data_dir) {
        Ok(handle) => handle,
        Err(err) => {
            tracing::warn!(%err, "opt-in limit auto-resume queue could not be opened");
            return;
        }
    };
    let mut cards_rx = host.subscribe_card_updates();
    let host_clone = host.clone();
    let task = tokio::spawn(async move {
        {
            let now = goat2_engine_api::now_ms();
            let mut ctrl = handle
                .controller
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for card in host_clone.store().cards() {
                if let Some(hold) = hold_from_card(&host_clone, &card, now) {
                    let _ = ctrl.schedule_if_opted_in(hold);
                }
            }
        }
        loop {
            if host_clone.is_shutting_down() {
                return;
            }
            let next_due = handle
                .controller
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .next_due_unix_ms()
                .ok()
                .flatten();
            let sleep = next_due.map(|due| {
                let wait =
                    u64::try_from(due.saturating_sub(goat2_engine_api::now_ms())).unwrap_or(0);
                tokio::time::sleep(Duration::from_millis(wait).min(WAKE_RECHECK))
            });
            tokio::select! {
                () = handle.wake.notified() => {}
                msg = cards_rx.recv() => match msg {
                    Ok(CardUpdate::Changed(card)) => {
                        let now = goat2_engine_api::now_ms();
                        let mut ctrl = handle.controller.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        if let Some(hold) = hold_from_card(&host_clone, &card, now) {
                            let _ = ctrl.schedule_if_opted_in(hold);
                        } else {
                            let _ = ctrl.cancel_thread(&card.id);
                        }
                    }
                    Ok(CardUpdate::Removed { thread_id, .. }) => {
                        let mut ctrl = handle.controller.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        let _ = ctrl.set_thread_opt_in(&thread_id, false);
                    }
                    Ok(CardUpdate::Reset(_)) | Err(broadcast::error::RecvError::Lagged(_)) => {
                        let now = goat2_engine_api::now_ms();
                        let mut ctrl = handle.controller.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        for card in host_clone.store().cards() {
                            if let Some(hold) = hold_from_card(&host_clone, &card, now) {
                                let _ = ctrl.schedule_if_opted_in(hold);
                            } else {
                                let _ = ctrl.cancel_thread(&card.id);
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Closed) => return,
                },
                () = async { sleep.expect("guarded").await }, if sleep.is_some() => {
                    let now = goat2_engine_api::now_ms();
                    let claimed = {
                        let mut ctrl = handle.controller.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        ctrl.queue.claim_due(now, 64, AUTO_RESUME_LEASE_TTL_MS).unwrap_or_default()
                    };
                    for hold in claimed {
                        let lease = hold.lease_token.as_deref().unwrap_or_default().to_owned();
                        let opted_in = handle
                            .controller
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .is_thread_opted_in(&hold.thread_id);
                        let standing = evaluate_live_standing(&host_clone, &hold, opted_in, now);
                        match evaluate_fire_standing(&standing) {
                            StandingDecision::Fire => {
                                match dispatch_resume_to_actor(&host_clone, &hold).await {
                                    AutoResumeOutcome::Done => {
                                        let mut ctrl = handle.controller.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                        let _ = ctrl.queue.ack_resumed(&hold.thread_id, &lease);
                                    }
                                    AutoResumeOutcome::Skip | AutoResumeOutcome::Retry => {
                                        let mut ctrl = handle.controller.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                        let _ = ctrl.queue.nack_retry(
                                            &hold.thread_id,
                                            &lease,
                                            now.saturating_add(TRANSIENT_RETRY_BACKOFF_MS),
                                        );
                                    }
                                }
                            }
                            StandingDecision::Cancel { .. } => {
                                let mut ctrl = handle.controller.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                let _ = ctrl.queue.cancel_thread(&hold.thread_id);
                            }
                            StandingDecision::Defer { retry_at_unix_ms, .. } => {
                                let mut ctrl = handle.controller.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                let _ = ctrl.queue.nack_retry(&hold.thread_id, &lease, retry_at_unix_ms);
                            }
                        }
                    }
                }
            }
        }
    });
    host.track(&task);
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{RequestId, RunId};

    const BASE_TS: i64 = 1_760_000_000_000;

    fn sample_hold(thread_id: &str, resets_at: i64) -> NewLimitAutoResumeHold {
        NewLimitAutoResumeHold {
            thread_id: ThreadId::from(thread_id),
            run_id: Some(RunId::from("run-1")),
            request_id: Some(RequestId::new("req-1")),
            provider_instance_id: "codex".to_owned(),
            resets_at_unix_ms: resets_at,
            enqueued_at_unix_ms: BASE_TS,
            reason: "5-hour usage limit reached".to_owned(),
            payload_json: r#"{"requestId":"req-1"}"#.to_owned(),
        }
    }

    fn valid_snapshot(now_ms: i64, resets_at: i64) -> AutoResumeStandingSnapshot {
        AutoResumeStandingSnapshot {
            opt_in_enabled: true,
            now_unix_ms: now_ms,
            resets_at_unix_ms: resets_at,
            thread_active_and_waiting: true,
            account_standing: AccountStanding::Valid,
            device_standing: DeviceStanding::Valid,
        }
    }

    #[test]
    fn never_schedules_or_fires_when_opt_in_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctrl = AutoResumeController::open_in_data_dir(dir.path()).unwrap();
        let tid = ThreadId::from("thr-opt-out");
        assert!(!ctrl.is_thread_opted_in(&tid));
        assert!(
            ctrl.schedule_if_opted_in(sample_hold("thr-opt-out", BASE_TS + 60_000))
                .unwrap()
                .is_none()
        );

        let mut fired = 0;
        let outcomes = ctrl
            .process_due_sync(
                BASE_TS + 120_000,
                AUTO_RESUME_LEASE_TTL_MS,
                |hold, opt| AutoResumeStandingSnapshot {
                    opt_in_enabled: opt,
                    ..valid_snapshot(BASE_TS + 120_000, hold.resets_at_unix_ms)
                },
                |_| {
                    fired += 1;
                    true
                },
            )
            .unwrap();
        assert_eq!(fired, 0);
        assert!(outcomes.is_empty());
    }

    #[test]
    fn fires_after_reset_when_opt_in_and_account_and_device_standing_are_valid() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctrl = AutoResumeController::open_in_data_dir(dir.path()).unwrap();
        let tid = ThreadId::from("thr-opt-in");
        ctrl.set_thread_opt_in(&tid, true).unwrap();
        let reset_at = BASE_TS + 60_000;
        assert!(
            ctrl.schedule_if_opted_in(sample_hold("thr-opt-in", reset_at))
                .unwrap()
                .is_some()
        );

        let mut fired = 0;
        let early = ctrl
            .process_due_sync(
                reset_at - 1,
                AUTO_RESUME_LEASE_TTL_MS,
                |hold, opt| AutoResumeStandingSnapshot {
                    opt_in_enabled: opt,
                    ..valid_snapshot(reset_at - 1, hold.resets_at_unix_ms)
                },
                |_| {
                    fired += 1;
                    true
                },
            )
            .unwrap();
        assert_eq!(fired, 0);
        assert!(early.is_empty());

        let due = ctrl
            .process_due_sync(
                reset_at,
                AUTO_RESUME_LEASE_TTL_MS,
                |hold, opt| AutoResumeStandingSnapshot {
                    opt_in_enabled: opt,
                    ..valid_snapshot(reset_at, hold.resets_at_unix_ms)
                },
                |_| {
                    fired += 1;
                    true
                },
            )
            .unwrap();
        assert_eq!(fired, 1);
        assert_eq!(due, vec![AutoResumeTickOutcome::Resumed { thread_id: tid }]);
        assert_eq!(ctrl.next_due_unix_ms().unwrap(), None);
    }

    #[test]
    fn refuses_to_fire_and_cancels_when_account_or_device_standing_is_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctrl = AutoResumeController::open_in_data_dir(dir.path()).unwrap();
        let t_acc = ThreadId::from("thr-bad-account");
        let t_dev = ThreadId::from("thr-bad-device");
        ctrl.set_thread_opt_in(&t_acc, true).unwrap();
        ctrl.set_thread_opt_in(&t_dev, true).unwrap();
        let reset_at = BASE_TS + 10_000;
        ctrl.schedule_if_opted_in(sample_hold("thr-bad-account", reset_at))
            .unwrap();
        ctrl.schedule_if_opted_in(sample_hold("thr-bad-device", reset_at))
            .unwrap();

        let mut fired = 0;
        let outcomes = ctrl
            .process_due_sync(
                reset_at + 1_000,
                AUTO_RESUME_LEASE_TTL_MS,
                |hold, opt| {
                    let mut snap = valid_snapshot(reset_at + 1_000, hold.resets_at_unix_ms);
                    snap.opt_in_enabled = opt;
                    if hold.thread_id == t_acc {
                        snap.account_standing = AccountStanding::SignedOut("signed out".into());
                    } else {
                        snap.device_standing =
                            DeviceStanding::DeviceRevokedOrDisabled("revoked".into());
                    }
                    snap
                },
                |_| {
                    fired += 1;
                    true
                },
            )
            .unwrap();
        assert_eq!(fired, 0);
        assert_eq!(outcomes.len(), 2);
        assert!(
            outcomes
                .iter()
                .all(|o| matches!(o, AutoResumeTickOutcome::Cancelled { .. }))
        );
        assert_eq!(ctrl.next_due_unix_ms().unwrap(), None);
    }

    #[test]
    fn turning_opt_in_off_before_fire_cancels_persisted_hold_and_reloads_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctrl = AutoResumeController::open_in_data_dir(dir.path()).unwrap();
        let tid = ThreadId::from("thr-toggle-off");
        ctrl.set_thread_opt_in(&tid, true).unwrap();
        ctrl.schedule_if_opted_in(sample_hold("thr-toggle-off", BASE_TS + 10_000))
            .unwrap();
        assert!(ctrl.next_due_unix_ms().unwrap().is_some());

        ctrl.set_thread_opt_in(&tid, false).unwrap();
        assert!(!ctrl.is_thread_opted_in(&tid));
        assert_eq!(ctrl.next_due_unix_ms().unwrap(), None);

        let reopened = AutoResumeController::open_in_data_dir(dir.path()).unwrap();
        assert!(!reopened.is_thread_opted_in(&tid));
        assert!(reopened.opted_in_threads().is_empty());
    }
}
