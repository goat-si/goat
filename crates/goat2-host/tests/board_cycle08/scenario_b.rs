//! Scenario B: an 82-source burst on a coordinator's tree, steer-all against the tree-native board.
//!
//! The tree: a root thread; 12 subthreads it launched (`thread.launch`), each with 5 subagents
//! (workers); 5 more subagents under the root; 5 PR-watch workers under the root. The 82 producers
//! (12 + 60 + 5 + 5) are in-process
//! tasks that each act as their own thread through the real MCP router (`goat_call board.post` /
//! `board.read` with the thread's own grant). Subagents post to their subthread's board; subthreads,
//! root subagents and PR watches post to the root's board.
//!
//! Boards (tree-native): the root's board is `board_only` (routine child results land on it and only
//! an emergency wakes the root); each subthread's board is `escalation_only`. Every producer posts one
//! event every `interval` (offset per producer), kinds fixed in advance by a deterministic mix per
//! 100 events: 80 progress, 10 done, 6 ask addressed to the board's owner, 3 blocked, 1 emergency.
//! Every fourth event is followed by a `board.read`; every twentieth post is sent twice with the same
//! `clientRequestId` (an at-least-once client retry).
//!
//! Steer-all baseline: each producer event would be one steer of the root (root wakes = events).
//! Board arm: root wakes are the inputs the root actually accepted in the window (board wakes and
//! child results alike), read from its log. Root utilization rho is the root's busy time in the window
//! (from its own `run.started` to `run.finished` lines, clipped to the window) over the window; every
//! root turn costs `turn_ms` on the fake engine, and the baseline's rho is events x `turn_ms` / window.
//! Latencies are client-side, from the call to its answer through the whole router; percentiles are
//! nearest-rank over every call.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{BoardId, LogEvent, RuntimeMode, ThreadId};
use goat2_host::api::{Caller, McpGrant, McpHost as _, SurfaceResult, ThreadLaunchArgs};
use goat2_host::core::Host;
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::mcp::Service;
use goat2_host::mcp::circuit_breaker::{CircuitBreakerConfig, McpCircuitBreaker};
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_mcp_dispatch::mcp::extra_dispatch::test_support::{
    make_host, make_host_with_forge_in, start_thread_with_parent_and_mode,
};
use goat2_host_ports::board::{BoardCaller, BoardEffectiveWakePolicy, BoardService as _};
use serde_json::{Value, json};

use super::common::*;

const WAKE_PREFIX: &str = "board-wake:";

#[derive(Clone)]
struct Agent {
    id: ThreadId,
    caller: Caller,
    grant: McpGrant,
}

struct Router {
    service: Service,
    breaker: McpCircuitBreaker,
}

impl Router {
    async fn call(&self, who: &Agent, path: &str, args: Value) -> (Duration, Value) {
        let started = Instant::now();
        let answer = self
            .service
            .call(
                &self.breaker,
                who.grant.clone(),
                "surface.call",
                json!({"path": path, "args": args}),
            )
            .await;
        let took = started.elapsed();
        match answer {
            SurfaceResult::Ok { value, .. } => (took, value),
            other => panic!("{path} {args}: {other:?}"),
        }
    }
}

async fn agent(host: &Host, fake: &FakeEngine, key: &str, parent: Option<&ThreadId>) -> Agent {
    let (id, caller) = start_thread_with_parent_and_mode(
        host,
        fake,
        key,
        "/tmp",
        parent.cloned(),
        "go",
        RuntimeMode::FullAccess,
    )
    .await;
    let grant = McpGrant {
        thread_id: id.clone(),
        process_generation: caller.process_generation,
        host_generation: 1,
        model_id: None,
        screen_capable: true,
        driver_kind: Some("codex".into()),
        provider_instance_id: Some("codex".into()),
        code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
        agent_tool_listing: goat2_contracts::AgentToolListing::Core,
        client: None,
        aside_turn: None,
    };
    Agent { id, caller, grant }
}

