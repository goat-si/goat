//! The federated search test that also checks the facade's `ws::results_wire`, split out of
//! `search/federated.rs` when the rest moved to goat2-host-search (PART_HOT Wave 1c). Its helpers
//! (`make_hit`, `seed_local_index`) are copies of the ones there.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use goat2_contracts::{
    EngineConfig, FollowUpMode, ModelSelection, ProjectId, RuntimeMode, ThreadCreated, ThreadId,
    ThreadKind, ThreadSearchSource, ThreadStatus, UnavailableSearchHost,
    UnavailableSearchHostReason,
};

use super::federated::{
    FederatedSearchOptions, PeerDescriptor, PeerSearchClient, PeerSearchError, PeerSearchOutput,
    search_with_peers_options,
};
use super::{SearchIndex, SearchMatch, SearchRequest, SearchResults, SearchingStore};
use crate::store::{LaneAStore, ThreadStore};

fn make_hit(
    thread_id: &str,
    title: &str,
    updated_at: &str,
    source: ThreadSearchSource,
    snippet: &str,
) -> SearchMatch {
    let is_message = source != ThreadSearchSource::Title;
    SearchMatch {
        thread_id: ThreadId::from(thread_id),
        project_id: Some(ProjectId::new("proj-1")),
        title: title.to_owned(),
        status: ThreadStatus::Idle,
        updated_at: updated_at.to_owned(),
        archived: false,
        source,
        snippet: snippet.to_owned(),
        message_id: is_message.then(|| "m1".to_owned()),
        message_created_at: is_message.then(|| updated_at.to_owned()),
        run_id: None,
        kind: None,
        side_chat: None,
        host_name: None,
        host: None,
        context: None,
    }
}

