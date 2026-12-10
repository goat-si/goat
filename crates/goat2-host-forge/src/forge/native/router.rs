//! [RouterForgeBackend]: the one credential-scoped backend `ForgeService` and `ForgeHost` talk to.

use std::{collections::HashMap, path::PathBuf, sync::Arc};

use async_trait::async_trait;
use futures_util::future::BoxFuture;
use goat2_contracts::PullRequestSummary;
use serde_json::Value;

use super::{
    ForgeHttpConfig, NativeConfigError, NativeProvider, NativeSelection, fenced, providers,
};
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeBackendError, ForgeError, ForgeRead, PrReadParams,
    PullRequestListRef, PullRequestRef, PullRequestSearchRef, RepositoryRef, ScopedForgeBackend,
    credentials::{CredentialError, CredentialIdentity, CredentialSource},
    gitea_credentials::GiteaAccountReader,
    helper::{GitLabCliCredentialSource, HelperBackend, QuotaReport},
};
use crate::secrets::SecretValue;

/// What a native provider backend implements: every credential-scoped forge operation
/// ([ScopedForgeBackend]; an operation it leaves at the default answers `Unavailable`), plus the
/// credential checks the helper used to do for that provider.
#[async_trait]
pub trait NativeForgeBackend: ScopedForgeBackend {
    /// The account a Forgejo/Gitea token belongs to, read with that token alone on `origin`
    /// (the helper's `forge.providers` viewer read). `None`: this backend does not do it.
    async fn token_account(
        &self,
        _origin: &str,
        _token: &SecretValue,
    ) -> Option<Result<String, CredentialError>> {
        None
    }

    /// The provider CLI's own login (glab for GitLab) as a credential source. `None`: not offered.
    fn cli_credential_source(
        &self,
        _cwd: PathBuf,
        _origin: String,
        _account: Option<String>,
    ) -> Option<Arc<dyn CredentialSource>> {
        None
    }

    /// Release connections and background work at host shutdown.
    async fn shutdown(&self) {}
}

/// What native backends are built from.
#[derive(Clone, Debug, Default)]
pub struct NativeContext {
    pub http: ForgeHttpConfig,
    /// The host's credential context folder (its data folder): a call from exactly this folder
    /// names its pull request by URL and needs no checkout (the helper's `credentialContext`).
    pub credential_context: Option<PathBuf>,
}

/// Where one provider's calls go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Helper,
    Native(NativeProvider),
    /// Selected as native without a native backend, unknown under `all`, or a refused
    /// configuration: the call answers `Unavailable` and never reaches the helper.
    Refused,
}

/// Routes each call by the admitted credential's provider: to the provider's native backend (the
/// default) or to the forge helper when `GOAT2_FORGE_NATIVE` left that provider on it.
pub struct RouterForgeBackend {
    helper: Option<Arc<HelperBackend>>,
    fallback: Option<Arc<dyn ScopedForgeBackend>>,
    natives: HashMap<NativeProvider, Arc<dyn NativeForgeBackend>>,
    selection: Result<NativeSelection, NativeConfigError>,
}

impl std::fmt::Debug for RouterForgeBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RouterForgeBackend")
            .field("helper", &self.helper.is_some())
            .field("fallback", &self.fallback.is_some())
            .field("natives", &self.natives.keys().collect::<Vec<_>>())
            .field("selection", &self.selection)
            .finish()
    }
}

impl RouterForgeBackend {
    /// Every call to the helper: today's behavior, and every test host's.
    pub fn helper_only(helper: Arc<HelperBackend>) -> Self {
        Self::from_selection(
            Some(helper),
            Ok(NativeSelection::helper_only()),
            &NativeContext::default(),
        )
    }

    /// The production router: `GOAT2_FORGE_NATIVE` read from this process.
    pub fn from_env(
        make_helper: impl FnOnce() -> Option<Arc<HelperBackend>>,
        context: &NativeContext,
    ) -> Self {
        Self::production(NativeSelection::from_env(), make_helper, context)
    }

