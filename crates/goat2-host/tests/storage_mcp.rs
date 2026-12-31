//! `storage.usage` and `storage.clean` end to end over the HTTP MCP router of a whole `Host`: what the
//! scan reports, that a dry run deletes nothing, that a deletion waits for a person's approval of the
//! exact call and removes only the approved rotated log, and that threads, attachments, active logs,
//! indexes, keys, worktrees and temp folders are never deleted. Also the storage consent ticket's
//! survival across host restarts (moved here from goat2-host-core's diagnostics tests).

// Deleting needs Unix (goat2_host_diagnostics::storage FileIdentity::read); off Unix nothing is
// removable and these flows have nothing to delete.
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ApprovalDecision, ClientFrame, LogEvent, MachineRef, ProviderProbeResult, RequestKind,
    RequestOpened, RequestOrigin, RequestOutcome, RuntimeMode, ServerProviderAuth,
    ServerProviderAuthStatus, ServerProviderModel, ServerProviderState, ThreadId, TurnItemBody,
};
use goat2_host::api::{McpHost, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::diagnostics::{StorageCleanSelection, StorageCompactionOutcome};
use goat2_host::engine::EngineFactory;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::http_guard::McpChallengeStore;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host_diagnostics::test_support::seed_data_dir;
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[path = "support/start_thread.rs"]
mod start_thread;
use start_thread::start_thread;

const ROTATED: &str = "rotated_logs:logs/stalls.ndjson.old";

fn probe() -> ProviderProbeResult {
    ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed: true,
        version: Some("1.0.0".to_owned()),
        installed_version: None,
        cli: None,
        binary_path: None,
        status: ServerProviderState::Ready,
        auth: ServerProviderAuth::with_status(ServerProviderAuthStatus::Authenticated),
        provider_sources: None,
        models: vec![ServerProviderModel {
            slug: "gpt-6-astra".to_owned(),
            name: "gpt-6-astra".to_owned(),
            short_name: None,
            sub_provider: None,
            aliases: None,
            badge: None,
            is_custom: false,
            is_default: Some(true),
            is_legacy: Some(false),
            supports_text_generation: Some(true),
            capabilities: None,
        }],
        catalog_freshness: None,
        catalog_fetched_at: None,
        checked_at: "2026-12-01T00:00:00Z".to_owned(),
        message: None,
    }
}

struct Env {
    _dir: tempfile::TempDir,
    data_dir: PathBuf,
    workspace_dir: PathBuf,
    host: Host,
    codex: FakeEngine,
    mcp_url: String,
    server: tokio::task::JoinHandle<()>,
}

