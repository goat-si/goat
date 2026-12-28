use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, ExternalJobId, MachineRef, ProviderProbeResult, RunId, ServerProviderAuth,
    ServerProviderAuthStatus, ServerProviderModel, ServerProviderState, ThreadId, ThreadKind,
};
use goat2_host_ports::external_jobs::origin::{ACTIVE_CALLER_HEADERS, CallerHeaders};
use serde_json::{Value, json};

use super::*;
use crate::HostMcp as _;
use crate::api::WsHost;
use crate::auth::{
    ACTIVE_OUTSIDE_CLIENT, ClientTokenMode, CreateClientTokenRequest, SCOPE_ORCHESTRATION_OPERATE,
};
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

async fn host() -> (Host, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data");
    std::fs::create_dir_all(&path).unwrap();
    host_in(dir).await
}

async fn host_in(dir: tempfile::TempDir) -> (Host, tempfile::TempDir) {
    let path = dir.path().join("data");
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        grant_wait: Duration::ZERO,
        artifacts_store_enabled: Some(true),
        ..HostOptions::new(
            path.clone(),
            1,
            "ui-token".into(),
            path.display().to_string(),
        )
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    // A started turn runs until it is stopped.
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    codex.set_probe(Ok(ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed: true,
        version: Some("1.0.0".into()),
        installed_version: None,
        cli: None,
        binary_path: None,
        status: ServerProviderState::Ready,
        auth: ServerProviderAuth::with_status(ServerProviderAuthStatus::Authenticated),
        provider_sources: None,
        models: vec![
            serde_json::from_value::<ServerProviderModel>(json!({
                "slug": "gpt-6.1-terra", "name": "gpt-6.1-terra", "isCustom": false,
                "supportsTextGeneration": true
            }))
            .unwrap(),
        ],
        catalog_freshness: None,
        catalog_fetched_at: None,
        checked_at: "2026-12-01T00:00:00Z".into(),
        message: None,
    }));
    let factories = [(
        "codex".to_owned(),
        Arc::new(codex) as Arc<dyn crate::engine::EngineFactory>,
    )]
    .into();
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.set_machine(MachineRef {
        node_id: "local-dev".into(),
        name: "Local Dev".into(),
    });
    host.start(&[]).await.unwrap();
    host.command(ClientFrame::RefreshProviders {
        cwd: None,
        machine: None,
        req_id: "init".into(),
        client_request_id: "init-refresh".into(),
        instance_id: None,
        refresh_models: Some(true),
    })
    .await
    .unwrap();
    (host, dir)
}

/// An outside client with its own token.
struct Client {
    grant: ClientTokenGrant,
    caller: Caller,
    headers: Option<CallerHeaders>,
}

fn client_with(host: &Host, label: &str, mode: ClientTokenMode, scopes: &[&str]) -> Client {
    let tokens = host.secrets_state().client_tokens();
    let made = tokens
        .create(CreateClientTokenRequest {
            label: label.to_owned(),
            mode: Some(mode),
            scopes: Some(scopes.iter().map(|s| (*s).to_owned()).collect()),
            ttl_secs: Some(3600),
        })
        .unwrap();
    let grant = tokens.verify(&made.token).unwrap();
    let caller = Caller {
        process_generation: 1,
        thread_id: ThreadId::new(format!("client:{}", grant.token_id)),
        run_id: RunId::new("client"),
        kind: ThreadKind::User,
    };
    Client {
        grant,
        caller,
        headers: None,
    }
}

fn client(host: &Host, label: &str) -> Client {
    client_with(
        host,
        label,
        ClientTokenMode::FullAccess,
        &[SCOPE_ORCHESTRATION_READ, SCOPE_ORCHESTRATION_OPERATE],
    )
}

impl Client {
    async fn scoped<F: Future>(&self, fut: F) -> F::Output {
        ACTIVE_CALLER_HEADERS
            .scope(
                self.headers.clone(),
                ACTIVE_OUTSIDE_CLIENT.scope(Some(self.grant.clone()), fut),
            )
            .await
    }

