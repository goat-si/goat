//! [`ClientsLane`], the lane's attachment to the daemon, and [`Clients`], the state its desks, ops and hooks share.
//!
//! The install loads the durable books (temporary web revocations, the account room key), registers this lane's
//! control ops, and, when built with P2-D's [`Sessions`], serves the client, pairing, account phone and room key paths
//! and adds the revocation signal there. A task follows the view: it reconciles the owner lineage on every view and
//! mints a fresh room key after a member revocation. The hooks lanes P2-E and P2-G call are
//! [`Clients::registration_ended`], [`Clients::clients_changed`] and [`Clients::account_reset`].
//!
//! Owner: lane P2-H (phones and browsers).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use goat2_pen_proto::control::holder::HolderClient;
use tokio::sync::broadcast::error::RecvError;

use super::activity::PhoneClock;
use super::desk::{ClientsDesk, DESK_PATHS, RevocationSignals};
use super::lineage::{Conflict, Lineage, OwnerLineageGuard};
use super::live::{Kind, close_handshakes, wait_closed};
use super::phoneadmit::PhoneAdmitBook;
use super::ports::{
    AccountPort, ConfiguredPaths, DirectAddrs, MemberSessions, NoAccount, NoMemberSessions,
    NoRegistrations, PeerPaths, Registrations,
};
use super::revocation::{RevocationCache, Revocations};
use super::roomkey::RoomBook;
use super::slots::PhoneSlots;
use super::tempweb::TempWebBook;
use super::{live::ClientLive, live::LiveBook, ops};
use crate::runtime::{Core, Event, Install, Lane, StopSignal, TaskFuture};
use crate::sessions::Sessions;

/// How the lane is built.
#[derive(Clone)]
pub struct ClientsConfig {
    pub registrations: Arc<dyn Registrations>,
    pub account: Arc<dyn AccountPort>,
    /// P2-D's sessions: the desks are served there, and the room key exchange dials through it.
    pub sessions: Option<Arc<Sessions>>,
    pub peer_paths: Arc<dyn PeerPaths>,
    pub member_sessions: Arc<dyn MemberSessions>,
    /// The answer to a phone's direct-address ask (lane P2-F's `directCandidates` and P2-C's allowed relays); the
    /// `addrs` desk is served only when set.
    pub direct_addrs: Option<Arc<dyn DirectAddrs>>,
    /// Loopback `http://` origins for temporary web grants (`Options.AllowLoopbackTempWebOrigin`; always on Dev).
    pub allow_loopback_origin: bool,
    /// The revocation cache's bound and default TTL (0: Go's defaults).
    pub max_revocations: usize,
    pub revocation_ttl_ns: i128,
    /// The revocation stream's idle bound (`RevocationStreamIdleTimeout`; zero: 45 s).
    pub stream_idle: Duration,
    /// The clock of phones' silence (`Options.PhoneNow`; tests move it).
    pub phone_now: PhoneClock,
}

impl Default for ClientsConfig {
    fn default() -> Self {
        ClientsConfig {
            registrations: Arc::new(NoRegistrations),
            account: Arc::new(NoAccount::default()),
            sessions: None,
            peer_paths: Arc::new(ConfiguredPaths),
            member_sessions: Arc::new(NoMemberSessions),
            direct_addrs: None,
            allow_loopback_origin: false,
            max_revocations: 0,
            revocation_ttl_ns: 0,
            stream_idle: Duration::ZERO,
            phone_now: Arc::new(std::time::Instant::now),
        }
    }
}

impl std::fmt::Debug for ClientsConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientsConfig")
            .field("sessions", &self.sessions.is_some())
            .finish_non_exhaustive()
    }
}

/// The lane's shared state.
pub struct Clients {
    pub(crate) core: Arc<Core>,
    pub(crate) regs: Arc<dyn Registrations>,
    pub(crate) account: Arc<dyn AccountPort>,
    pub(crate) sessions: Option<Arc<Sessions>>,
    pub(crate) paths: Arc<dyn PeerPaths>,
    pub(crate) addrs: Option<Arc<dyn DirectAddrs>>,
    pub(crate) allow_loopback: bool,
    pub(crate) slots: Arc<PhoneSlots<Arc<ClientLive>>>,
    pub(crate) live: LiveBook,
    pub(crate) temp_web: TempWebBook,
    pub(crate) room: RoomBook,
    pub(crate) admits: PhoneAdmitBook,
    pub(crate) revocations: Arc<Revocations>,
    pub(crate) account_phone_sessions: AtomicUsize,
    /// The account reset generation: every account and temporary web admission carries the one it began under, and a
    /// reset raises it before it closes anything, so a ticket from before the reset never registers after it.
    pub(crate) account_epoch: AtomicU64,
    pub(crate) logged: Mutex<HashMap<&'static str, i64>>,
    pub(crate) stream_idle: Duration,
    pub(crate) phone_now: PhoneClock,
}

