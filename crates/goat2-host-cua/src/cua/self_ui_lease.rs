//! A lease on GOAT's own window for computer use: off by default, and never a way around the exclusion.
//!
//! GOAT refuses its own windows by app identity (super::manifest, app_excluded). That refusal decides
//! access and stays in force here. This boundary judges the refused call against a lease a person
//! accepted, and the engine uses the answer to refuse more precisely
//! (engine/self_ui.rs). An answer of "in scope" does not let the call through: the driver admits whole
//! apps, so letting GOAT in would open the person's own window as well. A change that opens a leased
//! window needs a driver limit per window and must judge the call again right before it is sent.
//!
//! What a lease is:
//! - A person accepts the hash of one exact offer (thread, window, routes, frames, time). An offer can be
//!   accepted once, and any revocation drops the offers still waiting.
//! - The window is a separate one made for that offer, never the window the person works in.
//! - It lasts ten minutes at most, by the wall clock and by a clock that never runs back.
//! - The nine zones of [SelfUiZone] stay refused, and so does everything the offer does not name.
//!
//! Where the window is and what it shows comes from [SelfUiSurfaceSource], never from call arguments.
//! The lock here is a leaf: it is not held while the source or the telemetry sink runs.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use goat2_contracts::ThreadId;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::screen::app_port::AppMethod;

mod zones;
pub use zones::SelfUiZone;
use zones::{SurfaceId, call_zone, classify};

#[cfg(test)]
pub(crate) mod tests;

/// The longest a lease or a waiting offer lasts.
pub const MAX_SELF_UI_LEASE: Duration = Duration::from_secs(10 * 60);
/// Leases and waiting offers kept at once, each.
const MAX_KEPT: usize = 32;

/// A zone refused a call although its lease is valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, thiserror::Error)]
#[error("this part of GOAT's own window is never open to an agent: {zone}")]
pub struct SelfUiHardExcluded {
    pub zone: SelfUiZone,
}

/// Why a call on GOAT's own window is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SelfUiRefusal {
    #[error(transparent)]
    HardExcluded(#[from] SelfUiHardExcluded),
    #[error("no lease covers this window for this thread")]
    LeaseMissing,
    #[error("the lease was revoked")]
    LeaseRevoked,
    #[error("the lease has expired")]
    LeaseExpired,
    #[error("the window or the lease is not the one that was accepted")]
    OfferMismatch,
    #[error("the person's own window is never leased")]
    PrimaryWindow,
    #[error("what the window shows cannot be read")]
    SurfaceUnreadable,
    #[error("the lease does not name what the window shows")]
    NotOffered,
}

impl SelfUiRefusal {
    pub const fn as_str(self) -> &'static str {
        match self {
            SelfUiRefusal::HardExcluded(_) => "hard_excluded",
            SelfUiRefusal::LeaseMissing => "lease_missing",
            SelfUiRefusal::LeaseRevoked => "lease_revoked",
            SelfUiRefusal::LeaseExpired => "lease_expired",
            SelfUiRefusal::OfferMismatch => "offer_mismatch",
            SelfUiRefusal::PrimaryWindow => "primary_window",
            SelfUiRefusal::SurfaceUnreadable => "surface_unreadable",
            SelfUiRefusal::NotOffered => "not_offered",
        }
    }
}

/// Why no offer or lease was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SelfUiGrantError {
    #[error("leases on GOAT's own window are off")]
    Off,
    #[error("the lease time is out of range")]
    TimeOutOfRange,
    #[error("the window is not one of GOAT's, or cannot be read")]
    UnknownWindow,
    #[error("the person's own window is never leased")]
    PrimaryWindow,
    #[error("the window was not made for this offer")]
    OtherWindow,
    #[error("an offer names at least one route, and only readable ids")]
    UnreadableScope,
    #[error(transparent)]
    HardExcluded(#[from] SelfUiHardExcluded),
    #[error("this offer id is already in use")]
    OfferInUse,
    #[error("leases were revoked while the offer was made")]
    Revoked,
    #[error("no such offer is waiting")]
    NoOffer,
    #[error("the accepted hash is not this offer's")]
    HashMismatch,
    #[error("the window is already leased")]
    AlreadyLeased,
    #[error("too many offers or leases are open")]
    TooMany,
}

/// One window of one process: ids are reused by the OS, a start time with them is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelfUiWindowIdentity {
    pub pid: u32,
    pub process_start_us: u64,
    pub window_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelfUiWindowRole {
    /// Any window the person works in.
    Primary,
    /// A separate window opened for this one offer.
    LeaseIsolated { offer_id: String },
}

