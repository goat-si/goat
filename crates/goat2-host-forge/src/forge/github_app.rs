//! GitHub App device sign-in with refresh, as a stored forge credential (forge lane L2,
//! docs/design/forge-github-app.md).
//!
//! Adapted from T3 Code (github.com/pingdotgg/t3code @ 1516df5c74d)
//! packages/source-control-github/src/server/GitHubAppSignIn.ts:1-468:
//! Copyright (c) 2026 T3 Tools Inc. Licensed under the MIT License (LICENSES/T3-Code-MIT.txt).
//! Ported to Rust: session shape (:30-36), token grant handling (:44-63), refresh ahead of expiry with
//! a compare on the stored session (:154-165, :182-247), serve a still-valid token when a refresh
//! fails (:249-296), device-code poll (:308-376), start/replace/cancel (:378-465).
//!
//! GOAT 2 changes: the access token is a normal stored credential (CredentialStore, lane F's order
//! step 1) whose account is verified with GET /user before it is stored (fail closed, as #4148);
//! the refresh token is sealed with AES-256-GCM under a key kept in the host's secrets folder; every
//! commit compares the record generation, so a stale refresh or an old device flow never overwrites a
//! sign-out or a newer sign-in; a background refresher keeps the stored token fresh for the plain
//! stored source; only allowlisted hosts with an exact endpoint origin are used.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::{AbortHandle, Abortable};
use goat2_contracts::{
    ForgeGithubAppAction, ForgeGithubAppHostStatus, ForgeGithubAppOutcome, ForgeGithubAppPrompt,
    ForgeGithubAppResult, ForgeGithubAppState, ForgeGithubAppStatus,
};
use rand::RngCore;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use serde::Deserialize;
use tokio::sync::Notify;

use super::cli_credentials::normalize_host;
use super::credentials::{
    AppExpect, AppGate, AppRecordView, AppSession, CredentialError, CredentialId,
    CredentialMetadata, CredentialSnapshot, CredentialSource, CredentialStore, SealedValue,
};
use crate::secrets::{FileSecretStore, SecretStore, SecretValue};

#[path = "github_app_config.rs"]
mod config;
use config::{
    ConfigState, DeviceCodeResponse, Grant, HttpError, NOT_CONFIGURED, TokenResponse, load_config,
    valid_login, validate_device_code, validate_grant,
};
#[path = "github_app_tasks.rs"]
mod tasks;
pub use config::{GithubAppConfig, GithubAppOptions, GithubEndpoints, endpoints_for};
use tasks::{poll_flow, refresher_loop};

/// Refresh this long before the access token expires (T3 REFRESH_MARGIN_MS, :29).
const REFRESH_MARGIN_MS: i64 = 5 * 60 * 1000;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const BODY_CAP: usize = 64 * 1024;
const KEY_NAME: &str = "forge-app-session-key";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const REFRESHER_MIN: Duration = Duration::from_secs(30);
const REFRESHER_MAX: Duration = Duration::from_secs(5 * 60);
const IDENTITY_ATTEMPTS: usize = 3;

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

/// A refusal shown to the user. Messages are fixed texts plus host names; never a token.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GithubAppError {
    #[error("{0}")]
    InvalidRequest(String),
    #[error("{0}")]
    NotConfigured(String),
    #[error("{0}")]
    Unavailable(String),
}

// ---------------------------------------------------------------------------------------------
// The sign-in service
// ---------------------------------------------------------------------------------------------

/// GitHub App sign-in for one host data dir. Cheap to clone.
#[derive(Clone)]
pub struct GithubAppCredentials {
    inner: Arc<Inner>,
}

struct Inner {
    data_dir: PathBuf,
    store: Arc<CredentialStore>,
    options: GithubAppOptions,
    http: Option<reqwest::Client>,
    flows: Mutex<HashMap<String, HostFlows>>,
    refresh_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    key: OnceLock<[u8; 32]>,
    wake: Arc<Notify>,
    next_flow: AtomicU64,
    refresher_started: AtomicBool,
    /// Itself, so the store's admission check can start the refresher.
    me: OnceLock<Weak<Inner>>,
}

