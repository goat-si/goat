//! The host's own control lease for the person's sidebar and picture-in-picture input on a
//! physical iPhone.
//!
//! The person's input takes the daemon lease with a preempting `grant` (the person goes before
//! an agent). The daemon gives that lease no expiry, and the agent's `phone.claimControl()` is a
//! non-preempting `claim`, so a lease the service kept would refuse every agent claim
//! (`control_lock_denied`) until pause or control-mode off. The service therefore releases its
//! lease once the person's input has been quiet for [`SERVICE_LEASE_IDLE`] with no input in
//! flight and no finger down. The release names the service owner and the lease epoch, so the
//! daemon refuses it when anyone else holds the device by then. A release right after every
//! event would also free the device, but the daemon detaches virtual HID on each release, which
//! a typing person would pay on every key.
//!
//! The lease stays recorded as owed until the daemon answers for it (released, or gone or moved
//! on). A release the daemon did not answer is retried after each of [`RELEASE_RETRY_DELAYS`];
//! after the last one retries continue at a slower cadence. Revocation
//! (pause, control-mode off) drops the owed lease and shutdown ([`close`]) ends every retry.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use goat2_phone::{ControlLockDenied, ControlLockState, Goat2PhoneAdapter};
use tokio::sync::watch;

use super::PhysicalLiveTouchEvent;

/// Daemon lease owner for the person's input from the GOAT window.
pub(super) const SERVICE_OWNER: &str = "physical-ios-service";
/// Quiet time after the person's last finished input before the service lease is released.
pub(super) const SERVICE_LEASE_IDLE: Duration = Duration::from_secs(2);
/// A finger with no event for this long counts as lifted, so a lost touch end cannot keep the
/// lease forever. An input still in flight is never stale: it keeps its lease however long it
/// runs.
const STALE_CONTACT: Duration = Duration::from_secs(10);
/// Waits before retrying a release the daemon did not answer (one try, then one per delay).
pub(super) const RELEASE_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
];

/// Continue reconciling without a viewer once the fast retries have been exhausted.
#[cfg(not(test))]
const RELEASE_SLOW_DELAY: Duration = Duration::from_secs(15);
#[cfg(test)]
const RELEASE_SLOW_DELAY: Duration = Duration::from_secs(1);

/// Service lease bookkeeping for every daemon device id, shared by the backend and the release
/// tasks it starts.
pub(super) type Fences = Arc<LeaseBook>;

pub(super) struct LeaseBook {
    devices: StdMutex<HashMap<String, EpochFence>>,
    /// Set once on shutdown: release tasks stop and no new one starts.
    closed: watch::Sender<bool>,
}

impl Default for LeaseBook {
    fn default() -> Self {
        Self {
            devices: StdMutex::default(),
            closed: watch::Sender::new(false),
        }
    }
}

impl LeaseBook {
    fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }
}

/// Per-device fencing and lease bookkeeping for the service's own control lease.
#[derive(Debug, Clone, Default)]
pub(super) struct EpochFence {
    pub(super) revoked_service_epoch: u64,
    pub(super) granted_service_epoch: Option<u64>,
    pub(super) adapter_epoch: u64,
    /// Bumped when a person input finishes; a pending release whose ticket moved on is
    /// superseded.
    ticket: u64,
    in_flight: usize,
    last_input: Option<Instant>,
    contacts: HashSet<u8>,
    /// Adapter epoch of a lease the service handed back whose release the daemon has not
    /// answered yet.
    owed_release: Option<u64>,
    /// A task is releasing `owed_release` (at most one per device).
    releasing: bool,
}

/// What a pending idle release does when its delay elapses.
#[derive(Debug, PartialEq, Eq)]
enum IdleRelease {
    /// A newer input finished, the lease is gone, or a running release task takes it over:
    /// nothing to do.
    Superseded,
    /// Input in flight or a finger down: check again later.
    Wait,
    /// The lease at this epoch is now owed a release and this task releases it (the cache is
    /// already cleared).
    Release(u64),
}

impl EpochFence {
    fn finish_input(&mut self, now: Instant) -> Option<u64> {
        self.in_flight = self.in_flight.saturating_sub(1);
        self.ticket = self.ticket.wrapping_add(1);
        self.last_input = Some(now);
        self.granted_service_epoch.is_some().then_some(self.ticket)
    }

