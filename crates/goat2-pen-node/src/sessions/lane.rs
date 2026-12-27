//! The lane: [`SessionsLane`] installs the accept loop, the session meter and the traffic window into the daemon,
//! and [`Sessions`] is what other lanes share: the accept queue their uplinks and listeners feed, the desks they
//! serve paths with, and the outgoing race to a member.
//!
//! Owner: lane P2-D (sessions). Ports `pen/internal/daemon/accept.go:33-44` (`acceptLoop`) and `race.go`.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::{Link, LinkError, close_code};
use goat2_pen_net::pathrace::offline_memory::{OFFLINE_MAX_WAIT, OfflineMemory};
use goat2_pen_net::pathrace::plan::RelayWinnerCache;
use goat2_pen_net::pathrace::runtime::{
    NetDialer, PathDialer, Race, RaceError, RaceWin, StartError,
};
use goat2_pen_net::socket::{DialOptions, NetEnv};
use goat2_pen_net::uplink::AcceptQueue;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::noise::SessionPayload;
use tokio::task::JoinSet;

use super::accept::handle_open;
use super::desk::{Desk, DeskPath, Signals};
use super::live::{gate_dial, hold_member, refused_code};
use super::meter::MeterBook;
use super::race::{Initiator, Target, control_stream};
use super::secure::Secure;
use super::traffic::TrafficBook;
use crate::runtime::{Core, Install, Lane, StopSignal, TaskFuture};

/// How long the accept loop waits, once the daemon stops, for its sessions to end (the gate already closed them).
pub const SESSION_DRAIN: Duration = Duration::from_secs(5);

/// Bounds how long a remembered 4404 holds back a `goat2-raft` stream (Go `raftOfflineWait`, #7079:
/// 1 s caused 0 elections in 960 restart-sweep runs).
const RAFT_OFFLINE_WAIT: Duration = Duration::from_secs(1);
const RAFT_SERVICE: &str = "goat2-raft";

/// Where a race may reach a member.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Paths {
    /// Direct candidates (P2-F's `addrs`).
    pub direct: Vec<String>,
    /// This node's relays, the member's primary first when it has one.
    pub relays: Vec<String>,
    /// Relays tried once every relay failed without the member's answer (P2-C's relay recovery).
    pub fallback: Vec<String>,
}

impl Paths {
    /// The relays in config.json, nothing else.
    pub fn configured(core: &Core) -> Self {
        Self {
            relays: core.config().relay_list(),
            ..Self::default()
        }
    }
}

/// An outgoing session that won its race. The session keeps its own place at the admission gate while a handle to it
/// lives: a view that drops the member or this node cuts it 4401, the fail-closed state and the shutdown 4404.
#[derive(Debug)]
pub struct Opened {
    pub session: Arc<Secure>,
    /// The path label (the relay URL, or `direct`).
    pub label: String,
    /// The URL that won (a direct candidate's own URL).
    pub url: String,
}

/// What the sessions lane shares with the others.
pub struct Sessions {
    accept: Arc<AcceptQueue>,
    identity: OnceLock<Arc<PenIdentity>>,
    desks: RwLock<HashMap<DeskPath, Arc<dyn Desk>>>,
    signals: RwLock<Vec<Arc<dyn Signals>>>,
    meters: Arc<MeterBook>,
    traffic: Arc<TrafficBook>,
    winners: RelayWinnerCache,
    offline: OfflineMemory,
    env: NetEnv,
    dialer: RwLock<Option<Arc<dyn PathDialer>>>,
}

impl std::fmt::Debug for Sessions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sessions").finish_non_exhaustive()
    }
}

impl Sessions {
    fn new(env: NetEnv) -> Self {
        Self {
            accept: AcceptQueue::new(),
            identity: OnceLock::new(),
            desks: RwLock::new(HashMap::new()),
            signals: RwLock::new(Vec::new()),
            meters: Arc::new(MeterBook::default()),
            traffic: Arc::new(TrafficBook::new(env.clock.clone())),
            winners: RelayWinnerCache::new(),
            offline: OfflineMemory::new(env.clock.clone()),
            env,
            dialer: RwLock::new(None),
        }
    }

    /// The queue every uplink (P2-C, `Uplink::new_into`) and the direct listener (P2-F, `DirectOptions::accept`)
    /// hand their sessions to (Go's `d.accept`).
    pub fn accept_queue(&self) -> Arc<AcceptQueue> {
        Arc::clone(&self.accept)
    }

