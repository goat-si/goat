//! RL-C1: host.diagnostics forgeQuota shows each GitHub credential's spend from the helper's
//! `quota.spend`, and shows it unavailable for an older helper, a malformed answer or a credential
//! that is no longer the one the host would use.
use super::credentials::{
    CredentialError, CredentialIdentity, CredentialMetadata, CredentialSnapshot, CredentialSource,
};
use super::helper::QuotaReport;
use super::host::{ForgeHost, ForgeHostConfig, ForgeSpend};
use super::{
    DispatchFence, ExecutionContext, ForgeBackendError, ForgeError, ForgeService, PullRequestRef,
    ScopedForgeBackend,
};
use crate::secrets::SecretValue;
use futures_util::future::{BoxFuture, FutureExt};
use goat2_contracts::PullRequestSummary;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

struct Source(CredentialSnapshot);
#[async_trait::async_trait]
impl CredentialSource for Source {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        Ok(self.0.clone())
    }
}

#[derive(Clone)]
struct SpendForge {
    identity: CredentialIdentity,
    /// None: an older helper (unknown method, `bad_request`, which the wire maps to Transport).
    reply: Option<Value>,
    asked: Arc<Mutex<Vec<bool>>>,
}
impl ScopedForgeBackend for SpendForge {
    fn dispatch(
        &self,
        _: &PullRequestRef,
        _: &ExecutionContext,
        _: &CredentialIdentity,
        _: &SecretValue,
    ) -> Result<BoxFuture<'static, Result<PullRequestSummary, ForgeBackendError>>, ForgeBackendError>
    {
        Err(Box::new(ForgeError::Unavailable))
    }
    fn quota_report(&self) -> Vec<QuotaReport> {
        vec![QuotaReport {
            identity: self.identity.clone(),
            quota: None,
            pauses: Vec::new(),
            refusals: Vec::new(),
        }]
    }
    fn dispatch_quota_spend(
        &self,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<Value, ForgeBackendError>>, ForgeBackendError> {
        fence.run(|| ()).unwrap();
        self.asked
            .lock()
            .unwrap()
            .push(*identity == self.identity && value.is_some());
        let reply = self.reply.clone();
        Ok(async move {
            reply.ok_or_else(|| Box::new(ForgeError::Transport) as ForgeBackendError)
        }
        .boxed())
    }
}

fn snapshot(account: &str) -> CredentialSnapshot {
    CredentialSnapshot::external(
        CredentialMetadata {
            provider: "github".into(),
            origin: "https://github.com".into(),
            account: Some(account.into()),
            secret_kind: None,
        },
        SecretValue::new("CANARY-spend-host"),
    )
    .unwrap()
}

fn scratch() -> tempfile::TempDir {
    let path = crate::forge::test_home().join(".cache/goat2/scratch/forge");
    std::fs::create_dir_all(&path).unwrap();
    tempfile::Builder::new()
        .prefix("spend-")
        .tempdir_in(path)
        .unwrap()
}

async fn spend(reply: Option<Value>, source_account: &str) -> (Option<ForgeSpend>, Vec<bool>) {
    let dir = scratch();
    let backend = SpendForge {
        identity: snapshot("fixture").identity().clone(),
        reply,
        asked: Arc::default(),
    };
    let forge = ForgeHost::open(
        dir.path().to_path_buf(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::with_credentials(Arc::new(backend.clone()))),
            credential_source: Some(Arc::new(Source(snapshot(source_account)))),
            ..Default::default()
        }),
        None,
    );
    let entries = forge.forge_quota_with_spend().await;
    assert_eq!(entries.len(), 1);
    assert!(!format!("{entries:?}").contains("CANARY-spend-host"));
    let asked = backend.asked.lock().unwrap().clone();
    (entries[0].spend.clone(), asked)
}

fn report() -> Value {
    json!({"windows": [{"startMs": 1_796_734_800_000_u64, "operations": [{"operation": "watchFingerprintBatch", "calls": 2, "graphqlCalls": 2, "graphqlPoints": 6, "estimatedCalls": 0, "estimatedPoints": 0, "restCalls": 0, "notModified": 0, "refused": 0, "held": 0, "unanswered": 0, "routes": []}]}]})
}

#[tokio::test]
async fn a_newer_helper_shows_spend_for_the_admitted_credential() {
    let (spend, asked) = spend(Some(report()), "fixture").await;
    let Some(ForgeSpend::Available(spend)) = spend else {
        panic!("spend: {spend:?}");
    };
    assert_eq!(spend.windows[0].graphql_points(), 6);
    assert_eq!(asked, vec![true]);
}

#[tokio::test]
async fn an_older_helper_or_a_malformed_answer_shows_spend_unavailable() {
    assert_eq!(
        spend(None, "fixture").await.0,
        Some(ForgeSpend::Unavailable)
    );
    let malformed = json!({"windows": [{"startMs": 1, "operations": []}]});
    assert_eq!(
        spend(Some(malformed), "fixture").await.0,
        Some(ForgeSpend::Unavailable)
    );
}

#[tokio::test]
async fn another_credential_never_asks_for_this_ones_spend() {
    let (spend, asked) = spend(Some(report()), "someone-else").await;
    assert_eq!(spend, Some(ForgeSpend::Unavailable));
    assert!(asked.is_empty());
}
