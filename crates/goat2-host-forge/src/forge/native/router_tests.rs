use std::{
    num::NonZeroU32,
    sync::{Arc, Mutex, atomic::AtomicBool},
};

use async_trait::async_trait;
use futures_util::{FutureExt, future::BoxFuture};
use serde_json::{Value, json};

use super::*;
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeBackendError, ForgeError, ForgeOperation, ForgeRead,
    ForgeService, PrReadParams, PullRequestListRef, PullRequestRef, PullRequestSearchRef,
    RepositoryRef, ScopedForgeBackend, State,
    credentials::{
        CredentialError, CredentialIdentity, CredentialMetadata, CredentialSnapshot,
        CredentialSource,
    },
    gitea_credentials::GiteaAccountReader,
};
use crate::secrets::SecretValue;

/// Records every dispatch it receives and fails each with its own error, so a test sees that a
/// call reached it.
struct Recorder {
    answer: ForgeError,
    calls: Mutex<Vec<String>>,
}

impl Recorder {
    fn new(answer: ForgeError) -> Arc<Self> {
        Arc::new(Self {
            answer,
            calls: Mutex::new(Vec::new()),
        })
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
    fn record<T: Send + 'static>(
        &self,
        method: &str,
        identity: &CredentialIdentity,
    ) -> Result<BoxFuture<'static, Result<T, ForgeBackendError>>, ForgeBackendError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("{method}:{}", identity.provider()));
        let answer = self.answer;
        Ok(async move { Err(Box::new(answer) as ForgeBackendError) }.boxed())
    }
}

type Dispatched<T> = Result<BoxFuture<'static, Result<T, ForgeBackendError>>, ForgeBackendError>;

