//! `offers.json`: live invites and the terminal states bound invites reached, plus cancel fences by mint id.
//!
//! A bound invite keeps its secret and expiry under `boundSecret`/`boundExpiresAt`, which a node older than bound
//! invites does not read; an entry still in the earlier form (secret under `secret`) is moved to the current form as
//! soon as the book is read, so a downgraded node never finds a secret it would use for any machine. Go writes the
//! book from a map, so its order is random; this port keeps the order it read, one of the orders Go may write.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/mesh/invites.go` (`Invite`, `inviteFile`, `LoadInvites`,
//! `commitLocked`), `invitestatus.go` (the states).

use goat2_pen_proto::mesh::bound::Subject;
use goat2_pen_proto::strictjson::{self, Fields, Value};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::dirs::Home;
use crate::error::{Result, StoreError};

/// The file name.
pub const OFFERS_FILE: &str = "offers.json";

pub const INVITE_LIVE: &str = "live";
pub const INVITE_BURNED: &str = "burned";
pub const INVITE_CANCELLED: &str = "cancelled";
pub const INVITE_EXPIRED: &str = "expired";
pub const INVITE_ABSENT: &str = "absent";

/// `Invite`: an entry of offers.json. `secret` is `None` for Go's nil.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Invite {
    pub id: String,
    pub secret: Option<Vec<u8>>,
    pub expires_at: i64,
    pub subject: Option<Subject>,
    pub mint_id: String,
    pub state: String,
    pub nonce: String,
    pub at: i64,
}

/// `inviteFile`: the entry as stored.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct InviteFile {
    pub id: String,
    pub secret: Option<Vec<u8>>,
    pub expires_at: i64,
    pub subject: Option<Subject>,
    pub mint_id: String,
    pub bound_secret: Option<Vec<u8>>,
    pub bound_expires_at: i64,
    pub state: String,
    pub nonce: String,
    pub at: i64,
}

impl std::fmt::Debug for Invite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Invite")
            .field("id", &self.id)
            .field("mint_id", &self.mint_id)
            .field("state", &self.state)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

impl Drop for Invite {
    fn drop(&mut self) {
        self.zeroize_secret();
    }
}

impl ZeroizeOnDrop for Invite {}

impl std::fmt::Debug for InviteFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InviteFile")
            .field("id", &self.id)
            .field("mint_id", &self.mint_id)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
