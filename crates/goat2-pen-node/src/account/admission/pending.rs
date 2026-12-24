//! The pending book (`pending.json`): account joins queued on a locked mesh, the denied keys, the QR
//! challenges minted for queued joiners, and the watchers of `pending.watch`. Times are Unix milliseconds.
//!
//! The book's mutex orders its memory before the state folder's lock (taken by the save), as Go's `pendingBook.mu`
//! does; it is never held across an await. Callers that hold the mesh writer (a queue under `DoAsMember`) take it
//! after the writer, and nothing takes the writer while holding it.
//!
//! Owner: lane P2-G (account), part `admission`. Ports `pen/internal/daemon/pending.go:22-410` (constants, `PendingView`,
//! `pendingBook` and its methods, `clampQRTTL`, `randomToken128`, `randomVerifyCode6`, `sanitizeDeviceOS`,
//! `sanitizeIPRegion`, `allowQRIssueLocked`), `account_join.go:1158-1181` (`sanitizePendingViews`,
//! `pendingJSONLine`) and `shared.go:110-136` (`NormalizeFingerprint`, `MatchPending`). The file format is
//! `goat2_pen_store::pending`'s.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use goat2_pen_proto::control::answers::{DeniedView, PendingView, pending_watch_line};
use goat2_pen_proto::control::go_quote;
use goat2_pen_proto::identity::{fill_random, fingerprint, fingerprint_of};
use goat2_pen_proto::mesh::b64;
use goat2_pen_store::dirs::Home;
use goat2_pen_store::pending::{DenyMeta, Pending, PendingBook as StoredBook};
use tokio::sync::mpsc;

/// `MaxPending`: queued requests kept (the oldest dropped).
pub(crate) const MAX_PENDING: usize = 32;
/// `PendingTTL`: how long a request stays.
pub(crate) const PENDING_TTL_MS: i64 = 24 * 60 * 60 * 1000;
/// `denyStrikeWindow`: how long a denial counts toward the next one's length ([`deny_ttl_ms`]).
const DENY_STRIKE_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
/// `qrReuseMin`: the lifetime a live QR challenge must have left to be handed out again for a repeated request.
const QR_REUSE_MIN_MS: i64 = 30_000;
/// `DefaultQRChallengeTTL`, `MinQRChallengeTTL`, `MaxQRChallengeTTL`.
pub(crate) const DEFAULT_QR_TTL_MS: i64 = 90_000;
const MIN_QR_TTL_MS: i64 = 60_000;
const MAX_QR_TTL_MS: i64 = 120_000;
/// `QRRateLimitMax` challenges per `QRRateLimitWindow`.
const QR_RATE_LIMIT_MAX: usize = 5;
const QR_RATE_LIMIT_WINDOW_MS: i64 = 5 * 60 * 1000;
/// `ErrQRRateLimited`.
pub(crate) const ERR_QR_RATE_LIMITED: &str =
    "qr_rate_limited: too many QR challenges issued; try again shortly";
/// The cap of `pending.watch` watchers, and each one's backlog (Go's channel of 16).
const MAX_WATCHERS: usize = 8;
const WATCH_BACKLOG: usize = 16;
/// The refusal of a ninth watcher.
pub(crate) const TOO_MANY_WATCHERS: &str = "too many pending watchers";
/// `deniedReason`: the refusal of a denied key. Joiners match its beginning, so it stays as it is.
pub(crate) const DENIED: &str = "a member denied this machine; it may ask again later";

/// `denyTTL`: how long a key is refused after its `strikes`-th denial within [`DENY_STRIKE_WINDOW_MS`] of the one before.
pub(crate) fn deny_ttl_ms(strikes: i64) -> i64 {
    match strikes {
        ..=1 => 15 * 60 * 1000,
        2 => 2 * 60 * 60 * 1000,
        _ => 24 * 60 * 60 * 1000,
    }
}

/// `denySubject`: what a denial remembers about the machine or phone it refuses.
#[derive(Clone, Debug, Default)]
pub(crate) struct DenySubject {
    pub id: String,
    pub fingerprint: String,
    pub name: String,
    pub noise_pub: String,
}

/// `mesh.PendingStatus`: what the machine that asks about its own request learns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingStatus {
    /// Still queued; `qr_stale` when its QR challenge was burned or belongs to an earlier account epoch.
    Queued { qr_stale: bool },
    /// Denied until this time (Unix ms).
    Denied { until_ms: i64 },
}

