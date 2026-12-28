//! The sessions a joining node opens to an account's members before it is one of them: a kind 0x04 `account` session
//! through the relays (Go's `OpenAny` with `session.Initiate(KindAccount)`, push.go:191-220) and a kind 0x01 `mesh`
//! session over a member's direct candidates and the relays (`openMemberPathsVia`). Neither holds a place at the
//! admission gate: the peer is not a member of this node's view (Go's package-level dials, not the daemon's).
//!
//! The dials carry the relay entitlement the join chose (`relay.WithEntitlement`) and are control sessions
//! (`relay.WithControl`). Lane P2-D's [`crate::sessions::race::Initiator`] runs only kind 0x01 handshakes, so the
//! kind 0x04 initiator lives here, built on the same proto handshake and session types.
//!
//! [`AccountDialer`] is the port tests replace with in-memory links.
//!
//! Owner: lane P2-G (account), part `joiner`.

use std::sync::Arc;

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::{BoxConn, LinkError};
use goat2_pen_net::direct::DIRECT_LABEL;
use goat2_pen_net::limits::MAX_QUEUED;
use goat2_pen_net::pathrace::plan::RelayWinnerCache;
use goat2_pen_net::pathrace::runtime::{NetDialer, Race, RaceError, StartError};
use goat2_pen_net::socket::{DialOptions, Racer};
use goat2_pen_net::ws::NetEnv;
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_proto::noise::{
    InitiatorHandshake, KIND_ACCOUNT, MLKEM768_CT_LEN, NoiseError, SessionPayload,
};
use goat2_pen_proto::responder::HANDSHAKE_TIMEOUT;
use goat2_pen_proto::wire::close_code;
use tokio::time::{Instant, timeout_at};

use goat2_pen_proto::noise::PqMode;
use goat2_pen_proto::wire::ChannelTag;

use crate::membership::{MeshLink, SessionError};
use crate::sessions::race::{Initiator, Target};
use crate::sessions::secure::{Cut, Secure};
use crate::standby::StandbyPolicy;

/// A session's payload (Go's `session.Payload{V: 1, Stream: stream, Name: name}`; an empty name is omitted).
pub(crate) fn payload(stream: &str, name: &str) -> SessionPayload {
    SessionPayload {
        v: 1,
        stream: stream.into(),
        port: None,
        invite: None,
        name: (!name.is_empty()).then(|| name.to_owned()),
        refusal: None,
        assertion: None,
        temp_web_grant: None,
        pq: None,
        rekey: None,
    }
}

/// What the joiner's handshakes need from the process: the channel and the PQ policy (a daemon's from its settings,
/// the CLI's from `GOAT2_PEN_PQ` and `--require-pq`, as Go's process-wide `session` mode).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialCtx {
    pub channel: ChannelTag,
    pub pq: PqMode,
}

/// The joiner's dials (see the module docs).
// discipline-allow: suppression-reason the dialer's methods mirror Go's OpenAccount and OpenMesh argument lists
#[allow(clippy::too_many_arguments)]
pub trait AccountDialer: Send + Sync {
    /// `OpenAny(ctx, relays, nodeID, session.Initiate(KindAccount, nodeID, noise, id, nil, {V:1, Stream:"account",
    /// Name: name}))`: a confirmed kind 0x04 session to `node_id` through the first relay that answers.
    fn open_account<'a>(
        &'a self,
        dc: DialCtx,
        id: &'a Arc<PenIdentity>,
        relays: &'a [String],
        entitlement: Option<&'a str>,
        node_id: &'a str,
        noise: [u8; 32],
        name: &'a str,
        cancel: &'a Cancel,
    ) -> BoxFuture<'a, Result<MeshLink, SessionError>>;

    /// `openMemberPathsVia(ctx, direct, relays, id, nodeID, noise, {V:1, Stream:"mesh"})`: the confirmed session and
    /// the path that won (a relay URL or `direct`). An error carries the path label too: `direct` for Go's
    /// `*directPathError` (a direct winner that failed after its handshake).
    fn open_mesh<'a>(
        &'a self,
        dc: DialCtx,
        id: &'a Arc<PenIdentity>,
        direct: &'a [String],
        relays: &'a [String],
        entitlement: Option<&'a str>,
        node_id: &'a str,
        noise: [u8; 32],
        cancel: &'a Cancel,
    ) -> BoxFuture<'a, Result<(MeshLink, String), (SessionError, String)>>;
}

