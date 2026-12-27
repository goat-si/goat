//! Host-authoritative registry and durable revocation fence for ephemeral QR-approved temporary
//! web sessions (`temporary_web_session`).
//!
//! Security invariants:
//! - Temporary web sessions are NEVER stored in `phones.json` and NEVER receive `Owner` trust.
//! - Revocation persists atomically (`0600`) to `<data_dir>/mesh/temp-web-revocations.json`
//!   BEFORE mutating memory (fail-toward-revoking, surviving host restarts).
//! - Both hard non-extendable absolute TTL (`expires_at_ms`, max 4h) and idle timeout
//!   (`idle_timeout_ms`, max 30m) are enforced on every `is_active` check; `touch_activity`
//!   NEVER extends `expires_at_ms`.
//! - First admission of a session emits a real-time `TemporaryWebSessionAlert` broadcast for
//!   Desktop UI and connected Owner phones.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, SecondsFormat, Utc};
use goat2_contracts::{
    MAX_TEMPORARY_WEB_SESSIONS, TemporaryWebSessionAlert, TemporaryWebSessionRow,
    valid_web_session_id, valid_web_session_origin,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};

use crate::qr_crypto::{TEMP_WEB_MAX_IDLE_MS, TEMP_WEB_MAX_TTL_MS};

const REVOCATIONS_FILE: &str = "temp-web-revocations.json";
const PRUNE_SKEW_MS: i64 = 120_000;
const ALERT_CHANNEL_CAP: usize = 32;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevocationsFile {
    /// `sessionId -> expiresAtMs` (retained until `now > expiresAtMs + PRUNE_SKEW_MS`).
    #[serde(default)]
    revoked_sessions: BTreeMap<String, i64>,
    /// Durable queue of session IDs whose revocation has not yet been acknowledged by Pen.
    #[serde(default)]
    pending_pen_revokes: BTreeSet<String>,
    /// True when a `revoke_all` fence has not yet been acknowledged by Pen.
    #[serde(default)]
    pending_pen_revoke_all: bool,
    /// Snapshot metadata for locally-active sessions awaiting Pen revocation acknowledgement so
    /// the owner still sees `pending_revoke` rows across host restarts during a Pen outage.
    #[serde(default)]
    pending_pen_rows: BTreeMap<String, TemporaryWebSessionRow>,
}

#[derive(Debug, Clone)]
struct ActiveSession {
    session_id: String,
    noise_pub: String,
    origin: String,
    browser_label: Option<String>,
    ip_region: Option<String>,
    approver_phone_id: String,
    created_at_ms: i64,
    expires_at_ms: i64,
    idle_timeout_ms: i64,
    last_active_at_ms: i64,
    connections: usize,
}

impl ActiveSession {
    fn is_expired(&self, now_ms: i64) -> bool {
        now_ms >= self.expires_at_ms
            || now_ms.saturating_sub(self.last_active_at_ms) >= self.idle_timeout_ms
    }

    fn effective_deadline_ms(&self) -> i64 {
        self.expires_at_ms
            .min(self.last_active_at_ms.saturating_add(self.idle_timeout_ms))
    }

    fn to_row(&self) -> TemporaryWebSessionRow {
        TemporaryWebSessionRow {
            session_id: self.session_id.clone(),
            origin: self.origin.clone(),
            browser_label: self.browser_label.clone(),
            ip_region: self.ip_region.clone(),
            approver_phone_id: self.approver_phone_id.clone(),
            created_at: rfc3339_ms(self.created_at_ms),
            expires_at: rfc3339_ms(self.expires_at_ms),
            last_active_at: rfc3339_ms(self.last_active_at_ms),
            connected: self.connections > 0,
        }
    }

    fn to_alert(&self) -> TemporaryWebSessionAlert {
        TemporaryWebSessionAlert {
            session_id: self.session_id.clone(),
            origin: self.origin.clone(),
            browser_label: self.browser_label.clone(),
            ip_region: self.ip_region.clone(),
            created_at: rfc3339_ms(self.created_at_ms),
            expires_at: rfc3339_ms(self.expires_at_ms),
        }
    }
}