/// One `pending.watch`: its key, the stream of lines and the first line.
pub(crate) type Watch = (u64, mpsc::Receiver<Vec<u8>>, Vec<u8>);

/// The book's memory (Go's `pendingBook` fields under `mu`).
#[derive(Debug, Default)]
pub(crate) struct State {
    pub book: StoredBook,
    qr_issued: Vec<i64>,
    watchers: BTreeMap<u64, mpsc::Sender<Vec<u8>>>,
    next_watcher: u64,
}

impl State {
    /// The queued requests (Go's `b.list`).
    pub(crate) fn list(&self) -> &[Pending] {
        self.book.list.as_deref().unwrap_or_default()
    }

    /// The queued requests, to change.
    pub(crate) fn list_mut(&mut self) -> &mut [Pending] {
        self.book.list.as_deref_mut().unwrap_or_default()
    }

    /// `deniedUntilLocked`: when `sign_pub`'s denial ends, 0 when it is not denied.
    pub(crate) fn denied_until(&self, sign_pub: &str, now: i64) -> i64 {
        self.book
            .denied
            .iter()
            .find(|(k, until)| k == sign_pub && now < *until)
            .map_or(0, |(_, until)| *until)
    }

    /// Whether `sign_pub` is denied at `now`.
    pub(crate) fn denied(&self, sign_pub: &str, now: i64) -> bool {
        self.denied_until(sign_pub, now) != 0
    }

    fn meta(&self, sign_pub: &str) -> Option<&DenyMeta> {
        self.book
            .deny_meta
            .iter()
            .find(|(k, _)| k == sign_pub)
            .map(|(_, m)| m)
    }

    /// `pruneLocked`: requests past their TTL and expired denials go.
    pub(crate) fn prune(&mut self, now: i64) {
        if let Some(list) = &mut self.book.list {
            list.retain(|p| now.saturating_sub(p.at) < PENDING_TTL_MS);
        }
        self.book.denied.retain(|(_, until)| now < *until);
        let StoredBook {
            denied, deny_meta, ..
        } = &mut self.book;
        deny_meta.retain(|(k, m)| {
            denied.iter().any(|(d, _)| d == k)
                || now.saturating_sub(m.last_denied_at) < DENY_STRIKE_WINDOW_MS
        });
    }

    /// `allowQRIssueLocked`: at most five challenges per five minutes.
    fn allow_qr_issue(&mut self, now: i64) -> Result<(), String> {
        let cutoff = now.saturating_sub(QR_RATE_LIMIT_WINDOW_MS);
        self.qr_issued.retain(|ts| *ts > cutoff);
        if self.qr_issued.len() >= QR_RATE_LIMIT_MAX {
            return Err(ERR_QR_RATE_LIMITED.into());
        }
        self.qr_issued.push(now);
        Ok(())
    }

    /// `denyLocked`: refuses `key` for the length its strikes give. A denial an older pen wrote has no details and counts
    /// as one strike.
    fn deny(&mut self, key: &str, who: DenySubject, now: i64) {
        let strikes = match self.meta(key) {
            Some(prev) if now.saturating_sub(prev.last_denied_at) < DENY_STRIKE_WINDOW_MS => {
                prev.strikes.max(1).saturating_add(1)
            }
            Some(_) => 1,
            None if self.denied(key, now) => 2,
            None => 1,
        };
        let until = now.saturating_add(deny_ttl_ms(strikes));
        let StoredBook {
            denied, deny_meta, ..
        } = &mut self.book;
        denied.retain(|(k, _)| k != key);
        denied.push((key.to_owned(), until));
        deny_meta.retain(|(k, _)| k != key);
        deny_meta.push((
            key.to_owned(),
            DenyMeta {
                id: who.id,
                fingerprint: who.fingerprint,
                name: who.name,
                noise_pub: who.noise_pub,
                strikes,
                last_denied_at: now,
                until,
            },
        ));
        // Go writes maps: their keys sorted.
        denied.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        deny_meta.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    }

    /// `deniedViewLocked`: one denial. One without details is named by the fingerprint of its signing key, a hash.
    fn denied_view(&self, key: &str, until: i64) -> DeniedView {
        let mut v = DeniedView {
            denied_until_ms: until,
            strikes: 1,
            ..DeniedView::default()
        };
        if let Some(m) = self.meta(key) {
            v.id = m.id.clone();
            v.fingerprint = m.fingerprint.clone();
            v.name = m.name.clone();
            v.strikes = m.strikes;
        }
        if v.fingerprint.is_empty() {
            v.fingerprint = match b64::decode_key(key) {
                Some(raw) => fingerprint(&raw),
                None => fingerprint_of(key.as_bytes()),
            };
            v.id = v.fingerprint.get(..9).unwrap_or_default().to_owned();
        }
        v
    }