/// The network's [`AccountDialer`].
#[derive(Clone)]
pub struct NetAccountDialer {
    pub env: NetEnv,
    pub winners: RelayWinnerCache,
    /// The relay roles and the standby backoff of the dialing home.
    pub standby: StandbyPolicy,
}

impl std::fmt::Debug for NetAccountDialer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetAccountDialer").finish_non_exhaustive()
    }
}

fn opts(entitlement: Option<&str>) -> DialOptions {
    DialOptions {
        control: true,
        entitlement: entitlement.map(str::to_owned),
        ..DialOptions::default()
    }
}

fn start_err(e: &StartError) -> SessionError {
    match e {
        StartError::Link(l) => SessionError::from(l.clone()),
        StartError::BadMessage2 => SessionError {
            code: close_code::CRYPTO,
            msg: e.to_string(),
        },
        // Go's `session.RefusedError`: the node's own explained refusal, which it closes 4401 after.
        StartError::Refused(_) => SessionError {
            code: close_code::NOT_ADMITTED,
            msg: e.to_string(),
        },
        StartError::Other(m) => SessionError::other(m.clone()),
    }
}

/// `session.Initiate` of kind `kind` on `conn` with a confirmed key: message 1, message 2, then the confirmation.
pub(crate) async fn initiate(
    dc: DialCtx,
    id: &PenIdentity,
    conn: BoxConn,
    kind: u8,
    target: &Target,
    payload: SessionPayload,
) -> Result<Secure, StartError> {
    let pq = dc.pq;
    let (hs, m1) = match InitiatorHandshake::start(
        dc.channel,
        kind,
        &target.node_id,
        target.noise_pub,
        id,
        None,
        &payload,
        pq,
        true,
    ) {
        Ok(x) => x,
        Err(e) => {
            conn.close(close_code::CRYPTO).await;
            return Err(StartError::Other(e.to_string()));
        }
    };
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let exchanged = timeout_at(deadline, async {
        conn.send(&m1).await?;
        conn.recv().await
    })
    .await;
    let m2 = match exchanged {
        Ok(Ok(m)) => m,
        Ok(Err(e)) => return Err(StartError::Link(e)),
        Err(_) => {
            conn.close(close_code::TIMEOUT).await;
            return Err(StartError::Link(LinkError::closed(close_code::TIMEOUT)));
        }
    };
    let pending = match hs.read_message2(&m2) {
        Ok(p) => p,
        Err(NoiseError::ExplainedRefusal { reason }) => return Err(StartError::Refused(reason)),
        Err(_) => {
            conn.close(close_code::CRYPTO).await;
            return Err(StartError::BadMessage2);
        }
    };
    let counted: &[usize] = if pending.is_hybrid() {
        &[MLKEM768_CT_LEN, 0]
    } else {
        &[0]
    };
    let counted = counted.to_vec();
    let (records, session) = pending
        .confirm()
        .map_err(|e| StartError::Other(e.to_string()))?;
    for r in &records {
        match timeout_at(deadline, conn.send(r)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(StartError::Link(e)),
            Err(_) => {
                conn.close(close_code::TIMEOUT).await;
                return Err(StartError::Link(LinkError::closed(close_code::TIMEOUT)));
            }
        }
    }
    conn.set_queue_limit(MAX_QUEUED);
    Ok(Secure::new(
        Cut::new(conn),
        session,
        payload,
        true,
        &counted,
    ))
}

impl NetAccountDialer {
    /// A dialer on the system network with `standby`'s roles and backoff.
    pub fn new(standby: StandbyPolicy) -> Self {
        Self {
            env: NetEnv::default(),
            winners: RelayWinnerCache::default(),
            standby,
        }
    }

