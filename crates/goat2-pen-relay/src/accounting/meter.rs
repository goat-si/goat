//! Metering (contract "Relay metering", v1.4): each account may move `Meter::cap` metered payload bytes per UTC month;
//! control sessions draw on a free allowance first. Past the cap the account's metered sessions end `4430` and new
//! ones are refused, while control keeps working. Entitlements override the cap and allowance per account (`ultra` or
//! `unmetered` lifts the cap). The relay keeps at most `MAX_ACCOUNTS` accounts; an idle one (nothing metered this
//! month, allowance full) is forgotten once no room holds it.
//!
//! The core (P3-A) keeps one [`RoomBilling`] per room and asks [`MeterBook`] under its room lock; rooms are named by
//! an id the core chooses ([`RoomId`]). Ending sessions stays with the core: the book says when.
//!
//! Ports: `pen/internal/relayserver/meter.go`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_pen_proto::wire::close_code;

use super::traffic::Traffic;
use super::{MAX_ACCOUNTS, Meter, PRUNE_EVERY, QuotaAccount};
use crate::clock::Clock;
use crate::policy::entitlement::Entitlement;
use crate::policy::gotime::{GoTime, duration_nanos, duration_seconds};

/// The prefix of an account billing key (`acct:<accountId>`).
pub const ACCT_KEY_PREFIX: &str = "acct:";
/// The prefix of a node billing key (`node:<nodeId>`), an anonymous room's account.
pub const NODE_KEY_PREFIX: &str = "node:";

/// `accountBillingKey`.
pub fn account_billing_key(account_id: &str) -> String {
    format!("{ACCT_KEY_PREFIX}{account_id}")
}

/// `nodeBillingKey`.
pub fn node_billing_key(node_id: &str) -> String {
    format!("{NODE_KEY_PREFIX}{node_id}")
}

/// `stripBillingPrefix`.
pub fn strip_billing_prefix(key: &str) -> &str {
    key.strip_prefix(ACCT_KEY_PREFIX)
        .or_else(|| key.strip_prefix(NODE_KEY_PREFIX))
        .unwrap_or(key)
}

/// What an account moved this month and today (`Usage`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    /// The UTC month counted (`2026-11`).
    pub month: String,
    /// Metered bytes this month.
    pub used: u64,
    /// Today's metered bytes toward and from the node.
    pub to_node: u64,
    pub from_node: u64,
    /// Today's control bytes the allowance covered, and those past it (also counted as metered).
    pub control_free: u64,
    pub control_over: u64,
}

#[derive(Clone, Debug)]
pub(super) struct AccountState {
    /// UTC year*12 + month - 1.
    pub(super) month: i64,
    /// UTC days since the Unix epoch.
    pub(super) day: i64,
    pub(super) usage: Usage,
    pub(super) tokens: f64,
    pub(super) refilled: GoTime,
    cap: u64,
    unmetered: bool,
    control_rate: f64,
    control_burst: f64,
}

impl Default for AccountState {
    fn default() -> Self {
        AccountState {
            month: -1,
            day: 0,
            usage: Usage::default(),
            tokens: 0.0,
            refilled: GoTime::ZERO,
            cap: 0,
            unmetered: false,
            control_rate: 0.0,
            control_burst: 0.0,
        }
    }
}

/// `monthOf`.
pub fn month_of(t: GoTime) -> i64 {
    let (y, m) = t.year_month();
    y * 12 + i64::from(m) - 1
}

impl AccountState {
    pub(super) fn restored(
        month: i64,
        day: i64,
        tokens: f64,
        usage: Usage,
        refilled: GoTime,
    ) -> Self {
        AccountState {
            month,
            day,
            usage,
            tokens,
            refilled,
            ..AccountState::default()
        }
    }

    fn effective(&self, base: Meter) -> Meter {
        let mut m = base;
        if self.unmetered {
            m.cap = 0;
        } else if self.cap > 0 {
            m.cap = self.cap;
        }
        if self.control_rate > 0.0 {
            m.control_rate = self.control_rate;
        }
        if self.control_burst > 0.0 {
            m.control_burst = self.control_burst;
        }
        m
    }