/// What a GOAT window shows now, as the host knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfUiSurface {
    pub window: SelfUiWindowIdentity,
    pub role: SelfUiWindowRole,
    pub route: String,
    /// Every mounted panel, dialog, sheet and overlay.
    pub frames: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelfUiReading {
    NotGoat,
    /// GOAT's window, but the source cannot name everything it shows.
    Unreadable,
    Surface(SelfUiSurface),
}

/// The host's own knowledge of its windows. An answer must not wait and must not come from the agent.
pub trait SelfUiSurfaceSource: Send + Sync {
    fn read(&self, window_id: u64) -> SelfUiReading;
}

/// What a person is asked to accept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfUiLeaseOffer {
    pub offer_id: String,
    pub thread: ThreadId,
    pub window: SelfUiWindowIdentity,
    pub routes: BTreeSet<String>,
    pub frames: BTreeSet<String>,
    pub lasts: Duration,
    /// Random, so that an answer to one offer never fits a later one with the same terms.
    nonce: String,
}

impl SelfUiLeaseOffer {
    /// SHA-256 over every field, each with its length, so no two offers read the same.
    pub fn hash(&self) -> String {
        let mut hasher = Sha256::new();
        let mut field = |bytes: &[u8]| {
            hasher.update((bytes.len() as u64).to_be_bytes());
            hasher.update(bytes);
        };
        field(b"goat2.self_ui_lease.offer.v1");
        field(self.nonce.as_bytes());
        field(self.offer_id.as_bytes());
        field(self.thread.as_str().as_bytes());
        field(&self.window.pid.to_be_bytes());
        field(&self.window.process_start_us.to_be_bytes());
        field(&self.window.window_id.to_be_bytes());
        field(&self.lasts.as_millis().to_be_bytes());
        for ids in [&self.routes, &self.frames] {
            field(&(ids.len() as u64).to_be_bytes());
            for id in ids {
                field(id.as_bytes());
            }
        }
        hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

/// A lease a person accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfUiLease {
    pub lease_id: String,
    pub offer_hash: String,
    pub window_id: u64,
    pub expires_at_ms: i64,
    pub revoked: bool,
    offer: SelfUiLeaseOffer,
    granted: SelfUiNow,
}

/// The two clocks a lease ends by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelfUiNow {
    pub wall_ms: i64,
    pub steady: Instant,
}

impl SelfUiNow {
    /// Whether lasts has passed since start by either clock: the steady one can stand still while the
    /// computer sleeps. A wall clock set back before start counts as over.
    fn is_past(self, start: SelfUiNow, lasts: Duration) -> bool {
        self.wall_ms < start.wall_ms || self.has_elapsed(start, lasts)
    }

    fn has_elapsed(self, start: SelfUiNow, lasts: Duration) -> bool {
        let wall = u64::try_from(self.wall_ms.saturating_sub(start.wall_ms)).unwrap_or(0);
        Duration::from_millis(wall) >= lasts
            || self.steady.saturating_duration_since(start.steady) >= lasts
    }
}

impl SelfUiLease {
    fn is_over(&self, now: SelfUiNow) -> bool {
        now.wall_ms >= self.expires_at_ms || now.is_past(self.granted, self.offer.lasts)
    }

    fn is_live(&self, now: SelfUiNow) -> bool {
        !self.revoked && !self.is_over(now)
    }
}

/// The call the engine refused.
pub struct SelfUiCall<'a> {
    pub thread: &'a ThreadId,
    pub window_id: u64,
    pub method: AppMethod,
    pub args: &'a Value,
}

/// An agent went for GOAT's own window: there was no control for what it wanted.
///
/// Carries no route or frame text. offered_route is set only when a person accepted that route by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SelfUiFallbackTelemetry {
    pub event: &'static str,
    pub thread_id: String,
    pub lease_id: Option<String>,
    pub window_id: u64,
    pub method: &'static str,
    pub offered_route: Option<String>,
    /// "in_scope" or the refusal's name.
    pub outcome: &'static str,
    pub zone: Option<SelfUiZone>,
    pub at_ms: i64,
}

pub const SELF_UI_MISSING_CONTROL_EVENT: &str = "self_ui_missing_control_frame";

pub trait SelfUiTelemetrySink: Send + Sync {
    fn record(&self, event: &SelfUiFallbackTelemetry);
}

