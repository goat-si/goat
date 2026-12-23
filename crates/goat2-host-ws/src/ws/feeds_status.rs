//! The attention, providers, projects, host status, artifacts, storage cleanup and phones feeds.

use super::*;

/// `subscribe_attention` (docs/structure/71 I-2, v1 channel attention stream): the events after the
/// client's `afterSequence` (all when absent) in pages, oldest first, then each new event as it
/// is written; one frame per page, none while there is nothing new.
///
/// The task remembers the last sequence it sent and reads the next page after it, on subscribe
/// and whenever the host's newest sequence changes, until a page comes back empty. Before each
/// page it waits until the connection's queue is under half its cap, and a page goes out whole
/// (never dropped), so a client that reads slowly resumes from its last sent sequence once it
/// drains: no backlog piles up in the queue, and no event is skipped or sent twice. A page is
/// read in spawn_blocking (the host's first read loads its event file); a read that fails ends
/// the subscription with a store_error for its subId.
///
/// The host keeps the newest 500 events for 7 days; events a client was behind on when they were
/// pruned are reported on the next frame as `gap {from, to}` (C5-22), measured from the
/// client's afterSequence (0 included) or its last sent event (a first page without
/// afterSequence has no gap), and logged at warn. As for every feed here, frames a replaced or
/// unsubscribed task had already queued are never written ([Sub]), so a reused subId gets only
/// its new subscription's frames.
pub(super) async fn attention(
    host: Arc<dyn WsHost>,
    mut rx: tokio::sync::watch::Receiver<u64>,
    tx: Tx,
    sub_id: String,
    after: Option<u64>,
) {
    let full = tx.unbounded();
    let mut last = after.unwrap_or(0);
    // The client has a position to measure a gap from: the afterSequence it gave (0 included),
    // or, without one, the first page this subscription sent.
    let mut cursor = after.is_some();
    loop {
        rx.borrow_and_update();
        loop {
            if !tx.has_burst_room() {
                tx.wait_drained().await;
            }
            let h = host.clone();
            let from = last;
            let Ok(Ok(page)) = tokio::task::spawn_blocking(move || h.attention_after(from)).await
            else {
                // The subscription ends; the client is told, so it never takes the silence for
                // an idle feed (it may subscribe again from its last sequence).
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
            // C5-22 (C5-29 wording): the store names the lost span right after the position in
            // the same step as the page (from its recorded lost ranges; numbers that never had an
            // event are no loss), so the feed only forwards it. A gap counts only from a position
            // the client has: its afterSequence (0 included) or the last sent event; a first
            // page without afterSequence asked for every kept event and carries none.
            let lost = page.gap.filter(|gap| gap.to > last);
            let gap = lost
                .filter(|_| cursor)
                .map(|gap| goat2_contracts::AttentionGap {
                    from: gap.from.max(last + 1),
                    to: gap.to,
                });
            // Past the lost span either way (also when the gap is not the client's to hear).
            let floor = lost.map_or(last, |gap| gap.to);
            // Only what follows the position and the gap (a page never goes back).
            let events: Vec<_> = page
                .events
                .into_iter()
                .filter(|e| e.sequence > floor)
                .collect();
            let Some(newest) = events.last().map(|e| e.sequence).or(lost.map(|g| g.to)) else {
                break;
            };
            if events.is_empty() && gap.is_none() {
                // A lost span this subscription has no position for: move past it quietly and
                // read on, never stall on it.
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
                HostFrame::Attention {
                    sub_id: sub_id.clone(),
                    events,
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

/// A connection's providers subscriptions by subId: a flush asks the subscription's task to send
/// the list now if it has not sent the current one yet, and answers once it has.
pub(super) type ProvidersFlush =
    Arc<std::sync::Mutex<HashMap<String, mpsc::UnboundedSender<oneshot::Sender<()>>>>>;

/// Every providers subscription the connection has now sends the current list (also when it did
/// not change: the web port waits for a providers frame after its refresh request) and this
/// returns once each has queued it; frames go out in queue order, so before anything sent next.
/// No timeout: a subscription task only queues a frame (never blocks), and one that ended or
/// was aborted (unsubscribed, replaced) drops its flush receiver, which ends its wait at once.
pub(super) async fn flush_providers(subs: &ProvidersFlush) {
    let waits: Vec<oneshot::Receiver<()>> = subs
        .lock()
        // A map of flush senders: a panicking holder leaves at most one entry more or less.
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .values()
        .filter_map(|flush| {
            let (done, wait) = oneshot::channel();
            flush.send(done).ok().map(|()| wait)
        })
        .collect();
    for wait in waits {
        let _ = wait.await;
    }
}

/// True when `next` is the list this subscription last sent with nothing changed but rows'
/// `probe.checkedAt` (or nothing at all). Every probe rewrites that stamp, so a background re-check of
/// every provider published a whole list (with every skill, command and model) that showed nothing new.
pub(super) fn only_check_stamps_moved(
    sent: &[goat2_contracts::ServerProviderEntry],
    next: &mut [goat2_contracts::ServerProviderEntry],
) -> bool {
    if sent.len() != next.len() {
        return false;
    }
    sent.iter().zip(next.iter_mut()).all(|(sent, next)| {
        if sent.probe.checked_at == next.probe.checked_at {
            return sent == next;
        }
        // Compare with the sent stamp in place, then put the new one back.
        let stamp = std::mem::replace(&mut next.probe.checked_at, sent.probe.checked_at.clone());
        let same = sent == next;
        next.probe.checked_at = stamp;
        same
    })
}

/// `subscribe_providers`: the whole list once it exists, then again on every change and on
/// every flush (refresh_providers, before it answers). This task is the only sender of the
/// subscription's frames and always sends the newest list, so a list never follows a newer one.
/// A change that only moved check stamps is not sent (see [only_check_stamps_moved]); the next
/// list sent (a real change or a flush, which always sends) carries the newest stamps.
pub(super) async fn providers(
    mut rx: tokio::sync::watch::Receiver<crate::providers::ProviderList>,
    tx: Tx,
    sub_id: String,
    mut flush: mpsc::UnboundedReceiver<oneshot::Sender<()>>,
    provider_handoff: bool,
) {
    let mut sent: Option<Vec<goat2_contracts::ServerProviderEntry>> = None;
    let mut send_current =
        |rx: &mut tokio::sync::watch::Receiver<crate::providers::ProviderList>, always: bool| {
            let list = rx.borrow_and_update().clone();
            if let Some(mut providers) = list {
                if !always
                    && sent
                        .as_deref()
                        .is_some_and(|sent| only_check_stamps_moved(sent, &mut providers))
                {
                    return;
                }
                sent = Some(providers.clone());
                send(
                    &tx.unbounded(),
                    HostFrame::Providers {
                        sub_id: sub_id.clone(),
                        machine: None,
                        providers,
                        provider_handoff,
                    },
                );
            }
        };
    send_current(&mut rx, true);
    loop {
        tokio::select! {
            changed = rx.changed() => {
                if changed.is_err() {
                    return;
                }
                send_current(&mut rx, false);
            }
            Some(done) = flush.recv() => {
                send_current(&mut rx, true);
                let _ = done.send(());
            }
        }
    }
}

/// Which card each thread was last sent at, for one cards subscription.
///
/// Each card is judged against its own thread's last one, never against the newest card of any
/// thread. That rule dates from when live cards could arrive out of cardSeq order (a global
/// high-water mark dropped thread X's card 9 after Y's card 10; lane D, Part 1 demo criterion 2).
/// Live cards now arrive in cardSeq order (core::card_forward); the rule stays, and it also
/// drops a live card the store answer already covered. The cursor handed to the client is the
/// store's ([cards_answer]).
#[derive(Debug, Default)]
pub(super) struct CardsSeen {
    /// Cards at or below this are covered: while the store answer goes out, the client's resume
    /// cursor (its cache has them); after it, the answer's own cursor ([cards_answer]): the
    /// answer holds every change up to that cursor, a deletion included. A live card at or below
    /// it was numbered before the answer's read and only arrived late (the card relay runs
    /// behind the store); sent after cards_caught_up it would bring back a thread the answer
    /// already showed deleted.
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
        let seen = self
            .by_thread
            .get(thread)
            .copied()
            .unwrap_or(0)
            .max(self.floor);
        if card_seq <= seen {
            return false;
        }
        self.by_thread.insert(thread.clone(), card_seq);
        true
    }
}

/// `subscribe_projects` (C5-2c): the whole list of live projects at once, then again after every change.
pub(super) async fn projects(
    mut rx: tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>,
    tx: Tx,
    sub_id: String,
) {
    loop {
        let projects = rx.borrow_and_update().clone();
        send(
            &tx.unbounded(),
            HostFrame::Projects {
                sub_id: sub_id.clone(),
                projects,
            },
        );
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// What one connection's host status reports about the connection itself.
#[derive(Clone, Copy)]
pub(super) struct StatusScope {
    /// The router answers set_push and subscribe_cards.options (WsOptions::push).
    pub push: bool,
    /// A local UI window (a phone socket is not).
    pub local: bool,
    /// The router answers the thread group frames (WsOptions::orchestration, P15-6).
    pub thread_groups: bool,
}

/// The whole host status at subscribe and after every change (lane C's host_status; never
/// stored). Changes coalesce: a burst of admission changes sends the latest value once.
pub(super) async fn host_status(
    host: Arc<dyn WsHost>,
    mut rx: tokio::sync::watch::Receiver<u64>,
    tx: Tx,
    sub_id: String,
    scope: StatusScope,
    policy: Arc<push::PushPolicy>,
) {
    let StatusScope {
        push,
        local,
        thread_groups,
    } = scope;
    let mut providers = host.watch_providers();
    let mut settings = Some(host.watch_settings());
    let mut lan = host.watch_lan_connections();
    // Labs (Phase 4a-2): host_status.penImpl.blocked follows the Pen supervisor's health.
    let mut pen_impl = goat2_mesh::pen::watch_impl_status();
    let mut bots = host.remote_cards().map(|cards| cards.watch_bots());
    let mut revision = 0u32;
    let mut providers_open = true;
    type HostStatusSnapshot = (
        crate::api::HostStatusValue,
        Option<goat2_contracts::DevImportStatus>,
        Option<goat2_contracts::LanConnectionsStatus>,
        Vec<goat2_contracts::AccountJoinApprovalRequest>,
        Option<goat2_contracts::PenImplStatus>,
    );
    let mut last: Option<HostStatusSnapshot> = None;
    loop {
        rx.borrow_and_update();
        if let Some(value) = host.host_status_for_feed().await {
            let dev_import = host.dev_import_status();
            // Connections on this network change on their own watch (lease, Pen's report): part of the compared value,
            // so that wake sends (slice 2b review r1).
            let lan_connections = host.lan_connections_status();
            // Pending account-join requests belong to local desktop UI windows only (never phones).
            let account_join_approvals = visible_account_join_approvals(local, host.as_ref());
            // Labs: the Pen implementation and, with Rust, whether it runs (its own watch, so part of the compared value).
            let pen_impl_status = local.then(goat2_mesh::pen::impl_status);
            let current = (
                value,
                dev_import,
                lan_connections,
                account_join_approvals,
                pen_impl_status,
            );
            if last.as_ref() != Some(&current) {
                let (value, dev_import, lan_connections, account_join_approvals, pen_impl_status) =
                    &current;
                send(
                    &tx,
                    HostFrame::HostStatus {
                        sub_id: sub_id.clone(),
                        contracts_version: goat2_contracts::HOST_CONTRACTS_VERSION,
                        // P1 backlog 2026-12-03: whether each provider instance reaches its model route.
                        provider_routes: value.provider_routes.clone(),
                        git_text_generation: value.git_text_generation,
                        pressure: value.pressure.clone(),
                        disk: value.disk.clone(),
                        admission: value.admission.clone(),
                        folders_not_responding: value.folders_not_responding.clone(),
                        // R-D phones: present when this host keeps a phone list, the same test subscribe_phones uses;
                        // without it the desktop's Settings > Devices pairing section stays Planned (apps/web DevicesSection).
                        phones: host.phones().map(|_| goat2_contracts::PhoneCapacity {
                            max: goat2_contracts::MAX_PHONES as u8,
                        }),
                        workspace_files_thread_scope: true,
                        remote_panels: true,
                        remote_mark_read: true,
                        remote_thread_commands: true,
                        remote_delete_archive: true,
                        multi_folder_threads: true,
                        remote_side_chat_fork: true,
                        // Part 2-02 §3.1-3.2: checkpoint_restore (dry-run plan, apply) and checkpoint_redo.
                        checkpoint_restore_plan: host.checkpoints().is_some(),
                        remote_more_thread_commands: true,
                        remote_thread_workspace: true,
                        remote_remove_worktree: true,
                        // ui_thread_control.worktree_scripts/1: Approve & Run for a thread on another machine.
                        remote_worktree_scripts: true,
                        // ui_thread_control.branch/1: rewind, branch switch and checkpoint restore for a thread on
                        // another machine.
                        remote_conversation_branching: true,
                        // Lane WC: background cleanup answers and storage_cleanup_run frames, on a host
                        // that publishes run state (the same hook the cleanup feed uses).
                        storage_cleanup_background: host.watch_storage_cleanup_run().is_some(),
                        remote_merge_and_receipts: true,
                        soft_delete_receipts: host.soft_delete_receipts(),
                        remote_settings: true,
                        // R2 remote parity S1: provider install, cancel and sign-out for another machine.
                        remote_provider_setup: true,
                        remote_provider_flows: true,
                        secret_intake: host.takes_sealed_answers(),
                        machine_check: host
                            .phones()
                            .is_some_and(|phones| phones.machine_checks().is_some()),
                        secret_providers: true,
                        // R2 remote parity S2: Settings > Skills & MCP for another machine.
                        remote_skills_mcp: true,
                        remote_mcp_edit: true,
                        // Settings > Source Control for another machine (git and forge CLIs, GitHub App sign-in).
                        remote_source_control: true,
                        // Settings > Computer use for another machine (its permissions, helper, readiness).
                        remote_computer_use: true,
                        // Settings > Devices for another machine (its device service).
                        remote_devices: true,
                        // Fleet > Routing's Remote MCP Connect for another machine.
                        remote_fleet_routing: true,
                        // Usage > Tokens & cost for another machine and the whole fleet (query_usage machine/fleet).
                        remote_usage_ledger: true,
                        // Settings > Memory for another machine (its files, history, dreams, maintenance).
                        remote_memory: true,
                        remote_board: true,
                        // Settings > Bots & Channels for another machine (its bots and Slack channel).
                        remote_bots: true,
                        execution_machine_defaults: true,
                        // Settings > Security & System > Secrets for another machine (its vault).
                        remote_secrets: true,
                        // R2 remote parity S4: Settings > Storage cleanup feed and Delete now for another machine.
                        remote_storage: true,
                        // P6-K: keybindings_get / keybindings_save / keybindings_updated (Settings > Shortcuts).
                        keybindings: host.watch_keybindings().is_some(),
                        // Settings > Appearance: read_appearance / update_appearance / appearance_updated,
                        // local UI windows only (phones refuse the frames).
                        appearance_sync: local && host.watch_appearance().is_some(),
                        // Layout slots, theme history and the agent theme review; phones read the appearance and
                        // answer a review under their own scopes (phone_policy.rs).
                        appearance_review: host.watch_appearance().is_some(),
                        storage_measure: local
                            && cfg!(any(target_os = "linux", target_os = "macos"))
                            && host.storage_measure_dir().is_some(),
                        // Settings > Storage > Compact storage (ws/storage_compact.rs): local UI windows only.
                        storage_compact: local,
                        remote_secret_answers: true,
                        // lane goat2_decision_free_text: a typed answer to a durable decision.
                        // The actor takes resolve_request answered + text on a decision, and
                        // decision.answer takes text (goat2-host-core bot/decisions.rs).
                        decision_free_text: true,
                        // lane goat2_perf_host_push: the push budget (set_push, subscribe_cards.options)
                        push,
                        launch_pages: true,
                        cross_machine_launch_pages: true,
                        fleet_thread_pages: true,
                        remote_assets: true,
                        remote_skills: true,
                        // Remote 9-Surface P1 (#4631): subscribe_projects with machine (ws/remote_projects.rs);
                        // local UI only, a phone reads each machine's projects there (phone.rs LocalUiOnly).
                        remote_projects: local,
                        // backlog P1.md:318: goat2-host-checkpoint keeps the revert markers
                        // (threads/<id>/checkpoints/reverts.json) and vcs_diff sends them.
                        checkpoint_revert_markers: true,
                        remote_preview: true,
                        // lane goat2_p6_fleet_usage: subscribe_fleet_usage (every machine's provider limits).
                        fleet_usage: host.serves_fleet_usage(),
                        // v1 KeepAwake.ts:27: capability depends on the host platform.
                        keep_awake_while_agents_work: crate::keep_awake::supports_keep_awake(
                            std::env::consts::OS,
                        ),
                        // GOAT Artifacts P1-B: capability artifacts/1 (the store is open).
                        artifacts: host.watch_artifacts().is_some(),
                        // A phone or the hosted web reads another machine's artifacts from that
                        // machine itself (1-hop, phone_frame_policy), never through this host.
                        remote_artifacts: local && host.watch_artifacts().is_some(),
                        // P15-6: thread group frames (ws/thread_groups.rs); a phone by its scopes (phone_policy.rs).
                        thread_groups,
                        // Codex lifecycle hook discovery and trust review (ws/codex_hooks.rs).
                        codex_hooks: host.codex_hooks_served(),
                        board_ws: host.board().is_some(),
                        board_ws_v2: host.board().is_some(),
                        // W2-B09: owner phones create, edit, delete and rotate routines (phone_policy.rs OwnerScopes).
                        mobile_routine_crud: true,
                        board_resolve: host.board().is_some(),
                        // docs/design/pen-lan-off.md: connections on this network, where the host drives Pen's switch.
                        lan_connections: lan_connections.clone(),
                        // Labs (Phase 4a-1): the Pen implementation this process runs and why, for a local UI only;
                        // with Rust selected, why it is not running (Phase 4a-2).
                        pen_impl: pen_impl_status.clone(),
                        // C5-47: true when this host runs the real computer-use engine.
                        computer_use_apps: host.serves_computer_use_apps(),
                        // G37: true when this host answers zero-prompt list_desktop_apps.
                        desktop_apps: host.serves_desktop_apps(),
                        // C5-38: where the host answers computer_use_permissions (crate::cua::status).
                        computer_use_permissions: host.serves_computer_use_permissions(),
                        // C5-44: macOS, relay served and a desktop that listed "permission_guide"
                        // attached (attach and detach wake this feed).
                        computer_use_permission_guide: host
                            .screen_relay()
                            .is_some_and(|relay| relay.serves_permission_guide()),
                        // P3-S: the desktop attaches only when this host serves the relay (the switch).
                        screen_relay: host.screen_relay().is_some_and(|relay| relay.serves()),
                        // #7090: same-connection/same-epoch desktop_screen_attach updates caps in place.
                        screen_relay_cap_update: host
                            .screen_relay()
                            .is_some_and(|relay| relay.serves()),
                        screen_relay_ready: value.screen_relay_ready,
                        screen_relay_owner_metadata: false,
                        // P3-G: forge/PR capability switch (true when this host has a forge service).
                        forge: host.serves_forge(),
                        // Live VCS status/branch subscriptions + isolated upstream refresh.
                        vcs_live_status: host.forge().is_some(),
                        // PR card state / watch toggle / refresh broadcast capability switch.
                        thread_pr_tracking: true,
                        git_pull: host.serves_forge(),
                        // CORE-P6-SECRETS-FIX: managed secrets vault capability switch.
                        secrets: host.serves_secrets(),
                        // S4a: Slack settings and the Socket Mode bridge.
                        slack_channel: host.serves_slack_channel(),
                        // Unified multi-platform bot channels (default-off in Cycle 2).
                        bot_channels: host.serves_bot_channels(),
                        // B-11: loopback sidecar slot ops of bot_channel.
                        sidecars: host.serves_sidecars(),
                        // CQ remote @thread context resolution capability.
                        remote_thread_context: host.serves_remote_thread_context(),
                        // lane goat2_p7_host_events S2: stall notices and work_stall_wait.
                        bot_stall_alerts: host.serves_bot_stall_alerts(),
                        bot_stall_stop: host.serves_bot_stall_stop(),
                        // lane goat2_p7_host_events S5: bot work rows.
                        bot_work_ledger: host.serves_bot_work_ledger(),
                        // Add a machine over SSH (lane goat2_ssh_fleet_connect): ssh_hosts_list / ssh_connect / ssh_forget.
                        ssh_connect: host.serves_ssh_connect(),
                        bot_proposals: host.serves_bot_proposals(),
                        // This tailnet's machines not in this fleet (Part 10 #2a): tailnet_peers_list.
                        tailnet_peers: host.serves_tailnet_peers(),
                        // Joining with a six-digit code (Part 10 #2b, Pen v1.10): the start/finish/answer commands, and
                        // the machines waiting to join through this one (the Home's dock).
                        code_join: host.serves_code_join(),
                        // Desktop-to-desktop Pen 2 single-use invite create/join.
                        machine_invite: host.serves_machine_invite(),
                        code_joins: host.code_joins(),
                        account_join_approvals: account_join_approvals.clone(),
                        // lane goat2_p7_host_events S1: update_bot.tools is kept.
                        bot_tools: host.serves_bot_tools(),
                        bot_skills_denylist: host.serves_bot_tools(),
                        // B-13: update_bot.fastRouting / cachePolicy are kept, cards carry cacheKeepWarm.
                        bot_turn_economy: host.serves_bot_turn_economy(),
                        bot_cache_keepwarm: host.serves_bot_cache_keepwarm(),
                        pool_owner: value.pool_owner.clone(),
                        pool_main: value.pool_main.clone(),
                        // W2-Pool Step 3: who answers for the Pool's main bot, the primary computer, failover.
                        pool_brain: value.pool_brain.clone(),
                        // Part 10 first run and account menu: identity_read / identity_set.
                        machine_identity: host.serves_machine_identity(),
                        // Host-side single-thread Cmd+F scan (find_in_thread -> thread_find_matches).
                        thread_find: true,
                        // patch_provider_accounts, here and on another machine (multi_account_settings/1).
                        multi_account_settings: true,
                        // In-thread conversation rewind and < 1/2 > turn branching.
                        conversation_branching: true,
                        // N10 Dev-to-Nightly/Release import offer (owner sessions: local UI + owner-paired Pen).
                        dev_import: dev_import.clone(),
                        pull_request_methods: if host.serves_forge() {
                            [
                                "pull_request_list",
                                "pull_request_search",
                                "pull_request_get",
                                "thread_pull_request",
                                "link_thread_pull_request",
                                "unlink_thread_pull_request",
                                "subscribe_pull_request",
                                "pull_request_capabilities",
                                "pull_request_run_action",
                                "pull_request_update",
                                "pull_request_comment",
                                "pull_request_update_comment",
                                "pull_request_submit_review",
                                "pull_request_reply_thread",
                                "pull_request_set_thread_resolution",
                                "pull_request_set_reaction",
                                "pull_request_set_file_viewed",
                                "pull_request_reviewer_candidates",
                                "pull_request_request_reviewers",
                                "pull_request_assignee_candidates",
                                "pull_request_milestone_candidates",
                                "pull_request_set_milestone",
                                "pull_request_set_assignees",
                                "pull_request_label_candidates",
                                "pull_request_base_candidates",
                                "pull_request_set_labels",
                                "pull_request_check_log",
                                "pull_request_workflow_runs",
                                "pull_request_deployments",
                                "issue_get",
                                "issue_write",
                                "pull_request_timeline",
                                "pull_request_viewed_files",
                                "pull_request_diff",
                                "pull_request_diff_file_contents",
                                "pull_request_diff_merge_proof",
                                "pull_request_linked_threads",
                                "git_prepare_pull_request_thread",
                                "pull_request_list_filters",
                                "git_create_pr_base",
                                "git_repository_parent",
                                "git_create_pr_fork",
                                "pull_request_list_advanced_filters_v2",
                                "pull_request_list_involvement",
                                "issue_comments",
                                "issue_search",
                                "git_create_pr_templates",
                            ]
                            .into_iter()
                            .map(str::to_owned)
                            .collect()
                        } else {
                            Vec::new()
                        },
                        bot_model_policy: host.bot_model_policy(),
                        bot_chat_tabs: true,
                        remote_bot_revision: value.pool_main.as_ref().map(|_| revision),
                    },
                );
                last = Some(current);
                policy.pace().await;
            }
        }
        tokio::select! {
            change = rx.changed() => if change.is_err() { return; },
            change = providers.changed(), if providers_open => if change.is_err() { providers_open = false; },
            change = async { match &mut settings { Some(s) => s.changed().await, None => std::future::pending().await } } => if change.is_err() { settings = None; },
            event = async { match &mut bots { Some(b) => b.recv().await, None => std::future::pending().await } } => {
                use tokio::sync::broadcast::error::RecvError;
                let main = last.as_ref().and_then(|s| s.0.pool_main.as_ref());
                match event {
                    Err(RecvError::Closed) => bots = None,
                    Ok(peer) if main.is_none_or(|m| m.node_id != peer.node_id) => {}
                    Err(RecvError::Lagged(_)) if main.is_none() => {}
                    _ => {
                        revision = revision.wrapping_add(1);
                        last = None;
                    }
                }
            }
            change = async { match &mut lan { Some(l) => l.changed().await, None => std::future::pending().await } } => if change.is_err() { lan = None; },
            _ = pen_impl.changed() => {}
        }
    }
}

/// C5-37 storage cleanup (v1 `server.getStorageCleanupReport`, a stream of the latest report or
/// null): the report on subscribe (absent until a run finishes) and again on every change. Lane WC:
/// then every run state this subscriber has not sent yet, in publish order (the runs that ended last,
/// then the latest run), so a run's end is never lost when the next run starts before this task woke.
/// A run's end publishes its report first; before sending an ended run the report is checked again,
/// so the report that run made goes out before the run's end.
/// The error code that ends a `subscribe_artifacts` feed which missed changes: the client lists
/// artifacts again and subscribes again.
pub(super) const ARTIFACTS_RESYNC: &str = "artifacts_resync";

/// subscribe_artifacts (GOAT Artifacts P1-B): one `artifact_updated` per committed artifact change,
/// through the connection's capped sender. A client that falls behind (a frame dropped over the
/// queue cap, or the host channel lagged) is never left silently stale: once it has read its queue
/// down, it gets `error {subId, code: artifacts_resync}` and the feed ends.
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
                    HostFrame::ArtifactUpdated {
                        sub_id: sub_id.clone(),
                        artifact: update.artifact,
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
        let report = rx.borrow_and_update().clone();
        send(
            &tx,
            HostFrame::StorageCleanupReport {
                sub_id: sub_id.clone(),
                report: report.map(|r| (*r).clone()),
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
                HostFrame::StorageCleanupRun {
                    sub_id: sub_id.clone(),
                    run: (*run).clone(),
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

/// This machine's phones (R-D phones slice 3b): the whole list on subscribe and on every change, then a
/// phone_pairing for every pairing still waiting (so a reconnect mid-pairing shows it again, R-E), then each
/// pairing as it starts and ends, and phone_invite_ended when this machine's live invite stops pairing (#5642). Local
/// UI socket only (the peer router refuses the frame; the phone router never allows it).
///
/// The digits of a machine check go only to a window that is proven to be on this computer (local_window): this feed is
/// also open to a browser with the UI token.
pub(super) async fn phones_feed(
    phones: Arc<crate::phones::Phones>,
    tx: Tx,
    sub_id: String,
    local_window: bool,
) {
    use crate::phones::{InviteEnd, PairingEvent, PairingView};
    use goat2_host_mesh::machine_check::{MachineCheckEvent, ShownCode};
    let pairing = |v: PairingView| HostFrame::PhonePairing {
        sub_id: sub_id.clone(),
        pairing_id: v.pairing_id,
        invite_id: v.invite_id,
        code: v.code,
        name: v.name,
        platform: v.platform,
        expires_at: v.expires_at,
    };
    let invite_ended = |end: InviteEnd| HostFrame::PhoneInviteEnded {
        sub_id: sub_id.clone(),
        invite_id: end.invite_id,
        reason: end.reason,
    };
    let shown_code = |code: ShownCode| HostFrame::MachineCheckCode {
        sub_id: sub_id.clone(),
        run_id: code.run_id,
        phone_name: code.phone_name,
        code: code.code,
        expires_at: code.expires_at,
    };
    let checks = phones.machine_checks().filter(|_| local_window);
    let mut window = checks.map(goat2_host_mesh::machine_check::MachineChecks::window);
    let mut rx = phones.subscribe();
    // before the snapshot of the waiting pairings, so none starts or ends unseen in between
    let mut events = phones.pairing_events();
    let mut shown = std::collections::BTreeSet::new();
    let rows = rx.borrow_and_update().clone();
    send(
        &tx,
        HostFrame::Phones {
            sub_id: sub_id.clone(),
            phones: rows,
        },
    );
    for view in phones.waiting() {
        shown.insert(view.pairing_id.clone());
        send(&tx, pairing(view));
    }
    if let Some(code) = checks.and_then(goat2_host_mesh::machine_check::MachineChecks::shown) {
        send(&tx, shown_code(code));
    }
    loop {
        tokio::select! {
            check = async {
                match window.as_mut() {
                    Some(window) => window.events.recv().await,
                    None => std::future::pending().await,
                }
            } => match check {
                Ok(MachineCheckEvent::Shown(code)) => send(&tx, shown_code(code)),
                Ok(MachineCheckEvent::Ended { run_id }) => {
                    send(&tx, HostFrame::MachineCheckEnded { sub_id: sub_id.clone(), run_id });
                }
                // The window closes a dialog at its own end time as well.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if let Some(code) = checks.and_then(goat2_host_mesh::machine_check::MachineChecks::shown) {
                        send(&tx, shown_code(code));
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => window = None,
            },
            changed = rx.changed() => {
                if changed.is_err() {
                    return;
                }
                let rows = rx.borrow_and_update().clone();
                send(&tx, HostFrame::Phones { sub_id: sub_id.clone(), phones: rows });
            }
            event = events.recv() => match event {
                Ok(PairingEvent::Started(view)) => {
                    if shown.insert(view.pairing_id.clone()) {
                        send(&tx, pairing(view));
                    }
                }
                Ok(PairingEvent::Ended { pairing_id, outcome }) => {
                    shown.remove(&pairing_id);
                    send(&tx, HostFrame::PhonePairingEnded { sub_id: sub_id.clone(), pairing_id, outcome });
                }
                Ok(PairingEvent::InviteEnded(end)) => send(&tx, invite_ended(end)),
                // fell behind: show what waits now; one shown that no longer waits has ended (how is not known
                // any more, and the list feed shows an accepted phone); every invite end the host still keeps is sent
                // again, so a QR whose end was lost leaves the screen (the client ignores one it already has)
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let waiting = phones.waiting();
                    let gone: Vec<String> = shown
                        .iter()
                        .filter(|id| !waiting.iter().any(|v| &v.pairing_id == *id))
                        .cloned()
                        .collect();
                    for pairing_id in gone {
                        shown.remove(&pairing_id);
                        send(&tx, HostFrame::PhonePairingEnded {
                            sub_id: sub_id.clone(),
                            pairing_id,
                            outcome: goat2_contracts::PhonePairingOutcome::Expired,
                        });
                    }
                    for view in waiting {
                        if shown.insert(view.pairing_id.clone()) {
                            send(&tx, pairing(view));
                        }
                    }
                    for end in phones.recent_invite_ends() {
                        send(&tx, invite_ended(end));
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            },
        }
    }
}

fn visible_account_join_approvals(
    local: bool,
    host: &dyn WsHost,
) -> Vec<goat2_contracts::AccountJoinApprovalRequest> {
    if local {
        host.account_join_approvals()
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod account_join_feed_tests {
    use super::*;
    use std::collections::HashSet;

    struct ApprovalStubHost {
        store: Arc<dyn crate::store::ThreadStore>,
        cards_tx: tokio::sync::broadcast::Sender<crate::api::CardUpdate>,
        thread_tx: tokio::sync::broadcast::Sender<crate::api::ThreadLive>,
        approvals: Vec<goat2_contracts::AccountJoinApprovalRequest>,
    }

    #[async_trait::async_trait]
    impl WsHost for ApprovalStubHost {
        fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }

        fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }

        fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
            tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
        }

        fn watch_project_clones(
            &self,
        ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
            tokio::sync::watch::channel(Vec::new()).1
        }

        fn watch_projects(
            &self,
        ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
            Ok(tokio::sync::watch::channel(Vec::new()).1)
        }

        fn ui_token(&self) -> String {
            "tok".into()
        }
        fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
            self.store.clone()
        }
        fn bots(&self) -> Vec<goat2_contracts::BotProfile> {
            Vec::new()
        }
        fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<crate::api::CardUpdate> {
            self.cards_tx.subscribe()
        }
        fn watch_thread(
            &self,
            _id: &goat2_contracts::ThreadId,
        ) -> (
            tokio::sync::broadcast::Receiver<crate::api::ThreadLive>,
            Vec<crate::api::StreamingItem>,
        ) {
            (self.thread_tx.subscribe(), Vec::new())
        }
        fn live_streams(&self, _id: &goat2_contracts::ThreadId, _streams: &[u64]) -> HashSet<u64> {
            HashSet::new()
        }
        fn running_items(
            &self,
            _id: &goat2_contracts::ThreadId,
        ) -> Vec<Arc<goat2_contracts::TurnItem>> {
            Vec::new()
        }
        fn item_is_running(
            &self,
            _id: &goat2_contracts::ThreadId,
            _item: &Arc<goat2_contracts::TurnItem>,
        ) -> bool {
            false
        }
        async fn command(&self, _command: crate::api::Command) -> crate::api::CommandReply {
            Err(crate::api::command_error(
                crate::api::Reason::NotAvailable,
                "stub",
            ))
        }
        fn account_join_approvals(&self) -> Vec<goat2_contracts::AccountJoinApprovalRequest> {
            self.approvals.clone()
        }
    }

    #[test]
    fn phone_status_feed_hides_account_join_approvals() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn crate::store::ThreadStore> = Arc::new(
            crate::store::LaneAStore::open_unsynced(dir.path())
                .unwrap()
                .0,
        );
        let (cards_tx, _) = tokio::sync::broadcast::channel(4);
        let (thread_tx, _) = tokio::sync::broadcast::channel(4);
        let req: goat2_contracts::AccountJoinApprovalRequest =
            serde_json::from_value(serde_json::json!({
                "id": "8D65 E213",
                "fingerprint": "8D65 E213 933E 02A1",
                "name": "MacBook Pro",
                "nodeId": "node_demo_001",
                "email": "owner@trygoat.ai",
                "requestedAt": "2026-12-10T02:00:00Z",
                "expiresAt": "2026-12-11T02:00:00Z"
            }))
            .unwrap();
        let host = ApprovalStubHost {
            store,
            cards_tx,
            thread_tx,
            approvals: vec![req.clone()],
        };
        assert_eq!(visible_account_join_approvals(true, &host), vec![req]);
        assert!(visible_account_join_approvals(false, &host).is_empty());
    }
}

#[cfg(test)]
#[path = "feeds_status_poison_tests.rs"]
mod poison_tests;

#[cfg(test)]
#[path = "feeds_status_providers_tests.rs"]
mod providers_tests;