    /// `rollLocked`: a new month's or day's counts once `now` passed into one; never backwards.
    fn roll(&mut self, now: GoTime) {
        let m = month_of(now);
        if m > self.month {
            self.month = m;
            let (y, mo) = now.year_month();
            self.usage.month = format!("{y:04}-{mo:02}");
            self.usage.used = 0;
        }
        let d = now.unix_secs() / 86_400;
        if d > self.day {
            self.day = d;
            (
                self.usage.to_node,
                self.usage.from_node,
                self.usage.control_free,
                self.usage.control_over,
            ) = (0, 0, 0, 0);
        }
    }

    /// `refillLocked`: the allowance up to `now`; the rate and burst in force.
    pub(super) fn refill(&mut self, now: GoTime, m: Meter) -> (f64, f64) {
        let (rate, burst) = m.control_allowance();
        if self.refilled.is_zero() {
            (self.tokens, self.refilled) = (burst, now);
        } else {
            let d = now.nanos_since(self.refilled);
            if d > 0 {
                self.tokens = burst.min(self.tokens + duration_seconds(d) * rate);
                self.refilled = now;
            }
        }
        (rate, burst)
    }

    fn split(&mut self, now: GoTime, n: u64, control: bool, m: Meter) -> (u64, u64) {
        let mut free = 0;
        if control {
            self.refill(now, m);
            free = n.min(self.tokens as u64);
        }
        (free, n - free)
    }

    fn idle(&mut self, now: GoTime, base: Meter) -> bool {
        self.roll(now);
        let eff = self.effective(base);
        let (_, burst) = self.refill(now, eff);
        self.usage.used == 0 && self.tokens >= burst
    }
}

/// The rooms that hold an account (Go's `rooms` and `roomSet` on the account, guarded by `meterMu`): read and written
/// only with the book's lock held, so the lock order is the book, then these, then the counts.
#[derive(Debug, Default)]
pub(super) struct Refs {
    rooms: usize,
    room_set: HashSet<RoomId>,
}

/// One account's counts (`account`).
#[derive(Debug, Default)]
pub struct Account {
    state: Mutex<AccountState>,
    refs: Mutex<Refs>,
}

impl Account {
    pub(super) fn with_state(st: AccountState) -> Self {
        Account {
            state: Mutex::new(st),
            refs: Mutex::new(Refs::default()),
        }
    }

    fn refs(&self) -> MutexGuard<'_, Refs> {
        self.refs.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, AccountState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `hasCap`.
    pub fn has_cap(&self, base: Meter) -> bool {
        self.lock().effective(base).cap > 0
    }

    /// `applyEntitlement`: the entitlement's cap, unmetered flag and allowance; a larger allowance than the new burst
    /// is cut to it.
    pub fn apply_entitlement(&self, ent: &Entitlement, now: GoTime, base: Meter) {
        let mut a = self.lock();
        a.cap = ent.cap_bytes;
        a.unmetered = ent.is_unmetered();
        a.control_rate = ent.control_rate;
        a.control_burst = ent.control_burst;
        if !a.refilled.is_zero() {
            let eff = a.effective(base);
            let (_, burst) = a.refill(now, eff);
            if a.tokens > burst {
                a.tokens = burst;
            }
        }
    }

    /// `idle`: forgetting it loses nothing.
    pub fn idle(&self, now: GoTime, base: Meter) -> bool {
        self.lock().idle(now, base)
    }

    /// `over`: no metered bytes left this month.
    pub fn over(&self, now: GoTime, base: Meter) -> bool {
        let mut a = self.lock();
        a.roll(now);
        let eff = a.effective(base);
        eff.cap > 0 && a.usage.used >= eff.cap
    }

    /// `fits`: `n` bytes of a session may go (covered control bytes always may, metered ones under the cap).
    pub fn fits(&self, now: GoTime, n: u64, control: bool, base: Meter) -> bool {
        let mut a = self.lock();
        a.roll(now);
        let eff = a.effective(base);
        if eff.cap == 0 {
            return true;
        }
        let (_, metered) = a.split(now, n, control, eff);
        metered == 0 || a.usage.used < eff.cap
    }

