//! The attention, providers, projects, host status, artifacts and storage cleanup feeds.

use super::*;

mod host_status;
mod host_status_wire;
mod providers;

pub(super) use self::host_status::{StatusScope, host_status, takes_vault_items};
#[cfg(test)]
pub(super) use self::providers::providers_stamp_free_digest;
pub(super) use self::providers::{ProvidersFlush, flush_providers, providers};

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AttentionFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    sub_id: &'a str,
    events: &'a [goat2_contracts::attention::ChannelAttentionEvent],
    #[serde(skip_serializing_if = "Option::is_none")]
    gap: Option<goat2_contracts::AttentionGap>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectsFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    sub_id: &'a str,
    projects: &'a [goat2_contracts::Project],
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ArtifactUpdatedFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    sub_id: &'a str,
    artifact: &'a goat2_contracts::ArtifactRecord,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    deleted: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StorageCleanupReportFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    sub_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    report: Option<&'a goat2_contracts::storage_cleanup::StorageCleanupReport>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StorageCleanupRunFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    sub_id: &'a str,
    run: &'a goat2_contracts::storage_cleanup::StorageCleanupRun,
}

// Compile-time exhaustiveness guard: adding or renaming fields on any of these
// HostFrame variants forces updating the corresponding borrowed serializer above.
const _: fn(&HostFrame) = |frame| match frame {
    HostFrame::Attention {
        sub_id: _,
        events: _,
        gap: _,
    }
    | HostFrame::Projects {
        sub_id: _,
        projects: _,
    }
    | HostFrame::ArtifactUpdated {
        sub_id: _,
        artifact: _,
        deleted: _,
    }
    | HostFrame::StorageCleanupReport {
        sub_id: _,
        report: _,
    }
    | HostFrame::StorageCleanupRun { sub_id: _, run: _ } => {}
    _ => {}
};

static PROJECTS_WIRE: std::sync::LazyLock<LatestShared<Vec<goat2_contracts::Project>>> =
    std::sync::LazyLock::new(LatestShared::default);

