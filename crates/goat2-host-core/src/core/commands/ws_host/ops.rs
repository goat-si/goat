//! Non-trivial [WsHost] helper operations: status, hooks, presence, appearance, phone & board.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use goat2_contracts::{
    BoardId, ClientAppearancePatch, ClientAppearanceSettings, CodexHooksRequest, CodexHooksResult,
    HostAdmission, KeybindingEntry,
};

use super::*;
use crate::api::{HostStatusValue, MediaCallerContext};

pub(super) fn boxed_cmd_err(reason: Reason, why: impl Into<String>) -> Box<CommandError> {
    Box::new(command_error(reason, why))
}

impl Host {
    pub(super) fn ws_sched_touch(&self) -> Arc<dyn Fn() + Send + Sync> {
        let sched = self.inner.sched.clone();
        Arc::new(move || sched.touch())
    }

    pub(super) fn ws_flush_doorbell_if_away(&self, became_away: bool) {
        if became_away && let Some(doorbell) = self.inner.doorbell.get() {
            doorbell.flush_held_on_away();
        }
    }

    pub(super) async fn ws_codex_hooks(
        &self,
        request: CodexHooksRequest,
    ) -> Option<Result<CodexHooksResult, CommandError>> {
        let tid = match &request {
            CodexHooksRequest::List { thread_id, .. }
            | CodexHooksRequest::Update { thread_id, .. } => thread_id.clone(),
        };
        let cwd = match tid {
            Some(ref id) => self
                .thread_media_context(id)
                .await
                .and_then(|ctx| ctx.workspace_root)
                .map(|p| p.display().to_string()),
            None => None,
        };
        Some(
            self.inner
                .providers
                .handle_codex_hooks(self, request, cwd)
                .await
                .map_err(super::super::providers::provider_refusal),
        )
    }

    pub(super) async fn ws_thread_media_context(
        &self,
        id: &ThreadId,
    ) -> Option<MediaCallerContext> {
        let card = self.inner.store.card(id)?;
        let ws = crate::worktree::wiring::resolve_thread_cwd(&card)
            .await
            .ok();
        Some(MediaCallerContext {
            workspace_root: ws.map(PathBuf::from),
            is_plan_mode: self.supplied_card_in_plan_mode(&card),
            runtime_mode: card.engine.runtime_mode,
        })
    }

    pub(super) async fn ws_command_from_phone_connection(
        &self,
        conn_id: u64,
        conn_alive: Arc<AtomicBool>,
        command: Command,
    ) -> CommandReply {
        let authorization = if is_remote_control(self, &command) {
            Ok(())
        } else {
            authorize_phone_workspace_change(self, &command).await
        };
        let mut result = match authorization {
            Ok(()) => handle_for_connection(self, conn_id, Some(conn_alive), command, true).await,
            Err(error) => Err(error),
        };
        if let Ok(value) = result.as_mut() {
            goat2_host_ports::scheduled_tasks::edit::strip_nonlocal_scheduled_task_fields(value);
        }
        crate::send_trace::finish_command(self.inner.diagnostics.as_ref(), &result);
        result
    }

    pub(super) fn ws_disconnect_ui(&self, conn_id: u64) {
        self.artifact_render_disconnect(conn_id);
        self.ws_flush_doorbell_if_away(self.inner.bot.presence().disconnect(conn_id));
        if let Some(links) = self.inner.mesh.pen_links_expect() {
            links.disconnect_ui(conn_id);
        }
    }

    pub(super) fn ws_update_presence(
        &self,
        conn_id: u64,
        is_phone: bool,
        update: goat2_host_kit::presence_registry::PresenceUpdate,
    ) {
        self.ws_flush_doorbell_if_away(self.inner.bot.presence().update(conn_id, is_phone, update));
    }

    pub(super) fn ws_update_appearance(
        &self,
        patch: ClientAppearancePatch,
    ) -> Result<ClientAppearanceSettings, Box<CommandError>> {
        use crate::appearance::AppearanceUpdateError;
        self.inner
            .appearance
            .update_person_appearance(patch)
            .map_err(|error| match error {
                AppearanceUpdateError::Invalid(why) => boxed_cmd_err(Reason::InvalidParams, why),
                AppearanceUpdateError::NotSaved(why) => boxed_cmd_err(Reason::NotAvailable, why),
            })
    }

    pub(super) fn ws_save_keybindings(
        &self,
        rules: Vec<KeybindingEntry>,
        if_absent: bool,
    ) -> Result<Vec<KeybindingEntry>, Box<CommandError>> {
        use crate::appearance::KeybindingsSaveError;
        self.inner
            .appearance
            .save_keybindings(rules, if_absent)
            .map_err(|error| match error {
                KeybindingsSaveError::Invalid(why) => boxed_cmd_err(Reason::InvalidParams, why),
                KeybindingsSaveError::NotSaved(why) => boxed_cmd_err(Reason::NotAvailable, why),
            })
    }

    pub(super) fn ws_host_status(&self) -> Option<HostStatusValue> {
        let pool = super::pool_status::read(self)?;
        let (pressure, disk) = self.pressure().to_contract();
        let admission = self.admission();
        Some(HostStatusValue {
            pressure,
            disk,
            admission: HostAdmission {
                running: u32::try_from(admission.running).unwrap_or(u32::MAX),
                waiting: u32::try_from(admission.waiting).unwrap_or(u32::MAX),
                // The contract lists at most 1000; waiting stays the true count.
                waiting_thread_ids: admission.held_by_pressure.into_iter().take(1000).collect(),
                max_runs: admission
                    .max_runs
                    .map(|m| u32::try_from(m).unwrap_or(u32::MAX)),
            },
            screen_relay_ready: self.inner.screen.screen_relay().serves()
                && self.inner.screen.screen_relay().tabs_available(),
            provider_routes: self.inner.providers.routes(),
            git_text_generation: crate::git_text::ready(self),
            folders_not_responding: crate::core::folders_not_responding(),
            pool_owner: pool.owner,
            pool_main: pool.main,
            pool_brain: pool.brain,
            vault_fence: None,
            vault_lock: None,
        })
    }

    pub(super) async fn ws_host_status_for_feed(&self, local: bool) -> Option<HostStatusValue> {
        // A busy state machine must never look like a transition back to standalone.
        loop {
            if let Some(mut status) = self.host_status() {
                status.vault_lock = super::secrets::vault_lock_status(self).await;
                if local {
                    status.vault_fence = self.vault_fence_status().await;
                }
                return Some(status);
            }
            if let Some(node) = self.control_plane().node() {
                node.read(|_| ()).await;
            }
        }
    }

    pub(super) fn ws_board_peer_name(&self, owner: &ThreadId, thread: &ThreadId) -> Option<String> {
        let rd = self.inner.mesh.remote_dispatch();
        let s = rd.state.lock().unwrap_or_else(|p| p.into_inner());
        goat2_host_peer::rpc::board_peer_name(s.persisted.dispatched.values(), owner, thread)
    }

    pub(super) async fn ws_begin_board_write(
        &self,
        board: &BoardId,
    ) -> Result<Option<Box<dyn Send + Sync>>, String> {
        let card = board
            .owner_thread_id()
            .and_then(|t| self.inner.store.card(&t));
        match card.and_then(|c| c.bot_id) {
            None => Ok(None),
            Some(_) => Ok(Some(Box::new(
                self.bot_runtime().begin_bot_write(self).await?,
            ))),
        }
    }
}
