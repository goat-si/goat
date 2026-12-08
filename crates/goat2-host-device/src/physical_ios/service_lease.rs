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

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use goat2_phone::{ControlLockDenied, Goat2PhoneAdapter};

use super::PhysicalLiveTouchEvent;

/// Daemon lease owner for the person's input from the GOAT window.
pub(super) const SERVICE_OWNER: &str = "physical-ios-service";
/// Quiet time after the person's last finished input before the service lease is released.
pub(super) const SERVICE_LEASE_IDLE: Duration = Duration::from_secs(2);
/// A contact with no event for this long counts as lifted, so a lost touch end cannot keep the
/// lease forever.
const STALE_CONTACT: Duration = Duration::from_secs(10);

/// Fences and service lease bookkeeping per daemon device id.
pub(super) type Fences = Arc<StdMutex<HashMap<String, EpochFence>>>;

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
}

/// What a pending idle release does when its delay elapses.
#[derive(Debug, PartialEq, Eq)]
enum IdleRelease {
    /// A newer input finished, or the lease is gone: nothing to do.
    Superseded,
    /// Input in flight or a finger down: check again later.
    Wait,
    /// Release the daemon lease at this epoch (the cache is already cleared).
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
        let recent = self
            .last_input
            .is_some_and(|at| now.saturating_duration_since(at) < STALE_CONTACT);
        if recent && (self.in_flight > 0 || !self.contacts.is_empty()) {
            return IdleRelease::Wait;
        }
        self.contacts.clear();
        self.granted_service_epoch = None;
        IdleRelease::Release(self.adapter_epoch)
    }
}

fn with_fence<R>(fences: &Fences, dev_id: &str, f: impl FnOnce(&mut EpochFence) -> R) -> R {
    let mut map = fences.lock().unwrap_or_else(|p| p.into_inner());
    f(map.entry(dev_id.to_owned()).or_default())
}

/// HID was released for `dev_id`: no contact of the person can still be down.
pub(super) fn clear_contacts(fences: &Fences, dev_id: &str) {
    with_fence(fences, dev_id, |f| f.contacts.clear());
}

/// Records a revocation at service `epoch`: the cached lease is no longer trusted.
pub(super) fn revoke(fences: &Fences, dev_id: &str, epoch: u64) {
    with_fence(fences, dev_id, |f| {
        f.revoked_service_epoch = f.revoked_service_epoch.max(epoch);
        f.granted_service_epoch = None;
    });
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

    /// Records the lease the service was just granted. `false` when a revocation newer than
    /// `service_epoch` landed meanwhile; the caller then releases that lease.
    pub(super) fn record_grant(&self, service_epoch: u64, lease_epoch: u64) -> bool {
        with_fence(&self.fences, &self.dev_id, |f| {
            if service_epoch < f.revoked_service_epoch {
                return false;
            }
            f.granted_service_epoch = Some(service_epoch);
            f.adapter_epoch = lease_epoch;
            true
        })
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
                    IdleRelease::Release(epoch) => {
                        release_service_lease(&adapter, &dev_id, epoch).await;
                        return;
                    }
                }
            }
        });
    }
}

/// Releases the service's lease at `epoch` only if the daemon still has it there. A lease that
/// moved on (another owner, a newer epoch, pause) is not the service's to release.
pub(super) async fn release_service_lease(adapter: &Goat2PhoneAdapter, dev_id: &str, epoch: u64) {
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
        ) => {}
        Err(err) => {
            // The lease may still stand; the person's next input re-grants and releases it.
            tracing::warn!(
                code = err.error_code(),
                "physical iOS service lease release failed"
            );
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
}
