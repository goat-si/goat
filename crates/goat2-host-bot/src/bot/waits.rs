//! Helpers for durable bot waits.

#[cfg(test)]
mod tests;

use crate::bot::HostBots as _;
use std::path::Path;

use goat2_contracts::{BotId, BotProfile, ThreadId};

use crate::{
    api::{Caller, ErrorCode, SurfaceResult, WaitCondition},
    core::Host,
};

// The stored records live in goat2-host-ports, the file and process probes in goat2-host-kit.
use goat2_host_kit::wait_probe::*;
use goat2_host_ports::bot::waits::*;

mod poll;
use poll::*;

struct WaitCaller {
    bot: BotProfile,
    thread: ThreadId,
    worker: Option<ThreadId>,
}

#[allow(clippy::result_large_err)] // reason: the caller API returns the shared surface envelope.
fn resolve_caller(host: &Host, caller: &Caller) -> Result<WaitCaller, SurfaceResult> {
    let thread = caller.thread_id.clone();
    let (bot, worker) = if let Some(bot) = super::registry::bot_of_thread(host, &thread) {
        (bot, None)
    } else {
        let bot = host.store().card(&thread).and_then(|card| {
            super::watchdog::worker_bot(host, &card)
                .and_then(|(id, _)| host.bot(&id))
                .or_else(|| {
                    super::routing::parent_thread_id(host, &card)
                        .and_then(|parent| super::registry::bot_of_thread(host, &parent))
                        .filter(|bot| bot.archived_at.is_some())
                })
        });
        let Some(bot) = bot else {
            return Err(SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_a_bot",
                "only a bot or its worker may use waits",
                false,
            ));
        };
        (bot, Some(thread.clone()))
    };
    if bot.archived_at.is_some() {
        return Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "bot is archived",
            false,
        ));
    }
    Ok(WaitCaller {
        bot,
        thread,
        worker,
    })
}

#[derive(Debug, Clone, Default)]
pub(crate) struct WaitsState {
    entries: Vec<WaitEntry>,
    pending: Vec<PendingWake>,
    loaded: bool,
    #[cfg(test)]
    allow_loopback: bool,
    #[cfg(test)]
    race_hook: Option<fn(&Host)>,
    #[cfg(test)]
    fence_refused: bool,
    #[cfg(test)]
    fence_invalid: bool,
    #[cfg(test)]
    test_home: Option<std::path::PathBuf>,
    #[cfg(test)]
    file_probe_hook: Option<fn(&Path)>,
    #[cfg(test)]
    file_open_hook: Option<fn(&Path)>,
    #[cfg(test)]
    wake_send_hook: Option<fn(&Host, &ThreadId)>,
}

pub(crate) type WakeFence =
    std::sync::Arc<std::sync::Mutex<Option<tokio::sync::OwnedMutexGuard<()>>>>;

struct WakeFenceLease {
    host: Host,
    request: (ThreadId, String),
    slot: WakeFence,
}

impl Drop for WakeFenceLease {
    fn drop(&mut self) {
        {
            let mut fences = self
                .host
                .bot_services()
                .wait_wake_fences
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if fences
                .get(&self.request)
                .is_some_and(|slot| std::sync::Arc::ptr_eq(slot, &self.slot))
            {
                fences.remove(&self.request);
            }
        }
        drop(
            self.slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take(),
        );
    }
}

/// The actor takes ownership of the fence before it admits a wait wake. A timed-out sender can
/// release an unclaimed fence, so an earlier actor message waiting on that fence cannot deadlock.
pub(crate) fn claim_wake_fence(
    host: &Host,
    thread: &ThreadId,
    request: &str,
) -> Option<tokio::sync::OwnedMutexGuard<()>> {
    let slot = host
        .bot_services()
        .wait_wake_fences
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&(thread.clone(), request.to_owned()))?;
    let mut locked = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    locked.take()
}

