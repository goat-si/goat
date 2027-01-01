//! Host-level MCP surface effects: grants, code-mode probes, progress snapshots, screen/html/
//! attachment/worktree/project helpers, and `dispatch_extra`.

use super::*;

impl McpSurface {
    pub(super) async fn mcp_screen_tool_result(
        &self,
        grant: &McpGrant,
        path: &str,
        args: &Value,
        value: Value,
    ) -> Value {
        let reader = crate::core::workspace_relay::ResultReader::Thread(&grant.thread_id);
        Host::screen_tool_result(self, reader, path, args, value).await
    }

    pub(super) async fn mcp_slack_tool(&self, c: &Caller, p: &str, a: Value) -> SurfaceResult {
        slack::run(self, c, p, a).await.map_or_else(
            |e| SurfaceResult::err(e.surface_code(), e.code, e.message, e.retryable),
            SurfaceResult::ok,
        )
    }

    pub(super) fn mcp_discord_tool_gate(&self) -> goat2_contracts::DiscordToolGate {
        if !self.bot_channels_enabled() {
            return Default::default();
        }
        self.bot_channels()
            .map_or_else(Default::default, |m| m.discord_tools().gate())
    }

    pub(super) fn mcp_telegram_tool_gate(&self) -> goat2_contracts::TelegramToolGate {
        if !self.bot_channels_enabled() {
            return Default::default();
        }
        self.bot_channels()
            .map_or_else(Default::default, |m| m.telegram_tools().gate())
    }

    pub(super) async fn mcp_terminal_list(&self, c: &Caller, a: TerminalListArgs) -> SurfaceResult {
        let listed = super::super::mcp_terminal::list(self, c, a).await;
        super::super::mcp_terminal_activity::add(self, c, listed).await
    }

    pub(super) fn mcp_authorize_worktree_cleanup(
        &self,
        c: &Caller,
        a: &WorktreeCleanupArgs,
    ) -> Result<(), Box<SurfaceError>> {
        if a.dry_run {
            Ok(())
        } else {
            self.authorize_worktree_remover(c)
        }
    }

    pub(super) fn mcp_write_tool_output(
        &self,
        t: &ThreadId,
        n: &str,
        text: &str,
    ) -> Option<PathBuf> {
        self.may_read_saved_files(t)
            .then(|| Host::write_tool_output(self, t, n, text))
            .flatten()
    }

    pub(super) async fn mcp_person_thread_command(
        &self,
        frame: goat2_contracts::ClientFrame,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
        match frame {
            goat2_contracts::ClientFrame::DeleteFinishedThreads { .. } => {
                crate::mcp::thread_cleanup::command(self, frame).await
            }
            frame => crate::mcp::offload::offload_thread(self, frame).await,
        }
    }

    pub(super) fn mcp_authorize_thread_merge_back(
        &self,
        c: &Caller,
        a: &ThreadMergeBackArgs,
    ) -> Result<(), Box<SurfaceError>> {
        self.mcp_fork_target(c, a.source_thread_id.as_ref())?;
        self.mcp_fork_target(c, Some(&a.target_thread_id))
    }

    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    pub(super) async fn mcp_precheck_control_extended_write(
        &self,
        c: &Caller,
        p: &str,
        a: &Value,
    ) -> Result<(), SurfaceResult> {
        if p == "control.run" {
            return crate::mcp::control_plane::precheck_run(self, c, a).await;
        }
        if p == "environment.settings_update" {
            return crate::control::settings::precheck_update(self, c, a).await;
        }
        crate::mcp::control_extended::precheck_write(self, c, p, a)
    }

    pub(super) async fn mcp_screen_tools_enabled(&self) -> bool {
        let settings = self.settings_store().get();
        if settings.computer_use_enabled || settings.enable_agent_browser_access {
            return true;
        }
        // screen.app/tab/phone({ host }) drive another machine under that machine's own switches,
        // so a host with a bound peer keeps the cell runner listed whatever it allows itself.
        let has_peer = <Host as crate::api::WsHost>::fleet(self)
            .and_then(Result::ok)
            .is_some_and(|fleet| fleet.machines.len() > 1);
        has_peer || self.devices().any_agent_access_allowed().await
    }

