//! Phone authentication waits as thread requests: a phone paused on its own Face ID, Touch ID or
//! passcode prompt for a thread shows in that thread's dock, the inbox and the needs-you count,
//! wherever the person is (the Device panel may be closed).
//!
//! Two producers say a phone waits for a person: the phone engine's open `phone.waitAuth`
//! handoffs ([crate::screen::phone_port::PhoneEngine::wait_auths]) and the physical iOS service's
//! `waitAuth` on a device (`DeviceSummary.wait_auth`, set by the device proxy's `wait-auth`).
//! One host task keeps one request per (thread, device) that either names: a `handoff` request
//! with a [HandoffTargetKnown::Phone] target, thread-level (`runId` null), opened when the wait
//! starts and closed `withdrawn` when it ends, however it ends (proven unlock, timeout, Resume,
//! Take over or Stop from the dock or the Device panel, a cancelled cell). Both views read the
//! same wait, so answering in either clears both. A request the person answered stays answered
//! for that wait; the next wait opens a new one. Requests left open by an earlier host process
//! are withdrawn at start: no wait outlives its host.
//!
//! The person's answers act like the Device panel's buttons. Resume (accept,
//! [before_person_resolves]) resumes a physical iPhone waiting through the device service before
//! the request closes, and is refused while the engine still waits for the unlock it must see
//! itself (an agent never resumes its own handoff), so the request stays visible until the wait
//! really ends. Stop (cancel, [after_person_resolved]) ends the thread's screen cell and closes
//! its session on that phone. Take over is handoff_take_over, which releases the thread's phones.

use std::collections::{BTreeMap, HashMap};

use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    HandoffLocation, HandoffTarget, HandoffTargetId, HandoffTargetKnown, HandoffTitle, LogEvent,
    RequestHandoff, RequestId, RequestKind, RequestOpened, RequestOrigin, RequestOutcome,
    RequestResolved, ThreadId,
    limits::{NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS},
};
use tokio::sync::{broadcast, watch};

use super::Host;
use crate::device::{DeviceServiceState, DeviceSession, DeviceSummary, LOCAL_DEVICE_HOST_ID};
use crate::screen::phone_port::ActivePhoneWaitAuth;

/// A request stays open at most this long if nothing closes it first (v1 `REQUEST_MINUTES`).
const REQUEST_MINUTES: i64 = 30;
const FALLBACK_REASON: &str = "Authentication required on the phone";
const ENDED_TEXT: &str = "The phone no longer waits for authentication.";
const RESTART_TEXT: &str = "GOAT restarted; the phone no longer waits for authentication.";

/// One phone waiting for a person on one thread.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct WaitKey {
    pub(crate) thread_id: ThreadId,
    /// Upper-cased: UDIDs arrive in either case.
    pub(crate) device_key: String,
}

/// What the request for one wait shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub(crate) device_id: String,
    pub(crate) device_name: Option<String>,
    pub(crate) reason: String,
    /// Which wait this is: the engine's challenge id, or the device service's wait. A new value
    /// on the same thread and phone is a new wait, even when the end of the last one and the
    /// start of this one arrived in one update.
    pub(crate) generation: String,
}

