//! The code join rendezvous on the relays (contract "Code join", v1.17 "Through a relay"): while its host keeps it open
//! (`join.code.relay`), this node holds an uplink on each of its relays under an identity derived from a label both
//! machines compute; every client socket there first gets `{"t":"code-join-node","node","noisePub"}` and then carries
//! an ordinary code join session to this node (anything else is refused, P2-D's `Facts::rendezvous`). The joiner finds
//! the rendezvous on its own relays (`code_join_via_relay`).
//!
//! A rendezvous socket is handed to P2-D's accept queue wrapped as a [`RendezvousConn`]: its `peer_key` is
//! [`RENDEZVOUS_PEER_KEY`] (one source for the pre-hello cap, as Go's `PeerKey`), it holds its run's place (a closed
//! run's uplinks end with its last session), and [`code_join_path_ok`] finds its run by the link. Integrator hand-off
//! (P2-D, `sessions/accept.rs`): set `Facts::rendezvous` to `conn.peer_key().as_deref() == Some(RENDEZVOUS_PEER_KEY)`
//! (no direct-listener key is ever that word), so a rendezvous admits code joins only.
//!
//! Ports `pen/internal/daemon/codejoin_relay.go` (all of it) and `accept.go:116-119`.
//!
//! Owner: lane P2-G (account), part `codes`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::{BoxConn, Conn, Link, LinkError, close_code};
use goat2_pen_net::direct::DIRECT_LABEL;
use goat2_pen_net::socket::{DialOptions, NetEnv, dial};
use goat2_pen_net::uplink::{AcceptQueue, Uplink, UplinkOptions};
use goat2_pen_proto::control::go_quote;
use goat2_pen_proto::control::godecode::{GoDecode as _, GoStruct, decode_struct};
use goat2_pen_proto::control::goencode::marshal;
use goat2_pen_proto::control::gojson::{self, Value};
use goat2_pen_proto::control::reply::RendezvousResult;
use goat2_pen_proto::identity::{
    PenIdentity, decode_b64url, encode_b64url, node_id, valid_node_id,
};
use goat2_pen_proto::wire::relay_origin;
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::bound::ERR_ACCOUNT_DELETING;
use super::joins::{MAX_PRE_HELLO, MAX_READY};
use super::validate::rendezvous_label;
use crate::account::Account;

/// `rendezvousDomain`.
pub(crate) const RENDEZVOUS_DOMAIN: &str = "goat-pen/1 code-join rendezvous";
/// `rendezvousInfoTimeout`.
pub(crate) const INFO_TIMEOUT: Duration = Duration::from_secs(5);
/// `rendezvousDialTimeout`.
pub(crate) const DIAL_TIMEOUT: Duration = Duration::from_secs(15);
/// `maxRendezvousRelays`.
pub(crate) const MAX_RELAYS: usize = 8;
/// `rendezvousUpWait`.
pub(crate) const UP_WAIT: Duration = Duration::from_secs(5);
/// `rendezvousInfoType`.
pub(crate) const INFO_TYPE: &str = "code-join-node";
/// `rendezvousConn.PeerKey`: the one source every rendezvous socket counts as.
pub const RENDEZVOUS_PEER_KEY: &str = "rendezvous";

/// `rendezvousIdentity`: the uplink identity of `label` (only its signing key is used).
pub(crate) fn rendezvous_identity(label: &str) -> Result<PenIdentity, String> {
    let digest = |prefix: &str| -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(prefix.as_bytes());
        h.update([0u8]);
        h.update(label.as_bytes());
        h.finalize().into()
    };
    let sign = digest(RENDEZVOUS_DOMAIN);
    let noise = digest(&format!("{RENDEZVOUS_DOMAIN} noise"));
    PenIdentity::from_seeds(sign, noise).map_err(|e| e.to_string())
}

