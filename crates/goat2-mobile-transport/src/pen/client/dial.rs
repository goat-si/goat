//! Session dialing: the Noise initiator handshake, the confirmed `PenDialed` session, the cached and
//! hinted dial entry points, and direct address refresh.

use crate::pen::dial_policy::DialPolicy;
use crate::pen::identity::PenIdentity;
use crate::pen::magicnames::{MAX_NODE_NAMES, magic_names};
use crate::pen::noise::{
    InitiatorHandshake, KIND_SESSION, NoiseError, NoiseSession, SessionPayload, pair_code, pair_sas,
};
use crate::pen::pathrace::{
    DirectAddrCache, RelayWinnerCache, direct_ws_url, path_generation, plan_with_roles,
    validate_direct_socket_addr,
};
use crate::pen::session::{PenSession, SessionSpec};
use crate::pen::wire::{
    DIAL_RACE_TIMEOUT, HANDSHAKE_TIMEOUT, allowed_relays, close_code, fallback_relays_for,
    websocket_url,
};
use crate::svc::tunnel_v2::{Tunnels, WriteGate};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

use super::{
    OuterLink, PenClientError, PenDialOptions, RaceInternalError, RelayLegs, WinningPathKind,
    parse_magicdns_hint, run_race_once,
};

pub(super) async fn run_initiator_handshake(
    mut link: OuterLink,
    opts: &PenDialOptions,
    identity: &PenIdentity,
    hs: &HandshakeParams,
) -> Result<
    (OuterLink, crate::pen::noise::PendingInitiatorSession),
    (OuterLink, PenClientError, bool),
> {
    let (hs, msg1) = match InitiatorHandshake::start(
        opts.channel,
        hs.kind,
        &opts.node_id,
        opts.remote_noise_pub,
        identity,
        hs.psk.as_deref().copied(),
        &hs.payload,
        opts.pq_mode,
        opts.offer_rekey,
    ) {
        Ok(pair) => pair,
        Err(e) => {
            return Err((
                link,
                PenClientError::Refused {
                    code: e.close_code(),
                    reason: e.to_string(),
                    authenticated_reason: None,
                },
                false,
            ));
        }
    };

    if let Err(e) = link.send_binary(msg1).await {
        return Err((link, e, false));
    }

    let msg2 = match tokio::time::timeout(HANDSHAKE_TIMEOUT, link.recv_binary()).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(e)) => return Err((link, e, false)),
        Err(_) => return Err((link, PenClientError::Timeout, false)),
    };

    match hs.read_message2(&msg2) {
        Ok(pending) => Ok((link, pending)),
        Err(NoiseError::ExplainedRefusal { reason }) => Err((
            link,
            PenClientError::Refused {
                code: close_code::NOT_ADMITTED,
                reason: format!("node refused: {reason}"),
                authenticated_reason: Some(reason),
            },
            false,
        )),
        Err(NoiseError::BadMessage2 | NoiseError::PqRequired) => Err((
            link,
            PenClientError::Refused {
                code: close_code::CRYPTO,
                reason: "message 2 did not verify".into(),
                authenticated_reason: None,
            },
            true,
        )),
        Err(e) => Err((
            link,
            PenClientError::Refused {
                code: e.close_code(),
                reason: e.to_string(),
                authenticated_reason: None,
            },
            false,
        )),
    }
}

/// The handshake one race runs on every path (from a [`SessionSpec`]).
#[derive(Clone)]
pub(super) struct HandshakeParams {
    kind: u8,
    psk: Option<zeroize::Zeroizing<[u8; 32]>>,
    payload: SessionPayload,
}