impl ScopedForgeBackend for Recorder {
    fn dispatch_repository_parent(
        &self,
        _: &RepositoryRef,
        _: &ExecutionContext,
        identity: &CredentialIdentity,
        _: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        self.record("repository_parent", identity)
    }
    fn dispatch_pr_write(
        &self,
        _: &PullRequestRef,
        method: &str,
        _: &Value,
        identity: &CredentialIdentity,
        _: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Dispatched<Value> {
        self.record(&format!("write {method}"), identity)
    }
    fn dispatch_quota_spend(
        &self,
        identity: &CredentialIdentity,
        _: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Dispatched<Value> {
        self.record("quota_spend", identity)
    }
    fn dispatch_pr_read(
        &self,
        _: &PullRequestRef,
        _: &PrReadParams,
        _: &ExecutionContext,
        identity: &CredentialIdentity,
        _: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        self.record("pr_read", identity)
    }
    fn dispatch_list(
        &self,
        _: &PullRequestListRef,
        _: &ExecutionContext,
        identity: &CredentialIdentity,
        _: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        self.record("list", identity)
    }
    fn dispatch_search(
        &self,
        _: &PullRequestSearchRef,
        _: &ExecutionContext,
        identity: &CredentialIdentity,
        _: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        self.record("search", identity)
    }
    fn dispatch(
        &self,
        _: &PullRequestRef,
        _: &ExecutionContext,
        identity: &CredentialIdentity,
        _: &SecretValue,
    ) -> Dispatched<goat2_contracts::PullRequestSummary> {
        self.record("summary", identity)
    }
    fn dispatch_operation(
        &self,
        _: &PullRequestRef,
        _: &ExecutionContext,
        identity: &CredentialIdentity,
        _: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        self.record("operation", identity)
    }
}

struct NativeRecorder(Arc<Recorder>);

impl ScopedForgeBackend for NativeRecorder {
    fn dispatch(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: &SecretValue,
    ) -> Dispatched<goat2_contracts::PullRequestSummary> {
        self.0.dispatch(request, context, identity, value)
    }
    fn dispatch_operation(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        self.0
            .dispatch_operation(request, context, identity, value, fence)
    }
    fn dispatch_pr_write(
        &self,
        request: &PullRequestRef,
        method: &str,
        input: &Value,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<Value> {
        self.0
            .dispatch_pr_write(request, method, input, identity, value, fence)
    }
}

#[async_trait]
impl NativeForgeBackend for NativeRecorder {
    async fn token_account(
        &self,
        _origin: &str,
        _token: &SecretValue,
    ) -> Option<Result<String, CredentialError>> {
        Some(Ok("native-account".into()))
    }
}

const NATIVE: ForgeError = ForgeError::Forbidden;

fn snapshot(provider: &str) -> CredentialSnapshot {
    CredentialSnapshot::external(
        CredentialMetadata {
            provider: provider.into(),
            origin: "https://forge.example".into(),
            account: Some("octo".into()),
            secret_kind: None,
        },
        SecretValue::new("router-test-token"),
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

fn pull_request() -> PullRequestRef {
    PullRequestRef {
        cwd: "/repo".into(),
        host: "forge.example".into(),
        repository: "acme/repo".into(),
        number: NonZeroU32::new(7).unwrap(),
    }
}

fn context(operation: ForgeOperation) -> ExecutionContext {
    ExecutionContext {
        execution: "local".into(),
        operation,
    }
}

struct Fixed(CredentialSnapshot);
#[async_trait]
impl CredentialSource for Fixed {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        Ok(self.0.clone())
    }
}

/// A router with a recording native GitHub backend (the only provider with a backend).
fn router(
    selection: Result<NativeSelection, NativeConfigError>,
) -> (RouterForgeBackend, Arc<Recorder>) {
    let native = Recorder::new(NATIVE);
    let router = RouterForgeBackend::with_backends(
        selection,
        [(
            NativeProvider::Github,
            Arc::new(NativeRecorder(native.clone())) as Arc<dyn NativeForgeBackend>,
        )],
    );
    (router, native)
}

/// One summary read through ForgeService, the way the host reaches the router.
async fn read_summary(
    router: Arc<RouterForgeBackend>,
    provider: &str,
) -> Result<ForgeRead, ForgeError> {
    ForgeService::with_credentials(router)
        .read_fresh_scoped(
            pull_request(),
            context(ForgeOperation::PullRequestSummary),
            Arc::new(Fixed(snapshot(provider))),
        )
        .await
}

fn error_of<T>(dispatched: Dispatched<T>) -> ForgeError {
    match dispatched {
        Ok(_) => panic!("dispatch was accepted"),
        Err(error) => *error.downcast::<ForgeError>().unwrap(),
    }
}

async fn answer_of<T>(dispatched: Dispatched<T>) -> ForgeError {
    match dispatched {
        Ok(future) => match future.await {
            Ok(_) => panic!("dispatch answered"),
            Err(error) => *error.downcast::<ForgeError>().unwrap(),
        },
        Err(error) => *error.downcast::<ForgeError>().unwrap(),
    }
}

#[tokio::test]
async fn a_native_provider_goes_native_and_providers_without_a_backend_are_refused() {
    let (router, native) = router(Ok(NativeSelection::all()));
    assert_eq!(
        router.route("github"),
        Route::Native(NativeProvider::Github)
    );
    assert_eq!(router.route("gitlab"), Route::Refused);
    assert_eq!(router.route("acme-forge"), Route::Refused);
    let router = Arc::new(router);
    assert_eq!(
        read_summary(router.clone(), "github").await.unwrap_err(),
        NATIVE
    );
    for provider in ["gitlab", "acme-forge"] {
        assert_eq!(
            read_summary(router.clone(), provider).await.unwrap_err(),
            ForgeError::Unavailable
        );
    }
    assert_eq!(native.calls(), ["operation:github"]);
}

#[tokio::test]
async fn a_provider_outside_the_selection_is_refused_even_with_a_backend() {
    let (router, native) = router(Ok(NativeSelection::of([NativeProvider::Gitlab])));
    assert_eq!(router.route("github"), Route::Refused);
    assert_eq!(
        read_summary(Arc::new(router), "github").await.unwrap_err(),
        ForgeError::Unavailable
    );
    assert!(native.calls().is_empty());
}

#[tokio::test]
async fn a_refused_configuration_refuses_every_call() {
    for value in ["github,gitea", "0", "helper", "github"] {
        let (router, native) = router(NativeSelection::parse(Some(value)));
        assert!(router.selection().is_err(), "{value}");
        let router = Arc::new(router);
        for provider in ["github", "gitlab", "acme-forge"] {
            assert_eq!(router.route(provider), Route::Refused, "{value}");
            assert_eq!(
                read_summary(router.clone(), provider).await.unwrap_err(),
                ForgeError::Unavailable,
                "{value}"
            );
        }
        assert_eq!(
            router
                .account("https://forge.example", &SecretValue::new("t"))
                .await,
            Err(CredentialError::Unavailable)
        );
        assert!(
            router
                .gitlab_cli_source("/data".into(), "https://gitlab.com".into(), None)
                .is_none()
        );
        assert!(native.calls().is_empty(), "{value}");
    }
}

#[tokio::test]
async fn every_dispatch_kind_follows_the_route() {
    let (router, native) = router(Ok(NativeSelection::all()));
    for provider in ["github", "gitlab"] {
        let snapshot = snapshot(provider);
        let identity = snapshot.identity().clone();
        let value = SecretValue::new("router-test-token");
        let request = pull_request();
        let list = PullRequestListRef {
            cwd: "/repo".into(),
            host: "forge.example".into(),
            repository: "acme/repo".into(),
            query: None,
            author: None,
            draft: None,
            review: None,
            checks: None,
            labels: None,
            state: goat2_contracts::PullRequestListState::Open,
            involvement: goat2_contracts::PullRequestInvolvement::All,
            limit: 10,
            cursor: None,
            refresh: false,
        };
        let repository = RepositoryRef {
            cwd: "/repo".into(),
            host: "forge.example".into(),
            repository: "acme/repo".into(),
        };
        let search = PullRequestSearchRef {
            cwd: "/repo".into(),
            host: "forge.example".into(),
            relation: goat2_contracts::PullRequestSearchRelation::Authored,
            state: goat2_contracts::PullRequestListState::Open,
            repositories: None,
            organizations: None,
            query: None,
            limit: 10,
            cursor: None,
        };
        // gitlab has no backend in this router: every kind is refused before any dispatch.
        let expected = if provider == "github" {
            NATIVE
        } else {
            ForgeError::Unavailable
        };
        let ctx = context(ForgeOperation::PullRequestSummary);
        let f = || fence(&snapshot);
        let answers = [
            answer_of(router.dispatch_operation(&request, &ctx, &identity, Some(&value), f()))
                .await,
            answer_of(router.dispatch_pr_write(
                &request,
                "pr.comment",
                &json!({}),
                &identity,
                Some(&value),
                f(),
            ))
            .await,
            answer_of(router.dispatch(&request, &ctx, &identity, &value)).await,
        ];
        assert_eq!(answers, [expected; 3], "{provider}");
        // The native recorder implements only the three above; the rest answer Unavailable there.
        let rest = [
            answer_of(router.dispatch_quota_spend(&identity, Some(&value), f())).await,
            answer_of(router.dispatch_pr_read(
                &request,
                &PrReadParams::Timeline,
                &ctx,
                &identity,
                Some(&value),
                f(),
            ))
            .await,
            answer_of(router.dispatch_list(&list, &ctx, &identity, Some(&value), f())).await,
            answer_of(router.dispatch_search(&search, &ctx, &identity, Some(&value), f())).await,
            answer_of(router.dispatch_repository_parent(
                &repository,
                &ctx,
                &identity,
                Some(&value),
                f(),
            ))
            .await,
        ];
        assert_eq!(rest, [ForgeError::Unavailable; 5], "{provider}");
    }
    assert_eq!(
        native.calls(),
        [
            "operation:github",
            "write pr.comment:github",
            "summary:github"
        ]
    );
}

#[tokio::test]
async fn without_native_backends_every_route_is_unavailable() {
    let router = RouterForgeBackend::with_backends(Ok(NativeSelection::all()), []);
    let snapshot = snapshot("github");
    let identity = snapshot.identity().clone();
    assert_eq!(router.route("github"), Route::Refused);
    assert_eq!(
        error_of(router.dispatch_quota_spend(&identity, None, fence(&snapshot))),
        ForgeError::Unavailable
    );
    assert_eq!(
        router
            .account("https://forge.example", &SecretValue::new("t"))
            .await,
        Err(CredentialError::Unavailable)
    );
    assert!(
        router
            .gitlab_cli_source("/data".into(), "https://gitlab.com".into(), None)
            .is_none()
    );
    assert!(router.quota_report().is_empty());
}

#[tokio::test]
async fn the_gitea_token_check_follows_the_forgejo_route() {
    let native = Arc::new(NativeRecorder(Recorder::new(NATIVE))) as Arc<dyn NativeForgeBackend>;
    let token = SecretValue::new("t");
    let forgejo = || Ok(NativeSelection::of([NativeProvider::Forgejo]));
    let routed = RouterForgeBackend::with_backends(forgejo(), [(NativeProvider::Forgejo, native)]);
    assert_eq!(
        routed.account("https://forge.example", &token).await,
        Ok("native-account".into())
    );
    let refused = RouterForgeBackend::with_backends(forgejo(), []);
    assert_eq!(
        refused.account("https://forge.example", &token).await,
        Err(CredentialError::Unavailable)
    );
}

// Step 6B: with GOAT2_FORGE_NATIVE unset every one of the seven providers is native, and the
// production router has no other place to send a call.
#[test]
fn unset_routes_all_seven_providers_natively() {
    let context = NativeContext::default();
    let router = RouterForgeBackend::production(NativeSelection::parse(None), &context);
    assert_eq!(router.selection(), Ok(&NativeSelection::all()));
    for provider in NativeProvider::ALL {
        assert!(
            providers::build(provider, &context).is_some(),
            "{provider:?} has a native backend"
        );
        assert_eq!(
            router.route(provider.slug()),
            Route::Native(provider),
            "{provider:?}"
        );
    }
    // A provider slug GOAT does not know is refused.
    assert_eq!(router.route("gitea"), Route::Refused);
    // The GitLab CLI login comes from the native GitLab backend.
    assert!(
        router
            .gitlab_cli_source("/data".into(), "https://gitlab.com".into(), None)
            .is_some()
    );
}

// Step 6B: the former escape hatch and partial lists asked for the removed Node forge helper. The
// production router refuses every forge call for them (the host logs the migration error) instead
// of silently running natively.
#[test]
fn the_former_escape_hatch_refuses_every_forge_call() {
    let context = NativeContext::default();
    for value in [
        "0",
        "off",
        "false",
        "helper",
        "none",
        "github",
        "github,gitlab",
    ] {
        let router = RouterForgeBackend::production(NativeSelection::parse(Some(value)), &context);
        assert_eq!(
            router.selection(),
            Err(&NativeConfigError::HelperRemoved),
            "{value}"
        );
        for provider in NativeProvider::ALL {
            assert_eq!(
                router.route(provider.slug()),
                Route::Refused,
                "{value} {provider:?}"
            );
        }
        assert!(
            router
                .gitlab_cli_source("/data".into(), "https://gitlab.com".into(), None)
                .is_none(),
            "{value}"
        );
        assert!(router.quota_report().is_empty(), "{value}");
    }
}
