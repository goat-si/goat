//! The assembled node: lanes P2-B to P2-I built around one accept queue, with their ports connected, so
//! `goat2-pen-cli`'s `up` installs a node that holds a mesh, keeps relay uplinks and a direct listener, answers and
//! opens sessions, syncs members, serves programs (Gate G2 of the Phase 0 blueprint), signs in and admits accounts,
//! admits phones and browsers, and serves the dashboard (Gate G2b).
//!
//! [`NodeLanes::new`] builds the lanes; [`NodeLanes::install`] installs them in order (sessions, links, discovery,
//! membership, services, clients, this module's own lane, which connects what only exists once the others are
//! installed, then accounts and the dashboard).
//! What is connected, and where Go does the same:
//!
//! - One accept queue (Go's `d.accept`): the sessions lane owns it; the uplinks (P2-C) and the direct listener (P2-F)
//!   hand their sessions to it.
//! - Outgoing sessions (P2-D) for membership (P2-B's [`MemberDialer`]: a push's `mesh` session over the member's
//!   direct candidates, the relay plan and its fallback, `push.go:164`; a token join's kind 0x03 session over the
//!   token's relays, `OpenAny` with `DialRetries`, `push.go:189-301`) and for `service.dial*` (P2-E's
//!   [`SessionOpener`], `servicedial.go:113-233`).
//! - Desks (P2-D) for the paths other lanes serve: a member's `mesh` stream and a `join` (P2-B), a member's
//!   `service` stream (P2-E, metered as `meterAccepted`), and the signals admission reads (`joiningOut`,
//!   `noteMemberRelay`; `accept.go:45-236`).
//! - Relay knowledge (P2-C) for membership ([`RelayHooks`]: the invite's relays, forgetting learned relays, replaced
//!   uplinks) and for the traffic window's named paths (`trafficPaths`).
//! - Op `traffic.report` over the sessions lane's window (`control.go:317-323`, `traffic.go:61-83`).
//! - The pushes Go starts outside membership's ops: every time a current uplink comes up (`onUplink`,
//!   `daemon.go:1110-1118`) and after this node signed a new addrs record (`checkAddrs`, `addrs.go:212-218`).
//! - Accounts (P2-G): the uplinks present the account lane's entitlement; the account lane gets the membership,
//!   sessions, links, services and clients handles before its install, and installs the runtime's account gate (the
//!   uplink start, the reach reconcile and the pending sign-out); membership drains account admissions on every
//!   outgoing join and runs the account steps of replace, leave and revoke through it.
//! - Phones and browsers (P2-H, `wiring/clients.rs`): the live registrations of the services lane, the late-bound account
//!   port, member session kicks, the paths to a member, the `addrs` desk and the service invite's direct candidates.
//! - The dashboard (P2-I): the presence hook (membership's `refresh_presence`) and the account lane's pending book.
//!
//! [`cli_opener`] is the opener the CLI's `pipe` and `forward` use: the same initiator and race, from the CLI process
//! with this node's identity and no daemon (Go's `OpenServicePath` / `OpenTCPVia`, `push.go:222-262`).
//!
//! Owner: the P2-A integrator (`P2-2a-wire`). Devlog:
//! `docs/design/devlog/2026-12-18-pen-host-rust-migration-p2-2a-wire-g2.md`.
//!
//! [`MemberDialer`]: crate::membership::MemberDialer
//! [`SessionOpener`]: crate::services::SessionOpener
//! [`RelayHooks`]: crate::membership::RelayHooks

mod clients;
mod desks;
mod dial;
mod wake;

use std::sync::{Arc, OnceLock, Weak};

use goat2_pen_net::socket::NetEnv;
use goat2_pen_proto::control::error_line;
use goat2_pen_proto::wire::ChannelTag;
use tokio::task::JoinSet;

