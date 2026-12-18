//! The pending book (`pending.json`): account joins queued on a locked mesh, keys denied for 24 hours, the QR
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

use goat2_pen_proto::control::answers::{PendingView, pending_watch_line};
use goat2_pen_proto::control::go_quote;
use goat2_pen_proto::identity::fill_random;
use goat2_pen_proto::mesh::b64;
use goat2_pen_store::dirs::Home;
use goat2_pen_store::pending::{Pending, PendingBook as StoredBook};
use tokio::sync::mpsc;

/// `MaxPending`: queued requests kept (the oldest dropped).
pub(crate) const MAX_PENDING: usize = 32;
/// `PendingTTL`: how long a request stays.
pub(crate) const PENDING_TTL_MS: i64 = 24 * 60 * 60 * 1000;
/// `DenyTTL`: how long `deny` refuses a key.
pub(crate) const DENY_TTL_MS: i64 = 24 * 60 * 60 * 1000;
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
/// The refusals `checkAssertion` and `refreshQRForNoise` share for a denied key.
pub(crate) const DENIED: &str = "a member denied this machine; it may ask again after 24 hours";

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

    /// Whether `sign_pub` is denied at `now`.
    pub(crate) fn denied(&self, sign_pub: &str, now: i64) -> bool {
        self.book
            .denied
            .iter()
            .any(|(k, until)| k == sign_pub && now < *until)
    }

    /// `pruneLocked`: requests past their TTL and expired denials go.
    pub(crate) fn prune(&mut self, now: i64) {
        if let Some(list) = &mut self.book.list {
            list.retain(|p| now.saturating_sub(p.at) < PENDING_TTL_MS);
        }
        self.book.denied.retain(|(_, until)| now < *until);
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

    fn set_denied(&mut self, key: &str, until: i64) {
        let d = &mut self.book.denied;
        d.retain(|(k, _)| k != key);
        d.push((key.to_owned(), until));
        // Go writes a map: its keys sorted.
        d.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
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
        self.add_with_qr(p, now, false)
    }

    /// `addWithQR`: `add`, counted against the QR rate limit when `rate_limit_qr`.
    pub(crate) fn add_with_qr(
        &self,
        p: Pending,
        now: i64,
        rate_limit_qr: bool,
    ) -> Result<(), String> {
        let mut st = self.lock();
        st.prune(now);
        if rate_limit_qr {
            st.allow_qr_issue(now)?;
        }
        let list = st.book.list.get_or_insert_with(Vec::new);
        list.retain(|x| x.sign_pub != p.sign_pub);
        list.push(p);
        list.sort_by_key(|x| x.at);
        if list.len() > MAX_PENDING {
            let extra = list.len() - MAX_PENDING;
            list.drain(..extra);
        }
        self.save(&st)?;
        st.publish();
        Ok(())
    }

    /// `refreshQRForNoise`: rotates the QR challenge and verify code of the queued machine whose Noise key is
    /// `noise_pub`, after `check` accepted its request; a failed save keeps the old challenge.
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
        next.qr_challenge = challenge;
        next.qr_expires_at = now.saturating_add(clamp_qr_ttl(ttl_ms));
        next.qr_used = false;
        next.verify_code = code;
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
                p.qr_challenge.clear();
                p.verify_code.clear();
                p.qr_expires_at = 0;
                p.qr_used = true;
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

    /// `denyKey`: a 24-hour denial of `sign_pub` without a queued request (a denied phone admission).
    #[allow(
        dead_code,
        reason = "the local part's phone admissions call it once connected"
    )]
    pub(crate) fn deny_key(&self, sign_pub: &str, now: i64) -> Result<(), String> {
        if sign_pub.is_empty() {
            return Ok(());
        }
        let mut st = self.lock();
        st.prune(now);
        st.set_denied(sign_pub, now.saturating_add(DENY_TTL_MS));
        self.save(&st)
    }

    /// `remove`: drops a request; `deny` also refuses its key for 24 hours.
    pub(crate) fn remove(&self, p: &Pending, deny: bool, now: i64) -> Result<(), String> {
        let mut st = self.lock();
        if let Some(list) = &mut st.book.list {
            list.retain(|x| x.sign_pub != p.sign_pub);
        }
        if deny {
            st.set_denied(&p.sign_pub, now.saturating_add(DENY_TTL_MS));
        }
        self.save(&st)?;
        st.publish();
        Ok(())
    }

    /// `clearAll`: every request and denial goes; the number of requests there were.
    #[allow(
        dead_code,
        reason = "the joiner's account deletion calls it once connected"
    )]
    pub(crate) fn clear_all(&self) -> Result<usize, String> {
        let mut st = self.lock();
        let n = st.list().len();
        if n == 0 && st.book.denied.is_empty() {
            return Ok(0);
        }
        st.book.list = None;
        st.book.denied.clear();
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
