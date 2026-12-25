//! `GET /api/state`: what the page shows, in Go's `DashState` shape (field order, `omitempty`, empty lists as `[]`).
//!
//! It is built in process from what `status` and `ls` answer (P2-A's `base_status` and `ls`), the relay board, the
//! config's download relay and the effective mesh records. The pending requests come from P2-G's book through
//! [`super::DashboardOptions::pending`] (none until P2-G: a home with pending requests is refused under D7a), and the
//! presence sync Go starts here (`refreshPresence`) through [`super::DashboardOptions::presence`] (P2-B's
//! `Membership::refresh_presence`).
//!
//! Owner: lane P2-I (dashboard). Ports `pen/internal/daemon/dashboard.go` (`DashAccount`, `DashPending`, `DashEvent`,
//! `DashState`, `dashState`, `accountEmail`, `events`) and `shared.go` (`ApproveQuestion`).

use std::collections::HashMap;

use goat2_pen_proto::control::reply::{LsMember, RelayState, RelayTraffic, Status, Unforgotten};
use goat2_pen_proto::identity::node_id;
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::record::{
    TYPE_ACCOUNT, TYPE_ADMIT, TYPE_FOUND, TYPE_LOCK, TYPE_NAME, TYPE_REVOKE, VIA_GOOGLE, email_of,
};
use goat2_pen_proto::mesh::set::MAX_ORDINARY;
use goat2_pen_proto::mesh::view::View;
use goat2_pen_proto::strictjson::Value;
use serde::Serialize;

use crate::control::status::{MemberJson, base_status, ls};
use crate::links::plan::download_relay_of;
use crate::membership::commands::{login_command, login_command_windows};
use crate::runtime::Core;

/// `ApproveQuestion`: asked before a request named by its short id is approved.
pub const APPROVE_QUESTION: &str =
    "Approve this machine? It gets full access to every machine in the mesh.";
/// `dashMaxEvents`.
pub const MAX_EVENTS: usize = 50;

/// `DashAccount`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DashAccount {
    #[serde(rename = "loginUrl")]
    pub login_url: String,
    pub sub: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
}

/// `DashPending`: a queued request without its full fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DashPending {
    pub id: String,
    pub name: String,
    #[serde(rename = "nodeId")]
    pub node_id: String,
    pub email: String,
    pub at: i64,
}

/// `DashEvent`: one effective signed record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DashEvent {
    pub at: i64,
    /// found, admit, revoke, leave, name, account or lock.
    pub kind: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub who: Vec<String>,
    pub by: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub via: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub compromised: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
}

/// `Revoked24h`: `MemberTraffic{Relays: []RelayTraffic{}}` summed with `add` (its relays stay empty, as `[]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Revoked24h {
    #[serde(rename = "in")]
    pub bytes_in: u64,
    #[serde(rename = "out")]
    pub bytes_out: u64,
    pub relays: Vec<RelayTraffic>,
}

/// `DashState`.
#[derive(Debug, Clone, Serialize)]
pub struct DashState {
    #[serde(rename = "self")]
    pub self_status: Status,
    pub uplink: String,
    pub members: Vec<LsMember<MemberJson>>,
    pub account: Option<DashAccount>,
    pub locked: bool,
    pub relays: Vec<RelayState>,
    pub pending: Vec<DashPending>,
    pub events: Vec<DashEvent>,
    #[serde(rename = "downloadRelay")]
    pub download_relay: String,
    #[serde(rename = "loginCommand")]
    pub login_command: String,
    #[serde(rename = "loginCommandWindows")]
    pub login_command_windows: String,
    pub unforgotten: Vec<Unforgotten>,
    #[serde(rename = "saveError", skip_serializing_if = "String::is_empty")]
    pub save_error: String,
    pub full: bool,
    #[serde(rename = "approveQuestion")]
    pub approve_question: String,
    pub now: i64,
    #[serde(rename = "relays24h")]
    pub relays_24h: Vec<RelayTraffic>,
    #[serde(rename = "trafficSince", skip_serializing_if = "is_zero")]
    pub traffic_since: i64,
    #[serde(rename = "revoked24h", skip_serializing_if = "Option::is_none")]
    pub revoked_24h: Option<Revoked24h>,
}

fn is_zero(v: &i64) -> bool {
    *v == 0
}

