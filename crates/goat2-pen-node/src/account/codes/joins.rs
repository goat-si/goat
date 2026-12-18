//! The code join requests this node holds (Go's `codeJoinBook`): reserved at message 1 of a `join-code` session,
//! listed on `join.code.watch` once the joiner said hello, answered by `join.code.answer`, and removed when the
//! session ends. Pre-hello reservations have their own pool (4, at most 1 per source, oldest evicted) so silent
//! callers never starve the requests a person sees (4 ready at most).
//!
//! Ports `pen/internal/daemon/codejoin.go:26-67` (caps, `codeJoinRequest`, `codeJoinBook`, `peerKeyOf`), `:104-288`
//! (`line`, `publish`, `reserveCodeJoin`, `removeCodeJoin`, `answerCodeJoin`, `watchCodeJoins`) and
//! `account_join.go:206-211` (`hasActiveCodeJoins`).
//!
//! Owner: lane P2-G (account), part `codes`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_pen_net::conn::{BoxConn, close_code};
use goat2_pen_proto::control::error_line;
use goat2_pen_proto::control::reply::{
    CodeJoinAnswer, CodeJoinRequest, code_join_answer_line, code_joins_line,
};
use goat2_pen_proto::identity::{encode_b64url, fill_random, fingerprint, valid_node_name};
use tokio::sync::{mpsc, oneshot};

use crate::account::Account;
use crate::control::OpCall;

/// `maxCodeJoinReady`: requests a person sees (hello received) at once.
pub(crate) const MAX_READY: usize = 4;
/// `maxCodeJoinPreHello`: handshakes before their hello, in a pool of their own.
pub(crate) const MAX_PRE_HELLO: usize = 4;
/// `maxCodeJoinPreHelloPerSource`: pre-hello handshakes from one source address.
pub(crate) const MAX_PRE_HELLO_PER_SOURCE: usize = 1;
/// The cap on `join.code.watch` connections (`codejoin.go:255-259`).
pub(crate) const MAX_WATCHERS: usize = 8;
/// One watcher's queue (`codejoin.go:253`).
const WATCH_BACKLOG: usize = 16;

/// Why a code join was not reserved: Go's `errNotAdmitted` (4401) or a close with 4429 (`wire.CodeCaps`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    NotAdmitted,
    Caps,
}

/// One request (`codeJoinRequest`).
struct Request {
    shown: CodeJoinRequest,
    noise: String,
    sign: String,
    source: String,
    seq: u64,
    conn: Option<BoxConn>,
    accepted: bool,
    ready: bool,
    answer: Option<oneshot::Sender<bool>>,
}

#[derive(Default)]
struct State {
    next_seq: u64,
    pending: HashMap<String, Request>,
    watchers: HashMap<u64, mpsc::Sender<Vec<u8>>>,
    next_watcher: u64,
}

/// A watcher's key, its queue and its first line.
type Watcher = (u64, mpsc::Receiver<Vec<u8>>, Vec<u8>);

/// `codeJoinBook`.
#[derive(Default)]
pub(crate) struct CodeJoins {
    st: Mutex<State>,
}

impl std::fmt::Debug for CodeJoins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let st = self.lock();
        f.debug_struct("CodeJoins")
            .field("pending", &st.pending.len())
            .field("watchers", &st.watchers.len())
            .finish()
    }
}

/// A reservation, as the session that made it holds it: its id, its identity in the book and its answer.
#[derive(Debug)]
pub(crate) struct Reservation {
    pub(crate) id: String,
    pub(crate) seq: u64,
    pub(crate) answer: oneshot::Receiver<bool>,
}

/// What a request becomes once its joiner said hello.
pub(crate) struct Hello<'a> {
    pub(crate) sign: &'a str,
    pub(crate) code: String,
    pub(crate) expires_at: i64,
}

impl State {
    /// `line`: the ready requests, by expiry then id.
    fn line(&self) -> Vec<u8> {
        code_joins_line(
            self.pending
                .values()
                .filter(|r| r.ready)
                .map(|r| r.shown.clone())
                .collect(),
        )
    }

    /// `publish`: the list to every watcher; one that is not reading is dropped (its stream ends).
    fn publish(&mut self) {
        let p = self.line();
        self.watchers.retain(|_, tx| tx.try_send(p.clone()).is_ok());
    }

    fn ready_count(&self) -> usize {
        self.pending.values().filter(|r| r.ready).count()
    }
}

fn close_later(conn: BoxConn, code: u16) {
    tokio::spawn(async move { conn.close(code).await });
}

