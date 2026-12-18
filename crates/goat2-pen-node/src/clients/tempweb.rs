//! Temporary web sessions (`temp_web.go`): the live sessions a phone-signed grant admitted, in memory only, and the
//! durable revocations and replay guards in `<pen>/temp-web-revocations.json` (0600, Go's shape: `revokedSessions`,
//! `revokedGrants`, `consumedNonces`, `consumedGrants`, each omitted when empty). An unreadable file refuses every
//! temporary web admission until it is cleared.
//!
//! A grant's first use is fresh from 60 s before to 120 s after its issue time and spends its nonce and grant id for
//! good (saved before the session counts); a reconnect of the same session matches the live entry field by field and is
//! refused after a restart. Every frame touches the session ([`TempWebBook::touch`]), which never extends its absolute
//! expiry.
//!
//! Owner: lane P2-H (phones and browsers). Ports `tempWebBook` and its methods (`pen/internal/daemon/temp_web.go:62-505`).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard};

use goat2_pen_proto::control::answers::TempWebSession;
use goat2_pen_proto::login::TempWebGrantV1;
use goat2_pen_proto::strictjson::Value;
use goat2_pen_store::Home;
use subtle::ConstantTimeEq as _;

use super::grant::{INITIAL_FORWARD_MS, INITIAL_PAST_MS, MAX_ACTIVE, MAX_TTL_MS, PRUNE_GRACE_MS};

/// The state file (`tempWebRevocationsFile`).
pub const TEMP_WEB_REVOCATIONS_FILE: &str = "temp-web-revocations.json";

type Expiries = BTreeMap<String, u64>;

#[derive(Default)]
struct State {
    broken: bool,
    active: HashMap<String, TempWebSession>,
    revoked_sessions: Expiries,
    revoked_grants: Expiries,
    consumed_nonces: Expiries,
    consumed_grants: Expiries,
}

/// The book.
pub struct TempWebBook {
    home: Option<Home>,
    st: Mutex<State>,
}

impl std::fmt::Debug for TempWebBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TempWebBook").finish_non_exhaustive()
    }
}

/// `tempWebSessionExpired`.
pub fn expired(s: &TempWebSession, now_ms: u64) -> bool {
    now_ms >= s.expires_at_ms
        || (now_ms >= s.last_active_at_ms && now_ms - s.last_active_at_ms >= s.idle_timeout_ms)
}