#[derive(Default)]
struct HostFlows {
    current: Option<Flow>,
    last: Option<ForgeGithubAppResult>,
}

struct Flow {
    id: u64,
    /// None until GitHub answered the device-code request.
    prompt: Option<ForgeGithubAppPrompt>,
    abort: AbortHandle,
}

/// What one refresh attempt did; for the refresher and tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshOutcome {
    /// Not an active App record.
    NotApp,
    /// Nothing due.
    Fresh,
    Refreshed,
    /// The record changed meanwhile (sign-out or newer sign-in); nothing written.
    Superseded,
    /// Kept: a network or GitHub failure; the current token stays until it expires.
    Kept,
    /// Signed out: GitHub ended the session, the account changed, or the app config no longer
    /// covers it.
    SignedOut,
}

fn result(outcome: ForgeGithubAppOutcome, message: impl Into<String>) -> ForgeGithubAppResult {
    ForgeGithubAppResult {
        outcome,
        message: message.into(),
    }
}

fn origin_of(host: &str) -> String {
    format!("https://{host}")
}

impl GithubAppCredentials {
    pub fn new(data_dir: PathBuf, store: Arc<CredentialStore>, options: GithubAppOptions) -> Self {
        let https_only = options.endpoints.is_none();
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(REQUEST_TIMEOUT)
            .https_only(https_only)
            .user_agent("GOAT2")
            .build()
            .ok();
        let this = Self {
            inner: Arc::new(Inner {
                data_dir,
                store,
                options,
                http,
                flows: Mutex::new(HashMap::new()),
                refresh_locks: Mutex::new(HashMap::new()),
                key: OnceLock::new(),
                wake: Arc::new(Notify::new()),
                next_flow: AtomicU64::new(1),
                refresher_started: AtomicBool::new(false),
                me: OnceLock::new(),
            }),
        };
        let _ = this.inner.me.set(Arc::downgrade(&this.inner));
        let gate: Arc<dyn AppGate> = this.inner.clone();
        this.inner.store.set_app_gate(Arc::downgrade(&gate));
        this.inner.ensure_refresher();
        this
    }

    /// Run one frame action. Every action answers the full status.
    pub async fn handle(
        &self,
        action: ForgeGithubAppAction,
        host: Option<&str>,
    ) -> Result<ForgeGithubAppStatus, GithubAppError> {
        self.inner.ensure_refresher();
        match action {
            ForgeGithubAppAction::Status => {}
            ForgeGithubAppAction::Start => {
                let host = self.allowed_host(host)?;
                self.start(&host).await?;
            }
            ForgeGithubAppAction::Cancel => {
                let host = self.allowed_host(host)?;
                self.cancel(&host);
            }
            ForgeGithubAppAction::SignOut => {
                let host = self.checked_host(host)?;
                self.sign_out(&host)?;
            }
        }
        Ok(self.status())
    }

    /// Refreshing source for lane F's lookup order: Some when the stored record for `host` is an
    /// active App session on an allowed host. Each snapshot refreshes first when due and fails
    /// closed once the access token has expired.
    pub fn source_for_host(&self, host: &str) -> Option<Arc<dyn CredentialSource>> {
        let host = normalize_host(host)?;
        let ConfigState::On(config) = self.config() else {
            return None;
        };
        if !config.allows(&host) {
            return None;
        }
        let origin = origin_of(&host);
        let record = self.inner.store.app_records().ok()?.into_iter().find(|r| {
            r.origin == origin
                && r.active
                && r.app
                    .as_ref()
                    .is_some_and(|a| a.client_id == config.client_id && a.host == host)
        })?;
        Some(Arc::new(GithubAppSource {
            inner: self.inner.clone(),
            id: record.id,
        }))
    }

    /// Refresh every due App record and sign out the ones the configuration no longer covers.
    /// Returns when the next record falls due (Unix ms). The background refresher calls this.
    pub async fn refresh_due(&self) -> Option<i64> {
        self.inner.sweep().await
    }

