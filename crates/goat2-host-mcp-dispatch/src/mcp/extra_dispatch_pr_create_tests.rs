//! Offline calls through the MCP router, durable receipts and real link stores.
use super::test_support::*;
use super::*;
use crate::api::McpGrant;
use crate::forge::git_actions::{CreatePrInput, ForgePrDriver, GitActionError};
use std::sync::Arc;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const URL: &str = "https://github.com/acme/repo/pull/17";

#[derive(Default)]
struct Driver {
    writes: Mutex<Vec<CreatePrInput>>,
    existing: bool,
    fail: Option<&'static str>,
}

fn summary() -> PullRequestSummary {
    let mut pr = fallback_pr_summary(&parse_pr_url(URL).unwrap());
    pr.head_branch = "topic".into();
    pr.base_branch = "main".into();
    pr
}

#[async_trait::async_trait]
impl ForgePrDriver for Driver {
    async fn remote_branch_sha(
        &self,
        _: &Path,
        repo: &str,
        branch: &str,
    ) -> Result<Option<String>, GitActionError> {
        assert_eq!(repo, "github.com/acme/repo");
        Ok((branch != "missing").then(|| SHA.into()))
    }

    async fn check_ready(&self, _: &Path) -> Result<(), GitActionError> {
        Ok(())
    }

    async fn find_open_pr(
        &self,
        _: &Path,
        _: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        panic!("must look up the exact pair")
    }

    async fn find_open_pr_for_base(
        &self,
        _: &Path,
        head: &str,
        base: &str,
        base_remote: &str,
        head_remote: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        assert_eq!((base_remote, head_remote), ("origin", "origin"));
        Ok((self.existing && (head, base) == ("topic", "main")).then(summary))
    }

    async fn create_pr(
        &self,
        _: &Path,
        input: CreatePrInput,
    ) -> Result<PullRequestSummary, GitActionError> {
        self.writes.lock().unwrap().push(input);
        match self.fail {
            Some(message) => Err(GitActionError::ForgeFailed(message.into())),
            None => Ok(summary()),
        }
    }
}

fn git(dir: &Path, args: &[&str]) {
    let mut cmd = goat2_host_testkit::git();
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    assert!(
        cmd.current_dir(dir)
            .args(args)
            .output()
            .unwrap()
            .status
            .success()
    );
}

struct Fixture {
    host: Host,
    grant: McpGrant,
    dir: tempfile::TempDir,
    driver: Arc<Driver>,
    _engine: crate::engine::fake::FakeEngine,
}

impl Fixture {
    async fn new(mode: RuntimeMode, driver: Driver) -> Self {
        let driver = Arc::new(driver);
        let config = crate::forge::host::ForgeHostConfig {
            pr_driver: Some(driver.clone()),
            ..Default::default()
        };
        let (host, engine, dir) = make_host_with_forge(None, None, Some(config)).await;
        let root = dir.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "-b", "topic"]);
        git(
            &root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-m",
                "initial",
            ],
        );
        git(
            &root,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/acme/repo.git",
            ],
        );
        git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(
            &root,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        let (thread_id, caller) = start_thread_with_mode(
            &host,
            &engine,
            "pr-create",
            &root.display().to_string(),
            mode,
        )
        .await;
        let grant = McpGrant {
            thread_id,
            process_generation: caller.process_generation,
            host_generation: 1,
            model_id: None,
            screen_capable: false,
            driver_kind: Some("codex".into()),
            provider_instance_id: Some("codex".into()),
            code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
            agent_tool_listing: goat2_contracts::AgentToolListing::Core,
            client: None,
            aside_turn: None,
        };
        Self {
            host,
            grant,
            dir,
            driver,
            _engine: engine,
        }
    }

    async fn call(&self, args: Value) -> SurfaceResult {
        // A fresh router for every call excludes in-memory replays.
        let service =
            goat2_host_mcp::Service::for_test(Arc::new(crate::McpSurface(self.host.clone())));
        let breaker =
            goat2_host_mcp::circuit_breaker::McpCircuitBreaker::new(Default::default()).unwrap();
        service
            .call(&breaker, self.grant.clone(), "pull_request.create", args)
            .await
    }
}

fn args(key: &str) -> Value {
    json!({"title":"Fix drift", "clientRequestId":key})
}

fn ok(res: &SurfaceResult) -> &Value {
    let SurfaceResult::Ok { value, .. } = res else {
        panic!("{res:?}")
    };
    value
}

