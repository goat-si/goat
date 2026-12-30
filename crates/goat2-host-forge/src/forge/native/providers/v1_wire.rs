//! Azure DevOps and Bitbucket implement [WireProvider] using the RPC shapes and errors from
//! `apps/forge-helper/src/drivers/<provider>.ts`. [WireBackend] applies `server.ts` validation
//! and frame limits before host decoding. Replays compare the wire answer with the helper's.

mod backend;
mod frames;
mod mapping;
mod markdown_inline;
mod markdown_lines;
mod markdown_syntax;
mod patch_paths;
mod rules;
pub(super) mod schema;
pub(super) mod statuses;

#[cfg(test)]
mod backend_tests;
#[cfg(test)]
mod contract_tests;
#[cfg(test)]
pub(super) mod replay_support;

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use async_trait::async_trait;
use serde_json::Value;

pub(super) use backend::WireBackend;
#[allow(unused_imports)]
pub(super) use frames::{
    MAX_FRAME_LENGTH, exclude_seen_at_boundary, js_trim, list_cursor_at, list_scope_hash,
};
#[allow(unused_imports)]
pub(super) use mapping::{
    Actor, ChangeRequest, Check, Label, MergeCapabilities, capability_metadata,
    fail_closed_permissions, hold_reason, safe_http_url, to_detail, to_summary,
};
#[allow(unused_imports)]
pub(super) use patch_paths::{
    DiffFilePaths, parse_diff_file_paths, quote_git_patch_path, unquote_git_patch_path,
};
pub(super) use rules::is_write_method;

use super::super::{ForgeHttpClient, ForgeHttpConfig, ForgeMethod, NativeProvider};
use crate::forge::{
    DispatchFence, ForgeError,
    credentials::{CredentialIdentity, SecretKind},
};
use crate::secrets::SecretValue;

/// Admitted identity and secret snapshot. Fence every request with [Admitted::before_send].
#[derive(Clone)]
pub(super) struct Admitted {
    identity: CredentialIdentity,
    value: SecretValue,
    fence: Option<DispatchFence>,
    /// Mutating requests of this call handed to the transport and not refused by its fence.
    wrote: Arc<AtomicUsize>,
}

impl std::fmt::Debug for Admitted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Admitted")
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

#[allow(dead_code)]
impl Admitted {
    pub(super) fn new(identity: CredentialIdentity, value: SecretValue) -> Self {
        Self {
            identity,
            value,
            fence: None,
            wrote: Arc::new(AtomicUsize::new(0)),
        }
    }
    /// Fence each dispatch so replaced or revoked credentials send nothing further.
    pub(super) fn with_fence(mut self, fence: DispatchFence) -> Self {
        self.fence = Some(fence);
        self
    }
    /// Check the snapshot with no await before dispatch. A fence error stops the send. After a
    /// mutation leaves, failure means the outcome is unknown.
    pub(super) fn before_send(&self, method: ForgeMethod) -> Result<(), ForgeError> {
        if let Some(fence) = &self.fence {
            fence.run(|| ())?;
        }
        if !method.is_read() {
            self.wrote.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }
    /// Undo the mutation count only when the transport refused the write before sending
    /// ([ForgeHttpError::Fenced](crate::forge::native::ForgeHttpError::Fenced)).
    pub(super) fn not_sent(&self, method: ForgeMethod) {
        if !method.is_read() {
            let _ = self
                .wrote
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1));
        }
    }
    /// Whether a mutating request of this call was handed to the transport.
    pub(super) fn wrote(&self) -> bool {
        self.wrote.load(Ordering::SeqCst) > 0
    }
    pub(super) fn identity(&self) -> &CredentialIdentity {
        &self.identity
    }
    pub(super) fn value(&self) -> &SecretValue {
        &self.value
    }
    pub(super) fn provider(&self) -> &str {
        self.identity.provider()
    }
    pub(super) fn origin(&self) -> &str {
        self.identity.origin()
    }
    pub(super) fn account(&self) -> Option<&str> {
        self.identity.account()
    }
    pub(super) fn secret_kind(&self) -> Option<SecretKind> {
        self.identity.secret_kind()
    }
}

/// `HelperBackend` RPC params with the credential supplied separately as [Admitted].
pub(super) struct WireCall<'a> {
    pub method: &'a str,
    pub params: &'a Value,
    pub credential: &'a Admitted,
}

/// A native provider adapter: answers helper RPCs for one provider kind.
#[async_trait]
pub(super) trait WireProvider: Send + Sync + 'static {
    fn kind(&self) -> NativeProvider;

    /// [WireBackend] frames and checks the answer. Return `Unavailable` for unsupported methods
    /// and `WritePrecondition` for proven refusals before any mutation.
    async fn call(&self, call: WireCall<'_>) -> Result<Value, ForgeError>;

    /// This provider's `forge.providers` entry under its own credential.
    async fn status(&self, cwd: Option<&str>, credential: &Admitted) -> Result<Value, ForgeError>;

    /// Release connections and background work at host shutdown.
    async fn shutdown(&self) {}
}

const MAX_POOLED_ORIGINS: usize = 32;

/// Share one [ForgeHttpClient] per origin, dropping the least recently used origin first.
pub(super) struct HttpPool {
    config: ForgeHttpConfig,
    clients: Mutex<Vec<(String, ForgeHttpClient)>>,
}

#[allow(dead_code)]
impl HttpPool {
    pub(super) fn new(config: ForgeHttpConfig) -> Self {
        Self {
            config,
            clients: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn config(&self) -> &ForgeHttpConfig {
        &self.config
    }

    /// The client bound to `origin` (`scheme://host[:port]`).
    pub(super) fn client(&self, origin: &str) -> Result<ForgeHttpClient, ForgeError> {
        let mut clients = self.clients.lock().map_err(|_| ForgeError::Transport)?;
        if let Some(index) = clients.iter().position(|(held, _)| held == origin) {
            let entry = clients.remove(index);
            let client = entry.1.clone();
            clients.push(entry);
            return Ok(client);
        }
        let client = ForgeHttpClient::new(origin, self.config.clone()).map_err(ForgeError::from)?;
        if clients.len() >= MAX_POOLED_ORIGINS {
            clients.remove(0);
        }
        clients.push((origin.to_owned(), client.clone()));
        Ok(client)
    }
}

/// Wrap a provider for the router.
pub(super) fn backend<P: WireProvider>(provider: P) -> Arc<WireBackend<P>> {
    Arc::new(WireBackend::new(Arc::new(provider)))
}
