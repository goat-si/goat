//! The production [PoolDialer] of the HTTP pool: one Pen service stream per dial, over the PathRace dial of
//! `goat2_mobile_transport::pen::client` (direct candidates and relays, Noise IK, confirmation) spliced into a byte stream.
//!
//! Dial contexts. The pool names a target (phone key, node, node key, service) and nothing secret. The phone identity
//! and the node's addresses come from a [DialContext] that every request and every media route holds strongly while it
//! lives; the table here keeps only weak references, so a context lives exactly as long as some work or route uses it
//! (Go keeps identity and node with each route, `media_proxy.go:324-369`), and owner retirement purges the owner's.
//!
//! Fence (contract of [PoolDialer]). The dial's cancel flag and wakeup are those of a [Cancel] child of the pool's
//! [DialFence] cancel: `Cancel::child` cancels synchronously, flag before notify, so eviction and sweeps reach the flag
//! that `dial_session` reads before the network and right before the handshake's confirmation, with no task between.
//! Owner retirement ([DialShared::retire_owner]) cancels every live dial of the owner under the table's mutex before it
//! commits the registry's increment, and a dial registers under the same mutex after checking its fence: a confirmation
//! check that runs after the commit returned always sees the flag set (Go: `attemptRetired` before the network and
//! `pathrace.WithCancellationCheck` at the confirmation, `go/session_pool.go:63-69,925-944`).

use crate::PenDirectHintCache;
use goat2_mobile_transport::liveness::LinkStats;
use goat2_mobile_transport::pen::client::{
    CachedHints, DialLegs, PenClientError, PenDialOptions, PenIo, dial_session_over,
    listed_session, splice_pen_stream,
};
use goat2_mobile_transport::pen::identity::PenIdentity;
use goat2_mobile_transport::pen::noise::PqMode;
use goat2_mobile_transport::pen::pathrace::RelayWinnerCache;
use goat2_mobile_transport::pen::wire::ChannelTag;
use goat2_mobile_transport::svc::http_pool::{
    DialFence, PoolDialer, PoolError, PoolIo, PoolTarget,
};
use goat2_mobile_transport::svc::tunnel_v2::Tunnels;
use goat2_mobile_transport::svc::{BoxFuture, Cancel};
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::oneshot;

/// Keys kept before dead weak entries are collected on insert.
const COLLECT_AFTER_KEYS: usize = 64;

/// What a dial needs besides its target. Never logged: no `Debug`.
pub(super) struct DialContext {
    pub(super) identity: PenIdentity,
    pub(super) node_noise_pub: [u8; 32],
    pub(super) relays: Vec<String>,
    pub(super) direct: Vec<String>,
    pub(super) timeout: Duration,
    /// The owner name of a retirable key (its requests are always tagged); none for a self-paired key.
    pub(super) owner: Option<String>,
}

pub(super) struct DialConfig {
    pub(super) channel: ChannelTag,
    pub(super) pq_mode: PqMode,
    pub(super) allow_loopback_direct: bool,
    pub(super) enforce_relay_allowlist: bool,
}

struct LiveDial {
    owner: Option<String>,
    cancel: Cancel,
}

#[derive(Default)]
struct Tables {
    contexts: HashMap<String, (u64, Vec<Weak<DialContext>>)>,
    live: HashMap<u64, LiveDial>,
    next: u64,
    next_touch: u64,
}

pub(super) struct DialShared {
    cfg: DialConfig,
    hints: Option<Arc<PenDirectHintCache>>,
    winners: RelayWinnerCache,
    /// The relay tunnels this service's dials share; retired process-wide.
    pub(super) tunnels: Tunnels,
    tables: Mutex<Tables>,
}

