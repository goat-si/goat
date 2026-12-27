//! Persisted remote-dispatch state types and pure digest/fingerprint helpers (moved out of
//! `goat2-host-core/src/mcp/remote_dispatch/state.rs` to keep `goat2-host-core` thin).

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::api::CommandReply;
use crate::mcp::artifact_transfer::protocol::PutReceipt;
use crate::mcp::completion_rules::{AwaitedResult, CompletionGate};
use goat2_host_peer::framing::{
    DispatchedThread, LaunchReceipt, LocalLaunchBinding, PendingCancel, RemoteOriginBinding,
};

/// A digest of an ordered attachment manifest (name, size, SHA-256); `None` without files.
pub fn manifest_digest(
    manifest: &[goat2_host_peer::rpc::AgentAttachmentManifestEntry],
) -> Option<String> {
    if manifest.is_empty() {
        return None;
    }
    let mut text = String::new();
    for m in manifest {
        text.push_str(&format!(
            "{}
{}
{}
",
            m.name, m.size_bytes, m.sha256
        ));
    }
    Some(
        Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// The fingerprint of a launch's arguments, the key left out (attachment paths are in it).
pub fn args_fingerprint<T: Serialize>(unkeyed: &T) -> String {
    let json = serde_json::to_string(unkeyed).unwrap_or_default();
    Sha256::digest(json.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A peer's `thread.organize` that changed (or confirmed) a thread here, kept under
/// `<peer node>:<caller thread>:organize:<clientRequestId>` so the same key answers the same
/// result across the hop and never applies twice (an unarchive in between stays).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeReceipt {
    pub fingerprint: String,
    /// None while pending: reserved before the change, not yet recorded as done.
    #[serde(default)]
    pub response: Option<Value>,
    /// Unix seconds when it was recorded.
    pub at: i64,
}

/// Organize receipts are kept this long, and at most [MAX_ORGANIZE_RECEIPTS] of them (oldest go
/// first): the caller's own key store keeps a key for good, this only covers the hop.
pub const ORGANIZE_RECEIPT_HOLD_SECS: i64 = 7 * 24 * 60 * 60;
pub const MAX_ORGANIZE_RECEIPTS: usize = 2048;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedState {
    #[serde(default)]
    pub origin_bindings: HashMap<String, RemoteOriginBinding>,
    #[serde(default)]
    pub local_launches: HashMap<String, LocalLaunchBinding>,
    /// Numeric creation depth survives an absent or detached launcher. It
    /// confers no relationship, access, reporting or wake rights.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub local_launch_depths: HashMap<String, u8>,
    /// A concurrent prune must not forget a reserved id before its card exists.
    #[serde(skip)]
    pub creating_local_launches: HashSet<String>,
    #[serde(default)]
    pub dispatched: HashMap<String, DispatchedThread>,
    /// Cancels of dispatched threads still to reach their machine, by correlation id (a bot whose
    /// tools narrowed, lane goat2_p7_host_events S1b): retried with backoff until the peer answers.
    #[serde(default)]
    pub pending_cancels: HashMap<String, PendingCancel>,
    #[serde(default)]
    pub launch_receipts: HashMap<String, LaunchReceipt>,
    #[serde(default)]
    pub ui_launch_receipts: HashMap<String, UiLaunchReceipt>,
    #[serde(default)]
    pub organize_receipts: HashMap<String, OrganizeReceipt>,
    /// Device id -> last launch time, in Unix seconds. Independent of UI connections.
    #[serde(default)]
    pub remote_card_holds: HashMap<String, i64>,
    /// Watched thread id -> its held run end and last self-reported run ([completion_gate]).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub completion_gates: HashMap<String, CompletionGate>,
    /// Correlation id -> the thread that waits on that launch's or dispatch's result.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub awaited_results: HashMap<String, AwaitedResult>,
    /// Dispatches whose launcher unwatched them (`thread.unwatch` with host), by correlation id:
    /// the other machine still sends their run ends, and a completed one is dropped here.
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    pub unwatched_dispatches: HashSet<String>,
    /// Artifact pushes this host published, by `<peer>:<caller thread>:<clientRequestId>` (lane AT
    /// PR 4 review r2): a retry of the key answers the file it published.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub artifact_puts: HashMap<String, PutReceipt>,
}

/// A local launch taken out of the ledger ([PersistedState::cut_local_launch]).
pub struct CutLaunch {
    binding: LocalLaunchBinding,
    gate: Option<CompletionGate>,
    settled: bool,
}

impl PersistedState {
    /// Records `entry` in the dispatch ledger. A dispatch its launcher unwatched stays unwatched
    /// when it is recorded again (a launch replayed under the same correlation).
    pub fn record_dispatch(&mut self, mut entry: DispatchedThread) {
        if self.unwatched_dispatches.contains(&entry.correlation_id) {
            entry.notify_on_completion = false;
        }
        self.dispatched.insert(entry.correlation_id.clone(), entry);
    }

    /// Drops a dispatch from the ledger together with its unwatched mark.
    pub fn forget_dispatch(&mut self, correlation_id: &str) {
        self.dispatched.remove(correlation_id);
        self.unwatched_dispatches.remove(correlation_id);
    }

    /// Ends the launch of `thread` on this machine: its binding, the run end held for its launcher
    /// and the launcher's wait on it (settled at the launcher's log position `seq`).
    pub fn cut_local_launch(&mut self, thread: &str, seq: u64) -> Option<CutLaunch> {
        let binding = self.local_launches.remove(thread)?;
        let gate = self.completion_gates.remove(thread);
        let wait = self.awaited_results.get_mut(&binding.correlation_id);
        let settled = wait.is_some_and(|wait| {
            wait.settled_seq.is_none() && {
                wait.settled_seq = Some(seq);
                true
            }
        });
        Some(CutLaunch {
            binding,
            gate,
            settled,
        })
    }

    /// Puts back what [Self::cut_local_launch] took, when the detach it belonged to failed.
    pub fn restore_local_launch(&mut self, cut: CutLaunch) {
        if cut.settled
            && let Some(wait) = self.awaited_results.get_mut(&cut.binding.correlation_id)
        {
            wait.settled_seq = None;
        }
        let thread = cut.binding.thread_id.as_str().to_owned();
        if let Some(gate) = cut.gate {
            self.completion_gates.insert(thread.clone(), gate);
        }
        self.local_launches.insert(thread, cut.binding);
    }

    /// Drops unwatched marks whose dispatch the ledger no longer has.
    pub fn prune_unwatched(&mut self) {
        let dispatched = &self.dispatched;
        self.unwatched_dispatches
            .retain(|correlation_id| dispatched.contains_key(correlation_id));
    }

    /// A dispatch kept under a new correlation id (the peer answered with its own): its wait on
    /// the result follows, replacing one already kept there.
    pub fn rename_wait(&mut self, from: &str, to: &str) {
        if let Some(wait) = self.awaited_results.remove(from) {
            self.awaited_results.insert(to.to_owned(), wait);
        }
    }

    /// An unwatched dispatch has no wait on its result: one it holds is settled at the waiting
    /// thread's log position `seq`.
    pub fn settle_unwatched_wait(&mut self, correlation_id: &str, seq: u64) {
        if self.unwatched_dispatches.contains(correlation_id)
            && let Some(wait) = self.awaited_results.get_mut(correlation_id)
            && wait.settled_seq.is_none()
        {
            wait.settled_seq = Some(seq);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiLaunchReceipt {
    pub fingerprint: String,
    pub reply: Option<CommandReply>,
}

#[cfg(test)]
mod depth_tests {
    use super::*;

    #[test]
    fn old_dispatch_state_loads_and_depth_survives_a_restart() {
        let mut state: PersistedState = serde_json::from_str("{}").unwrap();
        assert!(state.local_launch_depths.is_empty());
        state.local_launch_depths.insert("child".into(), 4);
        let saved = serde_json::to_value(&state).unwrap();
        assert_eq!(saved["localLaunchDepths"]["child"], 4);
        let loaded: PersistedState = serde_json::from_value(saved).unwrap();
        assert_eq!(loaded.local_launch_depths["child"], 4);
    }
}
