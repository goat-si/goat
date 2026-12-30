use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use tokio::sync::{Notify, watch};
use tokio_tungstenite::tungstenite::Message;

use super::link::{Inbox, Link, LinkEvent, UpgradeError, inbox, upgrade};
use super::stream::TunnelStream;
use super::types::{MAX_TUNNEL_SESSIONS, ProbeFail, ProbeOutcome, TunnelConfig, TunnelError};
use super::{
    CHANNEL_CONTROL, CHANNEL_PARAM, Cancel, ClockReading, FRAME_CLOSE, FRAME_DATA,
    MAX_RELAY_MESSAGE, MuxFrame, SvcClock, TunnelsInner, close_code, lock, relay_key,
    websocket_url,
};

pub(super) fn tunnel_url(
    relay_url: &str,
    node_id: &str,
    control: bool,
) -> Result<String, crate::pen::wire::WireError> {
    let mut url = websocket_url(relay_url, &format!("/v2/tunnel/{node_id}"))?;
    if control {
        url.push_str(&format!("?{CHANNEL_PARAM}={CHANNEL_CONTROL}"));
    }
    Ok(url)
}

pub(super) async fn probe(
    inner: &Arc<TunnelsInner>,
    url: String,
    relay_url: String,
) -> ProbeOutcome {
    let rkey = relay_key(&relay_url);
    enum Next {
        Wait(Arc<TunnelSock>),
        Probe(Arc<TunnelSock>),
    }
    let next = {
        let mut st = lock(&inner.state);
        match st.socks.get(&url) {
            // A tunnel is already up or coming up here: it proves support once it is ready.
            Some(existing) => Next::Wait(Arc::clone(existing)),
            None => {
                let s = TunnelSock::new(inner, url.clone(), relay_url);
                st.socks.insert(url, Arc::clone(&s));
                Next::Probe(s)
            }
        }
    };
    let sock = match next {
        Next::Probe(s) => s,
        Next::Wait(existing) => {
            let ok = existing.wait_ready(&Cancel::new()).await.is_ok();
            lock(&inner.state).relays.entry(rkey).or_default().probing = false;
            return if ok {
                ProbeOutcome::Supported
            } else {
                ProbeOutcome::Unreachable
            };
        }
    };
    let outcome = connect(&sock, true, inner.cfg.probe_timeout).await;
    let mut st = lock(&inner.state);
    let now = inner.clock.now().mono;
    let support = st.relays.entry(rkey).or_default();
    support.probing = false;
    let result = match outcome {
        Ok(()) => {
            support.supported = true;
            support.retry_after = None;
            ProbeOutcome::Supported
        }
        Err(ProbeFail::Refused) => ProbeOutcome::Unsupported,
        Err(fail) => {
            if support.retry_after.is_none_or(|t| now >= t) {
                support.retry_after = Some(now + inner.cfg.retry_after_failure);
            }
            if fail == ProbeFail::Offline {
                ProbeOutcome::Offline
            } else {
                ProbeOutcome::Unreachable
            }
        }
    };
    drop(st);
    if result == ProbeOutcome::Supported {
        sock.arm_idle_if_empty();
    }
    result
}

fn mark_unsupported(inner: &TunnelsInner, relay_url: &str) {
    let now = inner.clock.now().mono;
    let mut st = lock(&inner.state);
    let support = st.relays.entry(relay_key(relay_url)).or_default();
    support.supported = false;
    support.retry_after = Some(now + inner.cfg.unsupported_for);
}

pub(super) struct TunnelSock {
    pub(super) tunnels: Weak<TunnelsInner>,
    pub(super) clock: Arc<dyn SvcClock>,
    pub(super) cfg: TunnelConfig,
    pub(super) key: String,
    pub(super) relay_url: String,
    pub(super) link: OnceLock<Link>,
    pub(super) ready: watch::Sender<Option<Result<(), TunnelError>>>,
    pub(super) pong: Notify,
    pub(super) state: Mutex<SockState>,
}

pub(super) struct SockState {
    pub(super) streams: HashMap<u32, Inbox>,
    pub(super) next_sid: u32,
    pub(super) ended: bool,
    pub(super) retired: bool,
    pub(super) end_code: u16,
    pub(super) last_recv: ClockReading,
    pub(super) idle_gen: u64,
}

impl TunnelSock {
    pub(super) fn new(inner: &Arc<TunnelsInner>, key: String, relay_url: String) -> Arc<Self> {
        let (ready, _) = watch::channel(None);
        Arc::new(Self {
            tunnels: Arc::downgrade(inner),
            clock: Arc::clone(&inner.clock),
            cfg: inner.cfg.clone(),
            key,
            relay_url,
            link: OnceLock::new(),
            ready,
            pong: Notify::new(),
            state: Mutex::new(SockState {
                streams: HashMap::new(),
                next_sid: 0,
                ended: false,
                retired: false,
                end_code: close_code::ABNORMAL,
                last_recv: inner.clock.now(),
                idle_gen: 0,
            }),
        })
    }

