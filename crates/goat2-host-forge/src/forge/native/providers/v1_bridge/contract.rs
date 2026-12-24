//! Contract replay for the ported providers (tests only): each fixture under
//! `tests/fixtures/forge-contract/<provider>/` holds a helper RPC recorded from the production
//! helper (`apps/forge-helper/test/native-contract.test.ts`), its upstream exchanges and the
//! helper's answer. [replay_dir] runs every fixture of a provider against the native backend.
//!
//! Recorded differences the seam forces (lane devlog, "Known divergences"):
//! - `redirect-*`: the helper followed a same-origin redirect; [ForgeHttpClient] never does, so the
//!   native call must fail where the helper answered.
//! - `forge.providers`: compare the credentialed provider entry independently of local CLI probes.
//! - `pr.list` fixtures carry a fixed `scopeId`; the host derives it from the credential, so the
//!   driver hands the recorded one to the provider and applies the same page checks.
//!
//! [ForgeHttpClient]: crate::forge::native::ForgeHttpClient

use std::{
    num::NonZeroU32,
    path::Path,
    sync::{Arc, Mutex, atomic::AtomicBool},
};

use serde_json::{Map, Value, json};

use super::{
    ClientPool, Clock, V1Provider,
    admission::{self, Scope},
    backend::V1Backend,
    list_answer, list_cursor,
};
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeError, ForgeOperation, ForgeRead, PrReadParams,
    PullRequestListRef, PullRequestRef, ScopedForgeBackend, State,
    credentials::{CredentialMetadata, CredentialSnapshot},
    native::{
        ForgeHttpConfig,
        replay::{ContractFixture, run_contract},
    },
};
use crate::secrets::SecretValue;

pub(crate) const TOKEN: &str = "fixture-token-CANARY";
pub(crate) const NOW: &str = "2026-01-01T00:00:00.000Z";

/// The pool a replayed provider talks through: every origin goes to the replay server.
pub(crate) fn pool(transport: &str, max_body_bytes: usize) -> ClientPool {
    ClientPool::new(ForgeHttpConfig {
        read_retries: 0,
        system_proxy: false,
        max_body_bytes,
        ..ForgeHttpConfig::default()
    })
    .with_transport(transport)
}

fn text<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params.get(key).and_then(Value::as_str)
}

fn snapshot(params: &Value) -> Result<CredentialSnapshot, ForgeError> {
    let credential = params.get("credential").ok_or(ForgeError::BadRequest)?;
    CredentialSnapshot::external(
        CredentialMetadata {
            provider: text(credential, "provider").unwrap_or_default().to_owned(),
            origin: text(credential, "origin").unwrap_or_default().to_owned(),
            account: text(credential, "account").map(str::to_owned),
            secret_kind: None,
        },
        SecretValue::new(TOKEN),
    )
    .map_err(|_| ForgeError::BadRequest)
}

fn fence(snapshot: &CredentialSnapshot) -> DispatchFence {
    DispatchFence {
        snapshot: snapshot.clone(),
        state: Arc::new(Mutex::new(State::default())),
        invalidated: Arc::new(AtomicBool::new(false)),
    }
}

fn pull_request(params: &Value) -> PullRequestRef {
    let origin_host = params
        .get("credential")
        .and_then(|c| text(c, "origin"))
        .and_then(|o| url::Url::parse(o).ok())
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default();
    PullRequestRef {
        cwd: text(params, "cwd").unwrap_or("/repo").into(),
        host: text(params, "host").map_or(origin_host, str::to_owned),
        repository: text(params, "repository")
            .unwrap_or("status/status")
            .to_owned(),
        number: params
            .get("number")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .and_then(NonZeroU32::new)
            .unwrap_or(NonZeroU32::MIN),
    }
}

