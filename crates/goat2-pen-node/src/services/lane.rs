//! [`ServicesLane`], the lane's attachment to the daemon, and [`Services`], the state its ops share.
//!
//! The lane serves `service.register` always, and `service.dial`, `service.dial.direct` and `service.dial.primary`
//! (with their status features, D9) only once a [`SessionOpener`] is given: without lane P2-D's outgoing sessions a
//! dial could reach nobody, so the daemon answers those ops Go's `unknown op` rather than a dial that cannot work.
//! It adds the reach reason of `reach.go` (a goat2 registration that lists a phone or holds a live pairing invite)
//! and gives lane P2-D [`Services::serve_stream`] for the service streams it accepts.
//!
//! Owner: lane P2-E (services).

use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_proto::control::holder::HolderClient;
use tokio::sync::Semaphore;

use super::book::Book;
use super::clients_port::ClientEvents;
use super::opener::SessionOpener;
use super::{dial, register};
use crate::control::{OpCall, OpFuture};
use crate::runtime::ports::ReachPolicy;
use crate::runtime::{Core, Install, Lane};

/// Deliveries at once by default and at most (`maxDeliveries`, `maxDeliveriesCap`).
pub const MAX_DELIVERIES: usize = 512;
pub const MAX_DELIVERIES_CAP: usize = 1024;

/// The status features of the dial ops (`servicedial.go:46-60`).
pub const SERVICE_DIAL_FEATURE: &str = "service.dial/1";
pub const SERVICE_DIAL_DIRECT_FEATURE: &str = "service.dial.direct/1";
pub const SERVICE_DIAL_PRIMARY_FEATURE: &str = "service.dial.primary/1";

/// Limits Go keeps in package variables, so tests can lower them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceLimits {
    /// Deliveries at once (`Options.MaxDeliveries`, clamped to 1..=1024; 0 is the default 512).
    pub max_deliveries: usize,
    /// Connecting to the program (`deliveryDialTimeout`).
    pub delivery_dial: Duration,
    /// The proof exchange (`deliveryAnswerTimeout`).
    pub delivery_answer: Duration,
    /// The discard after a registration's last line (`holderDrainTime`).
    pub holder_drain: Duration,
    /// Direct candidates on loopback may be dialed (`dialLoopback`, tests only).
    pub direct_loopback: bool,
}

impl Default for ServiceLimits {
    fn default() -> Self {
        ServiceLimits {
            max_deliveries: MAX_DELIVERIES,
            delivery_dial: Duration::from_secs(5),
            delivery_answer: Duration::from_secs(5),
            holder_drain: Duration::from_secs(5),
            direct_loopback: false,
        }
    }
}

/// `clampMaxDeliveries`.
pub fn clamp_max_deliveries(v: usize) -> usize {
    match v {
        0 => MAX_DELIVERIES,
        v => v.min(MAX_DELIVERIES_CAP),
    }
}

/// The direct candidates a service invite answers (P2-F's `directCandidates`, `clientops.go:478-483`, read before the
/// book's lock: it probes the LAN); none without a direct listener.
pub type DirectCandidates = Arc<dyn Fn(Arc<Core>) -> BoxFuture<'static, Vec<String>> + Send + Sync>;

/// The relays `service.dial` races (P2-C's `relayPlan`): the mesh relays (configured, then learned) and the fallback
/// relays (`servicedial.go:177-178`).
pub type RelayPlanFn = Arc<dyn Fn(&Core) -> (Vec<String>, Vec<String>) + Send + Sync>;

/// How the lane is built.
#[derive(Clone, Default)]
pub struct ServicesConfig {
    pub limits: ServiceLimits,
    /// Lane P2-D's outgoing sessions; without it the dial ops are not served.
    pub opener: Option<Arc<dyn SessionOpener>>,
    pub direct_candidates: Option<DirectCandidates>,
    /// Lane P2-C's relay plan; without it `service.dial` races config.json's relays and no fallback.
    pub relay_plan: Option<RelayPlanFn>,
}