fn ct(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

/// `sanitizeTempWebLabel`: trimmed, control characters dropped, cut once it reaches `max` bytes.
pub fn sanitize_label(s: &str, max: usize) -> String {
    let mut out = String::new();
    for c in s.trim().chars().filter(|c| !c.is_control()) {
        out.push(c);
        if out.len() >= max {
            break;
        }
    }
    out.trim().to_owned()
}

fn read_map(v: &serde_json::Value, name: &str) -> Result<Expiries, String> {
    match v.get(name) {
        None | Some(serde_json::Value::Null) => Ok(Expiries::new()),
        Some(m) => serde_json::from_value(m.clone()).map_err(|e| format!("{name}: {e}")),
    }
}

fn map_value(m: &Expiries) -> Value {
    Value::Object(m.iter().map(|(k, v)| (k.clone(), Value::int(v))).collect())
}

impl State {
    fn prune(&mut self, now: u64) -> bool {
        let mut changed = false;
        for m in [
            &mut self.revoked_sessions,
            &mut self.revoked_grants,
            &mut self.consumed_nonces,
            &mut self.consumed_grants,
        ] {
            let before = m.len();
            m.retain(|_, exp| !(now > *exp && now - *exp > PRUNE_GRACE_MS));
            changed |= m.len() != before;
        }
        self.active.retain(|_, s| !expired(s, now));
        changed
    }

    fn file(&self) -> Value {
        let mut members = Vec::new();
        for (name, m) in [
            ("revokedSessions", &self.revoked_sessions),
            ("revokedGrants", &self.revoked_grants),
            ("consumedNonces", &self.consumed_nonces),
            ("consumedGrants", &self.consumed_grants),
        ] {
            if !m.is_empty() {
                members.push((name.to_owned(), map_value(m)));
            }
        }
        Value::Object(members)
    }
}

impl TempWebBook {
    /// `loadTempWebBook` (`home` None: memory only, for tests).
    pub fn load(home: Option<Home>, log: &dyn Fn(&str)) -> Self {
        let mut st = State::default();
        if let Some(h) = &home {
            let read = h
                .read_bytes(TEMP_WEB_REVOCATIONS_FILE)
                .map_err(|e| e.to_string())
                .and_then(|b| match b {
                    None => Ok(None),
                    Some(b) => serde_json::from_slice::<serde_json::Value>(&b)
                        .map_err(|e| e.to_string())
                        .and_then(|v| {
                            if !v.is_object() && !v.is_null() {
                                return Err("not an object".into());
                            }
                            Ok(Some(v))
                        }),
                });
            match read {
                Err(e) => {
                    log(&format!(
                        "{TEMP_WEB_REVOCATIONS_FILE}: unreadable, refusing temp web admissions until cleared: {e}"
                    ));
                    st.broken = true;
                }
                Ok(None) => {}
                Ok(Some(v)) => {
                    let maps = (|| -> Result<_, String> {
                        Ok((
                            read_map(&v, "revokedSessions")?,
                            read_map(&v, "revokedGrants")?,
                            read_map(&v, "consumedNonces")?,
                            read_map(&v, "consumedGrants")?,
                        ))
                    })();
                    match maps {
                        Ok((a, b, c, d)) => {
                            st.revoked_sessions = a;
                            st.revoked_grants = b;
                            st.consumed_nonces = c;
                            st.consumed_grants = d;
                        }
                        Err(e) => {
                            log(&format!(
                                "{TEMP_WEB_REVOCATIONS_FILE}: unreadable, refusing temp web admissions until cleared: {e}"
                            ));
                            st.broken = true;
                        }
                    }
                }
            }
        }
        TempWebBook {
            home,
            st: Mutex::new(st),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the state file was unreadable.
    pub fn broken(&self) -> bool {
        self.lock().broken
    }

    fn save(&self, st: &State) -> Result<(), String> {
        let Some(h) = &self.home else {
            return Ok(());
        };
        let save = || {
            let _lock = h.lock().map_err(|e| e.to_string())?;
            h.write_json(TEMP_WEB_REVOCATIONS_FILE, &st.file(), 0o600)
                .map_err(|e| e.to_string())
        };
        // Admission runs on the runtime (P2-D's desk must not block): the file lock and the write leave the worker
        // thread to the other tasks on a multi-thread runtime, as Go's save blocks only its own goroutine.
        match tokio::runtime::Handle::try_current().map(|h| h.runtime_flavor()) {
            Ok(tokio::runtime::RuntimeFlavor::MultiThread) => tokio::task::block_in_place(save),
            _ => save(),
        }
    }

    /// The locked half of `admitTempWeb`, after the grant's own checks passed: tombstones, then a reconnect of the live
    /// session or a fresh first use (nonce and grant spent and saved before the session counts).
    pub fn admit(
        &self,
        g: &TempWebGrantV1,
        remote_key: &str,
        now_ms: u64,
    ) -> Option<TempWebSession> {
        let mut st = self.lock();
        if st.broken {
            return None;
        }
        st.prune(now_ms);
        if st.revoked_sessions.contains_key(&g.session_id)
            || st.revoked_grants.contains_key(&g.grant_id)
        {
            return None;
        }
        if let Some(active) = st.active.get_mut(&g.session_id) {
            if expired(active, now_ms) {
                st.active.remove(&g.session_id);
                return None;
            }
            let same = ct(&g.grant_id, &active.grant_id)
                && ct(&g.web_noise_pub, &active.web_noise_pub)
                && ct(&g.approver_phone_id, &active.approver_phone_id)
                && g.origin == active.origin
                && g.account_id == active.account_id
                && g.mesh_id == active.mesh_id
                && g.issued_at_ms == active.issued_at_ms
                && g.expires_at_ms == active.expires_at_ms
                && g.idle_timeout_ms == active.idle_timeout_ms;
            if !same {
                return None;
            }
            active.last_active_at_ms = now_ms;
            return Some(active.clone());
        }
        let now = i64::try_from(now_ms).ok()?;
        let issued = i64::try_from(g.issued_at_ms).unwrap_or(-1);
        if now < issued.wrapping_sub(INITIAL_PAST_MS)
            || now > issued.wrapping_add(INITIAL_FORWARD_MS)
        {
            return None;
        }
        if st.consumed_nonces.contains_key(&g.nonce)
            || st.consumed_grants.contains_key(&g.grant_id)
            || st.active.len() >= MAX_ACTIVE
        {
            return None;
        }
        st.consumed_nonces.insert(g.nonce.clone(), g.expires_at_ms);
        st.consumed_grants
            .insert(g.grant_id.clone(), g.expires_at_ms);
        if self.save(&st).is_err() {
            st.consumed_nonces.remove(&g.nonce);
            st.consumed_grants.remove(&g.grant_id);
            return None;
        }
        let sess = TempWebSession {
            session_id: g.session_id.clone(),
            grant_id: g.grant_id.clone(),
            account_id: g.account_id.clone(),
            mesh_id: g.mesh_id.clone(),
            origin: g.origin.clone(),
            web_noise_pub: remote_key.to_owned(),
            approver_phone_id: g.approver_phone_id.clone(),
            browser_label: sanitize_label(&g.browser_label, 96),
            ip_region: sanitize_label(&g.ip_region, 64),
            issued_at_ms: g.issued_at_ms,
            expires_at_ms: g.expires_at_ms,
            idle_timeout_ms: g.idle_timeout_ms,
            last_active_at_ms: now_ms,
        };
        st.active.insert(g.session_id.clone(), sess.clone());
        Some(sess)
    }

    fn live<'a>(
        st: &'a mut State,
        session_id: &str,
        now_ms: u64,
    ) -> Option<&'a mut TempWebSession> {
        if st.broken || st.revoked_sessions.contains_key(session_id) {
            return None;
        }
        let grant = st.active.get(session_id)?.grant_id.clone();
        if st.revoked_grants.contains_key(&grant)
            || st
                .active
                .get(session_id)
                .is_some_and(|s| expired(s, now_ms))
        {
            st.active.remove(session_id);
            return None;
        }
        st.active.get_mut(session_id)
    }

    /// `isActive`: the session is live and belongs to `noise_pub`.
    pub fn is_active(&self, session_id: &str, noise_pub: &str, now_ms: u64) -> bool {
        let mut st = self.lock();
        Self::live(&mut st, session_id, now_ms).is_some_and(|s| ct(noise_pub, &s.web_noise_pub))
    }

    /// `touch`: advances the session's last activity (never its expiry); whether it is still live for `noise_pub`.
    pub fn touch(&self, session_id: &str, noise_pub: &str, now_ms: u64) -> bool {
        let mut st = self.lock();
        let Some(s) = Self::live(&mut st, session_id, now_ms) else {
            return false;
        };
        if !ct(noise_pub, &s.web_noise_pub) {
            return false;
        }
        s.last_active_at_ms = s.last_active_at_ms.max(now_ms);
        true
    }

    /// `nextDeadline`: (expires, last active, idle timeout) of a live entry.
    pub fn next_deadline(&self, session_id: &str) -> Option<(u64, u64, u64)> {
        self.lock()
            .active
            .get(session_id)
            .map(|s| (s.expires_at_ms, s.last_active_at_ms, s.idle_timeout_ms))
    }

    /// `revokeAll`: tombstones every live session (saved) and forgets them; how many.
    pub fn revoke_all(&self, now_ms: u64) -> (usize, Result<(), String>) {
        let mut st = self.lock();
        st.prune(now_ms);
        let n = st.active.len();
        if n == 0 {
            return (0, Ok(()));
        }
        let live: Vec<(String, String, u64)> = st
            .active
            .values()
            .map(|s| (s.session_id.clone(), s.grant_id.clone(), s.expires_at_ms))
            .collect();
        for (id, grant, exp) in live {
            st.revoked_sessions.insert(id, exp);
            if !grant.is_empty() {
                st.revoked_grants.insert(grant, exp);
            }
        }
        let saved = self.save(&st);
        st.active.clear();
        (n, saved)
    }

    /// `revokeOne`: tombstones `session_id` and/or `grant_id` (each resolving the other from a live session) before
    /// forgetting the live session; returns how many it revoked (1 for a tombstone alone) and the resolved ids.
    pub fn revoke_one(
        &self,
        session_id: &str,
        grant_id: &str,
        now_ms: u64,
    ) -> (usize, String, String, Result<(), String>) {
        let mut st = self.lock();
        st.prune(now_ms);
        let (mut sid, mut gid) = (session_id.to_owned(), grant_id.to_owned());
        let mut exp = now_ms + MAX_TTL_MS;
        let mut removed = 0;
        if !sid.is_empty() {
            if let Some(s) = st.active.get(&sid) {
                if gid.is_empty() {
                    gid = s.grant_id.clone();
                }
                exp = exp.max(s.expires_at_ms);
                removed += 1;
            }
        } else if !gid.is_empty()
            && let Some(s) = st.active.values().find(|s| s.grant_id == gid)
        {
            sid = s.session_id.clone();
            exp = exp.max(s.expires_at_ms);
            removed += 1;
        }
        if !sid.is_empty() {
            st.revoked_sessions.insert(sid.clone(), exp);
        }
        if !gid.is_empty() {
            st.revoked_grants.insert(gid.clone(), exp);
        }
        if let Err(e) = self.save(&st) {
            return (0, sid, gid, Err(e));
        }
        if !sid.is_empty() {
            st.active.remove(&sid);
        }
        (removed.max(1), sid, gid, Ok(()))
    }

    /// The expired half of `expireTempWebSessions`: forgets expired or idle sessions (and prunes, saving when that
    /// changed the file); their ids, whose tunnels the caller closes.
    pub fn expire(&self, now_ms: u64) -> Vec<String> {
        let mut st = self.lock();
        let gone: Vec<String> = st
            .active
            .iter()
            .filter(|(_, s)| expired(s, now_ms))
            .map(|(k, _)| k.clone())
            .collect();
        for k in &gone {
            st.active.remove(k);
        }
        if st.prune(now_ms) {
            let _ = self.save(&st);
        }
        gone
    }

    /// The live sessions, newest issue first, then by session id (`ListTempWebSessions` after its expiry pass).
    pub fn list(&self, now_ms: u64) -> Vec<TempWebSession> {
        let st = self.lock();
        let mut out: Vec<TempWebSession> = st
            .active
            .values()
            .filter(|s| !expired(s, now_ms))
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            b.issued_at_ms
                .cmp(&a.issued_at_ms)
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(session: &str, grant: &str, nonce: &str) -> TempWebGrantV1 {
        TempWebGrantV1 {
            v: 1,
            grant_id: grant.into(),
            session_id: session.into(),
            nonce: nonce.into(),
            account_id: "a".into(),
            mesh_id: "m".into(),
            origin: "https://app.trygoat.ai".into(),
            web_noise_pub: "K".into(),
            approver_phone_id: "p".into(),
            issued_at_ms: 1_000_000,
            expires_at_ms: 1_000_000 + 3_600_000,
            idle_timeout_ms: 300_000,
            browser_label: " Fire\u{7}fox ".into(),
            ..TempWebGrantV1::default()
        }
    }

    /// First use inside the freshness window, single-use nonce and grant, field-exact reconnect, idle expiry.
    #[test]
    fn first_use_replay_and_reconnect() {
        let b = TempWebBook::load(None, &|_| {});
        let g = grant("s1", "g1", "n1");
        assert!(b.admit(&g, "K", 1_000_000 - 60_001).is_none(), "too early");
        assert!(b.admit(&g, "K", 1_000_000 + 120_001).is_none(), "too late");
        let s = b.admit(&g, "K", 1_000_000).unwrap();
        assert_eq!(s.browser_label, "Firefox");
        let mut changed = g.clone();
        changed.origin = "https://nightly.app.trygoat.ai".into();
        assert!(
            b.admit(&changed, "K", 1_000_010).is_none(),
            "a reconnect must match every field"
        );
        assert!(
            b.admit(&g, "K", 1_200_000).is_some(),
            "a reconnect after the freshness window"
        );
        assert!(
            b.admit(&grant("s2", "g2", "n1"), "K", 1_000_000).is_none(),
            "nonce spent"
        );
        assert!(
            b.admit(&grant("s2", "g1", "n2"), "K", 1_000_000).is_none(),
            "grant spent"
        );
        assert!(b.touch("s1", "K", 1_300_000));
        assert!(!b.touch("s1", "X", 1_300_000), "another key");
        assert!(!b.is_active("s1", "K", 1_300_000 + 300_000), "idle out");
        assert!(b.list(1_300_000).is_empty());
    }

    /// Revocations are tombstoned durably in Go's file shape and refuse a later reconnect or first use.
    #[test]
    fn revoke_persists_tombstones() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::open_dir(goat2_pen_proto::wire::ChannelTag::Release, dir.path()).unwrap();
        let b = TempWebBook::load(Some(home.clone()), &|_| {});
        b.admit(&grant("s1", "g1", "n1"), "K", 1_000_000).unwrap();
        let (n, sid, gid, saved) = b.revoke_one("", "g1", 1_000_100);
        assert_eq!((n, sid.as_str(), gid.as_str()), (1, "s1", "g1"));
        saved.unwrap();
        let text = String::from_utf8(home.read_bytes(TEMP_WEB_REVOCATIONS_FILE).unwrap().unwrap())
            .unwrap();
        assert_eq!(
            text,
            "{\n  \"revokedSessions\": {\n    \"s1\": 15400100\n  },\n  \"revokedGrants\": {\n    \"g1\": 15400100\n  },\n  \"consumedNonces\": {\n    \"n1\": 4600000\n  },\n  \"consumedGrants\": {\n    \"g1\": 4600000\n  }\n}\n"
        );
        let again = TempWebBook::load(Some(home.clone()), &|_| {});
        assert!(
            again
                .admit(&grant("s1", "g9", "n9"), "K", 1_000_000)
                .is_none(),
            "session tombstone survives"
        );
        std::fs::write(home.path(TEMP_WEB_REVOCATIONS_FILE), b"[").unwrap();
        let broken = TempWebBook::load(Some(home), &|_| {});
        assert!(broken.broken());
        assert!(
            broken
                .admit(&grant("s5", "g5", "n5"), "K", 1_000_000)
                .is_none()
        );
    }
}
