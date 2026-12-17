//! `pending.json`: account joins queued on a locked mesh and keys denied for 24 hours.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/daemon/pending.go` (`Pending`, `pendingFile`, `loadPending`,
//! `saveLocked`).

use goat2_pen_proto::mesh::Card;
use goat2_pen_proto::strictjson::{Fields, Value};

use crate::dirs::Home;
use crate::error::{Result, StoreError};

/// The file name.
pub const PENDING_FILE: &str = "pending.json";

/// `Pending`: a queued account join.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Pending {
    pub id: String,
    pub fingerprint: String,
    pub name: String,
    pub node_id: String,
    pub sign_pub: String,
    pub email: String,
    pub sub: String,
    pub account_id: String,
    pub kid: String,
    pub issuer: String,
    pub assertion: String,
    pub at: i64,
    pub card: Option<Card>,
    pub request_id: String,
    pub qr_challenge: String,
    pub qr_expires_at: i64,
    pub qr_used: bool,
    pub verify_code: String,
    pub device_os: String,
    pub observed_remote_addr: String,
    pub host_fingerprint: String,
    pub mesh_id: String,
    pub approver_node_id: String,
    pub acct_gen: u64,
}

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pending")
            .field("id", &self.id)
            .field("node_id", &self.node_id)
            .finish_non_exhaustive()
    }
}

const NAMES: &[&str] = &[
    "id",
    "fingerprint",
    "name",
    "nodeId",
    "signPub",
    "email",
    "sub",
    "accountId",
    "kid",
    "issuer",
    "assertion",
    "at",
    "card",
    "requestId",
    "qrChallenge",
    "qrExpiresAt",
    "qrUsed",
    "verifyCode",
    "deviceOs",
    "observedRemoteAddr",
    "hostFingerprint",
    "meshId",
    "approverNodeId",
    "acctGen",
];

fn e(x: impl std::fmt::Display) -> StoreError {
    StoreError::json(PENDING_FILE, x)
}

impl Pending {
    /// Go's `json.Unmarshal` into `Pending`.
    pub fn from_value(v: &Value) -> Result<Self> {
        let f = Fields::of(v, NAMES).map_err(e)?;
        let mut card = None;
        for c in f.each("card") {
            card = match c {
                Value::Null => None,
                c => Some(Card::from_value(c).map_err(e)?),
            };
        }
        let s = |n| f.string(n).map_err(e);
        Ok(Pending {
            id: s("id")?,
            fingerprint: s("fingerprint")?,
            name: s("name")?,
            node_id: s("nodeId")?,
            sign_pub: s("signPub")?,
            email: s("email")?,
            sub: s("sub")?,
            account_id: s("accountId")?,
            kid: s("kid")?,
            issuer: s("issuer")?,
            assertion: s("assertion")?,
            at: f.i64("at").map_err(e)?,
            card,
            request_id: s("requestId")?,
            qr_challenge: s("qrChallenge")?,
            qr_expires_at: f.i64("qrExpiresAt").map_err(e)?,
            qr_used: f.bool("qrUsed").map_err(e)?,
            verify_code: s("verifyCode")?,
            device_os: s("deviceOs")?,
            observed_remote_addr: s("observedRemoteAddr")?,
            host_fingerprint: s("hostFingerprint")?,
            mesh_id: s("meshId")?,
            approver_node_id: s("approverNodeId")?,
            acct_gen: f.u64("acctGen").map_err(e)?,
        })
    }

