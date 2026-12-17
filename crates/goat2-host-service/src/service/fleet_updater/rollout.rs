//! The fleet rollout journal (#4768): Child server updates a person selected together with this Hub's
//! own server survive the Hub's restart.
//!
//! A Hub's new server runs only after the restart that follows the apply, so its Children are skipped
//! for now. Before that restart begins (before the detached updater starts), the skipped Children are
//! written to `<dataDir>/fleet-rollout.json` (flushed, replaced atomically). Once this host runs the
//! Hub's new version, [FleetUpdater::resume_rollout] applies them through the same apply as the Update
//! dialog (one apply at a time, Hub-before-Children checks, the person's original gate), marks each one
//! done only on a final outcome, retries the others (a busy or offline Child), and removes the journal
//! when none is left or after [ROLLOUT_TTL_MS].

use std::path::{Path, PathBuf};

use goat2_contracts::fleet_update::{FleetApplyItemStatus, FleetServerKind};
use serde::{Deserialize, Serialize};

use super::FleetUpdater;

/// How long a rollout is resumed after it was written; then it is dropped and logged.
pub const ROLLOUT_TTL_MS: u64 = 6 * 60 * 60 * 1000;
/// How often unfinished Children are tried again.
pub const ROLLOUT_RETRY: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// One Child server of a rollout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutChild {
    /// Its fleet row id (`<target>:server`).
    pub id: String,
    /// Updated, already current or failed for good.
    #[serde(default)]
    pub done: bool,
    /// What the last attempt said.
    #[serde(default)]
    pub detail: Option<String>,
    /// Attempts that answered Failed (a timeout or an unknown answer from a member included).
    #[serde(default)]
    pub failures: u32,
}

/// Failed answers after which a Child is left to a person: a timeout or a member's unknown answer is
/// tried again, a refusal that repeats is not retried for hours.
pub const MAX_CHILD_FAILURES: u32 = 3;

/// `<dataDir>/fleet-rollout.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rollout {
    pub created_ms: u64,
    /// The server version this Hub restarts onto.
    pub hub_version: String,
    /// The person's "Force update now" (#4750) carries over.
    pub forced: bool,
    pub children: Vec<RolloutChild>,
}

/// What one [FleetUpdater::resume_rollout] call did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RolloutStep {
    /// No journal (or none configured).
    Nothing,
    /// Children are still to be updated; try again after [ROLLOUT_RETRY].
    Pending,
    /// Every Child reached a final outcome; the journal is gone.
    Finished,
    /// Dropped: too old (this Hub never came back on its new version in time, or Children still
    /// pending) or unreadable.
    Dropped(String),
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Writes the journal (flushed, atomic).
pub fn save(path: &Path, rollout: &Rollout) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(rollout).map_err(|e| e.to_string())?;
    crate::update::activation::write_atomic(path, &bytes)
}

