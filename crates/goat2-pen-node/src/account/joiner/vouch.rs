//! Vouch (`pen/internal/daemon/vouch.go`, all of it): a signed-in member that is not itself vouched registers every
//! other member of its bound mesh with the login service's registry, and keeps a journal (`vouches.json`) so that a
//! request that may have committed is reconciled (a forget queued) once the member leaves the mesh.
//!
//! Locks, outermost first: `vouch_run` (one pass at a time, held across the pass's requests), `acctSave`, the
//! journal's. Only `vouch_run` is held across an await.
//!
//! Owner: lane P2-G (account), part `joiner`.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::time::Duration;

use goat2_pen_proto::control::answers::MeshVouchStatus;
use goat2_pen_proto::control::gojson::{self, Value as GoValue};
use goat2_pen_proto::identity::node_id;
use goat2_pen_proto::mesh::b64::decode_key;
use goat2_pen_proto::mesh::view::View;
use goat2_pen_proto::strictjson::Value;
use goat2_pen_store::forgets::PendingForget;
use sha2::{Digest, Sha256};

use super::seams::LoginErr;
use crate::account::Account;
use crate::account::client::ClientError;
use crate::runtime::StopSignal;

/// `meshVouchFileName`.
pub const VOUCHES_FILE: &str = "vouches.json";
/// A pass's interval when nothing is due sooner.
const INTERVAL: Duration = Duration::from_secs(15 * 60);
/// The bound of one registry request.
const VOUCH_TIMEOUT: Duration = Duration::from_secs(15);

/// `meshVouchEntry`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Entry {
    pub state: String,
    pub at: i64,
}

/// `meshVouchFile`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Journal {
    pub account_id: String,
    pub nodes: BTreeMap<String, Entry>,
}

impl Journal {
    fn to_value(&self) -> Value {
        let nodes = self
            .nodes
            .iter()
            .map(|(k, e)| {
                (
                    k.clone(),
                    Value::Object(vec![
                        ("state".into(), Value::str(&e.state)),
                        ("at".into(), Value::int(e.at)),
                    ]),
                )
            })
            .collect();
        Value::Object(vec![
            ("accountId".into(), Value::str(&self.account_id)),
            ("nodes".into(), Value::map(nodes)),
        ])
    }

    /// json.Unmarshal of vouches.json (Go's grammar, case-insensitive members, the last duplicate wins).
    fn from_bytes(b: &[u8]) -> Result<Self, String> {
        let bad = |what: &str| format!("state: {VOUCHES_FILE}: json: {what}");
        let v = gojson::parse(b).map_err(|_| format!("state: {VOUCHES_FILE}: invalid JSON"))?;
        let mut j = Journal::default();
        let GoValue::Object(members) = &v else {
            return match v {
                GoValue::Null => Ok(j),
                _ => Err(bad("cannot unmarshal into daemon.meshVouchFile")),
            };
        };
        for (k, val) in members {
            if gojson::field_matches(k, "accountId") {
                match val {
                    GoValue::String(s) => j.account_id.clone_from(s),
                    GoValue::Null => {}
                    _ => return Err(bad("accountId is not a string")),
                }
            } else if gojson::field_matches(k, "nodes") {
                match val {
                    GoValue::Null => j.nodes.clear(),
                    GoValue::Object(nodes) => {
                        for (id, e) in nodes {
                            let mut entry = j.nodes.remove(id).unwrap_or_default();
                            match e {
                                GoValue::Null => {}
                                GoValue::Object(fields) => {
                                    for (f, fv) in fields {
                                        if gojson::field_matches(f, "state") {
                                            match fv {
                                                GoValue::String(s) => entry.state.clone_from(s),
                                                GoValue::Null => {}
                                                _ => return Err(bad("state is not a string")),
                                            }
                                        } else if gojson::field_matches(f, "at") {
                                            match fv {
                                                GoValue::Number(n) => {
                                                    entry.at = n
                                                        .parse()
                                                        .map_err(|_| bad("at is not an int64"))?;
                                                }
                                                GoValue::Null => {}
                                                _ => return Err(bad("at is not a number")),
                                            }
                                        }
                                    }
                                }
                                _ => return Err(bad("a node is not an object")),
                            }
                            j.nodes.insert(id.clone(), entry);
                        }
                    }
                    _ => return Err(bad("nodes is not an object")),
                }
            }
        }
        Ok(j)
    }
}