    /// `reusableQRLocked`: the live challenge an earlier request of the same machine (both keys), mesh and account epoch
    /// still holds.
    fn reusable_qr(&self, p: &Pending, now: i64) -> Option<&Pending> {
        let noise = |x: &Pending| x.card.as_ref().map(|c| c.c.noise_pub.clone());
        self.list().iter().find(|x| {
            x.sign_pub == p.sign_pub
                && noise(x).is_some()
                && noise(x) == noise(p)
                && x.mesh_id == p.mesh_id
                && x.acct_gen == p.acct_gen
                && x.approver_node_id == p.approver_node_id
                && !x.qr_used
                && !x.qr_challenge.is_empty()
                && x.qr_expires_at.saturating_sub(now) >= QR_REUSE_MIN_MS
        })
    }

    /// `publishLocked`: the sanitized list to every watcher; one that is full is dropped (its stream ends).
    fn publish(&mut self) {
        if self.watchers.is_empty() {
            return;
        }
        let line = pending_json_line(self.list());
        self.watchers
            .retain(|_, tx| tx.try_send(line.clone()).is_ok());
    }
}

/// The pending book (see the module docs).
#[derive(Debug)]
pub(crate) struct PendingBook {
    home: Home,
    state: Mutex<State>,
}

impl PendingBook {
    /// `loadPending`: the requests whose card verifies, and the denied keys.
    pub(crate) fn load(home: &Home) -> Result<Self, String> {
        Ok(PendingBook {
            home: home.clone(),
            state: Mutex::new(State {
                book: home.load_pending().map_err(|e| e.to_string())?,
                ..State::default()
            }),
        })
    }

    /// The book's lock (Go's `b.mu.Lock()`) for the QR approvals, which read, check and burn in one hold.
    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `saveLocked`: `pending.json` (0600) under the state lock.
    pub(crate) fn save(&self, st: &State) -> Result<(), String> {
        self.home.save_pending(&st.book).map_err(|e| e.to_string())
    }

    /// `add`: queues `p`, replacing an older request of the same key and dropping the oldest past 32.
    pub(crate) fn add(&self, p: Pending, now: i64) -> Result<(), String> {
        self.add_with_qr(p, now, false).map(drop)
    }

    /// `addWithQR`: `add` for a request that carries a fresh QR challenge; the request as it was queued. A repeated request
    /// whose earlier answer was lost gets its live challenge back, so retries do not use up the limit every joiner
    /// shares. Past the limit the request is queued without a challenge: a person can still approve it on the member.
    pub(crate) fn add_with_qr(
        &self,
        mut p: Pending,
        now: i64,
        with_qr: bool,
    ) -> Result<Pending, String> {
        let mut st = self.lock();
        st.prune(now);
        if with_qr {
            if let Some(old) = st.reusable_qr(&p, now) {
                p.request_id = old.request_id.clone();
                p.replace_qr(
                    old.qr_challenge.as_str().to_owned(),
                    old.verify_code.as_str().to_owned(),
                    old.qr_expires_at,
                );
            } else if st.allow_qr_issue(now).is_err() {
                p.request_id.clear();
                p.clear_qr();
            }
        }
        let list = st.book.list.get_or_insert_with(Vec::new);
        list.retain(|x| x.sign_pub != p.sign_pub);
        list.push(p.clone());
        list.sort_by_key(|x| x.at);
        if list.len() > MAX_PENDING {
            let extra = list.len() - MAX_PENDING;
            list.drain(..extra);
        }
        self.save(&st)?;
        st.publish();
        Ok(p)
    }

