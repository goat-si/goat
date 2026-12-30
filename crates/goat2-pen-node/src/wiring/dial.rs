//! The outgoing sessions the other lanes ask for, over the sessions lane's initiator and race (P2-D): membership's
//! pushes and token joins (P2-B's [`MemberDialer`]), `service.dial*` (P2-E's [`SessionOpener`] in the daemon) and
//! the CLI's `pipe` and `forward` ([`cli_opener`]); and the relay knowledge membership reads (P2-C's
//! [`RelayHooks`]).
//!
//! Owner: the P2-A integrator (`P2-2a-wire`). Ports `pen/internal/daemon/push.go:164-174,189-301` (`push`'s dial,
//! `DialRetries`, `OpenAny`, `Join`'s session), `servicedial.go:170-233`, `race.go:62-81` and the CLI's dials
//! (`OpenServicePath`, `OpenTCPVia`).

use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::{Link, LinkError, close_code};
use goat2_pen_net::pathrace::dial_memory::DialMemory;
use goat2_pen_net::pathrace::offline_memory::{OFFLINE_MAX_WAIT, OfflineMemory};
use goat2_pen_net::pathrace::plan::RelayWinnerCache;
use goat2_pen_net::pathrace::runtime::{NetDialer, Pending as _, Race, RaceError, StartError};
use goat2_pen_net::socket::{DialOptions, NetEnv, Racer};
use goat2_pen_proto::identity::{PenIdentity, encode_b64url, node_id};
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::set::RecordSet;
use goat2_pen_proto::mesh::view::Member;
use goat2_pen_proto::noise::{KIND_JOIN, PqMode, SessionPayload, invite_id, join_psk};
use goat2_pen_proto::tokens::invite::InviteToken;
use goat2_pen_proto::wire::ChannelTag;

use super::Shared;
use crate::account::check_joined;
use crate::links::Links;
use crate::membership::{JoinError, MemberDialer, MeshLink, RelayHooks, join_error, join_session};
use crate::runtime::{Core, Live, LiveKey};
use crate::services::opener::{
    OpenFailure, OpenFuture, OpenRequest, Opened, SessionOpener, Target,
};
use crate::sessions::live::refused_code;
use crate::sessions::race::{Initiator, control_stream};
use crate::sessions::{Paths, Secure, Target as Peer};
use crate::standby::StandbyPolicy;
use goat2_pen_net::traffic::Metered;

/// How often a join retries a relay that answered 4404 (the inviter's uplink may be registering; `DialRetries`).
pub const DIAL_RETRIES: [Duration; 3] = [
    Duration::from_millis(300),
    Duration::from_secs(1),
    Duration::from_secs(2),
];

fn payload(stream: &str) -> SessionPayload {
    SessionPayload {
        v: 1,
        stream: stream.into(),
        port: None,
        invite: None,
        name: None,
        refusal: None,
        assertion: None,
        temp_web_grant: None,
        pq: None,
        rekey: None,
    }
}

fn target_payload(t: &Target) -> SessionPayload {
    match t {
        Target::Service(name) => SessionPayload::service(name.clone(), false),
        Target::Tcp(port) => SessionPayload::tcp(*port),
    }
}

/// A race's failure as a link error (Go's `relay.CodeOf` keeps the close code).
fn race_link_error(e: RaceError) -> LinkError {
    match e {
        RaceError::Start(StartError::Link(l)) => l,
        RaceError::Start(s) if s.code() != 0 => LinkError::closed(s.code()),
        e => LinkError::Failed(e.to_string()),
    }
}

fn start_link_error(e: StartError) -> LinkError {
    match e {
        StartError::Link(l) => l,
        s if s.code() != 0 => LinkError::closed(s.code()),
        s => LinkError::Failed(s.to_string()),
    }
}

