//! Pre-paint isolated-world visual secret-field blanking across main, same-origin, shadow DOM,
//! and attached OOP iframe sessions.

use super::browser::Browser;
use super::oopif::{MAX_SESSIONS, TREE_BUDGET, add_tree, is_opaque_origin};
use super::scripts::SENSITIVE_BLANK_FN;
use super::tab::TabHandle;
use super::transport::{CdpError, CdpTarget};
use futures_util::future::join_all;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Weak;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::time::Instant;

/// Maximum time [frames_known] waits for in-flight child iframe auto-attach handshakes.
const CHILD_ATTACH_SETTLE_BUDGET: Duration = Duration::from_millis(500);

/// Target frame covered by pre-paint isolated-world blanking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BlankFrameTarget {
    pub(crate) frame_id: String,
    /// Child CDP session id for OOP iframes; `None` when served by the tab's main session.
    pub(crate) session_id: Option<String>,
    pub(crate) is_main: bool,
}

/// Complete, verified snapshot of all frames belonging to a tab (main + attached OOP / cross-origin).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KnownFrames {
    pub(crate) targets: Vec<BlankFrameTarget>,
}

/// Fails closed (`None`) unless auto-attach is ready, no child attach setup is in flight, and every
/// attached child session answered its `Page.getFrameTree` without truncation or error.
pub(crate) async fn frames_known(handle: &TabHandle) -> Option<KnownFrames> {
    let settle_until = handle
        .deadline
        .min(Instant::now() + CHILD_ATTACH_SETTLE_BUDGET);
    loop {
        let (ready, pending, notify) = handle.with_tab(|t| {
            (
                t.oopif.is_auto_attach_ready(),
                t.oopif.pending_child_attaches(),
                t.changed.clone(),
            )
        })?;
        if !ready {
            return None;
        }
        if pending == 0 {
            break;
        }
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if handle.with_tab(|t| t.oopif.pending_child_attaches())? == 0 {
            break;
        }
        if tokio::time::timeout_at(settle_until, notified)
            .await
            .is_err()
        {
            return None;
        }
    }
    let (frame_sessions, tab_session) =
        handle.with_tab(|t| (t.frame_sessions.clone(), t.session_id.clone()))?;
    if frame_sessions.len() > MAX_SESSIONS {
        return None;
    }
    let mut roots: Vec<(String, String)> = frame_sessions.into_iter().collect();
    roots.sort_unstable();
    let main_tree = handle.cdp("Page.getFrameTree", json!({})).await.ok()?;
    let child_trees = join_all(roots.iter().map(|(frame, _)| async move {
        let tree = handle.cdp_frame(frame, "Page.getFrameTree", json!({}));
        tokio::time::timeout(TREE_BUDGET, tree).await.ok()?.ok()
    }))
    .await;
    let mut nodes = HashMap::new();
    let main = add_tree(&mut nodes, &main_tree["frameTree"], None)?;
    let mut oop_sessions = HashMap::new();
    for ((frame, session), tree) in roots.into_iter().zip(child_trees) {
        let tree = tree?;
        if add_tree(&mut nodes, &tree["frameTree"], Some(&frame)).as_deref()
            != Some(frame.as_str())
        {
            return None;
        }
        oop_sessions.insert(frame, session);
    }
    let mut targets = vec![BlankFrameTarget {
        frame_id: main.clone(),
        session_id: None,
        is_main: true,
    }];
    let mut seen = HashSet::from([main]);
    for (frame_id, session_id) in &oop_sessions {
        if seen.insert(frame_id.clone()) {
            targets.push(BlankFrameTarget {
                frame_id: frame_id.clone(),
                session_id: (session_id != &tab_session).then(|| session_id.clone()),
                is_main: false,
            });
        }
    }
    let mut in_process: Vec<(String, Option<String>)> = nodes
        .iter()
        .filter(|(id, _)| !seen.contains(*id))
        .filter_map(|(id, node)| {
            let around = nodes.get(node.parent.as_ref()?)?;
            if node.origin == around.origin && !is_opaque_origin(&node.origin) {
                return None;
            }
            let session_id = node
                .session_root
                .as_ref()
                .and_then(|root| oop_sessions.get(root))
                .filter(|sid| *sid != &tab_session)
                .cloned();
            Some((id.clone(), session_id))
        })
        .collect();
    in_process.sort_unstable();
    for (frame_id, session_id) in in_process {
        if seen.insert(frame_id.clone()) {
            targets.push(BlankFrameTarget {
                frame_id,
                session_id,
                is_main: false,
            });
        }
    }
    Some(KnownFrames { targets })
}