/// The services' shared state.
pub struct Services {
    pub(crate) book: Book,
    pub(crate) deliveries: Arc<Semaphore>,
    pub(crate) limits: ServiceLimits,
    pub(crate) opener: Option<Arc<dyn SessionOpener>>,
    pub(crate) direct_candidates: Option<DirectCandidates>,
    pub(crate) relay_plan: Option<RelayPlanFn>,
    /// Lane P2-H's hook ([`Services::set_client_events`]).
    pub(crate) events: OnceLock<Weak<dyn ClientEvents>>,
}

impl std::fmt::Debug for Services {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Services")
            .field("registrations", &self.book.len())
            .field("opener", &self.opener.is_some())
            .finish_non_exhaustive()
    }
}

impl Services {
    fn new(cfg: ServicesConfig) -> Self {
        Services {
            book: Book::default(),
            deliveries: Arc::new(Semaphore::new(clamp_max_deliveries(
                cfg.limits.max_deliveries,
            ))),
            limits: cfg.limits,
            opener: cfg.opener,
            direct_candidates: cfg.direct_candidates,
            relay_plan: cfg.relay_plan,
            events: OnceLock::new(),
        }
    }

    /// The service names held now.
    pub fn registrations(&self) -> usize {
        self.book.len()
    }

    /// Deliveries that may start now.
    pub fn free_deliveries(&self) -> usize {
        self.deliveries.available_permits()
    }

    /// `phoneReachable` (reach.go).
    pub fn phone_reachable(&self, now_ms: i64) -> bool {
        self.book.phone_reachable(now_ms)
    }

    /// `hasSoloBlocker` (reach.go), for lane P2-B's solo mesh replacement.
    pub fn has_solo_blocker(&self, now_ms: i64) -> bool {
        self.book.has_solo_blocker(now_ms)
    }

    /// `lookupClientByID`, for lane P2-H's client admission.
    pub fn client_by_id(&self, id: &str) -> Option<HolderClient> {
        self.book.client_by_id(id)
    }
}

struct PhoneReach(Arc<Services>);

impl ReachPolicy for PhoneReach {
    fn meant_to_be_reached(&self, core: &Core) -> bool {
        self.0.phone_reachable(core.now_ms())
    }
}

/// The lane.
#[derive(Debug, Clone)]
pub struct ServicesLane {
    services: Arc<Services>,
}

impl Default for ServicesLane {
    fn default() -> Self {
        Self::new(ServicesConfig::default())
    }
}

impl ServicesLane {
    pub fn new(cfg: ServicesConfig) -> Self {
        ServicesLane {
            services: Arc::new(Services::new(cfg)),
        }
    }

    /// The default lane with lane P2-D's opener.
    pub fn with_opener(opener: Arc<dyn SessionOpener>) -> Self {
        Self::new(ServicesConfig {
            opener: Some(opener),
            ..ServicesConfig::default()
        })
    }

    /// The shared state (P2-D delivers accepted service streams through it).
    pub fn services(&self) -> Arc<Services> {
        Arc::clone(&self.services)
    }
}

fn dial_op(svc: &Arc<Services>, mode: dial::Mode) -> Arc<dyn crate::control::OpHandler> {
    let svc = Arc::clone(svc);
    Arc::new(move |call: OpCall| -> OpFuture {
        Box::pin(dial::serve(Arc::clone(&svc), call, mode))
    })
}

impl Lane for ServicesLane {
    fn name(&self) -> &'static str {
        "services"
    }

    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        let svc = Arc::clone(&self.services);
        at.op(
            "service.register",
            Arc::new(move |call: OpCall| -> OpFuture {
                Box::pin(register::serve(Arc::clone(&svc), call))
            }),
        )?;
        if self.services.opener.is_some() {
            at.op("service.dial", dial_op(&self.services, dial::Mode::Any))?;
            at.op(
                "service.dial.direct",
                dial_op(&self.services, dial::Mode::Direct),
            )?;
            at.op(
                "service.dial.primary",
                dial_op(&self.services, dial::Mode::Primary),
            )?;
            at.advertise(SERVICE_DIAL_FEATURE);
            at.advertise(SERVICE_DIAL_DIRECT_FEATURE);
            at.advertise(SERVICE_DIAL_PRIMARY_FEATURE);
        }
        at.reach(Arc::new(PhoneReach(Arc::clone(&self.services))));
        Ok(())
    }
}