/// A confirmed phone session: the outer link, the Noise session, the winning path, the relay that carried
/// it (the relay base URL exactly as the dial was given it: from `opts.relays`, the cached relays or a
/// fallback; `None` on a direct path) and the direct endpoints the race tried (bare `ip:port`).
pub struct PenDialed {
    pub link: OuterLink,
    pub session: NoiseSession,
    pub path: WinningPathKind,
    pub relay: Option<String>,
    /// The node's primary relay for this dial: the first relay of the list the race used that is not standby (the
    /// relays the node told the phone first, then the saved ones, allowlist-filtered when enforced). Failback probes it.
    pub primary: Option<String>,
    pub raced: Vec<String>,
    /// The network path generation ([path_generation]) the dial started under: a caller that learns from the race (the
    /// hint store) learns nothing when the path changed since.
    pub generation: u64,
}

impl PenDialed {
    /// The six-digit code both ends show for this session (`pair_code(pair_sas(h))`): the pairing code of a
    /// service pairing and the admission code of an account phone admission.
    pub fn pair_code(&self) -> String {
        pair_code(&pair_sas(&self.session.handshake_hash))
    }
}

/// Dial one session of the closed set ([`PenSession`]) to `opts.node_id`: race the direct candidates and
/// relays (`PathRace`) and return the confirmed session with its path and the relay that carried it.
/// `opts.service` and `opts.ask_refusal` are not read: the session names what it calls.
pub async fn dial_session(
    opts: &PenDialOptions,
    session: &PenSession,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    cached: &CachedHints,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
) -> Result<PenDialed, PenClientError> {
    dial_session_over(
        opts,
        session,
        identity,
        winners,
        cached,
        cancel,
        canceled_flag,
        DialLegs::default(),
    )
    .await
}

/// How a dial's relay legs run and what its socket writers check before a handshake record leaves.
#[derive(Default, Clone)]
pub struct DialLegs<'a> {
    /// Relay legs ride these tunnels where a relay offers them (contract "Multiplexed tunnel (v2)").
    pub tunnels: Option<&'a Tunnels>,
    /// An owned reading of the dial's cancel flag (true while it runs), asked right before each handshake record is
    /// written, on every leg's socket writer (Go `pathrace.go:480-501` checks the dial's context before it writes).
    /// The dial's deadline is checked there too.
    pub live: Option<WriteGate>,
}

/// [dial_session] whose relay legs ride `tunnels` when given (contract "Multiplexed tunnel (v2)", Go
/// `relay.WithTunnels`): a session on the relay's tunnel where it is known to offer one, else a `/v1/client` socket of
/// its own while a background probe learns (a relay answering 404 gets sockets for an hour). Without `tunnels` every
/// relay leg opens its own socket: the pairing, the account room, the account admission and the direct-address
/// refresh dial that way.
#[allow(
    clippy::too_many_arguments,
    reason = "dial_session's inputs plus the tunnels its relay legs may ride"
)]
pub async fn dial_session_over(
    opts: &PenDialOptions,
    session: &PenSession,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    cached: &CachedHints,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
    legs: DialLegs<'_>,
) -> Result<PenDialed, PenClientError> {
    dial_session_with(
        DialPolicy::process(),
        opts,
        session,
        identity,
        winners,
        cached,
        cancel,
        canceled_flag,
        legs,
    )
    .await
}

/// [dial_session_over] with the relay roles and the memory of `policy` in place of the process's own.
#[allow(
    clippy::too_many_arguments,
    reason = "dial_session_over's inputs plus the policy"
)]
pub async fn dial_session_with(
    policy: &DialPolicy,
    opts: &PenDialOptions,
    session: &PenSession,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    cached: &CachedHints,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
    legs: DialLegs<'_>,
) -> Result<PenDialed, PenClientError> {
    let spec = session
        .spec(opts.channel, &opts.node_id, &opts.remote_noise_pub)
        .map_err(|e| PenClientError::Refused {
            code: e.close_code(),
            reason: e.to_string(),
            authenticated_reason: None,
        })?;
    // A service pairing holds a phone slot of its own: the node's idle HTTP sessions of this key give theirs back first
    // (Go `go/pairing.go:43`), within the dial's deadline and cancellation.
    let pairing = matches!(session, PenSession::ServicePair { .. });
    // One absolute deadline, taken before the slot wait and discovery: bounded_dial ends the dial there and the socket
    // writers' gate refuses a handshake record from then on.
    let deadline = tokio::time::Instant::now() + opts.timeout.min(DIAL_RACE_TIMEOUT);
    bounded_dial(deadline, cancel, canceled_flag, async {
        if pairing {
            crate::svc::http_pool::close_idle_everywhere(&identity.noise_pub_b64(), &opts.node_id)
                .await;
        }
        dial_session_inner(
            policy,
            opts,
            identity,
            winners,
            cached,
            canceled_flag,
            spec,
            legs,
            deadline,
        )
        .await
    })
    .await
}

