//! Serving a confirmed client or pairing session (`clients.go:254-280,380-420,537-602`, `temp_web.go:609-676`): the
//! roam that makes way for a phone's newer session, the registration and the admission gate, the delivery to the
//! program of the goat2 registration, and the splice, with every frame of a temporary web session checked against its
//! absolute and idle deadlines.
//!
//! Owner: lane P2-H (phones and browsers).

use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_net::conn::{Link, LinkError};
use goat2_pen_net::splice::splice;
use goat2_pen_proto::wire::close_code;

use super::Clients;
use super::activity::{ProgramReader, watch_gone_phone};
use super::admission::{ClientSlot, ClientTicket, member_or_revoked};
use super::live::{ClientLive, Kind};
use super::slots::RoamStep;
use crate::runtime::{CloseWhy, Live, LiveKey};
use crate::sessions::Served;
use crate::sessions::live::close_code_of;

/// Ends a session from the moment it is published in the book, whichever way its serve task ends: the session is
/// closed (1000 unless an owner already claimed another code) and the link's close sent ([`Finish::done`]), its place at
/// the gate released, it leaves the book, its slot returns, and only then do its waiters wake. Armed before the
/// publication, so a hook that selected a session whose registration then failed still sees it end.
struct Finish {
    clients: Arc<Clients>,
    live: Arc<ClientLive>,
    slot: Option<ClientSlot>,
    hold: Option<LiveKey>,
}

impl Finish {
    /// The orderly end: the link's close is sent before anything is released or any waiter wakes.
    async fn done(self) {
        self.live.close(close_code::NORMAL);
        let code = self.live.claimed().unwrap_or(close_code::NORMAL);
        self.live.session.close(code).await;
        drop(self);
    }
}

impl Drop for Finish {
    fn drop(&mut self) {
        self.live.close(close_code::NORMAL);
        if let Some(k) = self.hold.take() {
            self.clients.core.release(k);
        }
        // Go's `closeOwned` order: the slot returns, then the session leaves the book and its waiters wake.
        self.slot.take();
        self.clients.live.remove(&self.live);
        self.live.finish();
    }
}

/// A client session as the splice's link: its closes go through the session's single owner, and a temporary web
/// session is touched on every frame (`liveLink`, `tempWebLink`).
struct ClientLink {
    clients: Arc<Clients>,
    live: Arc<ClientLive>,
}

impl ClientLink {
    fn alive(&self) -> Result<(), LinkError> {
        let Some(s) = self.live.temp_web() else {
            return Ok(());
        };
        let now = u64::try_from(self.clients.core.now_ms()).unwrap_or(0);
        if self
            .clients
            .temp_web
            .touch(&s.session_id, &self.live.remote, now)
        {
            return Ok(());
        }
        self.live.close(close_code::NOT_ADMITTED);
        Err(LinkError::closed(close_code::NOT_ADMITTED))
    }
}

impl Link for ClientLink {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            self.alive()?;
            self.live.session.send(p).await
        })
    }

    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        Box::pin(async move {
            self.alive()?;
            let p = self.live.session.recv().await?;
            self.live.activity.record();
            self.alive()?;
            Ok(p)
        })
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.live.close(code);
        })
    }
}

impl Clients {
    /// `roamPhone`: for a confirmed handshake whose slot is past a cap, closes a session of the key (4409, replaced by
    /// the phone's newer one), whose place the slot takes, and reports whether the slot is now an ordinary one. Only a
    /// confirmed handshake gets here, so only the key's owner, never a replay of its message 1, closes one of its
    /// sessions.
    pub(crate) async fn roam(&self, slot: &ClientSlot) -> bool {
        // The settle check, the victim's choice and its claim are one step under the slots' lock (Go holds d.mu and
        // serviceBook.mu across them), so no session is closed once the slot no longer needs one.
        match self
            .slots
            .roam_step(slot, |v| v.claim(close_code::REPLACED))
        {
            RoamStep::Settled => true,
            RoamStep::Stuck => false,
            RoamStep::Claimed(victim) => {
                self.core.log(
                    "phone slots: closing an older session of a listed client for its new session",
                );
                victim.session.cut().cut(close_code::REPLACED);
                victim.closed().await;
                self.slots.ordinary(slot)
            }
        }
    }

    fn hold(self: &Arc<Self>, live: &Arc<ClientLive>) -> Result<LiveKey, u16> {
        let (key, pairing) = (live.remote.clone(), live.is_pairing());
        let closing = Arc::clone(live);
        self.core
            .admit(Live {
                keep: Box::new(move |v| pairing || !member_or_revoked(v, &key)),
                close: Box::new(move |why: CloseWhy| {
                    closing.close(close_code_of(&why));
                }),
            })
            .map_err(|e| crate::sessions::live::refused_code(&e))
    }

    /// Serves a session this lane's client or pairing desk admitted (`handleOpen`'s client tail and `serveClient`).
    pub(crate) async fn serve_admitted(self: Arc<Self>, served: Served) {
        let session = served.session;
        let Some(mut ticket) = served
            .ticket
            .and_then(|t| t.downcast::<ClientTicket>().ok())
        else {
            session.close(close_code::NOT_ADMITTED).await;
            return;
        };
        self.live.confirm(ticket.hs);
        if ticket.roam
            && let Some(slot) = ticket.slot.as_ref()
            && !self.roam(slot).await
        {
            // Confirmed past a cap and no session of the key may make way any more: busy, like any other over the caps.
            session.close(close_code::CAPS).await;
            return;
        }
        let live = ClientLive::new(
            session.remote_b64(),
            ticket.reg.clone(),
            ticket.kind.clone(),
            ticket.epoch,
            Arc::clone(&session),
            Arc::clone(&self.phone_now),
        );
        let mut fin = Finish {
            clients: Arc::clone(&self),
            live: Arc::clone(&live),
            slot: ticket.slot.take(),
            hold: None,
        };
        if !self.register(&live, fin.slot.as_ref()) {
            live.close(close_code::NOT_ADMITTED);
            fin.done().await;
            return;
        }
        match self.hold(&live) {
            Ok(k) => fin.hold = Some(k),
            Err(code) => {
                live.close(code);
                fin.done().await;
                return;
            }
        }
        // Registered: a list drop or the registration's end now finds the session itself.
        drop(ticket);
        self.serve_client(&live).await;
        fin.done().await;
    }