/// The journal and whether it was read (`vouchState`, `vouchLoaded`), under `vouchMu`.
#[derive(Debug, Default)]
pub(crate) struct VouchBook {
    pub journal: Journal,
    pub loaded: bool,
}

/// What a pass ends with (`vouchMembers`' results): when to run again, whether it failed (backoff), and the
/// account and token found ineligible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pass {
    pub next: Duration,
    pub failed: bool,
    pub ineligible: String,
}

fn pass(next: Duration, failed: bool) -> Pass {
    Pass {
        next,
        failed,
        ineligible: String::new(),
    }
}

impl Account {
    /// The view a pass reads: the node's, or a test's (D7a keeps a bound view out of a scratch home).
    fn vouch_view(&self) -> std::sync::Arc<View> {
        match &self.joiner.opts.test_view {
            Some(v) => v(),
            None => self.core.view(),
        }
    }

    fn vouches(&self) -> std::sync::MutexGuard<'_, VouchBook> {
        self.joiner.vouch.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn write_journal(&self, j: &Journal) -> Result<(), String> {
        self.core
            .home()
            .write_json(VOUCHES_FILE, &j.to_value(), 0o600)
            .map_err(|e| e.to_string())
    }

    /// `pokeVouch`.
    pub fn poke_vouch(&self) {
        self.joiner.vouch_poke.notify_one();
    }

    /// The view changed (`vouchViewChanged` and `pokeVouch` of `viewChanged`, daemon.go:1339-1340).
    pub fn vouch_view_changed(&self) {
        self.joiner.vouch_changed.store(true, Ordering::SeqCst);
        self.poke_vouch();
    }

    /// `clearVouchesLocked` (the caller holds `acctSave`): a request already on the wire can still commit after a
    /// sign-out, so its `sending` entry stays until it can be reconciled under the same account.
    pub fn clear_vouches_locked(&self) {
        let mut b = self.vouches();
        let mut keep = Journal {
            account_id: b.journal.account_id.clone(),
            nodes: BTreeMap::new(),
        };
        for (id, e) in &b.journal.nodes {
            if e.state == "sending" {
                keep.nodes.insert(id.clone(), e.clone());
            }
        }
        if keep.nodes.is_empty() {
            keep.account_id.clear();
        }
        b.journal = keep;
        b.loaded = true;
        if let Err(e) = self.write_journal(&b.journal) {
            self.core.log(&format!("{VOUCHES_FILE}: {e}"));
        }
    }

    /// `meshVouchStatus`: what `AccountStatus` reports as `meshVouch` (None for a vouched member, which never vouches).
    pub fn mesh_vouch_status(&self, account: &str, v: &View) -> Option<MeshVouchStatus> {
        if account.is_empty() || v.account.is_none() {
            return None;
        }
        let voucher = matches!(self.joiner.seams.local_account(self), Some(l) if !l.mesh_vouched);
        if !voucher {
            return None;
        }
        let me = self.id.node_id();
        let b = self.vouches();
        let mut st = MeshVouchStatus::default();
        for m in v.members.values() {
            if m.node_id == me {
                continue;
            }
            let state = if b.journal.account_id == account {
                b.journal
                    .nodes
                    .get(&m.node_id)
                    .map_or("", |e| e.state.as_str())
            } else {
                ""
            };
            match state {
                "vouched" => st.vouched += 1,
                "limit" => st.limit_reached += 1,
                _ => st.pending += 1,
            }
        }
        Some(st)
    }

    /// `reconcileVouchesLocked` (the caller holds `acctSave` and the journal): a forget is queued for every member
    /// that left while its registration may have committed, then the departed members leave the journal.
    fn reconcile_vouches_locked(
        &self,
        b: &mut VouchBook,
        v: &View,
        issuer: &str,
    ) -> Result<(), String> {
        let present: std::collections::HashSet<&str> =
            v.members.values().map(|m| m.node_id.as_str()).collect();
        let forgets: Vec<PendingForget> = b
            .journal
            .nodes
            .iter()
            .filter(|(id, e)| {
                !present.contains(id.as_str()) && (e.state == "sending" || e.state == "vouched")
            })
            .map(|(id, _)| PendingForget {
                node_id: id.clone(),
                login_url: issuer.to_owned(),
            })
            .collect();
        if !forgets.is_empty() {
            self.joiner.seams.forgets_add(self, forgets)?;
        }
        b.journal
            .nodes
            .retain(|id, _| present.contains(id.as_str()));
        self.write_journal(&b.journal)
    }