    /// Clearing the cache here, under the lock that starting an input and the cached fast path
    /// take, makes an input that starts afterwards grant a fresh lease instead of reusing the
    /// one being released.
    fn idle_release(&mut self, ticket: u64, now: Instant) -> IdleRelease {
        if self.ticket != ticket || self.granted_service_epoch.is_none() {
            return IdleRelease::Superseded;
        }
        if self.in_flight > 0 {
            return IdleRelease::Wait;
        }
        let recent = self
            .last_input
            .is_some_and(|at| now.saturating_duration_since(at) < STALE_CONTACT);
        if recent && !self.contacts.is_empty() {
            return IdleRelease::Wait;
        }
        self.contacts.clear();
        self.granted_service_epoch = None;
        let epoch = self.adapter_epoch;
        if self.owe(epoch) {
            IdleRelease::Release(epoch)
        } else {
            IdleRelease::Superseded
        }
    }

    /// Records the lease at `epoch` as owed a release. `true` when no release task runs for
    /// this device yet and the caller must run one.
    fn owe(&mut self, epoch: u64) -> bool {
        self.owed_release = Some(epoch);
        !std::mem::replace(&mut self.releasing, true)
    }

    /// The lease the release task should release next, or `None` (and the task ends) when
    /// nothing is owed any more or the service is shutting down.
    fn next_release(&mut self, closed: bool) -> Option<u64> {
        let next = self.owed_release.filter(|_| !closed);
        if next.is_none() {
            self.releasing = false;
        }
        next
    }

    /// The daemon answered for the lease at `epoch`.
    fn release_settled(&mut self, epoch: u64) {
        if self.owed_release == Some(epoch) {
            self.owed_release = None;
        }
    }

    /// Compares an owed lease with the daemon's control status. A lease the daemon no longer
    /// reports as the service's at that epoch is not the service's to release and is dropped
    /// (`None`); for one it still reports, `Some(start)` tells whether the caller must start
    /// the release task.
    fn reconcile(&mut self, lock: &ControlLockState, closed: bool) -> Option<bool> {
        let epoch = self.owed_release?;
        let still_ours = lock.allow_control
            && !lock.paused
            && lock.owner.as_deref() == Some(SERVICE_OWNER)
            && lock.control_epoch == epoch;
        if !still_ours {
            self.owed_release = None;
            return None;
        }
        if self.releasing || closed {
            return Some(false);
        }
        self.releasing = true;
        Some(true)
    }
}

fn with_fence<R>(fences: &Fences, dev_id: &str, f: impl FnOnce(&mut EpochFence) -> R) -> R {
    let mut map = fences.devices.lock().unwrap_or_else(|p| p.into_inner());
    f(map.entry(dev_id.to_owned()).or_default())
}

/// HID was released for `dev_id`: no contact of the person can still be down.
pub(super) fn clear_contacts(fences: &Fences, dev_id: &str) {
    with_fence(fences, dev_id, |f| f.contacts.clear());
}

/// Records a revocation at service `epoch`: the cached lease is no longer trusted, and the
/// revocation itself drops any lease still owed a release, so its retries stop.
pub(super) fn revoke(fences: &Fences, dev_id: &str, epoch: u64) {
    with_fence(fences, dev_id, |f| {
        f.revoked_service_epoch = f.revoked_service_epoch.max(epoch);
        f.granted_service_epoch = None;
        f.owed_release = None;
    });
}

/// Shutdown: every release task stops at its next step and none starts any more.
pub(super) fn close(fences: &Fences) {
    fences.closed.send_replace(true);
}

/// A control status read for `dev_id` (`lock`, from the daemon): releases an owed lease
/// if the daemon still reports it as the service's, or forgets it when the
/// daemon reports another owner, another epoch or no lease. `true` when the lease `lock`
/// reports is one the service is releasing, so nothing new may be tied to its epoch.
pub(super) fn reconcile(
    adapter: &Arc<Goat2PhoneAdapter>,
    fences: &Fences,
    dev_id: &str,
    lock: &ControlLockState,
) -> bool {
    let closed = fences.is_closed();
    match with_fence(fences, dev_id, |f| f.reconcile(lock, closed)) {
        None => false,
        Some(start) => {
            if start {
                spawn_release(adapter.clone(), fences.clone(), dev_id.to_owned());
            }
            true
        }
    }
}