use crate::account::{Account, AccountLane, AccountOptions};
use crate::clients::{ClientsConfig, ClientsLane};
use crate::control::{OpCall, OpFuture};
use crate::dashboard::{DashboardLane, DashboardOptions};
use crate::discovery::{Direct, DiscoveryLane, DiscoveryOptions};
use crate::links::{LinkOptions, Links, LinksLane};
use crate::membership::{Membership, MembershipLane, MembershipOptions};
use crate::runtime::bus::StopSignal;
use crate::runtime::{Core, Daemon, Event, Install, Lane};
use crate::services::{Services, ServicesConfig, ServicesLane};
use crate::sessions::{DeskPath, Sessions, SessionsLane};

pub use dial::{JoinFrom, cli_opener, join_by_token, open_join};

/// How the assembled node runs.
#[derive(Clone)]
pub struct NodeOptions {
    /// The uplinks (P2-C).
    pub links: LinkOptions,
    /// The direct listener, LAN and mDNS (P2-F); its `forget_relay_winner` is set to the sessions lane's cache.
    pub discovery: DiscoveryOptions,
    /// Membership (P2-B); its `dialer` and `relays` are set here.
    pub membership: MembershipOptions,
    /// Services (P2-E); its `opener` is set here.
    pub services: ServicesConfig,
    /// Accounts (P2-G); the uplinks present its entitlement.
    pub account: AccountOptions,
    /// Phones and browsers (P2-H); its ports to the other lanes are set here.
    pub clients: ClientsConfig,
    /// The dashboard, host keys and ssh config (P2-I); its presence and pending hooks are set here.
    pub dashboard: DashboardOptions,
    /// The sessions' network environment (P2-D).
    pub net: NetEnv,
}

impl std::fmt::Debug for NodeOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeOptions")
            .field("links", &self.links)
            .field("discovery", &self.discovery)
            .finish_non_exhaustive()
    }
}

impl NodeOptions {
    /// Production settings for `channel`: relay recovery when `recovery` (`GOAT2_PEN_RELAY_RECOVERY`), and
    /// `GOAT2_PEN_DIRECT_ADDRS` read from the environment. The dashboard touches nothing outside the home
    /// (`DashboardOptions::new`); `up` sets Go's `daemonOptions` host keys, `known_hosts` and ssh config.
    pub fn new(channel: ChannelTag, recovery: bool) -> Self {
        NodeOptions {
            links: LinkOptions::new(channel, recovery),
            discovery: DiscoveryOptions::from_env(channel),
            membership: MembershipOptions::default(),
            services: ServicesConfig::default(),
            account: AccountOptions::default(),
            // `AllowLoopbackTempWebOrigin` is always on in a Dev build
            clients: ClientsConfig {
                allow_loopback_origin: channel == ChannelTag::Dev,
                ..ClientsConfig::default()
            },
            dashboard: DashboardOptions::new(),
            net: NetEnv::system(),
        }
    }
}

/// What the connected lanes share.
pub(crate) struct Shared {
    pub(crate) sessions: Arc<Sessions>,
    pub(crate) links: Arc<Links>,
    pub(crate) direct: Arc<Direct>,
    pub(crate) services: Arc<Services>,
    pub(crate) membership: OnceLock<Arc<Membership>>,
    pub(crate) core: OnceLock<Weak<Core>>,
    /// The account lane's node, once installed (held weakly: the lanes hold one another only one way).
    pub(crate) account: OnceLock<Weak<Account>>,
}

impl Shared {
    pub(crate) fn core(&self) -> Option<Arc<Core>> {
        self.core.get().and_then(Weak::upgrade)
    }
    pub(crate) fn account(&self) -> Option<Arc<Account>> {
        self.account.get().and_then(Weak::upgrade)
    }
}

/// The lanes of one node, connected.
pub struct NodeLanes {
    sessions: SessionsLane,
    links: LinksLane,
    discovery: DiscoveryLane,
    membership: MembershipLane,
    services: ServicesLane,
    clients: ClientsLane,
    /// The clients lane's account port, bound once the account lane is installed.
    account_port: Arc<crate::account::AccountClients>,
    account: AccountLane,
    dashboard: DashboardLane,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for NodeLanes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeLanes").finish_non_exhaustive()
    }
}