    /// `OpenAny`: races the relays left, runs the handshake on the winner, and on a handshake failure that is not the
    /// node's refusal (4401), a crypto failure (4400) or the caller's cancel, drops that relay and races the rest.
    // discipline-allow: suppression-reason Go's OpenAny takes these dial arguments one by one
    #[allow(clippy::too_many_arguments)]
    async fn open_any(
        &self,
        dc: DialCtx,
        id: &PenIdentity,
        relays: &[String],
        entitlement: Option<&str>,
        target: &Target,
        payload: SessionPayload,
        cancel: &Cancel,
    ) -> Result<MeshLink, SessionError> {
        let opts = opts(entitlement);
        let mut left = relays.to_vec();
        let mut last: Option<SessionError> = None;
        while !left.is_empty() {
            if cancel.is_cancelled() {
                return Err(last.unwrap_or_else(|| SessionError::other("context canceled")));
            }
            let standby = self.standby.dial(&encode_b64url(&target.noise_pub));
            let racer = Racer {
                roles: self.standby.roles(),
                standby: Some(Arc::clone(&standby)),
                ..Racer::default()
            };
            let (conn, used) = match racer.dial(&self.env, &left, &target.node_id, &opts).await {
                Ok(x) => x,
                Err(e) => return Err(last.unwrap_or_else(|| e.into())),
            };
            match initiate(dc, id, conn.clone(), KIND_ACCOUNT, target, payload.clone()).await {
                Ok(sec) => {
                    standby.reached();
                    return Ok(Arc::new(sec));
                }
                Err(e) => {
                    conn.close(close_code::NORMAL).await;
                    let err = start_err(&e);
                    if err.code == close_code::NOT_ADMITTED
                        || err.code == close_code::CRYPTO
                        || cancel.is_cancelled()
                    {
                        return Err(err);
                    }
                    last = Some(err);
                    left.retain(|u| *u != used);
                }
            }
        }
        Err(last.unwrap_or_else(|| SessionError::other("relay: no relays")))
    }
}

impl AccountDialer for NetAccountDialer {
    fn open_account<'a>(
        &'a self,
        dc: DialCtx,
        id: &'a Arc<PenIdentity>,
        relays: &'a [String],
        entitlement: Option<&'a str>,
        node_id: &'a str,
        noise: [u8; 32],
        name: &'a str,
        cancel: &'a Cancel,
    ) -> BoxFuture<'a, Result<MeshLink, SessionError>> {
        Box::pin(async move {
            let target = Target {
                node_id: node_id.to_owned(),
                noise_pub: noise,
            };
            tokio::select! {
                r = self.open_any(dc, id, relays, entitlement, &target, payload("account", name), cancel) => r,
                () = cancel.cancelled() => Err(SessionError::other("context canceled")),
            }
        })
    }

    fn open_mesh<'a>(
        &'a self,
        dc: DialCtx,
        id: &'a Arc<PenIdentity>,
        direct: &'a [String],
        relays: &'a [String],
        entitlement: Option<&'a str>,
        node_id: &'a str,
        noise: [u8; 32],
        cancel: &'a Cancel,
    ) -> BoxFuture<'a, Result<(MeshLink, String), (SessionError, String)>> {
        Box::pin(async move {
            let race_cancel = cancel.child();
            let initiator = Initiator {
                channel: dc.channel,
                identity: Arc::clone(id),
                pq: dc.pq,
                cancel: race_cancel.clone(),
            };
            let target = Target {
                node_id: node_id.to_owned(),
                noise_pub: noise,
            };
            let dialer = Arc::new(NetDialer {
                env: self.env.clone(),
                opts: opts(entitlement),
            });
            let mut race = Race::new(self.env.clock.clone(), self.winners.clone());
            race.roles = self.standby.roles();
            race.standby = Some(self.standby.dial(&encode_b64url(&noise)));
            let won = race
                .open(
                    dialer,
                    direct,
                    relays,
                    &[],
                    node_id,
                    initiator.start_fn(target, payload("mesh", "")),
                    &race_cancel,
                )
                .await;
            match won {
                Ok(w) => Ok((Arc::new(w.secure) as MeshLink, w.label)),
                Err(e) => {
                    let label = if matches!(e, RaceError::DirectPath(_)) {
                        DIRECT_LABEL.to_owned()
                    } else {
                        String::new()
                    };
                    let err = match &e {
                        RaceError::Start(s) => start_err(s),
                        RaceError::Canceled => SessionError::other("context canceled"),
                        other => SessionError::other(other.to_string()),
                    };
                    Err((err, label))
                }
            }
        })
    }
}