    /// Whether the account, the login URL and the token a pass started with are still this node's (and no sign-out
    /// or deletion runs).
    fn vouch_current(&self, account: &str, login_url: &str, token: &[u8]) -> bool {
        let seams = &self.joiner.seams;
        let current = matches!(seams.local_account(self), Some(l)
            if l.account_id == account && l.login_url == login_url && l.entitlement_raw[..] == *token);
        current && !seams.is_signed_out_marker(self) && !self.is_account_deleting()
    }

    /// `vouchMembers`: one pass. See the module docs for the locks.
    pub(crate) async fn vouch_members(&self, changed: bool, ineligible: &str) -> Pass {
        let _run = self.joiner.vouch_run.lock().await;
        self.joiner.vouch_passes.fetch_add(1, Ordering::SeqCst);
        let seams = &self.joiner.seams;
        let blocked = self.is_account_deleting()
            || seams.deletion_holds(self)
            || seams.is_signed_out_marker(self);
        if blocked {
            return pass(INTERVAL, false);
        }
        let v = self.vouch_view();
        let Some(bound) = v.account.clone() else {
            return pass(INTERVAL, false);
        };
        let (account, issuer, token) = match seams.local_account(self) {
            Some(l) if !l.mesh_vouched => (
                l.account_id.clone(),
                l.login_url.clone(),
                l.entitlement_raw.clone(),
            ),
            _ => Default::default(),
        };
        let bound_id = if bound.account_id.is_empty() {
            bound.sub.clone()
        } else {
            bound.account_id.clone()
        };
        if account.is_empty()
            || issuer.is_empty()
            || account != bound_id
            || issuer != bound.login_url
            || !self.allows_relay(&token)
        {
            return pass(INTERVAL, false);
        }
        let Ok(issuer) = seams.valid_push_gateway_url(self, &issuer) else {
            return pass(INTERVAL, false);
        };
        let key = format!("{account}:{:x}", Sha256::digest(&token[..]));
        {
            let _save = self
                .shared
                .acct_save
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !self.vouch_current(&account, &bound.login_url, &token) {
                return pass(INTERVAL, false);
            }
            let mut b = self.vouches();
            if !b.loaded {
                match self.core.home().read_bytes(VOUCHES_FILE) {
                    Ok(None) => {}
                    Ok(Some(raw)) => match Journal::from_bytes(&raw) {
                        Ok(j) => b.journal = j,
                        Err(e) => {
                            self.core.log(&format!("{VOUCHES_FILE}: {e}"));
                            return pass(INTERVAL, true);
                        }
                    },
                    Err(e) => {
                        self.core.log(&format!("{VOUCHES_FILE}: {e}"));
                        return pass(INTERVAL, true);
                    }
                }
                b.loaded = true;
            }
            if b.journal.account_id != account {
                b.journal = Journal {
                    account_id: account.clone(),
                    nodes: BTreeMap::new(),
                };
            }
            if let Err(e) =
                self.reconcile_vouches_locked(&mut b, &self.vouch_view(), &bound.login_url)
            {
                self.core.log(&format!("vouch reconciliation: {e}"));
                return pass(INTERVAL, true);
            }
        }
        if ineligible == key {
            return Pass {
                next: INTERVAL,
                failed: false,
                ineligible: ineligible.to_owned(),
            };
        }
        let mut next = INTERVAL;
        let me = self.id.node_id();
        for m in v.members.values() {
            if m.node_id == me {
                continue;
            }
            let entry = self
                .vouches()
                .journal
                .nodes
                .get(&m.node_id)
                .cloned()
                .unwrap_or_default();
            let wait = match entry.state.as_str() {
                "vouched" | "foreign" | "refused" => Duration::from_secs(6 * 3600),
                "limit" if changed => Duration::ZERO,
                "limit" | "forgotten" => Duration::from_secs(10 * 60),
                _ => Duration::ZERO,
            };
            if !wait.is_zero() {
                let remaining = entry.at + wait.as_millis() as i64 - self.now_ms();
                if remaining > 0 {
                    next = next.min(Duration::from_millis(remaining as u64));
                    continue;
                }
            }
            let (Some(sign), Some(noise)) = (decode_key(&m.sign_pub), decode_key(&m.noise_pub))
            else {
                self.core.log("vouch: invalid member keys");
                return pass(next, true);
            };
            if node_id(&sign) != m.node_id {
                self.core.log("vouch: invalid member keys");
                return pass(next, true);
            }
            // Persisted before the request: even a lost reply may have committed remotely.
            {
                let _save = self
                    .shared
                    .acct_save
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if !self.vouch_current(&account, &bound.login_url, &token) {
                    return pass(next, false);
                }
                if self.vouch_view().member_by_node_id(&m.node_id).is_none() {
                    continue;
                }
                let mut b = self.vouches();
                b.journal.nodes.insert(
                    m.node_id.clone(),
                    Entry {
                        state: "sending".into(),
                        at: self.now_ms(),
                    },
                );
                if let Err(e) = self.write_journal(&b.journal) {
                    self.core.log(&format!("{VOUCHES_FILE}: {e}"));
                    return pass(next, true);
                }
            }
            let attempt = tokio::time::timeout(
                VOUCH_TIMEOUT,
                seams.vouch(self, &issuer, &account, &v.mesh_id, sign, noise, &m.name),
            )
            .await
            .unwrap_or(Err(LoginErr::DeadlineExceeded));
            if attempt.is_ok()
                && let Some(h) = &self.joiner.opts.after_vouch
            {
                h(&m.node_id);
            }
            let _save = self
                .shared
                .acct_save
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            {
                let mut b = self.vouches();
                if b.journal.account_id == account
                    && let Err(e) =
                        self.reconcile_vouches_locked(&mut b, &self.vouch_view(), &bound.login_url)
                {
                    self.core.log(&format!("vouch reconciliation: {e}"));
                    return pass(next, true);
                }
            }
            if !self.vouch_current(&account, &bound.login_url, &token) {
                return pass(next, false);
            }
            if self.vouch_view().member_by_node_id(&m.node_id).is_none() {
                continue;
            }
            let state = match &attempt {
                Ok(r) if r.node_id != m.node_id || r.mesh_id != v.mesh_id => {
                    self.core
                        .log("vouch: registry returned mismatched member or mesh");
                    return pass(next, true);
                }
                Ok(_) => "vouched",
                Err(LoginErr::Client(ClientError::DeviceLimit(_))) => "limit",
                Err(LoginErr::Client(ClientError::Vouch(v))) if v.code == "member_forgotten" => {
                    "forgotten"
                }
                Err(LoginErr::Client(ClientError::Vouch(v)))
                    if v.code == "voucher_not_eligible" =>
                {
                    return Pass {
                        next: INTERVAL,
                        failed: false,
                        ineligible: key,
                    };
                }
                Err(LoginErr::Client(ClientError::Vouch(v)))
                    if v.code == "node_owned_by_other_account" =>
                {
                    "foreign"
                }
                Err(LoginErr::Client(ClientError::Vouch(v))) if v.status == 403 => "refused",
                Err(e) => {
                    self.core.log(&format!("vouch failed: {e}"));
                    return pass(next, true);
                }
            };
            let mut b = self.vouches();
            b.journal.nodes.insert(
                m.node_id.clone(),
                Entry {
                    state: state.into(),
                    at: self.now_ms(),
                },
            );
            if let Err(e) = self.write_journal(&b.journal) {
                self.core.log(&format!("{VOUCHES_FILE}: {e}"));
                return pass(next, true);
            }
            if state == "limit" || state == "forgotten" {
                next = next.min(Duration::from_secs(10 * 60));
            }
        }
        pass(next, false)
    }

