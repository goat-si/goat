use super::*;
use crate::search::{SearchIndex, SearchMatch, SearchingStore};
use crate::store::{LaneAStore, ThreadStore};
use goat2_contracts::{
    EngineConfig, FollowUpMode, ModelSelection, ProjectId, RuntimeMode, ThreadCreated, ThreadId,
    ThreadKind, ThreadSearchSource, ThreadStatus, UnavailableSearchHost,
    UnavailableSearchHostReason,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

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
        assert!(index.wait_indexed(Duration::from_secs(10)));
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

enum MockBehavior {
    Ok {
        delay: Duration,
        results: SearchResults,
    },
    Err {
        delay: Duration,
        error: PeerSearchError,
    },
}

struct MockPeerClient {
    peers: Vec<PeerDescriptor>,
    behaviors: HashMap<String, MockBehavior>,
    active: Arc<AtomicUsize>,
    peak_active: Arc<AtomicUsize>,
}

impl MockPeerClient {
    fn new(entries: Vec<(PeerDescriptor, MockBehavior)>) -> Self {
        let mut peers = Vec::new();
        let mut behaviors = HashMap::new();
        for (desc, behavior) in entries {
            behaviors.insert(desc.peer_id.clone(), behavior);
            peers.push(desc);
        }
        Self {
            peers,
            behaviors,
            active: Arc::new(AtomicUsize::new(0)),
            peak_active: Arc::new(AtomicUsize::new(0)),
        }
    }
}

#[async_trait]
impl PeerSearchClient for MockPeerClient {
    fn connected_peers(&self) -> Vec<PeerDescriptor> {
        self.peers.clone()
    }

    async fn search_peer(
        &self,
        peer: &PeerDescriptor,
        _req: SearchRequest,
    ) -> Result<PeerSearchOutput, PeerSearchError> {
        let cur = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak_active.fetch_max(cur, Ordering::SeqCst);
        let result = match self.behaviors.get(&peer.peer_id) {
            Some(MockBehavior::Ok { delay, results }) => {
                if !delay.is_zero() {
                    tokio::time::sleep(*delay).await;
                }
                Ok(PeerSearchOutput {
                    peer_id: peer.peer_id.clone(),
                    device_id: peer.device_id.clone(),
                    host_name: None,
                    results: results.clone(),
                })
            }
            Some(MockBehavior::Err { delay, error }) => {
                if !delay.is_zero() {
                    tokio::time::sleep(*delay).await;
                }
                Err(error.clone())
            }
            None => Err(PeerSearchError::Unavailable("missing mock".into())),
        };
        self.active.fetch_sub(1, Ordering::SeqCst);
        result
    }
}

#[tokio::test]
async fn multi_peer_fanout_ranks_deterministically_and_paginates() {
    let (_dir, index) = seed_local_index(&[
        ("local-msg", "Deploy notes", "2026-12-01T10:00:00Z"),
        ("local-exact", "deploy", "2026-12-01T08:00:00Z"),
    ]);

    let peer_a = PeerDescriptor {
        peer_id: "peer-a".into(),
        device_id: "dev-a".into(),
        name: "Mac Studio".into(),
    };
    let peer_b = PeerDescriptor {
        peer_id: "peer-b".into(),
        device_id: "dev-b".into(),
        name: "Linux Box".into(),
    };

    let client = Arc::new(MockPeerClient::new(vec![
        (
            peer_a,
            MockBehavior::Ok {
                delay: Duration::from_millis(40),
                results: SearchResults {
                    matches: vec![
                        make_hit(
                            "peer-a-prefix",
                            "deploy pipeline",
                            "2026-12-01T12:00:00Z",
                            ThreadSearchSource::Title,
                            "deploy pipeline",
                        ),
                        make_hit(
                            "peer-a-tie-b",
                            "deploy",
                            "2026-12-01T11:00:00Z",
                            ThreadSearchSource::Title,
                            "deploy",
                        ),
                    ],
                    total: 2,
                    truncated: false,
                    next_offset: None,
                    index_complete: true,
                    progress: None,
                    peer_warnings: Vec::new(),
                    unavailable_hosts: Vec::new(),
                    local_only: false,
                },
            },
        ),
        (
            peer_b,
            MockBehavior::Ok {
                delay: Duration::from_millis(40),
                results: SearchResults {
                    matches: vec![
                        make_hit(
                            "peer-b-tie-a",
                            "deploy",
                            "2026-12-01T11:00:00Z",
                            ThreadSearchSource::Title,
                            "deploy",
                        ),
                        make_hit(
                            "peer-b-msg",
                            "Weekly sync",
                            "2026-12-01T15:00:00Z",
                            ThreadSearchSource::User,
                            "let us deploy soon",
                        ),
                    ],
                    total: 2,
                    truncated: false,
                    next_offset: None,
                    index_complete: true,
                    progress: None,
                    peer_warnings: Vec::new(),
                    unavailable_hosts: Vec::new(),
                    local_only: false,
                },
            },
        ),
    ]));

    // Page 1: limit=3, offset=0.
    let req = SearchRequest {
        query: "deploy".into(),
        limit: 3,
        offset: 0,
        ..Default::default()
    };
    let page1 = search_with_peers_options(
        index.clone(),
        Some(client.clone()),
        req.clone(),
        FederatedSearchOptions::default(),
    )
    .await
    .unwrap();

    assert!(page1.warnings.is_empty());
    assert!(page1.results.index_complete);
    assert!(!page1.results.truncated);
    assert_eq!(page1.results.total, 6);
    assert_eq!(page1.results.next_offset, Some(3));
    // Exact title matches ("deploy") come first, newest first, with stable thread_id ASC tie-break:
    // 1. peer-a-tie-b (exact, 11:00) vs peer-b-tie-a (exact, 11:00) -> "peer-a-tie-b" < "peer-b-tie-a"
    // 3. local-exact (exact, 08:00)
    let page1_ids: Vec<&str> = page1
        .results
        .matches
        .iter()
        .map(|m| m.thread_id.as_str())
        .collect();
    assert_eq!(
        page1_ids,
        vec!["peer-a-tie-b", "peer-b-tie-a", "local-exact"]
    );
    let page1_hosts: Vec<Option<&str>> = page1
        .results
        .matches
        .iter()
        .map(|m| m.host.as_deref())
        .collect();
    assert_eq!(page1_hosts, vec![Some("dev-a"), Some("dev-b"), None]);
    assert_eq!(
        page1.results.matches[0].host_name.as_deref(),
        Some("Mac Studio")
    );
    assert_eq!(
        page1.results.matches[1].host_name.as_deref(),
        Some("Linux Box")
    );
    assert_eq!(page1.results.matches[2].host_name, None);
    assert!(
        client.peak_active.load(Ordering::SeqCst) >= 2,
        "peers should be queried concurrently"
    );

    // Page 2: limit=3, offset=3.
    let page2 = search_with_peers_options(
        index,
        Some(client),
        SearchRequest { offset: 3, ..req },
        FederatedSearchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(page2.results.total, 6);
    assert_eq!(page2.results.next_offset, None);
    let page2_ids: Vec<&str> = page2
        .results
        .matches
        .iter()
        .map(|m| m.thread_id.as_str())
        .collect();
    // 4. peer-a-prefix ("deploy pipeline", prefix tier 2, 12:00)
    // 5. local-msg ("Deploy notes", prefix tier 2, 10:00)
    // 6. peer-b-msg (message match, tier 0, 15:00)
    assert_eq!(page2_ids, vec!["peer-a-prefix", "local-msg", "peer-b-msg"]);
}

#[test]
fn peer_hit_metadata_round_trips_and_old_peers_are_accepted() {
    let mut original = make_hit(
        "peer",
        "deploy",
        "2026-12-01T12:00:00Z",
        ThreadSearchSource::Title,
        "deploy",
    );
    original.kind = Some(ThreadKind::Worker);
    original.side_chat = Some(true);
    let value = serde_json::to_value(PeerSearchHit::from(original)).unwrap();
    let decoded: SearchMatch = serde_json::from_value::<PeerSearchHit>(value.clone())
        .unwrap()
        .into();
    assert_eq!(decoded.kind, Some(ThreadKind::Worker));
    assert_eq!(decoded.side_chat, Some(true));
    let mut old = value;
    old.as_object_mut().unwrap().remove("kind");
    old.as_object_mut().unwrap().remove("sideChat");
    let decoded: SearchMatch = serde_json::from_value::<PeerSearchHit>(old).unwrap().into();
    assert_eq!(decoded.kind, None);
    assert_eq!(decoded.side_chat, None);

    let req = SearchRequest {
        query: "deploy".into(),
        kinds: Some(vec![ThreadKind::User]),
        exclude_side_chats: true,
        limit: 20,
        ..SearchRequest::default()
    };
    let wire = PeerSearchRequest::from_search_request(&req, 20);
    let wire_json = serde_json::to_value(&wire).unwrap();
    assert_eq!(wire_json["kinds"], serde_json::json!(["user"]));
    assert_eq!(wire_json["excludeSideChats"], serde_json::json!(true));
    let round_tripped = serde_json::from_value::<PeerSearchRequest>(wire_json)
        .unwrap()
        .into_local_request()
        .unwrap();
    assert_eq!(round_tripped.kinds, Some(vec![ThreadKind::User]));
    assert!(round_tripped.exclude_side_chats);
}

#[tokio::test]
async fn deduplicates_duplicate_thread_ids_keeping_freshest_match() {
    let (_dir, index) =
        seed_local_index(&[("shared-thread", "release notes", "2026-12-01T10:00:00Z")]);

    let peer_stale = PeerDescriptor {
        peer_id: "peer-stale".into(),
        device_id: "dev-1".into(),
        name: "Stale".into(),
    };
    let peer_fresh = PeerDescriptor {
        peer_id: "peer-fresh".into(),
        device_id: "dev-2".into(),
        name: "Fresh".into(),
    };

    let client = Arc::new(MockPeerClient::new(vec![
        (
            peer_stale,
            MockBehavior::Ok {
                delay: Duration::ZERO,
                results: SearchResults {
                    matches: vec![make_hit(
                        "shared-thread",
                        "release notes old",
                        "2026-12-01T09:00:00Z",
                        ThreadSearchSource::Title,
                        "old snippet",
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
            },
        ),
        (
            peer_fresh,
            MockBehavior::Ok {
                delay: Duration::ZERO,
                results: SearchResults {
                    matches: vec![make_hit(
                        "shared-thread",
                        "release notes newest",
                        "2026-12-01T14:00:00Z",
                        ThreadSearchSource::Title,
                        "newest snippet",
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
            },
        ),
    ]));

    let outcome = search_with_peers_options(
        index,
        Some(client),
        SearchRequest {
            query: "release".into(),
            limit: 10,
            ..Default::default()
        },
        FederatedSearchOptions::default(),
    )
    .await
    .unwrap();

    assert_eq!(outcome.results.total, 1);
    assert_eq!(outcome.results.matches.len(), 1);
    assert_eq!(
        outcome.results.matches[0].thread_id.as_str(),
        "shared-thread"
    );
    assert_eq!(outcome.results.matches[0].title, "release notes newest");
    assert_eq!(
        outcome.results.matches[0].updated_at,
        "2026-12-01T14:00:00Z"
    );
    assert_eq!(outcome.results.matches[0].host.as_deref(), Some("dev-2"));
}

#[tokio::test]
async fn slow_peer_times_out_cleanly_while_local_and_fast_peer_succeed() {
    let (_dir, index) = seed_local_index(&[("local-1", "incident triage", "2026-12-01T10:00:00Z")]);

    let fast_peer = PeerDescriptor {
        peer_id: "fast".into(),
        device_id: "dev-fast".into(),
        name: "Fast".into(),
    };
    let slow_peer = PeerDescriptor {
        peer_id: "slow".into(),
        device_id: "dev-slow".into(),
        name: "Slow".into(),
    };

    let client = Arc::new(MockPeerClient::new(vec![
        (
            fast_peer,
            MockBehavior::Ok {
                delay: Duration::from_millis(10),
                results: SearchResults {
                    matches: vec![make_hit(
                        "fast-1",
                        "incident response",
                        "2026-12-01T12:00:00Z",
                        ThreadSearchSource::Title,
                        "incident response",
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
            },
        ),
        (
            slow_peer,
            MockBehavior::Ok {
                delay: Duration::from_secs(10),
                results: SearchResults {
                    matches: vec![make_hit(
                        "slow-1",
                        "incident slow",
                        "2026-12-01T13:00:00Z",
                        ThreadSearchSource::Title,
                        "incident slow",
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
            },
        ),
    ]));

    let started = std::time::Instant::now();
    let outcome = search_with_peers_options(
        index,
        Some(client),
        SearchRequest {
            query: "incident".into(),
            limit: 10,
            ..Default::default()
        },
        FederatedSearchOptions {
            peer_timeout: Duration::from_millis(120),
            max_concurrency: 4,
            max_peers: MAX_FEDERATED_PEERS,
        },
    )
    .await
    .unwrap();

    assert!(
        started.elapsed() < Duration::from_secs(2),
        "bounded peer timeout must prevent stalling"
    );
    let ids: Vec<&str> = outcome
        .results
        .matches
        .iter()
        .map(|m| m.thread_id.as_str())
        .collect();
    assert_eq!(ids, vec!["fast-1", "local-1"]);
    assert_eq!(outcome.results.total, 2);
    assert!(!outcome.results.index_complete);
    assert_eq!(outcome.warnings.len(), 1);
    assert_eq!(outcome.warnings[0].peer_id, "slow");
    assert!(outcome.warnings[0].reason.contains("timed out"));
}

#[tokio::test]
async fn failing_peer_degrades_gracefully_preserving_local_and_healthy_peer_results() {
    let (_dir, index) =
        seed_local_index(&[("local-ok", "benchmark report", "2026-12-01T10:00:00Z")]);

    let healthy = PeerDescriptor {
        peer_id: "healthy".into(),
        device_id: "dev-ok".into(),
        name: "Healthy".into(),
    };
    let failing = PeerDescriptor {
        peer_id: "failing".into(),
        device_id: "dev-err".into(),
        name: "Broken".into(),
    };

    let client = Arc::new(MockPeerClient::new(vec![
        (
            healthy,
            MockBehavior::Ok {
                delay: Duration::ZERO,
                results: SearchResults {
                    matches: vec![make_hit(
                        "peer-ok",
                        "benchmark suite",
                        "2026-12-01T11:00:00Z",
                        ThreadSearchSource::Title,
                        "benchmark suite",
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
            },
        ),
        (
            failing,
            MockBehavior::Err {
                delay: Duration::ZERO,
                error: PeerSearchError::Unavailable("connection reset".into()),
            },
        ),
    ]));

    let outcome = search_with_peers_options(
        index,
        Some(client),
        SearchRequest {
            query: "benchmark".into(),
            limit: 10,
            ..Default::default()
        },
        FederatedSearchOptions::default(),
    )
    .await
    .unwrap();

    assert_eq!(outcome.results.total, 2);
    assert!(!outcome.results.index_complete);
    let ids: Vec<&str> = outcome
        .results
        .matches
        .iter()
        .map(|m| m.thread_id.as_str())
        .collect();
    assert_eq!(ids, vec!["peer-ok", "local-ok"]);
    assert_eq!(outcome.warnings.len(), 1);
    assert_eq!(outcome.warnings[0].peer_id, "failing");
    assert!(outcome.warnings[0].reason.contains("connection reset"));
    assert_eq!(outcome.results.peer_warnings.len(), 1);
    assert!(outcome.results.peer_warnings[0].contains("dev-err"));
}

#[tokio::test]
async fn unsupported_peer_preserves_index_complete_and_local_order() {
    // Local has a newer non-exact title and an older exact title; local SearchIndex orders
    // newest-first ("local-newer" then "local-exact"). When peers return no hits (e.g.
    // unsupported or empty), exact local ordering must be preserved and index_complete stays
    // true while peer_warnings records the unsupported peer.
    let (_dir, index) = seed_local_index(&[
        ("local-exact", "deploy", "2026-12-01T08:00:00Z"),
        ("local-newer", "deploy notes", "2026-12-01T12:00:00Z"),
    ]);

    let older_peer = PeerDescriptor {
        peer_id: "older-peer".into(),
        device_id: "dev-older".into(),
        name: "Older Host".into(),
    };
    let empty_peer = PeerDescriptor {
        peer_id: "empty-peer".into(),
        device_id: "dev-empty".into(),
        name: "Empty Host".into(),
    };

    let client = Arc::new(MockPeerClient::new(vec![
        (
            older_peer,
            MockBehavior::Err {
                delay: Duration::ZERO,
                error: PeerSearchError::Unsupported,
            },
        ),
        (
            empty_peer,
            MockBehavior::Ok {
                delay: Duration::ZERO,
                results: SearchResults {
                    matches: Vec::new(),
                    total: 0,
                    truncated: false,
                    next_offset: None,
                    index_complete: true,
                    progress: None,
                    peer_warnings: Vec::new(),
                    unavailable_hosts: Vec::new(),
                    local_only: false,
                },
            },
        ),
    ]));

    let outcome = search_with_peers_options(
        index,
        Some(client),
        SearchRequest {
            query: "deploy".into(),
            limit: 10,
            ..Default::default()
        },
        FederatedSearchOptions::default(),
    )
    .await
    .unwrap();

    assert!(
        outcome.results.index_complete,
        "unsupported older peer must not flip local index_complete to false"
    );
    assert_eq!(outcome.results.peer_warnings.len(), 1);
    assert!(outcome.results.peer_warnings[0].contains("dev-older"));
    let ids: Vec<&str> = outcome
        .results
        .matches
        .iter()
        .map(|m| m.thread_id.as_str())
        .collect();
    assert_eq!(
        ids,
        vec!["local-newer", "local-exact"],
        "exact local newest-first order must be preserved when no peer returns hits"
    );
    assert!(outcome.results.matches.iter().all(|m| m.host.is_none()));
    assert!(
        outcome.results.unavailable_hosts.is_empty(),
        "unsupported older peer should not be reported as offline/timed_out"
    );
}

#[tokio::test]
async fn federated_search_caps_remote_peers_and_reports_skipped_hosts() {
    let dir = tempfile::tempdir().unwrap();
    let index = SearchIndex::open(dir.path()).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let peers: Vec<PeerDescriptor> = (1..=5)
        .map(|idx| PeerDescriptor {
            peer_id: format!("peer-{idx}"),
            device_id: format!("dev-{idx}"),
            name: format!("Mac {idx}"),
        })
        .collect();

    struct CapPeerClient {
        peers: Vec<PeerDescriptor>,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl PeerSearchClient for CapPeerClient {
        fn connected_peers(&self) -> Vec<PeerDescriptor> {
            self.peers.clone()
        }

        async fn search_peer(
            &self,
            peer: &PeerDescriptor,
            _req: SearchRequest,
        ) -> Result<PeerSearchOutput, PeerSearchError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(PeerSearchOutput {
                peer_id: peer.peer_id.clone(),
                device_id: peer.device_id.clone(),
                host_name: Some(peer.name.clone()),
                results: SearchResults {
                    matches: vec![make_hit(
                        &format!("thr-{}", peer.device_id),
                        &format!("Deploy {}", peer.name),
                        "2026-12-03T01:00:00Z",
                        ThreadSearchSource::Title,
                        &format!("Deploy {}", peer.name),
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
            })
        }
    }

    let client = Arc::new(CapPeerClient {
        peers,
        calls: calls.clone(),
    });
    let outcome = search_with_peers_options(
        index,
        Some(client),
        SearchRequest {
            query: "deploy".into(),
            limit: 10,
            ..Default::default()
        },
        FederatedSearchOptions {
            peer_timeout: Duration::from_secs(2),
            max_concurrency: 2,
            max_peers: 3,
        },
    )
    .await
    .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(outcome.results.matches.len(), 3);
    assert_eq!(
        outcome.results.unavailable_hosts,
        vec![
            UnavailableSearchHost {
                host: "dev-4".into(),
                name: "Mac 4".into(),
                reason: UnavailableSearchHostReason::Offline,
            },
            UnavailableSearchHost {
                host: "dev-5".into(),
                name: "Mac 5".into(),
                reason: UnavailableSearchHostReason::Offline,
            },
        ]
    );
}