/// Race direct candidates and relays (`PathRace`) for the listed service `opts.service` and return the
/// confirmed `NoiseSession`, `OuterLink`, and winning `WinningPathKind`.
pub async fn dial_pen_session(
    opts: &PenDialOptions,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    direct_cache: Option<&DirectAddrCache>,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
) -> Result<(OuterLink, NoiseSession, WinningPathKind), PenClientError> {
    dial_pen_session_cached(opts, identity, winners, direct_cache, cancel, canceled_flag)
        .await
        .map(|d| (d.link, d.session, d.path))
}

/// [`dial_pen_session`] that also returns the relay that carried the session ([`PenDialed`]).
pub async fn dial_pen_session_cached(
    opts: &PenDialOptions,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    direct_cache: Option<&DirectAddrCache>,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
) -> Result<PenDialed, PenClientError> {
    dial_pen_session_cached_over(
        opts,
        identity,
        winners,
        direct_cache,
        cancel,
        canceled_flag,
        DialLegs::default(),
    )
    .await
}

/// [dial_pen_session_cached] whose relay legs ride `tunnels` when given ([dial_session_over]).
pub async fn dial_pen_session_cached_over(
    opts: &PenDialOptions,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    direct_cache: Option<&DirectAddrCache>,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
    legs: DialLegs<'_>,
) -> Result<PenDialed, PenClientError> {
    let started = Instant::now();
    let cached = direct_cache
        .map(|c| {
            let (direct, relays) = c.hints(&opts.node_id, opts.remote_noise_pub);
            CachedHints { direct, relays }
        })
        .unwrap_or_default();
    let dialed = dial_session_over(
        opts,
        &listed_session(opts),
        identity,
        winners,
        &cached,
        cancel,
        canceled_flag,
        legs,
    )
    .await?;
    // A race from before a path change says nothing about the direct paths of the new one (checked under the cache's
    // lock).
    if let (WinningPathKind::Relay, Some(cache)) = (dialed.path, direct_cache) {
        let urls: Vec<String> = dialed
            .raced
            .iter()
            .filter_map(|a| a.parse::<SocketAddr>().ok())
            .map(|a| direct_ws_url(a, &opts.node_id))
            .collect();
        cache.drop_raced(
            &opts.node_id,
            opts.remote_noise_pub,
            started,
            &urls,
            dialed.generation,
        );
    }
    Ok(dialed)
}

/// The listed session `opts` names (`opts.service`, `opts.ask_refusal`).
pub fn listed_session(opts: &PenDialOptions) -> PenSession {
    PenSession::Listed {
        service: opts.service.clone(),
        ask_refusal: opts.ask_refusal,
    }
}

/// The hints a phone-side cache holds for one node (the deleted Go phone client's `DirectAddrCache`): direct
/// candidates (bare `ip:port` or MagicDNS names) and the relays the node itself told the phone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CachedHints {
    pub direct: Vec<String>,
    pub relays: Vec<String>,
}

