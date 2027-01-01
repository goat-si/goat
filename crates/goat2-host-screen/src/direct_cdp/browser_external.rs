//! External-tab registration, policy snapshots, and checked close helpers split from `browser.rs`.

use super::browser::{Browser, SessionRole};
use super::lifecycle::{ExternalTabSummary, LifecycleError};
use super::tab::{Context, Controller, TabEntry, TabLifecycleState, UNRESOLVED_MAIN_FRAME};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Notify;
use tokio::time::Instant;

/// Synthetic thread key used for passive local-owner sidebar mirror entries that are not owned by
/// any agent thread. Never returned by agent tab listings or remote viewer lookups. Uses
/// `<scope>:<id>` shape so it is a valid [`ScreenRelayThreadKey`].
pub(crate) const PASSIVE_PREVIEW_THREAD_KEY: &str = "preview:passive";

impl Browser {
    /// Drops passive local-owner mirror entries whose external tab id is not in `keep_external_ids`.
    /// Never removes agent-owned or claimed thread tabs. Returns dropped tab ids.
    pub(crate) fn prune_passive_mirror_tabs(&self, keep_external_ids: &[i64]) -> Vec<String> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let drop_ids: Vec<String> = state
            .tabs
            .values()
            .filter(|t| {
                t.thread_key == PASSIVE_PREVIEW_THREAD_KEY
                    && t.external_tab_id
                        .is_none_or(|ext_id| !keep_external_ids.contains(&ext_id))
            })
            .map(|t| t.tab_id.clone())
            .collect();
        for id in &drop_ids {
            state.drop_tab(id);
        }
        drop_ids
    }

    /// Ensures a tracked or passive-mirror `TabEntry` exists for `external_tab_id` so local-owner
    /// sidebar previews can stream it without claiming agent ownership or consuming agent tab limits.
    pub(crate) fn ensure_passive_mirror_tab(
        &self,
        tab_id: String,
        summary: &ExternalTabSummary,
        keep_external_ids: &[i64],
    ) -> (
        Option<goat2_contracts::screen_relay::ScreenTabRef>,
        Vec<String>,
    ) {
        let mut keep = Vec::with_capacity(keep_external_ids.len() + 1);
        keep.extend_from_slice(keep_external_ids);
        keep.push(summary.external_tab_id);
        let dropped = self.prune_passive_mirror_tabs(&keep);
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = state
                .tabs
                .values_mut()
                .find(|t| t.external_tab_id == Some(summary.external_tab_id))
            {
                if !summary.url.is_empty() {
                    existing.url = summary.url.clone();
                }
                let Some(relay_id) =
                    goat2_contracts::screen_relay::ScreenRelayTabId::new(&existing.tab_id)
                else {
                    return (None, dropped);
                };
                return (
                    Some(goat2_contracts::screen_relay::ScreenTabRef {
                        thread_id: goat2_contracts::ThreadId::new(&existing.thread_key),
                        tab_id: relay_id,
                        generation: existing.generation,
                    }),
                    dropped,
                );
            }
        }
        let Ok((generation, minted)) =
            self.register_external_tab(PASSIVE_PREVIEW_THREAD_KEY, tab_id, summary, false)
        else {
            return (None, dropped);
        };
        let Some(relay_id) = goat2_contracts::screen_relay::ScreenRelayTabId::new(&minted) else {
            return (None, dropped);
        };
        (
            Some(goat2_contracts::screen_relay::ScreenTabRef {
                thread_id: goat2_contracts::ThreadId::new(PASSIVE_PREVIEW_THREAD_KEY),
                tab_id: relay_id,
                generation,
            }),
            dropped,
        )
    }

    /// Whether `thread_key` may take one more tab, asked before the extension opens it.
    pub(crate) fn has_room_for_tab(&self, thread_key: &str) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let of_thread = state
            .tabs
            .values()
            .filter(|t| t.thread_key == thread_key)
            .count();
        let non_passive_total = state
            .tabs
            .values()
            .filter(|t| t.thread_key != PASSIVE_PREVIEW_THREAD_KEY)
            .count();
        of_thread < self.tab_limits.0 && non_passive_total < self.tab_limits.1
    }

    /// Registers an external Chrome MV3 tab (opened via `open_tab` or claimed in-place via
    /// `claim_user_tab`) into this `Browser`'s shared `direct_cdp` tab table.
    ///
    /// Idempotent when the same `(thread_key, external_tab_id)` is already registered. A tab another
    /// thread had is taken over from it, unless a person holds it in that thread's live view.
    pub(crate) fn register_external_tab(
        &self,
        thread_key: &str,
        tab_id: String,
        summary: &ExternalTabSummary,
        agent_owned: bool,
    ) -> Result<(u64, String), &'static str> {
        // Check idempotency and tab limits under the state lock first.
        let existing_context = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = state.tabs.values().find(|t| {
                t.thread_key == thread_key && t.external_tab_id == Some(summary.external_tab_id)
            }) {
                return Ok((existing.generation, existing.tab_id.clone()));
            }
            if thread_key != PASSIVE_PREVIEW_THREAD_KEY {
                let thread_tabs = state
                    .tabs
                    .values()
                    .filter(|t| t.thread_key == thread_key)
                    .count();
                let non_passive_total = state
                    .tabs
                    .values()
                    .filter(|t| t.thread_key != PASSIVE_PREVIEW_THREAD_KEY)
                    .count();
                if thread_tabs >= self.tab_limits.0 || non_passive_total >= self.tab_limits.1 {
                    return Err("tab_limit");
                }
            }
            state
                .contexts
                .values()
                .find(|c| c.thread_key == thread_key && !c.ephemeral)
                .cloned()
        };

        let context = match existing_context {
            Some(ctx) => ctx,
            None => {
                let ctx_id = format!("chrome-ctx:{thread_key}");
                let ctx = Arc::new(Context {
                    id: ctx_id.clone(),
                    thread_key: thread_key.to_owned(),
                    ephemeral: false,
                    grants: super::guard::LoopbackGrants::default(),
                    _proxy: None,
                });
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state
                    .contexts
                    .entry(ctx_id)
                    .or_insert_with(|| ctx.clone())
                    .clone()
            }
        };

        let synthetic_id = format!("ext:{}", summary.external_tab_id);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut frame_sessions = HashMap::new();
        let mut paint_state = super::paint_guard::TabPaintState::from_external_summary(summary);
        if let Some(previous) = state.tabs.get_mut(&tab_id) {
            if previous.live.active {
                return Err("user_in_control");
            }
            // The debugger may still be attached, and Chrome does not announce its frames again.
            frame_sessions = std::mem::take(&mut previous.frame_sessions);
            previous.changed.notify_waiters();
            if summary.window_minimized.is_none() && previous.paint_state.window_minimized {
                paint_state.update_external_flags(summary.discarded, Some(true));
            }
        }
        state
            .sessions
            .insert(synthetic_id.clone(), SessionRole::Tab(tab_id.clone()));
        state.tabs.insert(
            tab_id.clone(),
            TabEntry {
                tab_id: tab_id.clone(),
                thread_key: thread_key.to_owned(),
                generation: 1,
                target_id: synthetic_id.clone(),
                session_id: synthetic_id,
                external_tab_id: Some(summary.external_tab_id),
                agent_owned,
                lifecycle_state: TabLifecycleState::DetachedIdle,
                must_look_again: false,
                frame_sessions,
                main_frame_id: UNRESOLVED_MAIN_FRAME.to_owned(),
                context,
                url: summary.url.clone(),
                title: summary.title.clone(),
                loader_id: None,
                nav_phase: "loaded",
                surface_generation: 1,
                doc_generation: 1,
                controller: Controller::Agent,
                live: Default::default(),
                logs: Default::default(),
                network: Default::default(),
                routes: Default::default(),
                downloads: Default::default(),
                uploads: Default::default(),
                popup: None,
                seen_secrets: Default::default(),
                seen_overflow: false,
                sweep: (false, false),
                needs_fresh_observe: false,
                unknown_effect: false,
                kept: None,
                dialog: None,
                dialog_seq: 0,
                emulation: None,
                world: None,
                pierced_closed_nodes: Default::default(),
                oopif: Default::default(),
                pending_file_chooser: None,
                screenshot_scale: None,
                op_lock: Arc::new(tokio::sync::Mutex::new(())),
                paint_state,
                changed: Arc::new(Notify::new()),
                load_fired: true,
            },
        );
        Ok((1, tab_id))
    }

    /// Snapshot of tracked tabs for policy enforcement (`(tab_id, external_tab_id, url, agent_owned)`).
    pub(crate) fn tracked_tabs_for_policy(&self) -> Vec<(String, Option<i64>, String, bool)> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .tabs
            .values()
            .map(|t| {
                (
                    t.tab_id.clone(),
                    t.external_tab_id,
                    t.url.clone(),
                    t.agent_owned,
                )
            })
            .collect()
    }

    /// Drops host tracking for an external tab without closing the user's browser tab.
    pub(crate) fn drop_tracked_tab(&self, tab_id: &str) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.drop_tab(tab_id);
    }

    /// Closes an external or headless tab cleanly.
    ///
    /// Returns `Ok(true)` when confirmed closed, `Ok(false)` when the tab was already absent or
    /// transport lost before confirmation, or `Err(LifecycleError)` when the extension explicitly
    /// refused to close (e.g. `UserOwnedTab`, `UserInControl`, `DevtoolsOpen`), leaving host tab
    /// tracking intact.
    pub(crate) async fn close_tab_checked(
        &self,
        tab_id: &str,
        deadline: Instant,
    ) -> Result<bool, LifecycleError> {
        let external = self.with_tab(tab_id, |t| (t.external_tab_id, t.agent_owned));
        if let Some((Some(ext_id), agent_owned)) = external {
            if !agent_owned {
                return Err(LifecycleError::UserOwnedTab);
            }
            match self.lifecycle().close_tab(ext_id, deadline).await {
                Ok(()) | Err(LifecycleError::TabClosed) => {
                    let _ = self
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .drop_tab(tab_id);
                    return Ok(true);
                }
                Err(
                    err @ (LifecycleError::UserOwnedTab
                    | LifecycleError::UserInControl
                    | LifecycleError::DevtoolsOpen),
                ) => return Err(err),
                Err(_) => return Ok(false),
            }
        }
        let Some(tab) = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drop_tab(tab_id)
        else {
            return Ok(false);
        };
        let closed = self
            .call_session(
                None,
                "Target.closeTarget",
                json!({"targetId": tab.target_id}),
                deadline,
            )
            .await;
        self.release_context(&tab.context, deadline).await;
        Ok(closed.is_ok())
    }

    /// Closes a tab and disposes its context when nothing else uses it. False when the tab was not
    /// open or the browser did not confirm closing its target (it may still be open).
    pub(crate) async fn close_tab(&self, tab_id: &str, deadline: Instant) -> bool {
        self.close_tab_checked(tab_id, deadline)
            .await
            .unwrap_or(false)
    }

    /// Closes every tab whose page `condition` selects (policy changes); returns how many.
    pub(crate) async fn close_tabs_where(
        &self,
        condition: impl Fn(&TabEntry) -> bool,
        deadline: Instant,
    ) -> usize {
        let ids: Vec<String> = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tabs
            .values()
            .filter(|t| condition(t))
            .map(|t| t.tab_id.clone())
            .collect();
        let mut closed = 0;
        for id in ids {
            if self.close_tab(&id, deadline).await {
                closed += 1;
            }
        }
        closed
    }
}