/// Dedicated isolated world for pre-paint visual blanking, separate from agent observation worlds.
pub(crate) const BLANK_WORLD_NAME: &str = "goat2_prepaint_blank";
/// Default hold lease so a crashed host never leaves a tab permanently blanked.
pub(crate) const DEFAULT_LEASE_MS: u64 = 10_000;
/// Maximum attempts on transient mid-capture navigation races before failing closed.
pub(crate) const MAX_NAV_RETRIES: usize = 3;
/// Paint settle timeout for the top frame (2x rAF).
const MAIN_SETTLE_TIMEOUT_MS: u64 = 1_000;
/// Shorter paint settle timeout for subframes (off-screen iframes may not tick rAF).
const SUBFRAME_SETTLE_TIMEOUT_MS: u64 = 400;
/// Bounded deadline for releasing holds so an expired capture still unblanks the page.
const RELEASE_BUDGET: Duration = Duration::from_secs(5);

static NEXT_HOLD_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlankError {
    /// A frame navigated or a new child frame attached during capture; caller may retry up to 3x.
    NavigationRace,
    /// Blanking could not be established or verified; caller must fail closed.
    Refused,
}

#[derive(Clone, Debug)]
struct BlankedFrame {
    frame_id: String,
    session_id: Option<String>,
    execution_context_id: i64,
    time_origin: Option<f64>,
    painted_timestamp_ms: f64,
}

/// Active pre-paint blanking hold across all known frames of a tab.
pub(crate) struct PrePaintBlankGuard {
    browser: Weak<Browser>,
    tab_id: String,
    hold_id: String,
    include_main: bool,
    frames: Vec<BlankedFrame>,
    blank_since_secs: f64,
    tracked_live: bool,
}

impl std::fmt::Debug for PrePaintBlankGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrePaintBlankGuard")
            .field("hold_id", &self.hold_id)
            .field("frames", &self.frames.len())
            .field("blank_since_secs", &self.blank_since_secs)
            .finish()
    }
}

impl Drop for PrePaintBlankGuard {
    fn drop(&mut self) {
        if self.tracked_live {
            self.tracked_live = false;
            if let Some(browser) = self.browser.upgrade() {
                browser.with_tab(&self.tab_id, |t| t.live.pop_blank_since());
            }
        }
    }
}

impl PrePaintBlankGuard {
    /// Acquire pre-paint blanking across main (when `include_main`) and all known OOP/cross-origin
    /// frames. Fails closed unless `frames_known()` succeeds and every targeted frame verifies
    /// computed `filter: brightness(0)` after 2x rAF paint settle.
    pub(crate) async fn acquire(
        handle: &TabHandle,
        include_main: bool,
        lease_ms: u64,
    ) -> Result<Self, BlankError> {
        let known = frames_known(handle).await.ok_or(BlankError::Refused)?;
        let targets: Vec<BlankFrameTarget> = known
            .targets
            .into_iter()
            .filter(|t| include_main || !t.is_main)
            .collect();
        let hold_id = format!("pb-{}", NEXT_HOLD_ID.fetch_add(1, Ordering::Relaxed));
        if targets.is_empty() {
            return Ok(Self {
                browser: std::sync::Arc::downgrade(&handle.browser),
                tab_id: handle.tab_id.clone(),
                hold_id,
                include_main,
                frames: Vec::new(),
                blank_since_secs: 0.0,
                tracked_live: false,
            });
        }
        let results = join_all(
            targets
                .iter()
                .map(|target| acquire_frame(handle, target, &hold_id, lease_ms)),
        )
        .await;
        let mut acquired = Vec::with_capacity(targets.len());
        let mut first_error = None;
        for result in results {
            match result {
                Ok(frame) => acquired.push(frame),
                Err(err) => {
                    if first_error.is_none() || err == BlankError::Refused {
                        first_error = Some(err);
                    }
                }
            }
        }
        if let Some(err) = first_error {
            release_frames(handle, &hold_id, &acquired).await;
            return Err(err);
        }
        let max_painted_ms = acquired
            .iter()
            .map(|f| f.painted_timestamp_ms)
            .fold(0.0_f64, f64::max);
        let blank_since_secs = if max_painted_ms.is_finite() && max_painted_ms > 0.0 {
            max_painted_ms / 1000.0
        } else {
            0.0
        };
        let mut guard = Self {
            browser: std::sync::Arc::downgrade(&handle.browser),
            tab_id: handle.tab_id.clone(),
            hold_id,
            include_main,
            frames: acquired,
            blank_since_secs,
            tracked_live: false,
        };
        let blank_since = guard.blank_since_secs();
        guard.tracked_live = handle
            .with_tab(|t| t.live.push_blank_since_secs(blank_since))
            .is_some();
        Ok(guard)
    }