/// Returns `true` when `lock` reports a stale/idle `SERVICE_OWNER` lease that is safe for an
/// agent claim to release via CAS without preempting any active human touch, in-flight input,
/// active finger contact, or paused device.
pub(super) fn can_reclaim_stale_service_lease(
    fences: &Fences,
    dev_id: &str,
    lock: &ControlLockState,
    now: Instant,
) -> bool {
    if !lock.allow_control || lock.paused || lock.owner.as_deref() != Some(SERVICE_OWNER) {
        return false;
    }
    with_fence(fences, dev_id, |f| {
        if f.in_flight > 0 {
            return false;
        }
        let contact_recent = f
            .last_input
            .is_some_and(|at| now.saturating_duration_since(at) < STALE_CONTACT);
        if contact_recent && !f.contacts.is_empty() {
            return false;
        }
        if f.owed_release == Some(lock.control_epoch) || f.granted_service_epoch.is_none() {
            f.contacts.clear();
            return true;
        }
        if f.last_input
            .is_some_and(|at| now.saturating_duration_since(at) >= SERVICE_LEASE_IDLE)
        {
            f.contacts.clear();
            f.granted_service_epoch = None;
            return true;
        }
        false
    })
}

/// One person input on one device, from the moment its device is known until it is dropped
/// (finished, failed or cancelled). Dropping it schedules the idle release.
pub(super) struct ServiceInput {
    adapter: Arc<Goat2PhoneAdapter>,
    fences: Fences,
    dev_id: String,
}

impl ServiceInput {
    pub(super) fn begin(adapter: Arc<Goat2PhoneAdapter>, fences: Fences, dev_id: &str) -> Self {
        with_fence(&fences, dev_id, |f| f.in_flight += 1);
        Self {
            adapter,
            fences,
            dev_id: dev_id.to_owned(),
        }
    }

    /// The fence as it is now.
    pub(super) fn fence(&self) -> EpochFence {
        with_fence(&self.fences, &self.dev_id, |f| f.clone())
    }

    /// Records the lease the service was just granted; the grant moved the daemon lease on, so
    /// an older lease still owed a release is gone. `false` when a revocation newer than
    /// `service_epoch` landed meanwhile: the new lease is then owed a release, which runs in
    /// the background with the usual retries.
    pub(super) fn record_grant(&self, service_epoch: u64, lease_epoch: u64) -> bool {
        let start_release = with_fence(&self.fences, &self.dev_id, |f| {
            if service_epoch < f.revoked_service_epoch {
                return Some(f.owe(lease_epoch));
            }
            f.granted_service_epoch = Some(service_epoch);
            f.adapter_epoch = lease_epoch;
            f.owed_release = None;
            None
        });
        match start_release {
            None => true,
            Some(start) => {
                if start {
                    spawn_release(
                        self.adapter.clone(),
                        self.fences.clone(),
                        self.dev_id.clone(),
                    );
                }
                false
            }
        }
    }

    /// Before a live touch is sent: a begin counts as a finger down (also if it is cancelled).
    pub(super) fn before_touch(&self, event: &PhysicalLiveTouchEvent) {
        if let PhysicalLiveTouchEvent::TouchBegin { contact_id, .. } = event {
            with_fence(&self.fences, &self.dev_id, |f| {
                f.contacts.insert(*contact_id)
            });
        }
    }

    /// After a live touch: an end or cancel lifts the finger, and so does a begin that failed.
    pub(super) fn after_touch(&self, event: &PhysicalLiveTouchEvent, sent: bool) {
        let lifted = match event {
            PhysicalLiveTouchEvent::TouchBegin { .. } => !sent,
            PhysicalLiveTouchEvent::TouchMove { .. } => false,
            PhysicalLiveTouchEvent::TouchEnd { .. }
            | PhysicalLiveTouchEvent::TouchCancel { .. } => true,
        };
        if lifted {
            let contact = event.contact_id();
            with_fence(&self.fences, &self.dev_id, |f| f.contacts.remove(&contact));
        }
    }
}

impl Drop for ServiceInput {
    fn drop(&mut self) {
        let Some(ticket) = with_fence(&self.fences, &self.dev_id, |f| {
            f.finish_input(Instant::now())
        }) else {
            return;
        };
        // Inputs only run inside the runtime; without one (teardown) there is nothing to drive.
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (adapter, fences, dev_id) = (
            self.adapter.clone(),
            self.fences.clone(),
            self.dev_id.clone(),
        );
        runtime.spawn(async move {
            loop {
                tokio::time::sleep(SERVICE_LEASE_IDLE).await;
                match with_fence(&fences, &dev_id, |f| f.idle_release(ticket, Instant::now())) {
                    IdleRelease::Superseded => return,
                    IdleRelease::Wait => {}
                    IdleRelease::Release(_) => {
                        release_owed(&adapter, &fences, &dev_id).await;
                        return;
                    }
                }
            }
        });
    }
}

