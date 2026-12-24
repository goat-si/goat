//! `pending.json`: account joins queued on a locked mesh and the denied keys.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/daemon/pending.go` (`Pending`, `pendingFile`, `loadPending`,
//! `saveLocked`).

use goat2_pen_proto::mesh::Card;
use goat2_pen_proto::strictjson::{Fields, Value};
use zeroize::{Zeroize as _, ZeroizeOnDrop};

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

impl Drop for Pending {
    fn drop(&mut self) {
        self.zeroize_secrets();
    }
}

impl ZeroizeOnDrop for Pending {}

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
    /// Zeroizes sensitive credential fields (`assertion`, `qr_challenge`, `verify_code`).
    pub fn zeroize_secrets(&mut self) {
        self.assertion.zeroize();
        self.qr_challenge.zeroize();
        self.verify_code.zeroize();
    }

    /// Zeroizes QR challenge and verification code in place and marks the challenge used.
    pub fn clear_qr(&mut self) {
        self.qr_challenge.zeroize();
        self.verify_code.zeroize();
        self.qr_expires_at = 0;
        self.qr_used = true;
    }

    /// Replaces the QR challenge and verification code, wiping the previous buffers first.
    pub fn replace_qr(&mut self, challenge: String, verify_code: String, expires_at: i64) {
        self.qr_challenge.zeroize();
        self.verify_code.zeroize();
        self.qr_challenge = challenge;
        self.verify_code = verify_code;
        self.qr_expires_at = expires_at;
        self.qr_used = false;
    }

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
        // Populate incrementally: `Drop for Pending` wipes any already-decoded secrets on error.
        let mut out = Pending::default();
        out.id = s("id")?;
        out.fingerprint = s("fingerprint")?;
        out.name = s("name")?;
        out.node_id = s("nodeId")?;
        out.sign_pub = s("signPub")?;
        out.email = s("email")?;
        out.sub = s("sub")?;
        out.account_id = s("accountId")?;
        out.kid = s("kid")?;
        out.issuer = s("issuer")?;
        out.assertion = s("assertion")?;
        out.at = f.i64("at").map_err(e)?;
        out.card = card;
        out.request_id = s("requestId")?;
        out.qr_challenge = s("qrChallenge")?;
        out.qr_expires_at = f.i64("qrExpiresAt").map_err(e)?;
        out.qr_used = f.bool("qrUsed").map_err(e)?;
        out.verify_code = s("verifyCode")?;
        out.device_os = s("deviceOs")?;
        out.observed_remote_addr = s("observedRemoteAddr")?;
        out.host_fingerprint = s("hostFingerprint")?;
        out.mesh_id = s("meshId")?;
        out.approver_node_id = s("approverNodeId")?;
        out.acct_gen = f.u64("acctGen").map_err(e)?;
        Ok(out)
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

/// `denyMeta`: one denial's details, by signing key beside `denied`. It outlives `until`, so the next denial within a day
/// lasts longer. Neither key ever leaves the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DenyMeta {
    pub id: String,
    pub fingerprint: String,
    pub name: String,
    pub noise_pub: String,
    pub strikes: i64,
    pub last_denied_at: i64,
    pub until: i64,
}

impl DenyMeta {
    fn from_value(v: &Value) -> std::result::Result<Self, goat2_pen_proto::strictjson::Error> {
        if matches!(v, Value::Null) {
            return Ok(DenyMeta::default());
        }
        let f = Fields::of(
            v,
            &[
                "id",
                "fingerprint",
                "name",
                "noisePub",
                "strikes",
                "lastDeniedAt",
                "until",
            ],
        )?;
        Ok(DenyMeta {
            id: f.string("id")?,
            fingerprint: f.string("fingerprint")?,
            name: f.string("name")?,
            noise_pub: f.string("noisePub")?,
            strikes: f.i64("strikes")?,
            last_denied_at: f.i64("lastDeniedAt")?,
            until: f.i64("until")?,
        })
    }

    fn to_value(&self) -> Value {
        Value::Object(vec![
            ("id".into(), Value::str(&self.id)),
            ("fingerprint".into(), Value::str(&self.fingerprint)),
            ("name".into(), Value::str(&self.name)),
            ("noisePub".into(), Value::str(&self.noise_pub)),
            ("strikes".into(), Value::int(self.strikes)),
            ("lastDeniedAt".into(), Value::int(self.last_denied_at)),
            ("until".into(), Value::int(self.until)),
        ])
    }
}

/// `pendingFile` as decoded: `pending` is `None` for Go's nil slice, `denied` in read order (Go merges duplicates).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingFile {
    pub pending: Option<Vec<Pending>>,
    pub denied: Option<Vec<(String, i64)>>,
    pub deny_meta: Option<Vec<(String, DenyMeta)>>,
}

impl Drop for PendingFile {
    fn drop(&mut self) {
        self.zeroize_secrets();
    }
}

impl ZeroizeOnDrop for PendingFile {}