pub(crate) fn wake_fence_valid(host: &Host, thread: &ThreadId) -> bool {
    #[cfg(test)]
    if host
        .bot_services()
        .waits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .fence_invalid
    {
        return false;
    }
    super::output_still_valid(host, thread).is_ok()
}
#[allow(clippy::needless_update)] // reason: test-only state fields need the default update.
fn load(path: &Path) -> std::io::Result<WaitsState> {
    let (entries, pending) = read_file(path)?;
    Ok(WaitsState {
        entries,
        pending,
        loaded: true,
        ..Default::default()
    })
}

fn save(path: &Path, state: &WaitsState) -> std::io::Result<()> {
    write_file(path, &state.entries, &state.pending)
}

pub(crate) fn start(host: &Host) {
    let mut state = host
        .bot_services()
        .waits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !state.loaded {
        match load(&host.options().data_dir.join("bot-waits.json")) {
            Ok(loaded) => *state = loaded,
            Err(err) => {
                tracing::warn!(target: "goat2_host_core::bot::waits", %err, "bot waits could not be loaded")
            }
        }
    }
    drop(state);
    let host = host.clone();
    let tracked = host.clone();
    let wake = host.bot_services().waits_wake.clone();
    let task = tokio::spawn(async move {
        // P4-B: parked (no timer) while nothing waits; [create_wait] wakes it.
        let mut every = goat2_host_kit::util::GatedInterval::new(
            std::time::Duration::from_millis(LOCAL_POLL_MS),
            wake,
        );
        loop {
            every.tick(|| has_work(&host)).await;
            tick_once(&host, chrono::Utc::now()).await;
        }
    });
    tracked.track(&task);
}

/// Whether the poller has anything to do: a wait to probe or a wake to deliver.
fn has_work(host: &Host) -> bool {
    let state = host
        .bot_services()
        .waits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    state.loaded && (!state.entries.is_empty() || !state.pending.is_empty())
}

pub(crate) fn flush(host: &Host) {
    let state = host
        .bot_services()
        .waits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.loaded
        && let Err(err) = save(&host.options().data_dir.join("bot-waits.json"), &state)
    {
        tracing::warn!(target: "goat2_host_core::bot::waits", %err, "bot waits could not be saved");
    }
}

pub(crate) fn active_wait_count(host: &Host, bot: &BotId) -> usize {
    host.bot_services()
        .waits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entries
        .iter()
        .filter(|entry| &entry.bot_id == bot)
        .count()
}

/// Whether `thread` has an active `bot.wait_until` watch or a pending wake delivery.
/// Fails closed (`true`) when waits have not loaded so an unreadable `bot-waits.json`
/// never causes auto-eviction to delete a thread with an active watch.
pub(crate) fn has_thread_wait(host: &Host, thread: &ThreadId) -> bool {
    let state = host
        .bot_services()
        .waits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !state.loaded {
        return true;
    }
    state
        .entries
        .iter()
        .any(|entry| &entry.thread == thread || entry.worker.as_ref() == Some(thread))
        || state
            .pending
            .iter()
            .any(|wake| wake.effective_thread() == *thread)
}

#[cfg(test)]
pub(crate) fn set_loaded_for_test(host: &Host, loaded: bool) {
    host.bot_services()
        .waits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .loaded = loaded;
}
#[derive(Default)]
struct ProbeResult {
    satisfied: bool,
    saw_text: Option<bool>,
    fingerprint: Option<Fingerprint>,
    start_id: Option<u64>,
    error: Option<String>,
    blocked: Option<String>,
    permission_denied: bool,
}

