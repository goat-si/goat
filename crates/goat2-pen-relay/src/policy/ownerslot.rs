//! The owner lineage registry: one canonical owner lineage per account, leases that expire, and tombstones that keep
//! each account's highest generation after a release or an expiry (bounded, oldest first out), so a stale generation
//! never reclaims a slot. The policy's claim, transfer and force release kick the sockets of a superseded lineage
//! (`4409`); `POST /owner-slot/claim`, `POST /owner-slot/transfer` and `GET /owner-slot` serve them.
//!
//! Ports: `pen/internal/relayserver/ownerslot.go`.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use bytes::Bytes;
use goat2_pen_proto::strictjson::Value;
use hyper::body::Body as HttpBody;
use hyper::{Method, Request, Response};

use super::core::Policy;
use super::gojson::{self, Raw};
use super::gostr::trim;
use super::gotime::GoTime;
use super::http::{ReadError, Reply, query_get, read_capped};
use super::revocation::CODE_OWNER_CONFLICT;
use super::sockets::SocketKicks;
use crate::service::Body;

/// `MaxOwnerSlotTTL`.
pub const MAX_OWNER_SLOT_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// `MaxOwnerSlotBodyBytes`.
pub const MAX_OWNER_SLOT_BODY_BYTES: usize = 8 << 10;

/// Go's owner slot errors, with their messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerSlotError {
    /// `ErrInvalidOwnerClaim`.
    InvalidClaim,
    /// `ErrOwnerSlotConflict`.
    Conflict,
    /// `ErrStaleOwnerGeneration`.
    StaleGeneration,
    /// `ErrOwnerSlotNotFound`.
    NotFound,
    /// `ErrOwnerSlotsFull`.
    Full,
}

impl fmt::Display for OwnerSlotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            OwnerSlotError::InvalidClaim => "relayserver: invalid owner lineage claim",
            OwnerSlotError::Conflict => "relayserver: owner lineage slot conflict",
            OwnerSlotError::StaleGeneration => "relayserver: stale owner lineage generation",
            OwnerSlotError::NotFound => "relayserver: owner lineage slot not found",
            OwnerSlotError::Full => "relayserver: owner slot registry at capacity",
        })
    }
}

impl std::error::Error for OwnerSlotError {}

/// A claim on, refresh of, or transfer to an account's owner slot (`OwnerLineageClaim`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnerLineageClaim {
    pub account_id: String,
    pub lineage_id: String,
    pub owner_node_id: String,
    pub generation: u64,
    pub updated_at: GoTime,
    pub expires_at: GoTime,
}

const CLAIM_FIELDS: &[&str] = &[
    "accountId",
    "lineageId",
    "ownerNodeId",
    "generation",
    "updatedAt",
    "expiresAt",
];

impl OwnerLineageClaim {
    fn apply(&mut self, raw: Raw<'_>) -> gojson::Decoded<()> {
        gojson::decode_struct(raw, CLAIM_FIELDS, false, self, |c, i, v| match i {
            0 => gojson::set_string(&mut c.account_id, v),
            1 => gojson::set_string(&mut c.lineage_id, v),
            2 => gojson::set_string(&mut c.owner_node_id, v),
            3 => gojson::set_u64(&mut c.generation, v),
            4 => gojson::set_time(&mut c.updated_at, v),
            _ => gojson::set_time(&mut c.expires_at, v),
        })
    }

    /// `json.Unmarshal` into a claim.
    pub fn decode(b: &[u8]) -> gojson::Decoded<OwnerLineageClaim> {
        let mut c = OwnerLineageClaim::default();
        c.apply(Raw::document(b)?)?;
        Ok(c)
    }
}

/// The canonical owner lineage of an account (`OwnerSlotState`). A zero `expires_at` never expires.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnerSlotState {
    pub account_id: String,
    pub lineage_id: String,
    pub owner_node_id: String,
    pub generation: u64,
    pub updated_at: GoTime,
    pub expires_at: GoTime,
}

impl OwnerSlotState {
    fn expired(&self, now: GoTime) -> bool {
        !self.expires_at.is_zero() && !now.before(self.expires_at)
    }