impl PendingFile {
    /// Zeroizes sensitive credential fields on every queued [`Pending`] entry.
    pub fn zeroize_secrets(&mut self) {
        if let Some(list) = &mut self.pending {
            for p in list {
                p.zeroize_secrets();
            }
        }
    }

    /// Go's `json.Unmarshal` into `pendingFile`.
    pub fn from_value(v: &Value) -> Result<Self> {
        let f = Fields::of(v, &["pending", "denied", "denyMeta"]).map_err(e)?;
        let mut out = PendingFile::default();
        // `Pending` implements `Drop`, so any partial list drops and wipes earlier items if a later item fails.
        out.pending = f
            .list("pending", |p| match p {
                Value::Null => Ok(Pending::default()),
                p => Pending::from_value(p)
                    .map_err(|x| goat2_pen_proto::strictjson::Error(x.to_string())),
            })
            .map_err(e)?;
        out.denied = f
            .map("denied", |d| match d {
                Value::Null => Ok(0),
                d => d.as_i64().ok_or_else(|| {
                    goat2_pen_proto::strictjson::Error("denied: not an int64".into())
                }),
            })
            .map_err(e)?;
        out.deny_meta = f.map("denyMeta", DenyMeta::from_value).map_err(e)?;
        Ok(out)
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
    /// The only thing that refuses a key: an older pen, which knows nothing of `deny_meta`, refuses the same ones.
    pub denied: Vec<(String, i64)>,
    pub deny_meta: Vec<(String, DenyMeta)>,
}

impl Drop for PendingBook {
    fn drop(&mut self) {
        self.zeroize_secrets();
    }
}

impl ZeroizeOnDrop for PendingBook {}

impl PendingBook {
    /// Zeroizes sensitive credential fields on every queued [`Pending`] entry.
    pub fn zeroize_secrets(&mut self) {
        if let Some(list) = &mut self.list {
            for p in list {
                p.zeroize_secrets();
            }
        }
    }

    /// `saveLocked`'s value.
    pub fn to_value(&self) -> Value {
        let mut m = vec![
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
        ];
        if !self.deny_meta.is_empty() {
            m.push((
                "denyMeta".into(),
                Value::map(
                    self.deny_meta
                        .iter()
                        .map(|(k, v)| (k.clone(), v.to_value()))
                        .collect(),
                ),
            ));
        }
        Value::Object(m)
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
        let mut f = self.read_pending_file()?.unwrap_or_default();
        let mut list: Option<Vec<Pending>> = None;
        for mut p in f.pending.take().unwrap_or_default() {
            if p.card
                .as_mut()
                .is_some_and(|c| c.verify(self.channel()).is_ok())
            {
                list.get_or_insert_with(Vec::new).push(p);
            } else {
                p.zeroize_secrets();
            }
        }
        let mut denied = f.denied.take().unwrap_or_default();
        denied.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        // A repeated key: the last one counts, as in Go's map.
        let mut deny_meta: Vec<(String, DenyMeta)> = Vec::new();
        for (k, m) in f.deny_meta.take().unwrap_or_default() {
            deny_meta.retain(|(x, _)| *x != k);
            deny_meta.push((k, m));
        }
        deny_meta.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        Ok(PendingBook {
            list,
            denied,
            deny_meta,
        })
    }

    /// `saveLocked`: under the state lock.
    pub fn save_pending(&self, b: &PendingBook) -> Result<()> {
        let _g = self.lock()?;
        let val = b.to_value();
        self.write_json(PENDING_FILE, &val, 0o600)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_zeroize_and_clear_qr_overwrite_backing_bytes_in_place() {
        let mut p = Pending::default();
        p.assertion = "JWT_ASSERTION_BACKING_BYTES".into();
        p.qr_challenge = "QR_CHALLENGE_BACKING_BYTES".into();
        p.verify_code = "VERIFY_CODE_BACKING".into();
        let a_len = p.assertion.len();
        let q_len = p.qr_challenge.len();
        let v_len = p.verify_code.len();
        p.clear_qr();
        assert!(p.qr_challenge.is_empty() && p.verify_code.is_empty() && p.qr_used);
        // SAFETY: `String::zeroize` writes `0u8` via volatile writes to `0..old_len` while retaining the live buffer.
        for (s, len) in [(&mut p.qr_challenge, q_len), (&mut p.verify_code, v_len)] {
            let vec = unsafe { s.as_mut_vec() };
            assert!(vec.capacity() >= len);
            for slot in &vec.spare_capacity_mut()[..len] {
                assert_eq!(unsafe { slot.assume_init_read() }, 0u8);
            }
        }
        p.zeroize_secrets();
        assert!(p.assertion.is_empty());
        let a_vec = unsafe { p.assertion.as_mut_vec() };
        assert!(a_vec.capacity() >= a_len);
        for slot in &a_vec.spare_capacity_mut()[..a_len] {
            assert_eq!(unsafe { slot.assume_init_read() }, 0u8);
        }
    }
}
