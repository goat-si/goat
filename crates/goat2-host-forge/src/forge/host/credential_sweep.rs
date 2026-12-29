//! One GitHub CLI login read per (forge host, account route) for the life of one sweep.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::forge::cli_credentials::{CliCredentialProblem, CliCredentials, RouteKey};
use crate::forge::credentials::CredentialSnapshot;

type Slot = Arc<tokio::sync::Mutex<Option<CredentialSnapshot>>>;

/// Reuse successful CLI logins in memory only for matching account routes. Never log or persist
/// them. Start a fresh sweep to see changed logins. Stored credentials and other forges resolve
/// normally.
#[derive(Default)]
pub struct ForgeCredentialSweep {
    logins: Mutex<HashMap<RouteKey, Slot>>,
}

impl std::fmt::Debug for ForgeCredentialSweep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForgeCredentialSweep")
            .finish_non_exhaustive()
    }
}

impl ForgeCredentialSweep {
    pub fn new() -> Self {
        Self::default()
    }

    pub(super) async fn cli_snapshot(
        &self,
        cli: &Arc<CliCredentials>,
        host: &str,
        repository: Option<&str>,
    ) -> Result<CredentialSnapshot, CliCredentialProblem> {
        let key = cli.route_key(host, repository)?;
        let slot = self
            .logins
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(key.clone())
            .or_default()
            .clone();
        let mut held = slot.lock().await;
        if let Some(snapshot) = held.as_ref() {
            return Ok(snapshot.clone());
        }
        let snapshot = cli.resolve_for_repository(host, repository).await?;
        // Settings may move the route while gh runs: keep the login only under an unmoved route.
        if cli.route_key(host, repository)? == key {
            *held = Some(snapshot.clone());
        }
        Ok(snapshot)
    }
}

#[cfg(all(test, unix))]
#[path = "credential_sweep_tests.rs"]
mod tests;