/// The waits both producers report right now, one per (thread, device). The engine's entry wins
/// over the device service's for the same phone (it knows the run).
/// A device service wait counts only for a thread that holds a session on that phone, as the
/// Device panel shows it: the thread id it carries is the caller's word.
pub(crate) fn wanted(
    devices: &[DeviceSummary],
    sessions: &[DeviceSession],
    engine: &[ActivePhoneWaitAuth],
) -> BTreeMap<WaitKey, Wanted> {
    let name_of = |id: &str| {
        devices
            .iter()
            .find(|d| d.host_id == LOCAL_DEVICE_HOST_ID && d.id.eq_ignore_ascii_case(id))
            .map(|d| d.name.clone())
    };
    let mut out = BTreeMap::new();
    for d in devices {
        let Some(wait) = d.wait_auth.as_ref() else {
            continue;
        };
        let Some(thread) = wait.thread_id.as_deref().filter(|t| !t.trim().is_empty()) else {
            continue;
        };
        let holds_session = sessions.iter().any(|s| {
            s.thread_id == thread
                && s.host_id == d.host_id
                && s.device_id.eq_ignore_ascii_case(&d.id)
        });
        if d.host_id != LOCAL_DEVICE_HOST_ID || !holds_session {
            continue;
        }
        out.insert(
            WaitKey {
                thread_id: ThreadId::new(thread),
                device_key: d.id.to_ascii_uppercase(),
            },
            Wanted {
                device_id: d.id.clone(),
                device_name: Some(d.name.clone()),
                reason: wait.reason.clone(),
                generation: format!("service:{}", wait.generation),
            },
        );
    }
    for e in engine {
        out.insert(
            WaitKey {
                thread_id: e.thread_id.clone(),
                device_key: e.device_id.to_ascii_uppercase(),
            },
            Wanted {
                device_id: e.device_id.clone(),
                device_name: name_of(&e.device_id),
                reason: e.reason.clone(),
                generation: format!("engine:{}", e.challenge_id),
            },
        );
    }
    out
}

/// The phone a request asks about, when it is a phone authentication wait.
pub(crate) fn phone_device(request: &RequestOpened) -> Option<&str> {
    match request.handoff.as_ref().map(|h| &h.target) {
        Some(HandoffTarget::Known(HandoffTargetKnown::Phone { device_id }))
            if request.kind == RequestKind::Handoff =>
        {
            Some(device_id.as_str())
        }
        _ => None,
    }
}

/// The value-free request for one wait. Title and location are fixed copy around the device's
/// name; the agent's reason goes only into the summary and context (never into handoff text,
/// which refuses URLs).
pub(crate) fn opened_request(
    request_id: RequestId,
    wait: &Wanted,
    now_ms: i64,
) -> Option<RequestOpened> {
    let device_id = HandoffTargetId::parse(&wait.device_id).ok()?;
    let named = |make: &dyn Fn(&str) -> String, fallback: &str| {
        wait.device_name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| make(&clamp_chars(n, 80)))
            .unwrap_or_else(|| fallback.to_owned())
    };
    let title = HandoffTitle::parse(&named(
        &|n| format!("Unlock {n} for the agent"),
        "Unlock your phone for the agent",
    ))
    .or_else(|_| HandoffTitle::parse("Unlock your phone for the agent"))
    .ok()?;
    let location = HandoffLocation::parse(&named(
        &|n| format!("Face ID, Touch ID or passcode on {n}"),
        "Face ID, Touch ID or passcode on your phone",
    ))
    .or_else(|_| HandoffLocation::parse("Face ID, Touch ID or passcode on your phone"))
    .ok()?;
    let reason = wait.reason.trim();
    let reason = if reason.is_empty() {
        FALLBACK_REASON
    } else {
        reason
    };
    let expires_at = chrono::DateTime::from_timestamp_millis(now_ms + REQUEST_MINUTES * 60_000)
        .unwrap_or_else(chrono::Utc::now)
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    Some(RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: None,
        request_id,
        // Thread-level: the wait closes this request itself, and a run's end never strands it.
        run_id: None,
        item_id: None,
        kind: RequestKind::Handoff,
        summary: clamp_chars(reason, NEEDS_YOU_SUMMARY_MAX_CHARS),
        context: Some(clamp_chars(reason, REQUEST_CONTEXT_MAX_CHARS)),
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Engine),
        expires_at: Some(expires_at),
        secret: None,
        handoff: Some(RequestHandoff {
            target: HandoffTarget::Known(HandoffTargetKnown::Phone { device_id }),
            title,
            location,
        }),
        code_cell_approval: None,
    })
}

fn is_open(host: &Host, thread: &ThreadId, request_id: &RequestId) -> bool {
    host.inner
        .store
        .fold(thread)
        .is_some_and(|f| f.open_requests.iter().any(|r| &r.request_id == request_id))
}