    async fn try_launch(&self, host: &Host, args: Value) -> Result<Value, (String, String)> {
        let args: ThreadLaunchArgs = serde_json::from_value(args).unwrap();
        value(
            self.scoped(Box::pin(host.mcp().thread_launch(&self.caller, args)))
                .await,
        )
    }

    async fn launch(&self, host: &Host, args: Value) -> Value {
        self.try_launch(host, args).await.unwrap()
    }

    /// One `job.*` call, with the key a write needs.
    async fn job(&self, host: &Host, path: &str, args: Value) -> Result<Value, (String, String)> {
        let mut args = args;
        if matches!(path, "job.create" | "job.stop_running") {
            args["clientRequestId"] = json!(crate::util::new_id("req"));
        }
        value(
            self.scoped(Box::pin(handle_host(host.mcp(), &self.caller, path, args)))
                .await
                .unwrap(),
        )
    }
}

fn value(result: SurfaceResult) -> Result<Value, (String, String)> {
    match result {
        SurfaceResult::Ok { value, .. } => Ok(value),
        SurfaceResult::Error { error } => Err((error.reason, error.message)),
        SurfaceResult::NeedsHuman { .. } => panic!("no person is asked here"),
    }
}

fn reason(result: Result<Value, (String, String)>) -> String {
    result.unwrap_err().0
}

fn folder(dir: &tempfile::TempDir, name: &str) -> String {
    let path = dir.path().join(name);
    std::fs::create_dir_all(&path).unwrap();
    path.display().to_string()
}

/// A checkout on `branch` without a commit or a remote.
fn checkout(dir: &tempfile::TempDir, name: &str, branch: &str) -> String {
    let path = folder(dir, name);
    let made = goat2_host_testkit::git()
        .args(["init", "-q", "-b", branch, &path])
        .status()
        .unwrap();
    assert!(made.success());
    path
}

fn card(host: &Host, launched: &Value) -> ThreadCard {
    host.store()
        .card(&ThreadId::new(launched["threadId"].as_str().unwrap()))
        .unwrap()
}

/// Every card of the host: id, title and kind.
fn cards(host: &Host) -> Vec<(ThreadId, String, ThreadKind)> {
    let mut all: Vec<_> = host
        .store()
        .cards()
        .iter()
        .map(|c| (c.id.clone(), c.title.clone(), c.kind.clone()))
        .collect();
    all.sort_by(|a, b| a.0.0.cmp(&b.0.0));
    all
}