/// `rendezvousRelays`: this node's relays (configured, learned) and, when it is eligible for recovery, the list's
/// others, each origin once, at most 8. A standby relay is among them only while the node itself is on it.
pub(crate) fn rendezvous_relays(acct: &Account) -> Vec<String> {
    let all = match acct.hooks().links() {
        Some(l) => {
            let p = l.relay_plan(&acct.core);
            let mut v = p.mesh();
            v.extend(p.fallback);
            if !l.standby_open() {
                v.retain(|u| !acct.core.stands_by(u));
            }
            v
        }
        None => acct.core.config().relay_list(),
    };
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for u in all {
        let Ok(o) = relay_origin(&u) else {
            continue;
        };
        if seen.contains(&o) {
            continue;
        }
        seen.push(o);
        out.push(u);
        if out.len() == MAX_RELAYS {
            break;
        }
    }
    out
}

/// One open rendezvous (`rendezvousRun`).
pub(crate) struct Run {
    label: String,
    stop: Cancel,
    relays: usize,
    st: Mutex<RunState>,
}

struct RunState {
    until: Instant,
    open: bool,
    active: usize,
    up: bool,
}

impl Run {
    fn lock(&self) -> MutexGuard<'_, RunState> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[derive(Default)]
struct BookState {
    run: Option<Arc<Run>>,
    /// The rendezvous links handed to P2-D, by address, and their runs.
    conns: HashMap<usize, Weak<Run>>,
}

/// `rendezvousBook`. Lock order: the book, then a run.
#[derive(Default)]
pub(crate) struct Rendezvous {
    st: Mutex<BookState>,
}

impl std::fmt::Debug for Rendezvous {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let st = self.lock();
        f.debug_struct("Rendezvous")
            .field("open", &st.run.as_ref().map(|r| r.label.len()))
            .finish_non_exhaustive()
    }
}

impl Rendezvous {
    fn lock(&self) -> MutexGuard<'_, BookState> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `accepting`: `run` still admits code joins.
    fn accepting(st: &BookState, run: &Arc<Run>) -> bool {
        run.lock().open && st.run.as_ref().is_some_and(|r| Arc::ptr_eq(r, run))
    }

    /// `closeLocked`: `run` admits nothing more; its uplinks end now or with its last session.
    fn close_locked(st: &mut BookState, run: &Arc<Run>) {
        let mut rs = run.lock();
        rs.open = false;
        if st.run.as_ref().is_some_and(|r| Arc::ptr_eq(r, run)) {
            st.run = None;
        }
        if rs.active == 0 {
            run.stop.cancel();
        }
    }

    /// Ends one session's hold on `run` (the deferred half of `handleRendezvousOpen`).
    fn leave(&self, run: &Arc<Run>) {
        let _st = self.lock();
        let mut rs = run.lock();
        rs.active = rs.active.saturating_sub(1);
        if !rs.open && rs.active == 0 {
            run.stop.cancel();
        }
    }

    /// Closes the open rendezvous, if any (the daemon stops, an empty label).
    pub(crate) fn close(&self) {
        let mut st = self.lock();
        if let Some(run) = st.run.clone() {
            Self::close_locked(&mut st, &run);
        }
    }
}

/// `rendezvousConn`: a socket that came in on a rendezvous, as P2-D's accept loop sees it.
pub(crate) struct RendezvousConn {
    inner: BoxConn,
    run: Arc<Run>,
    acct: Weak<Account>,
}

impl RendezvousConn {
    fn key(&self) -> usize {
        std::ptr::from_ref(self).cast::<()>() as usize
    }
}

fn key_of(conn: &BoxConn) -> usize {
    Arc::as_ptr(conn).cast::<()>() as usize
}

impl Drop for RendezvousConn {
    fn drop(&mut self) {
        if let Some(acct) = self.acct.upgrade() {
            let r = &acct.codes.rendezvous;
            r.lock().conns.remove(&self.key());
            r.leave(&self.run);
        }
    }
}

impl Link for RendezvousConn {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        self.inner.send(p)
    }
    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        self.inner.recv()
    }
    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        self.inner.close(code)
    }
}

impl Conn for RendezvousConn {
    fn set_queue_limit(&self, n: usize) {
        self.inner.set_queue_limit(n);
    }
    fn relay(&self) -> Option<String> {
        self.inner.relay()
    }
    fn sid(&self) -> Option<u32> {
        self.inner.sid()
    }
    fn peer_key(&self) -> Option<String> {
        Some(RENDEZVOUS_PEER_KEY.into())
    }
}