/// Writes each event to the host log.
struct LogTelemetry;

impl SelfUiTelemetrySink for LogTelemetry {
    fn record(&self, event: &SelfUiFallbackTelemetry) {
        tracing::info!(
            target: "goat2_host::cua::self_ui",
            event = event.event,
            thread_id = %event.thread_id,
            lease_id = event.lease_id.as_deref(),
            window_id = event.window_id,
            method = event.method,
            offered_route = event.offered_route.as_deref(),
            outcome = event.outcome,
            zone = event.zone.map(SelfUiZone::as_str),
            at_ms = event.at_ms,
            "an agent used GOAT's own window for something no control covers"
        );
    }
}

#[derive(Default)]
struct State {
    /// None while leases are off.
    source: Option<Arc<dyn SelfUiSurfaceSource>>,
    offers: Vec<(SelfUiLeaseOffer, SelfUiNow)>,
    leases: Vec<SelfUiLease>,
    /// Goes up with every revocation and switch, so an offer that was being made meanwhile is dropped.
    revocations: u64,
}

impl State {
    fn restart(&mut self, source: Option<Arc<dyn SelfUiSurfaceSource>>) {
        *self = State {
            source,
            revocations: self.revocations.wrapping_add(1),
            ..State::default()
        };
    }
}

/// Every offer and lease of this host. Off until [SelfUiLeaseBoundary::turn_on].
pub struct SelfUiLeaseBoundary {
    state: Mutex<State>,
    telemetry: Arc<dyn SelfUiTelemetrySink>,
}

impl Default for SelfUiLeaseBoundary {
    fn default() -> Self {
        Self::with_telemetry(Arc::new(LogTelemetry))
    }
}

impl SelfUiLeaseBoundary {
    pub fn with_telemetry(telemetry: Arc<dyn SelfUiTelemetrySink>) -> Self {
        Self {
            state: Mutex::default(),
            telemetry,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Turns leases on with the host's knowledge of its windows. Offers and leases never carry over.
    pub fn turn_on(&self, source: Arc<dyn SelfUiSurfaceSource>) {
        self.state().restart(Some(source));
    }

    /// Turns leases off and forgets every offer and lease.
    pub fn turn_off(&self) {
        self.state().restart(None);
    }

    pub fn is_on(&self) -> bool {
        self.state().source.is_some()
    }

    fn surface(&self, window_id: u64) -> Result<SelfUiSurface, SelfUiGrantError> {
        let source = self.state().source.clone().ok_or(SelfUiGrantError::Off)?;
        match source.read(window_id) {
            SelfUiReading::Surface(surface) if surface.window.window_id == window_id => Ok(surface),
            _ => Err(SelfUiGrantError::UnknownWindow),
        }
    }

    /// Makes the offer a person is asked to accept, for the window opened under offer_id.
    ///
    /// For the host's person-only approval path: no agent tool may reach this or
    /// [SelfUiLeaseBoundary::grant], and both callers check that computer use is on, not stopped and the
    /// screen is unlocked.
    #[allow(
        clippy::too_many_arguments,
        reason = "each argument is one line of what the person accepts"
    )]
    pub fn prepare_offer(
        &self,
        offer_id: &str,
        thread: &ThreadId,
        window_id: u64,
        routes: &[&str],
        frames: &[&str],
        lasts: Duration,
        now: SelfUiNow,
    ) -> Result<SelfUiLeaseOffer, SelfUiGrantError> {
        let revocations = self.state().revocations;
        let surface = self.surface(window_id)?;
        made_for(&surface, offer_id)?;
        if lasts < Duration::from_secs(1) || lasts > MAX_SELF_UI_LEASE {
            return Err(SelfUiGrantError::TimeOutOfRange);
        }
        let routes = scope(routes)?;
        if routes.is_empty() {
            return Err(SelfUiGrantError::UnreadableScope);
        }
        let offer = SelfUiLeaseOffer {
            offer_id: offer_id.to_owned(),
            thread: thread.clone(),
            window: surface.window,
            routes,
            frames: scope(frames)?,
            lasts,
            nonce: uuid::Uuid::new_v4().simple().to_string(),
        };
        let mut state = self.state();
        if state.source.is_none() {
            return Err(SelfUiGrantError::Off);
        }
        if state.revocations != revocations {
            return Err(SelfUiGrantError::Revoked);
        }
        state
            .offers
            .retain(|(_, made)| !now.has_elapsed(*made, MAX_SELF_UI_LEASE));
        if state.offers.iter().any(|(o, _)| o.offer_id == offer_id)
            || state.leases.iter().any(|l| l.offer.offer_id == offer_id)
        {
            return Err(SelfUiGrantError::OfferInUse);
        }
        if state.offers.len() >= MAX_KEPT {
            return Err(SelfUiGrantError::TooMany);
        }
        state.offers.push((offer.clone(), now));
        Ok(offer)
    }