    /// Refresh one record now if it is due (tests, lane F).
    pub async fn refresh_record(&self, id: &CredentialId) -> RefreshOutcome {
        self.inner.refresh_if_due(id).await
    }

    pub fn status(&self) -> ForgeGithubAppStatus {
        self.inner.status()
    }

    fn config(&self) -> ConfigState {
        self.inner.config()
    }

    fn checked_host(&self, host: Option<&str>) -> Result<String, GithubAppError> {
        host.and_then(normalize_host).ok_or_else(|| {
            GithubAppError::InvalidRequest("A valid GitHub host is required.".into())
        })
    }

    fn allowed_host(&self, host: Option<&str>) -> Result<String, GithubAppError> {
        let host = self.checked_host(host)?;
        match self.config() {
            ConfigState::Off(reason) => Err(GithubAppError::NotConfigured(reason)),
            ConfigState::On(config) if !config.allows(&host) => {
                Err(GithubAppError::InvalidRequest(format!(
                    "{} only signs in to {}. Use the GitHub CLI or a token for {host}.",
                    config.app_name,
                    config.hosts.join(", ")
                )))
            }
            ConfigState::On(_) => Ok(host),
        }
    }

    async fn start(&self, host: &str) -> Result<(), GithubAppError> {
        let inner = &self.inner;
        let ConfigState::On(config) = inner.config() else {
            return Err(GithubAppError::NotConfigured(NOT_CONFIGURED.to_owned()));
        };
        let endpoints = inner.endpoints(host).ok_or_else(|| {
            GithubAppError::InvalidRequest("GOAT cannot sign in to this host.".to_owned())
        })?;
        let url = endpoints
            .web
            .join("login/device/code")
            .map_err(|_| GithubAppError::Unavailable("GOAT cannot sign in to this host.".into()))?;
        // Reserve the flow before any network call (review r2 P1): a cancel, sign-out or newer start
        // during the device-code request ends this flow, and it then never shows a code or stores.
        let flow_id = inner.next_flow.fetch_add(1, Ordering::SeqCst);
        let (abort, registration) = AbortHandle::new_pair();
        let expected = {
            let mut flows = inner.flows.lock().unwrap_or_else(|e| e.into_inner());
            let expected = inner.expectation(host)?;
            let entry = flows.entry(host.to_owned()).or_default();
            if let Some(old) = entry.current.take() {
                old.abort.abort();
            }
            entry.last = None;
            entry.current = Some(Flow {
                id: flow_id,
                prompt: None,
                abort,
            });
            expected
        };
        let ended =
            || GithubAppError::InvalidRequest("This sign-in was cancelled or replaced.".to_owned());
        let code: DeviceCodeResponse = match inner
            .post_form(url, &[("client_id", config.client_id.as_str())])
            .await
        {
            Ok(code) => code,
            Err(_) => {
                inner.finish(
                    host,
                    flow_id,
                    ForgeGithubAppOutcome::Failed,
                    &format!("GOAT could not reach {host} to start the sign-in."),
                );
                return Err(GithubAppError::Unavailable(format!(
                    "GOAT could not reach {host} to start the sign-in. Check the connection and try again."
                )));
            }
        };
        let now = inner.now();
        let Some((device_code, prompt, interval)) = validate_device_code(code, &endpoints, now)
        else {
            inner.finish(
                host,
                flow_id,
                ForgeGithubAppOutcome::Failed,
                &format!("{host} would not start the sign-in."),
            );
            return Err(GithubAppError::Unavailable(format!(
                "{host} would not start the sign-in. Check that the GitHub App allows device sign-in."
            )));
        };
        {
            let mut flows = inner.flows.lock().unwrap_or_else(|e| e.into_inner());
            let Some(flow) = flows
                .get_mut(host)
                .and_then(|e| e.current.as_mut())
                .filter(|f| f.id == flow_id)
            else {
                return Err(ended());
            };
            flow.prompt = Some(prompt.clone());
        }
        let task = poll_flow(
            Arc::downgrade(inner),
            host.to_owned(),
            flow_id,
            device_code,
            expected,
            prompt.expires_at,
            interval,
            config.client_id.clone(),
        );
        tokio::spawn(Abortable::new(task, registration));
        Ok(())
    }