impl CodeJoins {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `reserveCodeJoin` once the node-level checks passed: `key` is the joiner's Noise key (base64url), `source` its
    /// address key ("" when the path names none). Evicted reservations are closed 4429.
    pub(crate) fn reserve(
        &self,
        key: &str,
        name: &str,
        fingerprint: String,
        source: String,
        conn: Option<BoxConn>,
    ) -> Result<Reservation, Refused> {
        let mut raw = [0u8; 12];
        fill_random(&mut raw).map_err(|_| Refused::NotAdmitted)?;
        let mut victims = Vec::new();
        let mut st = self.lock();
        let (mut ready, mut pre) = (0usize, 0usize);
        let mut same = 0usize;
        let mut oldest_same: Option<(u64, String)> = None;
        let mut oldest_pre: Option<(u64, String)> = None;
        for (id, r) in &st.pending {
            if r.noise == key {
                return Err(Refused::NotAdmitted);
            }
            if r.ready {
                ready += 1;
                continue;
            }
            pre += 1;
            if oldest_pre.as_ref().is_none_or(|(s, _)| r.seq < *s) {
                oldest_pre = Some((r.seq, id.clone()));
            }
            if !source.is_empty() && r.source == source {
                same += 1;
                if oldest_same.as_ref().is_none_or(|(s, _)| r.seq < *s) {
                    oldest_same = Some((r.seq, id.clone()));
                }
            }
        }
        if ready >= MAX_READY {
            return Err(Refused::Caps);
        }
        if !source.is_empty()
            && same >= MAX_PRE_HELLO_PER_SOURCE
            && let Some((_, id)) = oldest_same.clone()
        {
            if let Some(v) = st.pending.remove(&id) {
                victims.push(v);
            }
            pre -= 1;
            if oldest_pre.as_ref().map(|(_, i)| i) == Some(&id) {
                oldest_pre = st
                    .pending
                    .iter()
                    .filter(|(_, r)| !r.ready)
                    .min_by_key(|(_, r)| r.seq)
                    .map(|(i, r)| (r.seq, i.clone()));
            }
        }
        if pre >= MAX_PRE_HELLO
            && let Some((_, id)) = oldest_pre
            && let Some(v) = st.pending.remove(&id)
        {
            victims.push(v);
        }
        st.next_seq += 1;
        let seq = st.next_seq;
        let id = encode_b64url(&raw);
        let (tx, rx) = oneshot::channel();
        st.pending.insert(
            id.clone(),
            Request {
                shown: CodeJoinRequest {
                    id: id.clone(),
                    name: name.into(),
                    fingerprint,
                    ..CodeJoinRequest::default()
                },
                noise: key.into(),
                sign: String::new(),
                source,
                seq,
                conn,
                accepted: false,
                ready: false,
                answer: Some(tx),
            },
        );
        drop(st);
        for v in victims {
            if let Some(c) = v.conn {
                close_later(c, close_code::CAPS);
            }
        }
        Ok(Reservation {
            id,
            seq,
            answer: rx,
        })
    }

    /// `removeCodeJoin`: drops the request (if it is still this reservation's); a listed one is published gone.
    pub(crate) fn remove(&self, id: &str, seq: u64) {
        let mut st = self.lock();
        if st.pending.get(id).is_none_or(|r| r.seq != seq) {
            return;
        }
        if let Some(r) = st.pending.remove(id)
            && r.ready
        {
            st.publish();
        }
    }

    /// The hello step of `serveCodeJoin` (`codejoin.go:361-385`): false (the session closes 4429) when the
    /// reservation was evicted or the ready places are full (then it is dropped).
    pub(crate) fn ready(&self, id: &str, seq: u64, hello: Hello<'_>) -> bool {
        let mut st = self.lock();
        if st.pending.get(id).is_none_or(|r| r.seq != seq) {
            return false;
        }
        if st.ready_count() >= MAX_READY {
            st.pending.remove(id);
            return false;
        }
        if let Some(r) = st.pending.get_mut(id) {
            r.sign = hello.sign.into();
            r.shown.code = hello.code.into();
            r.shown.expires_at = hello.expires_at;
            r.ready = true;
        }
        st.publish();
        true
    }

    /// The joiner confirmed its code (`codejoin.go:409-413`).
    pub(crate) fn confirmed(&self, id: &str, seq: u64) {
        let mut st = self.lock();
        if let Some(r) = st.pending.get_mut(id)
            && r.seq == seq
        {
            r.shown.confirmed = true;
        }
        st.publish();
    }