    /// Turns a waiting offer into a lease. The offer is spent even when the hash is wrong.
    pub fn grant(
        &self,
        offer_id: &str,
        accepted_hash: &str,
        now: SelfUiNow,
    ) -> Result<SelfUiLease, SelfUiGrantError> {
        let (offer, made) = {
            let state = self.state();
            if state.source.is_none() {
                return Err(SelfUiGrantError::Off);
            }
            let at = state
                .offers
                .iter()
                .position(|(offer, _)| offer.offer_id == offer_id)
                .ok_or(SelfUiGrantError::NoOffer)?;
            // Left in the list until the window was read, so a revocation meanwhile still removes it.
            state.offers[at].clone()
        };
        let surface = self.surface(offer.window.window_id);
        let mut state = self.state();
        let waiting = state.offers.len();
        state.offers.retain(|(o, _)| o != &offer);
        if state.offers.len() == waiting || now.is_past(made, MAX_SELF_UI_LEASE) {
            return Err(SelfUiGrantError::NoOffer);
        }
        let surface = surface?;
        made_for(&surface, offer_id)?;
        if surface.window != offer.window {
            return Err(SelfUiGrantError::OtherWindow);
        }
        let offer_hash = offer.hash();
        if accepted_hash != offer_hash {
            return Err(SelfUiGrantError::HashMismatch);
        }
        let window_id = offer.window.window_id;
        if state
            .leases
            .iter()
            .any(|l| l.window_id == window_id && l.is_live(now))
        {
            return Err(SelfUiGrantError::AlreadyLeased);
        }
        state.leases.retain(|l| l.window_id != window_id);
        if state.leases.len() >= MAX_KEPT {
            state.leases.retain(|l| l.is_live(now));
        }
        if state.leases.len() >= MAX_KEPT {
            return Err(SelfUiGrantError::TooMany);
        }
        let lasts_ms = i64::try_from(offer.lasts.as_millis()).unwrap_or(0);
        let lease = SelfUiLease {
            lease_id: format!("suil_{}", uuid::Uuid::new_v4().simple()),
            offer_hash,
            window_id,
            expires_at_ms: now.wall_ms.saturating_add(lasts_ms),
            revoked: false,
            offer,
            granted: now,
        };
        state.leases.push(lease.clone());
        Ok(lease)
    }

    /// Ends one lease at once. False when no such lease was running.
    pub fn revoke(&self, lease_id: &str) -> bool {
        let mut state = self.state();
        let lease = state
            .leases
            .iter_mut()
            .find(|lease| lease.lease_id == lease_id && !lease.revoked);
        lease.map(|lease| lease.revoked = true).is_some()
    }

    /// Ends the thread's leases and drops its waiting offers.
    pub fn revoke_thread(&self, thread: &ThreadId) {
        let mut state = self.state();
        state.revocations = state.revocations.wrapping_add(1);
        state.offers.retain(|(offer, _)| &offer.thread != thread);
        for lease in &mut state.leases {
            lease.revoked |= &lease.offer.thread == thread;
        }
    }

    /// Ends every lease and drops every waiting offer.
    pub fn revoke_all(&self) {
        let mut state = self.state();
        state.revocations = state.revocations.wrapping_add(1);
        state.offers.clear();
        for lease in &mut state.leases {
            lease.revoked = true;
        }
    }