/// `dashState` (`pending` is P2-G's book, already pruned).
pub fn dash_state(core: &Core, pending: Vec<DashPending>) -> DashState {
    let l = ls(core);
    let v = core.view();
    let cfg = core.home().load_config().unwrap_or_else(|_| core.config());
    let download_relay = download_relay_of(&cfg, core.channel());
    let mut revoked_24h: Option<Revoked24h> = None;
    for r in &l.revoked {
        if let Some(t) = &r.traffic_24h {
            let s = revoked_24h.get_or_insert_with(Revoked24h::default);
            s.bytes_in = s.bytes_in.saturating_add(t.bytes_in);
            s.bytes_out = s.bytes_out.saturating_add(t.bytes_out);
        }
    }
    DashState {
        self_status: base_status(core),
        uplink: l.uplink,
        members: l.members,
        account: v.account.as_ref().map(|a| DashAccount {
            login_url: a.login_url.clone(),
            sub: a.sub.clone(),
            email: account_email(core, &v),
        }),
        locked: v.locked,
        relays: core.relays().states(&cfg_relays(core)),
        pending,
        events: events(core, &v),
        login_command: login_command(core.channel(), &download_relay),
        login_command_windows: login_command_windows(core.channel(), &download_relay),
        download_relay,
        unforgotten: l.unforgotten,
        save_error: l.save_error,
        full: usize::try_from(l.records).unwrap_or(usize::MAX) >= MAX_ORDINARY,
        approve_question: APPROVE_QUESTION.to_owned(),
        now: core.now_ms(),
        relays_24h: l.relays_24h,
        traffic_since: l.traffic_since,
        revoked_24h,
    }
}

/// The relay list `relayStates` reports (the running config's, as `status` does).
fn cfg_relays(core: &Core) -> Vec<String> {
    core.config().relay_list()
}

/// The last string member `name` of a JSON object (Go's decoder keeps the last).
fn str_member(v: &Value, name: &str) -> String {
    let Value::Object(members) = v else {
        return String::new();
    };
    members
        .iter()
        .rev()
        .find(|(k, _)| k == name)
        .and_then(|(_, v)| match v {
            Value::String(s) => Some(s.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// `accountEmail`: from `login.json` (this node's own sign-in), else a member admitted via Google.
fn account_email(core: &Core, v: &View) -> String {
    let Some(acct) = &v.account else {
        return String::new();
    };
    if let Ok(Some(l)) = core.home().read_json("login.json") {
        let email = str_member(&l, "email");
        if str_member(&l, "sub") == acct.sub && !email.is_empty() {
            return email;
        }
    }
    v.sorted_members()
        .into_iter()
        .find(|m| m.via == VIA_GOOGLE && !m.email.is_empty())
        .map(|m| m.email)
        .unwrap_or_default()
}

/// `events`: the newest effective records, newest first (hostkeys, addrs and owner records left out).
pub fn events(core: &Core, v: &View) -> Vec<DashEvent> {
    let mut names: HashMap<&str, &str> = HashMap::new();
    for (k, m) in v.revoked.iter().chain(v.members.iter()) {
        names.insert(k, &m.name);
    }
    let name = |k: &str| -> String {
        if let Some(n) = names.get(k).filter(|n| !n.is_empty()) {
            return (*n).to_owned();
        }
        match b64::decode_key(k) {
            Some(pub_key) => node_id(&pub_key)[..8].to_owned(),
            None => "?".to_owned(),
        }
    };
    let records = core
        .mesh
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .set
        .records();
    let mut out = Vec::new();
    for r in &records {
        if !v.effective.contains(&r.hash) {
            continue;
        }
        let b = &r.b;
        let card_name = || {
            b.card
                .as_ref()
                .map(|c| c.c.name.clone())
                .unwrap_or_default()
        };
        let mut e = DashEvent {
            at: b.at,
            kind: String::new(),
            who: Vec::new(),
            by: name(&b.by),
            via: String::new(),
            email: String::new(),
            compromised: false,
            on: None,
        };
        match b.typ.as_str() {
            TYPE_FOUND => {
                e.kind = "found".into();
                e.who = vec![card_name()];
            }
            TYPE_ADMIT => {
                e.kind = "admit".into();
                e.who = vec![card_name()];
                e.via = b.via.clone().unwrap_or_else(|| "invite".into());
                e.email = email_of(b.email.as_deref().unwrap_or_default()).to_owned();
            }
            TYPE_REVOKE => {
                let subjects = b.subjects();
                e.kind = if subjects.len() == 1 && subjects[0] == b.by {
                    "leave".into()
                } else {
                    "revoke".into()
                };
                e.who = subjects.iter().map(|s| name(s)).collect();
                e.compromised = b.compromised == Some(true);
            }
            TYPE_NAME => {
                e.kind = "name".into();
                e.who = vec![b.name.clone()];
            }
            TYPE_ACCOUNT => {
                e.kind = "account".into();
                e.on = Some(b.login_url.is_some());
            }
            TYPE_LOCK => {
                e.kind = "lock".into();
                e.on = Some(b.on == Some(true));
            }
            _ => continue,
        }
        out.push(e);
    }
    out.sort_by_key(|e| std::cmp::Reverse(e.at));
    out.truncate(MAX_EVENTS);
    out
}
