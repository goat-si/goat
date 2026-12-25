//! Device login flights and the sign-in fence (`pen/internal/daemon/login_flight.go`, all of it).
//!
//! The login service hands a device code's token out once. Every completion of one code joins one flight, and the
//! flight's outcome is kept for the code's lifetime, so no caller polls a code this daemon already redeemed (#4131).
//! A sign-out or an account deletion fences every sign-in started before it (#5558): a code completes only when this
//! daemon started it since the last fence. The started codes are kept, hashed, in `login-starts.json`.
//!
//! One mutex guards the fence, the started codes and the flights, as Go's `deviceLoginFlights.mu` does: `acquire`
//! checks that the code was started since the last fence and creates its flight in the same hold `forget` takes, so no
//! completion passes the check and then starts its flight after a fence. A flight's own fields are only read or written
//! while that mutex is held. The mutex is never held across an await.
//!
//! Owner: lane P2-G (account), part `joiner`.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_pen_net::clock::Cancel;
use goat2_pen_proto::strictjson::Value;
use goat2_pen_store::dirs::Home;
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use tokio::time::Instant;

use super::login::AccountLoginResult;
use super::seams::LoginErr;
use crate::account::client::{INTENT_FLEET_RESET, Sentinel};
use goat2_pen_proto::control::Secret;

/// `deviceLoginMemo`: how long a finished flight's outcome is kept (the service's device code lifetime).
pub(crate) const DEVICE_LOGIN_MEMO_MS: i64 = 10 * 60 * 1000;
/// `deviceLoginFlightCap`: the codes kept at once; the oldest finished one goes first.
pub(crate) const DEVICE_LOGIN_FLIGHT_CAP: usize = 16;
/// `loginStartsFile`.
pub(crate) const LOGIN_STARTS_FILE: &str = "login-starts.json";
/// `loginStartCap`: the started codes kept at once; the one expiring first goes first.
pub(crate) const LOGIN_START_CAP: usize = 64;
/// `loginStartGrace`: a started code is kept a little past the service's lifetime for it.
pub(crate) const LOGIN_START_GRACE_MS: i64 = 60 * 1000;
/// `loginStartDefaultLife`: a code's lifetime when the service names none.
pub(crate) const LOGIN_START_DEFAULT_LIFE_MS: i64 = 600 * 1000;
/// `errLoginFlightForgotten`.
pub(crate) use crate::account::local::ERR_LOGIN_FLIGHT_FORGOTTEN as FORGOTTEN;

/// A flight's mutable fields (`deviceLoginFlight`), guarded by the flights' mutex.
#[derive(Default)]
struct FlightData {
    finished: bool,
    res: AccountLoginResult,
    err: Option<LoginErr>,
    /// The outcome is final for this code (redeemed, or the service ended the code); others may run again.
    kept: bool,
    forgotten: bool,
    expires_ms: i64,
    cancel: Option<Cancel>,
}

/// One flight. `done` turns true once its outcome is set (Go's closed `done` channel).
pub(crate) struct Flight {
    data: Mutex<FlightData>,
    done: watch::Sender<bool>,
}

impl Flight {
    fn new() -> Arc<Self> {
        Arc::new(Flight {
            data: Mutex::new(FlightData::default()),
            done: watch::channel(false).0,
        })
    }

    /// Only while the flights' mutex is held.
    fn data(&self) -> MutexGuard<'_, FlightData> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn wait_done(&self) {
        let mut rx = self.done.subscribe();
        let _ = rx.wait_for(|d| *d).await;
    }
}

#[derive(Default)]
struct State {
    /// This process's fences (`forget`).
    fence: u64,
    /// The codes this daemon started since the last fence, by `loginStartKey`, with their expiry (ms).
    started: HashMap<[u8; 32], i64>,
    /// The started codes whose sign-in is a fleet reset; the others are ordinary.
    resets: HashSet<[u8; 32]>,
    flights: HashMap<[u8; 32], Arc<Flight>>,
}

