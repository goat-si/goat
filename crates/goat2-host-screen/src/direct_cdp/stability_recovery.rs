//! Single-flight `-32001` session re-attach, `Target.crashed` recovery, and leak-free OOPIF
//! cleanup split from `stability.rs`.

use super::browser::{Browser, SessionRole, State};
use super::sensitive_redaction::SENSITIVE_TRACKER_SCRIPT;
use super::tab::{DEFAULT_VIEWPORT, WORLD_NAME};
use super::transport::{CdpError, CdpTarget};
use super::webauthn::install_headless_virtual_authenticator;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// Error returned by single-flight session re-attach and crash recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReattachError {
    /// Another task is already re-attaching this tab; callers must NOT drop the tab.
    AlreadyInFlight,
    /// Re-attachment failed with a concrete CDP error.
    Failed(CdpError),
}

impl From<CdpError> for ReattachError {
    fn from(err: CdpError) -> Self {
        Self::Failed(err)
    }
}

struct ReattachFlightGuard<'a> {
    browser: &'a Browser,
    tab_id: String,
}

impl Drop for ReattachFlightGuard<'_> {
    fn drop(&mut self) {
        self.browser
            .reattaching_tabs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.tab_id);
    }
}

/// Re-enables essential security, viewport, media, and lifecycle domains on a re-attached session.
async fn configure_reattached_session(
    browser: &Browser,
    session_id: &str,
    deadline: Instant,
) -> Result<(), CdpError> {
    let target = CdpTarget::session(session_id.to_owned());
    browser
        .call_target(
            &target,
            "Fetch.enable",
            json!({"patterns": [{"urlPattern": "*", "requestStage": "Request"}]}),
            deadline,
        )
        .await?;
    let _ = browser
        .call_target(&target, "Page.enable", json!({}), deadline)
        .await;
    let _ = browser
        .call_target(
            &target,
            "Page.setLifecycleEventsEnabled",
            json!({"enabled": true}),
            deadline,
        )
        .await;
    let _ = browser
        .call_target(
            &target,
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source": SENSITIVE_TRACKER_SCRIPT, "worldName": WORLD_NAME}),
            deadline,
        )
        .await;
    let _ =
        install_headless_virtual_authenticator(browser.transport.as_ref(), &target, deadline).await;
    let _ = browser
        .call_target(
            &target,
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source": super::webauthn::WEBAUTHN_OBSERVER_MAIN_SCRIPT}),
            deadline,
        )
        .await;
    let _ = browser
        .call_target(
            &target,
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source": super::webauthn::WEBAUTHN_OBSERVER_ISOLATED_SCRIPT, "worldName": WORLD_NAME}),
            deadline,
        )
        .await;
    let _ = browser
        .call_target(
            &target,
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source": super::ops_logs::HISTORY_SCRIPT.as_str(), "worldName": WORLD_NAME}),
            deadline,
        )
        .await;
    let _ = browser
        .call_target(&target, "Network.enable", json!({}), deadline)
        .await;
    let _ = browser
        .call_target(
            &target,
            "Target.setAutoAttach",
            json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true}),
            deadline,
        )
        .await;
    let _ = browser
        .call_target(
            &target,
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": DEFAULT_VIEWPORT.0,
                "height": DEFAULT_VIEWPORT.1,
                "deviceScaleFactor": 1,
                "mobile": false,
            }),
            deadline,
        )
        .await;
    let _ = browser
        .call_target(
            &target,
            "Emulation.setEmulatedMedia",
            super::ops_emulate::media_params(None),
            deadline,
        )
        .await;
    Ok(())
}

/// Emulates on the new session what the tab emulated before. False when a part could not be restored:
/// what did land is then taken back, so the page is in the default state.
async fn restore_emulation(
    browser: &Browser,
    session_id: &str,
    emulation: &Map<String, Value>,
    deadline: Instant,
) -> bool {
    use super::ops_emulate::emulation_steps;
    let target = CdpTarget::session(session_id.to_owned());
    for (method, params) in emulation_steps(None, Some(emulation)) {
        if browser
            .call_target(&target, method, params, deadline)
            .await
            .is_err()
        {
            for (method, params) in emulation_steps(Some(emulation), None) {
                let _ = browser.call_target(&target, method, params, deadline).await;
            }
            return false;
        }
    }
    true
}