fn withdraw(host: &Host, thread: &ThreadId, request_id: &RequestId, text: &str) {
    if !is_open(host, thread, request_id) {
        return;
    }
    let resolved = RequestResolved {
        request_id: request_id.clone(),
        outcome: RequestOutcome::Withdrawn,
        option_id: None,
        text: Some(text.to_owned()),
        answers: None,
    };
    if let Err(err) = host.append(thread, vec![LogEvent::RequestResolved(resolved)]) {
        // A person's answer can land between the check and the append; the store refuses the
        // second close, and the request is closed either way.
        tracing::debug!(target: "goat2_host_core::phone_wait_auth", %err, "phone wait request close refused");
    }
}

/// The requests this host opened for live waits.
#[derive(Debug, Default)]
pub(crate) struct PhoneWaitRequests {
    opened: HashMap<WaitKey, (RequestId, String)>,
}

impl PhoneWaitRequests {
    /// Opens a request for each new wait and closes the request of each wait that ended.
    pub(crate) fn reconcile(&mut self, host: &Host, wanted: &BTreeMap<WaitKey, Wanted>) {
        let ended: Vec<WaitKey> = self
            .opened
            .keys()
            .filter(|k| !wanted.contains_key(*k))
            .cloned()
            .collect();
        for key in ended {
            if let Some((request_id, _)) = self.opened.remove(&key) {
                withdraw(host, &key.thread_id, &request_id, ENDED_TEXT);
            }
        }
        for (key, wait) in wanted {
            let marker = wait.generation.clone();
            if self
                .opened
                .get(key)
                .is_some_and(|(_, seen)| *seen == marker)
            {
                continue;
            }
            if let Some((old, _)) = self.opened.remove(key) {
                withdraw(host, &key.thread_id, &old, ENDED_TEXT);
            }
            if host.inner.store.card(&key.thread_id).is_none() {
                continue;
            }
            let request_id = RequestId::new(crate::util::new_id("phauth"));
            let Some(opened) = opened_request(
                request_id.clone(),
                wait,
                chrono::Utc::now().timestamp_millis(),
            ) else {
                continue;
            };
            match host.append(&key.thread_id, vec![LogEvent::RequestOpened(opened)]) {
                Ok(_) => {
                    self.opened.insert(key.clone(), (request_id, marker));
                }
                Err(err) => {
                    tracing::warn!(target: "goat2_host_core::phone_wait_auth", %err, "could not open the phone wait request");
                }
            }
        }
    }
}

/// Withdraws phone wait requests an earlier host process left open.
pub(crate) fn withdraw_stale(host: &Host) {
    for card in host
        .inner
        .store
        .cards()
        .iter()
        .filter(|c| c.needs_you.is_some())
    {
        let Some(fold) = host.inner.store.fold(&card.id) else {
            continue;
        };
        for request in fold
            .open_requests
            .iter()
            .filter(|r| phone_device(r).is_some())
        {
            withdraw(host, &card.id, &request.request_id, RESTART_TEXT);
        }
    }
}

impl Host {
    /// Keeps the phone wait requests in step with both producers until the host stops.
    pub(super) fn spawn_phone_wait_requests(&self) {
        let host = self.clone();
        let mut devices_rx = Some(self.inner.screen.devices().subscribe());
        let mut engine_rx: Option<watch::Receiver<Vec<ActivePhoneWaitAuth>>> = self
            .inner
            .opts
            .phone_engine
            .as_ref()
            .and_then(|engine| engine.wait_auths());
        let task = tokio::spawn(async move {
            withdraw_stale(&host);
            let mut book = PhoneWaitRequests::default();
            // Subscribed before this read, so no change between the two is lost.
            let state = host.inner.screen.devices().state().await;
            let (mut devices, mut sessions) = (state.devices, state.sessions);
            loop {
                let engine_now = engine_rx
                    .as_mut()
                    .map(|rx| rx.borrow_and_update().clone())
                    .unwrap_or_default();
                book.reconcile(&host, &wanted(&devices, &sessions, &engine_now));
                tokio::select! {
                    next = recv_state(&mut devices_rx), if devices_rx.is_some() => {
                        match next {
                            Ok(state) => (devices, sessions) = (state.devices, state.sessions),
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                let state = host.inner.screen.devices().state().await;
                                (devices, sessions) = (state.devices, state.sessions);
                            }
                            Err(broadcast::error::RecvError::Closed) => devices_rx = None,
                        }
                    }
                    changed = engine_changed(&mut engine_rx), if engine_rx.is_some() => {
                        if changed.is_err() {
                            engine_rx = None;
                        }
                    }
                    else => break,
                }
            }
        });
        self.track(&task);
    }
}

