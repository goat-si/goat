//! The private local artifact store (GOAT Artifacts P1-A, `docs/design/artifacts-p1a.md`) on the host:
//! the `artifacts_store_enabled` switch, opening the store at host open, and detaching artifacts
//! from threads that are deleted for good.
//!
//! On by default; `GOAT2_ARTIFACTS_STORE=0` (also `false` or `off`) disables the store.
//! The `artifacts/1` capability and `artifact.*` tools follow the open store.

use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use std::collections::HashSet;

use goat2_contracts::{ModelSelection, ThreadId};
use goat2_host_ports::artifact_host;
pub(crate) use goat2_host_ports::artifact_host::{open_store, render_error};
use goat2_host_store::artifacts::ArtifactStore;

use crate::core::Host;

/// When `HostOptions::artifacts_store_enabled` is `None`, `GOAT2_ARTIFACTS_STORE` disables the
/// default-on store only for `0`, `false`, or `off` (case-insensitive). Read when the host is made.
pub const SWITCH_ENV: &str = "GOAT2_ARTIFACTS_STORE";

/// The switch as the environment sets it.
pub fn enabled_from_env() -> bool {
    !std::env::var(SWITCH_ENV).is_ok_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        )
    })
}

/// Artifact changes a slow `subscribe_artifacts` client may fall behind by before it skips ahead
/// (it can re-list; the frames are metadata hints).
pub(crate) const UPDATES_CAPACITY: usize = 256;

/// How often the host runs the store's maintenance (P1-C blob GC past its grace, WAL checkpoint).
/// The store also runs it at open and every 64 writes; this pass frees blobs whose grace ended
/// while nothing was written.
pub const MAINTENANCE_EVERY: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// How often the whole store is checked again after the pass that follows a start.
const SWEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Starts the integrity sweep and the periodic maintenance pass when the store is open. Called
/// from [Host::start].
pub(crate) fn start_maintenance(host: &Host) {
    if host.artifact_store().is_none() {
        return;
    }
    let inner = &host.inner;
    if let Some(render) = inner.files.artifact_render() {
        let data = &inner.opts.data_dir;
        let weak = host.downgrade();
        let may_send = move |holder: &ThreadId, model: &ModelSelection| {
            (weak.upgrade()).is_some_and(|host| host.may_send_artifact_to(holder, model))
        };
        let may_send = Box::new(may_send);
        artifact_host::install_ai(render, data, &inner.providers, &inner.settings, may_send);
    }
    let weak = std::sync::Arc::downgrade(&host.inner);
    let store = move || weak.upgrade()?.files.artifacts().clone();
    let task = tokio::spawn(async move {
        loop {
            let Some(swept) = store() else { return };
            // Its own small steps with pauses, so writers never wait for a whole pass.
            let _ = tokio::task::spawn_blocking(move || swept.sweep_in_background()).await;
            let next = tokio::time::Instant::now() + SWEEP_EVERY;
            while tokio::time::Instant::now() < next {
                tokio::time::sleep(MAINTENANCE_EVERY).await;
                let Some(store) = store() else { return };
                let _ = tokio::task::spawn_blocking(move || store.maintain()).await;
            }
        }
    });
    host.track(&task);
}

impl Host {
    /// Whether an artifact's page may send what the artifact holds to `model`: what its chat holds, or
    /// the mark kept for a chat that is gone or for an artifact without one. No mark means it held none.
    pub(crate) fn may_send_artifact_to(&self, holder: &ThreadId, model: &ModelSelection) -> bool {
        let gone = self.inner.store.card(holder).is_none();
        (gone && self.left_workspace_data(holder).is_none())
            || self.may_send_thread_to(holder, model)
    }

    /// Marks an artifact that has no chat with what `writer` holds.
    pub fn mark_artifact(&self, artifact: &goat2_contracts::ArtifactId, writer: &ThreadId) {
        goat2_thread_store::off_async_workers(|| {
            let held = Ok(self.data_of_source(writer));
            let id = ThreadId::new(artifact.as_str());
            if self.leave_workspace_data(&id, held).is_err() {
                tracing::warn!(%artifact, "Google Workspace data in an artifact was not recorded");
            }
        });
    }