impl Env {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let workspace_dir = dir.path().join("workspace");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&workspace_dir).unwrap();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            grant_wait: Duration::ZERO,
            skills_home_dir: Some(dir.path().join("home")),
            ..HostOptions::new(
                data_dir.clone(),
                1,
                "ui-token".into(),
                workspace_dir.display().to_string(),
            )
            .with_worktree_runtime(std::sync::Arc::new(
                goat2_host::worktree::WorktreeRuntimeDispatch,
            ))
        };
        let (store, _) = LaneAStore::open(&data_dir).unwrap();
        let stall = StallRecorder::open(&data_dir).unwrap();
        let codex = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        codex.set_probe(Ok(probe()));
        let factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::from([(
            "codex".to_owned(),
            Arc::new(codex.clone()) as Arc<dyn EngineFactory>,
        )]);
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_machine(MachineRef {
            node_id: "local-test".to_owned(),
            name: "Local Test".to_owned(),
        });
        let router = goat2_host::mcp::router_with_challenge_store(
            Arc::new(goat2_host_mcp_dispatch::McpSurface(host.clone())),
            Arc::new(McpChallengeStore::new()),
            false,
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mcp_url = format!("http://{}/mcp", listener.local_addr().unwrap());
        host.set_mcp_url(mcp_url.clone());
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        host.start(&[]).await.unwrap();
        host.command(ClientFrame::RefreshProviders {
            cwd: None,
            req_id: "init".to_owned(),
            client_request_id: "init-refresh".to_owned(),
            instance_id: None,
            refresh_models: Some(true),
            machine: None,
        })
        .await
        .unwrap();
        // GOAT-owned storage of every kind the scan knows, next to the host's own files.
        seed_data_dir(&data_dir);
        Self {
            _dir: dir,
            data_dir,
            workspace_dir,
            host,
            codex,
            mcp_url,
            server,
        }
    }

    async fn thread(&self, key: &str, mode: RuntimeMode) -> (ThreadId, String) {
        let resp = self
            .host
            .command(start_thread(&format!("start-{key}"), json!({
                "title": format!("thread-{key}"), "cwd": self.workspace_dir.display().to_string(),
                "modelSelection": {"instanceId": "codex", "model": "gpt-6-astra"},
                "runtimeMode": mode, "text": "boot"
            })))
            .await
            .unwrap();
        let tid = resp.thread_id.expect("threadId");
        let start = Instant::now();
        let token = loop {
            if let Some(token) = self.codex.calls().into_iter().rev().find_map(|c| match c {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if thread_id == tid => Some(mcp_token),
                _ => None,
            }) && let Some(grant) = self.host.mcp().grant(&token)
                && self.host.mcp().caller(&grant).await.is_ok()
            {
                break token;
            }
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "no live MCP token"
            );
            // discipline-allow: test-fixed-sleep poll interval of a bounded wait for the live token (15 s outer timeout)
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        (tid, token)
    }

    async fn call(&self, token: &str, path: &str, args: Value) -> Value {
        let res = reqwest::Client::new()
            .post(&self.mcp_url)
            .bearer_auth(token)
            .header("accept", "application/json, text/event-stream")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {"name": "goat_call", "arguments": {"path": path, "args": args}},
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status().as_u16(), 200);
        let body: Value = res.json().await.unwrap();
        let text = body["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("no tool text: {body}"));
        serde_json::from_str(goat2_contracts::untrusted::untrusted_tool_json_text(text)).unwrap()
    }

    async fn resolve(&self, tid: &ThreadId, handoff_id: &str, outcome: RequestOutcome) {
        self.host
            .command(ClientFrame::ResolveRequest {
                machine: None,
                req_id: format!("resolve-{handoff_id}"),
                client_request_id: format!("resolve-{handoff_id}-{outcome:?}"),
                thread_id: tid.clone(),
                request_id: handoff_id.into(),
                outcome,
                text: None,
                answers: None,
                option_id: None,
            })
            .await
            .unwrap();
    }

    fn approvals(&self, tid: &ThreadId) -> Vec<RequestOpened> {
        self.host
            .store()
            .read_after(tid, 0)
            .unwrap()
            .into_iter()
            .filter_map(|line| match line.event {
                LogEvent::RequestOpened(opened)
                    if opened.kind == RequestKind::Approval
                        && opened.origin == Some(RequestOrigin::Engine) =>
                {
                    Some(opened)
                }
                _ => None,
            })
            .collect()
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.data_dir.join(rel)
    }

    async fn shutdown(self) {
        self.server.abort();
        let _ = self.server.await;
        self.host.shutdown().await;
    }
}

fn value(answer: &Value) -> &Value {
    assert_eq!(answer["status"], "ok", "{answer}");
    &answer["value"]
}

fn item<'a>(usage: &'a Value, id: &str) -> &'a Value {
    usage["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == id)
        .unwrap_or_else(|| panic!("no item {id} in {usage}"))
}

fn kind<'a>(usage: &'a Value, kind: &str) -> &'a Value {
    usage["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == kind)
        .unwrap_or_else(|| panic!("no {kind} item in {usage}"))
}

fn pick(entry: &Value) -> Value {
    json!([{ "id": entry["id"], "token": entry["token"] }])
}

/// Everything a cleanup must leave: threads, attachments, active logs, indexes, keys, worktrees and
/// the temp folder.
fn assert_live_state_intact(env: &Env) {
    for rel in [
        "threads/t1/events.jsonl",
        "blobs/b1.bin",
        "logs/host.jsonl",
        "tmp/scratch/a.tmp",
        "cards.sqlite",
        "search.sqlite",
        "mcp-keys/k1.json",
        "worktrees/w1/file.txt",
        "misc.txt",
    ] {
        assert!(env.path(rel).exists(), "{rel} must survive storage.clean");
    }
}

