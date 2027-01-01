//! The attention, providers, projects, host status, artifacts and storage cleanup feeds.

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

/// Serializes `providers` with `probe.checkedAt` blanked into a 32-byte SHA-256 fingerprint so
/// each `subscribe_providers` task retains only 32 bytes instead of a full deep-cloned
/// `Vec<ServerProviderEntry>` to detect check-stamp-only probes.
pub(super) fn providers_stamp_free_digest(
    providers: &[goat2_contracts::ServerProviderEntry],
) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut normalized: Vec<goat2_contracts::ServerProviderEntry> = providers.to_vec();
    for entry in &mut normalized {
        entry.probe.checked_at.clear();
    }
    let bytes = serde_json::to_vec(&normalized).unwrap_or_default();
    Sha256::digest(&bytes).into()
}

struct CachedProvidersWire {
    entries: Vec<goat2_contracts::ServerProviderEntry>,
    norm_digest: [u8; 32],
    frame_plain: Option<SharedFrame>,
    frame_handoff: Option<SharedFrame>,
}

static PROVIDERS_WIRE: std::sync::LazyLock<std::sync::Mutex<Option<CachedProvidersWire>>> =
    std::sync::LazyLock::new(Default::default);

static PROJECTS_WIRE: std::sync::LazyLock<LatestShared<Vec<goat2_contracts::Project>>> =
    std::sync::LazyLock::new(LatestShared::default);

/// Returns `(stamp_free_digest, shared_frame)` for `(providers, provider_handoff)`, serializing
/// each distinct published provider list once across all connected subscriptions.
fn shared_providers_wire(
    providers: &[goat2_contracts::ServerProviderEntry],
    provider_handoff: bool,
) -> ([u8; 32], Option<SharedFrame>) {
    let mut guard = PROVIDERS_WIRE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(cached) = guard.as_mut()
        && cached.entries.as_slice() == providers
    {
        let slot = if provider_handoff {
            &mut cached.frame_handoff
        } else {
            &mut cached.frame_plain
        };
        if slot.is_none() {
            *slot = SharedFrame::new(&HostFrame::Providers {
                sub_id: String::new(),
                machine: None,
                providers: cached.entries.clone(),
                provider_handoff,
            });
        }
        return (cached.norm_digest, slot.clone());
    }
    let owned = providers.to_vec();
    let norm_digest = providers_stamp_free_digest(&owned);
    let frame = SharedFrame::new(&HostFrame::Providers {
        sub_id: String::new(),
        machine: None,
        providers: owned.clone(),
        provider_handoff,
    });
    let (frame_plain, frame_handoff) = if provider_handoff {
        (None, frame.clone())
    } else {
        (frame.clone(), None)
    };
    *guard = Some(CachedProvidersWire {
        entries: owned,
        norm_digest,
        frame_plain,
        frame_handoff,
    });
    (norm_digest, frame)
}