fn refusal(res: SurfaceResult, reason: &str) -> SurfaceError {
    let SurfaceResult::Error { error } = res else {
        panic!("{res:?}")
    };
    assert_eq!(error.reason, reason, "{error:?}");
    error
}

#[tokio::test]
async fn creates_once_and_replays_even_when_detached() {
    let f = Fixture::new(RuntimeMode::FullAccess, Driver::default()).await;
    let res = f.call(args("one")).await;
    assert_eq!(ok(&res)["linked"], true);
    assert_eq!(ok(&res)["url"], URL);
    assert_eq!(
        lookup_linked_pr(&f.host, &f.grant.thread_id)
            .await
            .unwrap()
            .unwrap()
            .1
            .url,
        URL
    );
    git(&f.dir.path().join("repo"), &["checkout", "--detach"]);
    assert_eq!(res, f.call(args("one")).await);
    let mut changed = args("one");
    changed["body"] = json!("changed");
    refusal(f.call(changed).await, "invalid_request");
    refusal(f.call(args("two")).await, "detached_head");
    let writes = f.driver.writes.lock().unwrap();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].head_branch, "topic");
    assert_eq!(writes[0].base_branch, "main");
    assert_eq!(writes[0].expected_head_sha.as_deref(), Some(SHA));
    assert!(!writes[0].draft);
    assert!(writes[0].body.is_empty());
}