    /// Serves `path` with `desk` (replacing any earlier one).
    pub fn set_desk(&self, path: DeskPath, desk: Arc<dyn Desk>) {
        self.desks
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path, desk);
    }

    /// Adds `s` to the signals admission reads (each lane adds its own).
    pub fn add_signals(&self, s: Arc<dyn Signals>) {
        self.signals
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .push(s);
    }

    /// Races over `dialer` instead of the network (tests, and a lane that wraps the relay dial).
    pub fn set_dialer(&self, dialer: Arc<dyn PathDialer>) {
        *self.dialer.write().unwrap_or_else(|e| e.into_inner()) = Some(dialer);
    }

    pub(crate) fn desk(&self, path: DeskPath) -> Option<Arc<dyn Desk>> {
        self.desks
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&path)
            .cloned()
    }

    pub(crate) fn signals(&self) -> Vec<Arc<dyn Signals>> {
        self.signals
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn identity(&self) -> Option<Arc<PenIdentity>> {
        self.identity.get().cloned()
    }

    /// The session meter.
    pub fn meters(&self) -> &Arc<MeterBook> {
        &self.meters
    }

    /// `kickLiveSessionsByNodeID` (`pen/internal/daemon/revocation.go:602-629`): closes with 4401 every live member
    /// session of `node_id` (accepted, or dialed with [`Self::open_member`]) that is not deferred; how many it closed.
    pub fn kick_members(&self, node_id: &str) -> usize {
        self.meters.members().kick(node_id)
    }

    /// The traffic window (P2-B's `traffic.report` calls [`TrafficBook::report`]).
    pub fn traffic(&self) -> &Arc<TrafficBook> {
        &self.traffic
    }

    /// The relay-winner cache the races share.
    pub fn winners(&self) -> &RelayWinnerCache {
        &self.winners
    }

    /// Shared 4404 offline memory for `service.dial` (`Mode::Any`).
    pub fn offline_memory(&self) -> &OfflineMemory {
        &self.offline
    }

    /// The network environment the races and the traffic window run on.
    pub fn env(&self) -> &NetEnv {
        &self.env
    }

    /// Opens a kind 0x01 session with `payload` to `target` by racing `paths` (Go `openMemberPathsFallback`), and
    /// holds it at the admission gate as a dialed session. The race itself is held at the gate before its first dial:
    /// a node that failed closed or stops never dials, and one that fails closed (or drops the member) mid-race cancels
    /// it. `owner` cancels the race too.
    pub async fn open_member(
        &self,
        core: &Arc<Core>,
        target: &Target,
        payload: SessionPayload,
        paths: &Paths,
        owner: &Cancel,
    ) -> Result<Opened, RaceError> {
        self.open_member_as(core, target, payload, paths, owner, true, false)
            .await
    }

    /// [`Self::open_member`] with optional `OfflineMemory` fast-fail (`service.dial` `Mode::Any`).
    pub async fn open_member_with_offline(
        &self,
        core: &Arc<Core>,
        target: &Target,
        payload: SessionPayload,
        paths: &Paths,
        owner: &Cancel,
        use_offline_memory: bool,
    ) -> Result<Opened, RaceError> {
        self.open_member_as(
            core,
            target,
            payload,
            paths,
            owner,
            true,
            use_offline_memory,
        )
        .await
    }

    /// [`Self::open_member`] for a mesh push: held only while the member is one, never on this node's own
    /// membership, so a node that just signed its own revoke (`leave`) still pushes it (Go's push sessions are never
    /// registered, `push.go:164-174`). The fail-closed state and the shutdown still end it.
    pub async fn open_member_push(
        &self,
        core: &Arc<Core>,
        target: &Target,
        payload: SessionPayload,
        paths: &Paths,
        owner: &Cancel,
    ) -> Result<Opened, RaceError> {
        self.open_member_as(core, target, payload, paths, owner, false, false)
            .await
    }

    #[allow(clippy::too_many_arguments)] // reason: internal open_member helper carrying target, payload, paths, cancel, and offline-memory mode flags
    async fn open_member_as(
        &self,
        core: &Arc<Core>,
        target: &Target,
        payload: SessionPayload,
        paths: &Paths,
        owner: &Cancel,
        need_self: bool,
        use_offline_memory: bool,
    ) -> Result<Opened, RaceError> {
        let Some(identity) = self.identity() else {
            return Err(RaceError::Start(StartError::Other(
                "the sessions lane is not installed".into(),
            )));
        };
        let race_cancel = owner.child();
        let peer = goat2_pen_proto::identity::encode_b64url(&target.noise_pub);
        let gate = gate_dial(core, &peer, &race_cancel, need_self)
            .map_err(|e| RaceError::Start(StartError::Link(LinkError::closed(refused_code(&e)))))?;
        let dialer = self
            .dialer
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let dialer: Arc<dyn PathDialer> = dialer.unwrap_or_else(|| {
            Arc::new(NetDialer {
                env: self.env.clone(),
                opts: DialOptions {
                    control: control_stream(&payload),
                    ..DialOptions::default()
                },
            })
        });
        let seen_before = if need_self && use_offline_memory {
            core.view()
                .member_by_noise(&peer)
                .and_then(|m| core.seen(&m.sign_pub))
                .map_or(0, |s| s.sightings)
        } else {
            0
        };
        let offline_dial = if need_self && use_offline_memory && payload.stream == "service" {
            let max_wait = if payload.name.as_deref() == Some(RAFT_SERVICE) {
                RAFT_OFFLINE_WAIT
            } else {
                OFFLINE_MAX_WAIT
            };
            let basis = format!(
                "{}\0{}\0{}",
                core.records(),
                paths.relays.join("\n"),
                paths.fallback.join("\n")
            );
            Some(self.offline.dial(&target.node_id, &peer, max_wait, &basis))
        } else {
            None
        };
        let initiator = Initiator {
            channel: core.channel(),
            identity,
            pq: core.settings().pq_mode,
            cancel: race_cancel.clone(),
        };
        let mut race = Race::new(self.env.clock.clone(), self.winners.clone());
        race.offline = offline_dial.clone();
        let opened_race = race
            .open(
                dialer,
                &paths.direct,
                &paths.relays,
                &paths.fallback,
                &target.node_id,
                initiator.start_fn(target.clone(), payload),
                &race_cancel,
            )
            .await;
        let RaceWin { secure, label, url } = match opened_race {
            Ok(win) => {
                if let Some(off) = &offline_dial {
                    off.end();
                }
                win
            }
            Err(err) => {
                if let Some(off) = &offline_dial {
                    let is_offline_err = matches!(
                        &err,
                        RaceError::Start(s) if s.code() == close_code::OFFLINE
                    );
                    if is_offline_err && !race_cancel.is_cancelled() && off.all_relays_offline() {
                        core.mark_seen_offline_if_unchanged(&peer, seen_before);
                    }
                    off.end();
                }
                return Err(err);
            }
        };
        let session = Arc::new(secure);
        let deferred = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // The race's hold is released only once the session holds its own place, so no sweep falls between them.
        let held = hold_member(core, &session, need_self, &deferred);
        drop(gate);
        match held {
            Ok(()) => {
                if need_self {
                    self.offline.forget_peer(&peer);
                    let via = if label == goat2_pen_net::direct::DIRECT_LABEL {
                        ""
                    } else {
                        label.as_str()
                    };
                    core.mark_seen(&peer, true, via);
                    // Go registers a `service.dial` stream (`servicedial.go:220`), never a push (`push.go:164-174`).
                    self.meters.members().note(&session);
                }
                Ok(Opened {
                    session,
                    label,
                    url,
                })
            }
            Err(e) => {
                let code = refused_code(&e);
                session.close(code).await;
                Err(RaceError::Start(StartError::Link(LinkError::closed(code))))
            }
        }
    }
}

