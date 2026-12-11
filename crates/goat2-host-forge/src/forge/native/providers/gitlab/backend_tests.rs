//! The native GitLab backend behind the router and `ForgeService`: selection, admission order and
//! the full dispatch path (credential checks, fence, host-side answer validation).

use std::{
    num::NonZeroU32,
    sync::{Arc, Mutex, atomic::AtomicBool},
};

use async_trait::async_trait;
use serde_json::json;

use super::testkit::{Fixture, TOKEN};
use super::{GitLabBackend, cli_auth::Glab};
use crate::forge::native::{
    NativeContext, NativeForgeBackend, NativeProvider, NativeSelection, Route, RouterForgeBackend,
};
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeError, ForgeOperation, ForgeRead, ForgeService,
    PrReadParams, PullRequestRef, ScopedForgeBackend, State,
    credentials::{CredentialError, CredentialMetadata, CredentialSnapshot, CredentialSource},
};
use crate::secrets::SecretValue;

fn snapshot(origin: &str) -> CredentialSnapshot {
    CredentialSnapshot::external(
        CredentialMetadata {
            provider: "gitlab".into(),
            origin: origin.into(),
            account: Some("alice".into()),
            secret_kind: None,
        },
        SecretValue::new(TOKEN),
    )
    .unwrap()
}

fn fence(snapshot: &CredentialSnapshot) -> DispatchFence {
    DispatchFence {
        snapshot: snapshot.clone(),
        state: Arc::new(Mutex::new(State::default())),
        invalidated: Arc::new(AtomicBool::new(false)),
    }
}

fn request(host: &str) -> PullRequestRef {
    PullRequestRef {
        cwd: "/repo".into(),
        host: host.into(),
        repository: "team/repo".into(),
        number: NonZeroU32::new(7).unwrap(),
    }
}

fn context(operation: ForgeOperation) -> ExecutionContext {
    ExecutionContext {
        execution: "local".into(),
        operation,
    }
}

/// A checkout whose only remote is `remote` (the helper's binding needs one; see `checkout.rs`).
fn checkout(remote: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        vec!["init", "--quiet"],
        vec!["remote", "add", "origin", remote],
    ] {
        let status = std::process::Command::new("git")
            .args(&args)
            .current_dir(dir.path())
            .status()
            .unwrap();
        assert!(status.success());
    }
    dir
}

fn request_in(dir: &std::path::Path, host: &str) -> PullRequestRef {
    PullRequestRef {
        cwd: dir.to_path_buf(),
        ..request(host)
    }
}

fn refused<T>(
    dispatched: Result<
        futures_util::future::BoxFuture<'static, Result<T, crate::forge::ForgeBackendError>>,
        crate::forge::ForgeBackendError,
    >,
) -> ForgeError {
    match dispatched {
        Ok(_) => panic!("dispatch was accepted"),
        Err(error) => *error.downcast::<ForgeError>().unwrap(),
    }
}

async fn answer<T>(
    dispatched: Result<
        futures_util::future::BoxFuture<'static, Result<T, crate::forge::ForgeBackendError>>,
        crate::forge::ForgeBackendError,
    >,
) -> Result<T, ForgeError> {
    match dispatched {
        Ok(future) => future
            .await
            .map_err(|e| *e.downcast::<ForgeError>().unwrap()),
        Err(error) => Err(*error.downcast::<ForgeError>().unwrap()),
    }
}

#[test]
fn gitlab_in_forge_native_routes_to_the_native_backend() {
    for value in [None, Some("all"), Some("")] {
        let router = RouterForgeBackend::from_selection(
            NativeSelection::parse(value),
            &NativeContext::default(),
        );
        assert_eq!(
            router.route("gitlab"),
            Route::Native(NativeProvider::Gitlab)
        );
        assert!(
            router
                .gitlab_cli_source("/data".into(), "https://gitlab.com".into(), None)
                .is_some()
        );
    }
    let without_gitlab = RouterForgeBackend::from_selection(
        Ok(NativeSelection::of([NativeProvider::Github])),
        &NativeContext::default(),
    );
    assert_eq!(without_gitlab.route("gitlab"), Route::Refused);
    assert!(
        without_gitlab
            .gitlab_cli_source("/data".into(), "https://gitlab.com".into(), None)
            .is_none()
    );
}

