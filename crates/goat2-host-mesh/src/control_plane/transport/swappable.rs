//! Runtime-swappable Raft dialer, route/policy watches, and production Pen 2 Raft dialer.

use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use goat2_control::NodeId;
use goat2_control::wire::LocalRefusal;
use goat2_mesh::pen::PenNode;

use super::directory::PeerDirectory;
use super::{BoxedRaftStream, RaftDialFuture, RaftDialer};
use crate::pen_links::Bindings;

/// Initial backoff before re-evaluating an unauthorized automatic Raft peer when no policy,
/// binding, or route watch event fires. Any watch change wakes the peer immediately.
pub(in crate::control_plane) const DENIED_INITIAL_BACKOFF: std::time::Duration =
    std::time::Duration::from_secs(30);
/// Upper bound on recheck backoff while an automatic Raft peer remains unauthorized.
pub(in crate::control_plane) const DENIED_MAX_BACKOFF: std::time::Duration =
    std::time::Duration::from_secs(300);

type PolicyWatch = tokio::sync::watch::Receiver<std::collections::BTreeSet<String>>;
pub(in crate::control_plane) type AutoPolicy = dyn Fn(&str) -> Option<PolicyWatch> + Send + Sync;

/// Cloneable dialer handle whose underlying [`RaftDialer`] can be attached and detached at runtime
/// as Pen 2 service sessions start and stop.
#[derive(Clone)]
pub struct SwappableRaftDialer {
    pub(in crate::control_plane) policy: Arc<std::sync::OnceLock<Box<AutoPolicy>>>,
    pub(in crate::control_plane) policy_watch: Arc<RwLock<Option<PolicyWatch>>>,
    routes: tokio::sync::watch::Sender<()>,
    binding_changes: Arc<RwLock<Option<tokio::sync::watch::Receiver<u64>>>>,
    inner: Arc<RwLock<Option<Arc<dyn RaftDialer>>>>,
}

impl Default for SwappableRaftDialer {
    fn default() -> Self {
        Self {
            inner: Default::default(),
            binding_changes: Default::default(),
            policy: Default::default(),
            policy_watch: Default::default(),
            routes: tokio::sync::watch::channel(()).0,
        }
    }
}

#[derive(Clone)]
pub(in crate::control_plane) struct RouteWatch {
    policy: Option<PolicyWatch>,
    routes: tokio::sync::watch::Receiver<()>,
    bindings: Option<tokio::sync::watch::Receiver<u64>>,
}

impl RouteWatch {
    pub(super) fn is_invalidated(&self) -> bool {
        fn changed<T>(watch: &tokio::sync::watch::Receiver<T>) -> bool {
            watch.has_changed().unwrap_or(true)
        }
        changed(&self.routes)
            || self.bindings.as_ref().is_some_and(changed)
            || self.policy.as_ref().is_some_and(changed)
    }

    pub(in crate::control_plane) async fn invalidated(&mut self) {
        async fn changed<T>(watch: &mut Option<tokio::sync::watch::Receiver<T>>) {
            match watch {
                Some(rx) => {
                    let _ = rx.changed().await;
                }
                None => std::future::pending().await,
            }
        }
        tokio::select! {
            _ = self.routes.changed() => {}
            _ = changed(&mut self.bindings) => {}
            _ = changed(&mut self.policy) => {}
        }
    }
}

impl SwappableRaftDialer {
    pub(in crate::control_plane) fn set_binding_watch(
        &self,
        watch: Option<tokio::sync::watch::Receiver<u64>>,
    ) {
        *self
            .binding_changes
            .write()
            .unwrap_or_else(|p| p.into_inner()) = watch;
        self.invalidate();
    }

    pub(in crate::control_plane) fn set_policy_watch(&self, watch: PolicyWatch) {
        let same = self
            .policy_watch
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .is_some_and(|existing| existing.same_channel(&watch));
        if !same {
            *self.policy_watch.write().unwrap_or_else(|p| p.into_inner()) = Some(watch);
        }
    }

    fn set_policy_watch_ref(&self, watch: &PolicyWatch) {
        let same = self
            .policy_watch
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .is_some_and(|existing| existing.same_channel(watch));
        if !same {
            *self.policy_watch.write().unwrap_or_else(|p| p.into_inner()) = Some(watch.clone());
        }
    }

    pub(in crate::control_plane) fn route_watch(
        &self,
        machine: Option<&str>,
    ) -> io::Result<RouteWatch> {
        self.route_watch_for_call(machine).map_err(|(err, _)| err)
    }