    pub(super) async fn mcp_worktree_inventory(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeInventoryArgs,
    ) -> SurfaceResult {
        let repo = args.repo.as_deref().map(std::path::Path::new);
        let ctx = match self.caller_inventory_context(caller, repo) {
            Ok(ctx) => ctx,
            Err(refusal) => return *refusal,
        };
        let git = crate::worktree::git::Git::default();
        match crate::worktree::inventory::scan(&git, &ctx, repo).await {
            Ok(facts) => {
                let entries: Vec<_> = facts.into_iter().map(|f| f.entry).collect();
                // Sent as the host serializes it: WorktreeMcpInventoryResult's ProjectText would
                // trim a real path that ends in a space (review P2). tests/mcp_worktree.rs checks
                // the shape still decodes as the contract type.
                SurfaceResult::ok(json!({"worktrees": entries}))
            }
            Err(error) => inventory_error(error),
        }
    }

    pub(super) async fn mcp_authorize_workspace_write(
        &self,
        caller: &Caller,
        args: &WorkspaceWriteArgs,
    ) -> Result<(), SurfaceError> {
        self.workspace_write_root(caller, args)
            .await
            .map(|_| ())
            .map_err(|failure| match *failure {
                SurfaceResult::Error { error } => error,
                _ => SurfaceError::new(
                    ErrorCode::Internal,
                    "internal",
                    "Authorization failed",
                    false,
                ),
            })
    }

    pub(super) async fn mcp_authorize_project_update(
        &self,
        caller: &Caller,
        args: &crate::api::ProjectUpdateArgs,
    ) -> Result<(), SurfaceError> {
        if args.input.repository_actions_enabled.is_some() {
            return Err(SurfaceError::new(
                ErrorCode::PermissionDenied,
                "person_only",
                "Only a person can change repository actions",
                false,
            ));
        }
        crate::bot::capabilities::authorize_local_owner(self, caller, "Updating a project")
            .map_err(|error| *error)
    }

    pub(super) async fn mcp_project_read(
        &self,
        caller: &Caller,
        args: goat2_contracts::ProjectReadInput,
    ) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host(
            self,
            args.host.as_ref().map(|h| h.as_str()),
        ) {
            Ok(Some(peer)) => {
                let args = serde_json::to_value(&args).unwrap_or_default();
                let args = goat2_host_ports::remote_symmetry::without_host(args);
                let path = "project.read";
                return crate::mcp::remote_dispatch::project_remote(
                    self, caller, &peer, path, args,
                )
                .await;
            }
            Ok(None) => {}
            Err(refused) => return refused,
        }
        let projects = match self.forge_state().projects() {
            Ok(projects) => projects,
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        match projects.get(&args.project_id, false) {
            Some(project) => SurfaceResult::ok(goat2_contracts::ProjectReadResult {
                project,
                host: None,
            }),
            None => err(ErrorCode::NotFound, "not_found", "Project not found"),
        }
    }

    pub(super) fn mcp_grant(&self, token: &str) -> Option<McpGrant> {
        let matched = self.mcp_state().grant(token);
        // B-08 MCP boundary: never a grant for a confined API thread, whatever token it holds.
        if let Some(grant) = &matched
            && self.is_confined_thread(&grant.thread_id)
        {
            return None;
        }
        if matched.is_some() {
            return matched;
        }
        let tokens = self.secrets_state().client_tokens();
        if let Some(client_grant) = tokens.sign_in(token) {
            return Some(McpGrant::outside_client(client_grant));
        }
        None
    }

    pub(super) async fn mcp_screen_run(
        &self,
        caller: &Caller,
        args: goat2_contracts::ScreenRunRequest,
        screen_capable: bool,
    ) -> SurfaceResult {
        // The owned task outlives a disconnected MCP caller, so it can persist an in-flight
        // effect before releasing the run fence.
        let host = self.clone();
        let caller = caller.clone();
        let run = async move { host.screen_run_owned(&caller, args, screen_capable).await };
        let token = crate::auth::active_aside_token();
        match tokio::spawn(crate::auth::ACTIVE_ASIDE_TOKEN.scope(token, run)).await {
            Ok(result) => result,
            Err(_) => err(
                ErrorCode::Unavailable,
                "unknown_outcome",
                "The screen cell ended unexpectedly; its effects may have landed.",
            ),
        }
    }