fn read_params(method: &str, params: &Value) -> Option<(ForgeOperation, PrReadParams)> {
    let owned = |key| text(params, key).map(str::to_owned);
    Some(match method {
        "pr.checkout_info" => (
            ForgeOperation::PullRequestCheckoutInfo,
            PrReadParams::CheckoutInfo,
        ),
        "pr.timeline" => (ForgeOperation::PullRequestTimeline, PrReadParams::Timeline),
        "pr.diff" => (
            ForgeOperation::PullRequestDiff,
            PrReadParams::Diff {
                cursor: owned("cursor"),
                commit: owned("commit"),
                path: owned("path"),
                revision: params.get("revision").map(|r| {
                    (
                        text(r, "baseSha").unwrap_or_default().to_owned(),
                        text(r, "headSha").unwrap_or_default().to_owned(),
                    )
                }),
            },
        ),
        "pr.diff_file_contents" => (
            ForgeOperation::PullRequestDiffFileContents,
            PrReadParams::Contents {
                commit: owned("commit"),
                change_type: owned("changeType").unwrap_or_default(),
                old_path: owned("oldPath").unwrap_or_default(),
                new_path: owned("newPath").unwrap_or_default(),
            },
        ),
        _ => return None,
    })
}

fn list_request(params: &Value) -> Result<PullRequestListRef, ForgeError> {
    fn decode<T: serde::de::DeserializeOwned>(params: &Value, key: &str) -> Result<T, ForgeError> {
        serde_json::from_value(params.get(key).cloned().unwrap_or(Value::Null))
            .map_err(|_| ForgeError::BadRequest)
    }
    Ok(PullRequestListRef {
        cwd: text(params, "cwd").unwrap_or("/repo").into(),
        host: text(params, "host").unwrap_or_default().to_owned(),
        repository: text(params, "repository").unwrap_or_default().to_owned(),
        query: decode(params, "query")?,
        author: decode(params, "author")?,
        draft: decode(params, "draft")?,
        review: decode(params, "review")?,
        checks: decode(params, "checks")?,
        labels: decode(params, "labels")?,
        state: decode(params, "state")?,
        involvement: decode(params, "involvement")?,
        limit: decode(params, "limit")?,
        cursor: decode(params, "cursor")?,
        refresh: false,
    })
}

/// Run one helper RPC against the native backend and answer in the helper's wire JSON.
pub(crate) async fn run_rpc<P: V1Provider>(
    backend: &V1Backend<P>,
    method: &str,
    params: &Value,
) -> Result<Value, ForgeError> {
    let snapshot = snapshot(params)?;
    let identity = snapshot.identity().clone();
    let token = SecretValue::new(TOKEN);
    let request = pull_request(params);
    let context = |operation| ExecutionContext {
        execution: "local".to_owned(),
        operation,
    };
    let unbox = |error: Box<dyn std::error::Error + Send + Sync>| {
        error
            .downcast::<ForgeError>()
            .map_or(ForgeError::BackendFailed, |error| *error)
    };
    let read: ForgeRead = match method {
        "pr.get" | "pr.detail" | "forge.providers" => {
            let operation = match method {
                "pr.get" => ForgeOperation::PullRequestSummary,
                "pr.detail" => ForgeOperation::PullRequestDetail,
                _ => ForgeOperation::ProviderStatus,
            };
            backend
                .dispatch_operation(
                    &request,
                    &context(operation),
                    &identity,
                    Some(&token),
                    fence(&snapshot),
                )
                .map_err(unbox)?
                .await
                .map_err(unbox)?
        }
        "pr.list" => {
            let list = list_request(params)?;
            let scope_id = text(params, "scopeId").unwrap_or_default().to_owned();
            let call = admission::admit(
                backend.provider(),
                &Clock::fixed(NOW),
                Scope {
                    cwd: &list.cwd,
                    host: &list.host,
                    repository: Some(&list.repository),
                },
                &identity,
                Some(&token),
                fence(&snapshot),
                ForgeError::Unauthenticated,
            )?;
            let page = backend.provider().list(&call, &list, &scope_id).await?;
            let hash = list_cursor::list_scope_hash(&list, &scope_id)?;
            ForgeRead::List(list_answer::validate(page, &list, &scope_id, &hash, &call)?)
        }
        _ => match read_params(method, params) {
            Some((operation, read)) => backend
                .dispatch_pr_read(
                    &request,
                    &read,
                    &context(operation),
                    &identity,
                    Some(&token),
                    fence(&snapshot),
                )
                .map_err(unbox)?
                .await
                .map_err(unbox)?,
            None => {
                let mut input: Map<String, Value> = params.as_object().cloned().unwrap_or_default();
                for key in ["cwd", "host", "repository", "number", "credential"] {
                    input.remove(key);
                }
                return backend
                    .dispatch_pr_write(
                        &request,
                        method,
                        &Value::Object(input),
                        &identity,
                        Some(&token),
                        fence(&snapshot),
                    )
                    .map_err(unbox)?
                    .await
                    .map_err(unbox);
            }
        },
    };
    serde_json::to_value(read).map_err(|_| ForgeError::Transport)
}