    /// Evaluates the outgoing route policy and snapshots all route/binding/policy watches **before**
    /// calling `policy(machine)`. On `PermissionDenied`, returns the pre-check [`RouteWatch`] so
    /// any concurrent authorization, binding, or route change during the policy check cannot be
    /// swallowed by a post-check `borrow_and_update()`.
    pub(in crate::control_plane) fn route_watch_for_call(
        &self,
        machine: Option<&str>,
    ) -> Result<RouteWatch, (io::Error, Option<RouteWatch>)> {
        let mut routes = self.routes.subscribe();
        routes.borrow_and_update();
        let mut bindings = self
            .binding_changes
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(watch) = &mut bindings {
            watch.borrow_and_update();
        }
        let policy = if let (Some(check), Some(machine)) = (self.policy.get(), machine) {
            let mut pre_policy = self
                .policy_watch
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            if let Some(watch) = &mut pre_policy {
                watch.borrow_and_update();
            }
            match check(machine) {
                Some(watch) => {
                    self.set_policy_watch_ref(&watch);
                    Some(watch)
                }
                None => {
                    // If `pre_policy` was absent before `check(machine)` ran and `check` just
                    // installed `self.policy_watch` (via `access.subscribe_members()`, which
                    // already snapshotted the pre-check generation), adopt it WITHOUT calling
                    // `borrow_and_update()` so a concurrent membership change is not lost.
                    let denied_policy = pre_policy.or_else(|| {
                        self.policy_watch
                            .read()
                            .unwrap_or_else(|p| p.into_inner())
                            .clone()
                    });
                    return Err((
                        LocalRefusal::error(
                            io::ErrorKind::PermissionDenied,
                            "automatic Raft peer not authorized",
                        ),
                        Some(RouteWatch {
                            routes,
                            bindings,
                            policy: denied_policy,
                        }),
                    ));
                }
            }
        } else {
            None
        };
        Ok(RouteWatch {
            routes,
            bindings,
            policy,
        })
    }

    pub(in crate::control_plane) fn invalidate(&self) {
        self.routes.send_replace(());
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_dialer(dialer: Arc<dyn RaftDialer>) -> Self {
        Self {
            inner: Arc::new(RwLock::new(Some(dialer))),
            ..Default::default()
        }
    }

    pub fn set(&self, dialer: Arc<dyn RaftDialer>) {
        *self.inner.write().unwrap_or_else(|p| p.into_inner()) = Some(dialer);
        self.invalidate();
    }

    pub fn clear(&self) {
        *self.inner.write().unwrap_or_else(|p| p.into_inner()) = None;
        self.invalidate();
    }

    pub fn is_attached(&self) -> bool {
        self.inner
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
    }
}

impl goat2_control::wire::Dialer for SwappableRaftDialer {
    type Stream = BoxedRaftStream;

    fn dial(
        &self,
        target: NodeId,
        addr: &str,
    ) -> impl Future<Output = io::Result<Self::Stream>> + Send {
        let dialer = self.inner.read().unwrap_or_else(|p| p.into_inner()).clone();
        let addr = addr.to_owned();
        async move {
            let Some(dialer) = dialer else {
                return Err(LocalRefusal::error(
                    io::ErrorKind::NotConnected,
                    "raft transport not attached",
                ));
            };
            dialer.dial(target, &addr).await
        }
    }
}

/// Production Pen 2 dialer opening `goat2-raft` streams via [crate::pen_dial::open_pen_service] (the Pen node's
/// `service.dial`, else `goat2-pen pipe`).
pub struct PenRaftDialer {
    pen_node: Arc<PenNode>,
    pen_binary: Arc<Path>,
    peers: Arc<PeerDirectory>,
    bindings: Arc<Bindings>,
}

impl PenRaftDialer {
    pub fn new(
        pen_node: PenNode,
        pen_binary: PathBuf,
        peers: Arc<PeerDirectory>,
        bindings: Arc<Bindings>,
    ) -> Self {
        Self {
            pen_node: Arc::new(pen_node),
            pen_binary: Arc::from(pen_binary.into_boxed_path()),
            peers,
            bindings,
        }
    }
}

impl RaftDialer for PenRaftDialer {
    fn dial(&self, target: NodeId, addr: &str) -> RaftDialFuture {
        let service_target = match self
            .peers
            .resolve_dial_target(target, addr, Some(&self.bindings))
            .ready(target, addr)
        {
            Ok(target) => target,
            Err(err) => return Box::pin(std::future::ready(Err(err))),
        };
        let pen_node = Arc::clone(&self.pen_node);
        let pen_binary = Arc::clone(&self.pen_binary);
        Box::pin(async move {
            let stream = crate::pen_dial::open_pen_service(
                &pen_node,
                &pen_binary,
                &service_target,
                goat2_control::wire::SERVICE,
            )
            .await
            .map_err(|e| io::Error::other(e.to_string()))?;
            Ok(Box::pin(stream) as BoxedRaftStream)
        })
    }
}