    /// Judges a call the engine refused. None when leases are off or the window is not GOAT's.
    ///
    /// Ok means the lease covers the call. It does not lift the engine's refusal (module text).
    pub fn judge(
        &self,
        call: &SelfUiCall<'_>,
        now: SelfUiNow,
    ) -> Option<Result<(), SelfUiRefusal>> {
        let source = self.state().source.clone()?;
        let surface = match source.read(call.window_id) {
            SelfUiReading::NotGoat => return None,
            SelfUiReading::Unreadable => None,
            SelfUiReading::Surface(surface) => Some(surface),
        };
        let lease = {
            let state = self.state();
            // Turned off while the source was asked.
            state.source.as_ref()?;
            state
                .leases
                .iter()
                .find(|l| l.window_id == call.window_id && &l.offer.thread == call.thread)
                .cloned()
        };
        let verdict = judge(lease.as_ref(), surface.as_ref(), call, now);
        let offered_route = lease
            .as_ref()
            .zip(surface.as_ref())
            .and_then(|(l, s)| match classify(&s.route) {
                SurfaceId::Plain(route) if l.offer.routes.contains(&route) => Some(route),
                _ => None,
            });
        self.telemetry.record(&SelfUiFallbackTelemetry {
            event: SELF_UI_MISSING_CONTROL_EVENT,
            thread_id: call.thread.as_str().to_owned(),
            lease_id: lease.map(|lease| lease.lease_id),
            window_id: call.window_id,
            method: call.method.wire_name(),
            offered_route,
            outcome: verdict.map_or_else(SelfUiRefusal::as_str, |()| "in_scope"),
            zone: match verdict {
                Err(SelfUiRefusal::HardExcluded(excluded)) => Some(excluded.zone),
                _ => None,
            },
            at_ms: now.wall_ms,
        });
        Some(verdict)
    }
}

/// The lease comes first: a caller without one learns nothing about what the window shows.
fn judge(
    lease: Option<&SelfUiLease>,
    surface: Option<&SelfUiSurface>,
    call: &SelfUiCall<'_>,
    now: SelfUiNow,
) -> Result<(), SelfUiRefusal> {
    let lease = lease.ok_or(SelfUiRefusal::LeaseMissing)?;
    if lease.revoked {
        return Err(SelfUiRefusal::LeaseRevoked);
    }
    if lease.is_over(now) {
        return Err(SelfUiRefusal::LeaseExpired);
    }
    if lease.offer_hash != lease.offer.hash() {
        return Err(SelfUiRefusal::OfferMismatch);
    }
    if let Some(zone) = call_zone(call.method, call.args) {
        return Err(SelfUiHardExcluded { zone }.into());
    }
    let surface = surface.ok_or(SelfUiRefusal::SurfaceUnreadable)?;
    match &surface.role {
        SelfUiWindowRole::Primary => return Err(SelfUiRefusal::PrimaryWindow),
        SelfUiWindowRole::LeaseIsolated { offer_id } if *offer_id != lease.offer.offer_id => {
            return Err(SelfUiRefusal::OfferMismatch);
        }
        SelfUiWindowRole::LeaseIsolated { .. } => {}
    }
    if surface.window != lease.offer.window {
        return Err(SelfUiRefusal::OfferMismatch);
    }
    let route = classify(&surface.route);
    let frames: Vec<SurfaceId> = surface.frames.iter().map(|id| classify(id)).collect();
    // A zone anywhere in the window refuses the call, whatever else the window shows.
    for id in std::iter::once(&route).chain(&frames) {
        if let SurfaceId::Hard(zone) = id {
            return Err(SelfUiHardExcluded { zone: *zone }.into());
        }
    }
    let named = |id: &SurfaceId, offered: &BTreeSet<String>| match id {
        SurfaceId::Plain(id) if offered.contains(id) => Ok(()),
        SurfaceId::Plain(_) => Err(SelfUiRefusal::NotOffered),
        SurfaceId::Hard(_) | SurfaceId::Unreadable => Err(SelfUiRefusal::SurfaceUnreadable),
    };
    named(&route, &lease.offer.routes)?;
    frames
        .iter()
        .try_for_each(|id| named(id, &lease.offer.frames))
}

fn made_for(surface: &SelfUiSurface, offer: &str) -> Result<(), SelfUiGrantError> {
    match &surface.role {
        SelfUiWindowRole::Primary => Err(SelfUiGrantError::PrimaryWindow),
        SelfUiWindowRole::LeaseIsolated { offer_id } if offer_id != offer => {
            Err(SelfUiGrantError::OtherWindow)
        }
        SelfUiWindowRole::LeaseIsolated { .. } => Ok(()),
    }
}

/// The ids of an offer in their comparable form. A person cannot be asked to accept a hard zone.
fn scope(ids: &[&str]) -> Result<BTreeSet<String>, SelfUiGrantError> {
    ids.iter()
        .map(|id| match classify(id) {
            SurfaceId::Hard(zone) => Err(SelfUiHardExcluded { zone }.into()),
            SurfaceId::Unreadable => Err(SelfUiGrantError::UnreadableScope),
            SurfaceId::Plain(id) => Ok(id),
        })
        .collect()
}