/// The helper's recorded answer as the host decoded it, re-serialized like a native answer.
pub(crate) fn normalize_expected(method: &str, kind: &str, value: &Value) -> Value {
    fn round<T: serde::de::DeserializeOwned + serde::Serialize>(value: &Value) -> Value {
        serde_json::from_value::<T>(value.clone())
            .ok()
            .and_then(|decoded| serde_json::to_value(decoded).ok())
            .unwrap_or_else(|| json!({"undecodable helper answer": value}))
    }
    match method {
        "pr.get" => round::<goat2_contracts::PullRequestSummary>(value),
        "pr.detail" => round::<crate::forge::protocol::PullRequestDetail>(value),
        "forge.providers" => {
            let own: Vec<Value> = value
                .as_array()
                .into_iter()
                .flatten()
                .filter(|status| status.get("kind").and_then(Value::as_str) == Some(kind))
                .cloned()
                .collect();
            round::<Vec<crate::forge::protocol::ForgeProviderStatus>>(&Value::Array(own))
        }
        "pr.checkout_info" => round::<crate::forge::checkout_info::CheckoutInfo>(value),
        "pr.timeline" => round::<goat2_contracts::PullRequestActivity>(value),
        "pr.diff" => round::<goat2_contracts::PullRequestDiffResult>(value),
        "pr.diff_file_contents" => {
            round::<goat2_contracts::PullRequestDiffFileContentsResult>(value)
        }
        "pr.list" => round::<goat2_contracts::PullRequestListResult>(value),
        _ => value.clone(),
    }
}

