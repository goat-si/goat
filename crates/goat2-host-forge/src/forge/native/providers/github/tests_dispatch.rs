//! Dispatch through `ScopedForgeBackend`: fences, routing, refused credentials and gh's socket.

use std::num::NonZeroU32;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use serde_json::json;

use super::super::testkit::{self, TOKEN};
use crate::forge::credentials::{CredentialMetadata, CredentialSnapshot};
use crate::forge::native::replay::{ContractFixture, ReplayServer};
use crate::forge::native::{
    NativeContext, NativeProvider, NativeSelection, Route, RouterForgeBackend,
};
use crate::forge::{DispatchFence, ForgeError, PullRequestRef, ScopedForgeBackend, State};
use crate::secrets::SecretValue;

fn snapshot() -> CredentialSnapshot {
    CredentialSnapshot::external(
        CredentialMetadata {
            provider: "github".into(),
            origin: "https://github.com".into(),
            account: Some("octocat".into()),
            secret_kind: None,
        },
        SecretValue::new(TOKEN),
    )
    .unwrap()
}

fn fence(snapshot: &CredentialSnapshot, invalidated: bool) -> DispatchFence {
    DispatchFence {
        snapshot: snapshot.clone(),
        state: Arc::new(Mutex::new(State::default())),
        invalidated: Arc::new(AtomicBool::new(invalidated)),
    }
}

fn pull_request() -> PullRequestRef {
    PullRequestRef {
        cwd: "/synthetic".into(),
        host: "github.com".into(),
        repository: "acme/web".into(),
        number: NonZeroU32::new(7).unwrap(),
    }
}

#[test]
fn selecting_github_routes_github_credentials_to_the_native_backend() {
    let every = NativeProvider::ALL.map(NativeProvider::slug).join(",");
    for value in [None, Some("all"), Some(every.as_str())] {
        let router = RouterForgeBackend::from_selection(
            NativeSelection::parse(value),
            &NativeContext::default(),
        );
        assert_eq!(
            router.route("github"),
            Route::Native(NativeProvider::Github),
            "{value:?}"
        );
    }
    let former_escape_hatch = RouterForgeBackend::from_selection(
        NativeSelection::parse(Some("0")),
        &NativeContext::default(),
    );
    assert_eq!(former_escape_hatch.route("github"), Route::Refused);
}

#[tokio::test]
async fn a_fenced_write_dispatch_replays_the_helper_answer() {
    let fixture = ContractFixture::load("github/identity/rest-user.json");
    let server = ReplayServer::start(fixture.exchanges.clone(), TOKEN).await;
    let backend = testkit::backend(server.origin(), None);
    let snapshot = snapshot();
    let answer = backend
        .dispatch_pr_write(
            &pull_request(),
            "pr.routing_identity",
            &json!({}),
            snapshot.identity(),
            snapshot.value(),
            fence(&snapshot, false),
        )
        .unwrap_or_else(|_| panic!("dispatch refused"))
        .await
        .unwrap_or_else(|_| panic!("dispatch failed"));
    assert_eq!(Some(answer), fixture.rpc.result);
    server.finish().unwrap();
    // A method the helper never forwarded, and an input naming the request identity, are refused.
    for (method, input) in [
        ("pr.create", json!({})),
        ("pr.routing_identity", json!({"host": "evil.example"})),
    ] {
        let refused = backend.dispatch_pr_write(
            &pull_request(),
            method,
            &input,
            snapshot.identity(),
            snapshot.value(),
            fence(&snapshot, false),
        );
        assert_eq!(
            *refused.err().unwrap().downcast::<ForgeError>().unwrap(),
            ForgeError::BadRequest
        );
    }
}

#[tokio::test]
async fn a_gh_unix_socket_is_refused_instead_of_bypassed() {
    let server = ReplayServer::start(Vec::new(), TOKEN).await;
    let backend = testkit::backend_with_socket(server.origin(), None, true);
    let snapshot = snapshot();
    let error = backend
        .dispatch_pr_write(
            &pull_request(),
            "pr.routing_identity",
            &json!({}),
            snapshot.identity(),
            snapshot.value(),
            fence(&snapshot, false),
        )
        .unwrap_or_else(|_| panic!("dispatch refused"))
        .await
        .err()
        .unwrap();
    assert_eq!(
        *error.downcast::<ForgeError>().unwrap(),
        ForgeError::Unavailable
    );
    assert!(server.received().is_empty());
}

#[tokio::test]
async fn an_invalidated_fence_sends_nothing() {
    let server = ReplayServer::start(Vec::new(), TOKEN).await;
    let backend = testkit::backend(server.origin(), None);
    let snapshot = snapshot();
    let error = backend
        .dispatch_pr_write(
            &pull_request(),
            "pr.routing_identity",
            &json!({}),
            snapshot.identity(),
            snapshot.value(),
            fence(&snapshot, true),
        )
        .unwrap_or_else(|_| panic!("dispatch refused"))
        .await
        .err()
        .unwrap();
    assert_eq!(
        *error.downcast::<ForgeError>().unwrap(),
        ForgeError::Invalidated
    );
    assert!(server.received().is_empty());
}

#[tokio::test]
async fn a_credential_for_another_host_or_provider_is_never_used() {
    let server = ReplayServer::start(Vec::new(), TOKEN).await;
    let backend = testkit::backend(server.origin(), None);
    let snapshot = snapshot();
    let mut other_host = pull_request();
    other_host.host = "ghe.example.com".into();
    let error = backend
        .dispatch_pr_write(
            &other_host,
            "pr.routing_identity",
            &json!({}),
            snapshot.identity(),
            snapshot.value(),
            fence(&snapshot, false),
        )
        .err()
        .unwrap();
    assert_eq!(
        *error.downcast::<ForgeError>().unwrap(),
        ForgeError::Transport
    );
    let gitlab = CredentialSnapshot::external(
        CredentialMetadata {
            provider: "gitlab".into(),
            origin: "https://github.com".into(),
            account: Some("octocat".into()),
            secret_kind: None,
        },
        SecretValue::new(TOKEN),
    )
    .unwrap();
    let error = backend
        .dispatch_pr_write(
            &pull_request(),
            "pr.routing_identity",
            &json!({}),
            gitlab.identity(),
            gitlab.value(),
            fence(&gitlab, false),
        )
        .err()
        .unwrap();
    assert_eq!(
        *error.downcast::<ForgeError>().unwrap(),
        ForgeError::Unavailable
    );
    assert!(server.received().is_empty());
}