    pub(super) async fn wait_ready(&self, cancel: &Cancel) -> Result<(), TunnelError> {
        let mut rx = self.ready.subscribe();
        tokio::select! {
            biased;
            _ = cancel.canceled() => Err(TunnelError::Canceled),
            r = rx.wait_for(Option::is_some) => match r {
                Ok(v) => v.clone().unwrap_or(Err(TunnelError::Unsupported)),
                Err(_) => Err(TunnelError::Unsupported),
            },
        }
    }

    pub(super) fn forget_in_map(self: &Arc<Self>) {
        if let Some(t) = self.tunnels.upgrade() {
            let mut st = lock(&t.state);
            if st
                .socks
                .get(&self.key)
                .is_some_and(|s| Arc::ptr_eq(s, self))
            {
                st.socks.remove(&self.key);
            }
        }
    }

    pub(super) fn set_ready(self: &Arc<Self>, r: Result<(), TunnelError>) {
        if r.is_err() {
            self.forget_in_map();
        }
        self.ready.send_replace(Some(r));
    }

    fn fail_unsupported(self: &Arc<Self>) {
        if let Some(t) = self.tunnels.upgrade() {
            mark_unsupported(&t, &self.relay_url);
        }
        self.set_ready(Err(TunnelError::Unsupported));
    }

    pub(super) fn is_stale(&self, now: ClockReading, last_recv: ClockReading) -> bool {
        let stale_after = self.cfg.liveness.stale_after(self.cfg.stale_after);
        now.stale(last_recv, stale_after, self.cfg.sleep_gap)
    }

    pub(super) fn retire(self: &Arc<Self>) {
        lock(&self.state).retired = true;
        if matches!(*self.ready.borrow(), Some(Ok(()))) {
            self.end_if_retired_and_empty();
        }
        // Still connecting: `connect` ends it once the socket is up (retired was marked first).
    }

    fn end_if_retired_and_empty(self: &Arc<Self>) {
        let end_now = {
            let st = lock(&self.state);
            st.retired && !st.ended && st.streams.is_empty()
        };
        if end_now {
            self.end(close_code::NORMAL);
        }
    }

    /// Fails every session with `code` and takes the tunnel out of the map; the socket's close runs behind it.
    fn end(self: &Arc<Self>, code: u16) {
        self.fail(code);
        if let Some(link) = self.link.get() {
            link.close(code);
        }
    }

    fn fail(self: &Arc<Self>, code: u16) {
        {
            let mut st = lock(&self.state);
            if !st.ended {
                st.end_code = code;
            }
            st.ended = true;
            st.idle_gen += 1;
            // Every session's end is published in the same step that marks the tunnel ended: a send that finds the
            // tunnel ended reads its session's code, and a close by this side cannot overtake it.
            let end_code = st.end_code;
            for (_, inbox) in std::mem::take(&mut st.streams) {
                inbox.end(TunnelError::Closed(end_code));
            }
        }
        self.forget_in_map();
    }

    pub(super) fn on_event(self: &Arc<Self>, ev: LinkEvent) -> bool {
        if !matches!(ev, LinkEvent::End(_)) {
            lock(&self.state).last_recv = self.clock.now();
        }
        match ev {
            LinkEvent::Pong => {
                self.pong.notify_one();
                true
            }
            LinkEvent::Alive => true,
            LinkEvent::End(code) => {
                self.fail(code);
                false
            }
            LinkEvent::Binary(bytes) => {
                let frame = match MuxFrame::decode(&bytes) {
                    Ok(f) if f.frame_type == FRAME_DATA || f.frame_type == FRAME_CLOSE => f,
                    // The relay never sends OPEN or a reserved type to a client: a protocol error ends the tunnel.
                    _ => {
                        self.end(close_code::RELAY_PROTOCOL);
                        return false;
                    }
                };
                if frame.frame_type == FRAME_CLOSE {
                    // The session's end is published before its SID leaves the table: a send that finds the SID gone
                    // reads this code, never the tunnel's.
                    let ended = {
                        let mut st = lock(&self.state);
                        match st.streams.remove(&frame.sid) {
                            Some(inbox) => {
                                inbox.end(TunnelError::Closed(
                                    frame.close_code().unwrap_or(close_code::NORMAL),
                                ));
                                true
                            }
                            None => false,
                        }
                    };
                    if ended {
                        self.arm_idle_if_empty();
                    }
                    return true;
                }
                let overflow = {
                    let mut st = lock(&self.state);
                    match st.streams.get(&frame.sid) {
                        // A frame for a session this side already closed.
                        None => false,
                        Some(inbox) => {
                            if inbox.push(frame.payload) {
                                false
                            } else {
                                if let Some(inbox) = st.streams.remove(&frame.sid) {
                                    inbox.end(TunnelError::Closed(close_code::TIMEOUT));
                                }
                                true
                            }
                        }
                    }
                };
                if overflow {
                    if let Some(link) = self.link.get() {
                        link.send_frame(Message::Binary(
                            MuxFrame::close(frame.sid, close_code::TIMEOUT)
                                .encode()
                                .into(),
                        ));
                    }
                    self.arm_idle_if_empty();
                }
                true
            }
        }
    }