fn lock(m: &Mutex<Tables>) -> MutexGuard<'_, Tables> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The table key of a pool target and the owner generation its work is made for (as the pool's own key,
/// `go/session_pool.go:387`): a dial finds only the context of its own owner and generation.
pub(super) fn context_key(t: &PoolTarget, owner: Option<(&str, u64)>) -> String {
    let (name, generation) = owner.unwrap_or(("", 0));
    format!(
        "{}|{}|{}|{}|{name}|{generation}",
        t.phone_key, t.node_id, t.node_noise_pub, t.service
    )
}

impl DialShared {
    pub(super) fn new(cfg: DialConfig, hints: Option<Arc<PenDirectHintCache>>) -> Arc<Self> {
        Arc::new(Self {
            cfg,
            hints,
            winners: RelayWinnerCache::new(),
            tunnels: Tunnels::default(),
            tables: Mutex::new(Tables::default()),
        })
    }

    /// Makes `ctx` the newest context of `key` (the caller keeps it alive while it may need a dial).
    /// Aggressively prunes dead weak entries without ever evicting a live context needed by an
    /// admitted dial (total live keys are bounded by `MAX_RUNNING_OPS` + media proxy route cap).
    pub(super) fn remember(&self, key: String, ctx: &Arc<DialContext>) {
        let mut t = lock(&self.tables);
        if t.contexts.len() >= COLLECT_AFTER_KEYS {
            t.contexts.retain(|_, (_, list)| {
                list.retain(|w| w.strong_count() > 0);
                !list.is_empty()
            });
        }
        t.next_touch = t.next_touch.wrapping_add(1);
        let touch = t.next_touch;
        let (entry_touch, list) = t.contexts.entry(key).or_insert_with(|| (touch, Vec::new()));
        *entry_touch = touch;
        list.retain(|w| w.strong_count() > 0 && !std::ptr::eq(w.as_ptr(), Arc::as_ptr(ctx)));
        list.push(Arc::downgrade(ctx));
    }

    pub(super) fn clear(&self) {
        let mut t = lock(&self.tables);
        t.contexts.clear();
    }

    fn lookup(&self, key: &str) -> Option<Arc<DialContext>> {
        lock(&self.tables)
            .contexts
            .get(key)?
            .1
            .iter()
            .rev()
            .find_map(Weak::upgrade)
    }

    /// Cancels every live dial of `owner`, then runs `commit` (the registry's increment), then forgets the owner's
    /// contexts, all under the table's mutex. Returns what `commit` returned.
    pub(super) fn retire_owner(&self, owner: &str, commit: impl FnOnce() -> u64) -> u64 {
        let mut t = lock(&self.tables);
        for d in t.live.values() {
            if d.owner.as_deref() == Some(owner) {
                d.cancel.cancel();
            }
        }
        let generation = commit();
        t.contexts.retain(|_, (_, list)| {
            list.retain(|w| {
                w.upgrade()
                    .is_some_and(|c| c.owner.as_deref() != Some(owner))
            });
            !list.is_empty()
        });
        generation
    }

    pub(super) fn live_dials(&self) -> usize {
        lock(&self.tables).live.len()
    }

    pub(super) fn contexts_of(&self, owner: &str) -> usize {
        lock(&self.tables)
            .contexts
            .values()
            .flat_map(|(_, list)| list.iter())
            .filter_map(Weak::upgrade)
            .filter(|c| c.owner.as_deref() == Some(owner))
            .count()
    }

    /// Registers a live dial under the owner its fence names (never a context's guess).
    fn register(&self, fence: &DialFence) -> Result<(u64, Cancel), PoolError> {
        let owner = fence.owner().map(|f| f.owner().name().to_owned());
        let cancel = fence.cancel().child();
        let mut t = lock(&self.tables);
        // Checked under the mutex retirement takes: a retirement after this finds the dial and cancels it.
        if fence.is_canceled() || cancel.is_canceled() {
            return Err(fenced(fence));
        }
        let id = t.next;
        t.next = t.next.wrapping_add(1);
        t.live.insert(
            id,
            LiveDial {
                owner,
                cancel: cancel.clone(),
            },
        );
        Ok((id, cancel))
    }

