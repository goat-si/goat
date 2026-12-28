//! Live in-memory per-session scoped origin grants with immediate revocation and in-flight
//! read abortion (no Chrome restart required).
//!
//! Checked on CDP navigation, fetch, and DOM observe. Revoking an origin immediately notifies
//! all active watchers on matching tabs so in-flight reads abort and subsequent calls fail
//! closed with typed `origin_grant_revoked`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use thiserror::Error;
use tokio::sync::watch;

/// Typed refusal code emitted when an origin grant has been revoked or is not granted.
pub const ORIGIN_GRANT_REVOKED_CODE: &str = "origin_grant_revoked";

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OriginGrantError {
    #[error("Origin '{origin}' is not granted or has been revoked for this session.")]
    Revoked { origin: String },
    #[error("Origin must be a valid http(s) origin.")]
    InvalidOrigin,
}

impl OriginGrantError {
    pub fn wire_code(&self) -> &'static str {
        match self {
            Self::Revoked { .. } => ORIGIN_GRANT_REVOKED_CODE,
            Self::InvalidOrigin => "params_not_allowed",
        }
    }
}

#[derive(Default)]
struct SessionGrants {
    /// When `true`, only origins in `granted` are permitted (scoped-grant mode).
    scoped: bool,
    granted: HashSet<String>,
    revoked: HashSet<String>,
    /// Per-origin revocation signal channels (`true` means revoked).
    watchers: HashMap<String, watch::Sender<bool>>,
}

impl SessionGrants {
    fn is_allowed(&self, canonical_origin: &str) -> bool {
        if self.revoked.contains(canonical_origin) {
            return false;
        }
        if self.scoped {
            return self.granted.contains(canonical_origin);
        }
        true
    }

    fn watcher_for(&mut self, canonical_origin: &str) -> watch::Receiver<bool> {
        let already_revoked = !self.is_allowed(canonical_origin);
        let tx = self
            .watchers
            .entry(canonical_origin.to_owned())
            .or_insert_with(|| watch::channel(already_revoked).0);
        tx.send_replace(already_revoked);
        tx.subscribe()
    }
}

/// Watcher held by an in-flight read (observe, fetch, CDP read) on a tab showing `origin`.
/// Resolves immediately when `revoke_origin` is called for that `(session, origin)`.
#[derive(Clone)]
pub struct OriginRevocationWatcher {
    rx: Option<watch::Receiver<bool>>,
}

impl OriginRevocationWatcher {
    pub fn inert() -> Self {
        Self { rx: None }
    }

    pub fn is_revoked(&self) -> bool {
        self.rx.as_ref().is_some_and(|rx| *rx.borrow())
    }

    /// Resolves immediately when the watched origin becomes revoked.
    /// If the watcher is inert (e.g. `about:blank` or unscoped non-http page), pends forever.
    pub async fn wait_revoked(&mut self) {
        let Some(rx) = self.rx.as_mut() else {
            std::future::pending::<()>().await;
            return;
        };
        if *rx.borrow() {
            return;
        }
        loop {
            if rx.changed().await.is_err() {
                // Sender dropped (session cleared) -> treat as revoked.
                return;
            }
            if *rx.borrow() {
                return;
            }
        }
    }
}

/// Live in-memory per-session origin grant table shared across direct CDP and Chrome bridge tabs.
#[derive(Clone, Default)]
pub struct OriginGrantTable {
    sessions: Arc<Mutex<HashMap<String, SessionGrants>>>,
}

impl std::fmt::Debug for OriginGrantTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self.sessions.lock().map_or(0, |s| s.len());
        f.debug_struct("OriginGrantTable")
            .field("sessions", &count)
            .finish()
    }
}

fn canonicalize_http_origin(url_or_origin: &str) -> Option<String> {
    crate::secrets::normalize_secret_origin(url_or_origin)
}

impl OriginGrantTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Grants `origin` for `session` and enables scoped-grant enforcement for that session.
    pub fn grant_origin(
        &self,
        session: &str,
        url_or_origin: &str,
    ) -> Result<String, OriginGrantError> {
        let origin =
            canonicalize_http_origin(url_or_origin).ok_or(OriginGrantError::InvalidOrigin)?;
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let entry = sessions.entry(session.to_owned()).or_default();
        entry.scoped = true;
        entry.revoked.remove(&origin);
        entry.granted.insert(origin.clone());
        if let Some(tx) = entry.watchers.get(&origin) {
            tx.send_replace(false);
        }
        Ok(origin)
    }

    /// Revokes `origin` live for `session` and immediately signals every in-flight watcher
    /// on tabs matching `(session, origin)`. Returns `Ok(true)` if the origin was previously
    /// granted or newly marked revoked.
    pub fn revoke_origin(
        &self,
        session: &str,
        url_or_origin: &str,
    ) -> Result<bool, OriginGrantError> {
        let origin =
            canonicalize_http_origin(url_or_origin).ok_or(OriginGrantError::InvalidOrigin)?;
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let entry = sessions.entry(session.to_owned()).or_default();
        let was_granted = entry.granted.remove(&origin);
        let newly_revoked = entry.revoked.insert(origin.clone());
        if let Some(tx) = entry.watchers.get(&origin) {
            tx.send_replace(true);
        } else {
            let (tx, _) = watch::channel(true);
            entry.watchers.insert(origin, tx);
        }
        Ok(was_granted || newly_revoked)
    }

    /// Returns `true` when `session` is in scoped-grant mode or has active revocations.
    /// Callers with an unknown tab origin MUST fail closed when this returns `true`.
    pub fn has_restrictions(&self, session: &str) -> bool {
        let sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        sessions
            .get(session)
            .is_some_and(|entry| entry.scoped || !entry.revoked.is_empty())
    }

    /// Checks whether `session` currently holds a live grant for `url_or_origin`.
    /// Non-http(s) URLs (such as `about:blank`) are unaffected by origin grants.
    pub fn check_origin(&self, session: &str, url_or_origin: &str) -> Result<(), OriginGrantError> {
        let Some(origin) = canonicalize_http_origin(url_or_origin) else {
            return Ok(());
        };
        let sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = sessions.get(session) else {
            return Ok(());
        };
        if entry.is_allowed(&origin) {
            Ok(())
        } else {
            Err(OriginGrantError::Revoked { origin })
        }
    }

    /// Subscribes to live revocation events for `(session, url_or_origin)`.
    pub fn watch_origin(&self, session: &str, url_or_origin: &str) -> OriginRevocationWatcher {
        let Some(origin) = canonicalize_http_origin(url_or_origin) else {
            return OriginRevocationWatcher::inert();
        };
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let entry = sessions.entry(session.to_owned()).or_default();
        OriginRevocationWatcher {
            rx: Some(entry.watcher_for(&origin)),
        }
    }

    /// Lists active granted origins for `session` (sorted).
    pub fn granted_origins(&self, session: &str) -> Vec<String> {
        let sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = sessions.get(session) else {
            return Vec::new();
        };
        let mut out: Vec<String> = entry.granted.iter().cloned().collect();
        out.sort();
        out
    }

    /// Clears all state for `session` (dropping watchers so any orphaned in-flight read aborts).
    pub fn clear_session(&self, session: &str) {
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = sessions.remove(session) {
            for tx in entry.watchers.values() {
                tx.send_replace(true);
            }
        }
    }
}
