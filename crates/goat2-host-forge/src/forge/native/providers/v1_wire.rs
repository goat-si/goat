//! Shared native layer of the Azure DevOps and Bitbucket backends (Forge-to-Rust Track B Step 4).
//!
//! The forge helper answered each RPC in two steps: one pinned v1 provider adapter
//! (`apps/forge-helper/src/drivers/<provider>.ts`) produced a JSON value, then the helper server
//! (`apps/forge-helper/src/server.ts`) checked, bounded and framed it. A [WireProvider] is the native
//! adapter: it answers the same RPC (method name and params exactly as `HelperBackend` sends them,
//! minus the `credential` object) with the same JSON or the same error. [WireBackend] adds the
//! server's rules and then the host's own decoders, so a native answer reaches `ForgeService` the way
//! the helper's did. The contract replay fixtures compare [WireBackend::rpc] with the helper's answer.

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

/// The credential the host admitted for one call: its identity, the value computed with it, and
/// the dispatch fence every upstream request of the call passes first ([Admitted::before_send]).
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
    /// Check `fence` immediately before every upstream request (`forge/mod.rs` `DispatchFence`):
    /// a credential replaced or revoked since admission sends nothing more.
    pub(super) fn with_fence(mut self, fence: DispatchFence) -> Self {
        self.fence = Some(fence);
        self
    }
    /// Call right before handing a fully built request to the transport, with nothing awaited in
    /// between: fails with the fence's error while the snapshot is no longer current, and records
    /// that a mutating request left so a later failure is an unknown outcome.
    pub(super) fn before_send(&self, method: ForgeMethod) -> Result<(), ForgeError> {
        if let Some(fence) = &self.fence {
            fence.run(|| ())?;
        }
        if !method.is_read() {
            self.wrote.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }
    /// The transport's fence refused the request [Admitted::before_send] let through
    /// ([ForgeHttpError::Fenced](crate::forge::native::ForgeHttpError::Fenced)): it was never
    /// written, so it no longer counts as a mutation that left.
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

/// One helper RPC for a native provider: the method and its params as `HelperBackend` builds them,
/// without the `credential` object, which arrives as [Admitted].
pub(super) struct WireCall<'a> {
    pub method: &'a str,
    pub params: &'a Value,
    pub credential: &'a Admitted,
}

/// A native provider adapter: answers helper RPCs for one provider kind.
#[async_trait]
pub(super) trait WireProvider: Send + Sync + 'static {
    fn kind(&self) -> NativeProvider;

    /// Answer one RPC the way the helper adapter did, before the helper server's framing and checks
    /// (those are [WireBackend]'s). A method the helper adapter did not serve is
    /// `ForgeError::Unavailable`; a refusal proved before any mutation is `WritePrecondition`.
    async fn call(&self, call: WireCall<'_>) -> Result<Value, ForgeError>;

    /// This provider's own `forge.providers` entry (the helper adapter's `status`), for a
    /// credential of this provider.
    async fn status(&self, cwd: Option<&str>, credential: &Admitted) -> Result<Value, ForgeError>;

    /// Release connections and background work at host shutdown.
    async fn shutdown(&self) {}
}

const MAX_POOLED_ORIGINS: usize = 32;

/// One [ForgeHttpClient] per origin, shared by every call of a provider. Bounded: the least recently
/// used origin is dropped first (its connections close with it).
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
