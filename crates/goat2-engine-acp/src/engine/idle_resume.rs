//! Planned idle-reclaim tracking and honest resume handling for Antigravity (`agy`).
//!
//! When GOAT stops an idle `agy acp` process (Part 4 P4-D) and later spawns a fresh process calling
//! `session/resume`, `agy` (1.5.30, and still 1.6.3) injects an internal `<SYSTEM_MESSAGE>` claiming all
//! subagents and background tasks were stopped due to `"server restart"`, even when `goat2-host` never
//! restarted and no tracked work was interrupted. The program writes it straight into the model's
//! context: it is on no ACP message, so GOAT cannot remove it. `session/load` instead of a resume, or
//! `session/close` before the exit, does not prevent it, and a repeated resume (mcp_ready.rs) adds no second one.
//!
//! Keeping a bounded, host-lifetime registry on [super::AcpEngineFactory] (shared via `Arc` across
//! `for_target` clones) survives `Actor::evict` while automatically starting empty after a real
//! `goat2-host` restart. Any crash, unexpected exit, force stop, or expired unreported background
//! command clears/refuses the marker so genuine restarts are never masked.

use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;

use serde_json::Value;

/// Maximum idle-reclaimed session markers kept in memory per factory.
const MAX_IDLE_RECLAIMED_SESSIONS: usize = 512;

/// Concise, neutral one-shot context note prepended to the first resumed turn after a planned
/// GOAT idle reclaim of an Antigravity session. Scoped strictly to this single resume turn (never
/// a standing rule for later genuine restarts), avoids parser trigger words like "subagent",
/// "background task", or "completed", and makes no false claim about untracked daemons.
pub(super) const ANTIGRAVITY_IDLE_RESUME_CLARIFICATION: &str = "[GOAT runtime note: GOAT cleanly stopped and resumed this idle Antigravity process to save memory. The GOAT host did not restart or crash; any generic \"server restart\" notice at the start of this turn is a false alarm from that planned recycle and applies only to this resume.]";

/// Bounded, host-lifetime set of `(provider_instance_key, session_id)` pairs that were cleanly
/// stopped for planned idle reclaim with zero interrupted work.
#[derive(Default)]
pub(super) struct IdleReclaimedSessions {
    inner: Mutex<IdleReclaimedSet>,
}

#[derive(Default)]
struct IdleReclaimedSet {
    order: VecDeque<(String, String)>,
    keys: HashSet<(String, String)>,
}

impl IdleReclaimedSessions {
    /// Record `(instance_key, session_id)` after a verified clean idle-reclaim shutdown.
    pub(super) fn record(&self, instance_key: &str, session_id: &str) {
        let sid = session_id.trim();
        if sid.is_empty() {
            return;
        }
        let key = (instance_key.to_owned(), sid.to_owned());
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.keys.contains(&key) {
            return;
        }
        while guard.order.len() >= MAX_IDLE_RECLAIMED_SESSIONS {
            if let Some(oldest) = guard.order.pop_front() {
                guard.keys.remove(&oldest);
            }
        }
        guard.order.push_back(key.clone());
        guard.keys.insert(key);
    }

    /// Remove and return whether `(instance_key, session_id)` was marked as cleanly idle-reclaimed.
    pub(super) fn take(&self, instance_key: &str, session_id: &str) -> bool {
        let sid = session_id.trim();
        if sid.is_empty() {
            return false;
        }
        let key = (instance_key.to_owned(), sid.to_owned());
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let removed = guard.keys.remove(&key);
        if removed {
            guard.order.retain(|existing| existing != &key);
        }
        removed
    }

    /// Clear any marker for `(instance_key, session_id)` (on crash, non-idle stop, or retirement).
    pub(super) fn remove(&self, instance_key: &str, session_id: &str) {
        let _ = self.take(instance_key, session_id);
    }
}

/// True when an inbound ACP `session/update` `notice` frame carries `agy`'s exact generic
/// `"stopped due to server restart"` notice text. Only applied on a resumed turn whose session was
/// cleanly stopped by planned GOAT idle reclaim.
pub(super) fn is_false_server_restart_notice(update: &Value) -> bool {
    if update.get("sessionUpdate").and_then(Value::as_str) != Some("notice") {
        return false;
    }
    let title = update
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let description = update
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let combined = format!("{title}\n{description}").to_ascii_lowercase();
    combined.contains("have been stopped due to server restart")
        && (combined.contains("all your subagents and background tasks")
            || combined.contains("all your background tasks"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn registry_records_consumes_once_and_scopes_by_instance() {
        let reg = IdleReclaimedSessions::default();
        reg.record("antigravity", "sess-1");
        assert!(!reg.take("antigravity-2", "sess-1"));
        assert!(reg.take("antigravity", "sess-1"));
        assert!(!reg.take("antigravity", "sess-1"));

        reg.record("antigravity", "sess-2");
        reg.remove("antigravity", "sess-2");
        assert!(!reg.take("antigravity", "sess-2"));
    }

    #[test]
    fn false_restart_notice_matcher_is_tight() {
        assert!(is_false_server_restart_notice(&json!({
            "sessionUpdate": "notice",
            "title": "[Notice] All your subagents and background tasks have been stopped due to server restart."
        })));
        assert!(is_false_server_restart_notice(&json!({
            "sessionUpdate": "notice",
            "title": "Runtime notice",
            "description": "[Notice] All your background tasks have been stopped due to server restart. Please resume."
        })));
        assert!(!is_false_server_restart_notice(&json!({
            "sessionUpdate": "notice",
            "title": "Server restart scheduled for maintenance"
        })));
        assert!(!is_false_server_restart_notice(&json!({
            "sessionUpdate": "user_message_chunk",
            "title": "[Notice] All your subagents and background tasks have been stopped due to server restart."
        })));
    }
}