    async fn cached_hints(&self, target: &PoolTarget) -> CachedHints {
        let Some(cache) = self.hints.clone() else {
            return CachedHints::default();
        };
        let (node, noise_pub) = (target.node_id.clone(), target.node_noise_pub.clone());
        // The store may still be loading its file: read it off the runtime's workers.
        let raw = tokio::task::spawn_blocking(move || {
            let token = cache.dial_token(node.clone());
            cache.shared_hints(token, node, noise_pub)
        })
        .await
        .unwrap_or_default();
        parse_hints(&raw)
    }

    fn options(&self, target: &PoolTarget, ctx: &DialContext) -> PenDialOptions {
        PenDialOptions {
            channel: self.cfg.channel,
            node_id: target.node_id.clone(),
            remote_noise_pub: ctx.node_noise_pub,
            relays: ctx.relays.clone(),
            direct: ctx.direct.clone(),
            service: target.service.clone(),
            ws_path: String::new(),
            pq_mode: self.cfg.pq_mode,
            offer_rekey: true,
            ask_refusal: true,
            timeout: ctx.timeout,
            allow_loopback_direct: self.cfg.allow_loopback_direct,
            enforce_relay_allowlist: self.cfg.enforce_relay_allowlist,
            fallback_relays: Vec::new(),
        }
    }
}

fn parse_hints(raw: &str) -> CachedHints {
    let list = |v: &serde_json::Value, k: &str| -> Vec<String> {
        v.get(k)
            .and_then(serde_json::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(v) => CachedHints {
            direct: list(&v, "direct"),
            relays: list(&v, "relays"),
        },
        Err(_) => CachedHints::default(),
    }
}

fn fenced(fence: &DialFence) -> PoolError {
    if fence.is_retired() {
        PoolError::Retired
    } else {
        PoolError::Canceled
    }
}

/// Removes a dial from the live table when it ends, however it ends.
struct LiveGuard {
    shared: Arc<DialShared>,
    id: u64,
}

impl Drop for LiveGuard {
    fn drop(&mut self) {
        lock(&self.shared.tables).live.remove(&self.id);
    }
}

pub(super) struct PenPoolDialer(pub(super) Arc<DialShared>);

impl PoolDialer for PenPoolDialer {
    fn dial(
        &self,
        target: PoolTarget,
        fence: DialFence,
    ) -> BoxFuture<'static, Result<Box<dyn PoolIo>, PoolError>> {
        let shared = Arc::clone(&self.0);
        Box::pin(async move {
            let owner = fence
                .owner()
                .map(|f| (f.owner().name().to_owned(), f.generation()));
            let ctx = shared
                .lookup(&context_key(
                    &target,
                    owner.as_ref().map(|(n, g)| (n.as_str(), *g)),
                ))
                .ok_or_else(|| PoolError::Dial {
                    code: None,
                    message: "no dial context for this machine".into(),
                })?;
            let (id, cancel) = shared.register(&fence)?;
            let _live = LiveGuard {
                shared: Arc::clone(&shared),
                id,
            };
            let cached = shared.cached_hints(&target).await;
            let opts = shared.options(&target, &ctx);
            let session = listed_session(&opts);
            let dialed = dial_session_over(
                &opts,
                &session,
                &ctx.identity,
                &shared.winners,
                &cached,
                cancel.notifier(),
                cancel.flag(),
                DialLegs {
                    tunnels: Some(&shared.tunnels),
                    // The pool's cancel and the owner's retirement set this flag synchronously.
                    live: Some({
                        let cancel = cancel.clone();
                        Arc::new(move || !cancel.is_canceled())
                    }),
                },
            )
            .await;
            match dialed {
                Ok(d) => {
                    if cancel.is_canceled() || fence.is_canceled() {
                        // Dropping the link closes it; the pool would close the session anyway.
                        return Err(fenced(&fence));
                    }
                    let link = d.link.stats();
                    if let Some(link) = &link {
                        link.work().follow();
                    }
                    let (io, closed) = splice_pen_stream(d.link, d.session);
                    Ok(Box::new(SplicedIo {
                        io,
                        closed: Some(closed),
                        link,
                    }) as Box<dyn PoolIo>)
                }
                Err(PenClientError::Canceled) => Err(fenced(&fence)),
                Err(e) => Err(PoolError::Dial {
                    code: e.close_code(),
                    message: e.to_string(),
                }),
            }
        })
    }
}