    /// `Pending`'s JSON in Go's field order.
    pub fn to_value(&self) -> Value {
        let mut m: Vec<(String, Value)> = Vec::new();
        let req =
            |m: &mut Vec<(String, Value)>, k: &str, v: &str| m.push((k.into(), Value::str(v)));
        let opt = |m: &mut Vec<(String, Value)>, k: &str, v: &str| {
            if !v.is_empty() {
                m.push((k.into(), Value::str(v)));
            }
        };
        req(&mut m, "id", &self.id);
        req(&mut m, "fingerprint", &self.fingerprint);
        req(&mut m, "name", &self.name);
        req(&mut m, "nodeId", &self.node_id);
        req(&mut m, "signPub", &self.sign_pub);
        req(&mut m, "email", &self.email);
        req(&mut m, "sub", &self.sub);
        opt(&mut m, "accountId", &self.account_id);
        opt(&mut m, "kid", &self.kid);
        opt(&mut m, "issuer", &self.issuer);
        req(&mut m, "assertion", &self.assertion);
        m.push(("at".into(), Value::int(self.at)));
        m.push((
            "card".into(),
            self.card.as_ref().map_or(Value::Null, Card::to_value),
        ));
        opt(&mut m, "requestId", &self.request_id);
        opt(&mut m, "qrChallenge", &self.qr_challenge);
        if self.qr_expires_at != 0 {
            m.push(("qrExpiresAt".into(), Value::int(self.qr_expires_at)));
        }
        if self.qr_used {
            m.push(("qrUsed".into(), Value::Bool(true)));
        }
        opt(&mut m, "verifyCode", &self.verify_code);
        opt(&mut m, "deviceOs", &self.device_os);
        opt(&mut m, "observedRemoteAddr", &self.observed_remote_addr);
        opt(&mut m, "hostFingerprint", &self.host_fingerprint);
        opt(&mut m, "meshId", &self.mesh_id);
        opt(&mut m, "approverNodeId", &self.approver_node_id);
        if self.acct_gen != 0 {
            m.push(("acctGen".into(), Value::int(self.acct_gen)));
        }
        Value::Object(m)
    }
}

/// `pendingFile` as decoded: `pending` is `None` for Go's nil slice, `denied` in read order (Go merges duplicates).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingFile {
    pub pending: Option<Vec<Pending>>,
    pub denied: Option<Vec<(String, i64)>>,
}

impl PendingFile {
    /// Go's `json.Unmarshal` into `pendingFile`.
    pub fn from_value(v: &Value) -> Result<Self> {
        let f = Fields::of(v, &["pending", "denied"]).map_err(e)?;
        let pending = f
            .list("pending", |p| match p {
                Value::Null => Ok(Pending::default()),
                p => Pending::from_value(p)
                    .map_err(|x| goat2_pen_proto::strictjson::Error(x.to_string())),
            })
            .map_err(e)?;
        let denied = f
            .map("denied", |d| match d {
                Value::Null => Ok(0),
                d => d.as_i64().ok_or_else(|| {
                    goat2_pen_proto::strictjson::Error("denied: not an int64".into())
                }),
            })
            .map_err(e)?;
        Ok(PendingFile { pending, denied })
    }

    /// D7a's predicate: the file holds a queued request or a denied key (before any filtering or expiry).
    pub fn holds_any(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| !p.is_empty())
            || self.denied.as_ref().is_some_and(|d| !d.is_empty())
    }
}

/// The book as `loadPending` leaves it: requests whose card verifies, and the denied keys (sorted, as Go writes them).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingBook {
    /// `None` for Go's nil list (no request kept): written as `null`.
    pub list: Option<Vec<Pending>>,
    pub denied: Vec<(String, i64)>,
}

impl PendingBook {
    /// `saveLocked`'s value.
    pub fn to_value(&self) -> Value {
        Value::Object(vec![
            (
                "pending".into(),
                self.list.as_ref().map_or(Value::Null, |l| {
                    Value::Array(l.iter().map(Pending::to_value).collect())
                }),
            ),
            (
                "denied".into(),
                Value::map(
                    self.denied
                        .iter()
                        .map(|(k, v)| (k.clone(), Value::int(v)))
                        .collect(),
                ),
            ),
        ])
    }
}

impl Home {
    /// The raw file (for the D7a check), `None` when absent.
    pub fn read_pending_file(&self) -> Result<Option<PendingFile>> {
        self.read_json(PENDING_FILE)?
            .map(|v| PendingFile::from_value(&v))
            .transpose()
    }

    /// `loadPending`: keeps the requests whose card verifies.
    pub fn load_pending(&self) -> Result<PendingBook> {
        let f = self.read_pending_file()?.unwrap_or_default();
        let mut list: Option<Vec<Pending>> = None;
        for mut p in f.pending.unwrap_or_default() {
            if p.card
                .as_mut()
                .is_some_and(|c| c.verify(self.channel()).is_ok())
            {
                list.get_or_insert_with(Vec::new).push(p);
            }
        }
        let mut denied = f.denied.unwrap_or_default();
        denied.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        Ok(PendingBook { list, denied })
    }

    /// `saveLocked`: under the state lock.
    pub fn save_pending(&self, b: &PendingBook) -> Result<()> {
        let _g = self.lock()?;
        self.write_json(PENDING_FILE, &b.to_value(), 0o600)
    }
}