    fn cancel(&self, host: &str) {
        let mut flows = self.inner.flows.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = flows.get_mut(host)
            && let Some(flow) = entry.current.take()
        {
            flow.abort.abort();
            entry.last = Some(result(
                ForgeGithubAppOutcome::Cancelled,
                "The sign-in was cancelled.",
            ));
        }
    }

    /// End any pending flow, then sign the host's App record out, under the flows lock so a flow
    /// can never commit after this returns.
    fn sign_out(&self, host: &str) -> Result<(), GithubAppError> {
        let inner = &self.inner;
        let mut flows = inner.flows.lock().unwrap_or_else(|e| e.into_inner());
        let entry = flows.entry(host.to_owned()).or_default();
        if let Some(flow) = entry.current.take() {
            flow.abort.abort();
        }
        let origin = origin_of(host);
        let records = inner.store.app_records().map_err(|_| storage_error())?;
        for record in records
            .iter()
            .filter(|r| r.origin == origin && r.active && r.app.is_some())
        {
            inner
                .store
                .disconnect(&record.id)
                .map_err(|_| storage_error())?;
        }
        entry.last = Some(result(
            ForgeGithubAppOutcome::SignedOut,
            format!(
                "Signed out of {host} on this machine. To revoke GOAT's access, review authorized \
                 GitHub Apps on {host}."
            ),
        ));
        drop(flows);
        inner.wake.notify_one();
        Ok(())
    }
}

fn storage_error() -> GithubAppError {
    GithubAppError::Unavailable("GOAT could not read or write its saved sign-ins.".to_owned())
}

impl AppGate for Inner {
    /// Serve an App record only while this configuration covers it and its token is valid (review
    /// r2 P1). A token close to expiry wakes the refresher.
    fn admit(&self, app: &AppSession) -> bool {
        let ConfigState::On(config) = self.config() else {
            return false;
        };
        if config.client_id != app.client_id || !config.allows(&app.host) {
            return false;
        }
        match app.access_expires_at {
            None => app.refresh.is_none(),
            Some(expires_at) => {
                let now = self.now();
                if now >= expires_at - REFRESH_MARGIN_MS {
                    self.ensure_refresher();
                    self.wake.notify_one();
                }
                now < expires_at
            }
        }
    }
}