/// `dial_pen_session` with the cached hints given by the caller (a cache another transport owns),
/// also returning the direct endpoints the race tried, as bare `ip:port`.
pub async fn dial_pen_session_with_hints(
    opts: &PenDialOptions,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    cached: &CachedHints,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
) -> Result<(OuterLink, NoiseSession, WinningPathKind, Vec<String>), PenClientError> {
    dial_session(
        opts,
        &listed_session(opts),
        identity,
        winners,
        cached,
        cancel,
        canceled_flag,
    )
    .await
    .map(|d| (d.link, d.session, d.path, d.raced))
}

// One deadline covers discovery, both races and the actual confirmation write.
// Register before reading the flag so notify_waiters cannot fall between them.
pub(super) async fn bounded_dial<T>(
    deadline: tokio::time::Instant,
    cancel: &Notify,
    flag: &AtomicBool,
    work: impl Future<Output = Result<T, PenClientError>>,
) -> Result<T, PenClientError> {
    let canceled = cancel.notified();
    if flag.load(Ordering::Acquire) {
        return Err(PenClientError::Canceled);
    }
    tokio::select! {
        biased;
        _ = canceled => Err(PenClientError::Canceled),
        _ = tokio::time::sleep_until(deadline) => Err(PenClientError::Timeout),
        result = work => result,
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "the dial's inputs plus the deadline its caller's bound shares with the socket writers"
)]
pub(super) async fn dial_session_inner(
    policy: &DialPolicy,
    opts: &PenDialOptions,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    cached: &CachedHints,
    canceled_flag: &AtomicBool,
    spec: SessionSpec,
    legs: DialLegs<'_>,
    deadline: tokio::time::Instant,
) -> Result<PenDialed, PenClientError> {
    const MAX_DIRECT_CANDIDATES: usize = 16;
    // Taken before the first await: a race that ends after a path change records nothing about it.
    let generation = path_generation();
    let mut direct_urls = Vec::new();
    let mut raced: Vec<String> = Vec::new();
    let mut names: Vec<(String, u16)> = Vec::new();
    let push_direct = |urls: &mut Vec<String>, raced: &mut Vec<String>, addr: SocketAddr| {
        let url = direct_ws_url(addr, &opts.node_id);
        if urls.len() < MAX_DIRECT_CANDIDATES && !urls.contains(&url) {
            urls.push(url);
            raced.push(addr.to_string());
        }
    };
    for raw in opts.direct.iter().chain(&cached.direct) {
        if let Some(addr) = validate_direct_socket_addr(raw, opts.allow_loopback_direct) {
            push_direct(&mut direct_urls, &mut raced, addr);
        } else if names.len() < MAX_NODE_NAMES
            && let Some(hint) = parse_magicdns_hint(raw)
            && !names.contains(&hint)
        {
            names.push(hint);
        }
    }
    // MagicDNS names join as the checked literals the process cache holds (Go `dialCandidates`): a dial waits for a
    // lookup only when its node has no literal and no relay of its own; otherwise a missing name is looked up in the
    // background for the next dial.
    if !names.is_empty() && direct_urls.len() < MAX_DIRECT_CANDIDATES {
        let wait = direct_urls.is_empty() && cached.relays.is_empty() && opts.relays.is_empty();
        for addr in magic_names().candidates(&names, wait).await {
            push_direct(&mut direct_urls, &mut raced, addr);
        }
    }
    let is_ctrl = spec.control;
    let hs = HandshakeParams {
        kind: spec.kind,
        psk: spec.psk,
        payload: spec.payload,
    };
    let build_relay_ws = |base: &str| -> Option<String> {
        let mut ws = websocket_url(base, &format!("/v1/client/{}", opts.node_id)).ok()?;
        if is_ctrl {
            ws.push_str("?channel=control");
        }
        Some(ws)
    };
    // The relays the node told this phone race first, then the saved ones, each origin once, even
    // when nothing was saved (Go's DirectAddrCache.DialRelays); fallback relays are then computed
    // from that merged list, as Go's fallbackFor is.
    let merged: Vec<String> = cached.relays.iter().chain(&opts.relays).cloned().collect();
    let effective_relays: Vec<String> = if opts.enforce_relay_allowlist {
        allowed_relays(opts.channel, &merged)
    } else {
        let mut out: Vec<String> = Vec::new();
        for r in merged {
            if !out.contains(&r) {
                out.push(r);
            }
        }
        out
    };
    let effective_fallbacks: Vec<String> = if opts.enforce_relay_allowlist {
        fallback_relays_for(opts.channel, &direct_urls, &effective_relays)
    } else {
        opts.fallback_relays.clone()
    };
    // Each relay candidate's WebSocket URL maps back to the relay it came from, so the session keeps the
    // real identity of the relay that carried it (failback compares it with the node's primary relay).
    let mut relay_of: HashMap<String, String> = HashMap::new();
    let mut ws_for = |bases: &[String]| -> Vec<String> {
        bases
            .iter()
            .filter_map(|base| {
                let ws = build_relay_ws(base)?;
                relay_of.entry(ws.clone()).or_insert_with(|| base.clone());
                Some(ws)
            })
            .collect()
    };
    let relay_urls: Vec<String> = ws_for(&effective_relays);
    let fallback_urls: Vec<String> = ws_for(&effective_fallbacks);
    let roles = policy.roles(opts.channel);
    // The primary is the first relay the race can dial (a relay whose URL does not build is dropped from it) that is not
    // standby, so a session on a standby relay moves back to it. With standby relays only, it is the first of them.
    let primary = relay_urls
        .first()
        .and_then(|first| {
            let mut all = relay_urls.iter().chain(&fallback_urls);
            all.find(|u| !roles.is_standby(u)).or(Some(first))
        })
        .and_then(|u| relay_of.get(u).cloned());

    let candidates = plan_with_roles(&direct_urls, &relay_urls, &fallback_urls, &roles);
    if candidates.is_empty() {
        return Err(PenClientError::Transport("relay: no relays".into()));
    }

    // The dial's gate for its socket writers: its own cancel reading and its deadline (the one bounded_dial ends it at).
    let live = legs.live.clone();
    let dial_gate: WriteGate = Arc::new(move || {
        tokio::time::Instant::now() < deadline && live.as_ref().is_none_or(|g| g())
    });
    let memory = || Arc::new(policy.dial(&opts.node_id, hs.kind == KIND_SESSION));
    let mut legs = RelayLegs {
        dial_gate,
        tunnels: legs.tunnels.cloned(),
        base: Arc::new(relay_of.clone()),
        control: is_ctrl,
        generation,
        memory: memory(),
    };
    let first_attempt = run_race_once(
        candidates,
        opts,
        identity,
        winners,
        &hs,
        canceled_flag,
        &legs,
    )
    .await;

    let result = match first_attempt {
        Ok(res) => Ok(res),
        Err(RaceInternalError::DirectConfirmFailed) if !relay_urls.is_empty() => {
            // Direct winner failed during Confirm(): retry relay-only, with what the first race learned about the relays.
            legs.memory = memory();
            let relay_only = plan_with_roles(&[], &relay_urls, &fallback_urls, &roles);
            run_race_once(
                relay_only,
                opts,
                identity,
                winners,
                &hs,
                canceled_flag,
                &legs,
            )
            .await
            .map_err(RaceInternalError::into_client_error)
        }
        Err(other) => Err(other.into_client_error()),
    };
    result.map(|(link, session, path, url)| PenDialed {
        link,
        session,
        path,
        relay: match path {
            WinningPathKind::Relay => relay_of.get(&url).cloned(),
            WinningPathKind::Direct => None,
        },
        primary,
        raced,
        generation,
    })
}