fn open_failure(e: &RaceError) -> OpenFailure {
    let code = match e {
        RaceError::Start(s) => s.code(),
        _ => 0,
    };
    OpenFailure {
        code,
        error: e.to_string(),
    }
}

fn peer_of(node_id: &str, noise_pub: &str) -> Result<Peer, LinkError> {
    let noise_pub = b64::decode_key(noise_pub)
        .ok_or_else(|| LinkError::Failed(format!("bad noise key for {node_id}")))?;
    Ok(Peer {
        node_id: node_id.to_owned(),
        noise_pub,
    })
}

/// P2-B's dialer. A weak link: membership owns the dialer and the shared state owns membership, so a strong one would
/// keep a stopped node's lanes alive.
pub(super) struct Dialer(pub(super) Weak<Shared>);

impl Dialer {
    fn shared(&self) -> Result<Arc<Shared>, LinkError> {
        self.0
            .upgrade()
            .ok_or_else(|| LinkError::closed(close_code::OFFLINE))
    }
}

impl MemberDialer for Dialer {
    fn open_mesh<'a>(
        &'a self,
        core: &'a Arc<Core>,
        m: &'a Member,
    ) -> BoxFuture<'a, Result<(MeshLink, String), LinkError>> {
        Box::pin(async move {
            let shared = self.shared()?;
            let peer = peer_of(&m.node_id, &m.noise_pub)?;
            let paths = super::clients::member_paths(&shared, core, m);
            let owner = Cancel::new();
            let _cancel = CancelOnDrop(owner.clone());
            let opened = shared
                .sessions
                .open_member_push(core, &peer, payload("mesh"), &paths, &owner)
                .await
                .map_err(race_link_error)?;
            Ok((opened.session as MeshLink, opened.label))
        })
    }

    fn open_join<'a>(
        &'a self,
        core: &'a Arc<Core>,
        _id: &'a PenIdentity,
        tok: &'a InviteToken,
        name: &'a str,
    ) -> BoxFuture<'a, Result<MeshLink, LinkError>> {
        Box::pin(async move {
            let shared = self.shared()?;
            let env = shared.sessions.env().clone();
            // The sessions lane's identity is the daemon's (checked at its install), the one membership passes.
            let id = shared
                .sessions
                .identity()
                .ok_or_else(|| LinkError::Failed("the sessions lane is not installed".into()))?;
            // Held at the admission gate from before the first dial until membership holds the link itself: the
            // fail-closed state or the stop cancels every dial, handshake and retry wait of the join (Go's ctx,
            // push.go:213,292-296), and a node already failed closed or stopping never dials.
            let cancel = Cancel::new();
            let _cancel = CancelOnDrop(cancel.clone());
            let on_close = cancel.clone();
            let key = core
                .admit(Live {
                    keep: Box::new(|_| true),
                    close: Box::new(move |_| on_close.cancel()),
                })
                .map_err(|e| LinkError::closed(refused_code(&e)))?;
            let _held = Release(Arc::clone(core), Some(key));
            let from = JoinFrom {
                channel: core.channel(),
                env: &env,
                pq: core.settings().pq_mode,
                standby: core.standby(),
            };
            let s = open_join(&from, id, tok, name, &cancel).await?;
            Ok(Arc::new(s) as MeshLink)
        })
    }
}

/// Releases a place at the admission gate when dropped.
struct Release(Arc<Core>, Option<LiveKey>);

impl Drop for Release {
    fn drop(&mut self) {
        if let Some(k) = self.1.take() {
            self.0.release(k);
        }
    }
}

/// What a join ended by its `cancel` answers (Go's `ctx.Err()`).
const CANCELED: &str = "context canceled";

/// What a join's dials need from the process that joins.
#[derive(Debug, Clone, Copy)]
pub struct JoinFrom<'a> {
    pub channel: ChannelTag,
    pub env: &'a NetEnv,
    pub pq: PqMode,
    pub standby: &'a StandbyPolicy,
}

