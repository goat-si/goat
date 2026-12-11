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

/// Records every dispatch it receives and fails each with its own error, so a test sees which
/// side a call reached.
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

const HELPER: ForgeError = ForgeError::NotFound;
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

/// A router with a recording helper and a recording native GitHub backend.
fn router(
    selection: Result<NativeSelection, NativeConfigError>,
) -> (RouterForgeBackend, Arc<Recorder>, Arc<Recorder>) {
    let helper = Recorder::new(HELPER);
    let native = Recorder::new(NATIVE);
    let router = RouterForgeBackend::with_backends(
        Some(helper.clone() as Arc<dyn ScopedForgeBackend>),
        selection,
        [(
            NativeProvider::Github,
            Arc::new(NativeRecorder(native.clone())) as Arc<dyn NativeForgeBackend>,
        )],
    );
    (router, helper, native)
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
async fn helper_only_sends_every_provider_to_the_helper_even_with_a_native_backend() {
    let (router, helper, native) = router(Ok(NativeSelection::helper_only()));
    let router = Arc::new(router);
    for provider in ["github", "gitlab", "forgejo", "acme-forge"] {
        assert_eq!(
            read_summary(router.clone(), provider).await.unwrap_err(),
            HELPER
        );
    }
    assert_eq!(
        helper.calls(),
        [
            "operation:github",
            "operation:gitlab",
            "operation:forgejo",
            "operation:acme-forge"
        ]
    );
    assert!(native.calls().is_empty());
}

#[tokio::test]
async fn a_selected_provider_goes_native_and_the_rest_stay_on_the_helper() {
    let (router, helper, native) = router(NativeSelection::parse(Some("github")));
    let router = Arc::new(router);
    assert_eq!(
        read_summary(router.clone(), "github").await.unwrap_err(),
        NATIVE
    );
    assert_eq!(
        read_summary(router.clone(), "gitlab").await.unwrap_err(),
        HELPER
    );
    assert_eq!(native.calls(), ["operation:github"]);
    assert_eq!(helper.calls(), ["operation:gitlab"]);
}

#[tokio::test]
async fn a_selected_provider_without_a_native_backend_is_refused_never_sent_to_the_helper() {
    let (router, helper, native) = router(NativeSelection::parse(Some("gitlab")));
    assert_eq!(router.route("gitlab"), Route::Refused);
    assert_eq!(
        read_summary(Arc::new(router), "gitlab").await.unwrap_err(),
        ForgeError::Unavailable
    );
    assert!(helper.calls().is_empty());
    assert!(native.calls().is_empty());
}

#[tokio::test]
async fn all_moves_every_provider_off_the_helper() {
    let (router, helper, native) = router(NativeSelection::parse(Some("all")));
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
    assert!(helper.calls().is_empty());
    assert_eq!(native.calls(), ["operation:github"]);
}

#[tokio::test]
async fn a_refused_configuration_refuses_every_call() {
    let (router, helper, native) = router(NativeSelection::parse(Some("github,gitea")));
    assert!(!router.is_inert());
    let router = Arc::new(router);
    for provider in ["github", "gitlab", "acme-forge"] {
        assert_eq!(router.route(provider), Route::Refused);
        assert_eq!(
            read_summary(router.clone(), provider).await.unwrap_err(),
            ForgeError::Unavailable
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
    assert!(helper.calls().is_empty());
    assert!(native.calls().is_empty());
}

#[tokio::test]
async fn every_dispatch_kind_follows_the_route() {
    let (router, helper, native) = router(NativeSelection::parse(Some("github")));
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
        let expected = if provider == "github" { NATIVE } else { HELPER };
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
        let expected_rest = if provider == "github" {
            ForgeError::Unavailable
        } else {
            HELPER
        };
        assert_eq!(rest, [expected_rest; 5], "{provider}");
    }
    assert_eq!(
        native.calls(),
        [
            "operation:github",
            "write pr.comment:github",
            "summary:github"
        ]
    );
    assert_eq!(
        helper.calls(),
        [
            "operation:gitlab",
            "write pr.comment:gitlab",
            "summary:gitlab",
            "quota_spend:gitlab",
            "pr_read:gitlab",
            "list:gitlab",
            "search:gitlab",
            "repository_parent:gitlab"
        ]
    );
}

#[tokio::test]
async fn without_a_helper_helper_routes_are_unavailable() {
    let router = RouterForgeBackend::with_backends(None, Ok(NativeSelection::helper_only()), []);
    assert!(router.is_inert());
    let snapshot = snapshot("github");
    let identity = snapshot.identity().clone();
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
    let routed = RouterForgeBackend::with_backends(
        None,
        NativeSelection::parse(Some("forgejo")),
        [(NativeProvider::Forgejo, native)],
    );
    assert_eq!(
        routed.account("https://forge.example", &token).await,
        Ok("native-account".into())
    );
    let refused =
        RouterForgeBackend::with_backends(None, NativeSelection::parse(Some("forgejo")), []);
    assert_eq!(
        refused.account("https://forge.example", &token).await,
        Err(CredentialError::Unavailable)
    );
}

#[test]
fn production_selection_routes_selected_providers_native_only_when_a_backend_exists() {
    let context = NativeContext::default();
    let helper_off =
        RouterForgeBackend::from_selection(None, NativeSelection::parse(Some("0")), &context);
    assert!(
        helper_off.is_inert(),
        "GOAT2_FORGE_NATIVE=0 without a helper keeps the host without a forge backend"
    );
    let selected = RouterForgeBackend::from_selection(
        None,
        NativeSelection::parse(Some("github,gitlab")),
        &context,
    );
    assert!(!selected.is_inert());
    assert_eq!(selected.route("forgejo"), Route::Helper);
    for provider in [NativeProvider::Github, NativeProvider::Gitlab] {
        let expected = if providers::build(provider, &context).is_some() {
            Route::Native(provider)
        } else {
            Route::Refused
        };
        assert_eq!(selected.route(provider.slug()), expected, "{provider:?}");
    }
}

/// A helper factory that counts its calls and builds a helper whose program does not exist, so
/// a test can tell whether the router asked for one.
fn counting_helper(
    calls: &std::sync::atomic::AtomicUsize,
) -> Option<Arc<crate::forge::helper::HelperBackend>> {
    calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Some(Arc::new(crate::forge::helper::HelperBackend::new(
        crate::forge::helper::HelperConfig {
            program: std::env::temp_dir().join("goat2-no-forge-helper-here"),
            args: Vec::new(),
            initialize: json!({ "protocol": 1, "driver": "v1" }),
            timeout: std::time::Duration::from_secs(1),
            initialization_timeout: None,
            run_as_node: false,
        },
    )))
}

// Step 6A: with GOAT2_FORGE_NATIVE unset every provider is native, and the production router
// never builds the forge helper, so nothing can start the Node child.
#[test]
fn unset_routes_all_seven_providers_natively_and_never_builds_the_helper() {
    let context = NativeContext::default();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let router = RouterForgeBackend::production(
        NativeSelection::parse(None),
        || counting_helper(&calls),
        &context,
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(router.helper().is_none());
    assert!(!router.is_inert());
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
    // A provider slug the router does not know is refused, never sent to a helper.
    assert_eq!(router.route("gitea"), Route::Refused);
    // The GitLab CLI login and the Gitea token check come from the native side too.
    assert!(
        router
            .gitlab_cli_source("/data".into(), "https://gitlab.com".into(), None)
            .is_some()
    );
    // A refused value refuses everything without building a helper either.
    let refused = RouterForgeBackend::production(
        NativeSelection::parse(Some("github,gitea")),
        || counting_helper(&calls),
        &context,
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(refused.route("github"), Route::Refused);
}

#[test]
fn the_escape_hatch_builds_the_helper_and_routes_every_provider_to_it() {
    let context = NativeContext::default();
    for value in ["0", "off", "false", "helper", "none"] {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let router = RouterForgeBackend::production(
            NativeSelection::parse(Some(value)),
            || counting_helper(&calls),
            &context,
        );
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "{value}"
        );
        assert!(router.helper().is_some(), "{value}");
        for provider in NativeProvider::ALL {
            assert_eq!(
                router.route(provider.slug()),
                Route::Helper,
                "{value} {provider:?}"
            );
        }
        assert_eq!(router.route("gitea"), Route::Helper, "{value}");
    }
    // A partial list keeps the helper for the providers it leaves there.
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let partial = RouterForgeBackend::production(
        NativeSelection::parse(Some("github")),
        || counting_helper(&calls),
        &context,
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(
        partial.route("github"),
        Route::Native(NativeProvider::Github)
    );
    assert_eq!(partial.route("gitlab"), Route::Helper);
}