/// Replay every fixture in `tests/fixtures/forge-contract/<dir>/` against a provider built by
/// `make` over a pool aimed at the replay server. Answers the failures, one line each.
pub(crate) async fn replay_dir<P, F>(dir: &str, kind: &str, make: F) -> Vec<String>
where
    P: V1Provider,
    F: Fn(&str) -> P,
{
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/forge-contract");
    let mut names: Vec<String> = std::fs::read_dir(root.join(dir))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.ends_with(".json"))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let mut failures = Vec::new();
    if names.is_empty() {
        failures.push(format!("no fixtures in {dir}"));
    }
    for name in names {
        let mut fixture = ContractFixture::load(&format!("{dir}/{name}"));
        let method = fixture.rpc.method.clone();
        let redirect = name.starts_with("redirect-");
        if let Some(result) = &fixture.rpc.result {
            if redirect {
                // The native client refuses the redirect the helper followed.
                fixture.rpc.result = None;
                fixture.rpc.error = Some("transport".to_owned());
            } else {
                fixture.rpc.result = Some(normalize_expected(&method, kind, result));
            }
        }
        if redirect {
            // Only the first (redirecting) exchange is sent natively.
            fixture.exchanges.truncate(1);
        }
        let outcome = run_contract(&fixture, TOKEN, |target| {
            let provider = make(&target.origin);
            let backend = V1Backend::new(provider, Clock::fixed(NOW));
            let params = target.params;
            let method = method.clone();
            async move {
                let mut result = run_rpc(&backend, &method, &params).await?;
                if method == "forge.providers"
                    && let Value::Array(entries) = &mut result
                {
                    entries.retain(|entry| entry["kind"] == kind);
                }
                Ok(result)
            }
        })
        .await;
        if let Err(problem) = outcome {
            failures.push(problem);
        }
    }
    failures
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{pool, replay_dir};
    use crate::forge::native::providers::cursor_origin::{
        CursorOriginProvider, MAX_BODY_BYTES as ORIGIN,
    };
    use crate::forge::native::providers::forgejo::{ForgejoProvider, MAX_BODY_BYTES as FORGEJO};
    use crate::forge::native::providers::gitcafe::{GitCafeProvider, MAX_BODY_BYTES as GITCAFE};

    async fn provider_list<P: super::V1Provider>(
        fixture_path: &str,
        kind: &str,
        make: impl Fn(&str) -> P,
    ) {
        use super::{Clock, NOW, TOKEN, V1Backend, run_rpc};
        use crate::forge::native::providers::v1_wire::statuses::test_support::{
            Scripted, assert_list,
        };
        use crate::forge::native::replay::{ContractFixture, run_contract};
        for installed in [false, true] {
            let mut fixture = ContractFixture::load(fixture_path);
            fixture.rpc.result = fixture
                .rpc
                .result
                .as_ref()
                .map(|value| super::normalize_expected("forge.providers", kind, value));
            let make = &make;
            let result = run_contract(&fixture, TOKEN, |target| async move {
                let backend = V1Backend::new(make(&target.origin), Clock::fixed(NOW))
                    .with_prober(Arc::new(Scripted(installed)));
                let mut answer = run_rpc(&backend, "forge.providers", &target.params).await?;
                assert!(!answer.to_string().contains(TOKEN));
                assert_list(&answer, kind, installed);
                answer
                    .as_array_mut()
                    .unwrap()
                    .retain(|entry| entry["kind"] == kind);
                Ok(answer)
            })
            .await;
            assert!(result.is_ok(), "{result:?}");
        }
    }

    #[tokio::test]
    async fn forgejo_full_provider_list() {
        provider_list(
            "forgejo/forge-providers-success.json",
            "forgejo",
            |origin| ForgejoProvider::new(pool(origin, FORGEJO)),
        )
        .await;
    }

    #[tokio::test]
    async fn gitcafe_full_provider_list() {
        provider_list(
            "gitcafe/forge-providers-success.json",
            "gitcafe",
            |origin| {
                GitCafeProvider::with_request_id(
                    pool(origin, GITCAFE),
                    Arc::new(|| RECORDED_UUID.to_owned()),
                )
            },
        )
        .await;
    }

    #[tokio::test]
    async fn cursor_origin_full_provider_list() {
        provider_list(
            "cursor-origin/forge-providers-missing-cli.json",
            "cursor-origin",
            |origin| {
                CursorOriginProvider::new(pool(origin, ORIGIN))
                    .with_program("/nonexistent/goat-test-origin")
            },
        )
        .await;
    }

    /// The recorder froze `Math.random`, so every `crypto.randomUUID()` it saw was this one.
    const RECORDED_UUID: &str = "40404040-4040-4040-8040-404040404040";

    #[tokio::test]
    async fn gitcafe_answers_every_recorded_helper_rpc_alike() {
        let failures = replay_dir("gitcafe", "gitcafe", |origin| {
            GitCafeProvider::with_request_id(
                pool(origin, GITCAFE),
                Arc::new(|| RECORDED_UUID.to_owned()),
            )
        })
        .await;
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// A read answered 503 is sent once (no client retry that would skip the fence), and a call
    /// whose snapshot was invalidated sends nothing at all.
    #[tokio::test]
    async fn every_request_passes_the_fence_and_reads_are_not_retried() {
        use std::sync::atomic::Ordering;

        use crate::forge::native::providers::v1_bridge::{Call, ClientPool, Clock};
        use crate::forge::native::{
            ForgeRequest,
            replay::{Exchange, ReplayServer},
        };
        use crate::forge::{ForgeError, native::ForgeHttpConfig};
        use crate::secrets::SecretValue;

        let server =
            ReplayServer::start(vec![Exchange::new("GET", "/flaky", 503)], super::TOKEN).await;
        let pool = ClientPool::new(ForgeHttpConfig {
            read_retries: 3,
            system_proxy: false,
            ..ForgeHttpConfig::default()
        })
        .with_transport(server.origin());
        let client = pool.client("https://forge.example").unwrap();
        let params = serde_json::json!({"credential": {"provider": "forgejo",
            "origin": "https://forge.example", "account": "me"}});
        let snapshot = super::snapshot(&params).unwrap();
        let fence = super::fence(&snapshot);
        let call = Call {
            host: "forge.example".into(),
            repository: "acme/web".into(),
            origin: "https://forge.example".into(),
            token: SecretValue::new(super::TOKEN),
            identity: Some(snapshot.identity().clone()),
            fence: Some(fence.clone()),
            clock: Clock::fixed(super::NOW),
        };
        let answer = call
            .send(&client, ForgeRequest::get(client.url("/flaky").unwrap()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(answer.status(), 503);
        assert_eq!(answer.attempts(), 1);
        server.finish().unwrap();

        fence.invalidated.store(true, Ordering::SeqCst);
        let refused = call
            .send(&client, ForgeRequest::get(client.url("/flaky").unwrap()))
            .await;
        assert!(matches!(refused, Err(ForgeError::Invalidated)));
        assert_eq!(server.received().len(), 1);
    }

    /// The Forgejo token account check (helper/backend.rs:91-138 natively): the viewer read with
    /// the bare token, refused for a bad origin or token, absent for other providers.
    #[tokio::test]
    async fn forgejo_token_account_reads_the_viewer_with_the_bare_token() {
        use crate::forge::credentials::CredentialError;
        use crate::forge::native::NativeForgeBackend;
        use crate::forge::native::providers::v1_bridge::{Clock, backend::V1Backend};
        use crate::forge::native::replay::{Exchange, ReplayServer};
        use crate::secrets::SecretValue;

        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/v1/user", 200)
                    .expect_header("authorization", &format!("token {}", super::TOKEN))
                    .json(serde_json::json!({"login": "alice"})),
            ],
            super::TOKEN,
        )
        .await;
        let forgejo = V1Backend::new(
            ForgejoProvider::new(pool(server.origin(), FORGEJO)),
            Clock::fixed(super::NOW),
        );
        let token = SecretValue::new(super::TOKEN);
        assert_eq!(
            forgejo
                .token_account("https://forgejo.example", &token)
                .await,
            Some(Ok("alice".to_owned()))
        );
        server.finish().unwrap();
        assert_eq!(
            forgejo.token_account("ftp://forgejo.example", &token).await,
            Some(Err(CredentialError::Invalid))
        );
        assert_eq!(
            forgejo
                .token_account("https://forgejo.example", &SecretValue::new("has space"))
                .await,
            Some(Err(CredentialError::Invalid))
        );
        let gitcafe = V1Backend::new(
            GitCafeProvider::new(pool(server.origin(), GITCAFE)),
            Clock::fixed(super::NOW),
        );
        assert!(
            gitcafe
                .token_account("https://git.cafe", &token)
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn forgejo_answers_every_recorded_helper_rpc_alike() {
        let failures = replay_dir("forgejo", "forgejo", |origin| {
            ForgejoProvider::new(pool(origin, FORGEJO))
        })
        .await;
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[tokio::test]
    async fn cursor_origin_answers_every_recorded_helper_rpc_alike() {
        let failures = replay_dir("cursor-origin", "cursor-origin", |origin| {
            CursorOriginProvider::new(pool(origin, ORIGIN))
        })
        .await;
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