/// `Join`'s session: a kind 0x03 `join` session to the inviter of `tok` over its relays (`OpenAny`), with the
/// invite's PSK; a relay that answers 4404 is tried again after each of [`DIAL_RETRIES`]. `cancel` ends every dial,
/// handshake and wait of it at once (the claimed link is closed).
pub async fn open_join(
    from: &JoinFrom<'_>,
    id: Arc<PenIdentity>,
    tok: &InviteToken,
    name: &str,
    cancel: &Cancel,
) -> Result<Secure, LinkError> {
    let JoinFrom { channel, pq, .. } = *from;
    let inviter = node_id(&tok.sign_pub);
    let psk = Arc::new(join_psk(
        channel,
        tok.secret.as_slice(),
        &inviter,
        &tok.noise_pub,
    ));
    let mut p = payload("join");
    p.invite = Some(invite_id(channel, tok.secret.as_slice()));
    p.name = Some(name.to_owned());
    let initiator = Initiator {
        channel,
        identity: id,
        pq,
        cancel: cancel.clone(),
    };
    let peer = Peer {
        node_id: inviter.clone(),
        noise_pub: tok.noise_pub,
    };
    let mut attempt = 0;
    loop {
        let opened = open_any(from, &tok.relays, &peer, cancel, |conn| {
            let (initiator, peer, p, psk) =
                (initiator.clone(), peer.clone(), p.clone(), Arc::clone(&psk));
            async move {
                let pending = initiator
                    .start_kind(conn, &peer, KIND_JOIN, Some(**psk), p)
                    .await?;
                pending.confirm().await
            }
        })
        .await;
        match opened {
            Ok(s) => return Ok(s),
            Err(e) if e.code() == close_code::OFFLINE && attempt < DIAL_RETRIES.len() => {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Err(LinkError::Failed(CANCELED.into())),
                    () = tokio::time::sleep(DIAL_RETRIES[attempt]) => {}
                }
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// `daemon.Join` (`push.go:276-307`): joins the mesh `tok` invites to from a process without a daemon and returns its verified
/// records, saving nothing. `within` bounds the whole join, its session included.
pub async fn join_by_token(
    from: &JoinFrom<'_>,
    id: Arc<PenIdentity>,
    tok: &InviteToken,
    name: &str,
    within: Duration,
) -> Result<RecordSet, String> {
    let channel = from.channel;
    let session = |e: LinkError| join_error(&JoinError::Session(e.into()));
    let deadline = tokio::time::Instant::now() + within;
    // dropping the join on the deadline closes nothing by itself: the cancel ends a dial or a handshake under way
    let owner = Cancel::new();
    let _cancel = CancelOnDrop(owner.clone());
    let join = async {
        let link = open_join(from, Arc::clone(&id), tok, name, &owner)
            .await
            .map_err(session)?;
        let joined = join_session(&link, &id, channel, name, deadline, &|| None).await;
        link.close(close_code::NORMAL).await;
        joined.map_err(|e| join_error(&e))
    };
    let (mesh_id, records) = tokio::time::timeout_at(deadline, join)
        .await
        .map_err(|_| "the join did not finish in time: context deadline exceeded".to_owned())??;
    check_joined(channel, &id.sign_pub_b64(), &mesh_id, &records)
}

/// `OpenAny`: reaches `node` through the first of `relays` to answer and runs `handshake` on it; a relay whose
/// handshake fails for another reason than a refusal (4401) or a crypto failure (4400) is dropped and the rest race
/// again. Control sessions. `cancel` wins over a dial or handshake that could still complete; the claimed link is
/// closed then.
async fn open_any<F, Fut>(
    from: &JoinFrom<'_>,
    relays: &[String],
    peer: &Peer,
    cancel: &Cancel,
    handshake: F,
) -> Result<Secure, LinkError>
where
    F: Fn(goat2_pen_net::conn::BoxConn) -> Fut,
    Fut: std::future::Future<Output = Result<Secure, StartError>>,
{
    let opts = DialOptions {
        control: true,
        ..DialOptions::default()
    };
    let mut left = relays.to_vec();
    let mut last: Option<LinkError> = None;
    while !left.is_empty() {
        if cancel.is_cancelled() {
            return Err(LinkError::Failed(CANCELED.into()));
        }
        let standby = from.standby.dial(&encode_b64url(&peer.noise_pub));
        let racer = Racer {
            roles: from.standby.roles(),
            standby: Some(Arc::clone(&standby)),
            ..Racer::default()
        };
        let dialed = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(LinkError::Failed(CANCELED.into())),
            r = racer.dial(from.env, &left, &peer.node_id, &opts) => r,
        };
        let (conn, used) = match dialed {
            Ok(x) => x,
            Err(e) => return Err(last.unwrap_or(e)),
        };
        let shaken = tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            r = handshake(conn.clone()) => Some(r),
        };
        match shaken {
            None => {
                conn.close(close_code::NORMAL).await;
                return Err(LinkError::Failed(CANCELED.into()));
            }
            Some(Ok(s)) if cancel.is_cancelled() => {
                s.close(close_code::NORMAL).await;
                return Err(LinkError::Failed(CANCELED.into()));
            }
            Some(Ok(s)) => {
                standby.reached();
                return Ok(s);
            }
            Some(Err(e)) => {
                conn.close(close_code::NORMAL).await;
                let e = start_link_error(e);
                if matches!(e.code(), close_code::NOT_ADMITTED | close_code::CRYPTO) {
                    return Err(e);
                }
                last = Some(e);
                left.retain(|u| *u != used);
            }
        }
    }
    Err(last.unwrap_or_else(|| LinkError::Failed("relay: no relays".into())))
}

/// P2-C's relay knowledge for membership.
pub(super) struct Relays(pub(super) Arc<Links>);

impl RelayHooks for Relays {
    fn mesh_relays(&self, core: &Core) -> Vec<String> {
        self.0.relay_plan(core).mesh()
    }
    fn forget_learned(&self, core: &Core) {
        self.0.forget_learned(core);
    }
    fn any_replaced(&self, _core: &Core) -> bool {
        self.0.any_replaced()
    }
    fn note_member_relay(&self, _core: &Core, url: &str) {
        self.0.note_member_relay(url);
    }
    fn redial_disconnected(&self, core: &Core) {
        self.0.redial_disconnected(core);
    }
}

/// `service.dial*` in the daemon: the sessions lane's race, held at the daemon's admission gate; a member that
/// answered on a relay is noted for relay recovery (`servicedial.go:233`), and the stream's bytes are counted in the
/// traffic window under the path that won (`servicedial.go:238-242`).
pub(super) struct DaemonOpener(pub(super) Arc<OnceLock<Weak<Shared>>>);

impl SessionOpener for DaemonOpener {
    fn open(&self, request: OpenRequest) -> OpenFuture {
        let shared = self.0.get().and_then(Weak::upgrade);
        Box::pin(async move {
            let no_daemon = || OpenFailure {
                code: close_code::OFFLINE,
                error: "the pen daemon is stopping".into(),
            };
            let shared = shared.ok_or_else(no_daemon)?;
            let core = shared.core().ok_or_else(no_daemon)?;
            let peer = peer_of(&request.node_id, &request.noise_pub).map_err(|e| OpenFailure {
                code: 0,
                error: e.to_string(),
            })?;
            let paths = Paths {
                direct: request.direct,
                relays: request.relays,
                fallback: request.fallback,
            };
            // Dropping this future (the program hung up, the gate closed the dial) cancels the race.
            let owner = Cancel::new();
            let _cancel = CancelOnDrop(owner.clone());
            let opened = shared
                .sessions
                .open_member(
                    &core,
                    &peer,
                    target_payload(&request.target),
                    &paths,
                    &owner,
                )
                .await
                .map_err(|e| open_failure(&e))?;
            shared.links.note_member_relay(&opened.label);
            let traffic = Arc::clone(shared.sessions.traffic());
            let path = if traffic.paths(&core).contains(&opened.label) {
                opened.label.clone()
            } else {
                String::new()
            };
            let node = request.node_id.clone();
            let metered = Metered::new(
                opened.session,
                Arc::new(move |i, o| {
                    let _ = traffic.add(&node, &path, i, o);
                }),
            );
            Ok(Opened {
                link: Arc::new(metered) as Arc<dyn Link>,
                used: opened.label,
                winner: opened.url,
            })
        })
    }
}

/// Cancels a race whose caller went away.
struct CancelOnDrop(Cancel);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// The CLI's opener (`pipe`, `forward`): the same initiator and path race, from the CLI process with this node's
/// identity and the process PQ policy, no admission gate (there is no daemon in this process).
///
/// A one-shot command lives too short for [`OfflineMemory`] to matter, a `forward` does not; the standby backoff is the
/// home's file, so it holds for both and for the daemon.
pub fn cli_opener(
    channel: ChannelTag,
    id: Arc<PenIdentity>,
    pq: PqMode,
    standby: StandbyPolicy,
) -> Arc<dyn SessionOpener> {
    let env = NetEnv::system();
    Arc::new(CliOpener {
        channel,
        id,
        pq,
        dial_memory: DialMemory::new(env.clock.clone()),
        offline: OfflineMemory::new(env.clock.clone()),
        standby,
        env,
        winners: RelayWinnerCache::new(),
    })
}

struct CliOpener {
    channel: ChannelTag,
    id: Arc<PenIdentity>,
    pq: PqMode,
    env: NetEnv,
    /// Kept for the process's life, so a long `forward` stops paying the direct head start once a relay won (Go's
    /// process-wide winner cache, `pathrace.go:126-159`).
    winners: RelayWinnerCache,
    dial_memory: DialMemory,
    offline: OfflineMemory,
    standby: StandbyPolicy,
}

impl SessionOpener for CliOpener {
    fn open(&self, request: OpenRequest) -> OpenFuture {
        let (channel, id, pq, env, winners, dial_memory) = (
            self.channel,
            Arc::clone(&self.id),
            self.pq,
            self.env.clone(),
            self.winners.clone(),
            self.dial_memory.clone(),
        );
        let (offline, standby) = (self.offline.clone(), self.standby.clone());
        Box::pin(async move {
            let peer = peer_of(&request.node_id, &request.noise_pub).map_err(|e| OpenFailure {
                code: 0,
                error: e.to_string(),
            })?;
            let payload = target_payload(&request.target);
            let owner = Cancel::new();
            let _cancel = CancelOnDrop(owner.clone());
            let initiator = Initiator {
                channel,
                identity: id,
                pq,
                cancel: owner.clone(),
            };
            let dialer = Arc::new(NetDialer {
                env: env.clone(),
                opts: DialOptions {
                    control: control_stream(&payload),
                    ..DialOptions::default()
                },
            });
            let mut race = Race::new(env.clock.clone(), winners);
            race.dial_memory = dial_memory;
            race.offline =
                Some(offline.dial(&peer.node_id, &request.noise_pub, OFFLINE_MAX_WAIT, ""));
            race.roles = standby.roles();
            race.standby = Some(standby.dial(&request.noise_pub));
            let win = race
                .open(
                    dialer,
                    &request.direct,
                    &request.relays,
                    &request.fallback,
                    &peer.node_id,
                    initiator.start_fn(peer.clone(), payload),
                    &owner,
                )
                .await
                .map_err(|e| open_failure(&e))?;
            Ok(Opened {
                link: Arc::new(win.secure) as Arc<dyn Link>,
                used: win.label,
                winner: win.url,
            })
        })
    }
}