    /// `json.Marshal(st)`; `None` where Go fails.
    pub fn to_json(&self) -> Option<Value> {
        let mut m = vec![
            ("accountId".into(), Value::str(self.account_id.as_str())),
            ("lineageId".into(), Value::str(self.lineage_id.as_str())),
        ];
        if !self.owner_node_id.is_empty() {
            m.push((
                "ownerNodeId".into(),
                Value::str(self.owner_node_id.as_str()),
            ));
        }
        m.push(("generation".into(), Value::int(self.generation)));
        m.push(("updatedAt".into(), gojson::time(self.updated_at)?));
        m.push(("expiresAt".into(), gojson::time(self.expires_at)?));
        Some(Value::Object(m))
    }
}

/// `normalizeOwnerClaim`: trimmed ids, a lineage and a generation required, `updated_at` defaulting to `now`, an
/// expiry clamped to 30 days ahead that must still be ahead.
pub fn normalize_owner_claim(
    c: &OwnerLineageClaim,
    now: GoTime,
) -> Result<OwnerSlotState, OwnerSlotError> {
    let account_id = trim(&c.account_id).to_owned();
    let lineage_id = trim(&c.lineage_id).to_owned();
    if account_id.is_empty() || lineage_id.is_empty() || c.generation == 0 {
        return Err(OwnerSlotError::InvalidClaim);
    }
    let mut expires_at = GoTime::ZERO;
    if !c.expires_at.is_zero() {
        expires_at = c.expires_at;
        let max = now.add_duration(MAX_OWNER_SLOT_TTL);
        if expires_at.after(max) {
            expires_at = max;
        }
        if !expires_at.after(now) {
            return Err(OwnerSlotError::InvalidClaim);
        }
    }
    Ok(OwnerSlotState {
        account_id,
        lineage_id,
        owner_node_id: trim(&c.owner_node_id).to_owned(),
        generation: c.generation,
        updated_at: if c.updated_at.is_zero() {
            now
        } else {
            c.updated_at
        },
        expires_at,
    })
}

struct Tombstone {
    max_gen: u64,
    order: u64,
}

#[derive(Default)]
struct Registry {
    slots: HashMap<String, OwnerSlotState>,
    tombs: HashMap<String, Tombstone>,
    tomb_order: BTreeMap<u64, String>,
    next_order: u64,
}

impl Registry {
    fn delete_tombstone(&mut self, account: &str) {
        if let Some(t) = self.tombs.remove(account) {
            self.tomb_order.remove(&t.order);
        }
    }

    fn record_tombstone(&mut self, account: &str, gen_: u64, max: usize) {
        if account.is_empty() || gen_ == 0 {
            return;
        }
        self.next_order += 1;
        let order = self.next_order;
        if let Some(t) = self.tombs.get_mut(account) {
            t.max_gen = t.max_gen.max(gen_);
            self.tomb_order.remove(&t.order);
            t.order = order;
            self.tomb_order.insert(order, account.to_owned());
            return;
        }
        while self.tombs.len() >= max {
            let Some((_, oldest)) = self.tomb_order.pop_first() else {
                break;
            };
            self.tombs.remove(&oldest);
        }
        self.tombs.insert(
            account.to_owned(),
            Tombstone {
                max_gen: gen_,
                order,
            },
        );
        self.tomb_order.insert(order, account.to_owned());
    }

    fn retire(&mut self, account: &str, max: usize) {
        if let Some(st) = self.slots.remove(account) {
            self.record_tombstone(account, st.generation, max);
        }
    }

    /// The live slot of `account`; an expired one is retired.
    fn live(&mut self, account: &str, now: GoTime, max: usize) -> Option<OwnerSlotState> {
        let st = self.slots.get(account)?;
        if st.expired(now) {
            self.retire(account, max);
            return None;
        }
        Some(st.clone())
    }

    fn prune(&mut self, now: GoTime, max: usize) -> usize {
        // Go walks its map in random order; sorted ids make the tombstone order deterministic.
        let mut expired: Vec<String> = self
            .slots
            .iter()
            .filter(|(_, st)| st.expired(now))
            .map(|(k, _)| k.clone())
            .collect();
        expired.sort();
        for k in &expired {
            self.retire(k, max);
        }
        expired.len()
    }
}

