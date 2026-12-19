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

#[cfg(test)]
use goat2_contracts::RequestOpened;
use goat2_contracts::{LogEvent, RequestId, RequestOutcome, RequestResolved, ThreadId};
use tokio::sync::{broadcast, watch};

use super::Host;
use crate::device::{DeviceServiceState, LOCAL_DEVICE_HOST_ID};
use crate::screen::phone_port::ActivePhoneWaitAuth;

const ENDED_TEXT: &str = "The phone no longer waits for authentication.";
const RESTART_TEXT: &str = "GOAT restarted; the phone no longer waits for authentication.";

pub(crate) use goat2_host_ports::core::phone_wait_request::{
    WaitKey, Wanted, opened_request, phone_device, wanted,
};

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