impl Inner {
    fn ensure_refresher(&self) {
        if !self.options.refresher {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let Some(me) = self.me.get().cloned() else {
            return;
        };
        if self.refresher_started.swap(true, Ordering::SeqCst) {
            return;
        }
        handle.spawn(refresher_loop(me, self.wake.clone()));
    }

    fn now(&self) -> i64 {
        match &self.options.clock {
            Some(clock) => clock(),
            None => chrono::Utc::now().timestamp_millis(),
        }
    }

    fn config(&self) -> ConfigState {
        match &self.options.config {
            Some(config) => ConfigState::On(config.clone()),
            None if self.options.endpoints.is_some() => ConfigState::Off(NOT_CONFIGURED.to_owned()),
            None => load_config(&self.data_dir),
        }
    }

    fn endpoints(&self, host: &str) -> Option<GithubEndpoints> {
        match &self.options.endpoints {
            Some(f) => f(host),
            None => endpoints_for(host),
        }
    }

    /// What the store holds for the host's origin when a sign-in starts; refuses when another
    /// stored credential already serves the origin.
    fn expectation(&self, host: &str) -> Result<AppExpect, GithubAppError> {
        let origin = origin_of(host);
        let records = self.store.app_records().map_err(|_| storage_error())?;
        let same: Vec<&AppRecordView> = records.iter().filter(|r| r.origin == origin).collect();
        if same.iter().any(|r| r.active && r.app.is_none()) {
            return Err(GithubAppError::InvalidRequest(format!(
                "GOAT already has a saved token for {host}, and it takes precedence over GitHub App \
                 sign-in."
            )));
        }
        let apps: Vec<&&AppRecordView> = same.iter().filter(|r| r.app.is_some()).collect();
        match apps.as_slice() {
            [] => Ok(AppExpect::Absent),
            [one] => Ok(AppExpect::Record(one.id.clone(), one.generation)),
            _ => Err(storage_error()),
        }
    }

    fn key(&self) -> Result<LessSafeKey, CredentialError> {
        let bytes = match self.key.get() {
            Some(bytes) => *bytes,
            None => {
                let store = FileSecretStore::open(self.data_dir.join("secrets"))
                    .map_err(|_| CredentialError::Storage)?;
                let raw = store
                    .get_or_create_random(KEY_NAME, 32)
                    .map_err(|_| CredentialError::Storage)?;
                let bytes: [u8; 32] = raw.try_into().map_err(|_| CredentialError::Storage)?;
                *self.key.get_or_init(|| bytes)
            }
        };
        let unbound =
            UnboundKey::new(&AES_256_GCM, &bytes).map_err(|_| CredentialError::Storage)?;
        Ok(LessSafeKey::new(unbound))
    }

    fn seal(
        &self,
        id: &CredentialId,
        generation: u64,
        value: &SecretValue,
    ) -> Result<SealedValue, CredentialError> {
        let key = self.key()?;
        let mut nonce = [0u8; NONCE_LEN];
        rand::rng().fill_bytes(&mut nonce);
        let mut buf = value.expose().as_bytes().to_vec();
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad(id, generation).as_bytes()),
            &mut buf,
        )
        .map_err(|_| CredentialError::Storage)?;
        Ok(SealedValue {
            nonce: hex(&nonce),
            ciphertext: hex(&buf),
        })
    }

    fn open(
        &self,
        id: &CredentialId,
        generation: u64,
        sealed: &SealedValue,
    ) -> Option<SecretValue> {
        let key = self.key().ok()?;
        let nonce: [u8; NONCE_LEN] = unhex(&sealed.nonce)?.try_into().ok()?;
        let mut buf = unhex(&sealed.ciphertext)?;
        let plain = key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad(id, generation).as_bytes()),
                &mut buf,
            )
            .ok()?;
        String::from_utf8(plain.to_vec()).ok().map(SecretValue::new)
    }

    fn session(
        &self,
        id: &CredentialId,
        generation: u64,
        host: &str,
        client_id: &str,
        grant: &Grant,
    ) -> Result<AppSession, CredentialError> {
        let (refresh, refresh_expires_at) = match &grant.refresh {
            Some((token, expires)) => (Some(self.seal(id, generation, token)?), Some(*expires)),
            None => (None, None),
        };
        Ok(AppSession {
            client_id: client_id.to_owned(),
            host: host.to_owned(),
            access_expires_at: grant.access_expires_at,
            refresh_expires_at,
            refresh,
        })
    }

    async fn post_form<T: for<'de> Deserialize<'de>>(
        &self,
        url: url::Url,
        body: &[(&str, &str)],
    ) -> Result<T, HttpError> {
        let http = self.http.as_ref().ok_or(HttpError::Transport)?;
        let encoded = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(body)
            .finish();
        let response = http
            .post(url)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(encoded)
            .send()
            .await
            .map_err(|_| HttpError::Transport)?;
        let bytes = read_capped(response).await?;
        serde_json::from_slice(&bytes).map_err(|_| HttpError::Transport)
    }

    /// GET /user with the token; the login or a failure (fail closed).
    async fn account_for(
        &self,
        endpoints: &GithubEndpoints,
        token: &SecretValue,
    ) -> Option<String> {
        #[derive(Deserialize)]
        struct User {
            login: String,
        }
        let http = self.http.as_ref()?;
        let url = endpoints.api.join("user").ok()?;
        for attempt in 0..IDENTITY_ATTEMPTS {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            let Ok(response) = http
                .get(url.clone())
                .bearer_auth(token.expose())
                .header(reqwest::header::ACCEPT, "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .send()
                .await
            else {
                continue;
            };
            let status = response.status();
            if status == reqwest::StatusCode::UNAUTHORIZED
                || status == reqwest::StatusCode::FORBIDDEN
            {
                return None;
            }
            let Ok(bytes) = read_capped(response).await else {
                continue;
            };
            let user: User = serde_json::from_slice(&bytes).ok()?;
            return valid_login(&user.login).then_some(user.login);
        }
        None
    }

    fn refresh_lock(&self, id: &CredentialId) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.refresh_locks.lock().unwrap_or_else(|e| e.into_inner());
        locks.retain(|_, lock| Arc::strong_count(lock) > 1);
        locks.entry(id.as_str().to_owned()).or_default().clone()
    }

    fn record(&self, id: &CredentialId) -> Option<AppRecordView> {
        self.store
            .app_records()
            .ok()?
            .into_iter()
            .find(|r| r.id == *id)
    }

    /// Refresh one App record when due (T3 token :249-296, refresh :182-247).
    async fn refresh_if_due(&self, id: &CredentialId) -> RefreshOutcome {
        let lock = self.refresh_lock(id);
        let _guard = lock.lock().await;
        let Some(record) = self.record(id) else {
            return RefreshOutcome::NotApp;
        };
        let (true, Some(app)) = (record.active, record.app.clone()) else {
            return RefreshOutcome::NotApp;
        };
        let now = self.now();
        // One configuration snapshot for the whole refresh (review r2 P2): the client id sent with the
        // refresh token is the one the session was issued to.
        let config = match self.config() {
            ConfigState::On(config)
                if config.client_id == app.client_id
                    && config.allows(&app.host)
                    && record.origin == origin_of(&app.host) =>
            {
                Some(config)
            }
            _ => None,
        };
        let Some(config) = config else {
            return self.end(
                &record,
                &app.host,
                "The GitHub App sign-in is no longer set up for this host.",
            );
        };
        let Some(access_expires_at) = app.access_expires_at else {
            return RefreshOutcome::Fresh;
        };
        if now < access_expires_at - REFRESH_MARGIN_MS {
            return RefreshOutcome::Fresh;
        }
        let refresh = app
            .refresh
            .as_ref()
            .and_then(|sealed| self.open(&record.id, record.generation, sealed));
        let refresh_live = app.refresh_expires_at.is_some_and(|t| now < t);
        let Some(refresh) = refresh.filter(|_| refresh_live) else {
            if now >= access_expires_at {
                return self.end(
                    &record,
                    &app.host,
                    "The GitHub sign-in expired. Sign in again.",
                );
            }
            return RefreshOutcome::Kept;
        };
        let Some(endpoints) = self.endpoints(&app.host) else {
            return RefreshOutcome::Kept;
        };
        let Ok(url) = endpoints.web.join("login/oauth/access_token") else {
            return RefreshOutcome::Kept;
        };
        let response: TokenResponse = match self
            .post_form(
                url,
                &[
                    ("client_id", config.client_id.as_str()),
                    ("grant_type", "refresh_token"),
                    ("refresh_token", refresh.expose()),
                ],
            )
            .await
        {
            Ok(response) => response,
            Err(_) => return RefreshOutcome::Kept,
        };
        if matches!(
            response.error.as_deref(),
            Some("bad_refresh_token" | "incorrect_client_credentials")
        ) {
            // Final: the user revoked the app, the session lapsed, or this client cannot refresh it.
            return self.end(
                &record,
                &app.host,
                "GitHub ended the sign-in. Sign in again.",
            );
        }
        let Some(grant) = validate_grant(response, self.now()) else {
            return RefreshOutcome::Kept;
        };
        // GitHub has retired the old pair now; the new one is the only usable token.
        match self.account_for(&endpoints, &grant.access).await {
            Some(login) if Some(&login) == record.account.as_ref() => {}
            _ => {
                return self.end(
                    &record,
                    &app.host,
                    "GOAT could not confirm the GitHub account after refreshing the sign-in. Sign in again.",
                );
            }
        }
        let host = app.host.clone();
        let client_id = app.client_id.clone();
        match self.store.rotate_app_session(
            &record.id,
            record.generation,
            grant.access.clone(),
            |id, generation| self.session(id, generation, &host, &client_id, &grant),
        ) {
            Ok(_) => RefreshOutcome::Refreshed,
            Err(CredentialError::Changed) => RefreshOutcome::Superseded,
            Err(_) => RefreshOutcome::Kept,
        }
    }

    /// Sign a record out only if it is still the one this refresh read (review r1 P1).
    fn end(&self, record: &AppRecordView, host: &str, message: &str) -> RefreshOutcome {
        match self
            .store
            .disconnect_if_generation(&record.id, record.generation)
        {
            Ok(true) => {
                let mut flows = self.flows.lock().unwrap_or_else(|e| e.into_inner());
                flows.entry(host.to_owned()).or_default().last =
                    Some(result(ForgeGithubAppOutcome::SignedOut, message));
                RefreshOutcome::SignedOut
            }
            Ok(false) => RefreshOutcome::Superseded,
            Err(_) => RefreshOutcome::Kept,
        }
    }

    async fn sweep(&self) -> Option<i64> {
        let records = self.store.app_records().ok()?;
        for record in records.iter().filter(|r| r.active && r.app.is_some()) {
            self.refresh_if_due(&record.id).await;
        }
        let records = self.store.app_records().ok()?;
        records
            .iter()
            .filter(|r| r.active)
            .filter_map(|r| r.app.as_ref()?.access_expires_at)
            .map(|t| t - REFRESH_MARGIN_MS)
            .min()
    }

    fn status(&self) -> ForgeGithubAppStatus {
        let config = match self.config() {
            ConfigState::On(config) => config,
            ConfigState::Off(reason) => {
                return ForgeGithubAppStatus {
                    configured: false,
                    unavailable_reason: Some(reason),
                    app_name: None,
                    install_url: None,
                    hosts: Vec::new(),
                };
            }
        };
        let records = self.store.app_records().unwrap_or_default();
        let flows = self.flows.lock().unwrap_or_else(|e| e.into_inner());
        let now = self.now();
        let hosts = config
            .hosts
            .iter()
            .map(|host| {
                let origin = origin_of(host);
                let signed_in = records.iter().find(|r| {
                    r.origin == origin
                        && r.active
                        && r.app
                            .as_ref()
                            .is_some_and(|a| a.client_id == config.client_id)
                });
                let entry = flows.get(host);
                let flow = entry
                    .and_then(|e| e.current.as_ref())
                    .filter(|f| f.prompt.as_ref().is_none_or(|p| p.expires_at > now));
                let prompt = flow.and_then(|f| f.prompt.clone());
                let state = if flow.is_some() {
                    ForgeGithubAppState::Pending
                } else if signed_in.is_some() {
                    ForgeGithubAppState::SignedIn
                } else {
                    ForgeGithubAppState::SignedOut
                };
                ForgeGithubAppHostStatus {
                    host: host.clone(),
                    state,
                    account: signed_in.and_then(|r| r.account.clone()),
                    access_expires_at: signed_in.and_then(|r| r.app.as_ref()?.access_expires_at),
                    prompt,
                    last_result: entry.and_then(|e| e.last.clone()),
                }
            })
            .collect();
        ForgeGithubAppStatus {
            configured: true,
            unavailable_reason: None,
            app_name: Some(config.app_name),
            install_url: config.install_url,
            hosts,
        }
    }

    fn finish(&self, host: &str, flow_id: u64, outcome: ForgeGithubAppOutcome, message: &str) {
        let mut flows = self.flows.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = flows.get_mut(host)
            && entry.current.as_ref().is_some_and(|f| f.id == flow_id)
        {
            entry.current = None;
            entry.last = Some(result(outcome, message));
        }
    }

    fn is_current(&self, host: &str, flow_id: u64) -> bool {
        let flows = self.flows.lock().unwrap_or_else(|e| e.into_inner());
        flows
            .get(host)
            .and_then(|e| e.current.as_ref())
            .is_some_and(|f| f.id == flow_id)
    }

    /// Store a verified sign-in only while this flow is still current and the store still holds
    /// what it held when the flow started (review r1 P1).
    // discipline-allow: suppression-reason One flow's commit names its host, id, expectation, client, deadline and grant.
    #[allow(clippy::too_many_arguments)]
    fn commit(
        &self,
        host: &str,
        flow_id: u64,
        expected: &AppExpect,
        client_id: &str,
        deadline: i64,
        login: String,
        grant: Grant,
    ) -> bool {
        let mut flows = self.flows.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = flows.get_mut(host) else {
            return false;
        };
        if entry.current.as_ref().is_none_or(|f| f.id != flow_id) {
            return false;
        }
        entry.current = None;
        // A late answer or a setup changed meanwhile never stores (review r2 P2).
        if self.now() >= deadline {
            entry.last = Some(result(
                ForgeGithubAppOutcome::Expired,
                "The sign-in code expired. Start again.",
            ));
            return false;
        }
        let still_set_up = matches!(
            self.config(),
            ConfigState::On(config) if config.client_id == client_id && config.allows(host)
        );
        if !still_set_up {
            entry.last = Some(result(
                ForgeGithubAppOutcome::Failed,
                "The GitHub App setup changed while GOAT waited for GitHub. Start again.",
            ));
            return false;
        }
        let stored = self.store.store_app_session(
            expected,
            CredentialMetadata {
                provider: "github".to_owned(),
                origin: origin_of(host),
                account: Some(login.clone()),
                secret_kind: None,
            },
            grant.access.clone(),
            |id, generation| self.session(id, generation, host, client_id, &grant),
        );
        let (ok, last) = match stored {
            Ok(_) => (
                true,
                result(
                    ForgeGithubAppOutcome::SignedIn,
                    format!("Signed in to {host} as {login}."),
                ),
            ),
            Err(CredentialError::Changed) => (
                false,
                result(
                    ForgeGithubAppOutcome::Failed,
                    "The saved sign-ins changed while GOAT waited for GitHub. Start again.",
                ),
            ),
            Err(_) => (
                false,
                result(
                    ForgeGithubAppOutcome::Failed,
                    "GOAT could not save the sign-in.",
                ),
            ),
        };
        entry.last = Some(last);
        drop(flows);
        if ok {
            self.wake.notify_one();
        }
        ok
    }
}