/// `codeJoinPathOK`: a code join may come in on the direct listener, or on a rendezvous that is still open.
pub(crate) fn code_join_path_ok(acct: &Account, conn: &BoxConn) -> bool {
    if conn.peer_key().as_deref() == Some(RENDEZVOUS_PEER_KEY) {
        let st = acct.codes.rendezvous.lock();
        return st
            .conns
            .get(&key_of(conn))
            .and_then(Weak::upgrade)
            .is_some_and(|run| Rendezvous::accepting(&st, &run));
    }
    conn.relay().as_deref() == Some(DIRECT_LABEL)
}

/// `rendezvousInfo`.
#[derive(Default, Serialize)]
struct Info {
    t: String,
    node: String,
    #[serde(rename = "noisePub")]
    noise_pub: String,
}

impl GoStruct for Info {
    const FIELDS: &'static [&'static str] = &["t", "node", "noisePub"];
    fn decode_field(&mut self, index: usize, value: &Value) -> Result<(), gojson::Error> {
        match index {
            0 => self.t.go_decode(value),
            1 => self.node.go_decode(value),
            _ => self.noise_pub.go_decode(value),
        }
    }
}

/// `setRendezvous` (`join.code.relay`): `label` opens the rendezvous or keeps it open another TTL; "" closes it.
pub(crate) async fn set_rendezvous(
    acct: &Arc<Account>,
    label: &str,
) -> Result<RendezvousResult, String> {
    let book = &acct.codes.rendezvous;
    let result = |open: bool, relays: usize, up: bool| RendezvousResult {
        t: "code-join-relay".into(),
        open,
        relays: i64::try_from(relays).unwrap_or(i64::MAX),
        up,
    };
    if label.is_empty() {
        book.close();
        return Ok(result(false, 0, false));
    }
    if !rendezvous_label(label) {
        return Err("join.code.relay: invalid label".into());
    }
    if acct.is_account_deleting() {
        return Err(ERR_ACCOUNT_DELETING.into());
    }
    let mut stopped = acct.core.stop_signal();
    if stopped.is_stopped() {
        return Err("join.code.relay while the daemon is not running".into());
    }
    let ttl = non_zero(
        acct.opts.codes.rendezvous_ttl,
        super::DEFAULT_RENDEZVOUS_TTL,
    );
    let (run, mut up_rx) = {
        let mut st = book.lock();
        if let Some(run) = st.run.clone()
            && run.label == label
        {
            let mut rs = run.lock();
            rs.until = Instant::now() + ttl;
            return Ok(result(true, run.relays, rs.up));
        }
        if let Some(run) = st.run.clone() {
            Rendezvous::close_locked(&mut st, &run);
        }
        let relays = rendezvous_relays(acct);
        if relays.is_empty() {
            return Err("join.code.relay: this node has no relay to meet on".into());
        }
        let id = Arc::new(rendezvous_identity(label)?);
        let run = Arc::new(Run {
            label: label.into(),
            stop: Cancel::new(),
            relays: relays.len(),
            st: Mutex::new(RunState {
                until: Instant::now() + ttl,
                open: true,
                active: 0,
                up: false,
            }),
        });
        st.run = Some(Arc::clone(&run));
        let up_rx = start_run(acct, &run, &id, &relays);
        (run, up_rx)
    };
    acct.core.log(&format!(
        "code join rendezvous open on {} relays",
        run.relays
    ));
    let mut res = result(true, run.relays, false);
    tokio::select! {
        r = up_rx.wait_for(|up| *up) => res.up = r.is_ok(),
        () = tokio::time::sleep(UP_WAIT) => {}
        () = run.stop.cancelled() => {}
        _ = stopped.stopped() => {}
    }
    Ok(res)
}

fn non_zero(d: Duration, default: Duration) -> Duration {
    if d.is_zero() { default } else { d }
}

