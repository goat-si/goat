//! Pull request tools on a thread whose folder is not a checkout on this host: an empty, relative
//! or other-OS path (a thread started on another machine). Links never store such a path, reads by
//! an explicit pull request run from the host's own credential context, and a watch that fails to
//! start leaves no link or watch behind.

use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};

use goat2_contracts::{PullRequestState, RuntimeMode, ThreadEnvMode, ThreadId, ThreadWorkspace};
use serde_json::{Value, json};

use super::test_support::*;
use super::*;
use crate::forge::protocol::{PullRequestActivity, PullRequestCheck, PullRequestDetail};

const NUMBER: u32 = 7;
const FETCHED_TITLE: &str = "Fetched from the forge";

fn url() -> String {
    format!("https://github.com/acme/repo/pull/{NUMBER}")
}

/// An absolute folder in this OS's own form that does not exist on this host, as a thread from
/// another machine of the same OS carries.
fn absent_folder() -> String {
    std::env::temp_dir()
        .join(crate::util::new_id("absent-checkout"))
        .join("repo")
        .display()
        .to_string()
}

/// Folders a thread may carry that are not a folder on this host: relative, another OS's form, or
/// absolute but absent here.
fn foreign_cwds() -> Vec<String> {
    let mut cwds = vec!["repo/x".to_owned(), absent_folder()];
    #[cfg(unix)]
    cwds.push(r"C:\Users\x\repo".to_owned());
    #[cfg(windows)]
    cwds.push("/home/x/repo".to_owned());
    cwds
}

/// A forge double that answers one pull request and records the folder of every read.
#[derive(Clone)]
struct Forge {
    state: Arc<StdMutex<PullRequestState>>,
    cwds: Arc<StdMutex<Vec<PathBuf>>>,
}

impl Forge {
    fn new(state: PullRequestState) -> Self {
        Self {
            state: Arc::new(StdMutex::new(state)),
            cwds: Arc::default(),
        }
    }
    fn cwds(&self) -> Vec<PathBuf> {
        self.cwds.lock().unwrap().clone()
    }
    fn detail(&self, pr: &crate::forge::PullRequestRef) -> PullRequestDetail {
        self.cwds.lock().unwrap().push(pr.cwd.clone());
        let mut summary = fallback_pr_summary(&parse_pr_url(&url()).unwrap());
        summary.title = FETCHED_TITLE.into();
        summary.state = self.state.lock().unwrap().clone();
        PullRequestDetail {
            merge_queue: None,
            merge_queue_removal: None,
            closing_issues: None,
            summary,
            body: None,
            head_sha: Some("abc".into()),
            reviewers: None,
            checks: Some(vec![PullRequestCheck {
                name: "build".into(),
                status: "pending".into(),
                description: None,
                url: None,
                required: Some(true),
                placeholder: None,
            }]),
            merge_state_status: None,
            behind_by: None,
            merge_capabilities: None,
            maintainer_can_modify: None,
            can_edit_maintainer_edits: None,
        }
    }
}

#[async_trait::async_trait]
impl crate::forge::ForgeBackend for Forge {
    async fn read_pull_request(
        &self,
        pr: &crate::forge::PullRequestRef,
    ) -> Result<PullRequestSummary, crate::forge::ForgeBackendError> {
        Ok(self.detail(pr).summary)
    }
    async fn read_detail(
        &self,
        pr: &crate::forge::PullRequestRef,
    ) -> Result<PullRequestDetail, crate::forge::ForgeBackendError> {
        Ok(self.detail(pr))
    }
    async fn read_activity(
        &self,
        pr: &crate::forge::PullRequestRef,
    ) -> Result<PullRequestActivity, crate::forge::ForgeBackendError> {
        self.cwds.lock().unwrap().push(pr.cwd.clone());
        Ok(PullRequestActivity {
            comments: vec![],
            comments_truncated: false,
            review_threads_truncated: false,
            viewer: "agent".into(),
            check_runs: vec![],
        })
    }
}