#[tokio::test]
async fn admission_refuses_like_the_helper_path_before_any_request() {
    let backend = GitLabBackend::for_tests(Glab::from_path());
    let snap = snapshot("https://gitlab.example.test");
    let identity = snap.identity().clone();
    let value = SecretValue::new(TOKEN);
    let pr = request("gitlab.example.test");
    // Host frame checks (helper/scoped.rs).
    assert_eq!(
        refused(backend.dispatch_pr_write(
            &pr,
            "pr.nope",
            &json!({}),
            &identity,
            Some(&value),
            fence(&snap)
        )),
        ForgeError::BadRequest
    );
    assert_eq!(
        refused(backend.dispatch_pr_write(
            &pr,
            "pr.comment",
            &json!({"body": "x"}),
            &identity,
            None,
            fence(&snap)
        )),
        ForgeError::Unavailable
    );
    // The helper's parse (bad_request reaches the host as Transport) and GitHub-only methods.
    assert_eq!(
        refused(backend.dispatch_pr_write(
            &pr,
            "pr.comment",
            &json!({"body": ""}),
            &identity,
            Some(&value),
            fence(&snap)
        )),
        ForgeError::Transport
    );
    assert_eq!(
        refused(backend.dispatch_pr_write(
            &pr,
            "issue.capabilities",
            &json!({}),
            &identity,
            Some(&value),
            fence(&snap)
        )),
        ForgeError::Unavailable
    );
    // The requested host must be the credential origin's authority.
    assert_eq!(
        refused(backend.dispatch_pr_write(
            &request("other.test"),
            "pr.comment",
            &json!({"body": "x"}),
            &identity,
            Some(&value),
            fence(&snap)
        )),
        ForgeError::Transport
    );
    // Reads the helper's GitLab driver never had.
    for params in [
        PrReadParams::ViewedFiles,
        PrReadParams::Deployments,
        PrReadParams::Issue,
    ] {
        assert_eq!(
            refused(backend.dispatch_pr_read(
                &pr,
                &params,
                &context(ForgeOperation::PullRequestTimeline),
                &identity,
                Some(&value),
                fence(&snap)
            )),
            ForgeError::Unavailable
        );
    }
    assert_eq!(
        refused(backend.dispatch_operation(
            &pr,
            &context(ForgeOperation::PullRequestList),
            &identity,
            Some(&value),
            fence(&snap)
        )),
        ForgeError::Unavailable
    );
}

#[tokio::test]
async fn a_plain_http_origin_is_refused_in_production() {
    let backend = GitLabBackend::new(Default::default(), false, None);
    let repo = checkout("https://gitlab.example.test/team/repo.git");
    let snap = snapshot("http://gitlab.example.test");
    let value = SecretValue::new(TOKEN);
    let result = answer(backend.dispatch_operation(
        &request_in(repo.path(), "gitlab.example.test"),
        &context(ForgeOperation::PullRequestSummary),
        snap.identity(),
        Some(&value),
        fence(&snap),
    ))
    .await;
    assert_eq!(result.unwrap_err(), ForgeError::Unavailable);
}

#[tokio::test]
async fn an_invalidated_fence_sends_nothing() {
    let backend = GitLabBackend::for_tests(Glab::from_path());
    let snap = snapshot("http://127.0.0.1:9");
    let value = SecretValue::new(TOKEN);
    let stale = fence(&snap);
    stale
        .invalidated
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let result = answer(backend.dispatch_operation(
        &request("127.0.0.1:9"),
        &context(ForgeOperation::PullRequestSummary),
        snap.identity(),
        Some(&value),
        stale,
    ))
    .await;
    assert_eq!(result.unwrap_err(), ForgeError::Invalidated);
}