/// Spawns `run`'s uplinks, its accept loop and its expiry; the receiver turns true once an uplink was up.
fn start_run(
    acct: &Arc<Account>,
    run: &Arc<Run>,
    id: &Arc<PenIdentity>,
    relays: &[String],
) -> watch::Receiver<bool> {
    let codes = &acct.opts.codes;
    let accept = AcceptQueue::with_capacity(MAX_PRE_HELLO + MAX_READY);
    let (up_tx, up_rx) = watch::channel(false);
    let up_tx = Arc::new(up_tx);
    for url in relays {
        let core = Arc::clone(&acct.core);
        let prefix = format!("code join rendezvous {url}: ");
        let weak_run = Arc::downgrade(run);
        let weak_acct = Arc::downgrade(acct);
        let up = Arc::clone(&up_tx);
        let opts = UplinkOptions {
            logf: Some(Arc::new(move |line: &str| {
                core.log(&format!("{prefix}{line}"))
            })),
            replaced_backoff: codes.replaced_backoff,
            replaced_max_backoff: codes.replaced_max_backoff.max(codes.replaced_backoff),
            on_state: Some(Arc::new(move |is_up: bool| {
                if !is_up {
                    return;
                }
                if let (Some(acct), Some(run)) = (weak_acct.upgrade(), weak_run.upgrade()) {
                    let _st = acct.codes.rendezvous.lock();
                    run.lock().up = true;
                }
                up.send_replace(true);
            })),
            ..UplinkOptions::default()
        };
        let u = Uplink::new_into(
            url,
            Arc::clone(id),
            codes.net.clone(),
            opts,
            Arc::clone(&accept),
        );
        let stop = run.stop.clone();
        tokio::spawn(async move {
            u.run(&stop).await;
        });
    }
    let (a, r) = (Arc::downgrade(acct), Arc::clone(run));
    tokio::spawn(async move {
        loop {
            tokio::select! {
                c = accept.accept() => match (c, a.upgrade()) {
                    (Some(c), Some(acct)) => {
                        let r = Arc::clone(&r);
                        tokio::spawn(async move { handle_rendezvous_open(acct, r, c).await });
                    }
                    _ => return,
                },
                () = r.stop.cancelled() => return,
            }
        }
    });
    let (a, r) = (Arc::downgrade(acct), Arc::clone(run));
    let mut stopped = acct.core.stop_signal();
    tokio::spawn(async move {
        tokio::select! {
            () = expire_rendezvous(a.clone(), Arc::clone(&r)) => {}
            _ = stopped.stopped() => {
                // the daemon's context ends every run
                if let Some(acct) = a.upgrade() {
                    let mut st = acct.codes.rendezvous.lock();
                    Rendezvous::close_locked(&mut st, &r);
                }
                r.stop.cancel();
            }
        }
    });
    up_rx
}

/// `expireRendezvous`: closes `run` once its time is up without another `join.code.relay`.
async fn expire_rendezvous(acct: Weak<Account>, run: Arc<Run>) {
    loop {
        let Some(a) = acct.upgrade() else {
            return;
        };
        let wait = {
            let mut st = a.codes.rendezvous.lock();
            let rs = run.lock();
            let now = Instant::now();
            if rs.until <= now || !rs.open {
                let open = rs.open;
                drop(rs);
                if open {
                    Rendezvous::close_locked(&mut st, &run);
                }
                return;
            }
            rs.until - now
        };
        drop(a);
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = run.stop.cancelled() => return,
        }
    }
}

/// `handleRendezvousOpen`: this node's id and Noise key, then the responder handshake (P2-D's), which admits a code
/// join only.
async fn handle_rendezvous_open(acct: Arc<Account>, run: Arc<Run>, c: BoxConn) {
    let admitted = {
        let st = acct.codes.rendezvous.lock();
        let mut rs = run.lock();
        let ok = rs.open && st.run.as_ref().is_some_and(|r| Arc::ptr_eq(r, &run));
        if ok {
            rs.active += 1;
        }
        ok
    };
    if !admitted {
        c.close(close_code::NOT_ADMITTED).await;
        return;
    }
    let conn = Arc::new(RendezvousConn {
        inner: Arc::clone(&c),
        run: Arc::clone(&run),
        acct: Arc::downgrade(&acct),
    });
    let info = Info {
        t: INFO_TYPE.into(),
        node: acct.core.keys().node_id.clone(),
        noise_pub: acct.core.keys().noise_pub.clone(),
    };
    let Ok(info) = marshal(&info) else {
        c.close(close_code::NORMAL).await;
        return;
    };
    if c.send(&info).await.is_err() {
        c.close(close_code::NORMAL).await;
        return;
    }
    let Some(sx) = acct.hooks().sessions().cloned() else {
        c.close(close_code::OFFLINE).await;
        return;
    };
    let key = conn.key();
    acct.codes
        .rendezvous
        .lock()
        .conns
        .insert(key, Arc::downgrade(&run));
    let boxed: BoxConn = conn;
    if !sx.accept_queue().put(Arc::clone(&boxed)).await {
        boxed.close(close_code::OFFLINE).await;
    }
}