fn seed_local_index(entries: &[(&str, &str, &str)]) -> (tempfile::TempDir, Arc<SearchIndex>) {
    let dir = tempfile::tempdir().unwrap();
    let (lane, _) = LaneAStore::open(dir.path()).unwrap();
    let index = SearchIndex::open(dir.path()).unwrap();
    let store = SearchingStore::new(Arc::new(lane), index.clone());
    index.catch_up(store.inner().as_ref()).unwrap();
    for (id, title, at) in entries {
        let tid = ThreadId::from(*id);
        store
            .create(
                &tid,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: (*title).to_owned(),
                    project_id: Some(ProjectId::new("proj-1")),
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: EngineConfig {
                        additional_workspace_roots: None,
                        interaction_mode: None,
                        provider_instance_id: "codex".into(),
                        model_selection: ModelSelection {
                            instance_id: "codex".into(),
                            model: "m".into(),
                            options: None,
                        },
                        runtime_mode: RuntimeMode::FullAccess,
                        cwd: "/tmp".into(),
                    },
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
        // Pin deterministic timestamp in the local index row for reproducible ordering tests,
        // once the indexer wrote the row (store writes hand their index writes off).
        assert!(index.wait_indexed(std::time::Duration::from_secs(10)));
        let ms = crate::search::parse_ms(at).unwrap_or(0);
        let us = crate::search::parse_us(at).unwrap_or(0);
        let conn = crate::search::lock(&index.write);
        conn.execute(
            "UPDATE threads SET updated_at = ?1, updated_ms = ?2, updated_us = ?3 WHERE thread_id = ?4",
            rusqlite::params![*at, ms, us, *id],
        )
        .unwrap();
    }
    assert!(index.is_complete());
    (dir, index)
}

#[tokio::test]
async fn partial_failure_surfaces_unavailable_hosts_and_targeted_retry_queries_only_failed_peers() {
    let (_dir, index) =
        seed_local_index(&[("local-1", "local deploy plan", "2026-12-01T10:00:00Z")]);

    let healthy_peer = PeerDescriptor {
        peer_id: "peer-healthy".into(),
        device_id: "dev-healthy".into(),
        name: "Mac Studio".into(),
    };
    let timeout_peer = PeerDescriptor {
        peer_id: "peer-slow".into(),
        device_id: "dev-slow".into(),
        name: "Linux Box".into(),
    };
    let offline_peer = PeerDescriptor {
        peer_id: "peer-off".into(),
        device_id: "dev-off".into(),
        name: "Mac Mini".into(),
    };

    let healthy_calls = Arc::new(AtomicUsize::new(0));
    let slow_calls = Arc::new(AtomicUsize::new(0));

    struct ScriptedPeerClient {
        peers: Vec<PeerDescriptor>,
        healthy_calls: Arc<AtomicUsize>,
        slow_calls: Arc<AtomicUsize>,
        slow_recovers_after: usize,
    }

    #[async_trait]
    impl PeerSearchClient for ScriptedPeerClient {
        fn connected_peers(&self) -> Vec<PeerDescriptor> {
            self.peers.clone()
        }

        async fn search_peer(
            &self,
            peer: &PeerDescriptor,
            _req: SearchRequest,
        ) -> Result<PeerSearchOutput, PeerSearchError> {
            if peer.device_id == "dev-healthy" {
                self.healthy_calls.fetch_add(1, Ordering::SeqCst);
                return Ok(PeerSearchOutput {
                    peer_id: peer.peer_id.clone(),
                    device_id: peer.device_id.clone(),
                    host_name: Some(peer.name.clone()),
                    results: SearchResults {
                        matches: vec![make_hit(
                            "remote-healthy",
                            "healthy deploy",
                            "2026-12-01T12:00:00Z",
                            ThreadSearchSource::Title,
                            "healthy deploy",
                        )],
                        total: 1,
                        truncated: false,
                        next_offset: None,
                        index_complete: true,
                        progress: None,
                        peer_warnings: Vec::new(),
                        unavailable_hosts: Vec::new(),
                        local_only: false,
                    },
                });
            }
            if peer.device_id == "dev-slow" {
                let call = self.slow_calls.fetch_add(1, Ordering::SeqCst);
                if call < self.slow_recovers_after {
                    return Err(PeerSearchError::Timeout);
                }
                return Ok(PeerSearchOutput {
                    peer_id: peer.peer_id.clone(),
                    device_id: peer.device_id.clone(),
                    host_name: Some(peer.name.clone()),
                    results: SearchResults {
                        matches: vec![make_hit(
                            "remote-recovered",
                            "recovered deploy",
                            "2026-12-01T13:00:00Z",
                            ThreadSearchSource::Title,
                            "recovered deploy",
                        )],
                        total: 1,
                        truncated: false,
                        next_offset: None,
                        index_complete: true,
                        progress: None,
                        peer_warnings: Vec::new(),
                        unavailable_hosts: Vec::new(),
                        local_only: false,
                    },
                });
            }
            Err(PeerSearchError::Unavailable("socket closed".into()))
        }
    }

    let client = Arc::new(ScriptedPeerClient {
        peers: vec![healthy_peer, timeout_peer, offline_peer],
        healthy_calls: healthy_calls.clone(),
        slow_calls: slow_calls.clone(),
        slow_recovers_after: 1,
    });

    // 1. Initial federated search returns local + healthy peer hits plus structured unavailable_hosts.
    let initial = search_with_peers_options(
        index.clone(),
        Some(client.clone()),
        SearchRequest {
            query: "deploy".into(),
            limit: 10,
            ..Default::default()
        },
        FederatedSearchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(healthy_calls.load(Ordering::SeqCst), 1);
    assert_eq!(slow_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        initial.results.unavailable_hosts,
        vec![
            UnavailableSearchHost {
                host: "dev-slow".into(),
                name: "Linux Box".into(),
                reason: UnavailableSearchHostReason::TimedOut,
            },
            UnavailableSearchHost {
                host: "dev-off".into(),
                name: "Mac Mini".into(),
                reason: UnavailableSearchHostReason::Offline,
            },
        ]
    );
    let wire = crate::search::ws::results_wire(initial.results.clone());
    assert_eq!(
        wire.unavailable_hosts.as_ref().map(Vec::len),
        Some(2),
        "wire response must preserve unavailableHosts"
    );

    // 2. Targeted retry with `hosts` queries ONLY the failed peers (skips local + healthy peer).
    let retry = search_with_peers_options(
        index,
        Some(client),
        SearchRequest {
            query: "deploy".into(),
            hosts: Some(vec!["dev-slow".into(), "dev-off".into(), "dev-gone".into()]),
            limit: 10,
            ..Default::default()
        },
        FederatedSearchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        healthy_calls.load(Ordering::SeqCst),
        1,
        "healthy peer must not be re-queried on targeted retry"
    );
    assert_eq!(slow_calls.load(Ordering::SeqCst), 2);
    let retry_ids: Vec<&str> = retry
        .results
        .matches
        .iter()
        .map(|m| m.thread_id.as_str())
        .collect();
    assert_eq!(
        retry_ids,
        vec!["remote-recovered"],
        "targeted retry must return only recovered peer matches and skip local index"
    );
    assert_eq!(
        retry.results.unavailable_hosts,
        vec![
            UnavailableSearchHost {
                host: "dev-off".into(),
                name: "Mac Mini".into(),
                reason: UnavailableSearchHostReason::Offline,
            },
            UnavailableSearchHost {
                host: "dev-gone".into(),
                name: "dev-gone".into(),
                reason: UnavailableSearchHostReason::Offline,
            },
        ]
    );
}