    /// Admission timestamp (`max(paintedTimestamp) / 1000`) in Unix epoch seconds for screencasts.
    pub(crate) fn blank_since_secs(&self) -> f64 {
        self.blank_since_secs
    }

    /// Re-verify post-capture that no unblanked child frame appeared, `performance.timeOrigin`
    /// remained invariant, and computed `filter` still includes `brightness(0)` in every frame.
    pub(crate) async fn verify(&self, handle: &TabHandle) -> Result<(), BlankError> {
        let known: KnownFrames = frames_known(handle).await.ok_or(BlankError::Refused)?;
        let expected_keys: HashSet<(&str, Option<&str>)> = self
            .frames
            .iter()
            .map(|f| (f.frame_id.as_str(), f.session_id.as_deref()))
            .collect();
        for target in &known.targets {
            if !self.include_main && target.is_main {
                continue;
            }
            if !expected_keys.contains(&(target.frame_id.as_str(), target.session_id.as_deref())) {
                return Err(BlankError::NavigationRace);
            }
        }
        if self.frames.is_empty() {
            return Ok(());
        }
        let checks = join_all(
            self.frames
                .iter()
                .map(|frame| verify_frame(handle, frame, &self.hold_id)),
        )
        .await;
        for check in checks {
            check?;
        }
        Ok(())
    }

    /// Release all holds on this guard; only unrolls CSS once ref-count reaches zero.
    pub(crate) async fn release(mut self, handle: &TabHandle) {
        release_frames(handle, &self.hold_id, &self.frames).await;
        if self.tracked_live {
            self.tracked_live = false;
            handle.with_tab(|t| t.live.pop_blank_since());
        }
    }
}

fn cdp_target_for(handle: &TabHandle, session_id: Option<&str>) -> CdpTarget {
    match session_id {
        Some(sid) => match handle.external_tab_id {
            Some(ext_id) => CdpTarget::chrome_tab(ext_id, Some(sid.to_owned())),
            None => CdpTarget::session(sid.to_owned()),
        },
        None => handle.target(),
    }
}

fn is_context_lost_error(err: &CdpError) -> bool {
    match err {
        CdpError::Protocol { code, message } => {
            *code == -32000
                || message.contains("Execution context was destroyed")
                || message.contains("Cannot find context")
                || message.contains("No frame for given id")
        }
        _ => false,
    }
}

async fn call_target_checked(
    handle: &TabHandle,
    session_id: Option<&str>,
    method: &str,
    params: Value,
    until: Instant,
) -> Result<Value, CdpError> {
    if session_id.is_none() {
        return handle.cdp_raw(method, params, until).await;
    }
    let target = cdp_target_for(handle, session_id);
    handle
        .browser
        .call_target(&target, method, params, until)
        .await
}