    /// `charge`: count `n` bytes queued for a session. Returns whether the cap is now reached (by metered bytes) and
    /// whether control bytes ran past the allowance.
    pub fn charge(
        &self,
        now: GoTime,
        n: u64,
        control: bool,
        to_node: bool,
        base: Meter,
    ) -> (bool, bool) {
        let mut a = self.lock();
        a.roll(now);
        let eff = a.effective(base);
        if eff.cap == 0 {
            return (false, false);
        }
        let (free, metered) = a.split(now, n, control, eff);
        a.tokens -= free as f64;
        a.usage.control_free += free;
        a.usage.used += metered;
        if to_node {
            a.usage.to_node += metered;
        } else {
            a.usage.from_node += metered;
        }
        if control {
            a.usage.control_over += metered;
        }
        (
            metered > 0 && a.usage.used >= eff.cap,
            control && metered > 0,
        )
    }

    /// `Usage` as of `now`.
    pub fn usage(&self, now: GoTime) -> Usage {
        let mut a = self.lock();
        a.roll(now);
        a.usage.clone()
    }
}

/// The core's name for a room.
pub type RoomId = u64;

/// A room's billing (`room.accountID`, `room.acct`, `room.quota`).
#[derive(Debug)]
pub struct RoomBilling {
    pub id: RoomId,
    pub node_id: String,
    /// `acct:<accountId>` once an entitlement bound it, else `node:<nodeId>`.
    pub account_id: String,
    pub acct: Option<Arc<Account>>,
    pub quota: Option<Arc<QuotaAccount>>,
}

impl RoomBilling {
    /// A new room's billing: the node's own account, none attached yet.
    pub fn new(id: RoomId, node_id: &str) -> Self {
        RoomBilling {
            id,
            node_id: node_id.to_owned(),
            account_id: node_billing_key(node_id),
            acct: None,
            quota: None,
        }
    }
}

#[derive(Default)]
pub(super) struct BookInner {
    accounts: HashMap<String, Arc<Account>>,
    pruned: GoTime,
    prunes: u64,
}

/// The relay's accounts (`Server.accounts` under `meterMu`) and the meter-changed mark.
pub struct MeterBook {
    pub(super) meter: Meter,
    pub(super) clock: Arc<dyn Clock>,
    max_accounts: usize,
    inner: Mutex<BookInner>,
    dirty: AtomicBool,
}

/// What [`MeterBook::may_forward`] decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Forward {
    Go,
    /// Past the cap: end the session `4430`, every metered session of the room, and (outside the room lock) the
    /// metered sessions of [`MeterBook::sibling_rooms`] for the room's account.
    OverCap,
}

/// One forwarded message to charge ([`MeterBook::charge_forwarded`]).
pub struct Charge<'a> {
    /// Payload bytes.
    pub n: usize,
    /// The session is a declared control session.
    pub control: bool,
    /// Toward the node (else toward the client).
    pub to_node: bool,
    /// The session's "ran past the allowance" flag (Go's `sock.controlOver`): logged once.
    pub session_over: &'a mut bool,
    pub traffic: &'a Traffic,
    /// The node is in the traffic log's list.
    pub listed: bool,
}

