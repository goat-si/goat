//! Contract replay for the native GitHub provider (tests only).
//!
//! Fixtures under `tests/fixtures/forge-contract/github/` are recorded from the real forge helper
//! with `apps/forge-helper/test/github-contract/record.ts`: the helper RPC, its answer and every
//! upstream exchange. [replay] runs the same RPC on [GitHubBackend] against those exchanges.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use futures_util::FutureExt;
use serde_json::Value;

use super::backend::GitHubBackend;
use crate::forge::credentials::{CredentialIdentity, CredentialMetadata, CredentialSnapshot};
use crate::forge::native::ForgeHttpConfig;
use crate::forge::native::replay::{
    ContractFixture, Exchange, ReceivedRequest, ReplayServer, run_contract,
};
use crate::forge::{DispatchFence, State};
use crate::secrets::SecretValue;

/// The recorder's clock (`FIXED_NOW` in record.ts): 2026-12-11T00:00:00.000Z.
pub(crate) const FIXED_NOW: u64 = 1_796_947_200_000;
/// The token the replayed requests must carry.
pub(crate) const TOKEN: &str = "replay-github-token-CANARY";
/// The recorder's `gh --version` answer.
pub(crate) const GH_VERSION: &str = "gh version 2.80.0 (2026-01-01)\n";

fn fixed_clock() -> u64 {
    FIXED_NOW
}

/// A backend that sends everything to `origin` (the replay server), never retries, runs at
/// [FIXED_NOW] and answers `gh --version` with `gh_version` (`None`: gh is missing).
pub(crate) fn backend(origin: &str, gh_version: Option<&'static str>) -> GitHubBackend {
    backend_with_socket(origin, gh_version, false)
}

/// [backend] whose time is `clock`.
pub(crate) fn backend_with_clock(origin: &str, clock: fn() -> u64) -> GitHubBackend {
    build(origin, clock, None, false)
}

/// [backend], with gh reporting an `http_unix_socket` when `socket` is set.
pub(crate) fn backend_with_socket(
    origin: &str,
    gh_version: Option<&'static str>,
    socket: bool,
) -> GitHubBackend {
    build(origin, fixed_clock, gh_version, socket)
}

fn build(
    origin: &str,
    clock: fn() -> u64,
    gh_version: Option<&'static str>,
    socket: bool,
) -> GitHubBackend {
    let config = ForgeHttpConfig {
        read_retries: 0,
        system_proxy: false,
        ..ForgeHttpConfig::default()
    };
    GitHubBackend::with_parts(
        config,
        Some(origin.to_owned()),
        clock,
        Arc::new(move |_| async move { gh_version.map(str::to_owned) }.boxed()),
        Arc::new(move || async move { socket }.boxed()),
    )
    .with_source_fingerprint("stable-fingerprint")
    .with_prober(Arc::new(super::super::v1_wire::statuses::NoCli))
}

/// The recorder's credential: GitHub at `https://<host>`, account `octocat`.
pub(crate) fn identity(host: &str, account: &str) -> CredentialIdentity {
    CredentialSnapshot::external(
        CredentialMetadata {
            provider: "github".into(),
            origin: format!("https://{host}"),
            account: Some(account.into()),
            secret_kind: None,
        },
        SecretValue::new(TOKEN),
    )
    .map(|snapshot| snapshot.identity().clone())
    .unwrap_or_else(|error| panic!("test identity: {error:?}"))
}

/// A write fence over the recorder's github.com credential, current until the returned switch is
/// set (then every fenced attempt answers `Invalidated`).
pub(crate) fn fence() -> (DispatchFence, Arc<AtomicBool>) {
    let snapshot = CredentialSnapshot::external(
        CredentialMetadata {
            provider: "github".into(),
            origin: "https://github.com".into(),
            account: Some("octocat".into()),
            secret_kind: None,
        },
        SecretValue::new(TOKEN),
    )
    .unwrap_or_else(|error| panic!("test snapshot: {error:?}"));
    let invalidated = Arc::new(AtomicBool::new(false));
    let fence = DispatchFence {
        snapshot,
        state: Arc::new(Mutex::new(State::default())),
        invalidated: invalidated.clone(),
    };
    (fence, invalidated)
}