impl NodeLanes {
    /// Builds the lanes and connects their ports.
    pub fn new(opts: NodeOptions) -> Self {
        let sessions = SessionsLane::with_env(opts.net);
        let sx = sessions.sessions();
        let queue = sx.accept_queue();
        // The account lane comes first: the uplinks present its entitlement (P2-G's refresh loop).
        let account = AccountLane::new(opts.account);
        let mut lopts = opts.links;
        if lopts.entitlement.is_none() {
            lopts.entitlement = Some(account.entitlement());
        }
        let links = LinksLane::with_accept(lopts, Arc::clone(&queue));
        let mut dopts = opts.discovery;
        if dopts.forget_relay_winner.is_none() {
            let winners = sx.winners().clone();
            let dial_memory = sx.dial_memory().clone();
            dopts.forget_relay_winner = Some(Arc::new(move |node: &str| {
                winners.note_winner(node, false);
                dial_memory.forget_peer(node);
            }));
        }
        let discovery = DiscoveryLane::with_accept(dopts, queue);
        // Services need the opener before they are built, and the opener needs nothing but the shared state; the
        // shared state needs the services. The opener reads the services' state only through `Shared`, so it is
        // built over a cell the lane fills right after.
        let cell: Arc<OnceLock<Weak<Shared>>> = Arc::new(OnceLock::new());
        let mut scfg = opts.services;
        scfg.opener = Some(Arc::new(dial::DaemonOpener(Arc::clone(&cell))));
        if scfg.direct_candidates.is_none() {
            scfg.direct_candidates = Some(clients::direct_candidates(discovery.direct()));
        }
        let plan_links = Arc::downgrade(links.links());
        scfg.relay_plan = Some(Arc::new(move |core: &Core| {
            plan_links.upgrade().map_or_else(
                || (core.config().relay_list(), Vec::new()),
                |l| {
                    let p = l.relay_plan(core);
                    (p.mesh(), p.fallback)
                },
            )
        }));
        let services = ServicesLane::new(scfg);
        let shared = Arc::new(Shared {
            sessions: sx,
            links: Arc::clone(links.links()),
            direct: Arc::clone(discovery.direct()),
            services: services.services(),
            membership: OnceLock::new(),
            core: OnceLock::new(),
            account: OnceLock::new(),
        });
        let _ = cell.set(Arc::downgrade(&shared));
        let mut mopts = opts.membership;
        mopts.dialer = Some(Arc::new(dial::Dialer(Arc::downgrade(&shared))));
        mopts.relays = Some(Arc::new(dial::Relays(Arc::clone(&shared.links))));
        let membership = MembershipLane::new(mopts);
        let (ccfg, account_port) = clients::clients_config(&shared, opts.clients);
        let clients = ClientsLane::new(ccfg);
        let dashboard = DashboardLane::new(dashboard_options(opts.dashboard, &shared));
        NodeLanes {
            sessions,
            links,
            discovery,
            membership,
            services,
            clients,
            account_port,
            account,
            dashboard,
            shared,
        }
    }

    /// Installs every lane into `daemon`, in the order their ports need.
    pub fn install(&self, daemon: &mut Daemon) -> Result<(), String> {
        daemon.install(&self.sessions)?;
        daemon.install(&self.links)?;
        daemon.install(&self.discovery)?;
        daemon.install(&self.membership)?;
        daemon.install(&self.services)?;
        daemon.install(&self.clients)?;
        daemon.install(&Connect {
            shared: Arc::clone(&self.shared),
            membership: &self.membership,
        })?;
        self.install_account(daemon)?;
        daemon.install(&self.dashboard)
    }