/// `deviceLoginFlights`.
pub(crate) struct Flights {
    /// None in tests without state (Go's nil store).
    home: Option<Home>,
    state: Mutex<State>,
}

impl std::fmt::Debug for Flights {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Flights").finish_non_exhaustive()
    }
}

/// `deviceLoginKey`: one device code of one login service and provider; the code itself is never kept.
pub(crate) fn device_login_key(login_url: &str, provider: &str, code: &str) -> [u8; 32] {
    Sha256::digest(format!("{login_url}\u{0}{provider}\u{0}{code}").as_bytes()).into()
}

/// `loginStartKey`: the code alone, so the login URL or provider spelling of a completion cannot make it look unknown.
pub(crate) fn login_start_key(code: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"goat2-pen-login-start\0");
    h.update(code.as_bytes());
    h.finalize().into()
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 15) as usize] as char);
    }
    out
}

/// Go's `hex.DecodeString` for a 32-byte digest (either case).
fn unhex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let mut out = [0; 32];
    for (i, pair) in s.as_bytes().chunks_exact(2).enumerate() {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out[i] = (hi * 16 + lo) as u8;
    }
    Some(out)
}

/// The entries of a `loginStartsWire` read as json.Unmarshal reads them: `codes` an array (or null), each entry's
/// `key` and `intent` strings and `expiresAtMs` an integer; anything else is a decode error for the whole file.
fn read_starts(v: &Value) -> Result<Vec<(String, i64, String)>, String> {
    let Value::Object(members) = v else {
        return match v {
            Value::Null => Ok(Vec::new()),
            _ => Err("json: cannot unmarshal into Go value of type daemon.loginStartsWire".into()),
        };
    };
    let mut out = Vec::new();
    for (k, list) in members {
        if !k.eq_ignore_ascii_case("codes") {
            continue;
        }
        out.clear();
        match list {
            Value::Null => {}
            Value::Array(items) => {
                for item in items {
                    let mut key = String::new();
                    let mut intent = String::new();
                    let mut at = 0i64;
                    match item {
                        Value::Null => {}
                        Value::Object(fields) => {
                            for (name, val) in fields {
                                if name.eq_ignore_ascii_case("key") {
                                    match val {
                                        Value::String(s) => key.clone_from(s),
                                        Value::Null => {}
                                        _ => return Err("json: key is not a string".into()),
                                    }
                                } else if name.eq_ignore_ascii_case("intent") {
                                    match val {
                                        Value::String(s) => intent.clone_from(s),
                                        Value::Null => {}
                                        _ => return Err("json: intent is not a string".into()),
                                    }
                                } else if name.eq_ignore_ascii_case("expiresAtMs") {
                                    match val {
                                        Value::Number(n) => {
                                            at = n.parse().map_err(|_| {
                                                "json: expiresAtMs is not an int64".to_owned()
                                            })?;
                                        }
                                        Value::Null => {}
                                        _ => return Err("json: expiresAtMs is not a number".into()),
                                    }
                                }
                            }
                        }
                        _ => return Err("json: a code is not an object".into()),
                    }
                    out.push((key, at, intent));
                }
            }
            _ => return Err("json: codes is not an array".into()),
        }
    }
    Ok(out)
}

