//! Tokens that still have to be revoked at their server.

use super::*;

impl McpOAuthTokenStore {
    /// Seals and persists a pending RFC 7009 revocation record (#5822).
    pub fn save_pending_revocation(
        &self,
        pending: &PendingMcpRevocation,
    ) -> Result<(), StoreError> {
        let _store = self.lock_to_write()?;
        let body = sealing_json(pending)?;
        let sealed = self.seal_with(revoke_aad_for(&pending.id), body)?;
        self.secrets.set(&revoke_name(&pending.id), &sealed)
    }

    /// Removes a completed or expired pending revocation record.
    pub fn remove_pending_revocation(&self, id: &str) -> Result<bool, StoreError> {
        let _store = self.lock_to_write()?;
        self.secrets.remove_present(&revoke_name(id))
    }

    /// Lists all sealed pending revocation records, ordered oldest first.
    pub fn list_pending_revocations(&self) -> Result<Vec<PendingMcpRevocation>, StoreError> {
        let mut out = Vec::new();
        for name in self.secrets.names()? {
            let Some(id) = name.strip_prefix(MCP_OAUTH_REVOKE_PREFIX) else {
                continue;
            };
            if id.is_empty() {
                continue;
            }
            let sealed = match self.secrets.get(&name) {
                Ok(Some(sealed)) => sealed,
                Ok(None) => continue,
                Err(error) => {
                    tracing::warn!(
                        kind = error.kind(),
                        "unreadable pending MCP OAuth revocation entry skipped"
                    );
                    continue;
                }
            };
            match self
                .open_with(revoke_aad_for(id), &sealed)
                .and_then(|plain| {
                    serde_json::from_slice::<PendingMcpRevocation>(&plain).map_err(|_| corrupt())
                }) {
                Ok(entry) if entry.id == id => out.push(entry),
                Ok(_) | Err(_) => {
                    tracing::warn!("unreadable pending MCP OAuth revocation entry skipped");
                }
            }
        }
        out.sort_by_key(|e| (e.next_retry_at_ms, e.created_at_ms));
        Ok(out)
    }
}