    /// `refreshQRForNoise`: rotates the QR challenge and verify code of the queued machine whose Noise key is
    /// `noise_pub`, after `check` accepted its request; a failed save keeps the old challenge.
    // discipline-allow: suppression-reason Go's refreshQRForNoise takes these arguments one by one; a struct would only rename them
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn refresh_qr_for_noise(
        &self,
        noise_pub: &str,
        ttl_ms: i64,
        now: i64,
        acct_gen: u64,
        mesh_id: &str,
        approver_node_id: &str,
        check: impl FnOnce(&Pending) -> Result<(), String>,
    ) -> Result<Pending, String> {
        let mut st = self.lock();
        st.prune(now);
        let Some(idx) = st
            .list()
            .iter()
            .position(|p| p.card.as_ref().is_some_and(|c| c.c.noise_pub == noise_pub))
        else {
            return Err("no pending join request for this device".into());
        };
        if st.denied(&st.list()[idx].sign_pub, now) {
            return Err(DENIED.into());
        }
        check(&st.list()[idx])?;
        st.allow_qr_issue(now)?;
        let request_id = random_token128()?;
        let challenge = random_token128()?;
        let code = random_verify_code6()?;
        let prev = st.list()[idx].clone();
        let mut next = prev.clone();
        next.request_id = request_id;
        next.replace_qr(challenge, code, now.saturating_add(clamp_qr_ttl(ttl_ms)));
        next.mesh_id = mesh_id.to_owned();
        next.approver_node_id = approver_node_id.to_owned();
        next.acct_gen = acct_gen;
        st.list_mut()[idx] = next.clone();
        if let Err(e) = self.save(&st) {
            st.list_mut()[idx] = prev;
            return Err(e);
        }
        Ok(next)
    }

    /// `clearQRChallenges`: burns and scrubs every QR challenge (sign-out, unbind).
    pub(crate) fn clear_qr_challenges(&self) -> Result<(), String> {
        let mut st = self.lock();
        let mut changed = false;
        for p in st.list_mut() {
            if !p.qr_challenge.is_empty() || !p.verify_code.is_empty() || !p.qr_used {
                p.clear_qr();
                changed = true;
            }
        }
        if !changed {
            return Ok(());
        }
        self.save(&st)
    }

    /// `all`: the requests not expired at `now`.
    pub(crate) fn all(&self, now: i64) -> Vec<Pending> {
        let mut st = self.lock();
        st.prune(now);
        st.list().to_vec()
    }

    /// `views`.
    pub(crate) fn views(&self, now: i64) -> Vec<PendingView> {
        sanitize_pending_views(&self.all(now))
    }

    /// `isDenied`.
    pub(crate) fn is_denied(&self, sign_pub: &str, now: i64) -> bool {
        self.lock().denied(sign_pub, now)
    }

    /// `find`: a full fingerprint, or an 8-character id exactly one request matches.
    pub(crate) fn find(&self, arg: &str, now: i64) -> Result<Pending, String> {
        match_pending(&self.all(now), arg)
    }

    /// `deniedUntil`: when `sign_pub`'s denial ends, 0 when it is not denied.
    pub(crate) fn denied_until(&self, sign_pub: &str, now: i64) -> i64 {
        self.lock().denied_until(sign_pub, now)
    }

    /// `deniedViews`: the denials in force, the one ending first first.
    pub(crate) fn denied_views(&self, now: i64) -> Vec<DeniedView> {
        let mut st = self.lock();
        st.prune(now);
        let mut out: Vec<DeniedView> = st
            .book
            .denied
            .iter()
            .map(|(k, until)| st.denied_view(k, *until))
            .collect();
        out.sort_by(|a, b| {
            a.denied_until_ms
                .cmp(&b.denied_until_ms)
                .then_with(|| a.fingerprint.cmp(&b.fingerprint))
        });
        out
    }

    /// `undeny`: ends the one denial `subject` (a full fingerprint or an 8-character id) names and forgets its strikes;
    /// whether there was one.
    pub(crate) fn undeny(&self, subject: &str, now: i64) -> Result<bool, String> {
        let want = normalize_fingerprint(subject);
        if want.len() != 8 && want.len() != 40 {
            return Err("give the denial's id (8 characters) or the full fingerprint (40)".into());
        }
        let mut st = self.lock();
        st.prune(now);
        let hits: Vec<String> = st
            .book
            .denied
            .iter()
            .filter(|(k, until)| {
                let fp = normalize_fingerprint(&st.denied_view(k, *until).fingerprint);
                want == fp || (want.len() == 8 && fp.starts_with(&want))
            })
            .map(|(k, _)| k.clone())
            .collect();
        let key = match hits.as_slice() {
            [] => return Ok(false),
            [one] => one,
            more => {
                return Err(format!(
                    "{} denials match {}; give the full fingerprint",
                    more.len(),
                    go_quote(subject.as_bytes())
                ));
            }
        };
        let before = (st.book.denied.clone(), st.book.deny_meta.clone());
        st.book.denied.retain(|(k, _)| k != key);
        st.book.deny_meta.retain(|(k, _)| k != key);
        if let Err(e) = self.save(&st) {
            (st.book.denied, st.book.deny_meta) = before;
            return Err(e);
        }
        Ok(true)
    }