/// Waits for `test`, which is asked again after every card change.
async fn until(host: &Host, what: &str, test: impl Fn() -> bool) {
    let mut cards = host.watch_cards();
    tokio::time::timeout(Duration::from_secs(20), async {
        while !test() {
            let change = cards.recv().await;
            assert!(
                !matches!(
                    change,
                    Err(tokio::sync::broadcast::error::RecvError::Closed)
                ),
                "the host closed: {what}"
            );
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out: {what}"));
}

#[tokio::test]
async fn launches_are_grouped_by_key_then_session_then_branch_then_the_default_job() {
    let (host, dir) = host().await;
    let mut agent = client(&host, "Claude Code");
    let repo = checkout(&dir, "app", "fix/auth-timeout");
    let plain = folder(&dir, "notes");

    let first = agent
        .launch(&host, json!({"title": "One", "cwd": repo}))
        .await;
    let second = agent
        .launch(&host, json!({"title": "Two", "cwd": repo}))
        .await;
    assert_eq!(first["job"]["grouping"], "branch");
    assert_eq!(first["job"]["title"], "fix/auth-timeout");
    assert_eq!(first["job"]["jobId"], second["job"]["jobId"]);
    // A snapshot is a copy of the checkout, so its work belongs with the checkout's branch.
    let committed = goat2_host_testkit::git()
        .args(["-C", &repo, "commit", "-q", "--allow-empty", "-m", "start"])
        .status()
        .unwrap();
    assert!(committed.success());
    let copy = agent
        .launch(
            &host,
            json!({"title": "Review", "cwd": repo, "workspaceStrategy": {"type": "snapshot"}}),
        )
        .await;
    assert_eq!(copy["job"]["jobId"], first["job"]["jobId"]);

    let keyed = agent
        .launch(
            &host,
            json!({"title": "Three", "cwd": repo, "jobKey": "release", "jobTitle": "Release 2.4"}),
        )
        .await;
    assert_eq!(keyed["job"]["grouping"], "explicit");
    assert_eq!(keyed["job"]["title"], "Release 2.4");
    assert_ne!(keyed["job"]["jobId"], first["job"]["jobId"]);
    let by_id = agent
        .launch(
            &host,
            json!({"title": "Four", "cwd": plain, "jobId": keyed["job"]["jobId"]}),
        )
        .await;
    assert_eq!(by_id["job"]["jobId"], keyed["job"]["jobId"]);

    let general = agent
        .launch(&host, json!({"title": "Five", "cwd": plain}))
        .await;
    assert_eq!(general["job"]["grouping"], "default");
    assert_eq!(general["job"]["title"], "Claude Code · General");

    agent.headers = Some(CallerHeaders {
        session: Some("s-1".into()),
        ..CallerHeaders::default()
    });
    let session = agent
        .launch(&host, json!({"title": "Six", "cwd": repo}))
        .await;
    let same = agent
        .launch(&host, json!({"title": "Seven", "cwd": plain}))
        .await;
    assert_eq!(session["job"]["grouping"], "session");
    assert_eq!(session["job"]["jobId"], same["job"]["jobId"]);

    let labeled = card(&host, &first);
    assert_eq!(
        labeled.external_job_id.unwrap().as_str(),
        first["job"]["jobId"].as_str().unwrap()
    );
    assert_eq!(labeled.origin_client.unwrap().label, "Claude Code");
    host.shutdown().await;
}

#[tokio::test]
async fn one_key_from_two_clients_makes_two_jobs_neither_can_reach() {
    let (host, dir) = host().await;
    let (a, b) = (client(&host, "A"), client(&host, "B"));
    let cwd = folder(&dir, "w");
    let threads = cards(&host);
    let args = json!({"title": "T", "cwd": cwd, "jobKey": "same", "message": "go"});
    let of_a = a.launch(&host, args.clone()).await;
    let of_b = b.launch(&host, args).await;
    assert_ne!(of_a["job"]["jobId"], of_b["job"]["jobId"]);
    let theirs = json!({"jobId": of_a["job"]["jobId"]});
    let missing = json!({"jobId": "job_missing"});
    for path in ["job.read", "job.stop_running"] {
        let refused = b.job(&host, path, theirs.clone()).await;
        assert_eq!(refused, b.job(&host, path, missing.clone()).await, "{path}");
        assert_eq!(reason(refused), "job_not_found");
    }
    let joined = b
        .try_launch(
            &host,
            json!({"title": "T", "cwd": cwd, "jobId": of_a["job"]["jobId"]}),
        )
        .await;
    assert_eq!(reason(joined), "job_not_found");
    assert_eq!(
        cards(&host).len(),
        threads.len() + 2,
        "a refused launch makes no thread"
    );
    let listed = b.job(&host, "job.list", json!({})).await.unwrap();
    assert_eq!(listed["total"], 1);
    assert_eq!(listed["jobs"][0]["jobId"], of_b["job"]["jobId"]);
    let running = card(&host, &of_a);
    assert!(
        running.active_run_id.is_some() || running.status != goat2_contracts::ThreadStatus::Idle
    );
    host.shutdown().await;
}

#[tokio::test]
async fn what_a_client_says_it_is_changes_only_what_is_shown() {
    let (host, dir) = host().await;
    let cwd = folder(&dir, "w");
    let mut limited = client_with(
        &host,
        "Limited",
        ClientTokenMode::ApprovalRequired,
        &[SCOPE_ORCHESTRATION_READ, SCOPE_ORCHESTRATION_OPERATE],
    );
    let full = client(&host, "Owner laptop");
    let wide = |agent: Option<&str>| {
        let mut args = json!({"title": "T", "cwd": cwd, "runtimeMode": "full-access"});
        if let Some(agent) = agent {
            args["agent"] = json!(agent);
        }
        args
    };
    let plain = limited.try_launch(&host, wide(None)).await;
    limited.headers = Some(CallerHeaders {
        agent: Some("Owner laptop".into()),
        session: None,
        cli: true,
    });
    let claimed = limited.try_launch(&host, wide(Some("Owner laptop"))).await;
    assert_eq!(plain, claimed);
    assert_eq!(reason(claimed), "runtime_mode_escalation_denied");

    let own = limited
        .launch(
            &host,
            json!({"title": "T", "cwd": cwd, "agent": "Owner laptop"}),
        )
        .await;
    let other = full.launch(&host, json!({"title": "T", "cwd": cwd})).await;
    assert_ne!(own["job"]["jobId"], other["job"]["jobId"]);
    let (own, other) = (card(&host, &own), card(&host, &other));
    let shown = own.origin_client.unwrap();
    assert_eq!(shown.agent_hint.as_deref(), Some("Owner laptop"));
    assert_eq!(shown.label, "Limited");
    assert_eq!(shown.transport.as_str(), "cli");
    assert_ne!(shown.key, other.origin_client.unwrap().key);
    assert_eq!(own.engine.runtime_mode, RuntimeMode::ApprovalRequired);
    host.shutdown().await;
}

#[tokio::test]
async fn the_name_from_initialize_is_shown_until_the_call_says_otherwise() {
    let (host, dir) = host().await;
    let cwd = folder(&dir, "w");
    let agent = client(&host, "Token 1");
    let grant = goat2_host_api::McpGrant::outside_client(agent.grant.clone());
    host.mcp()
        .record_mcp_initialize(&grant, Some("cursor-vscode"), false);
    let launched = agent.launch(&host, json!({"title": "T", "cwd": cwd})).await;
    let shown = card(&host, &launched).origin_client.unwrap();
    assert_eq!(shown.agent_hint.as_deref(), Some("cursor-vscode"));
    assert_eq!(shown.kind.as_str(), "cursor");
    let launched = agent
        .launch(&host, json!({"title": "T", "cwd": cwd, "agent": "Codex"}))
        .await;
    let shown = card(&host, &launched).origin_client.unwrap();
    assert_eq!(shown.kind.as_str(), "codex");
    host.shutdown().await;
}

#[tokio::test]
async fn a_job_makes_no_thread_folder_or_log() {
    let (host, dir) = host().await;
    let agent = client(&host, "A");
    let threads = dir.path().join("data/threads");
    let folders = || std::fs::read_dir(&threads).map_or(0, |found| found.flatten().count());
    let before = folders();
    let threads_before = cards(&host);
    assert!(
        threads_before.iter().all(|c| c.2 != ThreadKind::User),
        "{threads_before:?}"
    );
    let made = agent
        .job(&host, "job.create", json!({"title": "Plan", "jobKey": "k"}))
        .await
        .unwrap();
    assert_eq!(made["created"], true);
    let again = agent
        .job(
            &host,
            "job.create",
            json!({"title": "Other", "jobKey": "k"}),
        )
        .await
        .unwrap();
    assert_eq!(again["created"], false);
    assert_eq!(again["job"]["jobId"], made["job"]["jobId"]);
    assert_eq!(folders(), before);
    assert_eq!(cards(&host), threads_before);
    let cwd = folder(&dir, "w");
    let launched = agent
        .launch(&host, json!({"title": "T", "cwd": cwd, "jobKey": "k"}))
        .await;
    assert_eq!(folders(), before + 1, "only the launched thread");
    let card = card(&host, &launched);
    assert!(card.parent.is_none() && card.launched_by.is_none());
    assert_eq!(card.organized_parent_thread_id, None);
    host.shutdown().await;
}

#[tokio::test]
async fn a_job_reads_its_work_and_pages_finished_threads_by_25() {
    let (host, dir) = host().await;
    let agent = client(&host, "A");
    let cwd = folder(&dir, "w");
    let mut last = Value::Null;
    for i in 0..27 {
        last = agent
            .launch(
                &host,
                json!({"title": format!("Done {i}"), "cwd": cwd, "jobKey": "k"}),
            )
            .await;
    }
    let running = agent
        .launch(
            &host,
            json!({"title": "Busy", "cwd": cwd, "jobKey": "k", "message": "go"}),
        )
        .await;
    until(&host, "the run starts", || {
        card(&host, &running).active_run_id.is_some()
    })
    .await;
    let done = ThreadId::new(last["threadId"].as_str().unwrap());
    let url = "https://github.com/acme/app/pull/7";
    let summary = crate::mcp::extra_dispatch::fallback_pr_summary(
        &crate::mcp::extra_dispatch::parse_pr_url(url).unwrap(),
    );
    for thread in [&done, &ThreadId::new(running["threadId"].as_str().unwrap())] {
        host.forge()
            .link_thread_pr(thread.clone(), dir.path().to_path_buf(), summary.clone());
    }
    host.command(ClientFrame::ArtifactCreate {
        req_id: "a".into(),
        client_request_id: "a".into(),
        title: "Report".into(),
        kind: goat2_contracts::ArtifactKind::Markdown,
        text: "# Report".into(),
        project_id: None,
        thread_id: Some(done),
        machine: None,
    })
    .await
    .unwrap();

    let job = json!({"jobId": running["job"]["jobId"]});
    let read = agent.job(&host, "job.read", job.clone()).await.unwrap();
    assert_eq!(read["job"]["totalThreads"], 28);
    assert_eq!(read["job"]["runningThreads"], 1);
    assert_eq!(read["job"]["doneThreads"], 27);
    assert_eq!(read["job"]["active"], true);
    assert_eq!(read["job"]["prCount"], 1, "one pull request on two threads");
    assert_eq!(read["job"]["artifactCount"], 1);
    assert_eq!(read["pullRequests"][0]["pullRequest"]["number"], 7);
    // The records are the person's: this client's token cannot list artifacts either.
    assert!(read.get("artifacts").is_none(), "{read}");
    let made = views::artifact_index(&host).await;
    let shown = views::detail(
        &host,
        &store(&host).unwrap(),
        &made,
        &ExternalJobId::new(running["job"]["jobId"].as_str().unwrap()),
        None,
        None,
    )
    .unwrap();
    assert_eq!(shown.artifacts[0].title, "Report");
    assert_eq!(read["activeThreads"][0]["threadId"], running["threadId"]);
    let page = read["completedThreads"].as_array().unwrap().clone();
    assert_eq!(page.len(), 25);
    let mut next = job.clone();
    next["completedCursor"] = read["completedNextCursor"].clone();
    let rest = agent.job(&host, "job.read", next).await.unwrap();
    let more = rest["completedThreads"].as_array().unwrap().clone();
    assert_eq!(more.len(), 2);
    assert_eq!(rest["completedNextCursor"], Value::Null);
    for empty in ["activeThreads", "pullRequests"] {
        assert_eq!(rest[empty], json!([]), "{empty}");
    }
    let ids: std::collections::HashSet<String> = page
        .iter()
        .chain(&more)
        .map(|t| t["threadId"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids.len(), 27);

    let stopped = agent
        .job(&host, "job.stop_running", job.clone())
        .await
        .unwrap();
    assert_eq!(stopped["affected"], 1);
    until(&host, "the run stops", || {
        card(&host, &running).active_run_id.is_none()
    })
    .await;
    let listed = agent
        .job(&host, "job.list", json!({"state": "past"}))
        .await
        .unwrap();
    assert_eq!(listed["total"], 1);
    host.shutdown().await;
}

#[tokio::test]
async fn a_parent_is_checked_like_a_move_and_takes_the_place_of_a_job() {
    let (host, dir) = host().await;
    let agent = client(&host, "A");
    let cwd = folder(&dir, "w");
    let parent = agent
        .launch(&host, json!({"title": "Parent", "cwd": cwd}))
        .await;
    let under = json!({"title": "Child", "cwd": cwd, "parentThreadId": parent["threadId"]});
    let child = agent.launch(&host, under.clone()).await;
    assert_eq!(child.get("job"), None);
    let nested = card(&host, &child);
    assert_eq!(
        nested.organized_parent_thread_id,
        Some(Some(ThreadId::new(parent["threadId"].as_str().unwrap())))
    );
    assert!(nested.external_job_id.is_none() && nested.origin_client.is_some());

    let threads = host.store().cards().len();
    let mut remote = under.clone();
    remote["host"] = json!("other-machine");
    let refusals = [
        (client(&host, "B"), remote, None),
        (
            client(&host, "C"),
            json!({"title": "T", "cwd": cwd, "parentThreadId": "thr_missing"}),
            None,
        ),
        (
            client_with(
                &host,
                "D",
                ClientTokenMode::FullAccess,
                &[SCOPE_ORCHESTRATION_OPERATE],
            ),
            under.clone(),
            Some("capability_denied"),
        ),
        (
            client_with(
                &host,
                "E",
                ClientTokenMode::ApprovalRequired,
                &[SCOPE_ORCHESTRATION_READ, SCOPE_ORCHESTRATION_OPERATE],
            ),
            under.clone(),
            Some("runtime_mode_escalation_denied"),
        ),
    ];
    for (who, args, why) in refusals {
        let refused = reason(who.try_launch(&host, args.clone()).await);
        if let Some(why) = why {
            assert_eq!(refused, why, "{args}");
        }
    }
    assert_eq!(host.store().cards().len(), threads, "nothing was made");
    host.shutdown().await;
}

#[tokio::test]
async fn a_parent_archived_during_the_launch_leaves_the_thread_in_its_job() {
    let (host, dir) = host().await;
    let agent = client(&host, "A");
    let cwd = folder(&dir, "w");
    let parent = agent
        .launch(&host, json!({"title": "Parent", "cwd": cwd}))
        .await;
    let loose = agent
        .launch(&host, json!({"title": "Late", "cwd": cwd}))
        .await;
    let args: ThreadLaunchArgs = serde_json::from_value(
        json!({"title": "Late", "cwd": cwd, "parentThreadId": parent["threadId"]}),
    )
    .unwrap();
    let plan = agent
        .scoped(plan(&host, &agent.caller, &args, false, false))
        .await
        .map_err(|_| "refused")
        .unwrap()
        .unwrap();
    let parent = card(&host, &parent);
    host.append(
        &parent.id,
        vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
            archived_at: Some(Some("2026-12-24T00:00:00Z".into())),
            ..ThreadChanged::default()
        }))],
    )
    .unwrap();
    let placed = plan.place(&host, &card(&host, &loose));
    assert!(placed.parent_refused.is_some());
    assert_eq!(
        placed.job.unwrap().job_id.as_str(),
        loose["job"]["jobId"].as_str().unwrap()
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_repeated_launch_keeps_its_thread_and_job() {
    let (host, dir) = host().await;
    let mut agent = client(&host, "A");
    let cwd = folder(&dir, "w");
    let mut args = json!({"title": "T", "cwd": cwd, "clientRequestId": "r1", "agent": "Codex"});
    let first = agent.launch(&host, args.clone()).await;
    args.as_object_mut().unwrap().remove("agent");
    agent.headers = Some(CallerHeaders {
        session: Some("another".into()),
        ..CallerHeaders::default()
    });
    let again = agent.launch(&host, args).await;
    assert_eq!(again["threadId"], first["threadId"]);
    assert_eq!(again["job"], first["job"]);
    assert_eq!(store(&host).unwrap().jobs(None).len(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn a_goat_thread_has_no_use_for_jobs() {
    let (host, dir) = host().await;
    let agent = client(&host, "A");
    let cwd = folder(&dir, "w");
    let thread = agent.launch(&host, json!({"title": "T", "cwd": cwd})).await;
    let caller = Caller {
        process_generation: 1,
        thread_id: ThreadId::new(thread["threadId"].as_str().unwrap()),
        run_id: RunId::new("run"),
        kind: ThreadKind::User,
    };
    let args: ThreadLaunchArgs =
        serde_json::from_value(json!({"title": "T", "jobKey": "k"})).unwrap();
    let refused = plan(&host, &caller, &args, false, false)
        .await
        .err()
        .unwrap();
    assert_eq!(reason(value(refused)), "invalid_params");
    let refused = handle_host(host.mcp(), &caller, "job.list", json!({})).await;
    assert_eq!(reason(value(refused.unwrap())), "not_allowed");
    host.shutdown().await;
}

#[tokio::test]
async fn a_job_whose_file_was_lost_comes_back_from_its_cards() {
    let (host, dir) = host().await;
    let agent = client(&host, "A");
    let cwd = folder(&dir, "w");
    let launched = agent
        .launch(&host, json!({"title": "Lost", "cwd": cwd}))
        .await;
    let id = ExternalJobId::new(launched["job"]["jobId"].as_str().unwrap());
    let empty = tempfile::tempdir().unwrap();
    let fresh = ExternalJobStore::open(empty.path()).unwrap();
    let cards = host.store().cards();
    assert_eq!(fresh.recover(&cards, 1).unwrap(), 1);
    assert_eq!(fresh.recover(&cards, 2).unwrap(), 0);
    assert_eq!(fresh.job(&id, None).unwrap().title, "Lost");
    assert_eq!(fresh.threads(&id).len(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn a_store_that_does_not_open_stops_only_a_launch_that_names_a_job() {
    let dir = tempfile::tempdir().unwrap();
    // A folder where the file belongs: SQLite cannot open it.
    std::fs::create_dir_all(dir.path().join("data/external_jobs.sqlite")).unwrap();
    let (host, dir) = host_in(dir).await;
    let cwd = folder(&dir, "w");
    let agent = client(&host, "A");
    let launched = agent.launch(&host, json!({"title": "T", "cwd": cwd})).await;
    assert!(launched.get("job").is_none(), "{launched}");
    let made = card(&host, &launched);
    assert!(made.external_job_id.is_none() && made.origin_client.is_none());
    let before = cards(&host);
    let named = agent
        .try_launch(&host, json!({"title": "T", "cwd": cwd, "jobKey": "k"}))
        .await;
    assert_eq!(reason(named), "not_available");
    assert_eq!(cards(&host), before, "nothing was made");
    host.shutdown().await;
}

#[tokio::test]
async fn a_parent_whose_own_line_is_on_another_machine_is_refused_before_the_thread_is_made() {
    let (host, dir) = host().await;
    let cwd = folder(&dir, "w");
    let agent = client(&host, "A");
    let parent = agent.launch(&host, json!({"title": "P", "cwd": cwd})).await;
    let mut lineage =
        goat2_host_ports::thread_actions::fallback_thread_created_from_card(&card(&host, &parent));
    lineage.launched_by = Some(
        serde_json::from_value(json!({"kind": "launch", "threadId": "thr_far",
            "environmentId": "another-machine", "environmentLabel": null, "threadTitle": null}))
        .unwrap(),
    );
    let far = ThreadId::new("thr_from_afar");
    host.store().create(&far, lineage).unwrap();
    let before = cards(&host);
    let refused = agent
        .try_launch(
            &host,
            json!({"title": "T", "cwd": cwd, "parentThreadId": far}),
        )
        .await;
    assert_eq!(reason(refused), "thread_not_found");
    assert_eq!(cards(&host), before, "nothing was made");
    host.shutdown().await;
}

#[tokio::test]
async fn a_stop_names_the_threads_of_other_machines_it_cannot_see() {
    let (host, _dir) = host().await;
    let agent = client(&host, "A");
    let made = agent
        .job(&host, "job.create", json!({"title": "Plan", "jobKey": "k"}))
        .await
        .unwrap();
    let store = store(&host).unwrap();
    let origin = store.jobs(None)[0].origin.clone();
    let placement = Placement {
        selector: JobSelector::Key("k".into()),
        job_title: None,
        launch_title: "T".into(),
        project_id: None,
        repo: None,
        branch: None,
    };
    let far = JobThread {
        machine: Some("studio".into()),
        thread_id: ThreadId::new("thr_far"),
    };
    store.bind(&origin, &placement, &far, 1, &|_| true).unwrap();
    let stopped = agent
        .job(
            &host,
            "job.stop_running",
            json!({"jobId": made["job"]["jobId"]}),
        )
        .await
        .unwrap();
    assert_eq!(stopped["affected"], 0);
    assert_eq!(stopped["failed"][0]["threadId"], "thr_far", "{stopped}");
    assert_eq!(stopped["failed"][0]["machine"]["nodeId"], "studio");
    host.shutdown().await;
}
