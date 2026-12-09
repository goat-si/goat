//! Control-plane startup: opening the disk record, building the Raft node and its watchers.

use super::*;

impl ControlPlaneHandle {
    pub(super) async fn start_inner(
        config: ControlPlaneConfig,
        initial_dialer: Option<Arc<dyn RaftDialer>>,
    ) -> Result<Arc<Self>, ControlPlaneError> {
        if config.mode == ControlPlaneMode::Disabled {
            return Ok(Self::disabled());
        }
        if let Some(err) = config.config_error {
            return Err(ControlPlaneError::Initialize(err));
        }

        let dir = ControlDir::open(&config.data_dir)?;
        let info = match dir.cluster()? {
            Some(existing) => {
                if let Some(newer) = existing.superseded_by.clone() {
                    tracing::warn!(target: "goat2_host_mesh::control_plane::handle",
                        cluster_id = %existing.cluster_id,
                        node_id = existing.node_id,
                        ?newer,
                        "control plane record is superseded; staying fail-closed"
                    );
                    let (shutdown_tx, _) = watch::channel(true);
                    let (membership_version, _) = watch::channel(0);
                    return Ok(Arc::new(Self {
                        runtime: RwLock::new(RuntimeState {
                            state: ControlPlaneState::Superseded,
                            cluster: Some(existing),
                            superseded_by: Some(newer),
                            error: None,
                            node: None,
                            superseded_watcher: None,
                            membership_watcher: None,
                            peer_sync_watcher: None,
                        }),
                        dialer: SwappableRaftDialer::new(),
                        peers: PeerDirectory::new(),
                        bindings: RwLock::new(None),
                        membership_by_machine: RwLock::new(HashMap::new()),
                        voter_ids: RwLock::new(BTreeSet::new()),
                        membership_version,
                        configured_timings: config.timings,
                        transport_mode: config.transport_mode,
                        observed_voter_paths: RwLock::new(BTreeMap::new()),
                        raft_service_health: RwLock::new(None),
                        fleet_home: Mutex::new(None),
                        shutdown_tx,
                    }));
                }
                if existing.machine != config.machine_id {
                    tracing::warn!(target: "goat2_host_mesh::control_plane::handle",
                        persisted = %existing.machine,
                        configured = %config.machine_id,
                        node_id = existing.node_id,
                        "control plane cluster.json machine id differs from host config; keeping persisted identity"
                    );
                }
                if let ControlPlaneMode::ClusterMember {
                    node_id,
                    cluster_id,
                    ..
                } = &config.mode
                    && (*node_id != existing.node_id || *cluster_id != existing.cluster_id)
                {
                    tracing::warn!(target: "goat2_host_mesh::control_plane::handle",
                        persisted_node_id = existing.node_id,
                        configured_node_id = *node_id,
                        persisted_cluster_id = %existing.cluster_id,
                        configured_cluster_id = %cluster_id,
                        "control plane cluster.json identity differs from ClusterMember config; keeping persisted identity"
                    );
                }
                existing
            }
            None => {
                let (node_id, cluster_id) = match &config.mode {
                    ControlPlaneMode::Disabled => unreachable!(),
                    ControlPlaneMode::Standalone => (1u64, uuid::Uuid::new_v4().to_string()),
                    ControlPlaneMode::ClusterMember {
                        node_id,
                        cluster_id,
                        ..
                    } => {
                        if *node_id == 0 {
                            return Err(ControlPlaneError::Initialize(
                                "cluster node_id must be >= 1 when no existing cluster.json is present".to_owned(),
                            ));
                        }
                        (*node_id, cluster_id.clone())
                    }
                };
                let fresh = ClusterInfo {
                    v: 1,
                    cluster_id,
                    lineage: LineageId::first(),
                    node_id,
                    machine: config.machine_id.clone(),
                    superseded_by: None,
                };
                dir.save_cluster(&fresh)?;
                fresh
            }
        };

        let peers = PeerDirectory::new();
        let mut initial_voter_paths = BTreeMap::new();
        for peer in &config.initial_peers {
            if peer.node_id != info.node_id {
                peers.upsert_peer(PeerEndpoint {
                    node_id: peer.node_id,
                    machine_id: peer.machine_id.clone(),
                    pen_node_id: peer.pen_node_id.clone(),
                    noise_pub: peer.noise_pub.clone(),
                });
            }
            if peer.voter {
                initial_voter_paths.insert(peer.node_id, peer.path);
            }
        }

        let log = DiskLogStore::open(&dir)?;
        let state_machine = StateMachineStore::open(&dir)?;
        let dialer = match initial_dialer {
            Some(d) => SwappableRaftDialer::with_dialer(d),
            None => SwappableRaftDialer::new(),
        };
        let transport = Arc::new(goat2_control::wire::StreamTransport::new(dialer.clone()));
        let clock = config.clock.unwrap_or_else(system_clock);

        let node = ControlNode::start(
            NodeConfig {
                id: info.node_id,
                lineage: info.lineage.clone(),
                timings: config.timings,
                campaign: config.campaign,
                authorizer: None,
            },
            transport,
            log,
            state_machine,
            clock,
        )
        .await
        .map_err(|e| ControlPlaneError::Fatal(e.to_string()))?;
        let node = Arc::new(node);

        let should_bootstrap_single = matches!(
            config.mode,
            ControlPlaneMode::Standalone
                | ControlPlaneMode::ClusterMember {
                    bootstrap_single_voter: true,
                    ..
                }
        );
        if config.bootstrap_initial_voters || should_bootstrap_single {
            let initialized = node
                .raft()
                .is_initialized()
                .await
                .map_err(|e| ControlPlaneError::Fatal(e.to_string()))?;
            if !initialized {
                let mut voters = BTreeMap::new();
                let self_basic = serde_json::from_value(serde_json::json!({
                    "addr": info.machine,
                }))
                .map_err(|e| ControlPlaneError::Initialize(e.to_string()))?;
                voters.insert(info.node_id, self_basic);
                if config.bootstrap_initial_voters {
                    for peer in &config.initial_peers {
                        if peer.voter && peer.node_id != info.node_id {
                            let peer_basic = serde_json::from_value(serde_json::json!({
                                "addr": peer.machine_id,
                            }))
                            .map_err(|e| ControlPlaneError::Initialize(e.to_string()))?;
                            voters.insert(peer.node_id, peer_basic);
                        }
                    }
                    if voters.len().is_multiple_of(2) {
                        return Err(ControlPlaneError::Initialize(format!(
                            "{} initial voters: cluster bootstrap requires an odd voter count (1, 3, or 5)",
                            voters.len()
                        )));
                    }
                }
                node.initialize(voters)
                    .await
                    .map_err(|e| ControlPlaneError::Initialize(e.to_string()))?;
                // Wait briefly for openraft's core loop to publish the real initialized membership
                // config into metrics (never fabricate voter_ids from unjoined env config).
                let _ = node
                    .raft()
                    .wait(Some(Duration::from_secs(2)))
                    .metrics(
                        |m| m.membership_config.membership().nodes().next().is_some(),
                        "initialized membership",
                    )
                    .await;
            }
        }

        let (shutdown_tx, _) = watch::channel(false);
        let (membership_version, _) = watch::channel(0);
        let mut initial_members = HashMap::new();
        initial_members.insert(info.machine.clone(), info.node_id);
        let handle = Arc::new(Self {
            runtime: RwLock::new(RuntimeState {
                state: ControlPlaneState::Active,
                cluster: Some(info),
                superseded_by: None,
                error: None,
                node: Some(node.clone()),
                superseded_watcher: None,
                membership_watcher: None,
                peer_sync_watcher: None,
            }),
            dialer,
            peers,
            bindings: RwLock::new(None),
            membership_by_machine: RwLock::new(initial_members),
            voter_ids: RwLock::new(BTreeSet::new()),
            membership_version,
            configured_timings: config.timings,
            transport_mode: config.transport_mode,
            observed_voter_paths: RwLock::new(initial_voter_paths),
            raft_service_health: RwLock::new(None),
            fleet_home: Mutex::new(None),
            shutdown_tx,
        });
        handle.refresh_membership(&node).await;

        let weak = Arc::downgrade(&handle);
        let mut superseded_rx = node.superseded();
        let watcher = tokio::spawn(async move {
            if superseded_rx.wait_for(|s| s.is_some()).await.is_ok() {
                let Some(newer) = superseded_rx.borrow().clone() else {
                    return;
                };
                if let Some(handle) = weak.upgrade() {
                    handle.on_superseded(dir, newer).await;
                }
            }
        })
        .abort_handle();

        let weak_membership = Arc::downgrade(&handle);
        let node_for_membership = node.clone();
        let membership_watcher = tokio::spawn(async move {
            let mut seen_log_id = node_for_membership
                .raft()
                .wait(None)
                .metrics(|_| true, "initial membership")
                .await
                .ok()
                .map(|m| *m.membership_config.log_id());
            loop {
                let target = seen_log_id;
                let Ok(m) = node_for_membership
                    .raft()
                    .wait(None)
                    .metrics(
                        |m| Some(*m.membership_config.log_id()) != target,
                        "membership change",
                    )
                    .await
                else {
                    return;
                };
                seen_log_id = Some(*m.membership_config.log_id());
                let Some(handle) = weak_membership.upgrade() else {
                    return;
                };
                let membership = m.membership_config.membership();
                handle.update_membership_cache(
                    membership
                        .nodes()
                        .map(|(id, basic)| (basic.addr.clone(), *id)),
                    membership.voter_ids(),
                );
            }
        })
        .abort_handle();

        let peer_sync_watcher = if !config.initial_peers.is_empty() {
            let weak_sync = Arc::downgrade(&handle);
            let node_for_sync = node.clone();
            let configured_peers = config.initial_peers.clone();
            let mut sync_shutdown_rx = handle.shutdown_tx.subscribe();
            Some(
                tokio::spawn(async move {
                    let mut backoff = Duration::from_millis(200);
                    let max_backoff = Duration::from_secs(5);
                    loop {
                        if *sync_shutdown_rx.borrow() {
                            return;
                        }
                        let leader_waiter = node_for_sync.raft().wait(None);
                        let metrics = tokio::select! {
                            biased;
                            _ = sync_shutdown_rx.wait_for(|v| *v) => return,
                            res = leader_waiter.metrics(|m| m.state.is_leader(), "leader for peer sync") => match res {
                                Ok(m) => m,
                                Err(_) => return,
                            },
                        };
                        let Some(handle) = weak_sync.upgrade() else {
                            return;
                        };
                        let self_id = node_for_sync.id();
                        let membership = metrics.membership_config.membership();
                        let existing_nodes: BTreeSet<NodeId> =
                            membership.nodes().map(|(id, _)| *id).collect();
                        let current_voters: BTreeSet<NodeId> = membership.voter_ids().collect();
                        let mut target_voters = BTreeSet::new();
                        target_voters.insert(self_id);
                        for peer in &configured_peers {
                            if peer.voter {
                                target_voters.insert(peer.node_id);
                            }
                        }
                        let missing_peer = configured_peers
                            .iter()
                            .any(|p| p.node_id != self_id && !existing_nodes.contains(&p.node_id));
                        let needs_voter_update = !target_voters.len().is_multiple_of(2)
                            && target_voters != current_voters;
                        if !missing_peer && !needs_voter_update {
                            backoff = Duration::from_millis(200);
                            let seen_log_id = *metrics.membership_config.log_id();
                            let change_waiter = node_for_sync.raft().wait(None);
                            tokio::select! {
                                biased;
                                _ = sync_shutdown_rx.wait_for(|v| *v) => return,
                                res = change_waiter.metrics(
                                    |m| {
                                        !m.state.is_leader()
                                            || *m.membership_config.log_id() != seen_log_id
                                    },
                                    "leader or membership change",
                                ) => {
                                    if res.is_err() {
                                        return;
                                    }
                                }
                            }
                            continue;
                        }
                        let sync_res = tokio::select! {
                            biased;
                            _ = sync_shutdown_rx.wait_for(|v| *v) => return,
                            res = handle.sync_configured_peers(&configured_peers) => res,
                        };
                        match sync_res {
                            Ok(()) => {
                                backoff = Duration::from_millis(200);
                            }
                            Err(err) => {
                                tracing::debug!(target: "goat2_host_mesh::control_plane::handle",
                                    %err,
                                    wait_ms = backoff.as_millis() as u64,
                                    "leader peer sync retry scheduled"
                                );
                                tokio::select! {
                                    biased;
                                    _ = sync_shutdown_rx.wait_for(|v| *v) => return,
                                    () = tokio::time::sleep(backoff) => {}
                                }
                                backoff = (backoff * 2).min(max_backoff);
                            }
                        }
                    }
                })
                .abort_handle(),
            )
        } else {
            None
        };

        {
            let mut rt = handle.runtime.write().unwrap_or_else(|p| p.into_inner());
            if rt.state == ControlPlaneState::Active {
                rt.superseded_watcher = Some(watcher);
                rt.membership_watcher = Some(membership_watcher);
                rt.peer_sync_watcher = peer_sync_watcher;
            } else {
                // Only abort the superseded watcher if shutdown won; if `on_superseded` inside
                // `watcher` itself moved `state` to `Superseded`, let it finish saving and
                // clearing the dialer/shutdown watch.
                if rt.state == ControlPlaneState::Stopped {
                    watcher.abort();
                }
                membership_watcher.abort();
                if let Some(sync_watcher) = peer_sync_watcher {
                    sync_watcher.abort();
                }
            }
        }

        Ok(handle)
    }
}