/// Ask the paired node over a separate authenticated kind-1 control session.
/// Reuse the opening session's race history. Only the caller holding the
/// pre-dial epoch can publish its result.
pub async fn refresh_direct_addrs(
    cache: &DirectAddrCache,
    epoch: (u64, u64),
    opts: &PenDialOptions,
    identity: &PenIdentity,
    path: WinningPathKind,
    winners: &RelayWinnerCache,
    generation: u64,
) {
    let node = &opts.node_id;
    let key = opts.remote_noise_pub;
    // `generation` is the one the dial this refresh follows started under: a refresh after a path change asks nothing,
    // and an answer fetched across one is dropped (both checked under the cache's lock).
    if !cache.begin_refresh(
        node,
        key,
        epoch,
        path == WinningPathKind::Direct,
        generation,
    ) {
        return;
    }
    let (direct, relays) = cache.hints(node, key);
    if let Some((direct, offered)) =
        fetch_direct_answer(opts, identity, &CachedHints { direct, relays }, winners).await
    {
        cache.store_if_current(
            node,
            key,
            epoch,
            direct,
            allowed_relays(opts.channel, &offered),
            generation,
        );
    }
}

/// Ask the paired node for its direct candidates over a separate authenticated kind-1 control
/// session (contract "Direct addresses"), bounded at 10 s. Returns the dialable candidates (bare
/// `ip:port`) and the relays it offered (unfiltered), or `None` when it did not answer.
pub async fn fetch_direct_answer(
    opts: &PenDialOptions,
    identity: &PenIdentity,
    cached: &CachedHints,
    winners: &RelayWinnerCache,
) -> Option<(Vec<String>, Vec<String>)> {
    let fetch = async {
        let spec = PenSession::Addrs
            .spec(opts.channel, &opts.node_id, &opts.remote_noise_pub)
            .ok()?;
        let readonly_winners = winners.snapshot();
        let PenDialed {
            mut link,
            mut session,
            ..
        } = dial_session_inner(
            DialPolicy::process(),
            opts,
            identity,
            &readonly_winners,
            cached,
            &AtomicBool::new(false),
            spec,
            // The direct-address refresh keeps v1 sockets (its own short control session).
            DialLegs::default(),
            tokio::time::Instant::now() + opts.timeout.min(DIAL_RACE_TIMEOUT),
        )
        .await
        .ok()?;
        let ct = link.recv_binary().await.ok()?;
        let record = session.recv.decrypt_record(&ct).ok()?;
        link.close(close_code::NORMAL).await;
        decode_address_answer(&record, opts.allow_loopback_direct)
    };
    tokio::time::timeout(Duration::from_secs(10), fetch)
        .await
        .ok()
        .flatten()
}