    /// The production router for `selection`. `make_helper` runs only when some call can still
    /// reach the forge helper ([NativeSelection::uses_helper]): with every provider native (the
    /// default) the host holds no [HelperBackend] at all, so nothing can start the Node child. A
    /// refused configuration refuses every call and needs no helper either.
    pub fn production(
        selection: Result<NativeSelection, NativeConfigError>,
        make_helper: impl FnOnce() -> Option<Arc<HelperBackend>>,
        context: &NativeContext,
    ) -> Self {
        let helper = match &selection {
            Ok(selection) if selection.uses_helper() => make_helper(),
            _ => None,
        };
        if matches!(&selection, Ok(selection) if selection.is_helper_only()) {
            tracing::warn!(
                target: "goat2::forge::native",
                helper = helper.is_some(),
                "GOAT2_FORGE_NATIVE keeps every forge provider on the Node forge helper (escape hatch)"
            );
        }
        Self::from_selection(helper, selection, context)
    }

    /// Build native backends for the selected providers (a provider without one is refused).
    pub fn from_selection(
        helper: Option<Arc<HelperBackend>>,
        selection: Result<NativeSelection, NativeConfigError>,
        context: &NativeContext,
    ) -> Self {
        let natives = match &selection {
            Ok(selection) => selection
                .providers()
                .filter_map(|provider| providers::build(provider, context).map(|b| (provider, b)))
                .collect(),
            Err(_) => HashMap::new(),
        };
        let router = Self {
            fallback: helper
                .clone()
                .map(|helper| helper as Arc<dyn ScopedForgeBackend>),
            helper,
            natives,
            selection,
        };
        router.log_selection();
        router
    }

    /// A router over any fallback backend and explicit native backends (tests and provider lanes).
    pub fn with_backends(
        fallback: Option<Arc<dyn ScopedForgeBackend>>,
        selection: Result<NativeSelection, NativeConfigError>,
        natives: impl IntoIterator<Item = (NativeProvider, Arc<dyn NativeForgeBackend>)>,
    ) -> Self {
        Self {
            helper: None,
            fallback,
            natives: natives.into_iter().collect(),
            selection,
        }
    }

    /// True when the router can answer nothing differently from having no forge backend at all:
    /// no helper, no fallback and every provider on the (absent) helper.
    pub fn is_inert(&self) -> bool {
        self.fallback.is_none()
            && matches!(&self.selection, Ok(selection) if selection.is_helper_only())
    }

    pub fn selection(&self) -> Result<&NativeSelection, &NativeConfigError> {
        self.selection.as_ref()
    }

    /// The helper this router falls back to, for helper-only diagnostics.
    pub fn helper(&self) -> Option<&Arc<HelperBackend>> {
        self.helper.as_ref()
    }

    pub fn route(&self, provider: &str) -> Route {
        let Ok(selection) = &self.selection else {
            return Route::Refused;
        };
        match NativeProvider::from_slug(provider) {
            Some(native) if selection.is_native(native) => {
                if self.natives.contains_key(&native) {
                    Route::Native(native)
                } else {
                    Route::Refused
                }
            }
            Some(_) => Route::Helper,
            // A provider the router does not know stays with the helper, which refuses it, unless
            // every provider was moved off the helper.
            None if *selection == NativeSelection::all() => Route::Refused,
            None => Route::Helper,
        }
    }

    fn target(&self, provider: &str) -> Result<&dyn ScopedForgeBackend, ForgeBackendError> {
        let unavailable = || Box::new(ForgeError::Unavailable) as ForgeBackendError;
        match self.route(provider) {
            Route::Helper => self.fallback.as_deref().ok_or_else(unavailable),
            Route::Native(native) => self
                .natives
                .get(&native)
                .map(|backend| backend.as_ref() as &dyn ScopedForgeBackend)
                .ok_or_else(unavailable),
            Route::Refused => Err(unavailable()),
        }
    }

    fn native(&self, provider: NativeProvider) -> Result<Option<&dyn NativeForgeBackend>, ()> {
        match self.route(provider.slug()) {
            Route::Helper => Ok(None),
            Route::Native(native) => Ok(self.natives.get(&native).map(AsRef::as_ref)),
            Route::Refused => Err(()),
        }
    }

    /// The GitLab CLI (glab) login as a credential source, from whichever side serves GitLab.
    pub fn gitlab_cli_source(
        &self,
        cwd: PathBuf,
        origin: String,
        account: Option<String>,
    ) -> Option<Arc<dyn CredentialSource>> {
        match self.native(NativeProvider::Gitlab) {
            Ok(None) => self.helper.as_ref().map(|helper| {
                Arc::new(GitLabCliCredentialSource::new(
                    helper.clone(),
                    cwd,
                    origin,
                    account,
                )) as Arc<dyn CredentialSource>
            }),
            Ok(Some(native)) => native.cli_credential_source(cwd, origin, account),
            Err(()) => None,
        }
    }