/// A pooled Pen stream whose shutdown ends only once the session's own close went out (the splice reports it): the
/// pool's session close, and so `close_idle_for_node` before another dial, waits until the phone slot is on its way
/// back (bounded by the pool's close bound, past which the pool aborts the connection).
struct SplicedIo {
    io: PenIo,
    closed: Option<oneshot::Receiver<Option<u16>>>,
    /// The link below. Bytes in either direction are work on it, a kept session without a request is none.
    link: Option<Arc<LinkStats>>,
}

/// The one request that a pooled session carries at a time.
const POOL_REQUEST: &str = "http";

impl AsyncRead for SplicedIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let read = Pin::new(&mut self.io).poll_read(cx, buf);
        if buf.filled().len() > before
            && let Some(link) = &self.link
        {
            // The answer has begun, and each part of it holds the link active for a while.
            link.work().request_answered(POOL_REQUEST);
            link.work().touched();
        }
        read
    }
}

impl AsyncWrite for SplicedIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let written = Pin::new(&mut self.io).poll_write(cx, buf);
        if matches!(written, Poll::Ready(Ok(n)) if n > 0)
            && let Some(link) = &self.link
        {
            link.work().request_sent(POOL_REQUEST);
        }
        written
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        // An error shutting the stream down still waits for the splice: it ends the session either way.
        let _ = std::task::ready!(Pin::new(&mut self.io).poll_shutdown(cx));
        if let Some(closed) = self.closed.as_mut() {
            let _ = std::task::ready!(Pin::new(closed).poll(cx));
            self.closed = None;
        }
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_mobile_transport::svc::owner_gen::OwnerRegistry;
    use std::sync::atomic::Ordering;

    fn shared() -> Arc<DialShared> {
        DialShared::new(
            DialConfig {
                channel: ChannelTag::Release,
                pq_mode: PqMode::Prefer,
                allow_loopback_direct: false,
                enforce_relay_allowlist: true,
            },
            None,
        )
    }

    fn ctx(owner: Option<&str>) -> Arc<DialContext> {
        Arc::new(DialContext {
            identity: PenIdentity::from_phone_noise_key([7u8; 32]).unwrap(),
            node_noise_pub: [9u8; 32],
            relays: vec!["https://relay.invalid".into()],
            direct: Vec::new(),
            timeout: Duration::from_secs(1),
            owner: owner.map(ToOwned::to_owned),
        })
    }

    #[test]
    fn retirement_cancels_the_owners_live_dials_before_the_commit() {
        let s = shared();
        let owners = OwnerRegistry::new();
        let generation = owners.generation("acct");
        let fence = DialFence::new(
            Cancel::new(),
            Some(owners.fence("acct", generation).unwrap()),
        );
        let other = DialFence::new(Cancel::new(), None);
        let (_, mine) = s.register(&fence).unwrap();
        let (_, theirs) = s.register(&other).unwrap();
        let next = s.retire_owner("acct", || {
            // The flag the confirmation reads is already set when the generation moves.
            assert!(mine.flag().load(Ordering::Acquire));
            owners.commit_retirement("acct")
        });
        assert_eq!(next, generation + 1);
        assert!(!theirs.is_canceled());
        // A dial of the retired generation registers no more.
        assert_eq!(s.register(&fence).unwrap_err(), PoolError::Retired);
    }

    #[test]
    fn the_pools_cancel_reaches_the_dial_flag_synchronously() {
        let s = shared();
        let pool_cancel = Cancel::new();
        let fence = DialFence::new(pool_cancel.clone(), None);
        let (_, dial) = s.register(&fence).unwrap();
        pool_cancel.cancel();
        assert!(dial.flag().load(Ordering::Acquire));
        assert_eq!(s.register(&fence).unwrap_err(), PoolError::Canceled);
    }

    #[test]
    fn contexts_live_as_long_as_their_holders_and_retirement_forgets_the_owners() {
        let s = shared();
        let (a, b) = (ctx(Some("acct")), ctx(None));
        s.remember("k1".into(), &a);
        s.remember("k2".into(), &b);
        for i in 0..100 {
            s.remember(format!("x{i}"), &ctx(None));
        }
        assert!(s.lookup("k1").is_some() && s.lookup("k2").is_some());
        assert!(s.lookup("x5").is_none(), "a context nobody holds is gone");
        assert_eq!(s.contexts_of("acct"), 1);
        s.retire_owner("acct", || 2);
        assert!(s.lookup("k1").is_none());
        assert!(s.lookup("k2").is_some());
        drop(b);
        assert!(s.lookup("k2").is_none());
    }

    #[test]
    fn hints_json_is_read_leniently() {
        let h = parse_hints(r#"{"direct":["10.0.0.2:7000"],"relays":["https://r.example"]}"#);
        assert_eq!(h.direct, vec!["10.0.0.2:7000"]);
        assert_eq!(h.relays, vec!["https://r.example"]);
        assert_eq!(parse_hints("not json"), CachedHints::default());
    }

    #[test]
    fn a_dial_finds_only_the_context_of_its_own_owner_generation() {
        let s = shared();
        let t = PoolTarget {
            phone_key: "p".into(),
            node_id: "n".into(),
            node_noise_pub: "k".into(),
            service: "goat2".into(),
        };
        let mine = ctx(Some("acct"));
        s.remember(context_key(&t, Some(("acct", 1))), &mine);
        assert!(s.lookup(&context_key(&t, Some(("acct", 1)))).is_some());
        assert!(s.lookup(&context_key(&t, Some(("acct", 2)))).is_none());
        assert!(s.lookup(&context_key(&t, Some(("other", 1)))).is_none());
        assert!(s.lookup(&context_key(&t, None)).is_none());
    }

    #[test]
    fn dial_contexts_prune_dead_keys_preserve_live_dials_and_cap_per_key() {
        let s = shared();
        // Live contexts needed by admitted dials are NEVER evicted when dead keys are pruned.
        let mut live = Vec::new();
        for i in 0..32 {
            let c = ctx(None);
            s.remember(format!("live-k-{i}"), &c);
            live.push(c);
        }
        for i in 0..200 {
            let dead = ctx(None);
            s.remember(format!("dead-k-{i}"), &dead);
        }
        // Trigger one more remember so dead weak keys are swept.
        let trigger = ctx(None);
        s.remember("live-trigger".into(), &trigger);
        // Dead weak keys must be pruned periodically so map size stays bounded by live + COLLECT_AFTER_KEYS.
        assert!(
            lock(&s.tables).contexts.len() <= 33 + COLLECT_AFTER_KEYS,
            "dead weak keys must be pruned"
        );
        for i in 0..32 {
            assert!(
                s.lookup(&format!("live-k-{i}")).is_some(),
                "live dial context {i} must not be evicted"
            );
        }

        // Multiple live contexts on the same key must all survive until dropped, then be pruned.
        let mut same_key = Vec::new();
        for _ in 0..24 {
            let c = ctx(None);
            s.remember("same-key".into(), &c);
            same_key.push(c);
        }
        let oldest = same_key.remove(0);
        drop(same_key);
        assert!(
            s.lookup("same-key").is_some(),
            "oldest live context on same key must remain discoverable after newer contexts drop"
        );
        drop(oldest);
        assert!(s.lookup("same-key").is_none());
    }
}