struct Fixed(CredentialSnapshot);

/// Every recorded helper contract, whichever area test also replays it: none is left unreplayed.
/// The `forge.providers` recordings ran against a fake glab 9.9.9; on Unix the same fake answers
/// here (elsewhere those are left out, as `cli_auth_tests` is Unix-only).
#[tokio::test]
async fn every_recorded_contract_replays() {
    let names = super::testkit::fixture_names();
    assert!(names.len() > 100, "only {} fixtures", names.len());
    let dir = tempfile::tempdir().unwrap();
    let status_glab = fake_glab(dir.path());
    let mut failures = Vec::new();
    for name in &names {
        let result = if name.starts_with("status-") {
            match &status_glab {
                Some(glab) => super::testkit::run_with(name, glab.clone()).await,
                None => continue,
            }
        } else {
            super::testkit::run(name).await
        };
        if let Err(problem) = result {
            failures.push(problem);
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} failed:\n{}",
        failures.len(),
        names.len(),
        failures.join("\n\n")
    );
}

#[cfg(unix)]
fn fake_glab(dir: &std::path::Path) -> Option<Glab> {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("glab");
    std::fs::write(
        &path,
        "#!/bin/sh\nif [ \"$1\" = '--version' ]; then printf 'glab version 9.9.9\\n'; else printf 'synthetic-token-1\\n'; fi\n",
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    Some(Glab::at(path))
}

#[cfg(not(unix))]
fn fake_glab(_dir: &std::path::Path) -> Option<Glab> {
    None
}

/// A credential invalidated after the dispatch was admitted sends nothing: the fence is checked
/// right before each request, not only at admission.
#[tokio::test]
async fn invalidation_after_admission_stops_every_request() {
    let fixture = Fixture::load("comment-write");
    let server = super::testkit::Server::start_fixture(&fixture).await;
    let backend = GitLabBackend::for_tests(Glab::from_path());
    let snap = snapshot(&server.origin);
    let value = SecretValue::new(TOKEN);
    let live = fence(&snap);
    let dispatched = backend.dispatch_pr_write(
        &request(&server.host),
        "pr.comment",
        &json!({"body": "Looks good"}),
        snap.identity(),
        Some(&value),
        live.clone(),
    );
    live.invalidated
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(answer(dispatched).await.is_err());
    assert_eq!(
        server.served(),
        0,
        "no request may leave after invalidation"
    );
}
#[async_trait]
impl CredentialSource for Fixed {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        Ok(self.0.clone())
    }
}

/// The recorded pr.get, end to end: ForgeService -> router -> native backend -> loopback GitLab.
#[tokio::test]
async fn a_summary_read_through_forge_service_matches_the_helper() {
    let fixture = Fixture::load("summary-open");
    let server = super::testkit::Server::start_fixture(&fixture).await;
    let repo = checkout(&format!("{}/team/repo.git", server.origin));
    let router = RouterForgeBackend::with_backends(
        Ok(NativeSelection::of([NativeProvider::Gitlab])),
        [(
            NativeProvider::Gitlab,
            Arc::new(GitLabBackend::for_tests(Glab::from_path())) as Arc<dyn NativeForgeBackend>,
        )],
    );
    let read = ForgeService::with_credentials(Arc::new(router))
        .read_fresh_scoped(
            request_in(repo.path(), &server.host),
            context(ForgeOperation::PullRequestSummary),
            Arc::new(Fixed(snapshot(&server.origin))),
        )
        .await
        .unwrap();
    let ForgeRead::Summary(summary) = read else {
        panic!("not a summary");
    };
    assert_eq!(summary.number.get(), 7);
    assert_eq!(summary.title, "Improve tests");
    assert_eq!(
        summary.url,
        format!("{}/team/repo/-/merge_requests/7", server.origin)
    );
    assert!(server.problems().is_empty(), "{:?}", server.problems());
}