/// Starts the release task for `dev_id`; the caller has marked it as releasing.
fn spawn_release(adapter: Arc<Goat2PhoneAdapter>, fences: Fences, dev_id: String) {
    match tokio::runtime::Handle::try_current() {
        Ok(runtime) => {
            runtime.spawn(async move { release_owed(&adapter, &fences, &dev_id).await });
        }
        // No runtime (teardown): leave the lease owed, nothing can release it now.
        Err(_) => with_fence(&fences, &dev_id, |f| f.releasing = false),
    }
}

/// Releases whatever lease `dev_id` owes until the daemon answers for it, nothing is owed any
/// more (a revocation or a newer grant), or the service shuts down. The only
/// release task of its device while it runs.
async fn release_owed(adapter: &Goat2PhoneAdapter, fences: &Fences, dev_id: &str) {
    let mut closed = fences.closed.subscribe();
    let mut delays = RELEASE_RETRY_DELAYS.iter();
    loop {
        let shutting_down = fences.is_closed();
        let Some(epoch) = with_fence(fences, dev_id, |f| f.next_release(shutting_down)) else {
            return;
        };
        let settled = tokio::select! {
            result = release_once(adapter, dev_id, epoch) => result,
            _ = closed.wait_for(|closed| *closed) => {
                with_fence(fences, dev_id, |f| f.releasing = false);
                return;
            }
        };
        if settled {
            with_fence(fences, dev_id, |f| f.release_settled(epoch));
            continue;
        }
        let delay = delays.next().copied().unwrap_or(RELEASE_SLOW_DELAY);
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            _ = closed.wait_for(|closed| *closed) => {
                with_fence(fences, dev_id, |f| f.releasing = false);
                return;
            }
        }
    }
}