#[tokio::test]
async fn usage_reports_every_kind_and_only_offers_rotated_logs() {
    let env = Env::start().await;
    let (_tid, token) = env.thread("usage", RuntimeMode::FullAccess).await;
    let answer = env
        .call(&token, "storage.usage", json!({"rescan": true}))
        .await;
    let usage = value(&answer);
    assert_eq!(item(usage, ROTATED)["state"], "removable");
    assert_eq!(item(usage, ROTATED)["selected"], true);
    assert_eq!(kind(usage, "threads")["state"], "protected");
    assert_eq!(kind(usage, "blobs")["state"], "protected");
    assert_eq!(kind(usage, "mcp_keys")["state"], "protected");
    assert_eq!(kind(usage, "temp")["state"], "needs_attention");
    assert_eq!(kind(usage, "worktrees")["state"], "report_only");
    for entry in usage["items"].as_array().unwrap() {
        if entry["state"] == "removable" {
            assert_eq!(entry["kind"], "rotated_logs", "{entry}");
        }
    }
    // Unknown arguments are refused (no host routing, no buckets).
    let bad = env
        .call(&token, "storage.usage", json!({"host": "peer"}))
        .await;
    assert_eq!(bad["status"], "error", "{bad}");
    env.shutdown().await;
}

#[tokio::test]
async fn dry_run_and_refused_items_delete_nothing_and_ask_nobody() {
    let env = Env::start().await;
    let (tid, token) = env.thread("dry", RuntimeMode::FullAccess).await;
    let usage = value(
        &env.call(&token, "storage.usage", json!({"rescan": true}))
            .await,
    )
    .clone();

    // The default is a dry run: a preview of the default selection.
    let preview = env
        .call(&token, "storage.clean", json!({"clientRequestId": "dry-1"}))
        .await;
    let preview = value(&preview);
    assert_eq!(preview["kind"], "preview");
    assert!(
        preview["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == ROTATED)
    );
    let named = env
        .call(
            &token,
            "storage.clean",
            json!({"items": pick(item(&usage, ROTATED)), "clientRequestId": "dry-2"}),
        )
        .await;
    assert_eq!(value(&named)["kind"], "preview");
    assert!(env.path("logs/stalls.ndjson.old").exists());

    // Protected, attention and report-only items are refused before any approval card.
    for k in [
        "threads",
        "blobs",
        "logs",
        "temp",
        "mcp_keys",
        "worktrees",
        "cards_index",
    ] {
        let refused = env
            .call(
                &token,
                "storage.clean",
                json!({"items": pick(kind(&usage, k)), "dryRun": false, "clientRequestId": format!("k-{k}")}),
            )
            .await;
        assert_eq!(refused["status"], "error", "{k}: {refused}");
        assert_eq!(
            refused["error"]["reason"], "item_not_removable",
            "{k}: {refused}"
        );
    }
    // A stale token, a deletion without items or without a key: refused too.
    let stale = env
        .call(
            &token,
            "storage.clean",
            json!({"items": [{"id": ROTATED, "token": "0".repeat(64)}], "dryRun": false, "clientRequestId": "k-stale"}),
        )
        .await;
    assert_eq!(stale["error"]["reason"], "stale_token", "{stale}");
    let no_items = env
        .call(
            &token,
            "storage.clean",
            json!({"dryRun": false, "clientRequestId": "k-none"}),
        )
        .await;
    assert_eq!(no_items["status"], "error", "{no_items}");
    let no_key = env
        .call(
            &token,
            "storage.clean",
            json!({"items": pick(item(&usage, ROTATED)), "dryRun": false}),
        )
        .await;
    assert_eq!(no_key["status"], "error", "{no_key}");

    assert!(
        env.approvals(&tid).is_empty(),
        "nobody may be asked for refused items"
    );
    assert!(env.path("logs/stalls.ndjson.old").exists());
    assert_live_state_intact(&env);
    env.shutdown().await;
}

#[tokio::test]
async fn deletion_waits_for_a_persons_approval_of_this_exact_call() {
    let env = Env::start().await;
    let (tid, token) = env.thread("clean", RuntimeMode::Auto).await;
    let usage = value(
        &env.call(&token, "storage.usage", json!({"rescan": true}))
            .await,
    )
    .clone();
    let args = json!({"items": pick(item(&usage, ROTATED)), "dryRun": false, "clientRequestId": "clean-1"});

    let first = env.call(&token, "storage.clean", args.clone()).await;
    assert_eq!(first["status"], "needs_human", "{first}");
    assert_eq!(first["handoff"]["targetPath"], "storage.clean");
    let handoff = first["handoff"]["handoffId"].as_str().unwrap().to_owned();
    assert!(
        env.path("logs/stalls.ndjson.old").exists(),
        "nothing goes before approval"
    );
    let opened = env
        .approvals(&tid)
        .into_iter()
        .find(|o| o.request_id.as_str() == handoff)
        .expect("approval card");
    let context = opened.context.clone().unwrap_or_default();
    assert!(
        context.contains("stalls.ndjson.old"),
        "the card names the path: {context}"
    );
    match &opened.item.as_ref().unwrap().body {
        TurnItemBody::ApprovalRequest { options, .. } => assert_eq!(
            options
                .as_ref()
                .unwrap()
                .iter()
                .map(|o| o.decision.clone())
                .collect::<Vec<_>>(),
            vec![ApprovalDecision::Accept, ApprovalDecision::Decline],
            "never Always allow"
        ),
        other => panic!("expected an approval card, got {other:?}"),
    }

    // The approval covers this call only: another key asks again.
    let other_key = env
        .call(
            &token,
            "storage.clean",
            json!({"items": pick(item(&usage, ROTATED)), "dryRun": false, "clientRequestId": "clean-2"}),
        )
        .await;
    assert_eq!(other_key["status"], "needs_human", "{other_key}");
    assert_ne!(other_key["handoff"]["handoffId"], handoff.as_str());

    env.resolve(&tid, &handoff, RequestOutcome::Accept).await;
    let done = env.call(&token, "storage.clean", args.clone()).await;
    let done = value(&done).clone();
    assert_eq!(done["kind"], "cleaned", "{done}");
    assert_eq!(done["results"][0]["id"], ROTATED);
    assert_eq!(done["results"][0]["outcome"], "removed");
    assert!(!env.path("logs/stalls.ndjson.old").exists());
    assert!(
        env.path("logs/host.jsonl.1").exists(),
        "only the approved file goes"
    );
    assert_live_state_intact(&env);

    // A retry with the same key replays the outcome; it does not delete again.
    let replay = env.call(&token, "storage.clean", args).await;
    assert_eq!(value(&replay)["kind"], "cleaned", "{replay}");
    // The deleted file is gone from the scan, so a new key is refused before anyone is asked.
    let gone = env
        .call(
            &token,
            "storage.clean",
            json!({"items": pick(item(&usage, ROTATED)), "dryRun": false, "clientRequestId": "clean-3"}),
        )
        .await;
    assert_eq!(gone["error"]["reason"], "item_not_found", "{gone}");
    env.shutdown().await;
}

/// The gate of machine.decommission is inside its handler, so the router must not keep the pending
/// answer under the call's key.
#[tokio::test]
async fn an_approved_decommission_runs_on_the_retry_with_the_same_key() {
    let env = Env::start().await;
    let (tid, token) = env.thread("retire", RuntimeMode::FullAccess).await;
    let this = env.host.this_machine().unwrap();
    let args = json!({
        "nodeId": this.node_id, "confirm": this.node_id, "dryRun": false,
        "clientRequestId": "retire-1",
    });
    let path = "machine.decommission";
    let asked = env.call(&token, path, args.clone()).await;
    assert_eq!(asked["status"], "needs_human", "{asked}");
    let handoff = asked["handoff"]["handoffId"].as_str().unwrap().to_owned();
    let again = env.call(&token, path, args.clone()).await;
    assert_eq!(again["handoff"]["handoffId"], handoff.as_str(), "{again}");
    let cards = env.approvals(&tid);
    assert_eq!(cards.len(), 1);
    assert!(
        cards[0].summary.contains(&this.name),
        "{}",
        cards[0].summary
    );
    let text = cards[0].context.as_deref().unwrap_or_default();
    assert!(
        text.contains("active runs") && !text.contains("leaveMesh"),
        "{text}"
    );

    env.resolve(&tid, &handoff, RequestOutcome::Accept).await;
    let ran = env.call(&token, path, args).await;
    assert_eq!(ran["error"]["reason"], "cannot_decommission_self", "{ran}");
    assert_eq!(env.approvals(&tid).len(), 1);
    env.shutdown().await;
}

#[tokio::test]
async fn a_declined_approval_or_a_file_changed_after_approval_deletes_nothing() {
    let env = Env::start().await;
    let (tid, token) = env.thread("decline", RuntimeMode::Auto).await;
    let usage = value(
        &env.call(&token, "storage.usage", json!({"rescan": true}))
            .await,
    )
    .clone();

    let declined_args = json!({"items": pick(item(&usage, ROTATED)), "dryRun": false, "clientRequestId": "decline-1"});
    let first = env
        .call(&token, "storage.clean", declined_args.clone())
        .await;
    let handoff = first["handoff"]["handoffId"].as_str().unwrap().to_owned();
    env.resolve(&tid, &handoff, RequestOutcome::Decline).await;
    let declined = env.call(&token, "storage.clean", declined_args).await;
    assert_eq!(
        declined["error"]["reason"], "capability_denied",
        "{declined}"
    );
    assert!(env.path("logs/stalls.ndjson.old").exists());

    // Approved, then the file is rewritten before the call runs: skipped, kept.
    let changed_args = json!({"items": pick(item(&usage, "rotated_logs:logs/host.jsonl.1")), "dryRun": false, "clientRequestId": "changed-1"});
    let first = env
        .call(&token, "storage.clean", changed_args.clone())
        .await;
    let handoff = first["handoff"]["handoffId"].as_str().unwrap().to_owned();
    env.resolve(&tid, &handoff, RequestOutcome::Accept).await;
    std::fs::write(
        env.path("logs/host.jsonl.1"),
        "written after approval, longer\n",
    )
    .unwrap();
    let skipped = env.call(&token, "storage.clean", changed_args).await;
    let skipped = value(&skipped).clone();
    assert_eq!(
        skipped["results"][0]["outcome"], "skipped_changed",
        "{skipped}"
    );
    assert_eq!(skipped["freedBytes"], 0);
    assert!(env.path("logs/host.jsonl.1").exists());
    assert_live_state_intact(&env);
    env.shutdown().await;
}

fn open_host(dir: &Path, generation: u64) -> Host {
    let store: Arc<dyn goat2_host::store::ThreadStore> = Arc::new(LaneAStore::open(dir).unwrap().0);
    let opts = HostOptions::new(
        dir.to_path_buf(),
        generation,
        "secret".into(),
        dir.display().to_string(),
    )
    .with_worktree_runtime(std::sync::Arc::new(
        goat2_host::worktree::WorktreeRuntimeDispatch,
    ));
    Host::open_with_factories(
        opts,
        store,
        BTreeMap::new(),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn host_storage_consent_ticket_survives_restart_across_host_generations() {
    let dir = tempfile::tempdir().unwrap();
    seed_data_dir(dir.path());

    // Generation 1: open host, scan storage, issue and approve a consent ticket.
    let host1 = open_host(dir.path(), 1);
    let guard1 = host1
        .diagnostics()
        .expect("host1 diagnostics must initialize")
        .storage()
        .clone();
    let report1 = guard1.scan();
    let rotated = report1
        .items
        .iter()
        .find(|i| i.id == "rotated_logs:logs/host.jsonl.1")
        .expect("seeded rotated log must be found")
        .clone();
    let selection = vec![StorageCleanSelection {
        id: rotated.id.clone(),
        token: rotated.token.clone(),
    }];
    let ticket =
        match guard1.request_or_execute(false, Some(selection.clone()), None, "agent", None) {
            StorageCompactionOutcome::NeedsConsent { ticket } => ticket,
            other => panic!("expected NeedsConsent, got {other:?}"),
        };
    assert!(
        !ticket.environment_id.starts_with("local-gen-"),
        "diagnostics environment_id must be persistent, not generation-ephemeral: {}",
        ticket.environment_id
    );
    let persisted_env_id = goat2_fleet::identity::device_id(dir.path(), || {
        panic!("environment-id must already exist")
    })
    .unwrap();
    assert_eq!(ticket.environment_id, persisted_env_id);
    guard1.approve_ticket(&ticket.approval_id).unwrap();
    drop(guard1);
    host1.shutdown().await;
    drop(host1);

    // Generation 2: the persisted approved ticket validates and executes.
    let host2 = open_host(dir.path(), 2);
    let guard2 = host2
        .diagnostics()
        .expect("host2 diagnostics must initialize")
        .storage()
        .clone();
    let outcome = guard2.request_or_execute(
        false,
        Some(selection),
        Some(&ticket.approval_id),
        "agent",
        None,
    );
    assert!(
        matches!(outcome, StorageCompactionOutcome::Executed { .. }),
        "persisted ticket must succeed after host restart across generations, got: {outcome:?}"
    );
    assert!(!dir.path().join("logs/host.jsonl.1").exists());
    drop(guard2);
    host2.shutdown().await;
}