/// One relay's answer at the rendezvous.
async fn meet_on(
    env: NetEnv,
    url: String,
    meet: String,
    me: String,
) -> Result<(BoxConn, String, [u8; 32]), String> {
    let conn = dial(&env, &url, &meet, &DialOptions::default())
        .await
        .map_err(|e| e.to_string())?;
    let read = tokio::time::timeout(INFO_TIMEOUT, conn.recv()).await;
    let checked = match read {
        Err(_) => Err("context deadline exceeded".to_owned()),
        Ok(Err(e)) => Err(e.to_string()),
        Ok(Ok(p)) => check_info(&p, &meet, &me),
    };
    match checked {
        Ok((node, noise)) => Ok((conn, node, noise)),
        Err(e) => {
            conn.close(close_code::NORMAL).await;
            Err(e)
        }
    }
}

/// The node a rendezvous socket's first message names (`codejoin_relay.go:339-351`); `me` is this node's id.
fn check_info(p: &[u8], meet: &str, me: &str) -> Result<(String, [u8; 32]), String> {
    const NOT_A_NODE: &str = "the rendezvous answered something that is not a node";
    let mut info = Info::default();
    let ok = p.len() <= 4096
        && gojson::parse(p)
            .and_then(|v| decode_struct(&mut info, &v))
            .is_ok();
    if !ok
        || info.t != INFO_TYPE
        || !valid_node_id(&info.node)
        || info.node == meet
        || info.node == me
    {
        return Err(NOT_A_NODE.into());
    }
    let noise: [u8; 32] = decode_b64url(&info.noise_pub)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| format!("ident: bad key {}", go_quote(info.noise_pub.as_bytes())))?;
    if encode_b64url(&noise) != info.noise_pub {
        return Err("the rendezvous answered a key that is not canonical".into());
    }
    Ok((info.node, noise))
}

/// `codeJoinViaRelay`: the node behind `label`'s rendezvous on this node's relays (all at once, within 15 s); the
/// first socket that names a valid node wins, the others close as they come.
pub(crate) async fn code_join_via_relay(
    acct: &Account,
    label: &str,
) -> Result<(BoxConn, String, [u8; 32]), String> {
    if !rendezvous_label(label) {
        return Err("invalid rendezvous".into());
    }
    let id = rendezvous_identity(label)?;
    let meet = node_id(id.sign_pub());
    let relays = rendezvous_relays(acct);
    if relays.is_empty() {
        return Err("this node has no relay to meet on".into());
    }
    let deadline = Instant::now() + DIAL_TIMEOUT;
    let me = acct.core.keys().node_id.clone();
    let mut tries = JoinSet::new();
    for url in relays {
        let f = meet_on(acct.opts.codes.net.clone(), url, meet.clone(), me.clone());
        tries.spawn(async move { tokio::time::timeout_at(deadline, f).await });
    }
    let mut first_err: Option<String> = None;
    while let Some(r) = tries.join_next().await {
        let r = match r {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err("context deadline exceeded".to_owned()),
            Err(e) => Err(e.to_string()),
        };
        match r {
            Ok(found) => {
                tokio::spawn(async move {
                    while let Some(r) = tries.join_next().await {
                        if let Ok(Ok(Ok((c, _, _)))) = r {
                            c.close(close_code::NORMAL).await;
                        }
                    }
                });
                return Ok(found);
            }
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    Err(format!(
        "no relay reached the other machine's rendezvous ({})",
        first_err.unwrap_or_default()
    ))
}
