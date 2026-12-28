//! Saving a refreshed record without undoing what happened while the refresh was on its way.

use super::*;

/// Names one state of a sign-in: its account, client, tokens and time. Holds no token.
#[derive(Clone, PartialEq, Eq)]
pub struct McpOAuthSession([u8; 32]);

impl std::fmt::Debug for McpOAuthSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("McpOAuthSession(<redacted>)")
    }
}

/// What became of a refreshed record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum RefreshSaved {
    Saved,
    /// The person signed in again or out, or another refresh came first. Nothing was written.
    Superseded,
}

impl McpOAuthRecord {
    /// Take it from the record a refresh starts from, before changing that record.
    pub fn session(&self) -> McpOAuthSession {
        let mut digest = Sha256::new();
        let key = self.storage_key();
        let updated = self.updated_at_ms.to_be_bytes();
        for field in [
            Some(b"goat2-mcp-oauth-session-v1".as_slice()),
            Some(key.as_bytes()),
            Some(self.client_id.as_bytes()),
            Some(self.access_token.as_bytes()),
            self.refresh_token.as_deref().map(str::as_bytes),
            Some(updated.as_slice()),
        ] {
            // A missing field is not an empty one, and no two lists of fields read the same.
            digest.update([u8::from(field.is_some())]);
            let field = field.unwrap_or_default();
            digest.update((field.len() as u64).to_be_bytes());
            digest.update(field);
        }
        McpOAuthSession(digest.finalize().into())
    }
}

impl McpOAuthTokenStore {
    /// Saves `record`, refreshed from the session `from`, only while the store still holds exactly that session. After an
    /// error, call it again with the same arguments: a save that got part of the way is finished.
    pub fn save_refreshed(
        &self,
        from: &McpOAuthSession,
        record: &McpOAuthRecord,
    ) -> Result<RefreshSaved, StoreError> {
        let _index = self.lock_index()?;
        self.ensure_unlocked()?;
        let Some(current) = self.load_locked(&record.storage_key())? else {
            return Ok(RefreshSaved::Superseded);
        };
        let current = current.session();
        if current != *from && current != record.session() {
            return Ok(RefreshSaved::Superseded);
        }
        self.save_locked(record)?;
        Ok(RefreshSaved::Saved)
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