    /// The account lane, with every handle it reads set before its install (P2-G hand-off 6), and the handles the
    /// other lanes take from it once it exists.
    fn install_account(&self, daemon: &mut Daemon) -> Result<(), String> {
        let m = self
            .membership
            .node()
            .ok_or("wiring: the membership lane is not installed")?;
        let clients = self
            .clients
            .clients()
            .ok_or("wiring: the clients lane is not installed")?;
        let hooks = self.account.hooks();
        hooks.set_membership(Arc::clone(&m))?;
        hooks.set_sessions(Arc::clone(&self.shared.sessions))?;
        hooks.set_links(Arc::clone(&self.shared.links))?;
        hooks.set_services(Arc::clone(&self.shared.services))?;
        // the services lane tells the clients lane what it made visible; the clients lane is the account's ClientHooks
        clients::connect_clients(&self.shared, &clients, hooks)?;
        daemon.install(&self.account)?;
        let account = self
            .account
            .node()
            .ok_or("wiring: the account lane is not installed")?;
        if self.shared.account.set(Arc::downgrade(&account)).is_err() {
            return Err("wiring: already installed".into());
        }
        clients::connect_account(&self.account_port, &account)?;
        // Every outgoing join drains the account admissions under way (P2-G hand-off 9, `outgoing.go:16-33`), and the
        // account steps of replaceMesh, leave and revoke run in membership's operations (`ops.go:60-63,118-137,300-332`).
        m.set_admission_drain(account.admission_drain())?;
        m.set_account_hooks(account.membership_hooks())?;
        Ok(())
    }

    pub fn sessions(&self) -> &SessionsLane {
        &self.sessions
    }
    pub fn links(&self) -> &LinksLane {
        &self.links
    }
    pub fn discovery(&self) -> &DiscoveryLane {
        &self.discovery
    }
    pub fn membership(&self) -> &MembershipLane {
        &self.membership
    }
    pub fn services(&self) -> &ServicesLane {
        &self.services
    }
    pub fn clients(&self) -> &ClientsLane {
        &self.clients
    }
    pub fn account(&self) -> &AccountLane {
        &self.account
    }
    pub fn dashboard(&self) -> &DashboardLane {
        &self.dashboard
    }
}

/// The dashboard's hooks (P2-I decision 4): the state answer starts a presence sync with every member (P2-B's
/// `refresh_presence`) and lists the account lane's pending requests (P2-G's book, `dashboard.go:607-609`). Both read
/// the shared state weakly, so the dashboard keeps neither lane alive.
fn dashboard_options(mut d: DashboardOptions, shared: &Arc<Shared>) -> DashboardOptions {
    if d.presence.is_none() {
        let w = Arc::downgrade(shared);
        d.presence = Some(Arc::new(move || {
            if let Some(m) = w.upgrade().and_then(|s| s.membership.get().cloned()) {
                m.refresh_presence();
            }
        }));
    }
    if d.pending.is_none() {
        let w = Arc::downgrade(shared);
        d.pending = Some(Arc::new(move || {
            w.upgrade()
                .and_then(|s| s.account())
                .map_or_else(Vec::new, |a| a.dashboard_pending())
        }));
    }
    d
}

/// The lane that connects what exists only once the others are installed.
struct Connect<'a> {
    shared: Arc<Shared>,
    membership: &'a MembershipLane,
}

/// The mesh and this node's own addrs record counter in it (`addrsN` of this node in the view).
fn own_addrs(core: &Core) -> (String, u64) {
    let v = core.view();
    let n = v
        .members
        .get(&core.keys().sign_pub)
        .map_or(0, |m| m.addrs_n);
    (v.mesh_id.clone(), n)
}

