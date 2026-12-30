//! The pure half of phone authentication waits as thread requests (moved from goat2-host-core
//! `core/phone_wait_auth.rs`, PART_HOT W4 §4: host-core keeps the Host glue): which waits the two
//! producers report, and the value-free `handoff` request one wait shows.

use std::collections::BTreeMap;

use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    HandoffLocation, HandoffTarget, HandoffTargetId, HandoffTargetKnown, HandoffTitle,
    RequestHandoff, RequestId, RequestKind, RequestOpened, RequestOrigin, ThreadId,
    limits::{NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS},
};
use goat2_host_device::{DeviceSession, DeviceSummary, LOCAL_DEVICE_HOST_ID};
use goat2_host_screen::screen::phone_port::ActivePhoneWaitAuth;

/// A request stays open at most this long if nothing closes it first (v1 `REQUEST_MINUTES`).
const REQUEST_MINUTES: i64 = 30;
const FALLBACK_REASON: &str = "Authentication required on the phone";

/// One phone waiting for a person on one thread.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WaitKey {
    pub thread_id: ThreadId,
    /// Upper-cased: UDIDs arrive in either case.
    pub device_key: String,
}

/// What the request for one wait shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub device_id: String,
    pub device_name: Option<String>,
    pub reason: String,
    /// Which wait this is: the engine's challenge id, or the device service's wait. A new value
    /// on the same thread and phone is a new wait, even when the end of the last one and the
    /// start of this one arrived in one update.
    pub generation: String,
}

/// The waits both producers report right now, one per (thread, device). The engine's entry wins
/// over the device service's for the same phone (it knows the run).
/// A device service wait counts only for a thread that holds a session on that phone, as the
/// Device panel shows it: the thread id it carries is the caller's word.
pub fn wanted(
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
pub fn phone_device(request: &RequestOpened) -> Option<&str> {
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
pub fn opened_request(request_id: RequestId, wait: &Wanted, now_ms: i64) -> Option<RequestOpened> {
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
            need: None,
        }),
        code_cell_approval: None,
    })
}
