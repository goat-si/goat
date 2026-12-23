//! One path race across direct candidates and relays (`PathRace` head starts, relay legs over tunnels,
//! and the relay-only retry after a direct confirm failure).

use crate::pen::identity::PenIdentity;
use crate::pen::noise::NoiseSession;
use crate::pen::pathrace::{
    CandidateKind, RaceCandidate, RelayWinnerCache, direct_head_start, fallback_head_start,
    is_node_refusal_code, primary_head_start,
};
use crate::pen::wire::{DIAL_RACE_TIMEOUT, close_code};
use crate::svc::Cancel;
use crate::svc::tunnel_v2::{Tunnels, WriteGate};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinSet;

use super::{
    HandshakeParams, OuterLink, PenClientError, PenDialOptions, WinningPathKind, dial_outer_ws,
    relay_conn_error, relay_connector, run_initiator_handshake,
};

pub(super) enum RaceInternalError {
    Client(PenClientError),
    DirectConfirmFailed,
}

/// How one race's relay legs dial: through `tunnels` (with the relay base of each leg's URL) or a socket each.
pub(super) struct RelayLegs {
    /// Asked by every leg's socket writer right before a handshake record is written.
    pub(super) dial_gate: WriteGate,
    pub(super) tunnels: Option<Tunnels>,
    /// Relay base URL of each relay leg's `/v1/client` URL.
    pub(super) base: Arc<HashMap<String, String>>,
    pub(super) control: bool,
    /// The network path generation the dial started under.
    pub(super) generation: u64,
}

/// One relay leg over `tunnels`: a tunnel session or a socket of its own, as the race's link.
pub(super) async fn dial_relay_leg(
    tunnels: &Tunnels,
    base: &str,
    node_id: &str,
    control: bool,
) -> Result<OuterLink, PenClientError> {
    // Dropping this future (the race decided or ended) abandons the dial; a shared tunnel upgrade goes on for others.
    let cancel = Cancel::new();
    tunnels
        .dial(base, node_id, control, &cancel)
        .await
        .map(OuterLink::from_relay_conn)
        .map_err(|e| relay_conn_error(&e))
}

impl RaceInternalError {
    pub(super) fn into_client_error(self) -> PenClientError {
        match self {
            Self::Client(e) => e,
            Self::DirectConfirmFailed => PenClientError::DirectFailed,
        }
    }
}