thread_local! {
    static WIPE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn wipe_secret_buf(secret: &mut Vec<u8>) {
    secret.zeroize();
    #[cfg(test)]
    WIPE_COUNT.with(|c| c.set(c.get() + 1));
}

impl Zeroize for InviteFile {
    fn zeroize(&mut self) {
        if let Some(secret) = &mut self.secret {
            wipe_secret_buf(secret);
        }
        self.secret = None;
        if let Some(bound_secret) = &mut self.bound_secret {
            wipe_secret_buf(bound_secret);
        }
        self.bound_secret = None;
    }
}

impl Drop for InviteFile {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl ZeroizeOnDrop for InviteFile {}

const NAMES: &[&str] = &[
    "id",
    "secret",
    "expiresAt",
    "subject",
    "mintId",
    "boundSecret",
    "boundExpiresAt",
    "state",
    "nonce",
    "at",
];

fn bytes_nonempty(b: &Option<Vec<u8>>) -> Option<&[u8]> {
    b.as_deref().filter(|b| !b.is_empty())
}

impl InviteFile {
    /// Go's `json.Unmarshal` into `inviteFile` (the subject strictly, as `Subject.UnmarshalJSON` does).
    pub fn from_value(v: &Value) -> Result<Self> {
        let e = |x| StoreError::json(OFFERS_FILE, x);
        let f = Fields::of(v, NAMES).map_err(e)?;
        let mut subject = None;
        for s in f.each("subject") {
            subject = match s {
                Value::Null => None,
                s => Some(Subject::from_value(s).map_err(|x| StoreError::json(OFFERS_FILE, x))?),
            };
        }
        // Populate incrementally so `Drop` wipes any secret already decoded if a later field fails.
        let mut out = InviteFile::default();
        out.id = f.string("id").map_err(e)?;
        out.secret = f
            .bytes_zeroizing("secret")
            .map_err(e)?
            .map(|mut z| std::mem::take(&mut *z));
        out.expires_at = f.i64("expiresAt").map_err(e)?;
        out.subject = subject;
        out.mint_id = f.string("mintId").map_err(e)?;
        out.bound_secret = f
            .bytes_zeroizing("boundSecret")
            .map_err(e)?
            .map(|mut z| std::mem::take(&mut *z));
        out.bound_expires_at = f.i64("boundExpiresAt").map_err(e)?;
        out.state = f.string("state").map_err(e)?;
        out.nonce = f.string("nonce").map_err(e)?;
        out.at = f.i64("at").map_err(e)?;
        Ok(out)
    }

    /// The entry's JSON; every member is `omitempty`.
    pub fn to_value(&self) -> Value {
        let mut m = Vec::new();
        let s = |m: &mut Vec<(String, Value)>, k: &str, v: &str| {
            if !v.is_empty() {
                m.push((k.into(), Value::str(v)));
            }
        };
        let n = |m: &mut Vec<(String, Value)>, k: &str, v: i64| {
            if v != 0 {
                m.push((k.into(), Value::int(v)));
            }
        };
        s(&mut m, "id", &self.id);
        if let Some(b) = bytes_nonempty(&self.secret) {
            m.push(("secret".into(), Value::bytes(Some(b))));
        }
        n(&mut m, "expiresAt", self.expires_at);
        if let Some(sub) = &self.subject {
            m.push(("subject".into(), sub.to_value()));
        }
        s(&mut m, "mintId", &self.mint_id);
        if let Some(b) = bytes_nonempty(&self.bound_secret) {
            m.push(("boundSecret".into(), Value::bytes(Some(b))));
        }
        n(&mut m, "boundExpiresAt", self.bound_expires_at);
        s(&mut m, "state", &self.state);
        s(&mut m, "nonce", &self.nonce);
        n(&mut m, "at", self.at);
        Value::Object(m)
    }

    /// `earlierForm`: a bound entry written before its secret moved to boundSecret.
    pub fn earlier_form(&self) -> bool {
        self.subject.is_some()
            && self.bound_secret.is_none()
            && self.bound_expires_at == 0
            && (self.secret.is_some() || self.expires_at != 0)
    }

    /// `inviteFile.invite`.
    pub fn invite(&self) -> Invite {
        let bound = self.subject.is_some() && !self.earlier_form();
        Invite {
            id: self.id.clone(),
            secret: if bound {
                self.bound_secret.clone()
            } else {
                self.secret.clone()
            },
            expires_at: if bound {
                self.bound_expires_at
            } else {
                self.expires_at
            },
            subject: self.subject.clone(),
            mint_id: self.mint_id.clone(),
            state: self.state.clone(),
            nonce: self.nonce.clone(),
            at: self.at,
        }
    }
}

impl Invite {
    /// Zeroizes the invite's secret bytes in place and clears `self.secret`.
    pub fn zeroize_secret(&mut self) {
        if let Some(secret) = &mut self.secret {
            wipe_secret_buf(secret);
        }
        self.secret = None;
    }

    /// `Invite.MarshalJSON`: a bound invite's secret and expiry go under boundSecret and boundExpiresAt.
    pub fn file(&self) -> InviteFile {
        let bound = self.subject.is_some();
        InviteFile {
            id: self.id.clone(),
            secret: if bound { None } else { self.secret.clone() },
            expires_at: if bound { 0 } else { self.expires_at },
            subject: self.subject.clone(),
            mint_id: self.mint_id.clone(),
            bound_secret: if bound { self.secret.clone() } else { None },
            bound_expires_at: if bound { self.expires_at } else { 0 },
            state: self.state.clone(),
            nonce: self.nonce.clone(),
            at: self.at,
        }
    }

    fn expired(&self, now_ms: i64) -> bool {
        self.state.is_empty() && self.expires_at <= now_ms
    }
}

/// The invite book as `LoadInvites` leaves it: entries by id, fences by mint id, each in the order read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Offers {
    pub by_id: Vec<Invite>,
    pub fences: Vec<Invite>,
    /// The file still holds a bound entry in the earlier form; every save retries until one succeeds.
    pub rewrite: bool,
}

impl Drop for Offers {
    fn drop(&mut self) {
        self.zeroize_secrets();
    }
}

impl ZeroizeOnDrop for Offers {}

impl Offers {
    /// Zeroizes every invite secret held in `by_id` and `fences`.
    pub fn zeroize_secrets(&mut self) {
        for x in &mut self.by_id {
            x.zeroize_secret();
        }
        for x in &mut self.fences {
            x.zeroize_secret();
        }
    }

    /// `LoadInvites`'s decode of the file's value.
    pub fn from_value(v: &Value) -> Result<Self> {
        let mut o = Offers::default();
        let items = match v {
            Value::Null => return Ok(o),
            Value::Array(items) => items,
            _ => {
                return Err(StoreError::json(
                    OFFERS_FILE,
                    "cannot unmarshal into []inviteFile",
                ));
            }
        };
        for it in items {
            let f = match it {
                Value::Null => InviteFile::default(),
                it => InviteFile::from_value(it)?,
            };
            o.rewrite = o.rewrite || f.earlier_form();
            let mut x = f.invite();
            if !x.id.is_empty() {
                match o.by_id.iter_mut().find(|e| e.id == x.id) {
                    Some(slot) => {
                        slot.zeroize_secret();
                        *slot = x;
                    }
                    None => o.by_id.push(x),
                }
            } else if !x.mint_id.is_empty() && x.state == INVITE_CANCELLED {
                match o.fences.iter_mut().find(|e| e.mint_id == x.mint_id) {
                    Some(slot) => {
                        slot.zeroize_secret();
                        *slot = x;
                    }
                    None => o.fences.push(x),
                }
            } else {
                x.zeroize_secret();
            }
        }
        Ok(o)
    }

    /// `commitLocked`'s settling at `now_ms`: an expired ordinary invite is dropped, an expired bound one becomes an
    /// expired entry; then the list Go writes (entries, then fences). Settled secrets are zeroized in place before
    /// removal or replacement.
    pub fn settle(&mut self, now_ms: i64) {
        self.by_id.retain_mut(|x| {
            if x.expired(now_ms) && x.subject.is_none() {
                x.zeroize_secret();
                false
            } else {
                true
            }
        });
        for x in &mut self.by_id {
            if x.expired(now_ms) {
                x.zeroize_secret();
                *x = Invite {
                    id: x.id.clone(),
                    secret: None,
                    expires_at: 0,
                    subject: x.subject.clone(),
                    mint_id: x.mint_id.clone(),
                    state: INVITE_EXPIRED.into(),
                    nonce: String::new(),
                    at: x.expires_at,
                };
            }
        }
    }

    /// The file's JSON: `[]Invite` through `Invite.MarshalJSON` (never null).
    pub fn to_value(&self) -> Value {
        Value::Array(
            self.by_id
                .iter()
                .chain(&self.fences)
                .map(|x| x.file().to_value())
                .collect(),
        )
    }
}

impl Home {
    /// `LoadInvites`: reads the book and moves an earlier-form bound entry to the current form at once (a failed write
    /// keeps `rewrite` set for the next save). Run the D7a home check before this: it may write.
    pub fn load_offers(&self) -> Result<Offers> {
        let mut o = match self.read_json(OFFERS_FILE)? {
            None => return Ok(Offers::default()),
            Some(v) => Offers::from_value(&v)?,
        };
        if o.rewrite {
            let mut moved = o.clone();
            if self.save_offers(&mut moved, 0).is_ok() {
                o = moved;
            }
        }
        Ok(o)
    }

    /// `commitLocked` for the book as it is: settles at `now_ms` and writes offers.json under the state lock.
    pub fn save_offers(&self, o: &mut Offers, now_ms: i64) -> Result<()> {
        let mut next = o.clone();
        next.settle(now_ms);
        {
            let _g = self.lock()?;
            let val = next.to_value();
            self.write_json(OFFERS_FILE, &val, 0o600)?;
        }
        next.rewrite = false;
        *o = next;
        Ok(())
    }
}

/// Bytes of the offers file as Go would read them, for tests and probes that compare entries as a set.
pub fn decode_offers(b: &[u8]) -> Result<Offers> {
    let v = strictjson::parse(b).map_err(|e| StoreError::json(OFFERS_FILE, e))?;
    Offers::from_value(&v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take_wipe_count() -> usize {
        WIPE_COUNT.with(|c| c.replace(0))
    }

    #[test]
    fn invite_wipe_helper_overwrites_backing_bytes_and_runs_on_settle_and_drop() {
        let _ = take_wipe_count();
        let mut inv = Invite::default();
        inv.id = "backing".into();
        inv.secret = Some(vec![0xA5u8; 32]);
        let buf = inv.secret.as_mut().expect("secret present");
        let len = buf.len();
        wipe_secret_buf(buf);
        assert_eq!(take_wipe_count(), 1);
        assert!(buf.is_empty());
        assert!(buf.capacity() >= len);
        // SAFETY: `wipe_secret_buf` calls `Vec<u8>::zeroize`, which writes `0u8` via volatile writes
        // to `0..len` before clearing len while retaining the live heap allocation.
        for slot in &buf.spare_capacity_mut()[..len] {
            assert_eq!(unsafe { slot.assume_init_read() }, 0u8);
        }
        inv.secret = None;
        drop(inv);

        // Standalone Invite drop invokes the production wipe helper.
        let _ = take_wipe_count();
        let mut standalone = Invite::default();
        standalone.id = "solo".into();
        standalone.secret = Some(vec![0x3Cu8; 32]);
        drop(standalone);
        assert_eq!(take_wipe_count(), 1, "Drop for Invite must wipe its secret");

        // Offers::settle invokes the production wipe helper for both expired ordinary and bound entries,
        // and Offers::drop wipes the remaining live entry.
        let _ = take_wipe_count();
        let mut exp_plain = Invite::default();
        exp_plain.id = "ep".into();
        exp_plain.secret = Some(vec![0x11; 32]);
        exp_plain.expires_at = 100;
        let mut exp_bound = Invite::default();
        exp_bound.id = "eb".into();
        exp_bound.secret = Some(vec![0x22; 32]);
        exp_bound.expires_at = 100;
        exp_bound.subject = Some(Subject {
            sign_pub: "s".into(),
            noise_pub: "n".into(),
            name: "p".into(),
        });
        exp_bound.mint_id = "m".into();
        let mut live = Invite::default();
        live.id = "live".into();
        live.secret = Some(vec![0x33; 32]);
        live.expires_at = 500;
        let mut offers = Offers {
            by_id: vec![exp_plain, exp_bound, live],
            fences: Vec::new(),
            rewrite: false,
        };
        offers.settle(200);
        assert_eq!(
            take_wipe_count(),
            2,
            "settle must wipe both expired ordinary and bound secrets"
        );
        drop(offers);
        assert_eq!(
            take_wipe_count(),
            1,
            "dropping Offers must wipe remaining live secret"
        );
    }
}
