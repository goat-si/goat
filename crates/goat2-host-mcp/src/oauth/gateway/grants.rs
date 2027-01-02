//! Live gateway token storage and [`McpOAuthBroker`] token lifecycle methods.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::super::credential::ConfiguredHeader;
use super::super::server_requests::ServerSession;
use super::super::{McpOAuthBroker, random_token};

/// Prefix of every gateway token.
pub const GATEWAY_TOKEN_PREFIX: &str = "g2gw_";
/// Most live gateway tokens; the oldest is dropped past this.
const MAX_GRANTS: usize = 4096;

/// What one gateway token opens.
#[derive(Clone)]
pub struct GatewayGrant {
    pub thread_id: String,
    pub server: String,
    /// The server URL when the token was minted; a later URL edit makes the token useless.
    pub upstream_url: String,
    /// The server's other configured headers (never `Authorization` or forbidden framing/protocol headers).
    pub headers: BTreeMap<String, String>,
    /// True when any configured header supplied to this grant matched the canonical forbidden denylist.
    pub(in crate::oauth) has_forbidden_header: bool,
    /// The server's configured `Authorization` header. Only [McpOAuthBroker::upstream_credential] reads it.
    pub(in crate::oauth) configured: Option<Arc<ConfiguredHeader>>,
    /// The server's requests in this session.
    pub(in crate::oauth) session: Arc<ServerSession>,
    /// Large tool lists reach the engine in their short form.
    pub(in crate::oauth) short_lists: bool,
}

impl std::fmt::Debug for GatewayGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GatewayGrant")
            .field("thread_id", &self.thread_id)
            .field("server", &self.server)
            .field("upstream_url", &self.upstream_url)
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Live gateway tokens, filed by the SHA-256 of the token (the raw token is never kept).
#[derive(Default)]
pub(crate) struct GatewayGrants {
    by_hash: HashMap<[u8; 32], GatewayGrant>,
    by_key: HashMap<(String, String), [u8; 32]>,
    order: VecDeque<[u8; 32]>,
}

fn token_hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

impl GatewayGrants {
    fn insert(&mut self, token_hash: [u8; 32], grant: GatewayGrant) {
        let key = (grant.thread_id.clone(), grant.server.clone());
        if let Some(old) = self.by_key.insert(key, token_hash) {
            self.by_hash.remove(&old);
            self.order.retain(|h| h != &old);
        }
        self.by_hash.insert(token_hash, grant);
        self.order.push_back(token_hash);
        while self.order.len() > MAX_GRANTS {
            if let Some(oldest) = self.order.pop_front()
                && let Some(g) = self.by_hash.remove(&oldest)
            {
                self.by_key.remove(&(g.thread_id, g.server));
            }
        }
    }

    fn retain(&mut self, keep: impl Fn(&GatewayGrant) -> bool) {
        let gone: Vec<[u8; 32]> = self
            .by_hash
            .iter()
            .filter(|(_, g)| !keep(g))
            .map(|(h, _)| *h)
            .collect();
        for h in gone {
            if let Some(g) = self.by_hash.remove(&h) {
                self.by_key.remove(&(g.thread_id, g.server));
            }
            self.order.retain(|o| o != &h);
        }
    }
}

impl McpOAuthBroker {
    /// Mints the gateway token for (thread, server), replacing that pair's previous one.
    pub fn mint_gateway_token(
        &self,
        thread_id: &str,
        server: &str,
        upstream_url: &str,
        headers: &BTreeMap<String, String>,
    ) -> String {
        self.mint_session_token(thread_id, server, upstream_url, headers, false)
    }

    /// [Self::mint_gateway_token], with short_lists for an engine that puts every listed tool into its prompt.
    pub(in crate::oauth) fn mint_session_token(
        &self,
        thread_id: &str,
        server: &str,
        upstream_url: &str,
        headers: &BTreeMap<String, String>,
        short_lists: bool,
    ) -> String {
        let token = format!("{GATEWAY_TOKEN_PREFIX}{}", random_token());
        let has_forbidden_header = headers
            .keys()
            .any(|k| goat2_contracts::is_forbidden_mcp_http_header(k));
        let configured = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
            .map(|(_, v)| ConfiguredHeader::new(upstream_url, v));
        let headers = headers
            .iter()
            .filter(|(k, _)| {
                !k.eq_ignore_ascii_case("authorization")
                    && !goat2_contracts::is_forbidden_mcp_http_header(k)
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                token_hash(&token),
                GatewayGrant {
                    thread_id: thread_id.to_owned(),
                    server: server.to_owned(),
                    upstream_url: upstream_url.to_owned(),
                    headers,
                    has_forbidden_header,
                    configured,
                    session: Arc::default(),
                    short_lists,
                },
            );
        token
    }

    /// The configured header held by the live session of `thread_id` on `server`.
    pub(super) fn session_header(
        &self,
        thread_id: &str,
        server: &str,
    ) -> Option<Arc<ConfiguredHeader>> {
        let grants = self.grants.lock().unwrap_or_else(|e| e.into_inner());
        let hash = grants
            .by_key
            .get(&(thread_id.to_owned(), server.to_owned()))?;
        grants.by_hash.get(hash)?.configured.clone()
    }

    /// Whether the token of this session still opens the gateway.
    pub(in crate::oauth) fn is_live(&self, grant: &GatewayGrant) -> bool {
        let grants = self.grants.lock().unwrap_or_else(|e| e.into_inner());
        grants
            .by_key
            .get(&(grant.thread_id.clone(), grant.server.clone()))
            .and_then(|hash| grants.by_hash.get(hash))
            .is_some_and(|live| Arc::ptr_eq(&live.session, &grant.session))
    }

    /// Drops every gateway token of a thread (its MCP grants were revoked).
    pub fn revoke_thread(&self, thread_id: &str) {
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|g| g.thread_id != thread_id);
    }

    pub(crate) fn drop_server_grants(&self, server: &str) {
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|g| g.server != server);
    }

    pub(super) fn gateway_grant(&self, token: &str) -> Option<GatewayGrant> {
        if !token.starts_with(GATEWAY_TOKEN_PREFIX) {
            return None;
        }
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by_hash
            .get(&token_hash(token))
            .cloned()
    }
}