/// The sessions lane.
#[derive(Debug, Clone)]
pub struct SessionsLane(Arc<Sessions>);

impl Default for SessionsLane {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionsLane {
    /// A lane on the system network environment.
    pub fn new() -> Self {
        Self::with_env(NetEnv::system())
    }

    /// A lane on `env` (its clock runs the traffic window and the races).
    pub fn with_env(env: NetEnv) -> Self {
        Self(Arc::new(Sessions::new(env)))
    }

    /// What the lane shares with the others.
    pub fn sessions(&self) -> Arc<Sessions> {
        Arc::clone(&self.0)
    }
}

async fn accept_loop(sx: Arc<Sessions>, core: Arc<Core>, mut stop: StopSignal) {
    let mut handlers = JoinSet::new();
    let mut events = core.bus().subscribe();
    loop {
        tokio::select! {
            c = sx.accept.accept() => match c {
                Some(conn) => {
                    handlers.spawn(handle_open(Arc::clone(&sx), Arc::clone(&core), conn));
                }
                None => break,
            },
            ev = events.recv() => match ev {
                Ok(crate::runtime::Event::ViewChanged { .. } | crate::runtime::Event::LinkChanged)
                | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    sx.offline.reset();
                }
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Closed) => {}
            },
            Some(_) = handlers.join_next(), if !handlers.is_empty() => {}
            _ = stop.stopped() => break,
        }
    }
    // The shutdown already closed every session at the gate; their handlers end with them.
    let drained = tokio::time::timeout(SESSION_DRAIN, async {
        while handlers.join_next().await.is_some() {}
    })
    .await;
    if drained.is_err() {
        handlers.shutdown().await;
    }
}

impl Lane for SessionsLane {
    fn name(&self) -> &'static str {
        "sessions"
    }

    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        let core = Arc::clone(at.core());
        let id = core
            .home()
            .load_identity()
            .map_err(|e| format!("sessions: identity: {e}"))?
            .ok_or_else(|| "sessions: no identity in this state directory".to_owned())?;
        if id.node_id() != core.keys().node_id || id.noise_pub_b64() != core.keys().noise_pub {
            return Err("sessions: identity.json changed since the daemon loaded it".into());
        }
        if self.0.identity.set(Arc::new(id)).is_err() {
            return Err("sessions: this lane is already installed".into());
        }
        self.0.traffic.bind(&core);
        at.traffic(Arc::clone(&self.0.traffic) as _)?;
        at.sessions(Arc::clone(&self.0.meters) as _)?;
        let sx = Arc::clone(&self.0);
        at.task(Box::new(move |core, stop| -> TaskFuture {
            Box::pin(accept_loop(sx, core, stop))
        }));
        Ok(())
    }
}