async fn probe(
    host: &Host,
    policy: super::waits_ssrf::SsrfPolicy,
    condition: &WaitCondition,
    caller: &ThreadId,
    polling: bool,
) -> ProbeResult {
    use super::waits_ssrf::FetchOutcome;
    let mut result = ProbeResult::default();
    match condition {
        WaitCondition::UrlContains { url, text } | WaitCondition::UrlMissing { url, text } => {
            match super::waits_ssrf::fetch(url, policy).await {
                FetchOutcome::Ok { body, .. } => {
                    let found = body.contains(text);
                    result.saw_text = Some(found);
                    result.satisfied =
                        matches!(condition, WaitCondition::UrlContains { .. }) && found;
                }
                FetchOutcome::Blocked { reason } => result.blocked = Some(reason),
                FetchOutcome::Http { status, .. } => result.error = Some(format!("HTTP {status}")),
                FetchOutcome::Network { error } => result.error = Some(error),
            }
        }
        WaitCondition::FileExists { path }
        | WaitCondition::FileMissing { path }
        | WaitCondition::FileChanged { path } => {
            let path = std::path::PathBuf::from(path);
            let data_dir = host.options().data_dir.clone();
            #[cfg(test)]
            let (home, hook, open_hook) = {
                let mut state = host.bot_services().waits.lock().unwrap();
                (
                    state.test_home.clone().or_else(home_dir),
                    state.file_probe_hook.take(),
                    state.file_open_hook.take(),
                )
            };
            #[cfg(not(test))]
            let home = home_dir();
            #[cfg(not(test))]
            let hook: Option<fn(&Path)> = None;
            #[cfg(not(test))]
            let open_hook: Option<fn(&Path)> = None;
            let Some(home) = home else {
                result.permission_denied = true;
                result.error = Some("home directory unavailable".into());
                return result;
            };
            let changed = matches!(condition, WaitCondition::FileChanged { .. });
            let semaphore = host.bot_services().waits_fs.clone();
            let job = async move {
                let permit = semaphore
                    .acquire_owned()
                    .await
                    .map_err(|_| std::io::Error::other("file probe unavailable"))?;
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    observe_file(&path, &data_dir, &home, changed, polling, hook, open_hook)
                })
                .await
                .map_err(|_| std::io::Error::other("file probe failed"))?
            };
            match tokio::time::timeout(std::time::Duration::from_secs(2), job).await {
                Ok(Ok(observation)) => {
                    result.satisfied = match condition {
                        WaitCondition::FileExists { .. } => observation.exists,
                        WaitCondition::FileMissing { .. } => !observation.exists,
                        _ => false,
                    };
                    result.fingerprint = observation.fingerprint;
                }
                Ok(Err(e)) => {
                    result.permission_denied = e.kind() == std::io::ErrorKind::PermissionDenied;
                    result.error = Some(e.to_string());
                }
                Err(_) => result.error = Some("file probe timed out".into()),
            }
        }
        WaitCondition::ProcessGone { pid } => {
            let pid = *pid;
            let semaphore = host.bot_services().waits_fs.clone();
            let job = async move {
                let permit = semaphore
                    .acquire_owned()
                    .await
                    .map_err(|_| std::io::Error::other("process probe unavailable"))?;
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    process_start(pid)
                })
                .await
                .map_err(|_| std::io::Error::other("process probe failed"))?
            };
            match tokio::time::timeout(std::time::Duration::from_secs(2), job).await {
                Ok(Ok(start)) => {
                    result.start_id = start;
                    result.satisfied = start.is_none();
                }
                Ok(Err(e)) => result.error = Some(e.to_string()),
                Err(_) => result.error = Some("process probe timed out".into()),
            }
        }
        WaitCondition::ThreadIdle { thread_id } => {
            if thread_id == caller {
                result.error = Some("cannot wait on caller thread".into());
            } else {
                let thread = thread_id.clone();
                let store = host.store().clone();
                let semaphore = host.bot_services().waits_fs.clone();
                let job = async move {
                    let permit = semaphore
                        .acquire_owned()
                        .await
                        .map_err(|_| std::io::Error::other("thread probe unavailable"))?;
                    tokio::task::spawn_blocking(move || {
                        let _permit = permit;
                        store.card(&thread)
                    })
                    .await
                    .map_err(|_| std::io::Error::other("thread probe failed"))
                };
                match tokio::time::timeout(std::time::Duration::from_secs(2), job).await {
                    Ok(Ok(Some(card))) => result.satisfied = card.active_run_id.is_none(),
                    Ok(Ok(None)) => result.error = Some("thread not found".into()),
                    Ok(Err(e)) => result.error = Some(e.to_string()),
                    Err(_) => result.error = Some("thread probe timed out".into()),
                }
            }
        }
    }
    result
}