    /// The joiner's signing key as its hello gave it.
    pub(crate) fn sign_of(&self, id: &str, seq: u64) -> Option<String> {
        let st = self.lock();
        st.pending
            .get(id)
            .filter(|r| r.seq == seq)
            .map(|r| r.sign.clone())
    }

    /// `answerCodeJoin`: answers a ready request not yet answered; absent otherwise.
    pub(crate) fn answer(&self, id: &str, accept: bool) -> Vec<u8> {
        let mut st = self.lock();
        let mut state = CodeJoinAnswer::Absent;
        if let Some(r) = st.pending.get_mut(id)
            && r.ready
            && !r.accepted
        {
            state = if accept {
                CodeJoinAnswer::Accepted
            } else {
                CodeJoinAnswer::Declined
            };
            r.accepted = true;
            if let Some(tx) = r.answer.take() {
                let _ = tx.send(accept);
            }
        }
        code_join_answer_line(id, state)
    }

    /// `hasActiveCodeJoins`.
    pub(crate) fn any(&self) -> bool {
        !self.lock().pending.is_empty()
    }

    /// Registers a watcher; its first line, or the refusal when 8 watch already.
    fn watch(&self) -> Option<Watcher> {
        let mut st = self.lock();
        if st.watchers.len() >= MAX_WATCHERS {
            return None;
        }
        let (tx, rx) = mpsc::channel(WATCH_BACKLOG);
        st.next_watcher += 1;
        let key = st.next_watcher;
        st.watchers.insert(key, tx);
        Some((key, rx, st.line()))
    }

    fn unwatch(&self, key: u64) {
        self.lock().watchers.remove(&key);
    }
}

impl Account {
    /// `hasActiveCodeJoins` (`account_join.go:206-211`): a code join is reserved or under way on this node (the
    /// solo-mesh check of an account join refuses then, `active_code_join`).
    #[allow(dead_code)] // called by part joiner (soloMeshBlocker) once merged
    pub(crate) fn has_active_code_joins(&self) -> bool {
        self.codes.joins.any()
    }

    /// `reserveCodeJoin` (`codejoin.go:131-221`): the reservation of a `join-code` session from `remote` named `name`
    /// on `conn`, whose path the caller checked (`codeJoinPathOK`).
    pub(crate) fn reserve_code_join(
        &self,
        remote: &[u8; 32],
        name: &str,
        path_ok: bool,
        conn: &BoxConn,
    ) -> Result<Reservation, Refused> {
        let joining_out = self.hooks().membership().is_some_and(|m| m.joining_out());
        if !path_ok || !valid_node_name(name) || self.is_account_deleting() || joining_out {
            return Err(Refused::NotAdmitted);
        }
        let v = self.core.view();
        let key = encode_b64url(remote);
        if v.member_by_noise(&key).is_some() || v.revoked.values().any(|m| m.noise_pub == key) {
            return Err(Refused::NotAdmitted);
        }
        let source = conn.peer_key().unwrap_or_default();
        self.codes.joins.reserve(
            &key,
            name,
            fingerprint(remote),
            source,
            Some(Arc::clone(conn)),
        )
    }
}

/// `join.code.answer` (`codejoin.go:234-250`).
pub(crate) async fn serve_answer(acct: Arc<Account>, call: OpCall) {
    let OpCall {
        request, mut conn, ..
    } = call;
    let line = acct.codes.joins.answer(&request.id, request.accept);
    let _ = conn.write(&line).await;
}

/// `watchCodeJoins` (`codejoin.go:251-288`): the list at once, then one line per change, until the client hangs up
/// or the daemon stops.
pub(crate) async fn serve_watch(acct: Arc<Account>, call: OpCall) {
    let mut conn = call.conn;
    let (key, mut rx, first) = match acct.codes.joins.watch() {
        Some(w) => w,
        None => {
            let _ = conn.write(&error_line("too many code join watchers")).await;
            return;
        }
    };
    struct Unwatch<'a>(&'a CodeJoins, u64);
    impl Drop for Unwatch<'_> {
        fn drop(&mut self) {
            self.0.unwatch(self.1);
        }
    }
    let _unwatch = Unwatch(&acct.codes.joins, key);
    let mut parts = conn.into_parts();
    let (reader, writer) = (&mut parts.reader, &mut parts.writer);
    if writer.write(&first).await.is_err() {
        return;
    }
    let mut stop = acct.core.stop_signal();
    loop {
        tokio::select! {
            p = rx.recv() => match p {
                Some(p) => if writer.write(&p).await.is_err() { return },
                None => return,
            },
            () = reader.gone() => return,
            _ = stop.stopped() => return,
        }
    }
}