pub(super) async fn run_race_once(
    candidates: Vec<RaceCandidate>,
    opts: &PenDialOptions,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    hs: &HandshakeParams,
    canceled_flag: &AtomicBool,
    legs: &RelayLegs,
) -> Result<(OuterLink, NoiseSession, WinningPathKind, String), RaceInternalError> {
    let tls_config = relay_connector().map_err(RaceInternalError::Client)?;
    let has_direct = candidates.iter().any(|c| c.kind == CandidateKind::Direct);
    let direct_count = candidates
        .iter()
        .filter(|c| c.kind == CandidateKind::Direct)
        .count();
    let relay_count = candidates
        .iter()
        .filter(|c| {
            matches!(
                c.kind,
                CandidateKind::PrimaryRelay | CandidateKind::SecondaryRelay
            )
        })
        .count();
    let head_start = if has_direct && !winners.relay_won_last(&opts.node_id) {
        direct_head_start()
    } else {
        Duration::ZERO
    };

    let decided = Arc::new(AtomicBool::new(false));
    let decided_notify = Arc::new(Notify::new());
    let direct_failed_count = Arc::new(AtomicUsize::new(0));
    let direct_all_failed = Arc::new(Notify::new());
    let primary_failed = Arc::new(Notify::new());
    let relays_failed_count = Arc::new(AtomicUsize::new(0));
    let relays_all_failed = Arc::new(Notify::new());

    enum RaceMsg {
        Winner {
            is_direct: bool,
            url: String,
            link: OuterLink,
            pending: Box<crate::pen::noise::PendingInitiatorSession>,
        },
        Refusal(PenClientError),
        Failed {
            is_direct: bool,
            /// The leg failed during the handshake (its link was up), not while connecting.
            handshake: bool,
            err: PenClientError,
        },
    }

    let (res_tx, mut res_rx) = mpsc::channel::<RaceMsg>(candidates.len().max(1));
    let total = candidates.len();

    // Dropping the race cancels stagger timers, connects and partially completed handshakes.
    let mut candidates_in_flight = JoinSet::new();
    for cand in candidates {
        let tx = res_tx.clone();
        let tls = tls_config.clone();
        let opts_c = opts.clone();
        let hs = hs.clone();
        let id_bytes = (*identity.sign_seed(), *identity.noise_priv());
        let decided_c = Arc::clone(&decided);
        let decided_n = Arc::clone(&decided_notify);
        let df_cnt = Arc::clone(&direct_failed_count);
        let df_n = Arc::clone(&direct_all_failed);
        let pf_n = Arc::clone(&primary_failed);
        let rf_cnt = Arc::clone(&relays_failed_count);
        let rf_n = Arc::clone(&relays_all_failed);
        let tunnels = legs.tunnels.clone();
        let base = legs.base.get(&cand.url).cloned();
        let control = legs.control;
        let dial_gate = Arc::clone(&legs.dial_gate);

        candidates_in_flight.spawn(async move {
            let is_direct = cand.kind == CandidateKind::Direct;
            // Stagger start according to PathRace head starts.
            match cand.kind {
                CandidateKind::Direct => {}
                CandidateKind::PrimaryRelay => {
                    if !head_start.is_zero() {
                        tokio::select! {
                            _ = tokio::time::sleep(head_start) => {}
                            _ = df_n.notified() => {}
                            _ = decided_n.notified() => {}
                        }
                    }
                }
                CandidateKind::SecondaryRelay => {
                    if !head_start.is_zero() {
                        tokio::select! {
                            _ = tokio::time::sleep(head_start) => {}
                            _ = df_n.notified() => {}
                            _ = decided_n.notified() => {}
                        }
                    }
                    if !decided_c.load(Ordering::Acquire) {
                        tokio::select! {
                            _ = tokio::time::sleep(primary_head_start()) => {}
                            _ = pf_n.notified() => {}
                            _ = decided_n.notified() => {}
                        }
                    }
                }
                CandidateKind::Fallback => {
                    let wait = head_start + fallback_head_start();
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {}
                        _ = rf_n.notified() => {}
                        _ = decided_n.notified() => {}
                    }
                }
            }

            if decided_c.load(Ordering::Acquire) {
                let _ = tx
                    .send(RaceMsg::Failed {
                        is_direct,
                        handshake: false,
                        err: PenClientError::Canceled,
                    })
                    .await;
                return;
            }

            let mark_failed = |kind: CandidateKind| match kind {
                CandidateKind::Direct => {
                    if df_cnt.fetch_add(1, Ordering::AcqRel) + 1 >= direct_count {
                        df_n.notify_waiters();
                    }
                }
                CandidateKind::PrimaryRelay => {
                    pf_n.notify_waiters();
                    if rf_cnt.fetch_add(1, Ordering::AcqRel) + 1 >= relay_count {
                        rf_n.notify_waiters();
                    }
                }
                CandidateKind::SecondaryRelay => {
                    if rf_cnt.fetch_add(1, Ordering::AcqRel) + 1 >= relay_count {
                        rf_n.notify_waiters();
                    }
                }
                CandidateKind::Fallback => {}
            };

            let connect = async {
                match (&tunnels, base.as_deref()) {
                    (Some(t), Some(base)) if !is_direct => {
                        dial_relay_leg(t, base, &opts_c.node_id, control).await
                    }
                    _ => dial_outer_ws(&cand.url, is_direct, tls).await,
                }
            };
            let mut link = match tokio::time::timeout(DIAL_RACE_TIMEOUT, connect).await {
                Ok(Ok(l)) => l,
                Ok(Err(e)) => {
                    mark_failed(cand.kind);
                    let _ = tx
                        .send(RaceMsg::Failed {
                            is_direct,
                            handshake: false,
                            err: e,
                        })
                        .await;
                    return;
                }
                Err(_) => {
                    mark_failed(cand.kind);
                    let _ = tx
                        .send(RaceMsg::Failed {
                            is_direct,
                            handshake: false,
                            err: PenClientError::Timeout,
                        })
                        .await;
                    return;
                }
            };

            link.dial_gate = Some(Arc::clone(&dial_gate));
            if decided_c.load(Ordering::Acquire) {
                link.close(close_code::NORMAL).await;
                let _ = tx
                    .send(RaceMsg::Failed {
                        is_direct,
                        handshake: false,
                        err: PenClientError::Canceled,
                    })
                    .await;
                return;
            }

            let local_id = match PenIdentity::from_seeds(id_bytes.0, id_bytes.1) {
                Ok(id) => id,
                Err(e) => {
                    link.close(close_code::NORMAL).await;
                    let _ = tx
                        .send(RaceMsg::Failed {
                            is_direct,
                            handshake: false,
                            err: PenClientError::Transport(e.to_string()),
                        })
                        .await;
                    return;
                }
            };

            match run_initiator_handshake(link, &opts_c, &local_id, &hs).await {
                Ok((link, pending)) => {
                    if !decided_c.swap(true, Ordering::AcqRel) {
                        decided_n.notify_waiters();
                        let _ = tx
                            .send(RaceMsg::Winner {
                                is_direct,
                                url: cand.url.clone(),
                                link,
                                pending: Box::new(pending),
                            })
                            .await;
                    } else {
                        // Lost the race before confirmation: close 1000 unconfirmed.
                        link.close(close_code::NORMAL).await;
                        let _ = tx
                            .send(RaceMsg::Failed {
                                is_direct,
                                handshake: false,
                                err: PenClientError::Canceled,
                            })
                            .await;
                    }
                }
                Err((link, err, is_bad_msg2)) => {
                    link.close(close_code::NORMAL).await;
                    let is_explained = matches!(
                        &err,
                        PenClientError::Refused {
                            authenticated_reason: Some(_),
                            ..
                        }
                    );
                    let is_relay_node_refusal = !is_direct
                        && err
                            .close_code()
                            .is_some_and(|c| is_node_refusal_code(c, is_bad_msg2));
                    if is_explained || is_relay_node_refusal {
                        if !decided_c.swap(true, Ordering::AcqRel) {
                            decided_n.notify_waiters();
                            let _ = tx.send(RaceMsg::Refusal(err)).await;
                        } else {
                            let _ = tx
                                .send(RaceMsg::Failed {
                                    is_direct,
                                    handshake: false,
                                    err: PenClientError::Canceled,
                                })
                                .await;
                        }
                    } else {
                        mark_failed(cand.kind);
                        let _ = tx
                            .send(RaceMsg::Failed {
                                is_direct,
                                handshake: true,
                                err,
                            })
                            .await;
                    }
                }
            }
        });
    }
    drop(res_tx);

    // Go's precedence when every path failed (`pathrace.go:515-533`): the first relay error from a handshake that is not
    // the node being offline (a 4429 or a 4430 there is the node's or relay's answer), then 4404, then the last one.
    let mut handshake_err: Option<PenClientError> = None;
    let mut offline_err: Option<PenClientError> = None;
    let mut last_relay_err: Option<PenClientError> = None;
    let mut seen = 0usize;

    while seen < total {
        if canceled_flag.load(Ordering::Acquire) {
            decided.store(true, Ordering::Release);
            decided_notify.notify_waiters();
            return Err(RaceInternalError::Client(PenClientError::Canceled));
        }
        let Some(msg) = res_rx.recv().await else {
            break;
        };
        seen += 1;
        match msg {
            RaceMsg::Winner {
                is_direct,
                url,
                link,
                pending,
            } => {
                if canceled_flag.load(Ordering::Acquire) {
                    link.close(close_code::NORMAL).await;
                    return Err(RaceInternalError::Client(PenClientError::Canceled));
                }
                let (records, session) = pending.confirm().map_err(|e| {
                    RaceInternalError::Client(PenClientError::Refused {
                        code: e.close_code(),
                        reason: e.to_string(),
                        authenticated_reason: None,
                    })
                })?;
                for rec in records {
                    // A hybrid confirmation is several records: none of them leaves once the dial is cancelled.
                    if canceled_flag.load(Ordering::Acquire) {
                        link.close(close_code::NORMAL).await;
                        return Err(RaceInternalError::Client(PenClientError::Canceled));
                    }
                    if let Err(e) = link.send_binary_flushed(rec).await {
                        link.close(close_code::NORMAL).await;
                        return Err(if is_direct {
                            RaceInternalError::DirectConfirmFailed
                        } else {
                            RaceInternalError::Client(e)
                        });
                    }
                }
                if canceled_flag.load(Ordering::Acquire) {
                    // Canceled after confirm went on wire: close 1000 without recording winner.
                    link.close(close_code::NORMAL).await;
                    return Err(RaceInternalError::Client(PenClientError::Canceled));
                }
                link.raise_queue_cap();
                // A race that ended after a network path change says nothing about the new path (Go records no path
                // from the previous network, `pathrace.go:497-505`).
                if has_direct {
                    winners.note_winner_at(&opts.node_id, !is_direct, legs.generation);
                }
                let path_kind = if is_direct {
                    WinningPathKind::Direct
                } else {
                    WinningPathKind::Relay
                };
                return Ok((link, session, path_kind, url));
            }
            RaceMsg::Refusal(err) => {
                return Err(RaceInternalError::Client(err));
            }
            RaceMsg::Failed {
                is_direct,
                handshake,
                err,
            } => {
                if is_direct {
                    continue;
                }
                if matches!(err, PenClientError::Offline) {
                    offline_err = Some(err.clone());
                } else if handshake && handshake_err.is_none() {
                    handshake_err = Some(err.clone());
                }
                last_relay_err = Some(err);
            }
        }
    }

    if let Some(e) = handshake_err.or(offline_err).or(last_relay_err) {
        return Err(RaceInternalError::Client(e));
    }
    Err(RaceInternalError::Client(PenClientError::DirectFailed))
}