async fn acquire_frame(
    handle: &TabHandle,
    target: &BlankFrameTarget,
    hold_id: &str,
    lease_ms: u64,
) -> Result<BlankedFrame, BlankError> {
    let created = call_target_checked(
        handle,
        target.session_id.as_deref(),
        "Page.createIsolatedWorld",
        json!({
            "frameId": target.frame_id,
            "worldName": BLANK_WORLD_NAME,
            "grantUniveralAccess": false,
        }),
        handle.deadline,
    )
    .await
    .map_err(|err| {
        if is_context_lost_error(&err) {
            BlankError::NavigationRace
        } else {
            BlankError::Refused
        }
    })?;
    let Some(context_id) = created.get("executionContextId").and_then(Value::as_i64) else {
        return Err(BlankError::Refused);
    };
    let settle_timeout_ms = if target.is_main {
        MAIN_SETTLE_TIMEOUT_MS
    } else {
        SUBFRAME_SETTLE_TIMEOUT_MS
    };
    let opts = json!({
        "action": "acquire",
        "holdId": hold_id,
        "leaseMs": lease_ms,
        "settleTimeoutMs": settle_timeout_ms,
        "allowHiddenSettle": true,
    });
    let reply = call_target_checked(
        handle,
        target.session_id.as_deref(),
        "Runtime.callFunctionOn",
        json!({
            "functionDeclaration": SENSITIVE_BLANK_FN,
            "executionContextId": context_id,
            "arguments": [{"value": opts}],
            "returnByValue": true,
            "awaitPromise": true,
        }),
        handle.deadline,
    )
    .await
    .map_err(|err| {
        if is_context_lost_error(&err) {
            BlankError::NavigationRace
        } else {
            BlankError::Refused
        }
    })?;
    if reply.get("exceptionDetails").is_some() {
        return Err(BlankError::Refused);
    }
    let val = reply.pointer("/result/value").ok_or(BlankError::Refused)?;
    if val.get("ok") != Some(&Value::Bool(true)) {
        let reason = val.get("reason").and_then(Value::as_str).unwrap_or("");
        return Err(
            if matches!(reason, "time_origin_changed" | "root_added_during_settle") {
                BlankError::NavigationRace
            } else {
                BlankError::Refused
            },
        );
    }
    let time_origin = val
        .get("timeOrigin")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite());
    let Some(painted_timestamp_ms) = val
        .get("paintedTimestamp")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
    else {
        let orphan = BlankedFrame {
            frame_id: target.frame_id.clone(),
            session_id: target.session_id.clone(),
            execution_context_id: context_id,
            time_origin,
            painted_timestamp_ms: 0.0,
        };
        release_frames(handle, hold_id, &[orphan]).await;
        return Err(BlankError::Refused);
    };
    Ok(BlankedFrame {
        frame_id: target.frame_id.clone(),
        session_id: target.session_id.clone(),
        execution_context_id: context_id,
        time_origin,
        painted_timestamp_ms,
    })
}

async fn verify_frame(
    handle: &TabHandle,
    frame: &BlankedFrame,
    hold_id: &str,
) -> Result<(), BlankError> {
    let mut opts = json!({
        "action": "verify",
        "holdId": hold_id,
    });
    if let Some(origin) = frame.time_origin {
        opts["expectedTimeOrigin"] = json!(origin);
    }
    let reply = call_target_checked(
        handle,
        frame.session_id.as_deref(),
        "Runtime.callFunctionOn",
        json!({
            "functionDeclaration": SENSITIVE_BLANK_FN,
            "executionContextId": frame.execution_context_id,
            "arguments": [{"value": opts}],
            "returnByValue": true,
            "awaitPromise": false,
        }),
        handle.deadline,
    )
    .await
    .map_err(|err| {
        if is_context_lost_error(&err) {
            BlankError::NavigationRace
        } else {
            BlankError::Refused
        }
    })?;
    if reply.get("exceptionDetails").is_some() {
        return Err(BlankError::Refused);
    }
    let val = reply.pointer("/result/value").ok_or(BlankError::Refused)?;
    if val.get("ok") != Some(&Value::Bool(true)) {
        let reason = val.get("reason").and_then(Value::as_str).unwrap_or("");
        return Err(if reason == "time_origin_changed" {
            BlankError::NavigationRace
        } else {
            BlankError::Refused
        });
    }
    if let Some(expected) = frame.time_origin {
        let actual = val
            .get("timeOrigin")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite());
        if actual != Some(expected) {
            return Err(BlankError::NavigationRace);
        }
    }
    Ok(())
}

async fn release_frames(handle: &TabHandle, hold_id: &str, frames: &[BlankedFrame]) {
    if frames.is_empty() {
        return;
    }
    let deadline = Instant::now() + RELEASE_BUDGET;
    let opts = json!({"action": "release", "holdId": hold_id});
    let _ = join_all(frames.iter().map(|frame| {
        let opts = opts.clone();
        async move {
            let target = cdp_target_for(handle, frame.session_id.as_deref());
            let _ = handle
                .browser
                .call_target(
                    &target,
                    "Runtime.callFunctionOn",
                    json!({
                        "functionDeclaration": SENSITIVE_BLANK_FN,
                        "executionContextId": frame.execution_context_id,
                        "arguments": [{"value": opts}],
                        "returnByValue": true,
                        "awaitPromise": false,
                    }),
                    deadline,
                )
                .await;
        }
    }))
    .await;
}

#[cfg(test)]
#[path = "prepaint_blank_tests.rs"]
mod tests;