    /// Retire the helper child and every native backend.
    pub async fn shutdown(&self) {
        if let Some(helper) = &self.helper {
            let _ = helper.shutdown().await;
        }
        for backend in self.natives.values() {
            backend.shutdown().await;
        }
    }

    fn log_selection(&self) {
        match &self.selection {
            Err(error) => tracing::error!(
                target: "goat2::forge::native",
                "{error}; every forge request is refused until it is fixed or unset"
            ),
            Ok(selection) if !selection.is_helper_only() => {
                let native: Vec<_> = selection.providers().map(NativeProvider::slug).collect();
                let refused: Vec<_> = selection
                    .providers()
                    .filter(|provider| !self.natives.contains_key(provider))
                    .map(NativeProvider::slug)
                    .collect();
                tracing::info!(
                    target: "goat2::forge::native",
                    ?native,
                    ?refused,
                    helper = self.helper.is_some(),
                    "native forge providers selected; selected providers without a native backend are refused"
                );
            }
            Ok(_) => {}
        }
    }
}

#[async_trait]
impl GiteaAccountReader for RouterForgeBackend {
    async fn account(&self, origin: &str, token: &SecretValue) -> Result<String, CredentialError> {
        match self.native(NativeProvider::Forgejo) {
            Ok(None) => match &self.helper {
                Some(helper) => helper.forgejo_token_account(origin, token).await,
                None => Err(CredentialError::Unavailable),
            },
            Ok(Some(native)) => native
                .token_account(origin, token)
                .await
                .unwrap_or(Err(CredentialError::Unavailable)),
            Err(()) => Err(CredentialError::Unavailable),
        }
    }
}

type Dispatched<T> = Result<BoxFuture<'static, Result<T, ForgeBackendError>>, ForgeBackendError>;

impl ScopedForgeBackend for RouterForgeBackend {
    fn quota_report(&self) -> Vec<QuotaReport> {
        let mut report = self
            .fallback
            .as_ref()
            .map(|fallback| fallback.quota_report())
            .unwrap_or_default();
        for provider in NativeProvider::ALL {
            if let Some(backend) = self.natives.get(&provider) {
                report.extend(backend.quota_report());
            }
        }
        report
    }
    fn dispatch_repository_parent(
        &self,
        request: &RepositoryRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        let dispatched = self
            .target(identity.provider())?
            .dispatch_repository_parent(request, context, identity, value, fence.clone())?;
        Ok(Box::pin(fenced(fence, dispatched)))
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
        let dispatched = self.target(identity.provider())?.dispatch_pr_write(
            request,
            method,
            input,
            identity,
            value,
            fence.clone(),
        )?;
        Ok(Box::pin(fenced(fence, dispatched)))
    }
    fn dispatch_quota_spend(
        &self,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<Value> {
        let dispatched = self.target(identity.provider())?.dispatch_quota_spend(
            identity,
            value,
            fence.clone(),
        )?;
        Ok(Box::pin(fenced(fence, dispatched)))
    }
    fn dispatch_pr_read(
        &self,
        request: &PullRequestRef,
        params: &PrReadParams,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        let dispatched = self.target(identity.provider())?.dispatch_pr_read(
            request,
            params,
            context,
            identity,
            value,
            fence.clone(),
        )?;
        Ok(Box::pin(fenced(fence, dispatched)))
    }
    fn dispatch_list(
        &self,
        request: &PullRequestListRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        let dispatched = self.target(identity.provider())?.dispatch_list(
            request,
            context,
            identity,
            value,
            fence.clone(),
        )?;
        Ok(Box::pin(fenced(fence, dispatched)))
    }
    fn dispatch_search(
        &self,
        request: &PullRequestSearchRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        let dispatched = self.target(identity.provider())?.dispatch_search(
            request,
            context,
            identity,
            value,
            fence.clone(),
        )?;
        Ok(Box::pin(fenced(fence, dispatched)))
    }
    fn dispatch(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: &SecretValue,
    ) -> Dispatched<PullRequestSummary> {
        self.target(identity.provider())?
            .dispatch(request, context, identity, value)
    }
    fn dispatch_operation(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        let dispatched = self.target(identity.provider())?.dispatch_operation(
            request,
            context,
            identity,
            value,
            fence.clone(),
        )?;
        Ok(Box::pin(fenced(fence, dispatched)))
    }
}