#[tokio::test]
async fn link_failure_is_a_replayable_success() {
    let f = Fixture::new(RuntimeMode::FullAccess, Driver::default()).await;
    std::fs::create_dir(f.dir.path().join(PR_LINKS_FILE)).unwrap();
    let res = f.call(args("link")).await;
    assert_eq!(ok(&res)["linked"], false);
    assert_eq!(ok(&res)["url"], URL);
    assert!(
        ok(&res)["linkError"]
            .as_str()
            .unwrap()
            .contains("pull_request.link")
    );
    assert_eq!(res, f.call(args("link")).await);
    assert_eq!(f.driver.writes.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn preconditions_make_no_writes() {
    let f = Fixture::new(
        RuntimeMode::FullAccess,
        Driver {
            existing: true,
            ..Default::default()
        },
    )
    .await;
    let error = refusal(f.call(args("exists")).await, "already_exists");
    let detail = error.details.unwrap();
    assert_eq!(detail["url"], URL);
    assert_eq!(detail["number"], 17);
    for (field, value, reason) in [
        ("head", "missing", "branch_not_pushed"),
        ("base", "missing", "base_not_found"),
        ("base", "topic", "invalid_params"),
        ("head", "--bad", "invalid_params"),
    ] {
        let mut call = args(&format!("{field}-{value}"));
        call[field] = json!(value);
        refusal(f.call(call).await, reason);
    }
    assert!(f.driver.writes.lock().unwrap().is_empty());
    let g = Fixture::new(RuntimeMode::FullAccess, Driver::default()).await;
    let mut call = args("stale");
    call["expectedHeadSha"] = json!("0".repeat(40));
    assert_eq!(
        refusal(g.call(call).await, "stale_head").code,
        ErrorCode::Conflict
    );
    assert!(g.driver.writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn approval_is_bound_and_handoff_releases_the_key() {
    let f = Fixture::new(RuntimeMode::ApprovalRequired, Driver::default()).await;
    let mut call = args("approval");
    call["link"] = json!(false);
    call["draft"] = json!(true);
    call["expectedHeadSha"] = json!(SHA);
    let SurfaceResult::NeedsHuman { handoff, .. } = f.call(call.clone()).await else {
        panic!("missing approval")
    };
    let id = RequestId::new(handoff.handoff_id.clone());
    f.host
        .append(
            &f.grant.thread_id,
            vec![LogEvent::RequestResolved(RequestResolved {
                request_id: id,
                outcome: RequestOutcome::Accept,
                option_id: None,
                text: None,
                answers: None,
            })],
        )
        .unwrap();
    let mut changed = call.clone();
    changed["title"] = json!("Changed title");
    assert!(matches!(
        f.call(changed).await,
        SurfaceResult::NeedsHuman { .. }
    ));
    assert!(f.driver.writes.lock().unwrap().is_empty());
    let done = f.call(call).await;
    assert_eq!(ok(&done)["linked"], false);
    assert!(ok(&done).get("linkError").is_none());
    assert!(f.driver.writes.lock().unwrap()[0].draft);
}

#[tokio::test]
async fn ambiguous_create_never_leaks_or_resends() {
    let f = Fixture::new(
        RuntimeMode::FullAccess,
        Driver {
            fail: Some("private diagnostic"),
            ..Default::default()
        },
    )
    .await;
    for _ in 0..2 {
        let res = f.call(args("lost")).await;
        assert!(
            matches!(&res, SurfaceResult::Error {error} if error.code == ErrorCode::UnknownOutcome && !error.retryable && error.message.contains("pull_request.list")),
            "{res:?}"
        );
        assert!(!format!("{res:?}").contains("private diagnostic"));
    }
    assert_eq!(f.driver.writes.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn invalid_inputs_and_cross_thread_calls_never_open_an_approval() {
    let f = Fixture::new(RuntimeMode::ApprovalRequired, Driver::default()).await;
    for bad in [
        json!({"title":" "}),
        json!({"title":"x".repeat(257)}),
        json!({"title":"ok\nspoof"}),
        json!({"clientRequestId":"  "}),
        json!({"body":"b".repeat(65_537)}),
        json!({"expectedHeadSha":"g".repeat(40)}),
        json!({"base":"a".repeat(256)}),
    ] {
        let mut call = args("invalid");
        call.as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        let res = f.call(call).await;
        assert!(
            matches!(&res,SurfaceResult::Error {error} if error.code == ErrorCode::InvalidRequest),
            "{res:?}"
        );
    }
    let (other, _) = start_thread_with_mode(
        &f.host,
        &f._engine,
        "other",
        &f.dir.path().display().to_string(),
        RuntimeMode::FullAccess,
    )
    .await;
    let mut call = args("unowned");
    call["threadId"] = json!(other);
    let denied = f.call(call).await;
    assert!(
        matches!(&denied,SurfaceResult::Error {error} if matches!(error.code,ErrorCode::PermissionDenied | ErrorCode::NotFound)),
        "{denied:?}"
    );
    assert!(f.driver.writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn fork_approval_discloses_the_pair_and_cannot_be_retargeted() {
    let f = Fixture::new(RuntimeMode::ApprovalRequired, Driver::default()).await;
    let root = f.dir.path().join("repo");
    git(
        &root,
        &[
            "remote",
            "add",
            "publish",
            "git@github.com:contributor/repo.git",
        ],
    );
    git(&root, &["config", "branch.topic.pushRemote", "publish"]);
    let SurfaceResult::NeedsHuman { handoff, .. } = f.call(args("fork")).await else {
        panic!("missing approval")
    };
    let id = RequestId::new(handoff.handoff_id);
    let lines = f.host.store().read_after(&f.grant.thread_id, 0).unwrap();
    let opened = lines
        .iter()
        .find_map(|line| match &line.event {
            LogEvent::RequestOpened(r) if r.request_id == id => Some(r),
            _ => None,
        })
        .unwrap();
    let detail = opened.context.as_deref().unwrap();
    for part in [
        "github.com/contributor/repo:topic",
        "github.com/acme/repo:main",
        "Maintainers",
        "Fix drift",
    ] {
        assert!(detail.contains(part), "{detail}");
    }
    f.host
        .append(
            &f.grant.thread_id,
            vec![LogEvent::RequestResolved(RequestResolved {
                request_id: id.clone(),
                outcome: RequestOutcome::Accept,
                option_id: None,
                text: None,
                answers: None,
            })],
        )
        .unwrap();
    git(
        &root,
        &[
            "remote",
            "set-url",
            "publish",
            "git@github.com:other/repo.git",
        ],
    );
    assert!(
        matches!(f.call(args("fork")).await,SurfaceResult::NeedsHuman {handoff,..} if handoff.handoff_id != id.as_str())
    );
    git(
        &root,
        &[
            "remote",
            "set-url",
            "publish",
            "git@other.example:other/repo.git",
        ],
    );
    refusal(f.call(args("cross")).await, "invalid_remote");
    assert!(f.driver.writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn missing_workspace_and_ambiguous_remotes_refuse_before_approval() {
    let f = Fixture::new(RuntimeMode::ApprovalRequired, Driver::default()).await;
    let root = f.dir.path().join("repo");
    git(
        &root,
        &[
            "remote",
            "set-url",
            "--add",
            "--push",
            "origin",
            "git@github.com:org/one.git",
        ],
    );
    git(
        &root,
        &[
            "remote",
            "set-url",
            "--add",
            "--push",
            "origin",
            "git@github.com:org/two.git",
        ],
    );
    refusal(f.call(args("ambiguous")).await, "invalid_remote");
    std::fs::rename(root.join(".git"), root.join("old-git")).unwrap();
    refusal(f.call(args("missing")).await, "not_a_repository");
    assert!(f.driver.writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_rejected_post_is_distinct_from_uncertainty() {
    for (message, reason) in [
        (crate::forge::host::PR_CREATE_FORBIDDEN, "forbidden"),
        (
            crate::forge::host::PR_CREATE_RATE_LIMIT,
            "forge_rate_limited",
        ),
    ] {
        let f = Fixture::new(
            RuntimeMode::FullAccess,
            Driver {
                fail: Some(message),
                ..Default::default()
            },
        )
        .await;
        let error = refusal(f.call(args("refusal")).await, reason);
        assert_eq!(error.retryable, reason == "forge_rate_limited");
        assert_eq!(f.driver.writes.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn optional_cwd_opens_pr_from_nested_repo_and_rejects_outside_workspace() {
    let driver = Arc::new(Driver::default());
    let config = crate::forge::host::ForgeHostConfig {
        pr_driver: Some(driver.clone()),
        ..Default::default()
    };
    let (host, engine, _data_dir) = make_host_with_forge(None, None, Some(config)).await;
    // Workspace is outside host `data_dir` (matching production where PrivateData blocks `.goat2`).
    let ws_dir = tempfile::tempdir().unwrap();
    let nested = ws_dir.path().join("nested-sub");
    std::fs::create_dir_all(&nested).unwrap();
    git(&nested, &["init", "-b", "main"]);
    git(&nested, &["config", "user.name", "Test"]);
    git(&nested, &["config", "user.email", "test@example.com"]);
    git(
        &nested,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/repo.git",
        ],
    );
    std::fs::write(nested.join("README.md"), "nested\n").unwrap();
    git(&nested, &["add", "."]);
    git(&nested, &["commit", "-m", "init"]);
    git(&nested, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&nested, &["checkout", "-b", "topic"]);
    std::fs::write(nested.join("README.md"), "changed\n").unwrap();
    git(&nested, &["add", "."]);
    git(&nested, &["commit", "-m", "change"]);

    let (thread_id, caller) = start_thread_with_mode(
        &host,
        &engine,
        "pr-create-nested",
        &ws_dir.path().display().to_string(),
        RuntimeMode::FullAccess,
    )
    .await;
    let grant = McpGrant {
        thread_id,
        process_generation: caller.process_generation,
        host_generation: 1,
        model_id: None,
        screen_capable: false,
        driver_kind: Some("codex".into()),
        provider_instance_id: Some("codex".into()),
        code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
        agent_tool_listing: goat2_contracts::AgentToolListing::Core,
        client: None,
        aside_turn: None,
    };
    let call = |payload: Value| {
        let host = host.clone();
        let grant = grant.clone();
        async move {
            let service = goat2_host_mcp::Service::for_test(Arc::new(crate::McpSurface(host)));
            let breaker =
                goat2_host_mcp::circuit_breaker::McpCircuitBreaker::new(Default::default())
                    .unwrap();
            service
                .call(&breaker, grant, "pull_request.create", payload)
                .await
        }
    };

    // Without cwd, parent workspace is not a git repo -> not_a_repository.
    refusal(call(args("no-cwd")).await, "not_a_repository");

    // Escape paths (outside dir, traversal) are refused fail-closed before touching forge.
    let outside = tempfile::tempdir().unwrap();
    let mut outside_args = args("outside-abs");
    outside_args["cwd"] = json!(outside.path().to_str().unwrap());
    refusal(call(outside_args).await, "cwd_outside_workspace");

    let mut traversal_args = args("traversal");
    traversal_args["cwd"] = json!("../escape");
    refusal(call(traversal_args).await, "invalid_params");
    assert!(driver.writes.lock().unwrap().is_empty());

    // Valid nested relative cwd inside thread workspace succeeds and targets github.com/acme/repo.
    let mut nested_args = args("nested-ok");
    nested_args["cwd"] = json!("nested-sub");
    nested_args["base"] = json!("main");
    let nested_res = call(nested_args).await;
    let created = ok(&nested_res);
    assert_eq!(created["linked"], true);
    let writes = driver.writes.lock().unwrap();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].head_branch, "topic");
    assert_eq!(
        writes[0].expected_base_repository.as_deref(),
        Some("github.com/acme/repo")
    );
}