fn error(code: ErrorCode, reason: &str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(code, reason, message, false)
}

fn watching(entry: &WaitEntry) -> SurfaceResult {
    let mut value = serde_json::json!({ "state": "watching", "waitId": entry.wait_id, "kind": condition_kind(&entry.condition), "expiresAt": entry.expires_at });
    if matches!(entry.condition, WaitCondition::UrlMissing { .. }) {
        value["sawText"] = entry.saw_text.into();
    }
    SurfaceResult::ok(value)
}

#[allow(clippy::result_large_err)] // reason: keep the same envelope as registration.
fn quota(state: &WaitsState, caller: &WaitCaller) -> Result<(), SurfaceResult> {
    let (exceeded, label) = if state.entries.len() + state.pending.len() >= 50 {
        (true, "host")
    } else if state
        .entries
        .iter()
        .filter(|w| w.bot_id == caller.bot.bot_id)
        .count()
        + state
            .pending
            .iter()
            .filter(|w| w.effective_bot_id() == caller.bot.bot_id)
            .count()
        >= 10
    {
        (true, "bot")
    } else if caller.worker.as_ref().is_some_and(|worker| {
        state
            .entries
            .iter()
            .any(|w| w.worker.as_ref() == Some(worker))
            || state
                .pending
                .iter()
                .any(|w| &w.effective_thread() == worker)
    }) {
        (true, "worker")
    } else {
        (false, "")
    };
    if exceeded {
        Err(error(
            ErrorCode::ResourceExhausted,
            "quota_exceeded",
            format!("{label} wait limit exceeded"),
        ))
    } else {
        Ok(())
    }
}