/// One release of the service's lease at `epoch`, which the daemon refuses unless it still has
/// that lease there. `true` once the daemon answered for the lease: released, or already moved
/// on (another owner, a newer epoch, pause, device gone), which is not the service's to release.
/// `false` when the outcome is unknown and the release is worth retrying.
async fn release_once(adapter: &Goat2PhoneAdapter, dev_id: &str, epoch: u64) -> bool {
    match adapter
        .release_control(dev_id, Some(SERVICE_OWNER), Some(epoch))
        .await
    {
        Ok(_)
        | Err(
            ControlLockDenied::StaleControlEpoch { .. }
            | ControlLockDenied::OwnerMismatch { .. }
            | ControlLockDenied::AlreadyHeld { .. }
            | ControlLockDenied::Paused { .. }
            | ControlLockDenied::DeviceNotFound { .. },
        ) => true,
        Err(err) => {
            tracing::warn!(
                code = err.error_code(),
                "physical iOS service lease release failed"
            );
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn granted() -> EpochFence {
        EpochFence {
            granted_service_epoch: Some(1),
            adapter_epoch: 7,
            ..EpochFence::default()
        }
    }

    #[test]
    fn idle_release_waits_for_input_in_flight_and_fingers_and_yields_to_newer_input() {
        let now = Instant::now();
        let mut f = granted();
        f.in_flight = 2;
        let first = f.finish_input(now).unwrap();
        assert_eq!(
            f.idle_release(first, now),
            IdleRelease::Wait,
            "one still in flight"
        );
        let second = f.finish_input(now).unwrap();
        assert_eq!(f.idle_release(first, now), IdleRelease::Superseded);
        f.contacts.insert(0);
        assert_eq!(
            f.idle_release(second, now),
            IdleRelease::Wait,
            "finger down"
        );
        let later = now + STALE_CONTACT;
        assert_eq!(
            f.idle_release(second, later),
            IdleRelease::Release(7),
            "stale finger"
        );
        assert_eq!(f.granted_service_epoch, None);
        assert_eq!(
            f.idle_release(second, later),
            IdleRelease::Superseded,
            "released once"
        );
    }

    #[test]
    fn no_release_is_scheduled_without_a_lease() {
        let mut f = EpochFence {
            in_flight: 1,
            ..EpochFence::default()
        };
        assert_eq!(f.finish_input(Instant::now()), None);
    }

    /// Red before: the stale-contact timeout also overrode an input still in flight, so a
    /// long-running input (a slow gesture or app launch) lost its lease mid-execution.
    #[test]
    fn a_long_input_in_flight_keeps_the_lease_past_the_stale_contact_timeout() {
        let now = Instant::now();
        let mut f = granted();
        f.in_flight = 2;
        let ticket = f.finish_input(now).unwrap();
        assert_eq!(
            f.idle_release(ticket, now + STALE_CONTACT * 3),
            IdleRelease::Wait,
            "an input in flight is never stale"
        );
        assert_eq!(f.granted_service_epoch, Some(1));
        // A finger silent that long still counts as lifted once nothing is in flight.
        f.contacts.insert(0);
        let last = f.finish_input(now).unwrap();
        assert_eq!(
            f.idle_release(last, now + STALE_CONTACT),
            IdleRelease::Release(7)
        );
    }

    fn status(owner: Option<&str>, epoch: u64) -> ControlLockState {
        ControlLockState {
            device_id: "dev".into(),
            allow_control: owner.is_some(),
            paused: false,
            owner: owner.map(str::to_owned),
            control_epoch: epoch,
            expires_at_ms: None,
        }
    }

    /// The handed-back lease stays owed until the daemon answers for it, one release task runs
    /// per device, and a status read only releases a lease the daemon still reports as the
    /// service's at that epoch.
    #[test]
    fn an_owed_release_is_kept_until_settled_and_reconciled_only_while_still_ours() {
        let now = Instant::now();
        let mut f = granted();
        f.in_flight = 1;
        let ticket = f.finish_input(now).unwrap();
        assert_eq!(f.idle_release(ticket, now), IdleRelease::Release(7));
        assert_eq!((f.owed_release, f.releasing), (Some(7), true));
        assert_eq!(f.next_release(false), Some(7));
        // A status read while the task runs starts no second one.
        assert_eq!(
            f.reconcile(&status(Some(SERVICE_OWNER), 7), false),
            Some(false)
        );
        // The retries ran out: the next read starts one, once.
        f.releasing = false;
        assert_eq!(
            f.reconcile(&status(Some(SERVICE_OWNER), 7), true),
            Some(false)
        );
        assert_eq!(
            f.reconcile(&status(Some(SERVICE_OWNER), 7), false),
            Some(true)
        );
        assert_eq!(
            f.reconcile(&status(Some(SERVICE_OWNER), 7), false),
            Some(false)
        );
        f.release_settled(7);
        assert_eq!(f.next_release(false), None);
        assert!(!f.releasing);

        // Another owner, another epoch, no lease or pause: the owed lease is forgotten.
        let mut paused = status(Some(SERVICE_OWNER), 7);
        paused.paused = true;
        for lock in [
            status(Some("screen-cell:thread-1"), 7),
            status(Some(SERVICE_OWNER), 8),
            status(None, 7),
            paused,
        ] {
            f.owed_release = Some(7);
            assert_eq!(f.reconcile(&lock, false), None, "{lock:?}");
            assert_eq!(f.owed_release, None, "{lock:?}");
            assert!(!f.releasing);
        }

        // Shutdown ends the task.
        f.owed_release = Some(7);
        f.releasing = true;
        assert_eq!(f.next_release(true), None);
        assert!(!f.releasing);
    }

    #[test]
    fn a_revocation_or_a_newer_grant_drops_the_owed_release() {
        let fences = Fences::default();
        with_fence(&fences, "dev", |f| {
            f.owed_release = Some(7);
        });
        revoke(&fences, "dev", 1);
        assert_eq!(with_fence(&fences, "dev", |f| f.owed_release), None);
        with_fence(&fences, "dev", |f| {
            f.owed_release = Some(7);
            f.revoked_service_epoch = 0;
        });
        let input = ServiceInput {
            adapter: Arc::new(Goat2PhoneAdapter::new(
                goat2_phone::Goat2PhoneConfig::default(),
            )),
            fences: fences.clone(),
            dev_id: "dev".into(),
        };
        assert!(input.record_grant(1, 9));
        let fence = input.fence();
        assert_eq!(fence.owed_release, None);
        assert_eq!(fence.granted_service_epoch, Some(1));
        drop(input);
    }
}