/// A subthread: a local launch of the root (`thread.launch`; a direct child of the root for its board,
/// and a thread that may have workers of its own).
async fn launch(host: &Host, fake: &FakeEngine, root: &Agent, key: &str) -> Agent {
    let launched = host
        .mcp()
        .thread_launch(
            &root.caller,
            ThreadLaunchArgs {
                capabilities: None,
                interaction_mode: None,
                title: key.into(),
                host: None,
                project_id: None,
                cwd: Some("/tmp".into()),
                scratch: Some(true),
                generate_title: None,
                model_selection: None,
                runtime_mode: None,
                workspace_strategy: None,
                message: Some("go".into()),
                notify_on_completion: Some(false),
                linked: None,
                report_delivery: None,
                client_request_id: Some(key.into()),
                bot_work_kind: None,
                attachments: None,
                parent_thread_id: None,
                job_id: None,
                job_key: None,
                session_key: None,
                job_title: None,
                agent: None,
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = launched else {
        panic!("thread.launch {key}: {launched:?}");
    };
    let id = ThreadId::new(value["threadId"].as_str().unwrap());
    let started = Instant::now();
    loop {
        let token = fake.calls().into_iter().rev().find_map(|call| match call {
            goat2_host::engine::fake::FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == id => Some(mcp_token),
            _ => None,
        });
        if let Some(grant) = token.as_deref().and_then(|t| host.mcp().grant(t))
            && let Ok(caller) = host.mcp().caller(&grant).await
        {
            return Agent { id, caller, grant };
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{key} never started"
        );
        // discipline-allow: test-fixed-sleep bounded poll (10 s) for the launched thread's engine start
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The size of one run.
pub struct Size {
    pub subthreads: usize,
    pub subagents_each: usize,
    pub root_subagents: usize,
    pub pr_watches: usize,
    pub window: Duration,
    pub interval: Duration,
    pub turn_ms: u64,
}

/// What one run measured.
pub struct Measured {
    pub producers: usize,
    pub events: usize,
    pub root_wakes: usize,
    pub root_runs: usize,
    pub rho: f64,
    pub baseline_rho: f64,
    pub post_ms: Vec<f64>,
    pub read_ms: Vec<f64>,
    pub lost: usize,
    pub duplicate_events: usize,
    pub duplicate_deliveries: usize,
    pub window_s: f64,
}

fn kind_of(producer: usize, k: usize) -> &'static str {
    match (producer * 37 + k * 11) % 100 {
        0..80 => "progress",
        80..90 => "done",
        90..96 => "ask",
        96..99 => "blocked",
        _ => "emergency",
    }
}

fn at(line: &goat2_contracts::LogLine) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339(&line.at)
        .unwrap()
        .with_timezone(&chrono::Utc)
}

async fn owner_member(router: &Router, owner: &Agent, board: &str) -> String {
    let (_, members) = router
        .call(owner, "board.members", json!({"boardId": board}))
        .await;
    members["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["origin"] == "owner")
        .unwrap()["memberId"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn until_idle(host: &Host, thread: &ThreadId) {
    let started = Instant::now();
    loop {
        let fold = host.store().fold(thread);
        if fold.is_some_and(|f| f.active_run_id.is_none() && f.queued_inputs.is_empty()) {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "{thread} never went idle"
        );
        // discipline-allow: test-fixed-sleep bounded poll (60 s) of the thread's fold
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

pub async fn run(size: Size, scratch: Option<&std::path::Path>) -> Measured {
    let (host, fake, _data) = match scratch {
        Some(path) => make_host_with_forge_in(None, None, None, Some(path)).await,
        None => make_host().await,
    };
    // Setup turns stay open: the root launches its subthreads from its run, and producers post from theirs.
    fake.set_script(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let router = Arc::new(Router {
        service: Service::for_test(Arc::new(goat2_host_mcp_dispatch::McpSurface(host.clone()))),
        breaker: McpCircuitBreaker::new(CircuitBreakerConfig::default()).unwrap(),
    });

    // The tree, and its boards with the tree-native policies.
    let root = agent(&host, &fake, "c08b-root", None).await;
    let root_board = BoardId::for_owner(&root.id);
    let personal = goat2_contracts::BoardTrustPartition::Personal;
    host.board()
        .create_board(
            root.id.clone(),
            personal,
            BoardEffectiveWakePolicy::BoardOnly,
        )
        .await
        .unwrap();
    // (producer, board it posts to, owner of that board)
    let mut producers: Vec<(Agent, BoardId, ThreadId)> = Vec::new();
    for s in 0..size.subthreads {
        let sub = launch(&host, &fake, &root, &format!("c08b-sub-{s}")).await;
        let sub_board = BoardId::for_owner(&sub.id);
        host.board()
            .create_board(
                sub.id.clone(),
                personal,
                BoardEffectiveWakePolicy::EscalationOnly,
            )
            .await
            .unwrap();
        for a in 0..size.subagents_each {
            let key = format!("c08b-sub-{s}-agent-{a}");
            let worker = agent(&host, &fake, &key, Some(&sub.id)).await;
            producers.push((worker, sub_board.clone(), sub.id.clone()));
        }
        producers.push((sub, root_board.clone(), root.id.clone()));
    }
    for r in 0..size.root_subagents {
        let worker = agent(
            &host,
            &fake,
            &format!("c08b-root-agent-{r}"),
            Some(&root.id),
        )
        .await;
        producers.push((worker, root_board.clone(), root.id.clone()));
    }
    for w in 0..size.pr_watches {
        let watch = agent(&host, &fake, &format!("c08b-pr-watch-{w}"), Some(&root.id)).await;
        producers.push((watch, root_board.clone(), root.id.clone()));
    }
    // Every producer's first board call enrols it (direct child of the board's owner).
    let mut owners: HashMap<BoardId, String> = HashMap::new();
    for (producer, board, owner) in &producers {
        router
            .call(producer, "board.read", json!({"boardId": board}))
            .await;
        if !owners.contains_key(board) {
            let owner_agent = if *owner == root.id {
                root.clone()
            } else {
                producers
                    .iter()
                    .find(|(p, _, _)| p.id == *owner)
                    .unwrap()
                    .0
                    .clone()
            };
            let member = owner_member(&router, &owner_agent, board.as_str()).await;
            owners.insert(board.clone(), member);
        }
    }
    // The burst. Producers keep the runs they post from (a board post needs one); the root's setup
    // turn ends and every root turn from now on costs turn_ms.
    fake.set_script(FakeScript {
        auto_finish: true,
        turn_ms: size.turn_ms,
        ..FakeScript::default()
    });
    fake.finish_turn(&root.id, "ready");
    until_idle(&host, &root.id).await;
    let root_lines_before = host.store().read_after(&root.id, 0).unwrap().len();
    let window_start = chrono::Utc::now();
    let started = tokio::time::Instant::now();
    let events_each = (size.window.as_millis() / size.interval.as_millis()) as usize;
    let count = producers.len();
    let mut tasks = tokio::task::JoinSet::new();
    for (index, (producer, board, _)) in producers.iter().cloned().enumerate() {
        let router = router.clone();
        let to = owners[&board].clone();
        let offset = size.interval.mul_f64(index as f64 / count as f64);
        tasks.spawn(async move {
            let mut posts = Vec::new();
            let mut reads = Vec::new();
            let mut keys = Vec::new();
            for k in 0..events_each {
                // discipline-allow: test-fixed-sleep the producer's own send schedule, not a wait for a result
                tokio::time::sleep_until(started + offset + size.interval * k as u32).await;
                let kind = kind_of(index, k);
                let key = format!("c08b-{index}-{k}");
                let mut args = json!({"boardId": board, "kind": kind, "text": format!("{kind} {index}/{k}"), "clientRequestId": key});
                if kind == "ask" {
                    args["to"] = json!([to]);
                }
                let (took, posted) = router.call(&producer, "board.post", args.clone()).await;
                posts.push(ms(took));
                assert_eq!(posted["replayed"], false, "{posted}");
                if k % 20 == 19 {
                    let (took, again) = router.call(&producer, "board.post", args).await;
                    posts.push(ms(took));
                    assert_eq!(again["replayed"], true, "{again}");
                }
                if k % 4 == 3 {
                    let (took, _) = router
                        .call(&producer, "board.read", json!({"boardId": board, "limit": 50}))
                        .await;
                    reads.push(ms(took));
                }
                keys.push((board.clone(), key));
            }
            (posts, reads, keys)
        });
    }
    let mut post_ms = Vec::new();
    let mut read_ms = Vec::new();
    let mut sent: Vec<(BoardId, String)> = Vec::new();
    while let Some(done) = tasks.join_next().await {
        let (posts, reads, keys) = done.unwrap();
        post_ms.extend(posts);
        read_ms.extend(reads);
        sent.extend(keys);
    }
    let window_end = chrono::Utc::now();
    let window_s = (window_end - window_start).num_milliseconds() as f64 / 1000.0;

    // Root load in the window, from the root's own log.
    let lines = host.store().read_after(&root.id, 0).unwrap();
    let in_window: Vec<_> = lines[root_lines_before..]
        .iter()
        .filter(|l| at(l) <= window_end)
        .collect();
    let root_wakes = in_window
        .iter()
        .filter(|l| matches!(l.event, LogEvent::InputAccepted(_)))
        .count();
    let mut busy = 0.0;
    let mut open: Option<chrono::DateTime<chrono::Utc>> = None;
    let mut root_runs = 0;
    for line in &in_window {
        match &line.event {
            LogEvent::RunStarted(_) => {
                open = Some(at(line).max(window_start));
                root_runs += 1;
            }
            LogEvent::RunFinished(_) => {
                if let Some(from) = open.take() {
                    busy += (at(line).min(window_end) - from).num_milliseconds() as f64 / 1000.0;
                }
            }
            _ => {}
        }
    }
    if let Some(from) = open {
        busy += (window_end - from).num_milliseconds() as f64 / 1000.0;
    }

    // Every sent event exactly once on its board; every delivery accepted once.
    let mut on_boards: HashMap<String, usize> = HashMap::new();
    let boards: std::collections::BTreeSet<BoardId> = sent.iter().map(|(b, _)| b.clone()).collect();
    for board in &boards {
        let epoch = host
            .board()
            .service()
            .summary(&BoardCaller::Person, board)
            .await
            .unwrap()
            .unwrap()
            .epoch;
        let mut after = 0;
        loop {
            let input = goat2_contracts::BoardReadInput {
                tail: None,
                seqs: Vec::new(),
                channel: None,
                compact: false,
                board_id: board.clone(),
                after_seq: Some(after),
                epoch: Some(epoch.clone()),
                limit: Some(500),
                query: None,
            };
            let page = host
                .board()
                .service()
                .read(&BoardCaller::Person, input)
                .await
                .unwrap();
            for event in &page.events {
                if let Some(key) = event
                    .client_request_id
                    .as_ref()
                    .filter(|k| k.starts_with("c08b-"))
                {
                    *on_boards.entry(key.clone()).or_default() += 1;
                }
            }
            if !page.more {
                break;
            }
            after = page.next_after_seq;
        }
    }
    let lost = sent
        .iter()
        .filter(|(_, k)| !on_boards.contains_key(k))
        .count();
    let duplicate_events = on_boards.values().filter(|n| **n > 1).count();
    let mut duplicate_deliveries = 0;
    let threads: Vec<ThreadId> = std::iter::once(root.id.clone())
        .chain(producers.iter().map(|(p, _, _)| p.id.clone()))
        .collect();
    for thread in &threads {
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        for line in host.store().read_after(thread, 0).unwrap() {
            if let LogEvent::InputAccepted(input) = line.event
                && input.client_request_id.starts_with(WAKE_PREFIX)
            {
                // A board wake is GOAT's own input, never a person's message.
                assert_eq!(input.from, goat2_contracts::InputSource::System, "{thread}");
                *seen.entry(input.client_request_id).or_default() += 1;
            }
        }
        duplicate_deliveries += seen.values().filter(|n| **n > 1).count();
    }
    let events = sent.len();
    host.shutdown().await;
    Measured {
        producers: count,
        events,
        root_wakes,
        root_runs,
        rho: busy / window_s,
        baseline_rho: events as f64 * size.turn_ms as f64 / 1000.0 / window_s,
        post_ms,
        read_ms,
        lost,
        duplicate_events,
        duplicate_deliveries,
        window_s,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_small_burst_loses_nothing_and_delivers_once() {
    let m = run(
        Size {
            subthreads: 2,
            subagents_each: 2,
            root_subagents: 1,
            pr_watches: 1,
            window: Duration::from_secs(2),
            interval: Duration::from_millis(100),
            turn_ms: 50,
        },
        None,
    )
    .await;
    assert_eq!(m.producers, 8);
    assert_eq!(m.events, 8 * 20);
    assert_eq!(m.lost, 0);
    assert_eq!(m.duplicate_events, 0);
    assert_eq!(m.duplicate_deliveries, 0);
    assert!(m.root_wakes < m.events);
}

/// The full 82-source burst (C08_B_SECS, default 60; one event per producer every 5 s; root turns of
/// C08_B_TURN_MS, default 2000).
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "Cycle 08 B: 82-source sustained burst"]
async fn c08_b_full() {
    let scratch = Scratch::open("b");
    let window = Duration::from_secs(env_u64("C08_B_SECS", 60));
    let turn_ms = env_u64("C08_B_TURN_MS", 2000);
    let m = run(
        Size {
            subthreads: 12,
            subagents_each: 5,
            root_subagents: 5,
            pr_watches: 5,
            window,
            interval: Duration::from_secs(5),
            turn_ms,
        },
        Some(scratch.path()),
    )
    .await;
    assert_eq!(m.producers, 82);
    let reduction = 100.0 * (1.0 - m.root_wakes as f64 / m.events as f64);
    let (post95, post99) = (percentile(&m.post_ms, 95.0), percentile(&m.post_ms, 99.0));
    let (read95, read99) = (percentile(&m.read_ms, 95.0), percentile(&m.read_ms, 99.0));
    let rows = [
        (
            "producers",
            m.producers as f64,
            "count",
            "=82",
            m.producers == 82,
        ),
        ("window", m.window_s, "s", "info", true),
        ("events", m.events as f64, "count", "info", true),
        (
            "steer_all_root_wakes",
            m.events as f64,
            "count",
            "info",
            true,
        ),
        (
            "board_root_wakes",
            m.root_wakes as f64,
            "count",
            "info",
            true,
        ),
        ("board_root_runs", m.root_runs as f64, "count", "info", true),
        (
            "root_wake_reduction",
            reduction,
            "%",
            ">=90",
            reduction >= 90.0,
        ),
        ("root_turn_cost", turn_ms as f64, "ms", "info", true),
        ("steer_all_rho", m.baseline_rho, "ratio", "info", true),
        ("board_rho", m.rho, "ratio", "<=0.70", m.rho <= 0.70),
        ("board_post_p95", post95, "ms", "<=20", post95 <= 20.0),
        ("board_post_p99", post99, "ms", "<=50", post99 <= 50.0),
        (
            "board_post_samples",
            m.post_ms.len() as f64,
            "count",
            "info",
            true,
        ),
        ("board_read_p95", read95, "ms", "<=10", read95 <= 10.0),
        ("board_read_p99", read99, "ms", "<=30", read99 <= 30.0),
        (
            "board_read_samples",
            m.read_ms.len() as f64,
            "count",
            "info",
            true,
        ),
        ("lost_events", m.lost as f64, "count", "=0", m.lost == 0),
        (
            "duplicate_events",
            m.duplicate_events as f64,
            "count",
            "=0",
            m.duplicate_events == 0,
        ),
        (
            "duplicate_deliveries",
            m.duplicate_deliveries as f64,
            "count",
            "=0",
            m.duplicate_deliveries == 0,
        ),
    ];
    for (metric, value, unit, slo, pass) in rows {
        result("B", metric, value, unit, slo, pass);
    }
    let failed: Vec<_> = rows.iter().filter(|r| !r.4).map(|r| r.0).collect();
    assert!(failed.is_empty(), "Scenario B SLOs missed: {failed:?}");
}