#[allow(dead_code)]
pub async fn wait_until(
    host: &Host,
    caller: &Caller,
    args: crate::api::BotWaitUntilArgs,
) -> SurfaceResult {
    let who = match resolve_caller(host, caller) {
        Ok(who) => who,
        Err(e) => return e,
    };
    let key = args
        .client_request_id
        .as_deref()
        .map(|key| crate::util::stable_id(&[caller.thread_id.as_str(), "bot.wait_until", key]));
    let policy = {
        let state = host
            .bot_services()
            .waits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !state.loaded {
            return error(
                ErrorCode::Unavailable,
                "waits_unavailable",
                "wait state could not be loaded",
            );
        }
        if let Some(entry) = state
            .entries
            .iter()
            .find(|entry| key.is_some() && entry.idem_key == key)
        {
            return watching(entry);
        }
        #[cfg(test)]
        if state.allow_loopback {
            super::waits_ssrf::SsrfPolicy::AllowLoopbackForTests
        } else {
            super::waits_ssrf::SsrfPolicy::Strict
        }
        #[cfg(not(test))]
        {
            super::waits_ssrf::SsrfPolicy::Strict
        }
    };
    let ttl = match validate_ttl(args.ttl_seconds) {
        Ok(ttl) => ttl,
        Err(e) => return error(ErrorCode::InvalidRequest, "invalid_argument", e),
    };
    if args
        .label
        .as_ref()
        .is_some_and(|label| label.chars().count() > 120)
    {
        return error(
            ErrorCode::InvalidRequest,
            "invalid_argument",
            "label exceeds 120 characters",
        );
    }
    match &args.condition {
        WaitCondition::UrlContains { url, text } | WaitCondition::UrlMissing { url, text } => {
            if url.len() > 2048 {
                return error(
                    ErrorCode::InvalidRequest,
                    "invalid_argument",
                    "URL exceeds 2048 bytes",
                );
            }
            if let Err(e) = validate_text(text) {
                return error(ErrorCode::InvalidRequest, "invalid_argument", e);
            }
            if let Err(e) = super::waits_ssrf::parse_target(url, policy) {
                return error(ErrorCode::PermissionDenied, "ssrf_blocked", e.to_string());
            }
        }
        WaitCondition::FileExists { path }
        | WaitCondition::FileMissing { path }
        | WaitCondition::FileChanged { path } => {
            if path.len() > 4096 {
                return error(
                    ErrorCode::InvalidRequest,
                    "invalid_argument",
                    "path exceeds 4096 bytes",
                );
            }
            if !Path::new(path).is_absolute() {
                return error(
                    ErrorCode::InvalidRequest,
                    "invalid_argument",
                    "path must be absolute",
                );
            }
        }
        _ => {}
    }
    {
        let state = host
            .bot_services()
            .waits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Err(e) = quota(&state, &who) {
            return e;
        }
    }
    let probed = probe(host, policy, &args.condition, &caller.thread_id, false).await;
    if let Some(blocked) = probed.blocked {
        return error(ErrorCode::PermissionDenied, "ssrf_blocked", blocked);
    }
    if probed.permission_denied {
        return error(
            ErrorCode::PermissionDenied,
            "not_allowed",
            probed
                .error
                .unwrap_or_else(|| "file path not allowed".into()),
        );
    }
    if probed.satisfied && !matches!(args.condition, WaitCondition::UrlMissing { .. }) {
        return SurfaceResult::ok(serde_json::json!({"state":"already", "matched":true}));
    }
    if let Some(ref e) = probed.error
        && !matches!(
            args.condition,
            WaitCondition::UrlContains { .. } | WaitCondition::UrlMissing { .. }
        )
    {
        return error(ErrorCode::InvalidRequest, "invalid_argument", e);
    }
    #[cfg(test)]
    {
        let hook = host
            .bot_services()
            .waits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .race_hook
            .take();
        if let Some(hook) = hook {
            hook(host);
        }
    }
    let now = chrono::Utc::now();
    let expires = now + chrono::Duration::seconds(ttl as i64);
    let mut state = host
        .bot_services()
        .waits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if host
        .bot(&who.bot.bot_id)
        .is_none_or(|bot| bot.archived_at.is_some())
        || super::output_still_valid(host, &who.thread).is_err()
        || host
            .store()
            .card(&who.thread)
            .is_none_or(|card| card.active_run_id.as_ref() != Some(&caller.run_id))
    {
        return error(
            ErrorCode::FailedPrecondition,
            "state_changed",
            "caller state changed",
        );
    }
    if let Some(entry) = state
        .entries
        .iter()
        .find(|entry| key.is_some() && entry.idem_key == key)
    {
        return watching(entry);
    }
    if let Err(e) = quota(&state, &who) {
        return e;
    }
    let poll_seconds = if matches!(
        args.condition,
        WaitCondition::UrlContains { .. } | WaitCondition::UrlMissing { .. }
    ) {
        60
    } else {
        5
    };
    let entry = WaitEntry {
        wait_id: crate::util::new_id("wait"),
        bot_id: who.bot.bot_id,
        thread: who.thread,
        worker: who.worker,
        idem_key: key,
        condition: args.condition,
        label: args.label,
        created_at: now.to_rfc3339(),
        expires_at: expires.to_rfc3339(),
        saw_text: probed.saw_text.unwrap_or(false),
        baseline: probed.fingerprint,
        process_start_id: probed.start_id,
        backoff_ms: if poll_seconds == 60 {
            URL_POLL_BASE_MS
        } else {
            0
        },
        next_poll_at: (now + chrono::Duration::seconds(poll_seconds)).to_rfc3339(),
        last_error: probed.error.map(|e| e.chars().take(200).collect()),
        fired_reason: None,
        fired_at: None,
    };
    state.entries.push(entry.clone());
    if let Err(e) = save(&host.options().data_dir.join("bot-waits.json"), &state) {
        state.entries.pop();
        return error(ErrorCode::Unavailable, "waits_unwritable", e.to_string());
    }
    drop(state);
    super::board_collab::work_started(
        host,
        &caller.thread_id,
        Some(&caller.run_id),
        &entry.wait_id,
    );
    host.bot_services().waits_wake.notify_one();
    watching(&entry)
}