async fn recv_state(
    rx: &mut Option<broadcast::Receiver<DeviceServiceState>>,
) -> Result<DeviceServiceState, broadcast::error::RecvError> {
    match rx {
        Some(rx) => rx.recv().await,
        None => Err(broadcast::error::RecvError::Closed),
    }
}

async fn engine_changed(
    rx: &mut Option<watch::Receiver<Vec<ActivePhoneWaitAuth>>>,
) -> Result<(), watch::error::RecvError> {
    match rx {
        Some(rx) => rx.changed().await,
        None => std::future::pending().await,
    }
}

const STILL_LOCKED: &str = "The phone still waits for Face ID, Touch ID or its passcode. GOAT continues on its own once it sees the phone unlocked; use Stop or Take over to end the wait.";
const RESUME_FAILED: &str = "GOAT could not resume the phone. Try again, or use the Device panel.";

/// Resume (accept) acts before the request closes: a physical iPhone waiting through the device
/// service is resumed (Err on failure, so the request stays open), and a wait the engine still
/// holds is refused (it ends only when the engine sees the phone unlocked). Stop acts after the
/// request closes ([after_person_resolved]).
pub(crate) async fn before_person_resolves(
    host: &Host,
    thread_id: &ThreadId,
    device_id: &str,
    outcome: &RequestOutcome,
) -> Result<(), String> {
    if *outcome != RequestOutcome::Accept {
        return Ok(());
    }
    let devices = host.inner.screen.devices();
    let waits_on_service = devices.state().await.devices.iter().any(|d| {
        d.host_id == LOCAL_DEVICE_HOST_ID
            && d.physical
            && d.id.eq_ignore_ascii_case(device_id)
            && d.wait_auth.is_some()
    });
    if waits_on_service {
        return devices
            .resume_device(None, device_id)
            .await
            .map(|_| ())
            .map_err(|err| {
                tracing::warn!(target: "goat2_host_core::phone_wait_auth", %err, "resume for a phone wait answer failed");
                RESUME_FAILED.to_owned()
            });
    }
    let engine_waits = host
        .inner
        .opts
        .phone_engine
        .as_ref()
        .and_then(|engine| engine.wait_auths())
        .is_some_and(|rx| {
            rx.borrow()
                .iter()
                .any(|e| e.thread_id == *thread_id && e.device_id.eq_ignore_ascii_case(device_id))
        });
    if engine_waits {
        return Err(STILL_LOCKED.to_owned());
    }
    Ok(())
}

/// Acts on the person's Stop after the request closed, as the Device panel's Stop does.
pub(crate) async fn after_person_resolved(
    host: &Host,
    thread_id: &ThreadId,
    device_id: &str,
    outcome: &RequestOutcome,
) {
    if *outcome != RequestOutcome::Cancel {
        return;
    }
    let devices = host.inner.screen.devices();
    host.inner.screen.supervisor().cancel(thread_id.as_str());
    let close = crate::device::DeviceCloseInput {
        host_id: None,
        thread_id: thread_id.as_str().to_owned(),
        device_id: Some(device_id.to_owned()),
        shutdown: Some(false),
    };
    if let Err(err) = devices.close(close).await {
        // The engine path holds no device session; the cancelled cell already ended its wait.
        tracing::debug!(target: "goat2_host_core::phone_wait_auth", %err, "no phone session to close after Stop");
    }
}

#[cfg(test)]
#[path = "phone_wait_auth_tests.rs"]
mod tests;