impl std::fmt::Debug for Clients {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Clients")
            .field("sessions", &self.live.len())
            .field("phone_slots", &self.slots.total())
            .finish_non_exhaustive()
    }
}

impl Clients {
    /// The lane's state on `core` (the books load from its home).
    pub fn new(core: Arc<Core>, cfg: &ClientsConfig) -> Arc<Self> {
        let log = |m: &str| core.log(m);
        let now = Arc::clone(&core.settings().now);
        let lineage = Arc::new(OwnerLineageGuard::new(Arc::clone(&now)));
        let cache = RevocationCache::new(cfg.max_revocations, cfg.revocation_ttl_ns, now);
        Arc::new(Clients {
            regs: Arc::clone(&cfg.registrations),
            account: Arc::clone(&cfg.account),
            sessions: cfg.sessions.clone(),
            paths: Arc::clone(&cfg.peer_paths),
            addrs: cfg.direct_addrs.clone(),
            allow_loopback: cfg.allow_loopback_origin,
            slots: PhoneSlots::new(),
            live: LiveBook::default(),
            temp_web: TempWebBook::load(Some(core.home().clone()), &log),
            room: RoomBook::load(Some(core.home().clone()), &core.keys().node_id, &log),
            admits: PhoneAdmitBook::default(),
            revocations: Arc::new(Revocations::new(
                cache,
                lineage,
                Arc::clone(&cfg.member_sessions),
            )),
            account_phone_sessions: AtomicUsize::new(0),
            account_epoch: AtomicU64::new(1),
            logged: Mutex::new(HashMap::new()),
            stream_idle: cfg.stream_idle,
            phone_now: Arc::clone(&cfg.phone_now),
            core,
        })
    }

    /// The core.
    pub fn core(&self) -> &Arc<Core> {
        &self.core
    }

    /// The phone slots (lane P2-F's direct-address ask takes one too, `admitAddrs`).
    pub fn phone_slots(&self) -> &Arc<PhoneSlots<Arc<ClientLive>>> {
        &self.slots
    }

    /// The live client and pairing sessions.
    pub fn client_sessions(&self) -> Vec<Arc<ClientLive>> {
        self.live.sessions()
    }

    /// The revocation cache with its token sessions and stream state.
    pub fn revocations(&self) -> &Arc<Revocations> {
        &self.revocations
    }

    /// The owner lineage guard.
    pub fn lineage(&self) -> &Arc<OwnerLineageGuard> {
        self.revocations.lineage()
    }

    /// The temporary web book.
    pub fn temp_web(&self) -> &TempWebBook {
        &self.temp_web
    }

    /// The account room key book.
    pub fn room(&self) -> &RoomBook {
        &self.room
    }

    /// `endRegistration` (P2-E calls it once registration `reg` ended): closes the client and pairing sessions it
    /// admitted with 4401, closes its unconfirmed handshakes and waits for the confirmed ones, and returns once all of
    /// them are closed. No handshake joins an ended registration after P2-E made the end visible.
    pub async fn registration_ended(&self, reg: &str) {
        // Both sets are taken at once, before any wait, as Go takes them under one lock.
        let handshakes = self.live.handshakes(|h| h.reg == reg);
        let matched = self.live.select(|l| l.reg == reg);
        wait_closed(&matched).await;
        close_handshakes(handshakes).await;
    }

    /// The tail of `setClients` (P2-E calls it once registration `reg` applied `list`): closes (4401) and waits for the
    /// listed sessions and handshakes whose keys the list no longer names, and the temporary web sessions whose
    /// approving phone it no longer names. Live same-account browsers and pairings are not the list's; every non-pairing
    /// handshake whose key the list does not name is closed or waited for, as Go's `setClients` (`clientops.go:449-452`).
    pub async fn clients_changed(&self, reg: &str, list: &[HolderClient]) {
        let keys: std::collections::HashSet<&str> =
            list.iter().map(|c| c.noise_pub.as_str()).collect();
        let ids: std::collections::HashSet<&str> = list.iter().map(|c| c.id.as_str()).collect();
        let handshakes = self
            .live
            .handshakes(|h| h.reg == reg && !h.pairing && !keys.contains(h.key));
        let matched = self.live.select(|l| {
            l.reg == reg
                && match &l.kind {
                    Kind::Listed => !keys.contains(l.remote.as_str()),
                    Kind::TempWeb(s) => !ids.contains(s.approver_phone_id.as_str()),
                    Kind::Account { .. } | Kind::Pairing { .. } => false,
                }
        });
        wait_closed(&matched).await;
        close_handshakes(handshakes).await;
    }