    /// `artifact_render_open` (GOAT Artifacts P1-C) from one UI connection: a frame URL for one
    /// version and, when a bridge was asked for, a handle bound to that connection. A caller
    /// without a connection (an agent, a peer) gets `not_allowed`: a bridge handle belongs to a
    /// person's open UI.
    pub(crate) async fn artifact_render_open(
        &self,
        conn: Option<(u64, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
        frame: crate::api::Command,
    ) -> crate::api::CommandReply {
        use goat2_host_assets::artifact_render::{OpenRender, OwnerSession};
        let crate::api::Command::ArtifactRenderOpen {
            artifact_id,
            version,
            shell,
            capabilities,
            machine,
            ..
        } = frame
        else {
            return Err(crate::api::command_error(
                crate::api::Reason::Internal,
                "not an artifact render request",
            ));
        };
        let Some(svc) = self.inner.files.artifact_render().clone() else {
            return Err(crate::api::command_error(
                crate::api::Reason::NotAvailable,
                "Artifacts are not turned on on this machine",
            ));
        };
        let Some((conn_id, alive)) = conn else {
            return Err(crate::api::command_error(
                crate::api::Reason::NotAllowed,
                "only an open GOAT window can render an artifact",
            ));
        };
        let owner = OwnerSession { conn_id, alive };
        if let Some(machine) = machine
            && crate::mcp::remote_dispatch::resolve_target_machine(self, &machine).is_some()
        {
            return crate::mcp::remote_dispatch::artifact_render_remote(
                self,
                &svc,
                owner,
                &machine,
                artifact_id,
                version,
                shell,
            )
            .await;
        }
        let req = OpenRender {
            owner,
            artifact_id,
            version,
            shell,
            capabilities: capabilities.unwrap_or_default(),
        };
        let opened = tokio::task::spawn_blocking(move || svc.open_local(req))
            .await
            .map_err(|_| {
                crate::api::command_error(
                    crate::api::Reason::Internal,
                    "the artifact could not be opened",
                )
            })?;
        match opened {
            Ok(render) => Ok(goat2_contracts::CommandValue {
                artifact_render: Some(Box::new(render)),
                ..Default::default()
            }),
            Err(error) => Err(render_error(error)),
        }
    }

    /// A UI connection closed: its frame URLs and bridge handles end.
    pub(crate) fn artifact_render_disconnect(&self, conn_id: u64) {
        if let Some(svc) = self.inner.files.artifact_render() {
            svc.disconnect(conn_id);
        }
    }

    /// `/api/artifacts/render/...` and `/api/artifacts/storage/...` (GOAT Artifacts P1-C): 404 for
    /// every path while the store is off.
    pub fn artifact_render_router(&self) -> axum::Router {
        goat2_host_assets::artifact_render::router(self.inner.files.artifact_render().clone())
    }

    /// Tells `subscribe_artifacts` clients about a committed artifact change (none listening is fine).
    /// A deleted artifact's links and AI consent end first.
    pub(crate) fn publish_artifact_update(
        &self,
        artifact: goat2_contracts::ArtifactRecord,
        deleted: bool,
    ) {
        if deleted {
            let (files, id) = (&self.inner.files, &artifact.artifact_id);
            artifact_host::forget(files.artifact_shares(), files.artifact_render(), id);
        }
        let _ = self
            .inner
            .files
            .artifact_updates()
            .send(crate::api::ArtifactUpdate { artifact, deleted });
    }

    /// The artifact store, when the switch is on and it opened.
    pub fn artifact_store(&self) -> Option<&ArtifactStore> {
        self.inner.files.artifacts().as_ref()
    }

    /// Detaches (`thread_id = NULL`) artifacts whose thread is gone for good: no live card and no
    /// unexpired, unrestored delete receipt. A soft-deleted thread keeps its artifacts linked, so a
    /// restore finds them; the artifacts themselves are never deleted. Blocking (SQLite); returns
    /// how many artifacts it detached.
    pub fn detach_gone_artifact_threads(&self) -> u64 {
        if self.artifact_store().is_none() {
            return 0;
        }
        let _guard = crate::thread_actions::RECEIPTS_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.detach_gone_artifact_threads_locked()
    }

    /// [Host::detach_gone_artifact_threads] for a caller that already holds `RECEIPTS_LOCK`. The
    /// lock is what makes the card and receipt reads agree: a soft delete commits its receipt
    /// under it before it removes the card, and a restore holds it while it brings the card back,
    /// so a thread without a card here either has a recoverable receipt or is gone for good.
    pub(crate) fn detach_gone_artifact_threads_locked(&self) -> u64 {
        let Some(store) = self.artifact_store() else {
            return 0;
        };
        let Ok(linked) = store.thread_ids() else {
            return 0;
        };
        if linked.is_empty() {
            return 0;
        }
        let Ok(receipts) = crate::thread_actions::read_delete_receipts(&self.inner.opts.data_dir)
        else {
            return 0;
        };
        let now = crate::thread_actions::rules::now_ms();
        let recoverable: HashSet<ThreadId> = receipts
            .into_iter()
            .filter(|r| {
                r.restored_at.is_none() && !crate::thread_actions::is_receipt_expired(r, now)
            })
            .map(|r| r.thread_id)
            .collect();
        let mut detached = 0;
        for thread_id in linked {
            if self.inner.store.card(&thread_id).is_none() && !recoverable.contains(&thread_id) {
                // Without its chat an artifact is known by its own id only. Not saved, it stays linked.
                let marked = self.left_workspace_data(&thread_id).is_none_or(|left| {
                    store.artifacts_of(&thread_id).is_ok_and(|ids| {
                        ids.iter().all(|id| {
                            let id = ThreadId::new(id.as_str());
                            self.leave_workspace_data(&id, Ok(left.clone())).is_ok()
                        })
                    })
                });
                if marked {
                    detached += store.detach_thread(&thread_id).unwrap_or(0);
                }
            }
        }
        detached
    }

    /// [Host::detach_gone_artifact_threads] off the async runtime.
    pub(crate) async fn detach_gone_artifact_threads_async(&self) {
        if self.artifact_store().is_none() {
            return;
        }
        let host = self.clone();
        let _ = tokio::task::spawn_blocking(move || host.detach_gone_artifact_threads()).await;
    }
}