/// The fence is checked before every request, not only the first: a credential invalidated while
/// an operation runs stops its next request (here the PUT after the draft action's GET).
#[tokio::test]
async fn invalidation_between_requests_stops_the_next_one() {
    let fixture = Fixture::load("action-draft");
    let server = super::testkit::Server::start_fixture(&fixture).await;
    let repo = checkout(&format!("{}/team/repo.git", server.origin));
    let backend = GitLabBackend::for_tests(Glab::from_path());
    let snap = snapshot(&server.origin);
    let value = SecretValue::new(TOKEN);
    let live = fence(&snap);
    let flag = live.invalidated.clone();
    server.on_served(move |served| {
        if served == 1 {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    });
    let result = answer(backend.dispatch_pr_write(
        &request_in(repo.path(), &server.host),
        "pr.run_action",
        &json!({"action": "draft"}),
        snap.identity(),
        Some(&value),
        live,
    ))
    .await;
    // Only the GET left: the refused PUT was never written, so the answer is the fence's own
    // error, not an unknown outcome (Step 6A review).
    assert_eq!(result.unwrap_err(), ForgeError::Invalidated);
    assert_eq!(server.served(), 1, "the PUT must not leave");
}

/// The helper's checkout binding: a folder whose remotes name another project refuses before any
/// request; the credential context folder reads by URL and refuses writes.
#[tokio::test]
async fn the_checkout_binding_refuses_before_any_request() {
    let fixture = Fixture::load("comment-write");
    let server = super::testkit::Server::start_fixture(&fixture).await;
    let snap = snapshot(&server.origin);
    let value = SecretValue::new(TOKEN);
    let write = |backend: &GitLabBackend, dir: &std::path::Path| {
        backend.dispatch_pr_write(
            &request_in(dir, &server.host),
            "pr.comment",
            &json!({"body": "Looks good"}),
            snap.identity(),
            Some(&value),
            fence(&snap),
        )
    };
    let other = checkout(&format!("{}/team/other.git", server.origin));
    let backend = GitLabBackend::for_tests(Glab::from_path());
    assert_eq!(
        answer(write(&backend, other.path())).await.unwrap_err(),
        ForgeError::Transport
    );
    let data_dir = tempfile::tempdir().unwrap();
    let folder_free =
        GitLabBackend::for_tests_in(Glab::from_path(), Some(data_dir.path().to_path_buf()));
    assert_eq!(
        answer(write(&folder_free, data_dir.path()))
            .await
            .unwrap_err(),
        ForgeError::Unavailable
    );
    assert_eq!(server.served(), 0);

    let summary = Fixture::load("summary-open");
    let server = super::testkit::Server::start_fixture(&summary).await;
    let snap = snapshot(&server.origin);
    let read = answer(folder_free.dispatch_operation(
        &request_in(data_dir.path(), &server.host),
        &context(ForgeOperation::PullRequestSummary),
        snap.identity(),
        Some(&value),
        fence(&snap),
    ))
    .await;
    assert!(
        matches!(read, Ok(ForgeRead::Summary(_))),
        "{:?}",
        read.err()
    );
    assert!(server.problems().is_empty(), "{:?}", server.problems());
}

/// A revert dropped after its branch exists still removes the branch, as v1's `onError` did on
/// interruption (`gitLabRevert.ts`): otherwise every retry fails on creating it again.
#[tokio::test]
async fn a_cancelled_revert_removes_its_branch() {
    let fixture = Fixture::load("action-revert");
    let server = Arc::new(super::testkit::Server::start_fixture(&fixture).await);
    let delete = "/api/v4/projects/team%2Frepo/repository/branches/revert-abcdef12";
    server.allow("DELETE", delete, 204);
    let repo = checkout(&format!("{}/team/repo.git", server.origin));
    let backend = GitLabBackend::for_tests(Glab::from_path());
    let snap = snapshot(&server.origin);
    let value = SecretValue::new(TOKEN);
    let dispatched = backend
        .dispatch_pr_write(
            &request_in(repo.path(), &server.host),
            "pr.run_action",
            &json!({"action": "revert"}),
            snap.identity(),
            Some(&value),
            fence(&snap),
        )
        .unwrap();
    let revert = "/api/v4/projects/team%2Frepo/repository/commits/abcdef1234567890abcdef1234567890abcdef12/revert";
    server.stall("POST", revert);
    let (served, mut arrivals) = tokio::sync::mpsc::unbounded_channel();
    server.on_served(move |_| {
        let _ = served.send(());
    });
    let task = tokio::spawn(dispatched);
    // The revert request is in flight (and stalled): the branch exists and the guard is armed.
    bounded(served_request(&server, &mut arrivals, "POST", revert)).await;
    task.abort();
    let _ = task.await;
    bounded(served_request(&server, &mut arrivals, "DELETE", delete)).await;
}

/// Wakes on each matched request until `method path` has been served.
async fn served_request(
    server: &super::testkit::Server,
    arrivals: &mut tokio::sync::mpsc::UnboundedReceiver<()>,
    method: &str,
    path: &str,
) {
    while !server.was_served(method, path) {
        assert!(arrivals.recv().await.is_some(), "the server stopped");
    }
}

/// An event-driven wait with an upper bound, so a missing request fails instead of hanging.
async fn bounded<T>(wait: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(std::time::Duration::from_secs(10), wait)
        .await
        .expect("the awaited request never arrived")
}

/// The checkout binding is re-proved before every request: a folder whose remote changes after the
/// first read sends no later mutation (the helper re-read the remotes before each glab child).
#[tokio::test]
async fn a_remote_changed_mid_call_stops_the_next_request() {
    let fixture = Fixture::load("action-draft");
    let server = super::testkit::Server::start_fixture(&fixture).await;
    let repo = checkout(&format!("{}/team/repo.git", server.origin));
    let folder = repo.path().to_path_buf();
    let other = format!("{}/team/other.git", server.origin);
    server.on_served(move |served| {
        if served == 1 {
            let status = std::process::Command::new("git")
                .args(["remote", "set-url", "origin", &other])
                .current_dir(&folder)
                .status()
                .unwrap();
            assert!(status.success());
        }
    });
    let backend = GitLabBackend::for_tests(Glab::from_path());
    let snap = snapshot(&server.origin);
    let value = SecretValue::new(TOKEN);
    let result = answer(backend.dispatch_pr_write(
        &request_in(repo.path(), &server.host),
        "pr.run_action",
        &json!({"action": "draft"}),
        snap.identity(),
        Some(&value),
        fence(&snap),
    ))
    .await;
    assert_eq!(result.unwrap_err(), ForgeError::Transport);
    assert_eq!(server.served(), 1, "the PUT must not leave");
}

/// gitlab.ts `validCommand` refused a mutation whose path holds `..`, even inside a project name:
/// nothing reaches the server.
#[tokio::test]
async fn a_mutation_path_with_dot_dot_is_refused_before_sending() {
    let server = super::testkit::Server::start_fixture(&Fixture::load("comment-write")).await;
    let backend = GitLabBackend::for_tests(Glab::from_path());
    let snap = snapshot(&server.origin);
    let api = super::api::GitLabApi::new(
        backend.shared.client(&server.origin).unwrap(),
        SecretValue::new(TOKEN),
        snap.identity().clone(),
    );
    let refused = api
        .mutate(
            crate::forge::native::ForgeMethod::Post,
            "projects/group%2Ffoo..bar/merge_requests/7/notes",
            Some(&json!({"body": "x"})),
        )
        .await;
    assert_eq!(refused.err(), Some(super::api::GlError::Transport));
    let problems = server.problems();
    assert!(
        problems
            .iter()
            .all(|p| !p.starts_with("unexpected request")),
        "{problems:?}"
    );
}