fn aad(id: &CredentialId, generation: u64) -> String {
    format!("goat2-forge-app-refresh/v1/{}/{generation}", id.as_str())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || text.len() > 16 * 1024 {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

async fn read_capped(mut response: reqwest::Response) -> Result<Vec<u8>, HttpError> {
    if !response.status().is_success() {
        return Err(HttpError::Transport);
    }
    if response
        .content_length()
        .is_some_and(|len| len > BODY_CAP as u64)
    {
        return Err(HttpError::Transport);
    }
    let mut buf = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| HttpError::Transport)? {
        if buf.len() + chunk.len() > BODY_CAP {
            return Err(HttpError::Transport);
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// Refresh-on-read source (entry point for lane F's lookup order).
struct GithubAppSource {
    inner: Arc<Inner>,
    id: CredentialId,
}

#[async_trait]
impl CredentialSource for GithubAppSource {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        self.inner.refresh_if_due(&self.id).await;
        let record = self
            .inner
            .record(&self.id)
            .ok_or(CredentialError::Unavailable)?;
        let app = record.app.as_ref().ok_or(CredentialError::Unavailable)?;
        if !record.active || app.access_expires_at.is_some_and(|t| self.inner.now() >= t) {
            return Err(CredentialError::Unavailable);
        }
        self.inner
            .store
            .source(self.id.clone(), None)
            .snapshot()
            .await
    }
}

#[cfg(test)]
#[path = "github_app_tests.rs"]
mod tests;
