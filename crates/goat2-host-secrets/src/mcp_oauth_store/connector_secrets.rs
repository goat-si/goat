//! Deleting the vault secrets of a removed connector.

use super::{CONNECTOR_PREFIX, McpOAuthTokenStore};
use crate::store::StoreError;

impl McpOAuthTokenStore {
    /// Deletes every sealed connector vault secret whose slot key starts with `prefix`; an empty one deletes nothing.
    pub fn remove_sealed_connector_secrets_of(&self, prefix: &str) -> Result<usize, StoreError> {
        let _store = self.lock_index()?;
        let start = format!("{CONNECTOR_PREFIX}{prefix}");
        let mut removed = 0;
        for name in self.secrets.names()? {
            if !prefix.is_empty()
                && name.starts_with(&start)
                && self.secrets.remove_present(&name)?
            {
                removed += 1;
            }
        }
        Ok(removed)
    }
}