impl Flights {
    /// `loadStarts`: the codes started before this process (a restart in the middle of a sign-in). A missing file
    /// means none; an unreadable one is reported and also means none, so those codes fail closed.
    pub(crate) fn load(home: Option<Home>, now_ms: i64, log: &dyn Fn(&str)) -> Self {
        let mut st = State::default();
        if let Some(h) = &home {
            let read = h
                .read_json(LOGIN_STARTS_FILE)
                .map_err(|e| e.to_string())
                .and_then(|v| v.map(|v| read_starts(&v)).transpose());
            match read {
                Ok(codes) => {
                    for (key, at, intent) in codes.unwrap_or_default() {
                        if let Some(k) = unhex32(&key)
                            && now_ms < at
                            && st.started.len() < LOGIN_START_CAP
                        {
                            st.started.insert(k, at);
                            if intent == INTENT_FLEET_RESET {
                                st.resets.insert(k);
                            }
                        }
                    }
                }
                Err(e) => log(&format!(
                    "{LOGIN_STARTS_FILE} unreadable, sign-ins started before this restart cannot finish: {e}"
                )),
            }
        }
        Flights {
            home,
            state: Mutex::new(st),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `fenceNow`: read before a sign-in asks the login service for a code.
    pub(crate) fn fence_now(&self) -> u64 {
        self.lock().fence
    }

    /// `noteStart`: records a code this daemon started under `fence`, expiring at `expires_ms`. A fence since then
    /// ends the sign-in ([`FORGOTTEN`], nothing recorded). A failed write is returned with the code recorded in memory:
    /// it completes in this process, and after a restart it fails closed.
    pub(crate) fn note_start(
        &self,
        code: &str,
        fence: u64,
        expires_ms: i64,
        now_ms: i64,
    ) -> Result<(), LoginErr> {
        self.note_start_for(code, false, fence, expires_ms, now_ms)
    }

    /// `intentOf`: whether the started code `start` signs in for a fleet reset; `None` when it was not started here since
    /// the last fence.
    pub(crate) fn started_reset(&self, start: &[u8; 32]) -> Option<bool> {
        let st = self.lock();
        st.started
            .contains_key(start)
            .then(|| st.resets.contains(start))
    }

    /// `noteStartFor`: [`Flights::note_start`] for a sign-in that may be a fleet reset's.
    pub(crate) fn note_start_for(
        &self,
        code: &str,
        reset: bool,
        fence: u64,
        expires_ms: i64,
        now_ms: i64,
    ) -> Result<(), LoginErr> {
        let mut st = self.lock();
        if st.fence != fence {
            return Err(LoginErr::Forgotten);
        }
        st.started.retain(|_, at| now_ms < *at);
        while st.started.len() >= LOGIN_START_CAP {
            let Some(first) = st
                .started
                .iter()
                .min_by_key(|(_, at)| **at)
                .map(|(k, _)| *k)
            else {
                break;
            };
            st.started.remove(&first);
        }
        let key = login_start_key(code);
        st.started.insert(key, expires_ms);
        let State {
            started, resets, ..
        } = &mut *st;
        resets.retain(|k| *k != key && started.contains_key(k));
        if reset {
            resets.insert(key);
        }
        self.persist_starts_locked(&st).map_err(LoginErr::Other)
    }

    /// `persistStartsLocked`: the digests and expiries, earliest expiry first, as Go's `WriteJSON` writes them.
    fn persist_starts_locked(&self, st: &State) -> Result<(), String> {
        let Some(home) = &self.home else {
            return Ok(());
        };
        let mut codes: Vec<(&[u8; 32], i64)> = st.started.iter().map(|(k, at)| (k, *at)).collect();
        codes.sort_by_key(|(_, at)| *at);
        let list = codes
            .into_iter()
            .map(|(k, at)| {
                let mut m = vec![
                    ("key".into(), Value::str(hex(k))),
                    ("expiresAtMs".into(), Value::int(at)),
                ];
                if st.resets.contains(k) {
                    m.push(("intent".into(), Value::str(INTENT_FLEET_RESET)));
                }
                Value::Object(m)
            })
            .collect();
        let v = Value::Object(vec![("codes".into(), Value::Array(list))]);
        home.write_json(LOGIN_STARTS_FILE, &v, 0o600)
            .map_err(|e| e.to_string())
    }

    /// Whether `code` was started since the last fence and has not expired (tests and diagnostics).
    pub(crate) fn started(&self, code: &str, now_ms: i64) -> bool {
        self.lock()
            .started
            .get(&login_start_key(code))
            .is_some_and(|at| now_ms < *at)
    }

    /// `acquire`: the flight for `key` and whether the caller leads it. A finished flight that is not kept is replaced
    /// by a new one the caller leads. A code this daemon did not start since the last fence gets no flight.
    fn acquire(
        &self,
        key: [u8; 32],
        start: [u8; 32],
        now_ms: i64,
    ) -> Result<(Arc<Flight>, bool), LoginErr> {
        let mut st = self.lock();
        if st.started.get(&start).is_none_or(|at| now_ms >= *at) {
            return Err(LoginErr::Forgotten);
        }
        st.flights.retain(|_, f| {
            let d = f.data();
            !(d.finished && (!d.kept || now_ms >= d.expires_ms))
        });
        if let Some(f) = st.flights.get(&key) {
            return Ok((Arc::clone(f), false));
        }
        while st.flights.len() >= DEVICE_LOGIN_FLIGHT_CAP {
            let oldest = st
                .flights
                .iter()
                .filter_map(|(k, f)| {
                    let d = f.data();
                    d.finished.then_some((*k, d.expires_ms))
                })
                .min_by_key(|(_, at)| *at);
            let Some((k, _)) = oldest else {
                break; // every kept code is still polling; let this one through unshared
            };
            st.flights.remove(&k);
        }
        let f = Flight::new();
        st.flights.insert(key, Arc::clone(&f));
        Ok((f, true))
    }

    /// `attachCancel`: false (and the flight cancelled) when a fence already marked it.
    fn attach_cancel(&self, f: &Flight, cancel: &Cancel) -> bool {
        let _st = self.lock();
        let mut d = f.data();
        if d.forgotten {
            drop(d);
            drop(_st);
            cancel.cancel();
            return false;
        }
        d.cancel = Some(cancel.clone());
        true
    }

    /// `wasForgotten`.
    fn was_forgotten(&self, f: &Flight) -> bool {
        let _st = self.lock();
        f.data().forgotten
    }

    /// `finish`: the outcome, kept for [`DEVICE_LOGIN_MEMO_MS`]; a forgotten flight keeps the fence's error.
    fn finish(
        &self,
        f: &Flight,
        mut res: AccountLoginResult,
        mut err: Option<LoginErr>,
        mut kept: bool,
        now_ms: i64,
    ) {
        // The codes of the call that led are not kept: each waiter gets its own back (completeDeviceOnce).
        res.device_code = Secret::default();
        res.user_code = Secret::default();
        res.verification_uri.clear();
        let _st = self.lock();
        let mut d = f.data();
        if d.forgotten {
            err = Some(LoginErr::Forgotten);
            // Kept for the memo so a late callback or poll for the same code cannot lead a new flight and sign the
            // node back in after a sign-out or deletion.
            kept = true;
        }
        d.res = res;
        d.err = err;
        d.kept = kept;
        d.expires_ms = now_ms + DEVICE_LOGIN_MEMO_MS;
        d.cancel = None;
        d.finished = true;
        drop(d);
        f.done.send_replace(true);
    }

    /// `forget`: the fence of a sign-out or an account deletion. It ends every code started so far (on disk first, so a
    /// restart keeps the fence), drops every finished outcome that is not forgotten, and marks and cancels every flight
    /// still polling. The fence holds in this process whatever the disk says; an error means it may not hold after a
    /// restart.
    pub(crate) fn forget(&self) -> Result<(), String> {
        let mut st = self.lock();
        st.fence = st.fence.wrapping_add(1);
        st.started.clear();
        st.resets.clear();
        let mut persist_err = None;
        if let Some(home) = &self.home
            && let Err(write_err) = self.persist_starts_locked(&st)
        {
            // An empty list could not be written: no list at all fences the same.
            match std::fs::remove_file(home.path(LOGIN_STARTS_FILE)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => persist_err = Some(format!("{LOGIN_STARTS_FILE}: {write_err}\n{e}")),
            }
        }
        let mut cancels = Vec::new();
        st.flights.retain(|_, f| {
            let mut d = f.data();
            if d.finished {
                return d.forgotten;
            }
            d.forgotten = true;
            if let Some(c) = d.cancel.take() {
                cancels.push(c);
            }
            true
        });
        drop(st);
        for c in cancels {
            c.cancel();
        }
        persist_err.map_or(Ok(()), Err)
    }
}

/// `keepDeviceLoginOutcome`: whether an outcome is final for its code (redeemed, or ended by the service). A context or
/// transport error before a token is not.
pub(crate) fn keep_device_login_outcome(redeemed: bool, err: Option<&LoginErr>) -> bool {
    let Some(err) = err else {
        return true;
    };
    redeemed || err.is(Sentinel::Expired) || err.is(Sentinel::Denied) || err.is_conflict()
}

/// What a redemption returns: the result, whether the code was redeemed, and the error.
pub(crate) type Redeemed = (AccountLoginResult, bool, Option<LoginErr>);

impl Flights {
    /// `completeDeviceOnce`: runs `redeem` as the one flight for `key`, or waits for the running one and returns its
    /// outcome. A waiter waits until its own `deadline` and leads a new flight (still bound by that deadline) when the
    /// leader stopped without a final outcome. `ctx` is the caller's context; `redeem` gets the flight's, which ends on
    /// `ctx` or a fence, never on the deadline. `fill` completes a waiter's successful result (Go reads
    /// `AccountStatus` there). `now` is the daemon clock in ms.
    // discipline-allow: suppression-reason Go's completeDeviceOnce takes these arguments one by one
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn complete_device_once<R, Fut>(
        &self,
        ctx: &Cancel,
        key: [u8; 32],
        start: [u8; 32],
        pending: AccountLoginResult,
        deadline: Instant,
        now: &(dyn Fn() -> i64 + Send + Sync),
        fill: &(dyn Fn(&mut AccountLoginResult) -> Result<(), LoginErr> + Send + Sync),
        redeem: R,
    ) -> (AccountLoginResult, Option<LoginErr>)
    where
        R: Fn(Cancel) -> Fut,
        Fut: Future<Output = Redeemed>,
    {
        loop {
            let (f, lead) = match self.acquire(key, start, now()) {
                Ok(x) => x,
                Err(e) => return (pending, Some(e)),
            };
            if lead {
                let flight_ctx = ctx.child();
                if !self.attach_cancel(&f, &flight_ctx) {
                    self.finish(&f, pending.clone(), Some(LoginErr::Forgotten), false, now());
                    return (pending, Some(LoginErr::Forgotten));
                }
                let (res, redeemed, mut err) = redeem(flight_ctx.clone()).await;
                flight_ctx.cancel();
                if self.was_forgotten(&f) {
                    err = Some(LoginErr::Forgotten);
                }
                let kept = keep_device_login_outcome(redeemed, err.as_ref());
                self.finish(&f, res.clone(), err.clone(), kept, now());
                return (res, err);
            }
            let waited = tokio::select! {
                () = f.wait_done() => None,
                () = ctx.cancelled() => Some(LoginErr::Canceled),
                () = tokio::time::sleep_until(deadline) => Some(LoginErr::DeadlineExceeded),
            };
            if let Some(e) = waited {
                return (pending, Some(e));
            }
            if self.was_forgotten(&f) {
                return (pending, Some(LoginErr::Forgotten));
            }
            let (mut res, err, kept) = {
                let _st = self.lock();
                let d = f.data();
                (d.res.clone(), d.err.clone(), d.kept)
            };
            let wait_alive = !ctx.is_cancelled() && Instant::now() < deadline;
            if !kept && wait_alive && err.as_ref().is_some_and(LoginErr::is_context) {
                continue;
            }
            res.device_code.clone_from(&pending.device_code);
            res.user_code.clone_from(&pending.user_code);
            res.verification_uri.clone_from(&pending.verification_uri);
            res.interval = pending.interval;
            res.expires_in = pending.expires_in;
            res.expires_at = pending.expires_at;
            if err.is_none()
                && let Err(e) = fill(&mut res)
            {
                return (res, Some(e));
            }
            return (res, err);
        }
    }
}