    /// Admits one session: a fresh SID and its OPEN frame. None when the tunnel ended, was retired, went stale or is
    /// full.
    pub(super) async fn open_stream(self: &Arc<Self>) -> Option<TunnelStream> {
        let link = self.link.get()?;
        let (sid, rx) = {
            let mut st = lock(&self.state);
            let now = self.clock.now();
            if st.ended || st.retired || self.is_stale(now, st.last_recv) {
                st.retired = true;
                drop(st);
                self.end_if_retired_and_empty();
                return None;
            }
            if st.streams.len() >= MAX_TUNNEL_SESSIONS {
                return None;
            }
            loop {
                st.next_sid = st.next_sid.wrapping_add(1);
                if st.next_sid != 0 && !st.streams.contains_key(&st.next_sid) {
                    break;
                }
            }
            let sid = st.next_sid;
            let (tx, rx) = inbox();
            st.streams.insert(sid, tx);
            st.idle_gen += 1;
            (sid, rx)
        };
        let stream = TunnelStream {
            sock: Arc::clone(self),
            sid,
            rx,
            closed: false,
        };
        if !link.send_frame(Message::Binary(MuxFrame::open(sid).encode().into())) {
            return None;
        }
        if let Some(t) = self.tunnels.upgrade() {
            t.tunnel_sessions.fetch_add(1, Ordering::Relaxed);
        }
        Some(stream)
    }

    pub(super) fn forget(self: &Arc<Self>, sid: u32) {
        lock(&self.state).streams.remove(&sid);
        self.arm_idle_if_empty();
    }

    /// Starts the idle close of a tunnel without sessions (a retired one ends at once).
    pub(super) fn arm_idle_if_empty(self: &Arc<Self>) {
        let generation = {
            let mut st = lock(&self.state);
            if !st.streams.is_empty() || st.ended {
                return;
            }
            if st.retired {
                drop(st);
                self.end(close_code::NORMAL);
                return;
            }
            st.idle_gen += 1;
            st.idle_gen
        };
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            self.end(close_code::NORMAL);
            return;
        };
        let me = Arc::clone(self);
        rt.spawn(async move {
            tokio::time::sleep(me.cfg.idle_close).await;
            let quiet = {
                let mut st = lock(&me.state);
                let quiet = st.idle_gen == generation && st.streams.is_empty() && !st.ended;
                if quiet {
                    st.retired = true;
                }
                quiet
            };
            if quiet {
                me.end(close_code::NORMAL);
            }
        });
    }
}

/// Dials `sock`'s socket. `verify` (a probe) also requires the relay to answer `ping` with `pong`.
pub(super) async fn connect(
    sock: &Arc<TunnelSock>,
    verify: bool,
    timeout: Duration,
) -> Result<(), ProbeFail> {
    let deadline = tokio::time::Instant::now() + timeout;
    let ws =
        match tokio::time::timeout_at(deadline, upgrade(&sock.key, MAX_RELAY_MESSAGE + 64)).await {
            Ok(Ok(ws)) => ws,
            Ok(Err(UpgradeError::Status(s)))
                if (400..500).contains(&s) && !matches!(s, 401 | 403 | 429) =>
            {
                // 404 while the relay's switch is off.
                sock.fail_unsupported();
                return Err(ProbeFail::Refused);
            }
            // Unreachable, or a transient refusal: a socket per session would not do better, but it decides.
            Ok(Err(_)) | Err(_) => {
                sock.set_ready(Err(TunnelError::Unsupported));
                return Err(ProbeFail::Unreachable);
            }
        };
    if let Some(t) = sock.tunnels.upgrade() {
        t.tunnel_upgrades.fetch_add(1, Ordering::Relaxed);
    }
    lock(&sock.state).last_recv = sock.clock.now();
    let me = Arc::clone(sock);
    let link = Link::start(ws, &sock.cfg, move |ev| me.on_event(ev));
    let stop = link.stop.clone();
    let probe_link = link.clone();
    let _ = sock.link.set(link);
    if verify {
        // The first tunnel at a relay proves the relay speaks the contract's tunnel: ping is answered with pong.
        probe_link.ping();
        let pong = tokio::select! {
            _ = sock.pong.notified() => true,
            _ = stop.canceled() => false,
            _ = tokio::time::sleep_until(deadline) => {
                // Upgraded but no pong in time: not the contract's tunnel (or not usable).
                sock.end(close_code::NORMAL);
                sock.fail_unsupported();
                return Err(ProbeFail::Refused);
            }
        };
        if !pong {
            let code = lock(&sock.state).end_code;
            if code == close_code::OFFLINE {
                // A tunnel to an offline node closes 4404 at once: the contract's answer, and the session's.
                sock.set_ready(Err(TunnelError::Closed(code)));
                return Err(ProbeFail::Offline);
            }
            sock.fail_unsupported();
            return Err(ProbeFail::Refused);
        }
    }
    sock.set_ready(Ok(()));
    // Retired while it connected (marked first): it ends here, or with its last session.
    sock.end_if_retired_and_empty();
    Ok(())
}
