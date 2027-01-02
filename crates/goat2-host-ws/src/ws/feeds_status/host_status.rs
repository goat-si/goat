//! `subscribe_host_status` feed and connection capability scoping.

use super::host_status_wire::{HostStatusFrame, PULL_REQUEST_METHODS};
use super::*;

/// What one connection's host status reports about the connection itself.
#[derive(Clone)]
pub(in crate::ws) struct StatusScope {
    /// The router answers `set_push` and `subscribe_cards.options` (`WsOptions::push`).
    pub push: bool,
    /// A local UI window (a phone socket is not).
    pub local: bool,
    /// [takes_vault_items].
    pub vault_items: bool,
    /// The router answers the thread group frames (`WsOptions::orchestration`).
    pub thread_groups: bool,
    /// The host keeps external jobs, which the router serves.
    pub external_jobs: bool,
    /// Shared Pen `phone.account.watch` stream for LocalUiOnly `host_status` push (None on phones).
    pub phone_admits: Option<Arc<crate::ws::phone_admits_watch::PhoneAdmitsWatch>>,
}

/// Whether this connection may send `create_vault_item`. A browser that is only signed in to
/// the account has a phone's session too and is refused.
pub(in crate::ws) fn takes_vault_items(
    phone: Option<&crate::ws::phone::PhoneSession>,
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

struct HostStatusSnapshot {
    value: crate::api::HostStatusValue,
    dev_import: Option<goat2_contracts::DevImportStatus>,
    lan_connections: Option<goat2_contracts::LanConnectionsStatus>,
    account_join_approvals: Vec<goat2_contracts::AccountJoinApprovalRequest>,
    phone_account_admits: Vec<goat2_contracts::PhoneAccountAdmitRequest>,
    phone_sign_key_binds: Vec<goat2_contracts::PendingPhoneSignKeyBind>,
}

/// The whole host status at subscribe and after every change (never stored).
/// Changes coalesce: a burst of admission changes sends the latest value once.
pub(in crate::ws) async fn host_status(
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
    let mut last: Option<HostStatusSnapshot> = None;
    loop {
        rx.borrow_and_update();
        let sent = if let Some(value) = host.host_status_for_feed(local).await {
            let dev_import = host.dev_import_status();
            let lan_connections = host.lan_connections_status();
            let account_join_approvals = visible_account_join_approvals(local, host.as_ref());
            if let Some(r) = sign_key_binds_rx.as_mut() {
                let _ = r.borrow_and_update();
            }
            let phone_sign_key_binds = visible_phone_sign_key_binds(local, host.as_ref());
            let phone_admits_ref = phone_admits_rx.as_mut().map(|r| r.borrow_and_update());
            let phone_account_admits: &[goat2_contracts::PhoneAccountAdmitRequest] =
                phone_admits_ref.as_deref().map_or(&[], Vec::as_slice);
            let unchanged = last.as_ref().is_some_and(|prev| {
                prev.value == value
                    && prev.dev_import == dev_import
                    && prev.lan_connections == lan_connections
                    && prev.account_join_approvals == account_join_approvals
                    && prev.phone_account_admits.as_slice() == phone_account_admits
                    && prev.phone_sign_key_binds == phone_sign_key_binds
            });
            if !unchanged {
                let code_joins = host.code_joins();
                let serves_relay = host.screen_relay().is_some_and(|relay| relay.serves());
                let serves_artifacts = host.watch_artifacts().is_some();
                let has_board = host.board().is_some();
                let serves_forge = host.serves_forge();
                let bot_tools = host.serves_bot_tools();
                send(
                    &tx,
                    HostStatusFrame {
                        kind: "host_status",
                        sub_id: &sub_id,
                        contracts_version: goat2_contracts::HOST_CONTRACTS_VERSION,
                        git_text_generation: value.git_text_generation,
                        pressure: &value.pressure,
                        disk: &value.disk,
                        admission: &value.admission,
                        folders_not_responding: &value.folders_not_responding,
                        phones: host.phones().map(|_| goat2_contracts::PhoneCapacity {
                            max: goat2_contracts::MAX_PHONES as u8,
                        }),
                        workspace_files_thread_scope: true,
                        remote_panels: true,
                        remote_mark_read: true,
                        mark_read_many: true,
                        read_attended: true,
                        remote_thread_commands: true,
                        bot_model_policy: host.bot_model_policy(),
                        bot_chat_tabs: true,
                        quoted_reply: true,
                        remote_bot_revision: value.pool_main.as_ref().map(|_| revision),
                        remote_delete_archive: true,
                        multi_folder_threads: true,
                        remote_side_chat_fork: true,
                        checkpoint_restore_plan: host.checkpoints().is_some(),
                        remote_more_thread_commands: true,
                        remote_thread_workspace: true,
                        remote_remove_worktree: true,
                        remote_worktree_scripts: true,
                        remote_conversation_branching: true,
                        storage_cleanup_background: host.watch_storage_cleanup_run().is_some(),
                        remote_merge_and_receipts: true,
                        soft_delete_receipts: host.soft_delete_receipts(),
                        remote_settings: true,
                        remote_provider_setup: true,
                        remote_provider_flows: true,
                        secret_intake: host.takes_sealed_answers(),
                        remote_vault: true,
                        machine_check: host
                            .phones()
                            .is_some_and(|phones| phones.machine_checks().is_some()),
                        secret_providers: true,
                        project_servers: cfg!(any(target_os = "linux", target_os = "macos")),
                        remote_storage: true,
                        remote_source_control: true,
                        remote_computer_use: true,
                        remote_devices: true,
                        remote_memory: true,
                        remote_bots: true,
                        remote_routines: true,
                        execution_machine_defaults: true,
                        remote_secrets: true,
                        vault_items,
                        remote_fleet_routing: true,
                        remote_usage_ledger: true,
                        remote_skills_mcp: true,
                        remote_mcp_edit: true,
                        keybindings: host.watch_keybindings().is_some(),
                        appearance_sync: local && host.watch_appearance().is_some(),
                        appearance_review: host.watch_appearance().is_some(),
                        theme_studio: host.appearance_store().is_some(),
                        storage_measure: local
                            && cfg!(any(target_os = "linux", target_os = "macos"))
                            && host.storage_measure_dir().is_some(),
                        storage_compact: local,
                        remote_secret_answers: true,
                        decision_free_text: true,
                        push,
                        launch_pages: true,
                        cross_machine_launch_pages: true,
                        descendant_pages: true,
                        zero_idle_bootstrap: host.store().rollups().is_some(),
                        fleet_thread_pages: true,
                        archived_pages: true,
                        remote_assets: true,
                        remote_skills: true,
                        remote_projects: local,
                        checkpoint_revert_markers: true,
                        remote_preview: true,
                        fleet_usage: host.serves_fleet_usage(),
                        keep_awake_while_agents_work: crate::keep_awake::supports_keep_awake(
                            std::env::consts::OS,
                        ),
                        artifacts: serves_artifacts,
                        remote_artifacts: local && serves_artifacts,
                        artifact_library: serves_artifacts,
                        remote_artifact_library: local && serves_artifacts,
                        artifact_shares: local && serves_artifacts,
                        artifact_ai: serves_artifacts,
                        thread_groups,
                        external_jobs,
                        codex_hooks: host.codex_hooks_served(),
                        board_ws: has_board,
                        mobile_routine_crud: true,
                        board_ws_v2: has_board,
                        board_resolve: has_board,
                        remote_board: true,
                        lan_connections: lan_connections.as_ref(),
                        computer_use_apps: host.serves_computer_use_apps(),
                        desktop_apps: host.serves_desktop_apps(),
                        computer_use_permissions: host.serves_computer_use_permissions(),
                        computer_use_permission_guide: host
                            .screen_relay()
                            .is_some_and(|relay| relay.serves_permission_guide()),
                        screen_relay: serves_relay,
                        screen_relay_cap_update: serves_relay,
                        screen_relay_owner_metadata: false,
                        screen_relay_refusal_diagnostic: serves_relay,
                        screen_relay_ready: value.screen_relay_ready,
                        forge: serves_forge,
                        vcs_live_status: host.forge().is_some(),
                        thread_pr_tracking: true,
                        git_pull: serves_forge,
                        secrets: host.serves_secrets(),
                        slack_channel: host.serves_slack_channel(),
                        bot_channels: host.serves_bot_channels(),
                        sidecars: host.serves_sidecars(),
                        remote_thread_context: host.serves_remote_thread_context(),
                        bot_stall_alerts: host.serves_bot_stall_alerts(),
                        bot_stall_stop: host.serves_bot_stall_stop(),
                        bot_work_ledger: host.serves_bot_work_ledger(),
                        ssh_connect: host.serves_ssh_connect(),
                        bot_proposals: host.serves_bot_proposals(),
                        tailnet_peers: host.serves_tailnet_peers(),
                        code_join: host.serves_code_join(),
                        machine_invite: host.serves_machine_invite(),
                        code_joins: &code_joins,
                        account_join_approvals: &account_join_approvals,
                        phone_account_admits_push,
                        phone_account_admits,
                        phone_sign_key_binds_push,
                        phone_sign_key_binds: &phone_sign_key_binds,
                        bot_tools,
                        bot_skills_denylist: bot_tools,
                        bot_turn_economy: host.serves_bot_turn_economy(),
                        bot_cache_keepwarm: host.serves_bot_cache_keepwarm(),
                        pool_owner: value.pool_owner.as_ref(),
                        pool_main: value.pool_main.as_ref(),
                        pool_brain: value.pool_brain.as_ref(),
                        machine_identity: host.serves_machine_identity(),
                        thread_find: true,
                        conversation_branching: true,
                        multi_account_settings: true,
                        cloud_agents: host.cloud_agents(),
                        dev_import: dev_import.as_ref(),
                        vault_fence: value.vault_fence.as_ref().filter(|_| local),
                        vault_lock: value.vault_lock,
                        pull_request_methods: if serves_forge {
                            PULL_REQUEST_METHODS
                        } else {
                            &[]
                        },
                        provider_routes: &value.provider_routes,
                    },
                );
                let mut saved_admits = last
                    .take()
                    .map(|prev| prev.phone_account_admits)
                    .unwrap_or_default();
                saved_admits.clear();
                saved_admits.extend_from_slice(phone_account_admits);
                last = Some(HostStatusSnapshot {
                    value,
                    dev_import,
                    lan_connections,
                    account_join_approvals,
                    phone_account_admits: saved_admits,
                    phone_sign_key_binds,
                });
                true
            } else {
                false
            }
        } else {
            false
        };
        if sent {
            policy.pace().await;
        }
        tokio::select! {
            change = rx.changed() => if change.is_err() { return; },
            change = providers.changed(), if providers_open => if change.is_err() { providers_open = false; },
            change = async { match &mut settings { Some(s) => s.changed().await, None => std::future::pending().await } } => if change.is_err() { settings = None; },
            event = async { match &mut bots { Some(b) => b.recv().await, None => std::future::pending().await } } => {
                use tokio::sync::broadcast::error::RecvError;
                let main = last.as_ref().and_then(|s| s.value.pool_main.as_ref());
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
        fn serves_forge(&self) -> bool {
            true
        }
        fn account_join_approvals(&self) -> Vec<goat2_contracts::AccountJoinApprovalRequest> {
            self.approvals.clone()
        }
        fn host_status(&self) -> Option<crate::api::HostStatusValue> {
            let mut val: serde_json::Value = serde_json::from_str(include_str!(
                "../../../../goat2-contracts/tests/fixtures/host_frame/host_status.json"
            ))
            .ok()?;
            Some(crate::api::HostStatusValue {
                pressure: serde_json::from_value(val["pressure"].take()).ok()?,
                disk: serde_json::from_value(val["disk"].take()).ok()?,
                admission: serde_json::from_value(val["admission"].take()).ok()?,
                screen_relay_ready: false,
                provider_routes: Vec::new(),
                git_text_generation: false,
                folders_not_responding: Vec::new(),
                pool_owner: None,
                pool_main: None,
                pool_brain: None,
                vault_fence: None,
                vault_lock: None,
            })
        }
    }

    #[tokio::test]
    async fn borrowed_host_status_frame_matches_owned_host_frame_json_byte_for_byte() {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn crate::store::ThreadStore> = Arc::new(
            crate::store::LaneAStore::open_unsynced(dir.path())
                .unwrap()
                .0,
        );
        let (cards_tx, _) = tokio::sync::broadcast::channel(4);
        let (thread_tx, _) = tokio::sync::broadcast::channel(4);
        let host: Arc<dyn WsHost> = Arc::new(ApprovalStubHost {
            store,
            cards_tx,
            thread_tx,
            approvals: Vec::new(),
        });
        let (_tick_tx, tick_rx) = tokio::sync::watch::channel(0);
        let (raw_tx, mut rx) = mpsc::unbounded_channel();
        let scope = StatusScope {
            push: true,
            local: true,
            vault_items: true,
            thread_groups: true,
            external_jobs: true,
            phone_admits: None,
        };
        let task = tokio::spawn(host_status(
            host,
            tick_rx,
            Tx::new(raw_tx, 1 << 20),
            "hs-parity".into(),
            scope,
            Arc::default(),
        ));
        let wire_text = rx.recv().await.expect("host_status frame").into_text();
        task.abort();
        let parsed: HostFrame =
            serde_json::from_str(&wire_text).expect("borrowed host_status deserializes");
        assert_eq!(
            wire_text,
            serde_json::to_string(&parsed).expect("owned host_status serializes")
        );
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