    /// `meshVouchLoop`: serializes registry writes and bounds retries (10 s doubling to 5 min) even while the view
    /// keeps changing. Ends with the daemon. As Go's one timer (vouch.go:123-167), the pass's deadline holds across
    /// bus events that run no pass.
    pub(crate) async fn mesh_vouch_loop(&self, mut stop: StopSignal) {
        let mut next;
        let mut deadline = tokio::time::Instant::now();
        let mut retry_after: Option<i64> = None;
        let mut backoff = Duration::from_secs(10);
        let mut ineligible = String::new();
        let mut events = self.core.bus().subscribe();
        loop {
            tokio::select! {
                _ = stop.stopped() => return,
                () = tokio::time::sleep_until(deadline) => {}
                () = self.joiner.vouch_poke.notified() => {}
                ev = events.recv() => {
                    use tokio::sync::broadcast::error::RecvError;
                    match ev {
                        Ok(crate::runtime::bus::Event::ViewChanged { .. }) | Err(RecvError::Lagged(_)) => {
                            self.joiner.vouch_changed.store(true, Ordering::SeqCst);
                        }
                        Err(RecvError::Closed) => return,
                        Ok(_) => continue,
                    }
                }
            }
            let changed = self.joiner.vouch_changed.swap(false, Ordering::SeqCst);
            let now = self.now_ms();
            next = match retry_after {
                Some(at) if now < at => {
                    if changed {
                        self.joiner.vouch_changed.store(true, Ordering::SeqCst);
                    }
                    Duration::from_millis((at - now) as u64)
                }
                _ => {
                    let p = self.vouch_members(changed, &ineligible).await;
                    ineligible = p.ineligible;
                    if p.failed {
                        retry_after = Some(now + backoff.as_millis() as i64);
                        let n = backoff;
                        backoff = (backoff * 2).min(Duration::from_secs(5 * 60));
                        n
                    } else {
                        retry_after = None;
                        backoff = Duration::from_secs(10);
                        p.next
                    }
                }
            };
            if next.is_zero() {
                next = Duration::from_secs(1);
            }
            deadline = tokio::time::Instant::now() + next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_round_trips_as_go_writes_it() {
        let mut j = Journal {
            account_id: "acct".into(),
            ..Journal::default()
        };
        j.nodes.insert(
            "b".into(),
            Entry {
                state: "vouched".into(),
                at: 2,
            },
        );
        j.nodes.insert(
            "a".into(),
            Entry {
                state: "sending".into(),
                at: 1,
            },
        );
        let enc = goat2_pen_proto::strictjson::encode_indent(&j.to_value());
        assert_eq!(
            String::from_utf8(enc.clone()).unwrap(),
            "{\n  \"accountId\": \"acct\",\n  \"nodes\": {\n    \"a\": {\n      \"state\": \"sending\",\n      \"at\": 1\n    },\n    \"b\": {\n      \"state\": \"vouched\",\n      \"at\": 2\n    }\n  }\n}"
        );
        assert_eq!(Journal::from_bytes(&enc).unwrap(), j);
        let empty = Journal::default();
        assert_eq!(
            String::from_utf8(goat2_pen_proto::strictjson::encode_indent(
                &empty.to_value()
            ))
            .unwrap(),
            "{\n  \"accountId\": \"\",\n  \"nodes\": {}\n}"
        );
    }

    #[test]
    fn journal_reads_as_json_unmarshal() {
        let j = Journal::from_bytes(
            br#"{"AccountID":"x","nodes":{"n":{"State":"limit","at":5,"extra":1}},"other":[]}"#,
        )
        .unwrap();
        assert_eq!(j.account_id, "x");
        assert_eq!(
            j.nodes["n"],
            Entry {
                state: "limit".into(),
                at: 5
            }
        );
        assert_eq!(Journal::from_bytes(b"null").unwrap(), Journal::default());
        assert!(Journal::from_bytes(br#"{"nodes":[]}"#).is_err());
        assert!(Journal::from_bytes(br#"{"nodes":{"n":{"at":1.5}}}"#).is_err());
        assert!(Journal::from_bytes(b"{").is_err());
    }

    #[test]
    fn vouch_status_encodes_as_go() {
        let s = MeshVouchStatus {
            vouched: 1,
            limit_reached: 2,
            pending: 0,
        };
        assert_eq!(
            goat2_pen_proto::control::goencode::marshal(&s).unwrap(),
            br#"{"vouched":1,"limitReached":2,"pending":0}"#
        );
    }
}