/// The one-slot owner lineage registry (`OwnerSlotRegistry`), bounded to `max_slots` live accounts and as many
/// tombstones.
pub struct OwnerSlotRegistry {
    max_slots: usize,
    inner: Mutex<Registry>,
}

impl OwnerSlotRegistry {
    /// `NewOwnerSlotRegistry` (zero means the default).
    pub fn new(max_slots: usize) -> Self {
        OwnerSlotRegistry {
            max_slots: crate::contract::or_default(max_slots, super::DEFAULT_MAX_OWNER_SLOTS),
            inner: Mutex::new(Registry::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Registry> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `Prune`.
    pub fn prune(&self, now: GoTime) -> usize {
        self.lock().prune(now, self.max_slots)
    }

    /// `Len`.
    pub fn len(&self) -> usize {
        self.lock().slots.len()
    }

    /// Tombstones kept.
    pub fn tombstones(&self) -> usize {
        self.lock().tombs.len()
    }

    /// `Get`.
    pub fn get(&self, account_id: &str, now: GoTime) -> Option<OwnerSlotState> {
        let account = trim(account_id);
        if account.is_empty() {
            return None;
        }
        self.lock().live(account, now, self.max_slots)
    }

    /// `Claim`: take an empty or expired slot, refresh one's own lineage at the same or a later generation (an
    /// empty owner node keeps the current one), and refuse another lineage (with the current slot) or a generation at
    /// or below the account's tombstone.
    pub fn claim(
        &self,
        claim: &OwnerLineageClaim,
        now: GoTime,
    ) -> Result<OwnerSlotState, (OwnerSlotError, OwnerSlotState)> {
        let mut next =
            normalize_owner_claim(claim, now).map_err(|e| (e, OwnerSlotState::default()))?;
        let max = self.max_slots;
        let mut r = self.lock();
        if let Some(cur) = r.live(&next.account_id, now, max) {
            if cur.lineage_id != next.lineage_id {
                return Err((OwnerSlotError::Conflict, cur));
            }
            if next.generation < cur.generation {
                return Err((OwnerSlotError::StaleGeneration, cur));
            }
            if next.owner_node_id.is_empty() {
                next.owner_node_id = cur.owner_node_id;
            }
            r.slots.insert(next.account_id.clone(), next.clone());
            return Ok(next);
        }
        if let Some(t) = r.tombs.get(&next.account_id)
            && next.generation <= t.max_gen
        {
            let st = OwnerSlotState {
                account_id: next.account_id.clone(),
                generation: t.max_gen,
                ..OwnerSlotState::default()
            };
            return Err((OwnerSlotError::StaleGeneration, st));
        }
        if r.slots.len() >= max {
            r.prune(now, max);
            if r.slots.len() >= max {
                return Err((OwnerSlotError::Full, OwnerSlotState::default()));
            }
        }
        r.slots.insert(next.account_id.clone(), next.clone());
        r.delete_tombstone(&next.account_id);
        Ok(next)
    }

    /// `Transfer`: hand the slot from `from_lineage` to `next` at a later generation.
    pub fn transfer(
        &self,
        account_id: &str,
        from_lineage: &str,
        next: &OwnerLineageClaim,
        now: GoTime,
    ) -> Result<OwnerSlotState, (OwnerSlotError, OwnerSlotState)> {
        let none = OwnerSlotState::default;
        let account = trim(account_id);
        let from = trim(from_lineage);
        if account.is_empty() || from.is_empty() {
            return Err((OwnerSlotError::InvalidClaim, none()));
        }
        let mut next = next.clone();
        if trim(&next.account_id).is_empty() {
            next.account_id = account.to_owned();
        } else if trim(&next.account_id) != account {
            return Err((OwnerSlotError::InvalidClaim, none()));
        }
        let norm = normalize_owner_claim(&next, now).map_err(|e| (e, none()))?;
        let max = self.max_slots;
        let mut r = self.lock();
        let Some(cur) = r.live(account, now, max) else {
            return Err((OwnerSlotError::NotFound, none()));
        };
        if cur.lineage_id != from {
            return Err((OwnerSlotError::Conflict, cur));
        }
        if norm.generation <= cur.generation {
            return Err((OwnerSlotError::StaleGeneration, cur));
        }
        r.slots.insert(account.to_owned(), norm.clone());
        r.delete_tombstone(account);
        Ok(norm)
    }

    /// `Release`: give the slot up, only by its own lineage.
    pub fn release(
        &self,
        account_id: &str,
        lineage_id: &str,
        now: GoTime,
    ) -> Result<(), OwnerSlotError> {
        let (account, lineage) = (trim(account_id), trim(lineage_id));
        if account.is_empty() || lineage.is_empty() {
            return Err(OwnerSlotError::InvalidClaim);
        }
        let max = self.max_slots;
        let mut r = self.lock();
        let cur = r.live(account, now, max).ok_or(OwnerSlotError::NotFound)?;
        if cur.lineage_id != lineage {
            return Err(OwnerSlotError::Conflict);
        }
        r.retire(account, max);
        Ok(())
    }

    /// `forceReleaseAt`: clear the slot whatever its lineage, keeping its generation as a tombstone.
    pub fn force_release(&self, account_id: &str) -> bool {
        let account = trim(account_id);
        if account.is_empty() {
            return false;
        }
        let max = self.max_slots;
        let mut r = self.lock();
        let had = r.slots.contains_key(account);
        r.retire(account, max);
        had
    }

    /// `VerifyConnection`: a live slot of `account_id` held by another lineage is a conflict.
    pub fn verify_connection(
        &self,
        account_id: &str,
        lineage_id: &str,
        now: GoTime,
    ) -> Result<(), OwnerSlotError> {
        let (account, lineage) = (trim(account_id), trim(lineage_id));
        if account.is_empty() || lineage.is_empty() {
            return Ok(());
        }
        match self.lock().live(account, now, self.max_slots) {
            Some(cur) if cur.lineage_id != lineage => Err(OwnerSlotError::Conflict),
            _ => Ok(()),
        }
    }
}

fn slot_error(err: OwnerSlotError, current: &OwnerSlotState) -> Response<Body> {
    let status = match err {
        OwnerSlotError::Conflict | OwnerSlotError::StaleGeneration => 409,
        OwnerSlotError::NotFound => 404,
        OwnerSlotError::Full => 429,
        OwnerSlotError::InvalidClaim => 400,
    };
    let mut m = Vec::new();
    if !current.account_id.is_empty() {
        match current.to_json() {
            Some(v) => m.push(("current".into(), v)),
            None => return Reply::new().json(status, None),
        }
    }
    m.push(("error".into(), Value::str(err.to_string())));
    m.push(("ok".into(), Value::Bool(false)));
    Reply::new().json(status, Some(gojson::encode_line(&Value::Object(m))))
}

fn slot_ok(slot: &OwnerSlotState, kicked: Option<usize>) -> Response<Body> {
    let body = slot.to_json().map(|s| {
        let mut m = Vec::new();
        if let Some(k) = kicked {
            m.push(("kicked".into(), Value::int(k)));
        }
        m.push(("ok".into(), Value::Bool(true)));
        m.push(("slot".into(), s));
        gojson::encode_line(&Value::Object(m))
    });
    Reply::new().json(200, body)
}

impl Policy {
    /// `OwnerSlot`.
    pub fn owner_slot(&self, account_id: &str) -> Option<OwnerSlotState> {
        self.owner_slots.get(account_id, self.now())
    }

    fn kick_other_lineages(&self, account: &str, lineage: &str, kicks: &dyn SocketKicks) -> usize {
        kicks.kick_sockets(CODE_OWNER_CONFLICT, &|k| {
            k.owner_account_id == account
                && !k.owner_lineage_id.is_empty()
                && k.owner_lineage_id != lineage
        })
    }

    /// `ClaimOwnerSlot`: claim, then end the sockets of any other lineage of the account.
    pub fn claim_owner_slot(
        &self,
        claim: &OwnerLineageClaim,
        kicks: &dyn SocketKicks,
    ) -> Result<OwnerSlotState, (OwnerSlotError, OwnerSlotState)> {
        let st = self.owner_slots.claim(claim, self.now())?;
        self.kick_other_lineages(&st.account_id, &st.lineage_id, kicks);
        Ok(st)
    }

    /// `TransferOwnerSlot`: transfer, then end the sockets of every other lineage; with how many ended.
    pub fn transfer_owner_slot(
        &self,
        account_id: &str,
        from_lineage: &str,
        next: &OwnerLineageClaim,
        kicks: &dyn SocketKicks,
    ) -> Result<(OwnerSlotState, usize), (OwnerSlotError, OwnerSlotState)> {
        let st = self
            .owner_slots
            .transfer(account_id, from_lineage, next, self.now())?;
        let kicked = self.kick_other_lineages(&st.account_id, &st.lineage_id, kicks);
        Ok((st, kicked))
    }

    /// `ReleaseOwnerSlot`.
    pub fn release_owner_slot(
        &self,
        account_id: &str,
        lineage_id: &str,
    ) -> Result<(), OwnerSlotError> {
        self.owner_slots.release(account_id, lineage_id, self.now())
    }

    /// `ForceReleaseOwnerSlot`: clear the slot and end every socket bound to a lineage of the account.
    pub fn force_release_owner_slot(&self, account_id: &str, kicks: &dyn SocketKicks) -> usize {
        let account = trim(account_id);
        self.owner_slots.force_release(account);
        if account.is_empty() {
            return 0;
        }
        kicks.kick_sockets(CODE_OWNER_CONFLICT, &|k| {
            k.owner_account_id == account && !k.owner_lineage_id.is_empty()
        })
    }

    /// `verifyOwnerLineageHandshake`: the registry's slot, then the live sockets, must not hold another lineage.
    pub fn verify_owner_lineage_handshake(
        &self,
        account_id: &str,
        lineage_id: &str,
        kicks: &dyn SocketKicks,
    ) -> Result<(), OwnerSlotError> {
        if account_id.is_empty() || lineage_id.is_empty() {
            return Ok(());
        }
        self.owner_slots
            .verify_connection(account_id, lineage_id, self.now())?;
        if kicks.has_competing_owner_socket(account_id, lineage_id) {
            return Err(OwnerSlotError::Conflict);
        }
        Ok(())
    }

    async fn owner_slot_body<B>(&self, req: Request<B>) -> Result<Bytes, Response<Body>>
    where
        B: HttpBody<Data = Bytes> + Unpin,
    {
        let (parts, body) = req.into_parts();
        self.authorize_admin(&parts.headers).map_err(|r| *r)?;
        if parts.method != Method::POST {
            return Err(Reply::new().error(405, "method not allowed"));
        }
        match read_capped(body, MAX_OWNER_SLOT_BODY_BYTES).await {
            Ok(b) => Ok(b),
            Err(ReadError::TooLarge) => Err(Reply::new().error(413, "request entity too large")),
            Err(ReadError::Failed) => Err(Reply::new().error(400, "bad request")),
        }
    }

    /// `POST /owner-slot/claim` (`handleOwnerSlotClaim`).
    pub async fn handle_owner_slot_claim<B>(
        &self,
        req: Request<B>,
        kicks: &dyn SocketKicks,
    ) -> Response<Body>
    where
        B: HttpBody<Data = Bytes> + Unpin,
    {
        let body = match self.owner_slot_body(req).await {
            Ok(b) => b,
            Err(r) => return r,
        };
        let Ok(claim) = OwnerLineageClaim::decode(&body) else {
            return Reply::new().error(400, "invalid json");
        };
        match self.claim_owner_slot(&claim, kicks) {
            Ok(st) => slot_ok(&st, None),
            Err((e, cur)) => slot_error(e, &cur),
        }
    }

    /// `POST /owner-slot/transfer` (`handleOwnerSlotTransfer`).
    pub async fn handle_owner_slot_transfer<B>(
        &self,
        req: Request<B>,
        kicks: &dyn SocketKicks,
    ) -> Response<Body>
    where
        B: HttpBody<Data = Bytes> + Unpin,
    {
        let body = match self.owner_slot_body(req).await {
            Ok(b) => b,
            Err(r) => return r,
        };
        let mut account = String::new();
        let mut from = String::new();
        let mut next = OwnerLineageClaim::default();
        let decoded = Raw::document(&body).and_then(|raw| {
            gojson::decode_struct(
                raw,
                &["accountId", "fromLineageId", "next"],
                false,
                &mut (&mut account, &mut from, &mut next),
                |(a, f, n), i, v| match i {
                    0 => gojson::set_string(a, v),
                    1 => gojson::set_string(f, v),
                    _ => n.apply(v),
                },
            )
        });
        if decoded.is_err() {
            return Reply::new().error(400, "invalid json");
        }
        match self.transfer_owner_slot(&account, &from, &next, kicks) {
            Ok((st, kicked)) => slot_ok(&st, Some(kicked)),
            Err((e, cur)) => slot_error(e, &cur),
        }
    }

    /// `GET /owner-slot?accountId=` (`handleOwnerSlotGet`).
    pub fn handle_owner_slot_get<B>(&self, req: &Request<B>) -> Response<Body> {
        if let Err(r) = self.authorize_admin(req.headers()) {
            return *r;
        }
        if req.method() != Method::GET {
            return Reply::new().error(405, "method not allowed");
        }
        let raw = query_get(req.uri().query(), "accountId");
        let account = super::gostr::trim_space(&raw);
        if account.is_empty() {
            return Reply::new().error(400, "missing accountId");
        }
        // Go compares bytes: an id that is not UTF-8 matches no slot (every stored id came from decoded JSON).
        match std::str::from_utf8(account)
            .ok()
            .and_then(|a| self.owner_slot(a))
        {
            Some(st) => slot_ok(&st, None),
            None => Reply::new().error(404, "not found"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claim(acct: &str, lineage: &str, gen_: u64) -> OwnerLineageClaim {
        OwnerLineageClaim {
            account_id: acct.into(),
            lineage_id: lineage.into(),
            generation: gen_,
            ..OwnerLineageClaim::default()
        }
    }

    #[test]
    fn one_lineage_per_account_and_generations_never_regress() {
        let r = OwnerSlotRegistry::new(0);
        let now = GoTime::unix(1_000, 0);
        let st = r.claim(&claim(" a ", "L1", 2), now).unwrap();
        assert_eq!((st.account_id.as_str(), st.updated_at), ("a", now));
        assert_eq!(
            r.claim(&claim("a", "L2", 9), now).unwrap_err().0,
            OwnerSlotError::Conflict
        );
        assert_eq!(
            r.claim(&claim("a", "L1", 1), now).unwrap_err().0,
            OwnerSlotError::StaleGeneration
        );
        r.release("a", "L1", now).unwrap();
        let (e, cur) = r.claim(&claim("a", "L2", 2), now).unwrap_err();
        assert_eq!((e, cur.generation), (OwnerSlotError::StaleGeneration, 2));
        r.claim(&claim("a", "L2", 3), now).unwrap();
        assert_eq!(r.tombstones(), 0);
        let moved = r.transfer("a", "L2", &claim("", "L3", 4), now).unwrap();
        assert_eq!(moved.lineage_id, "L3");
        assert_eq!(
            r.verify_connection("a", "L2", now),
            Err(OwnerSlotError::Conflict)
        );
        assert!(r.force_release("a"));
        assert_eq!(r.get("a", now), None);
    }

    #[test]
    fn leases_expire_into_tombstones_and_the_registry_is_bounded() {
        let r = OwnerSlotRegistry::new(1);
        let now = GoTime::unix(1_000, 0);
        let mut c = claim("a", "L1", 5);
        c.expires_at = GoTime::unix(1_010, 0);
        r.claim(&c, now).unwrap();
        assert_eq!(
            r.claim(&claim("b", "L1", 1), now).unwrap_err().0,
            OwnerSlotError::Full
        );
        let later = GoTime::unix(1_010, 0);
        r.claim(&claim("b", "L1", 1), later).unwrap();
        assert_eq!(r.tombstones(), 1);
        let mut far = claim("c", "L", 1);
        far.expires_at = GoTime::unix(1_000_000_000, 0);
        let st = normalize_owner_claim(&far, now).unwrap();
        assert_eq!(st.expires_at, now.add_duration(MAX_OWNER_SLOT_TTL));
        far.expires_at = now;
        assert_eq!(
            normalize_owner_claim(&far, now),
            Err(OwnerSlotError::InvalidClaim)
        );
    }
}