    fn log_delivery(&self, service: &str, e: &crate::services::DeliveryError) {
        let now = self.core.now_ms();
        let mut logged = self.logged.lock().unwrap_or_else(|e| e.into_inner());
        if logged
            .get(e.cause)
            .is_some_and(|at| (0..60_000).contains(&(now - at)))
        {
            return;
        }
        logged.insert(e.cause, now);
        drop(logged);
        self.core.log(&format!(
            "service {service}: delivery failed ({e}); is the program that registered it still running?"
        ));
    }

    /// `serveClient` after the registration: a delivery slot, the delivery, the splice.
    async fn serve_client(self: &Arc<Self>, live: &Arc<ClientLive>) {
        let Some(slot) = self.regs.acquire() else {
            live.close(close_code::CAPS);
            return;
        };
        // Read now: a registration that ends during the delivery has no name any more.
        let service = self.regs.service(&live.reg).unwrap_or_default();
        let commit = {
            let (me, l) = (Arc::clone(self), Arc::clone(live));
            Box::new(move || me.commit_client(&l))
        };
        let delivering = self.regs.deliver(
            Arc::clone(&self.core),
            live.reg.clone(),
            *live.session.remote_static(),
            commit,
        );
        let delivered = tokio::select! {
            biased;
            () = live.session.cut().cut_done() => return,
            d = delivering => d,
        };
        drop(slot);
        let mut d = match delivered {
            Ok(d) => d,
            Err(e) => {
                self.log_delivery(&service, &e);
                live.close(close_code::OFFLINE);
                return;
            }
        };
        // Until the splice shows the phone's stream reached the program whole, every close is a reset.
        let sock = socket2::SockRef::from(&d.conn);
        let _ = sock.set_linger(Some(Duration::ZERO));
        let watcher = live
            .temp_web()
            .map(|_| tokio::spawn(watch_deadline(Arc::clone(self), Arc::clone(live))));
        let link = ClientLink {
            clients: Arc::clone(self),
            live: Arc::clone(live),
        };
        let gone = tokio::spawn(watch_gone_phone(Arc::clone(live)));
        let (r, w) = d.conn.split();
        let r = ProgramReader {
            inner: r,
            live: Arc::clone(live),
        };
        let res = splice(&link, r, w, true).await;
        if res.as_ref().map_or_else(|e| e.delivered, |()| true) {
            let _ = socket2::SockRef::from(&d.conn).set_linger(None);
        }
        gone.abort();
        if let Some(w) = watcher {
            w.abort();
        }
        drop(d);
    }

    /// `closeTempWebClients`: closes (4401) every live temporary web session `pick` chooses (all for None) and waits;
    /// how many matched.
    pub async fn close_temp_web(
        &self,
        pick: Option<&(dyn Fn(&goat2_pen_proto::control::answers::TempWebSession) -> bool + Sync)>,
    ) -> usize {
        let matched = self
            .live
            .select(|l| l.temp_web().is_some_and(|s| pick.is_none_or(|p| p(s))));
        super::live::wait_closed(&matched).await;
        matched.len()
    }

    /// `closeAccountVerifiedClients`: closes (4401) every same-account browser session and waits (on unbind).
    pub async fn close_account_verified(&self) {
        let matched = self.live.select(|l| matches!(l.kind, Kind::Account { .. }));
        super::live::wait_closed(&matched).await;
    }

    /// `expireTempWebSessions`: forgets expired or idle temporary web sessions and closes their tunnels 4401.
    pub async fn expire_temp_web(&self) {
        let gone = self
            .temp_web
            .expire(u64::try_from(self.core.now_ms()).unwrap_or(0));
        if !gone.is_empty() {
            self.close_temp_web(Some(&|s| gone.contains(&s.session_id)))
                .await;
        }
    }
}

/// `watchTempWebDeadline`: closes the session 4401 once its absolute lifetime or idle timeout elapses (waking at least
/// once a second, so an idle update or a test clock is seen promptly).
async fn watch_deadline(clients: Arc<Clients>, live: Arc<ClientLive>) {
    let Some(sid) = live.temp_web().map(|s| s.session_id.clone()) else {
        return;
    };
    let mut stop = clients.core.stop_signal();
    loop {
        let Some((exp, last, idle)) = clients.temp_web.next_deadline(&sid) else {
            live.close(close_code::NOT_ADMITTED);
            return;
        };
        let now = u64::try_from(clients.core.now_ms()).unwrap_or(0);
        let target = exp.min(last.saturating_add(idle));
        if now >= target {
            clients.expire_temp_web().await;
            live.close(close_code::NOT_ADMITTED);
            return;
        }
        let wait = Duration::from_millis(target - now).min(Duration::from_secs(1));
        tokio::select! {
            () = live.session.cut().cut_done() => return,
            _ = stop.stopped() => return,
            () = tokio::time::sleep(wait) => {}
        }
    }
}