    /// `status`: what the machine whose session proved `noise_pub` may learn about its own request; `None` when the book
    /// holds nothing of it.
    pub(crate) fn status(&self, noise_pub: &str, acct_gen: u64, now: i64) -> Option<PendingStatus> {
        if noise_pub.is_empty() {
            return None;
        }
        let mut st = self.lock();
        st.prune(now);
        let denied = st
            .book
            .deny_meta
            .iter()
            .filter(|(_, m)| m.noise_pub == noise_pub)
            .map(|(k, _)| st.denied_until(k, now))
            .find(|until| *until != 0);
        if let Some(until_ms) = denied {
            return Some(PendingStatus::Denied { until_ms });
        }
        st.list()
            .iter()
            .find(|p| p.card.as_ref().is_some_and(|c| c.c.noise_pub == noise_pub))
            .map(|p| PendingStatus::Queued {
                qr_stale: p.qr_used || p.acct_gen != acct_gen,
            })
    }

    /// `denyKey`: denies `sign_pub` without a queued request (a denied phone admission).
    pub(crate) fn deny_key(
        &self,
        sign_pub: &str,
        who: DenySubject,
        now: i64,
    ) -> Result<(), String> {
        if sign_pub.is_empty() {
            return Ok(());
        }
        let mut st = self.lock();
        st.prune(now);
        st.deny(sign_pub, who, now);
        self.save(&st)
    }

    /// `remove`: drops a request; `deny` also refuses its key ([`State::deny`]).
    pub(crate) fn remove(&self, p: &Pending, deny: bool, now: i64) -> Result<(), String> {
        let mut st = self.lock();
        if let Some(list) = &mut st.book.list {
            list.retain(|x| x.sign_pub != p.sign_pub);
        }
        if deny {
            st.prune(now);
            let who = DenySubject {
                id: p.id.clone(),
                fingerprint: p.fingerprint.clone(),
                name: p.name.clone(),
                noise_pub: p
                    .card
                    .as_ref()
                    .map(|c| c.c.noise_pub.clone())
                    .unwrap_or_default(),
            };
            st.deny(&p.sign_pub, who, now);
        }
        self.save(&st)?;
        st.publish();
        Ok(())
    }

    /// `clearAll`: every request and denial goes; the number of requests there were.
    pub(crate) fn clear_all(&self) -> Result<usize, String> {
        let mut st = self.lock();
        let n = st.list().len();
        if n == 0 && st.book.denied.is_empty() && st.book.deny_meta.is_empty() {
            return Ok(0);
        }
        st.book.list = None;
        st.book.denied.clear();
        st.book.deny_meta.clear();
        self.save(&st)?;
        st.publish();
        Ok(n)
    }

    /// The watch of `watchPending`: a key, the stream of lines and the first line; at most eight at once.
    pub(crate) fn watch(&self, now: i64) -> Result<Watch, String> {
        let mut st = self.lock();
        if st.watchers.len() >= MAX_WATCHERS {
            return Err(TOO_MANY_WATCHERS.into());
        }
        st.prune(now);
        let (tx, rx) = mpsc::channel(WATCH_BACKLOG);
        let key = st.next_watcher;
        st.next_watcher += 1;
        st.watchers.insert(key, tx);
        let first = pending_json_line(st.list());
        Ok((key, rx, first))
    }

    /// Ends watch `key`.
    pub(crate) fn unwatch(&self, key: u64) {
        self.lock().watchers.remove(&key);
    }
}

/// `clampQRTTL`, in milliseconds.
pub(crate) fn clamp_qr_ttl(ttl_ms: i64) -> i64 {
    if ttl_ms <= 0 {
        DEFAULT_QR_TTL_MS
    } else {
        ttl_ms.clamp(MIN_QR_TTL_MS, MAX_QR_TTL_MS)
    }
}

/// `randomToken128`: 16 random bytes, base64url.
pub(crate) fn random_token128() -> Result<String, String> {
    let mut raw = [0u8; 16];
    fill_random(&mut raw).map_err(|e| e.to_string())?;
    Ok(b64::encode(&raw))
}