/// Formats Unix epoch milliseconds as canonical RFC 3339 UTC (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn format_rfc3339_ms(ms: i64) -> String {
    rfc3339_ms(ms)
}

fn rfc3339_ms(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

/// Metadata supplied when a Pen `ServiceFrom::TemporaryWeb` delivery connects.
#[derive(Debug, Clone)]
pub struct TempWebAdmission {
    pub session_id: String,
    pub noise_pub: String,
    pub origin: String,
    pub browser_label: Option<String>,
    pub ip_region: Option<String>,
    pub approver_phone_id: String,
    pub expires_at_ms: i64,
    pub idle_timeout_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TempWebAdmitError {
    #[error("invalid temporary web session parameters")]
    Invalid,
    #[error("temporary web session has been revoked")]
    Revoked,
    #[error("temporary web session has expired")]
    Expired,
    #[error("temporary web session key mismatch")]
    KeyMismatch,
    #[error("too many active temporary web sessions")]
    CapacityFull,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevokeTempWebOutcome {
    pub session_id: String,
    pub was_active: bool,
    pub saved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPenRevocations {
    pub rev_counter: u64,
    pub revoke_all: bool,
    pub session_ids: Vec<String>,
    pub rows: Vec<TemporaryWebSessionRow>,
}

#[derive(Default)]
struct State {
    active: BTreeMap<String, ActiveSession>,
    revoked: BTreeMap<String, i64>,
    pending_pen_revokes: BTreeSet<String>,
    pending_pen_revoke_all: bool,
    pending_pen_rows: BTreeMap<String, TemporaryWebSessionRow>,
    /// Fail-closed flag set when an existing revocations file on disk is corrupt or unreadable.
    broken: bool,
    rev_counter: u64,
}

impl State {
    fn prune(&mut self, now: i64) {
        self.active.retain(|_, s| !s.is_expired(now));
        let pending = &self.pending_pen_revokes;
        self.revoked
            .retain(|id, exp| pending.contains(id) || now <= exp.saturating_add(PRUNE_SKEW_MS));
        if !self.pending_pen_revoke_all {
            self.pending_pen_rows
                .retain(|id, _| self.pending_pen_revokes.contains(id));
        }
    }

    fn to_persist_file(&self) -> RevocationsFile {
        RevocationsFile {
            revoked_sessions: self.revoked.clone(),
            pending_pen_revokes: self.pending_pen_revokes.clone(),
            pending_pen_revoke_all: self.pending_pen_revoke_all,
            pending_pen_rows: self.pending_pen_rows.clone(),
        }
    }
}

enum StoreMode {
    Memory,
    File(PathBuf),
}

/// Live and durable manager for ephemeral temporary web sessions on one host.
pub struct TemporaryWebSessions {
    store: StoreMode,
    state: Mutex<State>,
    rev_tx: watch::Sender<u64>,
    alert_tx: broadcast::Sender<TemporaryWebSessionAlert>,
}

/// RAII connection guard decrementing `connections` when a WebSocket closes.
pub struct TemporaryWebSessionGuard {
    registry: Arc<TemporaryWebSessions>,
    session_id: String,
}

impl Drop for TemporaryWebSessionGuard {
    fn drop(&mut self) {
        let mut st = self
            .registry
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(s) = st.active.get_mut(&self.session_id) {
            s.connections = s.connections.saturating_sub(1);
        }
    }
}

impl TemporaryWebSessions {
    /// In-memory instance for unit tests.
    pub fn in_memory() -> Arc<Self> {
        let (rev_tx, _) = watch::channel(0);
        let (alert_tx, _) = broadcast::channel(ALERT_CHANNEL_CAP);
        Arc::new(Self {
            store: StoreMode::Memory,
            state: Mutex::new(State::default()),
            rev_tx,
            alert_tx,
        })
    }

    /// Loads durable revocations from `<data_dir>/mesh/temp-web-revocations.json`.
    /// Fails closed (`broken = true`) if an existing file cannot be read or parsed so corrupt
    /// revocation state never permits re-admission of revoked sessions.
    pub fn load(data_dir: &Path) -> Arc<Self> {
        let path = data_dir.join("mesh").join(REVOCATIONS_FILE);
        let mut initial = State::default();
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<RevocationsFile>(&bytes) {
                Ok(parsed) => {
                    initial.revoked = parsed.revoked_sessions;
                    initial.pending_pen_revokes = parsed.pending_pen_revokes;
                    initial.pending_pen_revoke_all = parsed.pending_pen_revoke_all;
                    initial.pending_pen_rows = parsed.pending_pen_rows;
                    initial.prune(now_ms());
                }
                Err(err) => {
                    tracing::error!(
                        path = %path.display(),
                        %err,
                        "temp-web-revocations.json is corrupt; failing closed for all temporary web admissions"
                    );
                    initial.broken = true;
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::error!(
                    path = %path.display(),
                    %err,
                    "temp-web-revocations.json could not be read; failing closed for all temporary web admissions"
                );
                initial.broken = true;
            }
        }
        let (rev_tx, _) = watch::channel(0);
        let (alert_tx, _) = broadcast::channel(ALERT_CHANNEL_CAP);
        Arc::new(Self {
            store: StoreMode::File(path),
            state: Mutex::new(initial),
            rev_tx,
            alert_tx,
        })
    }

    /// Persists the authoritative revocation snapshot while caller holds `self.state`.
    /// Uses `goat2_host_kit::durable_fs::write_file_atomic_with_mode` (`create_new(0o600)` ->
    /// `write_all` -> durable file sync -> close -> durable atomic rename -> Unix parent-dir
    /// fsync). Fails closed (`false`) on any I/O error.
    fn persist_locked(&self, st: &State) -> bool {
        let StoreMode::File(path) = &self.store else {
            return true;
        };
        let Some(parent) = path.parent() else {
            return false;
        };
        if std::fs::create_dir_all(parent).is_err() {
            return false;
        }
        let payload = match serde_json::to_vec_pretty(&st.to_persist_file()) {
            Ok(b) => b,
            Err(_) => return false,
        };
        goat2_host_kit::durable_fs::write_file_atomic_with_mode(path, &payload, 0o600).is_ok()
    }

    /// Admits a temporary web session connection and emits a real-time alert on first connection.
    pub fn connect(
        self: &Arc<Self>,
        adm: TempWebAdmission,
    ) -> Result<TemporaryWebSessionGuard, TempWebAdmitError> {
        self.connect_at(adm, now_ms())
    }

    pub fn connect_at(
        self: &Arc<Self>,
        adm: TempWebAdmission,
        now: i64,
    ) -> Result<TemporaryWebSessionGuard, TempWebAdmitError> {
        if !valid_web_session_id(&adm.session_id)
            || !valid_web_session_origin(&adm.origin)
            || adm.noise_pub.len() != 43
            || adm.approver_phone_id.len() != 26
            || adm.idle_timeout_ms <= 0
            || adm.idle_timeout_ms > TEMP_WEB_MAX_IDLE_MS as i64
        {
            return Err(TempWebAdmitError::Invalid);
        }
        if now >= adm.expires_at_ms {
            return Err(TempWebAdmitError::Expired);
        }
        // Clamp hard absolute TTL ceiling defensively at 4h from now even if caller claims longer.
        let hard_cap = now.saturating_add(TEMP_WEB_MAX_TTL_MS as i64);
        let bounded_expires = adm.expires_at_ms.min(hard_cap);

        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        // Fail closed while revocation storage is broken OR a revoke_all fence is awaiting Pen
        // acknowledgement (fences Pen-only sessions that are absent from this host's active map).
        if st.broken || st.pending_pen_revoke_all {
            return Err(TempWebAdmitError::Revoked);
        }
        st.prune(now);
        if st.revoked.contains_key(&adm.session_id) {
            return Err(TempWebAdmitError::Revoked);
        }

        let alert = if let Some(existing) = st.active.get_mut(&adm.session_id) {
            if existing.noise_pub != adm.noise_pub
                || existing.approver_phone_id != adm.approver_phone_id
                || existing.origin != adm.origin
            {
                return Err(TempWebAdmitError::KeyMismatch);
            }
            if existing.is_expired(now) {
                st.active.remove(&adm.session_id);
                return Err(TempWebAdmitError::Expired);
            }
            // Reconnect never extends expires_at_ms.
            existing.last_active_at_ms = now;
            existing.connections = existing.connections.saturating_add(1);
            None
        } else {
            if st.active.len() >= MAX_TEMPORARY_WEB_SESSIONS {
                return Err(TempWebAdmitError::CapacityFull);
            }
            let session = ActiveSession {
                session_id: adm.session_id.clone(),
                noise_pub: adm.noise_pub,
                origin: adm.origin,
                browser_label: adm.browser_label,
                ip_region: adm.ip_region,
                approver_phone_id: adm.approver_phone_id,
                created_at_ms: now,
                expires_at_ms: bounded_expires,
                idle_timeout_ms: adm.idle_timeout_ms,
                last_active_at_ms: now,
                connections: 1,
            };
            let alert = session.to_alert();
            st.active.insert(adm.session_id.clone(), session);
            Some(alert)
        };
        drop(st);

        if let Some(alert) = alert {
            let _ = self.alert_tx.send(alert);
        }
        Ok(TemporaryWebSessionGuard {
            registry: Arc::clone(self),
            session_id: adm.session_id,
        })
    }

    /// Synchronous live check for WS frames, `CallerAuthority`, and HTTP routes.
    pub fn is_active(&self, session_id: &str, noise_pub: &str) -> bool {
        self.is_active_at(session_id, noise_pub, now_ms())
    }

    pub fn is_active_at(&self, session_id: &str, noise_pub: &str, now: i64) -> bool {
        let st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if st.broken || st.pending_pen_revoke_all || st.revoked.contains_key(session_id) {
            return false;
        }
        match st.active.get(session_id) {
            Some(s) => s.noise_pub == noise_pub && !s.is_expired(now),
            None => false,
        }
    }

    /// Returns whether `session_id` has a durable revocation tombstone, a pending `revoke_all`
    /// fence, or broken storage (all fail closed).
    pub fn is_revoked(&self, session_id: &str) -> bool {
        let st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        st.broken || st.pending_pen_revoke_all || st.revoked.contains_key(session_id)
    }

    /// Returns whether the revocations store failed closed due to corruption/read failure.
    pub fn is_storage_broken(&self) -> bool {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).broken
    }

    /// Updates `last_active_at_ms` for idle tracking; NEVER extends `expires_at_ms`.
    pub fn touch_activity(&self, session_id: &str) {
        self.touch_activity_at(session_id, now_ms());
    }

    pub fn touch_activity_at(&self, session_id: &str, now: i64) {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(s) = st.active.get_mut(session_id)
            && !s.is_expired(now)
        {
            s.last_active_at_ms = now;
        }
    }

    /// Effective hard deadline (`min(expires_at_ms, last_active_at_ms + idle_timeout_ms)`).
    pub fn effective_deadline_ms(&self, session_id: &str) -> Option<i64> {
        let st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        st.active
            .get(session_id)
            .map(ActiveSession::effective_deadline_ms)
    }

    /// Durably revokes `session_id` and synchronously wakes every `watch_revocations` subscriber.
    pub fn revoke(&self, session_id: &str) -> RevokeTempWebOutcome {
        self.revoke_at(session_id, now_ms())
    }

    pub fn revoke_at(&self, session_id: &str, now: i64) -> RevokeTempWebOutcome {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        st.prune(now);
        let removed = st.active.remove(session_id);
        let was_active = removed.is_some();
        let exp = if let Some(s) = removed {
            let mut row = s.to_row();
            row.connected = false;
            st.pending_pen_rows.insert(session_id.to_owned(), row);
            s.expires_at_ms
        } else {
            now.saturating_add(TEMP_WEB_MAX_TTL_MS as i64)
        };
        st.revoked.insert(session_id.to_owned(), exp);
        st.pending_pen_revokes.insert(session_id.to_owned());
        st.rev_counter = st.rev_counter.wrapping_add(1);
        let rev = st.rev_counter;
        // Persist while holding `st` so concurrent revokes serialize strictly in memory and on disk.
        let saved = if st.broken {
            false
        } else {
            self.persist_locked(&st)
        };
        drop(st);

        self.rev_tx.send_replace(rev);
        RevokeTempWebOutcome {
            session_id: session_id.to_owned(),
            was_active,
            saved,
        }
    }

    /// Durably revokes ALL active temporary web sessions (called on logout, unbind, delete, or
    /// "Revoke all" action).
    pub fn revoke_all(&self) -> (usize, bool) {
        self.revoke_all_at(now_ms())
    }

    pub fn revoke_all_at(&self, now: i64) -> (usize, bool) {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        st.prune(now);
        let count = st.active.len();
        let drained: Vec<(String, ActiveSession)> =
            std::mem::take(&mut st.active).into_iter().collect();
        for (id, s) in drained {
            let mut row = s.to_row();
            row.connected = false;
            st.pending_pen_rows.insert(id.clone(), row);
            st.revoked.insert(id, s.expires_at_ms);
        }
        st.pending_pen_revoke_all = true;
        st.rev_counter = st.rev_counter.wrapping_add(1);
        let rev = st.rev_counter;
        let saved = if st.broken {
            false
        } else {
            self.persist_locked(&st)
        };
        drop(st);

        self.rev_tx.send_replace(rev);
        (count, saved)
    }

    /// Returns durable pending-Pen-revocation state awaiting acknowledgement from Pen.
    pub fn pending_pen_revocations(&self) -> PendingPenRevocations {
        let st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        PendingPenRevocations {
            rev_counter: st.rev_counter,
            revoke_all: st.pending_pen_revoke_all,
            session_ids: st.pending_pen_revokes.iter().cloned().collect(),
            rows: st.pending_pen_rows.values().cloned().collect(),
        }
    }

    /// Clears a single session from the durable pending-Pen-revocation queue once Pen acknowledges.
    pub fn mark_pen_revoked(&self, session_id: &str) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let changed_id = st.pending_pen_revokes.remove(session_id);
        let changed_row = st.pending_pen_rows.remove(session_id).is_some();
        if (!changed_id && !changed_row) || st.broken {
            return !st.broken;
        }
        self.persist_locked(&st)
    }

    /// Clears pending Pen revocations once Pen acknowledges `temp_web.revoke { all: true }`.
    /// Uses `acked_rev` to avoid clearing a newer concurrent revocation that arrived while the
    /// Pen RPC was in flight.
    pub fn mark_pen_revoked_all(&self, acked_rev: u64, acked_ids: &[String]) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let mut changed = false;
        if st.rev_counter == acked_rev {
            changed = st.pending_pen_revoke_all
                || !st.pending_pen_revokes.is_empty()
                || !st.pending_pen_rows.is_empty();
            st.pending_pen_revoke_all = false;
            st.pending_pen_revokes.clear();
            st.pending_pen_rows.clear();
        } else {
            for id in acked_ids {
                if st.pending_pen_revokes.remove(id) {
                    changed = true;
                }
                if st.pending_pen_rows.remove(id).is_some() {
                    changed = true;
                }
            }
        }
        if !changed || st.broken {
            return !st.broken;
        }
        self.persist_locked(&st)
    }

    /// Lists all active non-expired temporary web sessions sorted by creation time descending.
    pub fn list(&self) -> Vec<TemporaryWebSessionRow> {
        self.list_at(now_ms())
    }

    pub fn list_at(&self, now: i64) -> Vec<TemporaryWebSessionRow> {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        st.prune(now);
        let mut rows: Vec<(i64, TemporaryWebSessionRow)> = st
            .active
            .values()
            .map(|s| (s.created_at_ms, s.to_row()))
            .collect();
        rows.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.session_id.cmp(&b.1.session_id))
        });
        rows.into_iter().map(|(_, r)| r).collect()
    }

    pub fn watch_revocations(&self) -> watch::Receiver<u64> {
        self.rev_tx.subscribe()
    }

    pub fn subscribe_alerts(&self) -> broadcast::Receiver<TemporaryWebSessionAlert> {
        self.alert_tx.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_adm(id: &str, now: i64) -> TempWebAdmission {
        TempWebAdmission {
            session_id: id.to_owned(),
            noise_pub: "A".repeat(43),
            origin: "https://app.trygoat.ai".to_owned(),
            browser_label: Some("Chrome · macOS".to_owned()),
            ip_region: Some("Seoul, KR".to_owned()),
            approver_phone_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            expires_at_ms: now + 7_200_000,
            idle_timeout_ms: 1_800_000,
        }
    }

    #[test]
    fn admit_emits_alert_and_revoke_wakes_watcher_and_persists_across_restart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let reg = TemporaryWebSessions::load(dir.path());
        let mut alerts = reg.subscribe_alerts();
        let rev_rx = reg.watch_revocations();
        let t0 = now_ms();

        let guard = reg
            .connect_at(sample_adm("sess_0123456789ab", t0), t0)
            .expect("admit");
        let alert = alerts.try_recv().expect("real-time alert");
        assert_eq!(alert.session_id, "sess_0123456789ab");
        assert_eq!(alert.origin, "https://app.trygoat.ai");
        assert!(reg.is_active_at("sess_0123456789ab", &"A".repeat(43), t0 + 1000));
        assert_eq!(reg.list_at(t0 + 1000).len(), 1);

        // Periodic activity keeps the session within its 30m idle window, but NEVER extends
        // the non-extendable 2h absolute expiry.
        for step in [
            1_200_000, 2_400_000, 3_600_000, 4_800_000, 6_000_000, 7_190_000,
        ] {
            reg.touch_activity_at("sess_0123456789ab", t0 + step);
        }
        assert!(reg.is_active_at("sess_0123456789ab", &"A".repeat(43), t0 + 7_199_999));
        assert!(!reg.is_active_at("sess_0123456789ab", &"A".repeat(43), t0 + 7_200_000));

        // Revoke synchronously wakes watcher and persists durable tombstone.
        let outcome = reg.revoke_at("sess_0123456789ab", t0 + 2000);
        assert!(outcome.was_active);
        assert!(outcome.saved);
        assert!(*rev_rx.borrow() > 0);
        assert!(!reg.is_active_at("sess_0123456789ab", &"A".repeat(43), t0 + 2001));
        drop(guard);

        // Simulated host restart reloads tombstone and rejects reconnect.
        let reloaded = TemporaryWebSessions::load(dir.path());
        let err = reloaded
            .connect_at(sample_adm("sess_0123456789ab", t0), t0 + 3000)
            .err()
            .expect("revoked after restart");
        assert_eq!(err, TempWebAdmitError::Revoked);
    }

    #[test]
    fn idle_timeout_expires_session_and_key_mismatch_fails_closed() {
        let reg = TemporaryWebSessions::in_memory();
        let t0 = 1_770_000_000_000_i64;
        let _g = reg
            .connect_at(sample_adm("sess_idle_test_01", t0), t0)
            .expect("admit");

        // Wrong noise_pub trying to attach to existing session fails closed.
        let mut wrong = sample_adm("sess_idle_test_01", t0);
        wrong.noise_pub = "B".repeat(43);
        assert_eq!(
            reg.connect_at(wrong, t0 + 1000).err(),
            Some(TempWebAdmitError::KeyMismatch)
        );

        // Idle timeout (30m) expires session even before 2h absolute TTL.
        assert!(!reg.is_active_at("sess_idle_test_01", &"A".repeat(43), t0 + 1_800_000));
    }

    #[test]
    fn corrupt_or_unreadable_revocations_file_fails_closed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mesh_dir = dir.path().join("mesh");
        std::fs::create_dir_all(&mesh_dir).expect("mkdir");
        std::fs::write(mesh_dir.join(REVOCATIONS_FILE), b"{not-valid-json").expect("write");

        let reg = TemporaryWebSessions::load(dir.path());
        assert!(reg.is_storage_broken());
        assert!(reg.is_revoked("sess_any_01234567"));
        let t0 = now_ms();
        assert_eq!(
            reg.connect_at(sample_adm("sess_any_01234567", t0), t0)
                .err(),
            Some(TempWebAdmitError::Revoked)
        );
        assert!(!reg.is_active_at("sess_any_01234567", &"A".repeat(43), t0));
        // Revoke refuses to overwrite the corrupt file and reports saved == false.
        let outcome = reg.revoke_at("sess_any_01234567", t0);
        assert!(!outcome.saved);

        // Unreadable path (a directory where the revocations file is expected) also fails closed.
        let dir2 = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir2.path().join("mesh").join(REVOCATIONS_FILE)).expect("mkdir");
        let reg2 = TemporaryWebSessions::load(dir2.path());
        assert!(reg2.is_storage_broken());
        assert_eq!(
            reg2.connect_at(sample_adm("sess_any_01234568", t0), t0)
                .err(),
            Some(TempWebAdmitError::Revoked)
        );
    }

    #[test]
    fn concurrent_revokes_serialize_atomically_and_preserve_all_tombstones() {
        let dir = tempfile::tempdir().expect("tempdir");
        let reg = TemporaryWebSessions::load(dir.path());
        let t0 = now_ms();
        let ids: Vec<String> = (0..8).map(|i| format!("sess_concurrent_{i:02}")).collect();
        let mut guards = Vec::new();
        for id in &ids {
            guards.push(
                reg.connect_at(sample_adm(id, t0), t0)
                    .expect("admit session"),
            );
        }

        std::thread::scope(|scope| {
            for id in &ids {
                let reg_ref = Arc::clone(&reg);
                let id = id.clone();
                scope.spawn(move || {
                    let out = reg_ref.revoke_at(&id, t0 + 1000);
                    assert!(out.saved, "atomic persist must succeed for {id}");
                });
            }
        });
        drop(guards);

        let reloaded = TemporaryWebSessions::load(dir.path());
        assert!(!reloaded.is_storage_broken());
        let pending = reloaded.pending_pen_revocations();
        for id in &ids {
            assert!(
                reloaded.is_revoked(id),
                "{id} must stay revoked after reload"
            );
            assert!(
                pending.session_ids.contains(id),
                "{id} must remain in durable pending_pen_revokes until Pen ack"
            );
        }
        assert_eq!(pending.rows.len(), ids.len());
    }

    #[test]
    fn pending_revoke_all_fences_pen_only_sessions_across_restart_until_pen_ack() {
        let dir = tempfile::tempdir().expect("tempdir");
        let t0 = now_ms();
        // Host restarts with empty local `active` map while Pen still has a previously-admitted
        // browser session. Owner issues `revoke_all` while Pen is unreachable.
        let reg = TemporaryWebSessions::load(dir.path());
        let (count, saved) = reg.revoke_all_at(t0);
        assert_eq!(count, 0);
        assert!(saved);

        // Reload from disk to simulate another host restart before Pen acknowledges.
        let reloaded = TemporaryWebSessions::load(dir.path());
        assert!(reloaded.pending_pen_revocations().revoke_all);
        assert!(reloaded.is_revoked("sess_pen_only_before_restart"));
        assert_eq!(
            reloaded
                .connect_at(sample_adm("sess_pen_only_before_restart", t0), t0 + 1000)
                .err(),
            Some(TempWebAdmitError::Revoked),
            "pending revoke_all must fence Pen-only sessions on connect"
        );

        // Once Pen acknowledges `temp_web.revoke { all: true }`, new sessions are admitted again.
        let pending = reloaded.pending_pen_revocations();
        assert!(reloaded.mark_pen_revoked_all(pending.rev_counter, &pending.session_ids));
        assert!(!reloaded.pending_pen_revocations().revoke_all);
        let _g = reloaded
            .connect_at(sample_adm("sess_post_revoke_new_01", t0), t0 + 2000)
            .expect("new session admitted after Pen ack");
    }

    #[cfg(unix)]
    #[test]
    fn durable_revocation_write_sets_0600_mode_and_leaves_no_temp_files() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().expect("tempdir");
        let t0 = now_ms();
        let reg = TemporaryWebSessions::load(dir.path());
        let outcome = reg.revoke_at("sess_durable_mode_01", t0);
        assert!(outcome.saved);

        let mesh_dir = dir.path().join("mesh");
        let rev_path = mesh_dir.join(REVOCATIONS_FILE);
        let mode = std::fs::metadata(&rev_path)
            .expect("revocations file metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "revocations file must be mode 0600");

        let entries: Vec<_> = std::fs::read_dir(&mesh_dir)
            .expect("read mesh dir")
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            entries,
            vec![REVOCATIONS_FILE.to_owned()],
            "no stale temp files may remain after atomic durable persist"
        );
    }
}