    /// v1 apps/server/src/mcp/toolkits/html/handlers.ts:26-50, 80-95 @916b5ccc1b2: the caller's
    /// own thread only; exactly one of html and path; a path only from a full-access thread
    /// (the host reads the file for the caller, so a supervised thread passes the HTML its
    /// provider already let it read).
    pub(super) async fn mcp_html_list(&self, caller: &Caller, args: HtmlListArgs) -> SurfaceResult {
        if args.limit.is_some_and(|n| !(1..=100).contains(&n)) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_request",
                "limit must be between 1 and 100.",
            );
        }
        let assets = self.files_state().assets().clone();
        let thread = caller.thread_id.clone();
        match tokio::task::spawn_blocking(move || {
            assets.list_html(&thread, args.cursor.as_deref(), args.limit.unwrap_or(20))
        })
        .await
        {
            Ok(Ok(pages)) => SurfaceResult::ok(pages),
            _ => SurfaceResult::err(
                ErrorCode::Internal,
                "orchestration_error",
                "The saved HTML pages could not be listed.",
                false,
            ),
        }
    }

    /// v1 `goat_attachment_pending_list` (handlers.ts:144-158): the caller's unsent uploads in its
    /// own thread, whether their bytes arrived, and no URL or token.
    pub(super) async fn mcp_attachment_pending_list(
        &self,
        caller: &Caller,
        _: crate::api::AttachmentPendingListArgs,
    ) -> SurfaceResult {
        let uploads = self.files_state().uploads().clone();
        let thread = caller.thread_id.clone();
        let pending =
            match tokio::task::spawn_blocking(move || uploads.pending(&thread, &thread)).await {
                Ok(pending) => pending,
                Err(e) => return internal(e),
            };
        let mut entries = Vec::with_capacity(pending.len());
        for upload in pending {
            let mut entry = match serde_json::to_value(&upload.metadata) {
                Ok(value) => value,
                Err(e) => return internal(e),
            };
            entry["attachmentId"] = json!(upload.attachment_id);
            entry["expiresAt"] = json!(upload.expires_at);
            entry["uploaded"] = json!(upload.uploaded);
            if let Some(duration_ms) = upload.duration_ms {
                entry["durationMs"] = json!(duration_ms);
            }
            if let Some(width) = upload.width {
                entry["width"] = json!(width);
            }
            if let Some(height) = upload.height {
                entry["height"] = json!(height);
            }
            entries.push(entry);
        }
        SurfaceResult::ok(json!({ "uploads": entries }))
    }

    pub(super) async fn mcp_host_status_impl(
        &self,
        args: crate::api::HostStatusArgs,
    ) -> SurfaceResult {
        let compact = args.compact == Some(true);
        let mut answer = crate::mcp::host_status::execute(self, args).await;
        if compact {
            goat2_host_ports::mcp::host_status_compact::compact_answer(&mut answer);
        }
        answer
    }

    pub(super) async fn mcp_resolve_code_mode_exposed(&self, grant: &McpGrant) -> bool {
        if grant.client.is_some() {
            return false;
        }
        let gate_reason = self.screen_state().sandbox_probe().gate_reason();
        // A process that starts with the code-mode skill off gets goat_run frozen out of tools/list.
        let mut grant = grant.clone();
        let disabled = self.settings_store().get().disabled_built_in_skills;
        grant.code_mode_setting = effective_code_mode(grant.code_mode_setting, &disabled);
        self.mcp_state()
            .code_mode_probes()
            .resolve_exposed_with_sandbox(
                &grant,
                crate::mcp::code_mode::DEFAULT_PROBE_WAIT,
                gate_reason.as_deref(),
            )
            .await
    }

    pub(super) fn mcp_is_code_mode_disabled_live(&self, grant: &McpGrant) -> bool {
        // The code-mode built-in skill turned off in Settings refuses code.run in running
        // sessions too (tools/list stays frozen for prompt-cache stability).
        let disabled = self.settings_store().get().disabled_built_in_skills;
        if code_mode_off(grant.code_mode_setting, &disabled) {
            return true;
        }
        grant
            .provider_instance_id
            .as_deref()
            .and_then(|id| self.provider_registry().instance(id))
            .is_some_and(|inst| {
                crate::providers::settings::code_mode_of(&inst.config)
                    == goat2_contracts::ProviderCodeMode::Off
            })
    }

    pub(super) fn mcp_provider_version(&self, grant: &McpGrant) -> Option<String> {
        grant
            .provider_instance_id
            .as_deref()
            .and_then(|id| self.provider_registry().probe_version(id))
    }

    pub(super) fn mcp_record_mcp_initialize(
        &self,
        grant: &McpGrant,
        client_name: Option<&str>,
        has_native_code_mode: bool,
    ) {
        if let Some(client) = &grant.client {
            if let Some(name) = client_name {
                crate::mcp::external_jobs::note_client_name(self, client, name);
            }
            return;
        }
        self.mcp_state().code_mode_probes().record_mcp_initialize(
            &grant.thread_id,
            grant.process_generation,
            client_name,
            has_native_code_mode,
        );
    }

    pub(super) fn mcp_redact_text(&self, text: &str) -> String {
        let without_live = self.secrets_state().approval_values().redact(text);
        let without_secrets = crate::secrets::redact::redact_text(&without_live);
        crate::auth::redact_client_tokens(&without_secrets)
    }

    pub(super) async fn mcp_update_code_run_progress(
        &self,
        caller: &Caller,
        cell_id: &str,
        title: Option<String>,
        inner_calls: Vec<goat2_contracts::CodeRunInnerCall>,
        total: u32,
    ) {
        let snapshot = build_code_run_snapshot(cell_id, title, inner_calls, total);
        self.mcp_state().cell_recovery().set_active_code(
            &caller.thread_id,
            &caller.run_id,
            snapshot.clone(),
        );
        self.rebroadcast_code_run_progress(&caller.thread_id, &caller.run_id, &snapshot);
    }

    pub(super) async fn mcp_finish_code_run_progress(
        &self,
        caller: &Caller,
        cell_id: &str,
        title: Option<String>,
        inner_calls: Vec<goat2_contracts::CodeRunInnerCall>,
        total: u32,
    ) {
        let snapshot = build_code_run_snapshot(cell_id, title, inner_calls, total);
        self.mcp_state()
            .cell_recovery()
            .clear_active_code(&caller.thread_id, &caller.run_id);
        self.mcp_state().cell_recovery().record_completed_code(
            &caller.thread_id,
            &caller.run_id,
            snapshot.clone(),
        );
        self.rebroadcast_code_run_progress(&caller.thread_id, &caller.run_id, &snapshot);
    }

    pub(super) async fn mcp_dispatch_extra(
        &self,
        caller: &Caller,
        path: &str,
        args: serde_json::Value,
    ) -> Option<SurfaceResult> {
        if path == "repo.map" {
            return Some(self.mcp_repo_map(caller, args).await);
        }
        if crate::mcp::artifacts::handles(path) {
            return crate::mcp::artifacts::handle_host(self, caller, path, args).await;
        }
        if goat2_host_ports::mcp::goat_apps::handles(path) {
            return Some(crate::goat_apps::dispatch(self, caller, path, args).await);
        }
        if crate::mcp::device_dispatch::handles(path) {
            return crate::mcp::device_dispatch::handle_host(self, caller, path, args).await;
        }
        if crate::mcp::control_extended::handles(path) {
            return crate::mcp::control_extended::handle_host(self, caller, path, args).await;
        }
        if crate::mcp::project_secrets::handles(path) {
            return crate::mcp::project_secrets::handle_host(self, caller, path, args).await;
        }
        if crate::mcp::external_jobs::handles(path) {
            return crate::mcp::external_jobs::handle_host(self, caller, path, args).await;
        }
        if crate::mcp::thread_groups::handles(path) {
            return crate::mcp::thread_groups::handle_host(self, caller, path, args).await;
        }
        crate::mcp::extra_dispatch::handle_host(self, caller, path, args).await
    }
}