// pen/internal/directaddrs.DecodeWithRelays. A malformed optional relay
// member must not discard a valid address list.
pub(super) fn decode_address_answer(
    record: &[u8],
    allow_loopback: bool,
) -> Option<(Vec<String>, Vec<String>)> {
    #[derive(serde::Deserialize)]
    struct Answer {
        v: u8,
        addrs: Vec<String>,
        #[serde(default)]
        relays: serde_json::Value,
    }
    let line = record.strip_suffix(b"\n")?;
    if record.len() > 1024 || line.contains(&b'\n') {
        return None;
    }
    let answer: Answer = serde_json::from_slice(line).ok()?;
    if answer.v != 1 || answer.addrs.len() > 16 {
        return None;
    }
    let mut direct = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for raw in answer.addrs {
        let addr = raw.parse::<SocketAddr>().ok()?;
        if addr.port() == 0
            || addr.to_string() != raw
            || raw.contains('%')
            || matches!(addr.ip(), IpAddr::V6(v) if v.to_ipv4_mapped().is_some())
            || !seen.insert(addr)
        {
            return None;
        }
        if validate_direct_socket_addr(&raw, allow_loopback).is_some() {
            direct.push(raw);
        }
    }
    Some((
        direct,
        serde_json::from_value(answer.relays).unwrap_or_default(),
    ))
}