fn visible(entry: &WaitEntry, caller: &WaitCaller) -> bool {
    entry.bot_id == caller.bot.bot_id
        && caller
            .worker
            .as_ref()
            .is_none_or(|worker| entry.worker.as_ref() == Some(worker))
}

#[allow(dead_code)]
pub fn list_waits(
    host: &Host,
    caller: &Caller,
    _args: crate::api::BotListWaitsArgs,
) -> SurfaceResult {
    let who = match resolve_caller(host, caller) {
        Ok(who) => who,
        Err(e) => return e,
    };
    let state = host
        .bot_services()
        .waits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !state.loaded {
        return error(
            ErrorCode::Unavailable,
            "waits_unavailable",
            "wait state could not be loaded",
        );
    }
    let waits: Vec<_> = state.entries.iter().filter(|entry| visible(entry, &who)).map(|entry| {
        let mut value = serde_json::json!({ "waitId":entry.wait_id, "kind":condition_kind(&entry.condition), "target":target(&entry.condition), "label":entry.label, "state":"watching", "createdAt":entry.created_at, "expiresAt":entry.expires_at, "nextPollAt":entry.next_poll_at, "lastError":entry.last_error });
        if matches!(entry.condition, WaitCondition::UrlMissing { .. }) { value["sawText"] = entry.saw_text.into(); }
        if let Some(reason) = &entry.fired_reason { value["firedReason"] = reason.clone().into(); value["firedAt"] = serde_json::json!(entry.fired_at); }
        value
    }).collect();
    let pending: Vec<_> = state
        .pending
        .iter()
        .filter(|wake| {
            wake.effective_bot_id() == who.bot.bot_id
                && who
                    .worker
                    .as_ref()
                    .is_none_or(|worker| &wake.effective_thread() == worker)
        })
        .map(|wake| serde_json::json!({ "waitId":wake.effective_wait_id(), "kind":wake.kind, "reason":wake.effective_reason(), "label":wake.label, "target":pending_target(wake), "firedAt":wake.fired_at, "attempts":wake.attempts }))
        .collect();
    SurfaceResult::ok(
        serde_json::json!({ "waits":waits, "pendingWakes":pending.len(), "pendingWakeDetails":pending }),
    )
}

#[allow(dead_code)]
pub fn cancel_wait(
    host: &Host,
    caller: &Caller,
    args: crate::api::BotCancelWaitArgs,
) -> SurfaceResult {
    let who = match resolve_caller(host, caller) {
        Ok(who) => who,
        Err(e) => return e,
    };
    let mut state = host
        .bot_services()
        .waits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !state.loaded {
        return error(
            ErrorCode::Unavailable,
            "waits_unavailable",
            "wait state could not be loaded",
        );
    }
    let Some(index) = state
        .entries
        .iter()
        .position(|entry| entry.wait_id == args.wait_id && visible(entry, &who))
    else {
        return error(ErrorCode::NotFound, "not_found", "wait not found");
    };
    let entry = state.entries.remove(index);
    if let Err(e) = save(&host.options().data_dir.join("bot-waits.json"), &state) {
        state.entries.insert(index, entry);
        return error(ErrorCode::Unavailable, "waits_unwritable", e.to_string());
    }
    drop(state);
    super::board_collab::work_ended(host, &args.wait_id);
    SurfaceResult::ok(serde_json::json!({ "cancelled":true, "waitId":args.wait_id }))
}

/// The exchange that set up the wait `id` was stopped: it wakes nobody.
pub(crate) fn withdraw(host: &Host, id: &str) {
    let mut state =
        (host.bot_services().waits.lock()).unwrap_or_else(std::sync::PoisonError::into_inner);
    let before = state.entries.len() + state.pending.len();
    state.entries.retain(|entry| entry.wait_id != id);
    state.pending.retain(|wake| wake.wait_id != id);
    if state.loaded
        && state.entries.len() + state.pending.len() != before
        && let Err(err) = save(&host.options().data_dir.join("bot-waits.json"), &state)
    {
        tracing::warn!(target: "goat2_host_core::bot::waits", %err, "a withdrawn bot wait could not be saved");
    }
}