/// `subscribe_attention`: events after `afterSequence` (all when absent) in pages, oldest first,
/// then each new event as it is written; one frame per page, none while nothing is new.
///
/// Waits until the connection queue is under half its cap before each page and sends pages whole,
/// so slow clients resume without backlog or duplicate events. Lost pruned ranges are reported as
/// `gap {from, to}` once the subscription has a cursor position.
pub(super) async fn attention(
    host: Arc<dyn WsHost>,
    mut rx: tokio::sync::watch::Receiver<u64>,
    tx: Tx,
    sub_id: String,
    after: Option<u64>,
) {
    let full = tx.unbounded();
    let mut last = after.unwrap_or(0);
    let mut cursor = after.is_some();
    loop {
        rx.borrow_and_update();
        loop {
            if !tx.has_burst_room() {
                tx.wait_drained().await;
            }
            let h = Arc::clone(&host);
            let from = last;
            let Ok(Ok(page)) = tokio::task::spawn_blocking(move || h.attention_after(from)).await
            else {
                tracing::error!(target: "goat2_host_ws::ws", "an attention read failed; the subscription ends");
                error(
                    &full,
                    Some(sub_id),
                    None,
                    "store_error",
                    "the attention feed stopped: reading its events failed",
                );
                return;
            };
            let lost = page.gap.filter(|gap| gap.to > last);
            let gap = lost
                .filter(|_| cursor)
                .map(|gap| goat2_contracts::AttentionGap {
                    from: gap.from.max(last + 1),
                    to: gap.to,
                });
            let floor = lost.map_or(last, |gap| gap.to);
            let events: Vec<_> = page
                .events
                .into_iter()
                .filter(|e| e.sequence > floor)
                .collect();
            let Some(newest) = events.last().map(|e| e.sequence).or(lost.map(|g| g.to)) else {
                break;
            };
            if events.is_empty() && gap.is_none() {
                last = newest;
                continue;
            }
            if let Some(gap) = gap {
                tracing::warn!(
                    target: "goat2_host_ws::ws",
                    sub_id = %sub_id,
                    from = gap.from,
                    to = gap.to,
                    "attention events were lost before this subscription got them"
                );
            }
            last = newest;
            cursor = true;
            send(
                &full,
                AttentionFrame {
                    kind: "attention",
                    sub_id: &sub_id,
                    events: &events,
                    gap,
                },
            );
            tx.burst_done();
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// Which card each thread was last sent at, for one cards subscription.
///
/// Each card is judged against its own thread's last sequence and the store answer floor so a
/// late-arriving live card already covered by the store answer is dropped without dropping
/// older-sequence cards belonging to other threads.
#[derive(Debug, Default)]
pub(super) struct CardsSeen {
    /// Cards at or below this floor are covered by the client resume cursor or store answer.
    pub(super) floor: u64,
    pub(super) by_thread: HashMap<ThreadId, u64>,
}

impl CardsSeen {
    pub(super) fn from_cursor(floor: u64) -> Self {
        Self {
            floor,
            by_thread: HashMap::new(),
        }
    }

    /// The subscriber already has this card version (a [CardUpdate::Refreshed] re-send of it).
    pub(super) fn has(&self, thread: &ThreadId, card_seq: u64) -> bool {
        card_seq
            <= self
                .by_thread
                .get(thread)
                .copied()
                .unwrap_or(0)
                .max(self.floor)
    }

    /// True when this card (or removal) is newer than what the thread was last sent at.
    pub(super) fn fresh(&mut self, thread: &ThreadId, card_seq: u64) -> bool {
        if card_seq <= self.floor {
            return false;
        }
        if let Some(seen) = self.by_thread.get_mut(thread) {
            if card_seq <= *seen {
                return false;
            }
            *seen = card_seq;
            return true;
        }
        self.by_thread.insert(thread.clone(), card_seq);
        true
    }

    /// Raises `floor` and drops every `by_thread` entry now covered by it, freeing per-thread
    /// `ThreadId` allocations accumulated during a full bootstrap answer (thousands of threads).
    pub(super) fn advance_floor(&mut self, floor: u64) {
        self.floor = self.floor.max(floor);
        self.by_thread.retain(|_, seq| *seq > self.floor);
        self.by_thread.shrink_to_fit();
    }
}

/// `subscribe_projects`: the whole list of live projects at once, then again after every change.
pub(super) async fn projects(
    mut rx: tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>,
    tx: Tx,
    sub_id: String,
) {
    let full = tx.unbounded();
    loop {
        {
            let borrowed = rx.borrow_and_update();
            let shared = PROJECTS_WIRE.get_or_build(
                &*borrowed,
                || borrowed.clone(),
                || {
                    SharedFrame::new(&ProjectsFrame {
                        kind: "projects",
                        sub_id: "",
                        projects: &borrowed,
                    })
                },
            );
            match shared {
                Some(frame) => send_shared(&full, &sub_id, &frame),
                None => send(
                    &full,
                    ProjectsFrame {
                        kind: "projects",
                        sub_id: &sub_id,
                        projects: &borrowed,
                    },
                ),
            }
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// The error code that ends a `subscribe_artifacts` feed which missed changes: the client lists
/// artifacts again and subscribes again.
pub(super) const ARTIFACTS_RESYNC: &str = "artifacts_resync";

/// `subscribe_artifacts`: one `artifact_updated` per committed artifact change, through the
/// connection's capped sender. A client that falls behind receives `artifacts_resync` once its
/// queue drains and the feed ends.
pub(super) async fn artifacts_feed(
    mut rx: tokio::sync::broadcast::Receiver<goat2_host_ports::api::ArtifactUpdate>,
    tx: Tx,
    sub_id: String,
) {
    use tokio::sync::broadcast::error::RecvError;
    loop {
        match rx.recv().await {
            Ok(update) => {
                send(
                    &tx,
                    ArtifactUpdatedFrame {
                        kind: "artifact_updated",
                        sub_id: &sub_id,
                        artifact: &update.artifact,
                        deleted: update.deleted,
                    },
                );
                if tx.behind() {
                    break;
                }
            }
            Err(RecvError::Lagged(_)) => break,
            Err(RecvError::Closed) => return,
        }
    }
    tx.wait_drained().await;
    error(
        &tx,
        Some(sub_id),
        None,
        ARTIFACTS_RESYNC,
        "artifact changes were missed; list artifacts again and subscribe again",
    );
}

/// Streams the latest storage cleanup report (absent until a run finishes) and every cleanup run
/// state in publish order, checking for an updated report before emitting a finished run.
pub(super) async fn storage_cleanup_feed(
    mut rx: tokio::sync::watch::Receiver<
        Option<std::sync::Arc<goat2_contracts::storage_cleanup::StorageCleanupReport>>,
    >,
    mut runs: Option<goat2_host_ports::api::StorageCleanupRunWatch>,
    tx: Tx,
    sub_id: String,
) {
    use goat2_contracts::storage_cleanup::StorageCleanupRunState;
    let send_report = |rx: &mut tokio::sync::watch::Receiver<
        Option<std::sync::Arc<goat2_contracts::storage_cleanup::StorageCleanupReport>>,
    >| {
        let report = rx.borrow_and_update().as_ref().map(Arc::clone);
        send(
            &tx,
            StorageCleanupReportFrame {
                kind: "storage_cleanup_report",
                sub_id: &sub_id,
                report: report.as_deref(),
            },
        );
    };
    let mut sent = 0u64;
    let mut send_runs = |runs: &mut goat2_host_ports::api::StorageCleanupRunWatch,
                         rx: &mut tokio::sync::watch::Receiver<_>| {
        let pending = runs.borrow_and_update().since(sent);
        for (seq, run) in pending {
            if run.state != StorageCleanupRunState::Running && rx.has_changed().unwrap_or(false) {
                send_report(rx);
            }
            send(
                &tx,
                StorageCleanupRunFrame {
                    kind: "storage_cleanup_run",
                    sub_id: &sub_id,
                    run: &run,
                },
            );
            sent = seq;
        }
    };
    send_report(&mut rx);
    if let Some(runs) = runs.as_mut() {
        send_runs(runs, &mut rx);
    }
    loop {
        // `changed()` marks what it waited for as seen, so remember which one woke.
        let (report_woke, run_woke) = match runs.as_mut() {
            Some(runs) => tokio::select! {
                changed = rx.changed() => match changed { Ok(()) => (true, false), Err(_) => return },
                changed = runs.changed() => match changed { Ok(()) => (false, true), Err(_) => return },
            },
            None => match rx.changed().await {
                Ok(()) => (true, false),
                Err(_) => return,
            },
        };
        if report_woke || rx.has_changed().unwrap_or(false) {
            send_report(&mut rx);
        }
        if let Some(runs) = runs.as_mut()
            && (run_woke || runs.has_changed().unwrap_or(false))
        {
            send_runs(runs, &mut rx);
        }
    }
}

#[cfg(test)]
#[path = "../feeds_status_poison_tests.rs"]
mod poison_tests;

#[cfg(test)]
#[path = "../feeds_status_providers_tests.rs"]
mod providers_tests;