/// Reads the journal; Ok(None) when there is none.
pub fn load(path: &Path) -> Result<Option<Rollout>, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| format!("unreadable fleet rollout journal: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

impl FleetUpdater {
    /// Where this host keeps its fleet rollout journal. The first call wins; unset (tests that do not
    /// opt in), nothing is written or resumed.
    pub fn set_rollout_journal(&self, path: PathBuf) {
        // The journal sits in the host's data folder, where the OpenCodex Child link keeps its record too.
        if let Some(dir) = path.parent() {
            self.child_link.set_data_dir(dir.to_path_buf());
        }
        let _ = self.rollout.set(path);
    }

    /// Records the Child servers skipped because this Hub restarts onto `hub_version`; merges into a
    /// journal already there (a second apply before the restart).
    pub(super) fn record_rollout(&self, hub_version: &str, forced: bool, child_ids: &[String]) {
        let Some(path) = self.rollout.get() else {
            return;
        };
        if child_ids.is_empty() {
            return;
        }
        let mut rollout = match load(path) {
            Ok(Some(old)) if old.hub_version == hub_version => old,
            _ => Rollout {
                created_ms: now_ms(),
                hub_version: hub_version.to_owned(),
                forced,
                children: Vec::new(),
            },
        };
        rollout.forced |= forced;
        for id in child_ids {
            match rollout.children.iter_mut().find(|c| &c.id == id) {
                Some(child) => {
                    child.done = false;
                    child.failures = 0;
                }
                None => rollout.children.push(RolloutChild {
                    id: id.clone(),
                    done: false,
                    detail: None,
                    failures: 0,
                }),
            }
        }
        if let Err(e) = save(path, &rollout) {
            tracing::warn!(error = %e, "fleet: could not record the Children to update after this restart");
        }
    }

    /// One pass over the rollout journal: drops it when it is too old; waits while this Hub does not run
    /// its new version yet; else applies the Children still pending and records each outcome.
    pub async fn resume_rollout(&self) -> RolloutStep {
        let Some(path) = self.rollout.get().cloned() else {
            return RolloutStep::Nothing;
        };
        let drop_with = |why: String| {
            tracing::warn!(reason = %why, "fleet: dropping the Child server updates left from a Hub restart");
            let _ = std::fs::remove_file(&path);
            RolloutStep::Dropped(why)
        };
        let mut rollout = match load(&path) {
            Ok(Some(rollout)) => rollout,
            Ok(None) => return RolloutStep::Nothing,
            Err(e) => return drop_with(e),
        };
        if now_ms().saturating_sub(rollout.created_ms) > ROLLOUT_TTL_MS {
            let left: Vec<&str> = rollout
                .children
                .iter()
                .filter(|c| !c.done)
                .map(|c| c.id.as_str())
                .collect();
            return drop_with(format!(
                "not finished in time; update {} from the Update dialog",
                left.join(", ")
            ));
        }
        // This Hub must run its new version first (Hub-before-Children).
        let _ = self
            .check_within(
                false,
                Some(vec!["local".to_owned()]),
                true,
                self.config.per_host_timeout,
                true,
                self.fleet_role(),
            )
            .await;
        let local = self.read_cache().and_then(|snapshot| {
            snapshot
                .check_result
                .app_and_servers
                .iter()
                .find(|e| e.is_local && e.kind == FleetServerKind::HostServer)
                .and_then(|e| e.current_version.clone())
        });
        // Still older (this process was not replaced yet: the detached updater may still be running,
        // or this host restarted before it switched) or unreadable: wait, until the journal expires.
        if !local
            .is_some_and(|v| goat2_fleet::auto_update::version_at_least(&v, &rollout.hub_version))
        {
            return RolloutStep::Pending;
        }
        let pending: Vec<String> = rollout
            .children
            .iter()
            .filter(|c| !c.done)
            .map(|c| c.id.clone())
            .collect();
        if !pending.is_empty() {
            let result = self.apply_with(pending, Vec::new(), rollout.forced).await;
            for item in &result.servers {
                let Some(child) = rollout.children.iter_mut().find(|c| c.id == item.id) else {
                    continue;
                };
                if item.status == FleetApplyItemStatus::Failed {
                    child.failures = child.failures.saturating_add(1);
                    tracing::warn!(child = %item.id, error = ?item.error, attempt = child.failures, "fleet: a Child server update after the Hub restart failed");
                }
                child.done = matches!(
                    item.status,
                    FleetApplyItemStatus::Updated | FleetApplyItemStatus::AlreadyCurrent
                ) || child.failures >= MAX_CHILD_FAILURES;
                child.detail = item.error.clone();
            }
        }
        if rollout.children.iter().all(|c| c.done) {
            let _ = std::fs::remove_file(&path);
            return RolloutStep::Finished;
        }
        if let Err(e) = save(&path, &rollout) {
            tracing::warn!(error = %e, "fleet: could not record the rollout's progress");
        }
        RolloutStep::Pending
    }

    /// Resumes the rollout until it finishes or is dropped: first after `first` (Pen links come up),
    /// then every [ROLLOUT_RETRY].
    pub async fn run_rollout(self: std::sync::Arc<Self>, first: std::time::Duration) {
        tokio::time::sleep(first).await;
        while self.resume_rollout().await == RolloutStep::Pending {
            tokio::time::sleep(ROLLOUT_RETRY).await;
        }
    }
}

/// Aborts its task when dropped (the rollout loop ends with the automatic-update loop that started it).
pub struct AbortOnDrop(pub tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