/// Replay one recorded helper RPC; the native answer must equal the helper's.
pub(crate) async fn replay(relative: &str) -> Vec<ReceivedRequest> {
    replay_with(relative, "octocat", Some(GH_VERSION)).await
}

pub(crate) async fn replay_with(
    relative: &str,
    account: &str,
    gh_version: Option<&'static str>,
) -> Vec<ReceivedRequest> {
    let fixture = ContractFixture::load(&format!("github/{relative}"));
    replay_fixture_with(fixture, account, gh_version).await
}

pub(crate) async fn replay_fixture(fixture: ContractFixture) -> Vec<ReceivedRequest> {
    replay_fixture_with(fixture, "octocat", Some(GH_VERSION)).await
}

async fn replay_fixture_with(
    mut fixture: ContractFixture,
    account: &str,
    gh_version: Option<&'static str>,
) -> Vec<ReceivedRequest> {
    if fixture.rpc.method == "forge.providers"
        && let Some(Value::Array(entries)) = &mut fixture.rpc.result
    {
        entries.retain(|entry| entry["kind"] == "github");
    }
    let method = super::rpc::METHODS
        .into_iter()
        .find(|m| *m == fixture.rpc.method)
        .unwrap_or_else(|| panic!("{}: unknown method {}", fixture.name, fixture.rpc.method));
    let account = account.to_owned();
    let result = run_contract(&fixture, TOKEN, |target| async move {
        let host = target
            .params
            .get("host")
            .and_then(Value::as_str)
            .unwrap_or("github.com")
            .to_owned();
        let backend = backend(&target.origin, gh_version);
        let cx = backend.test_context(&identity(&host, &account), &target.token, &host)?;
        let mut result = GitHubBackend::call(cx, method, target.params).await?;
        assert!(!result.to_string().contains(TOKEN));
        if method == "forge.providers"
            && let Value::Array(entries) = &mut result
        {
            entries.retain(|entry| entry["kind"] == "github");
        }
        Ok(result)
    })
    .await;
    result.unwrap_or_else(|problem| panic!("{problem}"))
}

/// A GitHub REST GET exchange expecting standard auth/version headers and no `If-None-Match`.
pub(crate) fn rest_get(path: &str, body: Value) -> Exchange {
    Exchange::new("GET", path, 200)
        .expect_header("authorization", "Bearer {{token}}")
        .expect_header("accept", "application/vnd.github+json")
        .expect_header("x-github-api-version", "2022-11-28")
        .expect_absent("if-none-match")
        .json(body)
}

/// Every fixture file under `github/<folder>` (sorted), for table-driven replays.
pub(crate) fn fixtures(folder: &str) -> Vec<String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/forge-contract/github")
        .join(folder);
    let mut files: Vec<String> = std::fs::read_dir(&root)
        .unwrap_or_else(|error| panic!("read {}: {error}", root.display()))
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".json"))
        .map(|name| format!("{folder}/{name}"))
        .collect();
    files.sort();
    files
}

/// Run one RPC against the given upstream exchanges, all of which it must use.
pub(crate) async fn exchange(
    method: &'static str,
    params: Value,
    exchanges: Vec<Exchange>,
) -> Result<Value, crate::forge::ForgeError> {
    let server = ReplayServer::start(exchanges, TOKEN).await;
    let backend = backend(server.origin(), Some(GH_VERSION));
    let cx = backend.test_context(
        &identity("github.com", "octocat"),
        &SecretValue::new(TOKEN),
        "github.com",
    )?;
    let result = GitHubBackend::call(cx, method, params).await;
    if let Err(problem) = server.finish() {
        panic!("{problem} (answer: {result:?})");
    }
    result
}