fn config(forge: &Forge) -> crate::forge::host::ForgeHostConfig {
    crate::forge::host::ForgeHostConfig {
        service: Some(crate::forge::ForgeService::new(Arc::new(forge.clone()))),
        ..Default::default()
    }
}

/// A checkout folder beside (never equal to) the host's data folder.
fn checkout(dir: &tempfile::TempDir) -> String {
    let path = dir.path().join("checkout");
    std::fs::create_dir_all(&path).unwrap();
    path.display().to_string()
}

/// A full-access thread started in the host's scratch folder, then moved to the given root.
async fn thread_in(
    host: &Host,
    codex: &crate::engine::fake::FakeEngine,
    key: &str,
    start_cwd: &str,
    root: Option<&str>,
) -> (ThreadId, Caller) {
    let (tid, caller) =
        start_thread_with_mode(host, codex, key, start_cwd, RuntimeMode::FullAccess).await;
    if let Some(root) = root {
        host.append(
            &tid,
            vec![crate::worktree::wiring::workspace_changed(
                ThreadWorkspace {
                    mode: ThreadEnvMode::Local,
                    root: root.into(),
                    worktree_path: None,
                    branch: None,
                    base_ref: None,
                    managed: false,
                    preparation: None,
                    note: None,
                    repository: None,
                    same_repository: None,
                },
            )],
        )
        .unwrap();
        let card = host.store().card(&tid).unwrap();
        assert_eq!(card.resolved_cwd(), root, "the thread now reports {root:?}");
    }
    (tid, caller)
}

fn persisted_links(host: &Host) -> Value {
    match std::fs::read(host.options().data_dir.join(PR_LINKS_FILE)) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(err) => panic!("pr-links.json: {err}"),
    }
}