    /// What this lane drops when the account is cleared (P2-G calls it on sign-out, deletion and a mesh change, under
    /// its account lock where Go holds `acctSave`): queued phone admissions, the room key, every temporary web session
    /// (tombstoned) and the same-account browsers. The first error, after every step ran.
    pub async fn account_reset(&self) -> Result<(), String> {
        // Raised first: an account or temporary web handshake admitted before this point fails its registration.
        self.account_epoch.fetch_add(1, Ordering::SeqCst);
        self.admits.clear_all();
        let room = self.room.clear();
        let (_, temp) = self
            .temp_web
            .revoke_all(u64::try_from(self.core.now_ms()).unwrap_or(0));
        // The deletion drain of `account.go:2383-2418`: every account handshake in flight is closed or waited for.
        let handshakes = self.live.handshakes(|h| h.account);
        let matched = self.live.select(super::live::ClientLive::by_account);
        wait_closed(&matched).await;
        close_handshakes(handshakes).await;
        room.and(temp)
    }

    /// `ClaimOwnerLineage`: claims the slot and closes (4409) tracked sessions of another lineage of the account.
    pub fn claim_lineage(&self, claim: Lineage) -> Result<Lineage, Conflict> {
        let st = self.lineage().claim(claim)?;
        let lin = st.lineage_id.clone();
        self.revocations.kick_lineage(
            &st.account_sub,
            |l| !l.is_empty() && l != lin,
            "owner-lineage-conflict",
        );
        Ok(st)
    }

    /// `TransferOwnerLineage`: transfers the slot and closes (4409) the superseded lineage's tracked sessions.
    pub fn transfer_lineage(
        &self,
        sub: &str,
        prev: &str,
        next: Lineage,
    ) -> Result<(Lineage, usize), Conflict> {
        let st = self.lineage().transfer(sub, prev, next)?;
        let lin = st.lineage_id.clone();
        let kicked = self.revocations.kick_lineage(
            &st.account_sub,
            |l| !l.is_empty() && l != lin,
            "owner-lineage-superseded",
        );
        Ok((st, kicked))
    }

    /// `WatchRevocationStream`: watches the relay's push stream at `url` until the daemon stops (see
    /// [`super::revstream::watch`]); token checks fail closed while it is not synced.
    pub async fn watch_revocation_stream(
        &self,
        url: &str,
        bearer: &str,
    ) -> Result<(), super::revstream::StreamError> {
        super::revstream::watch(
            Arc::clone(&self.revocations),
            url,
            bearer,
            self.stream_idle,
            self.core.stop_signal(),
            || {},
        )
        .await
    }

    /// The view's follow-ups this lane owns (`viewChanged`'s `ReconcileView` and `roomKeyMemberRevoked`).
    async fn follow(self: Arc<Self>, mut stop: StopSignal) {
        let mut rx = self.core.bus().subscribe();
        self.reconcile();
        loop {
            let ev = tokio::select! {
                e = rx.recv() => e,
                _ = stop.stopped() => return,
            };
            match ev {
                Ok(Event::ViewChanged { .. }) => self.reconcile(),
                Ok(Event::Revoked { .. }) | Err(RecvError::Lagged(_)) => {
                    self.reconcile();
                    let me = Arc::clone(&self);
                    tokio::spawn(async move { me.room_member_revoked().await });
                }
                Ok(Event::Shutdown { .. }) | Err(RecvError::Closed) => return,
                Ok(_) => {}
            }
        }
    }

    fn reconcile(&self) {
        if let Err(c) = self.lineage().reconcile(&self.core.view()) {
            self.core.log(&format!("owner lineage reconcile: {}", c.1));
        }
    }
}

/// The lane.
#[derive(Debug, Default)]
pub struct ClientsLane {
    cfg: ClientsConfig,
    clients: OnceLock<Arc<Clients>>,
}

impl ClientsLane {
    pub fn new(cfg: ClientsConfig) -> Self {
        ClientsLane {
            cfg,
            clients: OnceLock::new(),
        }
    }

    /// The lane's state once installed.
    pub fn clients(&self) -> Option<Arc<Clients>> {
        self.clients.get().cloned()
    }
}

impl Lane for ClientsLane {
    fn name(&self) -> &'static str {
        "clients"
    }

    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        let c = Clients::new(Arc::clone(at.core()), &self.cfg);
        if self.clients.set(Arc::clone(&c)).is_err() {
            return Err("clients: this lane is already installed".into());
        }
        ops::register(&c, at)?;
        if let Some(sx) = &self.cfg.sessions {
            for path in DESK_PATHS {
                sx.set_desk(
                    path,
                    Arc::new(ClientsDesk {
                        clients: Arc::downgrade(&c),
                        path,
                    }),
                );
            }
            if self.cfg.direct_addrs.is_some() {
                sx.set_desk(
                    crate::sessions::DeskPath::Addrs,
                    Arc::new(ClientsDesk {
                        clients: Arc::downgrade(&c),
                        path: crate::sessions::DeskPath::Addrs,
                    }),
                );
            }
            sx.add_signals(Arc::new(RevocationSignals(Arc::downgrade(&c))));
        }
        at.task(Box::new(move |_core, stop| -> TaskFuture {
            Box::pin(c.follow(stop))
        }));
        Ok(())
    }
}