/// `randomVerifyCode6`: a uniform number below one million as `"%03d %03d"`.
pub(crate) fn random_verify_code6() -> Result<String, String> {
    // The largest multiple of 10^6 below 2^32: values at or above it are drawn again, so every code is as likely.
    const ZONE: u32 = 4_294_000_000;
    loop {
        let mut b = [0u8; 4];
        fill_random(&mut b).map_err(|e| e.to_string())?;
        let n = u32::from_be_bytes(b);
        if n < ZONE {
            let v = n % 1_000_000;
            return Ok(format!("{:03} {:03}", v / 1000, v % 1000));
        }
    }
}

/// `sanitizeDeviceOS`: lower case, only `a-z0-9-_.`, at most 32 bytes.
pub(crate) fn sanitize_device_os(raw: &str) -> String {
    raw.trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'))
        .take(32)
        .collect()
}

/// Go's `net.SplitHostPort`, for the host it yields (`None` on any of its errors).
fn split_host(hostport: &str) -> Option<&str> {
    let i = hostport.rfind(':')?;
    let (mut j, mut k) = (0, 0);
    let host = if hostport.starts_with('[') {
        let end = hostport.find(']')?;
        if end + 1 != i {
            return None;
        }
        j = 1;
        k = end + 1;
        &hostport[1..end]
    } else {
        let h = &hostport[..i];
        if h.contains(':') {
            return None;
        }
        h
    };
    if hostport[j..].contains('[') || hostport[k..].contains(']') {
        return None;
    }
    Some(host)
}

/// `sanitizeIPRegion`: the host of a `host:port` (or the text as it is), without control characters, cut once it
/// reaches 64 bytes, trimmed.
pub(crate) fn sanitize_ip_region(raw: &str) -> String {
    let mut raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    if let Some(h) = split_host(raw).filter(|h| !h.is_empty()) {
        raw = h;
    }
    let mut out = String::new();
    for c in raw.chars() {
        if c.is_control() {
            continue;
        }
        out.push(c);
        if out.len() >= 64 {
            break;
        }
    }
    out.trim().to_owned()
}

/// `sanitizePendingViews`: the requests without their card or assertion hash.
pub(crate) fn sanitize_pending_views(list: &[Pending]) -> Vec<PendingView> {
    list.iter().map(pending_view).collect()
}

/// One request's `PendingView`.
pub(crate) fn pending_view(p: &Pending) -> PendingView {
    PendingView {
        id: p.id.clone(),
        fingerprint: p.fingerprint.clone(),
        name: p.name.clone(),
        node_id: p.node_id.clone(),
        email: p.email.clone(),
        at: p.at,
        expires_at: p.at.wrapping_add(PENDING_TTL_MS),
    }
}

/// `pendingJSONLine`: one `account-pending` watch line.
pub(crate) fn pending_json_line(list: &[Pending]) -> Vec<u8> {
    pending_watch_line(&sanitize_pending_views(list))
}

/// Go's `strings.ToUpper`: each rune's simple upper case (a rune whose upper case is several runes stays).
fn go_upper(s: &str) -> String {
    s.chars()
        .map(|c| {
            let mut u = c.to_uppercase();
            match (u.next(), u.next()) {
                (Some(x), None) => x,
                _ => c,
            }
        })
        .collect()
}

/// `NormalizeFingerprint`: no spaces, upper case.
pub(crate) fn normalize_fingerprint(s: &str) -> String {
    go_upper(&s.trim().replace(' ', ""))
}

/// `MatchPending`: the request a full fingerprint names, or the one request an 8-character id names.
pub(crate) fn match_pending(list: &[Pending], arg: &str) -> Result<Pending, String> {
    let want = normalize_fingerprint(arg);
    let hits: Vec<&Pending> = list
        .iter()
        .filter(|p| {
            let fp = normalize_fingerprint(&p.fingerprint);
            (want.len() == fp.len() && want == fp) || (want.len() == 8 && fp.starts_with(&want))
        })
        .collect();
    let q = go_quote(arg.as_bytes());
    match hits.len() {
        1 => Ok(hits[0].clone()),
        n if n > 1 => Err(format!(
            "{n} pending requests match {q}; give the full fingerprint"
        )),
        _ if want.len() != 8 && want.len() != 40 => {
            Err("give the request id (8 characters) or the full fingerprint (40)".into())
        }
        _ => Err(format!("no pending request matches {q}")),
    }
}
