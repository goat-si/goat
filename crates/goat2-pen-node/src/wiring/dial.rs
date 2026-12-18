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
use goat2_pen_net::pathrace::plan::RelayWinnerCache;
use goat2_pen_net::pathrace::runtime::{NetDialer, Pending as _, Race, RaceError, StartError};
use goat2_pen_net::socket::{DialOptions, NetEnv, Racer};
use goat2_pen_proto::identity::{PenIdentity, node_id};
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::view::Member;
use goat2_pen_proto::noise::{KIND_JOIN, PqMode, SessionPayload, invite_id, join_psk};
use goat2_pen_proto::tokens::invite::InviteToken;
use goat2_pen_proto::wire::ChannelTag;

use super::Shared;
use crate::links::Links;
use crate::membership::{MemberDialer, MeshLink, RelayHooks};
use crate::runtime::Core;
use crate::services::opener::{
    OpenFailure, OpenFuture, OpenRequest, Opened, SessionOpener, Target,
};
use crate::sessions::race::{Initiator, control_stream};
use crate::sessions::{Paths, Secure, Target as Peer};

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

/// P2-B's dialer.
pub(super) struct Dialer(pub(super) Arc<Shared>);

impl MemberDialer for Dialer {
    fn open_mesh<'a>(
        &'a self,
        core: &'a Arc<Core>,
        m: &'a Member,
    ) -> BoxFuture<'a, Result<(MeshLink, String), LinkError>> {
        Box::pin(async move {
            let peer = peer_of(&m.node_id, &m.noise_pub)?;
            let plan = self.0.links.relay_plan(core);
            let paths = Paths {
                direct: self.0.direct.direct_urls_for_member(core, m),
                relays: plan.mesh(),
                fallback: plan.fallback,
            };
            let opened = self
                .0
                .sessions
                .open_member_push(core, &peer, payload("mesh"), &paths, &Cancel::new())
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
            let env = self.0.sessions.env().clone();
            // The sessions lane's identity is the daemon's (checked at its install), the one membership passes.
            let id =
                self.0.sessions.identity().ok_or_else(|| {
                    LinkError::Failed("the sessions lane is not installed".into())
                })?;
            let s = open_join(core.channel(), &env, id, core.settings().pq_mode, tok, name).await?;
            Ok(Arc::new(s) as MeshLink)
        })
    }
}

/// `Join`'s session: a kind 0x03 `join` session to the inviter of `tok` over its relays (`OpenAny`), with the
/// invite's PSK; a relay that answers 4404 is tried again after each of [`DIAL_RETRIES`].
pub async fn open_join(
    channel: ChannelTag,
    env: &NetEnv,
    id: Arc<PenIdentity>,
    pq: PqMode,
    tok: &InviteToken,
    name: &str,
) -> Result<Secure, LinkError> {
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
        cancel: Cancel::new(),
    };
    let peer = Peer {
        node_id: inviter.clone(),
        noise_pub: tok.noise_pub,
    };
    let mut attempt = 0;
    loop {
        match open_any(env, &tok.relays, &inviter, |conn| {
            let (initiator, peer, p, psk) =
                (initiator.clone(), peer.clone(), p.clone(), Arc::clone(&psk));
            async move {
                let pending = initiator
                    .start_kind(conn, &peer, KIND_JOIN, Some(**psk), p)
                    .await?;
                pending.confirm().await
            }
        })
        .await
        {
            Ok(s) => return Ok(s),
            Err(e) if e.code() == close_code::OFFLINE && attempt < DIAL_RETRIES.len() => {
                tokio::time::sleep(DIAL_RETRIES[attempt]).await;
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// `OpenAny`: reaches `node` through the first of `relays` to answer and runs `handshake` on it; a relay whose
/// handshake fails for another reason than a refusal (4401) or a crypto failure (4400) is dropped and the rest race
/// again. Control sessions.
async fn open_any<F, Fut>(
    env: &NetEnv,
    relays: &[String],
    node: &str,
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
        let (conn, used) = match Racer::default().dial(env, &left, node, &opts).await {
            Ok(x) => x,
            Err(e) => return Err(last.unwrap_or(e)),
        };
        match handshake(conn.clone()).await {
            Ok(s) => return Ok(s),
            Err(e) => {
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
}

/// `service.dial*` in the daemon: the sessions lane's race, held at the daemon's admission gate; a member that
/// answered on a relay is noted for relay recovery (`servicedial.go:233`).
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
            Ok(Opened {
                link: opened.session as Arc<dyn Link>,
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
pub fn cli_opener(channel: ChannelTag, id: Arc<PenIdentity>, pq: PqMode) -> Arc<dyn SessionOpener> {
    Arc::new(CliOpener {
        channel,
        id,
        pq,
        env: NetEnv::system(),
    })
}

struct CliOpener {
    channel: ChannelTag,
    id: Arc<PenIdentity>,
    pq: PqMode,
    env: NetEnv,
}

impl SessionOpener for CliOpener {
    fn open(&self, request: OpenRequest) -> OpenFuture {
        let (channel, id, pq, env) = (
            self.channel,
            Arc::clone(&self.id),
            self.pq,
            self.env.clone(),
        );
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
            let win = Race::new(env.clock.clone(), RelayWinnerCache::new())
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