impl Lane for Connect<'_> {
    fn name(&self) -> &'static str {
        "wiring"
    }

    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        let core = Arc::clone(at.core());
        let m = self
            .membership
            .node()
            .ok_or("wiring: the membership lane is not installed")?;
        if self.shared.membership.set(Arc::clone(&m)).is_err()
            || self.shared.core.set(Arc::downgrade(&core)).is_err()
        {
            return Err("wiring: already installed".into());
        }
        let sx = &self.shared.sessions;
        sx.set_desk(DeskPath::Mesh, Arc::new(desks::MeshDesk(Arc::clone(&m))));
        sx.set_desk(DeskPath::Join, Arc::new(desks::JoinDesk(Arc::clone(&m))));
        sx.set_desk(
            DeskPath::Service,
            Arc::new(desks::ServiceDesk {
                services: Arc::clone(&self.shared.services),
                traffic: Arc::clone(sx.traffic()),
            }),
        );
        sx.add_signals(Arc::new(desks::NodeSignals {
            membership: Arc::downgrade(&m),
            links: Arc::downgrade(&self.shared.links),
        }));
        let links = Arc::downgrade(&self.shared.links);
        sx.traffic().set_paths(Arc::new(move |core: &Core| {
            links.upgrade().map_or_else(Vec::new, |l| {
                let p = l.relay_plan(core);
                p.learned.into_iter().chain(p.fallback).collect()
            })
        }));
        let traffic = Arc::clone(sx.traffic());
        at.op(
            "traffic.report",
            Arc::new(move |call: OpCall| -> OpFuture {
                let traffic = Arc::clone(&traffic);
                Box::pin(async move {
                    let mut conn = call.conn;
                    let answer = match traffic.report(&call.core, &call.line) {
                        Ok(()) => b"{\"t\":\"counted\"}\n".to_vec(),
                        Err(e) => error_line(&e.to_string()),
                    };
                    let _ = conn.write(&answer).await;
                })
            }),
        )?;
        // Subscribed here, before any lane task runs, so no record discovery signs at its start or wake is missed.
        let ups = self.shared.links.ups();
        let wakes = self.shared.links.wakes();
        let events = core.bus().subscribe();
        let addrs = own_addrs(&core);
        // The daemon's own task keeps the shared state for as long as the daemon runs, so a caller that drops
        // `NodeLanes` right after installing them still gets working dialers and openers (they hold it weakly).
        let keep = Arc::clone(&self.shared);
        at.task(Box::new(move |core, stop| {
            Box::pin(async move {
                tokio::join!(
                    push_loop(m, Arc::clone(&core), stop.clone(), ups, events, addrs),
                    wake::wake_loop(Arc::clone(&keep), core, stop, wakes),
                );
                drop(keep);
            })
        }));
        Ok(())
    }
}

/// Pushes the mesh to every member each time a current uplink comes up and after this node signed a new addrs record;
/// at most one push wave runs at a time, with any triggers arriving mid-wave coalesced into a single follow-up wave.
/// Any wave still running when the daemon stops ends with it (Go's `d.spawn` under `runCtx`).
async fn push_loop(
    m: Arc<Membership>,
    core: Arc<Core>,
    mut stop: StopSignal,
    mut ups: tokio::sync::watch::Receiver<u64>,
    mut events: tokio::sync::broadcast::Receiver<Event>,
    (mut mesh, mut addrs_n): (String, u64),
) {
    let mut pushes = JoinSet::new();
    let mut dirty = false;
    let spawn_wave = |pushes: &mut JoinSet<()>| {
        let m = Arc::clone(&m);
        pushes.spawn(async move {
            m.push_all().await;
        });
    };
    let trigger = |pushes: &mut JoinSet<()>, dirty: &mut bool| {
        if pushes.is_empty() {
            spawn_wave(pushes);
        } else {
            *dirty = true;
        }
    };
    loop {
        tokio::select! {
            r = ups.changed() => {
                if r.is_err() {
                    break;
                }
                trigger(&mut pushes, &mut dirty);
            }
            e = events.recv() => match e {
                Ok(Event::ViewChanged { .. }) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let (now, n) = own_addrs(&core);
                    if now != mesh {
                        // a join or adopt: the counter starts over in the new mesh
                        mesh = now;
                        addrs_n = 0;
                    }
                    if n > addrs_n {
                        addrs_n = n;
                        trigger(&mut pushes, &mut dirty);
                    }
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            },
            Some(_) = pushes.join_next(), if !pushes.is_empty() => {
                if dirty {
                    dirty = false;
                    spawn_wave(&mut pushes);
                }
            }
            _ = stop.stopped() => break,
        }
    }
    pushes.shutdown().await;
}
