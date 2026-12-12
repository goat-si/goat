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
    quota::QuotaReport,
};
use crate::secrets::SecretValue;

/// What a native provider backend implements: every credential-scoped forge operation
/// ([ScopedForgeBackend]; an operation it leaves at the default answers `Unavailable`), plus the
/// credential checks that belong to that provider.
#[async_trait]
pub trait NativeForgeBackend: ScopedForgeBackend {
    /// The account a Forgejo/Gitea token belongs to, read with that token alone on `origin`
    /// (the `forge.providers` viewer read). `None`: this backend does not do it.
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
    /// names its pull request by URL and needs no checkout.
    pub credential_context: Option<PathBuf>,
}

/// Where one provider's calls go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Native(NativeProvider),
    /// Outside the selection, selected without a native backend, a provider slug GOAT does not
    /// know, or a refused configuration: the call answers `Unavailable`.
    Refused,
}

/// Routes each call by the admitted credential's provider to that provider's native backend.
pub struct RouterForgeBackend {
    natives: HashMap<NativeProvider, Arc<dyn NativeForgeBackend>>,
    selection: Result<NativeSelection, NativeConfigError>,
}

impl std::fmt::Debug for RouterForgeBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RouterForgeBackend")
            .field("natives", &self.natives.keys().collect::<Vec<_>>())
            .field("selection", &self.selection)
            .finish()
    }
}

impl RouterForgeBackend {
    /// The production router: `GOAT2_FORGE_NATIVE` read from this process.
    pub fn from_env(context: &NativeContext) -> Self {
        Self::production(NativeSelection::from_env(), context)
    }

    /// The production router for `selection`. A refused configuration (including a value that
    /// asks for the removed Node forge helper) refuses every call and is logged as an error.
    pub fn production(
        selection: Result<NativeSelection, NativeConfigError>,
        context: &NativeContext,
    ) -> Self {
        Self::from_selection(selection, context)
    }

    /// Build native backends for the selected providers (a provider without one is refused).
    pub fn from_selection(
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
        let router = Self { natives, selection };
        router.log_selection();
        router
    }

    /// A router over explicit native backends (tests and provider lanes).
    pub fn with_backends(
        selection: Result<NativeSelection, NativeConfigError>,
        natives: impl IntoIterator<Item = (NativeProvider, Arc<dyn NativeForgeBackend>)>,
    ) -> Self {
        Self {
            natives: natives.into_iter().collect(),
            selection,
        }
    }

    pub fn selection(&self) -> Result<&NativeSelection, &NativeConfigError> {
        self.selection.as_ref()
    }

    pub fn route(&self, provider: &str) -> Route {
        let Ok(selection) = &self.selection else {
            return Route::Refused;
        };
        match NativeProvider::from_slug(provider) {
            Some(native) if selection.is_native(native) && self.natives.contains_key(&native) => {
                Route::Native(native)
            }
            _ => Route::Refused,
        }
    }

    fn target(&self, provider: &str) -> Result<&dyn ScopedForgeBackend, ForgeBackendError> {
        self.native(provider)
            .map(|backend| backend as &dyn ScopedForgeBackend)
            .ok_or_else(|| Box::new(ForgeError::Unavailable) as ForgeBackendError)
    }

    fn native(&self, provider: &str) -> Option<&dyn NativeForgeBackend> {
        match self.route(provider) {
            Route::Native(native) => self.natives.get(&native).map(AsRef::as_ref),
            Route::Refused => None,
        }
    }

    /// The GitLab CLI (glab) login as a credential source, from the native GitLab backend.
    pub fn gitlab_cli_source(
        &self,
        cwd: PathBuf,
        origin: String,
        account: Option<String>,
    ) -> Option<Arc<dyn CredentialSource>> {
        self.native(NativeProvider::Gitlab.slug())?
            .cli_credential_source(cwd, origin, account)
    }

    /// Release every native backend.
    pub async fn shutdown(&self) {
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
            Ok(selection) => {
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
                    "native forge providers selected; selected providers without a native backend are refused"
                );
            }
        }
    }
}

#[async_trait]
impl GiteaAccountReader for RouterForgeBackend {
    async fn account(&self, origin: &str, token: &SecretValue) -> Result<String, CredentialError> {
        match self.native(NativeProvider::Forgejo.slug()) {
            Some(native) => native
                .token_account(origin, token)
                .await
                .unwrap_or(Err(CredentialError::Unavailable)),
            None => Err(CredentialError::Unavailable),
        }
    }
}

type Dispatched<T> = Result<BoxFuture<'static, Result<T, ForgeBackendError>>, ForgeBackendError>;

impl ScopedForgeBackend for RouterForgeBackend {
    fn quota_report(&self) -> Vec<QuotaReport> {
        let mut report = Vec::new();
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
    fn dispatch_repo_activity_feed(
        &self,
        request: &RepositoryRef,
        input: &Value,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<Value> {
        let dispatched = self
            .target(identity.provider())?
            .dispatch_repo_activity_feed(request, input, identity, value, fence.clone())?;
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