fn persisted_watches(host: &Host) -> Value {
    match std::fs::read(host.options().data_dir.join("pr-watches.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => json!([]),
        Err(err) => panic!("pr-watches.json: {err}"),
    }
}

#[tokio::test]
async fn link_from_a_foreign_thread_folder_stores_only_a_local_absolute_folder() {
    for (index, foreign) in foreign_cwds().into_iter().enumerate() {
        let forge = Forge::new(PullRequestState::Open);
        let (host, codex, dir) = make_host_with_forge(None, None, Some(config(&forge))).await;
        let start = checkout(&dir);
        let (tid, caller) = thread_in(
            &host,
            &codex,
            &format!("link-{index}"),
            &start,
            Some(&foreign),
        )
        .await;

        let res = handle_host(&host, &caller, "pull_request.link", json!({ "url": url() }))
            .await
            .unwrap();
        assert!(res.is_ok(), "{foreign:?}: link must succeed, got {res:?}");

        let data_dir = host.options().data_dir.clone();
        let (cwd, summary) = lookup_linked_pr(&host, &tid).await.unwrap().unwrap();
        assert_eq!(
            cwd, data_dir,
            "{foreign:?}: the link keeps the host's own credential context, never the foreign folder"
        );
        assert_eq!(
            summary.title, FETCHED_TITLE,
            "{foreign:?}: the link reads the pull request through the host's credentials"
        );
        let stored = persisted_links(&host);
        let entry = &stored[tid.as_str()][0];
        assert_eq!(
            entry["cwd"].as_str().map(PathBuf::from),
            Some(data_dir.clone()),
            "{foreign:?}: pr-links.json must not store the foreign folder: {stored}"
        );
        assert!(
            forge.cwds().iter().all(|cwd| cwd == &data_dir),
            "{foreign:?}: every forge read runs from the host context: {:?}",
            forge.cwds()
        );
        host.shutdown().await;
    }
}

#[tokio::test]
async fn explicit_url_reads_from_a_foreign_thread_folder_use_the_host_context() {
    for (index, foreign) in foreign_cwds().into_iter().enumerate() {
        let forge = Forge::new(PullRequestState::Open);
        let (host, codex, dir) = make_host_with_forge(None, None, Some(config(&forge))).await;
        let start = checkout(&dir);
        let (tid, caller) = thread_in(
            &host,
            &codex,
            &format!("read-{index}"),
            &start,
            Some(&foreign),
        )
        .await;

        for path in [
            "pull_request.read",
            "pull_request.checks",
            "pull_request.activity",
        ] {
            let res = handle_host(&host, &caller, path, json!({ "url": url() }))
                .await
                .unwrap();
            assert!(res.is_ok(), "{foreign:?}: {path} must succeed, got {res:?}");
        }
        let data_dir = host.options().data_dir.clone();
        let cwds = forge.cwds();
        assert!(
            !cwds.is_empty() && cwds.iter().all(|cwd| cwd == &data_dir),
            "{foreign:?}: reads run from the host context: {cwds:?}"
        );
        assert!(
            host.forge().linked_thread_prs(&tid).is_empty(),
            "{foreign:?}: a read links nothing"
        );
        host.shutdown().await;
    }
}

#[tokio::test]
async fn explicit_url_reads_skip_a_link_that_stored_an_unusable_folder() {
    let stored: Vec<String> = ["".to_owned(), "repo/x".to_owned(), absent_folder()]
        .into_iter()
        .chain(cfg!(unix).then(|| r"C:\Users\x\repo".to_owned()))
        .collect();
    for (index, bad) in stored.into_iter().enumerate() {
        for thread_is_local in [true, false] {
            let forge = Forge::new(PullRequestState::Open);
            let (host, codex, dir) = make_host_with_forge(None, None, Some(config(&forge))).await;
            let start = checkout(&dir);
            let root = (!thread_is_local).then_some("repo/y");
            let (tid, caller) = thread_in(
                &host,
                &codex,
                &format!("stale-{index}-{thread_is_local}"),
                &start,
                root,
            )
            .await;
            // A link written before links checked their folder.
            let summary = fallback_pr_summary(&parse_pr_url(&url()).unwrap());
            host.forge()
                .try_link_thread_pr(tid.clone(), PathBuf::from(&bad), summary)
                .unwrap();

            for path in [
                "pull_request.read",
                "pull_request.checks",
                "pull_request.activity",
            ] {
                let res = handle_host(&host, &caller, path, json!({ "url": url() }))
                    .await
                    .unwrap();
                assert!(
                    res.is_ok(),
                    "{bad:?} (thread local: {thread_is_local}): {path} must succeed, got {res:?}"
                );
            }
            let expected = if thread_is_local {
                PathBuf::from(&start)
            } else {
                host.options().data_dir.clone()
            };
            let cwds = forge.cwds();
            assert!(
                !cwds.is_empty() && cwds.iter().all(|cwd| cwd == &expected),
                "{bad:?} (thread local: {thread_is_local}): reads run from {expected:?}: {cwds:?}"
            );
            host.shutdown().await;
        }
    }
}

#[tokio::test]
async fn watch_from_a_foreign_thread_folder_starts_from_the_host_context() {
    for (index, foreign) in foreign_cwds().into_iter().enumerate() {
        let forge = Forge::new(PullRequestState::Open);
        let (host, codex, dir) = make_host_with_forge(None, None, Some(config(&forge))).await;
        let start = checkout(&dir);
        let (tid, caller) = thread_in(
            &host,
            &codex,
            &format!("watch-{index}"),
            &start,
            Some(&foreign),
        )
        .await;

        let res = handle_host(
            &host,
            &caller,
            "pull_request.watch",
            json!({ "url": url() }),
        )
        .await
        .unwrap();
        assert!(res.is_ok(), "{foreign:?}: watch must start, got {res:?}");

        let data_dir = host.options().data_dir.clone();
        let watches = persisted_watches(&host);
        assert_eq!(
            watches.as_array().map(Vec::len),
            Some(1),
            "{foreign:?}: {watches}"
        );
        assert_eq!(
            watches[0]["cwd"].as_str().map(PathBuf::from),
            Some(data_dir.clone()),
            "{foreign:?}: the watch polls from the host context: {watches}"
        );
        let links = host.forge().linked_thread_prs(&tid);
        assert_eq!(links.len(), 1, "{foreign:?}");
        assert_eq!(links[0].cwd, data_dir, "{foreign:?}");
        host.shutdown().await;
    }
}

#[tokio::test]
async fn a_watch_that_fails_to_start_leaves_no_link_and_no_watch() {
    let forge = Forge::new(PullRequestState::Closed);
    let (host, codex, dir) = make_host_with_forge(None, None, Some(config(&forge))).await;
    let start = checkout(&dir);
    let (tid, caller) = thread_in(&host, &codex, "watch-closed", &start, None).await;

    let res = handle_host(
        &host,
        &caller,
        "pull_request.watch",
        json!({ "url": url() }),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            res,
            SurfaceResult::Error { ref error } if error.reason == "pull_request_watch_failed"
        ),
        "a closed pull request cannot be watched, got {res:?}"
    );
    assert!(
        host.forge().linked_thread_prs(&tid).is_empty(),
        "a refused watch must not leave a link: {:?}",
        host.forge().linked_thread_prs(&tid)
    );
    let links = persisted_links(&host);
    assert!(
        links.get(tid.as_str()).is_none(),
        "a refused watch must not write pr-links.json: {links}"
    );
    let watches = persisted_watches(&host);
    assert_eq!(watches, json!([]), "no watch is stored: {watches}");

    // Once the pull request is open again, the same call links and watches it.
    *forge.state.lock().unwrap() = PullRequestState::Open;
    let res = handle_host(
        &host,
        &caller,
        "pull_request.watch",
        json!({ "url": url() }),
    )
    .await
    .unwrap();
    assert!(res.is_ok(), "{res:?}");
    assert_eq!(host.forge().linked_thread_prs(&tid).len(), 1);
    assert_eq!(
        persisted_links(&host)[tid.as_str()]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    assert_eq!(persisted_watches(&host).as_array().map(Vec::len), Some(1));
    host.shutdown().await;
}

/// A second checkout folder beside the host's data folder.
fn checkout_named(dir: &tempfile::TempDir, name: &str) -> String {
    let path = dir.path().join(name);
    std::fs::create_dir_all(&path).unwrap();
    path.display().to_string()
}

fn watch_failures(host: &Host) -> Vec<(u64, bool)> {
    persisted_watches(host)
        .as_array()
        .unwrap()
        .iter()
        .map(|w| {
            (
                w["failures"].as_u64().unwrap_or_default(),
                w["pending"]["ended"].as_bool().unwrap_or(false),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_legacy_watch_folder_never_stops_the_watches_of_its_pull_request() {
    let legacy: Vec<String> = ["repo/x".to_owned(), absent_folder()]
        .into_iter()
        .chain(cfg!(unix).then(|| r"C:\Users\x\repo".to_owned()))
        .collect();
    for (index, bad) in legacy.into_iter().enumerate() {
        let forge = Forge::new(PullRequestState::Open);
        let (host, codex, dir) = make_host_with_forge(None, None, Some(config(&forge))).await;
        let first = checkout_named(&dir, "first");
        let second = checkout_named(&dir, "second");
        let (_, caller_a) =
            thread_in(&host, &codex, &format!("legacy-a-{index}"), &first, None).await;
        let (_, caller_b) =
            thread_in(&host, &codex, &format!("legacy-b-{index}"), &second, None).await;
        for caller in [&caller_a, &caller_b] {
            let res = handle_host(&host, caller, "pull_request.watch", json!({ "url": url() }))
                .await
                .unwrap();
            assert!(res.is_ok(), "{res:?}");
        }
        // A watch file written before watches checked their folder: the first watch of the
        // pull request's group holds a folder that is not on this host.
        let file = host.options().data_dir.join("pr-watches.json");
        let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved.as_array().map(Vec::len), Some(2));
        saved[0]["cwd"] = json!(bad);
        std::fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();

        let start = chrono::Utc::now().timestamp_millis();
        // More sweeps than the read failure limit, each past any retry delay.
        for round in 0..10_i64 {
            let swept = crate::core::pr_watch::sweep_at(&host, start + round * 3_600_000).await;
            assert_eq!(
                watch_failures(&host),
                vec![(0, false), (0, false)],
                "{bad:?} round {round}: no watch of the group fails or stops ({swept:?}): {}",
                persisted_watches(&host)
            );
            assert_eq!(swept, Ok(()), "{bad:?} round {round}");
        }
        assert!(
            !forge.cwds().is_empty() && forge.cwds().iter().all(|cwd| cwd.is_dir()),
            "{bad:?}: every read runs from a folder on this host: {:?}",
            forge.cwds()
        );
        host.shutdown().await;
    }
}

async fn ui_watch(host: &Host, tid: &ThreadId) -> Result<(), String> {
    let pr = parse_pr_url(&url()).unwrap();
    host.command(goat2_contracts::ClientFrame::WatchThreadPullRequest {
        req_id: "ui-watch".into(),
        client_request_id: crate::util::new_id("ui-watch"),
        thread_id: tid.clone(),
        pull_request: goat2_contracts::PullRequestRef {
            host: pr.host,
            repository: pr.repository,
            number: pr.number,
        },
        watching: true,
        url: Some(url()),
        machine: None,
    })
    .await
    .map(|_| ())
    .map_err(|err| format!("{err:?}"))
}

#[tokio::test]
async fn ui_watch_from_a_foreign_thread_folder_starts_from_the_host_context() {
    for (index, foreign) in foreign_cwds().into_iter().enumerate() {
        let forge = Forge::new(PullRequestState::Open);
        let (host, codex, dir) = make_host_with_forge(None, None, Some(config(&forge))).await;
        let start = checkout(&dir);
        let (tid, _) = thread_in(
            &host,
            &codex,
            &format!("ui-watch-{index}"),
            &start,
            Some(&foreign),
        )
        .await;

        let res = ui_watch(&host, &tid).await;
        assert!(
            res.is_ok(),
            "{foreign:?}: the UI watch must start, got {res:?}"
        );

        let data_dir = host.options().data_dir.clone();
        let watches = persisted_watches(&host);
        assert_eq!(
            watches[0]["cwd"].as_str().map(PathBuf::from),
            Some(data_dir.clone()),
            "{foreign:?}: {watches}"
        );
        let links = host.forge().linked_thread_prs(&tid);
        assert_eq!(links.len(), 1, "{foreign:?}");
        assert_eq!(links[0].cwd, data_dir, "{foreign:?}");
        host.shutdown().await;
    }
}

/// Where a watch start is made to fail.
#[derive(Clone, Copy, Debug)]
enum Boundary {
    /// thread-prs.json, written by the forge.
    ThreadPrs,
    /// pr-links.json, the MCP link file.
    PrLinks,
    /// pr-watches.json, the watch itself.
    Watches,
}

fn break_write(host: &Host, boundary: Boundary) {
    let data_dir = host.options().data_dir.clone();
    match boundary {
        // A folder in the file's place makes the forge's atomic rename fail.
        Boundary::ThreadPrs => {
            let blocker = data_dir.join("thread-prs.json");
            std::fs::create_dir_all(blocker.join("blocked")).unwrap();
        }
        Boundary::PrLinks => {
            crate::core::pr_watch::write_faults::fail_next(&data_dir.join(PR_LINKS_FILE))
        }
        Boundary::Watches => {
            crate::core::pr_watch::write_faults::fail_next(&data_dir.join("pr-watches.json"))
        }
    }
}

fn assert_nothing_linked_or_watched(host: &Host, tid: &ThreadId, case: &str) {
    assert!(
        host.forge().linked_thread_prs(tid).is_empty(),
        "{case}: no link stays in memory: {:?}",
        host.forge().linked_thread_prs(tid)
    );
    let thread_prs = host.options().data_dir.join("thread-prs.json");
    if thread_prs.is_file() {
        let saved: Value = serde_json::from_slice(&std::fs::read(&thread_prs).unwrap()).unwrap();
        let visible = saved[tid.as_str()]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter(|entry| entry["dismissed"].as_bool() != Some(true))
                    .count()
            })
            .unwrap_or_default();
        assert_eq!(visible, 0, "{case}: thread-prs.json keeps no link: {saved}");
    }
    let links = persisted_links(host);
    assert!(
        links
            .get(tid.as_str())
            .is_none_or(|list| list.as_array().is_some_and(Vec::is_empty)),
        "{case}: pr-links.json keeps no link: {links}"
    );
    assert_eq!(
        persisted_watches(host),
        json!([]),
        "{case}: pr-watches.json keeps no watch"
    );
}

#[tokio::test]
async fn a_watch_start_that_fails_at_any_write_leaves_no_link_or_watch() {
    for boundary in [Boundary::ThreadPrs, Boundary::PrLinks, Boundary::Watches] {
        let forge = Forge::new(PullRequestState::Open);
        let (host, codex, dir) = make_host_with_forge(None, None, Some(config(&forge))).await;
        let start = checkout(&dir);
        let (tid, caller) =
            thread_in(&host, &codex, &format!("fault-{boundary:?}"), &start, None).await;
        break_write(&host, boundary);

        let res = handle_host(
            &host,
            &caller,
            "pull_request.watch",
            json!({ "url": url() }),
        )
        .await
        .unwrap();
        assert!(
            matches!(res, SurfaceResult::Error { .. }),
            "{boundary:?}: the watch must report the failed write, got {res:?}"
        );
        assert_nothing_linked_or_watched(&host, &tid, &format!("{boundary:?}"));
        host.shutdown().await;
    }
}

#[tokio::test]
async fn a_ui_watch_whose_watch_write_fails_leaves_no_link() {
    let forge = Forge::new(PullRequestState::Open);
    let (host, codex, dir) = make_host_with_forge(None, None, Some(config(&forge))).await;
    let start = checkout(&dir);
    let (tid, _) = thread_in(&host, &codex, "ui-fault", &start, None).await;
    break_write(&host, Boundary::Watches);

    let res = ui_watch(&host, &tid).await;
    assert!(res.is_err(), "the UI watch must report the failed write");
    assert_nothing_linked_or_watched(&host, &tid, "ui watch");
    host.shutdown().await;
}

#[tokio::test]
async fn pull_request_link_writes_its_link_file_under_the_watch_lock() {
    // A watch start takes back its own link file write when its watch write fails; a link whose
    // file write could land between those two steps would be taken back with it.
    let forge = Forge::new(PullRequestState::Open);
    let (host, codex, dir) = make_host_with_forge(None, None, Some(config(&forge))).await;
    let start = checkout(&dir);
    let (tid, caller) = thread_in(&host, &codex, "link-under-lock", &start, None).await;
    let gate = crate::core::pr_watch::write_faults::gate_next(
        &host.options().data_dir.join(PR_LINKS_FILE),
    );
    let link = tokio::spawn({
        let host = host.clone();
        let caller = caller.clone();
        async move {
            handle_host(&host, &caller, "pull_request.link", json!({ "url": url() }))
                .await
                .unwrap()
        }
    });
    let entered = gate.entered;
    tokio::task::spawn_blocking(move || entered.recv())
        .await
        .unwrap()
        .expect("the link reached its file write");
    let held = host.forge_state().try_lock_pr_watch().is_err();
    gate.release.send(false).unwrap();
    let res = link.await.unwrap();
    assert!(res.is_ok(), "{res:?}");
    assert!(
        held,
        "pull_request.link must hold pr_watch_lock while it writes pr-links.json"
    );
    assert_eq!(
        persisted_links(&host)[tid.as_str()]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    host.shutdown().await;
}

#[tokio::test]
async fn an_unlink_while_a_watch_starts_is_never_reversed() {
    let forge = Forge::new(PullRequestState::Open);
    let (host, codex, dir) = make_host_with_forge(None, None, Some(config(&forge))).await;
    let start = checkout(&dir);
    let (tid, caller) = thread_in(&host, &codex, "unlink-during-watch", &start, None).await;
    // Pause the watch after it decided to add a new link and before it reads the pull request. A
    // link or unlink while that read is in flight invalidates the read and fails the watch, so
    // this is the window where a reversed unlink could happen.
    let (entered, release) = crate::core::pr_watch::write_faults::pause_next(
        "register.before_snapshot",
        &host.options().data_dir,
    );
    let watch = tokio::spawn({
        let host = host.clone();
        let caller = caller.clone();
        async move {
            handle_host(
                &host,
                &caller,
                "pull_request.watch",
                json!({ "url": url() }),
            )
            .await
            .unwrap()
        }
    });
    entered.notified().await;
    let linked = handle_host(&host, &caller, "pull_request.link", json!({ "url": url() }))
        .await
        .unwrap();
    assert!(linked.is_ok(), "{linked:?}");
    let parsed = parse_pr_url(&url()).unwrap();
    let pr = goat2_contracts::PullRequestRef {
        host: parsed.host.clone(),
        repository: parsed.repository.clone(),
        number: parsed.number,
    };
    crate::core::pr_watch::unlink_thread_pr_and_unwatch(&host, &tid, &pr)
        .await
        .unwrap();
    assert!(
        host.forge()
            .is_pr_dismissed(&tid, &pr.host, &pr.repository, pr.number)
    );
    release.notify_one();

    let res = watch.await.unwrap();
    assert!(
        matches!(res, SurfaceResult::Error { .. }),
        "the watch must not start over the newer unlink, got {res:?}"
    );
    assert!(
        host.forge()
            .is_pr_dismissed(&tid, &pr.host, &pr.repository, pr.number),
        "the unlink tombstone stays"
    );
    assert!(host.forge().linked_thread_prs(&tid).is_empty());
    assert_eq!(persisted_watches(&host), json!([]));
    host.shutdown().await;
}

#[tokio::test]
async fn stalled_watch_folders_are_probed_together() {
    // Each folder check can take up to the folder probe bound; checked one after the other, many
    // stalled folders would hold up every watch for their sum.
    let forge = Forge::new(PullRequestState::Open);
    let (host, codex, dir) = make_host_with_forge(None, None, Some(config(&forge))).await;
    let slow_a = checkout_named(&dir, "slow-a");
    let slow_b = checkout_named(&dir, "slow-b");
    let fine = checkout_named(&dir, "fine");
    for (key, folder) in [("slow-a", &slow_a), ("slow-b", &slow_b), ("fine", &fine)] {
        let (_, caller) = thread_in(&host, &codex, key, folder, None).await;
        let res = handle_host(
            &host,
            &caller,
            "pull_request.watch",
            json!({ "url": url() }),
        )
        .await
        .unwrap();
        assert!(res.is_ok(), "{res:?}");
    }
    let reads_before = forge.cwds().len();
    let (entered_a, release_a) = crate::core::pr_watch::write_faults::pause_next(
        "sweep.place",
        std::path::Path::new(&slow_a),
    );
    let (entered_b, release_b) = crate::core::pr_watch::write_faults::pause_next(
        "sweep.place",
        std::path::Path::new(&slow_b),
    );
    let sweep = tokio::spawn({
        let host = host.clone();
        async move {
            crate::core::pr_watch::sweep_at(&host, chrono::Utc::now().timestamp_millis()).await
        }
    });
    // A paused clock jumps ahead whenever nothing else can run, so a second check that only
    // starts after the first one finished times out here at once.
    tokio::time::pause();
    let together = tokio::time::timeout(std::time::Duration::from_secs(60), async {
        entered_a.notified().await;
        entered_b.notified().await;
    })
    .await;
    tokio::time::resume();
    release_a.notify_one();
    release_b.notify_one();
    let swept = sweep.await.unwrap();
    assert!(
        together.is_ok(),
        "both stalled folders must be checked at the same time, not one after the other"
    );
    assert_eq!(swept, Ok(()));
    assert!(
        forge.cwds().len() > reads_before,
        "the watches are read once the folder checks answered"
    );
    host.shutdown().await;
}