impl MeterBook {
    /// A book for `meter` on `clock`; `max_accounts` zero means [`MAX_ACCOUNTS`] (Go's test seam `maxAccounts`).
    pub fn new(meter: Meter, clock: Arc<dyn Clock>, max_accounts: usize) -> Self {
        MeterBook {
            meter,
            clock,
            max_accounts: crate::contract::or_default(max_accounts, MAX_ACCOUNTS),
            inner: Mutex::new(BookInner::default()),
            dirty: AtomicBool::new(false),
        }
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, BookInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn now(&self) -> GoTime {
        GoTime::from_system(self.clock.now())
    }

    /// `metering`.
    pub fn metering(&self) -> bool {
        self.meter.metering()
    }

    /// Accounts kept.
    pub fn len(&self) -> usize {
        self.lock().accounts.len()
    }

    /// Full-map prunes run so far.
    pub fn prunes(&self) -> u64 {
        self.lock().prunes
    }

    /// `accountLocked`: the account, held once more by `room`; `None` when the book is full and no account in it is
    /// idle (a full map is pruned at most every [`PRUNE_EVERY`]).
    pub fn account(&self, id: &str, room: Option<RoomId>) -> Option<Arc<Account>> {
        let mut b = self.lock();
        if !b.accounts.contains_key(id) {
            let now = self.now();
            if b.accounts.len() >= self.max_accounts
                && (b.pruned.is_zero() || now.nanos_since(b.pruned) >= duration_nanos(PRUNE_EVERY))
            {
                b.pruned = now;
                b.prunes += 1;
                let base = self.meter;
                b.accounts.retain(|_, a| {
                    let held = a.refs().rooms;
                    !(held == 0 && a.idle(now, base))
                });
            }
            if b.accounts.len() >= self.max_accounts {
                return None;
            }
            b.accounts.insert(
                id.to_owned(),
                Arc::new(Account::with_state(AccountState::default())),
            );
        }
        let a = Arc::clone(b.accounts.get(id)?);
        let mut r = a.refs();
        r.rooms += 1;
        if let Some(room) = room {
            r.room_set.insert(room);
        }
        drop(r);
        Some(a)
    }

    /// `dropAccountLocked`: `room` lets go of the account (on the account itself, as Go); an idle one no room holds is
    /// forgotten if the book still lists it under `id`.
    pub fn drop_account(&self, id: &str, room: Option<RoomId>, acct: &Arc<Account>) {
        let now = self.now();
        let mut b = self.lock();
        let mut r = acct.refs();
        if let Some(room) = room {
            r.room_set.remove(&room);
        }
        r.rooms = r.rooms.saturating_sub(1);
        if r.rooms > 0 {
            return;
        }
        drop(r);
        if acct.idle(now, self.meter) && b.accounts.get(id).is_some_and(|a| Arc::ptr_eq(a, acct)) {
            b.accounts.remove(id);
        }
    }

    /// The rooms holding `acct` other than `exclude` (`overCapSiblings`' list). Takes the account handle the caller
    /// captured, so a delayed sibling kick reaches the rooms of that account even if the room has since moved to another;
    /// account rooms (P3-D) pass no room to exclude (`accountroom.go:396,404`).
    pub fn sibling_rooms(&self, acct: &Arc<Account>, exclude: Option<RoomId>) -> Vec<RoomId> {
        let mut out: Vec<RoomId> = {
            let _book = self.lock();
            acct.refs()
                .room_set
                .iter()
                .copied()
                .filter(|r| Some(*r) != exclude)
                .collect()
        };
        out.sort_unstable();
        out
    }

    /// `bindRoomAccountLocked`: bind the room to the entitlement's account (`acct:<id>`), or back to the node's own
    /// on an anonymous reconnect, carrying the counts across.
    pub fn bind_room_account(&self, rm: &mut RoomBilling, ent: Option<&Entitlement>) {
        let old_id = rm.account_id.clone();
        let old = rm.acct.clone();
        let Some(ent) = ent else {
            let new_id = node_billing_key(&rm.node_id);
            rm.account_id.clone_from(&new_id);
            match old {
                Some(o) if old_id != new_id => {
                    self.drop_account(&old_id, Some(rm.id), &o);
                    rm.acct = if self.metering() {
                        self.account(&new_id, Some(rm.id))
                    } else {
                        None
                    };
                }
                Some(o) if !self.metering() => {
                    self.drop_account(&old_id, Some(rm.id), &o);
                    rm.acct = None;
                }
                None if self.metering() => rm.acct = self.account(&new_id, Some(rm.id)),
                _ => {}
            }
            return;
        };
        let new_id = account_billing_key(&ent.account_id);
        rm.account_id.clone_from(&new_id);
        if !self.metering() && ent.cap_bytes == 0 {
            if let Some(o) = old {
                self.drop_account(&old_id, Some(rm.id), &o);
                rm.acct = None;
            }
            return;
        }
        if let Some(o) = &old
            && old_id == new_id
        {
            o.apply_entitlement(ent, self.now(), self.meter);
            return;
        }
        if let Some(o) = &old {
            self.drop_account(&old_id, Some(rm.id), o);
        }
        let new = self.account(&new_id, Some(rm.id));
        if let Some(n) = &new {
            n.apply_entitlement(ent, self.now(), self.meter);
        }
        rm.acct = new;
    }

    /// `room.admit`: a control session always opens; a metered one while the account is under its cap (`4430`), and
    /// not at all when the relay keeps no account for the room (`4429`). A room without an account asks again.
    pub fn admit(&self, rm: &mut RoomBilling, control: bool) -> Result<(), u16> {
        if !self.metering() && rm.acct.as_ref().is_none_or(|a| !a.has_cap(self.meter)) {
            return Ok(());
        }
        if rm.acct.is_none() {
            let id = if rm.account_id.is_empty() {
                node_billing_key(&rm.node_id)
            } else {
                rm.account_id.clone()
            };
            rm.acct = self.account(&id, Some(rm.id));
        }
        if control {
            return Ok(());
        }
        let Some(a) = &rm.acct else {
            return Err(close_code::CAPS);
        };
        if a.over(self.now(), self.meter) {
            return Err(close_code::OVER_CAP);
        }
        Ok(())
    }

    /// `room.mayForward`: whether a session may forward `n` payload bytes.
    pub fn may_forward(&self, rm: &RoomBilling, n: usize, control: bool) -> Forward {
        match &rm.acct {
            Some(a) if n > 0 && !a.fits(self.now(), n as u64, control, self.meter) => {
                Forward::OverCap
            }
            _ => Forward::Go,
        }
    }

    /// `room.chargeForwarded`: count `n` bytes about to be queued, mark the meter changed, and log a control session's
    /// first run past the allowance (`session_over` is its flag). Returns whether the cap is now reached: queue the
    /// message, then end the room's metered sessions and its siblings' (`finishOverCap`).
    pub fn charge_forwarded(&self, rm: &RoomBilling, c: Charge<'_>) -> bool {
        let Some(a) = &rm.acct else {
            return false;
        };
        if c.n == 0 {
            return false;
        }
        let now = self.now();
        let (reached, over) = a.charge(now, c.n as u64, c.control, c.to_node, self.meter);
        if !self.dirty.load(Ordering::Relaxed) {
            self.dirty.store(true, Ordering::Release);
        }
        if over && !*c.session_over {
            *c.session_over = true;
            c.traffic.control_over(&rm.node_id, c.listed, now);
        }
        reached
    }

    /// `Usage`: by exact key, account id or node id.
    pub fn usage(&self, account: &str) -> Option<Usage> {
        let a = {
            let b = self.lock();
            [
                account.to_owned(),
                account_billing_key(account),
                node_billing_key(account),
            ]
            .iter()
            .find_map(|k| b.accounts.get(k).map(Arc::clone))
        }?;
        Some(a.usage(self.now()))
    }

    /// `TakeMeterChange`: whether any account was charged since the last call; clears the mark.
    pub fn take_change(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    /// `MarkMeterChanged` (after a save that failed).
    pub fn mark_changed(&self) {
        self.dirty.store(true, Ordering::Release);
    }

    pub(super) fn snapshot(&self) -> Vec<(String, Arc<Account>)> {
        let mut all: Vec<(String, Arc<Account>)> = {
            let b = self.lock();
            b.accounts
                .iter()
                .map(|(k, a)| (k.clone(), Arc::clone(a)))
                .collect()
        };
        all.sort_by(|x, y| x.0.cmp(&y.0));
        all
    }

    pub(super) fn install(&self, accounts: Vec<(String, AccountState)>) -> Result<(), String> {
        let mut b = self.lock();
        if !b.accounts.is_empty() {
            return Err("meter state: restore after the relay started counting".into());
        }
        b.accounts = accounts
            .into_iter()
            .map(|(k, st)| (k, Arc::new(Account::with_state(st))))
            .collect();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounting::traffic::Traffic;
    use std::time::SystemTime;

    struct Fixed(SystemTime);
    impl Clock for Fixed {
        fn now(&self) -> SystemTime {
            self.0
        }
    }

    fn book(cap: u64, burst: f64, max: usize) -> MeterBook {
        let clock = Arc::new(Fixed(
            SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_767_225_600),
        ));
        MeterBook::new(
            Meter {
                cap,
                control_rate: 1.0,
                control_burst: burst,
            },
            clock,
            max,
        )
    }

    #[test]
    fn metered_bytes_reach_the_cap_and_control_uses_the_allowance_first() {
        let b = book(100, 10.0, 0);
        let traffic = Traffic::new(b.clock.clone());
        let mut rm = RoomBilling::new(1, "n1");
        assert_eq!(b.admit(&mut rm, false), Ok(()));
        let mut over = false;
        let charge = |over: &mut bool, n, control, to_node| {
            b.charge_forwarded(
                &rm,
                Charge {
                    n,
                    control,
                    to_node,
                    session_over: over,
                    traffic: &traffic,
                    listed: false,
                },
            )
        };
        assert!(!charge(&mut over, 15, true, true));
        assert!(over, "5 control bytes ran past the 10-byte allowance");
        let u = b.usage("n1").unwrap();
        assert_eq!(
            (u.month.as_str(), u.used, u.control_free, u.control_over),
            ("2026-01", 5, 10, 5)
        );
        assert!(charge(&mut over, 95, false, false));
        assert_eq!(b.may_forward(&rm, 1, false), Forward::OverCap);
        assert_eq!(b.admit(&mut rm, false), Err(close_code::OVER_CAP));
        assert_eq!(b.admit(&mut rm, true), Ok(()));
        assert!(b.take_change() && !b.take_change());
    }

    #[test]
    fn siblings_follow_the_captured_account() {
        // overCapSiblings walks the account object's rooms (meter.go:253-267); an account room passes no room to
        // exclude (accountroom.go:396,404), and a room that moved to another account is no longer a sibling.
        let b = book(100, 10.0, 0);
        let ent = |a: &str| Entitlement {
            account_id: a.into(),
            ..Entitlement::default()
        };
        let mut r1 = RoomBilling::new(1, "n1");
        let mut r2 = RoomBilling::new(2, "n2");
        b.bind_room_account(&mut r1, Some(&ent("a")));
        b.bind_room_account(&mut r2, Some(&ent("a")));
        let a = r1.acct.clone().unwrap();
        assert_eq!(b.sibling_rooms(&a, Some(1)), vec![2]);
        assert_eq!(b.sibling_rooms(&a, None), vec![1, 2]);
        b.bind_room_account(&mut r2, Some(&ent("b")));
        assert_eq!(
            b.sibling_rooms(&a, None),
            vec![1],
            "room 2 moved to account b"
        );
        let peer = b.account("acct:a", None).unwrap();
        assert!(Arc::ptr_eq(&peer, &a), "an account room shares the account");
        assert_eq!(b.sibling_rooms(&peer, None), vec![1]);
        b.drop_account("acct:a", None, &peer);
        b.drop_account("acct:a", Some(1), &a);
        assert!(b.sibling_rooms(&a, None).is_empty());
    }

    #[test]
    fn entitlements_rebind_and_full_books_refuse_metered_sessions() {
        let b = book(100, 10.0, 1);
        let mut rm = RoomBilling::new(1, "n1");
        let ent = Entitlement {
            account_id: "a".into(),
            tier: "ultra".into(),
            ..Entitlement::default()
        };
        b.bind_room_account(&mut rm, Some(&ent));
        assert_eq!(rm.account_id, "acct:a");
        assert_eq!(b.admit(&mut rm, false), Ok(()), "ultra lifts the cap");
        let mut other = RoomBilling::new(2, "n2");
        assert_eq!(b.admit(&mut other, false), Err(close_code::CAPS));
        let acct = rm.acct.clone().unwrap();
        assert_eq!(b.sibling_rooms(&acct, Some(2)), vec![1]);
        assert_eq!(b.sibling_rooms(&acct, None), vec![1]);
        b.bind_room_account(&mut rm, None);
        assert_eq!(rm.account_id, "node:n1");
        assert_eq!(strip_billing_prefix("acct:a"), "a");
    }
}