/// UI/WS read hook: lists active durable waits and pending wakes, optionally filtered by botId.
#[allow(clippy::result_large_err)] // reason: wire command error envelope
pub fn list_waits_for_ui(
    host: &Host,
    bot_id: Option<&BotId>,
) -> Result<goat2_contracts::BotWaitsSnapshot, crate::api::CommandError> {
    let state = host
        .bot_services()
        .waits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !state.loaded {
        return Err(crate::api::command_error(
            crate::api::Reason::NotAvailable,
            "wait state could not be loaded",
        ));
    }
    let waits = state
        .entries
        .iter()
        .filter(|entry| bot_id.is_none_or(|id| &entry.bot_id == id))
        .map(|entry| goat2_contracts::BotWaitItem {
            wait_id: entry.wait_id.clone(),
            bot_id: entry.bot_id.clone(),
            thread_id: entry.thread.clone(),
            worker_thread_id: entry.worker.clone(),
            kind: condition_kind(&entry.condition).to_owned(),
            target: target(&entry.condition),
            label: entry.label.clone(),
            state: "watching".to_owned(),
            created_at: entry.created_at.clone(),
            expires_at: entry.expires_at.clone(),
            next_poll_at: entry.next_poll_at.clone(),
            last_error: entry.last_error.clone(),
            saw_text: matches!(entry.condition, WaitCondition::UrlMissing { .. })
                .then_some(entry.saw_text),
            fired_reason: entry.fired_reason.clone(),
            fired_at: entry.fired_at.clone(),
        })
        .collect();
    let pending_wakes = state
        .pending
        .iter()
        .filter(|wake| bot_id.is_none_or(|id| &wake.effective_bot_id() == id))
        .map(|wake| goat2_contracts::BotPendingWakeItem {
            wait_id: wake.effective_wait_id(),
            bot_id: wake.effective_bot_id(),
            thread_id: wake.effective_thread(),
            kind: wake.kind.clone(),
            reason: wake.effective_reason(),
            target: pending_target(wake),
            label: wake.label.clone(),
            fired_at: wake.fired_at.clone(),
            attempts: wake.attempts,
        })
        .collect();
    Ok(goat2_contracts::BotWaitsSnapshot {
        waits,
        pending_wakes,
    })
}

/// UI/WS cancel hook: cancels an active durable wait by waitId and persists `bot-waits.json`.
#[allow(clippy::result_large_err)] // reason: wire command error envelope
pub fn cancel_wait_for_ui(
    host: &Host,
    wait_id: &str,
) -> Result<goat2_contracts::BotWaitCancelResult, crate::api::CommandError> {
    let trimmed = wait_id.trim();
    if trimmed.is_empty() {
        return Err(crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            "waitId must be non-empty",
        ));
    }
    let mut state = host
        .bot_services()
        .waits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !state.loaded {
        return Err(crate::api::command_error(
            crate::api::Reason::NotAvailable,
            "wait state could not be loaded",
        ));
    }
    let Some(index) = state
        .entries
        .iter()
        .position(|entry| entry.wait_id == trimmed)
    else {
        return Err(crate::api::CommandError {
            code: goat2_contracts::AgentSurfaceErrorCode::NotFound,
            reason: "not_found".to_owned(),
            message: "wait not found".to_owned(),
            retryable: false,
            details: None,
        });
    };
    let entry = state.entries.remove(index);
    if let Err(e) = save(&host.options().data_dir.join("bot-waits.json"), &state) {
        state.entries.insert(index, entry);
        return Err(crate::api::command_error(
            crate::api::Reason::NotAvailable,
            format!("wait state could not be saved: {e}"),
        ));
    }
    drop(state);
    super::board_collab::work_ended(host, trimmed);
    Ok(goat2_contracts::BotWaitCancelResult {
        wait_id: trimmed.to_owned(),
        cancelled: true,
    })
}

#[cfg(test)]
mod integration_tests;