/// `subscribe_providers`: the whole list once it exists, then again on every change and on
/// every flush (refresh_providers, before it answers). This task is the only sender of the
/// subscription's frames and always sends the newest list, so a list never follows a newer one.
/// A change that only moved check stamps is not sent (see [providers_stamp_free_digest]); the next
/// list sent (a real change or a flush, which always sends) carries the newest stamps.
pub(super) async fn providers(
    mut rx: tokio::sync::watch::Receiver<crate::providers::ProviderList>,
    tx: Tx,
    sub_id: String,
    mut flush: mpsc::UnboundedReceiver<oneshot::Sender<()>>,
    provider_handoff: bool,
) {
    let mut sent_digest: Option<[u8; 32]> = None;
    let mut send_current =
        |rx: &mut tokio::sync::watch::Receiver<crate::providers::ProviderList>, always: bool| {
            let borrowed = rx.borrow_and_update();
            let Some(providers) = borrowed.as_deref() else {
                return;
            };
            let (digest, shared) = shared_providers_wire(providers, provider_handoff);
            if !always && sent_digest == Some(digest) {
                return;
            }
            sent_digest = Some(digest);
            let full = tx.unbounded();
            match shared {
                Some(frame) => send_shared(&full, &sub_id, &frame),
                None => send(
                    &full,
                    HostFrame::Providers {
                        sub_id: sub_id.clone(),
                        machine: None,
                        providers: providers.to_vec(),
                        provider_handoff,
                    },
                ),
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

    /// Raises `floor` and drops every `by_thread` entry now covered by it, freeing per-thread
    /// `ThreadId` allocations accumulated during a full bootstrap answer (thousands of threads).
    pub(super) fn advance_floor(&mut self, floor: u64) {
        self.floor = self.floor.max(floor);
        self.by_thread.retain(|_, seq| *seq > self.floor);
        self.by_thread.shrink_to_fit();
    }
}

/// `subscribe_projects` (C5-2c): the whole list of live projects at once, then again after every change.
pub(super) async fn projects(
    mut rx: tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>,
    tx: Tx,
    sub_id: String,
) {
    loop {
        let shared = {
            let borrowed = rx.borrow_and_update();
            PROJECTS_WIRE.get_or_build(
                &*borrowed,
                || borrowed.clone(),
                || {
                    SharedFrame::new(&HostFrame::Projects {
                        sub_id: String::new(),
                        projects: borrowed.clone(),
                    })
                },
            )
        };
        let full = tx.unbounded();
        match shared {
            Some(frame) => send_shared(&full, &sub_id, &frame),
            None => {
                let projects = rx.borrow().clone();
                send(
                    &full,
                    HostFrame::Projects {
                        sub_id: sub_id.clone(),
                        projects,
                    },
                );
            }
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// What one connection's host status reports about the connection itself.
#[derive(Clone)]
pub(super) struct StatusScope {
    /// The router answers set_push and subscribe_cards.options (WsOptions::push).
    pub push: bool,
    /// A local UI window (a phone socket is not).
    pub local: bool,
    /// [takes_vault_items].
    pub vault_items: bool,
    /// The router answers the thread group frames (WsOptions::orchestration, P15-6).
    pub thread_groups: bool,
    /// The host keeps external jobs, which the router serves.
    pub external_jobs: bool,
    /// Shared Pen `phone.account.watch` stream for LocalUiOnly `host_status` push (None on phones).
    pub phone_admits: Option<Arc<super::phone_admits_watch::PhoneAdmitsWatch>>,
}

/// Whether this connection may send create_vault_item. Its own check decides, because a browser that is only signed in to
/// the account has a phone's session too and is refused.
pub(super) fn takes_vault_items(
    phone: Option<&super::phone::PhoneSession>,
    local_window: bool,
) -> bool {
    let Some(phone) = phone else {
        return local_window;
    };
    phone.frame_allowed(&goat2_contracts::ClientFrame::CreateVaultItem {
        req_id: String::new(),
        client_request_id: String::new(),
        item: goat2_contracts::NewVaultItem {
            name: String::new(),
            domain: None,
            description: None,
            agent_access: None,
            content: goat2_contracts::NewVaultItemContent::TotpOnly {
                authenticator_setup_key: "".into(),
            },
        },
    })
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
        vault_items,
        thread_groups,
        external_jobs,
        phone_admits,
    } = scope;
    let mut providers = host.watch_providers();
    let mut settings = Some(host.watch_settings());
    let mut lan = host.watch_lan_connections();
    let mut bots = host.remote_cards().map(|cards| cards.watch_bots());
    let mut phone_admits_rx = if local {
        phone_admits.as_ref().map(|watch| watch.subscribe())
    } else {
        None
    };
    let mut sign_key_binds_rx = if local {
        host.phones().map(|phones| phones.watch_sign_key_binds())
    } else {
        None
    };
    let phone_account_admits_push = local && phone_admits_rx.is_some();
    let phone_sign_key_binds_push = local && sign_key_binds_rx.is_some();
    let mut revision = 0u32;
    let mut providers_open = true;
    type HostStatusSnapshot = (
        crate::api::HostStatusValue,
        Option<goat2_contracts::DevImportStatus>,
        Option<goat2_contracts::LanConnectionsStatus>,
        Vec<goat2_contracts::AccountJoinApprovalRequest>,
        Vec<goat2_contracts::PhoneAccountAdmitRequest>,
        Vec<goat2_contracts::PendingPhoneSignKeyBind>,
    );
    let mut last: Option<HostStatusSnapshot> = None;
    loop {
        rx.borrow_and_update();
        if let Some(value) = host.host_status_for_feed(local).await {
            let dev_import = host.dev_import_status();
            // Connections on this network change on their own watch (lease, Pen's report): part of the compared value,
            // so that wake sends (slice 2b review r1).
            let lan_connections = host.lan_connections_status();
            // Pending account-join, phone-admit, and sign-key-bind requests belong to local desktop UI windows only (never phones).
            let account_join_approvals = visible_account_join_approvals(local, host.as_ref());
            let phone_account_admits = phone_admits_rx
                .as_mut()
                .map(|r| r.borrow_and_update().clone())
                .unwrap_or_default();
            if let Some(r) = sign_key_binds_rx.as_mut() {
                let _ = r.borrow_and_update();
            }
            let phone_sign_key_binds = visible_phone_sign_key_binds(local, host.as_ref());
            let current = (
                value,
                dev_import,
                lan_connections,
                account_join_approvals,
                phone_account_admits,
                phone_sign_key_binds,
            );
            if last.as_ref() != Some(&current) {
                let (
                    value,
                    dev_import,
                    lan_connections,
                    account_join_approvals,
                    phone_account_admits,
                    phone_sign_key_binds,
                ) = &current;
                send(
                    &tx,
                    HostFrame::HostStatus {
                        sub_id: sub_id.clone(),
                        contracts_version: goat2_contracts::HOST_CONTRACTS_VERSION,
                        // P1 backlog 2026-12-03: whether each provider instance reaches its model route.
                        provider_routes: value.provider_routes.clone(),
                        git_text_generation: value.git_text_generation,
                        vault_fence: value.vault_fence.clone().filter(|_| local),
                        vault_lock: value.vault_lock,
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
                        mark_read_many: true,
                        read_attended: true,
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
                        remote_vault: true,
                        secret_intake: host.takes_sealed_answers(),
                        machine_check: host
                            .phones()
                            .is_some_and(|phones| phones.machine_checks().is_some()),
                        secret_providers: true,
                        project_servers: cfg!(any(target_os = "linux", target_os = "macos")),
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
                        // Sent only when this build can start at least one provider's cloud agents.
                        cloud_agents: host.cloud_agents(),
                        // Usage > Tokens & cost for another machine and the whole fleet (query_usage machine/fleet).
                        remote_usage_ledger: true,
                        // Settings > Memory for another machine (its files, history, dreams, maintenance).
                        remote_memory: true,
                        remote_board: true,
                        // Settings > Bots & Channels for another machine (its bots and Slack channel).
                        remote_bots: true,
                        // Routines on another computer (its scheduled tasks).
                        remote_routines: true,
                        execution_machine_defaults: true,
                        // Settings > Security & System > Secrets for another machine (its vault).
                        remote_secrets: true,
                        vault_items,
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
                        // theme_studio_http.rs serves its routes, and update_appearance takes a layout.
                        theme_studio: host.appearance_store().is_some(),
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
                        descendant_pages: true,
                        fleet_thread_pages: true,
                        archived_pages: true,
                        // group rows, group pages and mark_group_read (ws/project_pages_rollups.rs)
                        zero_idle_bootstrap: host.store().rollups().is_some(),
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
                        // docs/design/artifacts-library.md: artifact_query and its companions.
                        artifact_library: host.watch_artifacts().is_some(),
                        remote_artifact_library: local && host.watch_artifacts().is_some(),
                        // A person's window on this machine only (phone_policy_artifacts.rs).
                        artifact_shares: local && host.watch_artifacts().is_some(),
                        artifact_ai: host.watch_artifacts().is_some(),
                        // P15-6: thread group frames (ws/thread_groups.rs); a phone by its scopes (phone_policy.rs).
                        thread_groups,
                        external_jobs,
                        // Codex lifecycle hook discovery and trust review (ws/codex_hooks.rs).
                        codex_hooks: host.codex_hooks_served(),
                        board_ws: host.board().is_some(),
                        board_ws_v2: host.board().is_some(),
                        // W2-B09: owner phones create, edit, delete and rotate routines (phone_policy.rs OwnerScopes).
                        mobile_routine_crud: true,
                        board_resolve: host.board().is_some(),
                        // docs/design/pen-lan-off.md: connections on this network, where the host drives Pen's switch.
                        lan_connections: lan_connections.clone(),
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
                        screen_relay_refusal_diagnostic: host
                            .screen_relay()
                            .is_some_and(|relay| relay.serves()),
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
                        phone_account_admits_push,
                        phone_account_admits: phone_account_admits.clone(),
                        phone_sign_key_binds_push,
                        phone_sign_key_binds: phone_sign_key_binds.clone(),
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
                        quoted_reply: true,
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
            change = async { match &mut phone_admits_rx { Some(r) => r.changed().await, None => std::future::pending().await } } => if change.is_err() { phone_admits_rx = None; },
            change = async { match &mut sign_key_binds_rx { Some(r) => r.changed().await, None => std::future::pending().await } } => if change.is_err() { sign_key_binds_rx = None; },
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

fn visible_phone_sign_key_binds(
    local: bool,
    host: &dyn WsHost,
) -> Vec<goat2_contracts::PendingPhoneSignKeyBind> {
    if !local {
        return Vec::new();
    }
    host.phones()
        .map(|phones| {
            phones
                .pending_sign_key_binds()
                .into_iter()
                .take(goat2_contracts::MAX_PHONE_SIGN_KEY_BINDS)
                .map(|b| goat2_contracts::PendingPhoneSignKeyBind {
                    bind_id: b.bind_id,
                    phone_id: b.phone_id,
                    phone_name: b.phone_name,
                    noise_pub: b.noise_pub,
                    sign_pub: b.sign_pub,
                    pairing_gen: b.pairing_gen,
                    created_at_ms: b.created_at_ms,
                    expires_at_ms: b.expires_at_ms,
                })
                .collect()
        })
        .unwrap_or_default()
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
        assert!(visible_phone_sign_key_binds(false, &host).is_empty());
    }
}

#[cfg(test)]
#[path = "feeds_status_poison_tests.rs"]
mod poison_tests;

#[cfg(test)]
#[path = "feeds_status_providers_tests.rs"]
mod providers_tests;