/// Performs a single-flight `Target.attachToTarget` recovery for a headless tab whose session
/// returned `-32001` ("Session with given id not found").
pub(crate) async fn reattach_session_once(
    browser: &Browser,
    tab_id: &str,
    stale_session_id: &str,
    deadline: Instant,
) -> Result<String, ReattachError> {
    let Some((target_id, current_session, external_tab_id)) = browser.with_tab(tab_id, |t| {
        (t.target_id.clone(), t.session_id.clone(), t.external_tab_id)
    }) else {
        return Err(ReattachError::Failed(CdpError::Closed));
    };
    if external_tab_id.is_some() {
        return Err(ReattachError::Failed(CdpError::Protocol {
            code: -32001,
            message: "external tab reattach is managed by extension lifecycle".to_owned(),
        }));
    }
    if current_session != stale_session_id && !stale_session_id.is_empty() {
        return Ok(current_session);
    }
    {
        let mut inflight = browser
            .reattaching_tabs
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !inflight.insert(tab_id.to_owned()) {
            return Err(ReattachError::AlreadyInFlight);
        }
    }
    let _guard = ReattachFlightGuard {
        browser,
        tab_id: tab_id.to_owned(),
    };

    let attached = browser
        .call_target(
            &CdpTarget::browser(),
            "Target.attachToTarget",
            json!({"targetId": target_id, "flatten": true}),
            deadline,
        )
        .await?;
    let new_session_id = attached
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(CdpError::Closed)?
        .to_owned();

    configure_reattached_session(browser, &new_session_id, deadline).await?;
    let emulation = browser.with_tab(tab_id, |t| t.emulation.clone()).flatten();
    let emulation_restored = match &emulation {
        Some(state) => restore_emulation(browser, &new_session_id, state, deadline).await,
        None => true,
    };

    let tab_still_exists = {
        let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tab) = state.tabs.get_mut(tab_id) {
            tab.session_id = new_session_id.clone();
            tab.world = None;
            if !emulation_restored {
                tab.emulation = None;
            }
            tab.frame_sessions.clear();
            tab.surface_generation = tab.surface_generation.saturating_add(1);
            tab.needs_fresh_observe = true;
            tab.paint_state.mark_unpainted();
            // The old session took the ends of its open requests along.
            tab.network.document_changed(None, Instant::now());
            tab.changed.notify_waiters();
            state.sessions.remove(stale_session_id);
            state
                .sessions
                .insert(new_session_id.clone(), SessionRole::Tab(tab_id.to_owned()));
            true
        } else {
            false
        }
    };
    if !tab_still_exists {
        // Tab was closed/dropped during re-attach: detach orphan session and never mutate state.
        let detach_by = Instant::now() + Duration::from_secs(2);
        let _ = browser
            .call_target(
                &CdpTarget::browser(),
                "Target.detachFromTarget",
                json!({"sessionId": new_session_id}),
                detach_by,
            )
            .await;
        return Err(ReattachError::Failed(CdpError::Closed));
    }
    // After the tab knows its new session: the events of an unknown one are dropped.
    super::ops_logs::enable_if_wanted(browser, tab_id, &new_session_id, deadline).await;
    Ok(new_session_id)
}

/// Performs a single-shot `Target.crashed` recovery by re-attaching the target and issuing
/// `Page.reload({ ignoreCache: true })`.
pub(crate) async fn recover_crashed_target_once(
    browser: &Browser,
    tab_id: &str,
    deadline: Instant,
) -> Result<String, ReattachError> {
    let stale_session = browser
        .with_tab(tab_id, |t| t.session_id.clone())
        .ok_or(ReattachError::Failed(CdpError::Closed))?;
    let new_session = reattach_session_once(browser, tab_id, &stale_session, deadline).await?;
    browser
        .call_target(
            &CdpTarget::session(new_session.clone()),
            "Page.reload",
            json!({"ignoreCache": true}),
            deadline,
        )
        .await?;
    Ok(new_session)
}

/// Spawns single-flight crash recovery for a headless tab; drops the tab only if recovery actually
/// fails (never when another concurrent crash event already owns recovery).
pub(crate) fn spawn_crashed_tab_recovery(
    browser: &Arc<Browser>,
    tab_id: String,
    headless: bool,
    budget: Duration,
) {
    if !headless {
        browser
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drop_tab(&tab_id);
        return;
    }
    let browser = browser.clone();
    tokio::spawn(async move {
        let deadline = Instant::now() + budget;
        match recover_crashed_target_once(&browser, &tab_id, deadline).await {
            Ok(_) | Err(ReattachError::AlreadyInFlight) => {}
            Err(ReattachError::Failed(_)) => {
                browser
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .drop_tab(&tab_id);
            }
        }
    });
}

/// Removes a detached OOPIF session/frame/target and all transitive descendant frames & nested
/// OOPIF sessions without leaving orphaned entries in `sessions`, `frame_sessions`, or `frames`.
pub(crate) fn cleanup_detached_oopif(
    state: &mut State,
    detached_session_id: Option<&str>,
    detached_frame_id: Option<&str>,
    destroyed_target_id: Option<&str>,
) {
    let mut removed_frames: HashSet<String> = HashSet::new();
    let mut removed_sessions: HashSet<String> = HashSet::new();

    if let Some(sid) = detached_session_id {
        removed_sessions.insert(sid.to_owned());
    }
    if let Some(fid) = detached_frame_id {
        removed_frames.insert(fid.to_owned());
    }
    if let Some(tid) = destroyed_target_id {
        removed_frames.insert(tid.to_owned());
    }

    // Fixed-point closure: discover all transitive descendant frames AND nested OOPIF sessions
    // before pruning any table so deeply nested OOPIFs never leak child sessions.
    let max_iters = (state.frames.parent.len() + state.sessions.len() + 1).min(512);
    for _ in 0..max_iters {
        let mut changed = false;

        for tab in state.tabs.values() {
            for (fid, sid) in &tab.frame_sessions {
                if removed_frames.contains(fid) || removed_sessions.contains(sid) {
                    if removed_frames.insert(fid.clone()) {
                        changed = true;
                    }
                    if removed_sessions.insert(sid.clone()) {
                        changed = true;
                    }
                }
            }
        }

        let children: Vec<String> = state
            .frames
            .parent
            .iter()
            .filter(|&(child, parent)| {
                removed_frames.contains(parent) && !removed_frames.contains(child)
            })
            .map(|(child, _)| child.clone())
            .collect();
        for child in children {
            if removed_frames.insert(child) {
                changed = true;
            }
        }

        if !changed {
            break;
        }
    }

    for tab in state.tabs.values_mut() {
        for frame in &removed_frames {
            tab.logs.frame_left(frame);
        }
        tab.frame_sessions
            .retain(|fid, sid| !removed_frames.contains(fid) && !removed_sessions.contains(sid));
    }

    for sid in &removed_sessions {
        if matches!(state.sessions.get(sid), Some(SessionRole::Child { .. })) {
            state.sessions.remove(sid);
        }
    }

    for fid in &removed_frames {
        state.frames.detached(fid);
    }
}
