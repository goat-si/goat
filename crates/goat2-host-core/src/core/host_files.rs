//! Artifacts, terminals, thread files, attachment uploads and recorded html.render pages, held
//! once as `Inner.files` (PART_HOT W4 A5).

use super::*;
use goat2_host_gateway::gateway::artifact_shares::ArtifactShares;
use goat2_host_kit::archive_teardown::ArchiveTeardownScheduler as ArchiveTeardown;

/// Files state, held once as `Inner.files` (PART_HOT W4 A5). The fields and their one lock
/// (`artifact_write_order`) are private to this module: only [Self::with_artifact_write_order]
/// takes it. The rest of the crate goes through the accessors.
pub struct FilesState {
    /// The private local artifact store when `artifacts_store_enabled` is on and it opened
    /// ([crate::artifacts]).
    artifacts: Option<goat2_host_store::artifacts::ArtifactStore>,
    /// Rendered artifact frames and their storage bridge (GOAT Artifacts P1-C), while the store is
    /// open.
    artifact_render: Option<Arc<goat2_host_assets::artifact_render::ArtifactRenderService>>,
    /// Links to this machine's artifacts, once the gateway is up ([crate::gateway::production]).
    artifact_shares: OnceLock<Arc<ArtifactShares>>,
    /// Committed artifact changes for `subscribe_artifacts` (GOAT Artifacts P1-B).
    artifact_updates: tokio::sync::broadcast::Sender<crate::api::ArtifactUpdate>,
    /// Serializes each artifact write with its publication, so subscribers see changes in commit
    /// order ([crate::mcp::artifacts]).
    artifact_write_order: std::sync::Mutex<()>,
    /// Terminals in herdr-core (lane P3-T); connects on first use.
    terminals: Arc<crate::terminal::TerminalService>,
    /// Process-local HMAC-SHA256 secret signing MCP `terminal.*` handles and cursors (v1
    /// `AgentTerminalTokens.ts`); never persisted or logged.
    terminal_token_secret: [u8; 32],
    /// Files a thread keeps for its frames and the URLs that serve them (P3-R).
    assets: Arc<crate::assets::AssetService>,
    /// Attachment uploads (C5-36): upload records, the PUT and send_input's resolution.
    uploads: Arc<crate::assets::uploads::AttachmentUploads>,
    /// html.render references kept per thread so a row whose engine lost the result still gets
    /// its page (html_render/recover.rs; v1 recordHtmlRender / takeHtmlRender).
    html_renders: crate::html_render::recover::Recorded,
    archive_teardown: Arc<ArchiveTeardown>,
    pub(super) project_servers: Arc<crate::projects::project_servers::ProjectServers>,
}

impl FilesState {
    pub(super) fn new(
        artifacts: Option<goat2_host_store::artifacts::ArtifactStore>,
        terminals: Arc<crate::terminal::TerminalService>,
        terminal_token_secret: [u8; 32],
        assets: Arc<crate::assets::AssetService>,
        uploads: Arc<crate::assets::uploads::AttachmentUploads>,
        archive_teardown_grace: Duration,
        project_servers: Arc<crate::projects::project_servers::ProjectServers>,
    ) -> Self {
        Self {
            artifact_render: artifacts.as_ref().map(|store| {
                Arc::new(
                    goat2_host_assets::artifact_render::ArtifactRenderService::new(
                        store.clone(),
                        // The same rule as the HTTP guard's default dev origins.
                        cfg!(debug_assertions),
                    ),
                )
            }),
            artifacts,
            artifact_shares: OnceLock::new(),
            artifact_updates: tokio::sync::broadcast::channel(crate::artifacts::UPDATES_CAPACITY).0,
            artifact_write_order: std::sync::Mutex::new(()),
            terminals,
            terminal_token_secret,
            assets,
            uploads,
            html_renders: Default::default(),
            archive_teardown: ArchiveTeardown::new_arc(archive_teardown_grace),
            project_servers,
        }
    }

    /// The artifact store, when the switch is on and it opened.
    pub(crate) fn artifacts(&self) -> &Option<goat2_host_store::artifacts::ArtifactStore> {
        &self.artifacts
    }

    /// The artifact frame renderer, while the store is open.
    pub(crate) fn artifact_render(
        &self,
    ) -> &Option<Arc<goat2_host_assets::artifact_render::ArtifactRenderService>> {
        &self.artifact_render
    }

    pub(crate) fn artifact_shares(&self) -> Option<&Arc<ArtifactShares>> {
        self.artifact_shares.get()
    }

    pub(crate) fn set_artifact_shares(&self, shares: Arc<ArtifactShares>) {
        let _ = self.artifact_shares.set(shares);
    }

    /// Committed artifact changes for `subscribe_artifacts`.
    pub(crate) fn artifact_updates(
        &self,
    ) -> &tokio::sync::broadcast::Sender<crate::api::ArtifactUpdate> {
        &self.artifact_updates
    }

    /// Runs `f` while holding the artifact write order (a poisoned lock is taken over, as the
    /// caller did), so a write and its publication are seen in commit order.
    pub(crate) fn with_artifact_write_order<R>(&self, f: impl FnOnce() -> R) -> R {
        let _order = self
            .artifact_write_order
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        f()
    }

    /// The terminal service.
    pub fn terminals(&self) -> &Arc<crate::terminal::TerminalService> {
        &self.terminals
    }

    /// The secret signing MCP `terminal.*` handles and cursors.
    pub(super) fn terminal_token_secret(&self) -> &[u8; 32] {
        &self.terminal_token_secret
    }

    /// Thread files and the URLs that serve them.
    pub fn assets(&self) -> &Arc<crate::assets::AssetService> {
        &self.assets
    }

    /// Attachment uploads.
    pub fn uploads(&self) -> &Arc<crate::assets::uploads::AttachmentUploads> {
        &self.uploads
    }

    /// html.render references kept per thread.
    pub fn html_renders(&self) -> &crate::html_render::recover::Recorded {
        &self.html_renders
    }

    pub fn archive_teardown(&self) -> &Arc<ArchiveTeardown> {
        &self.archive_teardown
    }
}
