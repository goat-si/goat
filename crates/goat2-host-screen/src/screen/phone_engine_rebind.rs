//! Binding a phone by id while its USB connection flickers.
//!
//! A physical Android phone that re-enumerates is missing from adb, or listed there as `offline`, for one to three
//! seconds. The sidecar reads adb again for every listing and addresses a phone by its serial, so listing again is a
//! clean new connection: nothing here holds an adb transport id. A bind waits a short, bounded time for a phone the
//! host knows or adb still names. An id nobody knows is refused at once.

use std::time::Duration;

use goat2_phone::Platform;
use tokio::time::Instant;

use super::*;

/// Pauses between two listings.
const REBIND_STEPS: [Duration; 5] = [
    Duration::from_millis(200),
    Duration::from_millis(300),
    Duration::from_millis(500),
    Duration::from_millis(800),
    Duration::from_millis(1_000),
];

/// The whole wait, listings included.
const REBIND_BUDGET: Duration = Duration::from_secs(3);

/// Kept back from the budget for the last listing, so slow listings shorten the last pause and never skip that look.
const LAST_LOOK: Duration = Duration::from_millis(400);

/// How long a bind waits for the host to list a returned phone again.
const RELIST_BUDGET: Duration = Duration::from_secs(2);

/// Cell time kept back so the refusal still reaches the agent before the cell ends.
const REBIND_CELL_MARGIN: Duration = Duration::from_millis(500);

const OFFLINE: &str =
    "adb lists this phone as offline: its USB or Wi-Fi debugging connection is not ready.";
const OFFLINE_NEXT_STEP: &str =
    "Ask the person to unlock the phone and reconnect its cable, then retry screen.phone().";

fn cell_end(ctx: &PhoneCallCtx) -> Instant {
    ctx.deadline
        .checked_sub(REBIND_CELL_MARGIN)
        .unwrap_or(ctx.deadline)
}

/// What one listing says about the requested phone.
enum Sighting {
    Bindable(String, Vec<DeviceDescriptor>),
    /// adb is still connecting it.
    Offline,
    /// The phone has not allowed USB debugging for this computer.
    Unauthorized,
    /// Not listed; `complete` when every platform answered.
    Missing {
        complete: bool,
    },
}

/// The adb state the sidecar appends to the transport of a phone that is not ready
/// (`adb_smart_socket_usb:offline`).
fn adb_state(device: &DeviceDescriptor) -> Option<&str> {
    if device.platform != Platform::PhysicalAndroid || !device.transport.starts_with("adb_") {
        return None;
    }
    device.transport.split_once(':').map(|(_, state)| state)
}

/// Whether adb finished connecting the phone, so it can be bound.
pub(super) fn is_ready(device: &DeviceDescriptor) -> bool {
    !matches!(
        adb_state(device),
        Some("offline" | "connecting" | "authorizing" | "unauthorized")
    )
}

/// Whether the phone has not allowed USB debugging for this computer.
pub(super) fn is_unauthorized(device: &DeviceDescriptor) -> bool {
    adb_state(device) == Some("unauthorized")
}

fn sight(devices: Vec<DeviceDescriptor>, names: &[&str], complete: bool) -> Sighting {
    let Some(found) = names
        .iter()
        .find_map(|name| find_device_match(&devices, name))
    else {
        return Sighting::Missing { complete };
    };
    match adb_state(found) {
        Some("offline" | "connecting" | "authorizing") => Sighting::Offline,
        Some("unauthorized") => Sighting::Unauthorized,
        _ => Sighting::Bindable(found.device_id.clone(), devices),
    }
}

impl Goat2PhoneEngine {
    /// The device id and listing to bind for the phone `requested` by id or alias.
    pub(super) async fn find_requested_phone(
        &self,
        ctx: &PhoneCallCtx,
        requested: &str,
    ) -> Result<(String, Vec<DeviceDescriptor>), PhoneError> {
        // A companion phone connects to this host itself: it is here or it is not, and neither the
        // sidecar nor adb is asked or waited for.
        if goat2_phone::is_companion_id(requested) {
            return match self.adapter.companion_device(requested).await {
                Some(companion) => Ok((companion.device_id.clone(), vec![companion])),
                None => Err(self.unplugged_device_refusal(ctx, &[requested], true).await),
            };
        }
        let alias = self.access_policy().resolve_device_alias(requested).await;
        let mut names = vec![requested];
        names.extend(alias.as_deref().filter(|a| *a != requested));

        let listed = self
            .adapter
            .try_list_devices()
            .await
            .map_err(|err| map_bind_adapter_error(&err))?;
        let mut seen = sight(listed, &names, true);
        if matches!(seen, Sighting::Missing { .. }) {
            seen = self.discover_requested(&names).await?;
        }
        let may_come_back = match &seen {
            Sighting::Bindable(..) => false,
            Sighting::Offline => true,
            Sighting::Unauthorized | Sighting::Missing { .. } => self.expects_phone(&names).await,
        };
        if may_come_back {
            seen = Box::pin(self.await_requested_phone(ctx, &names, seen)).await?;
        }
        match seen {
            Sighting::Bindable(id, devices) => Ok((id, devices)),
            Sighting::Unauthorized => Err(refusal("device_unauthorized")),
            Sighting::Offline => Err(
                PhoneError::new("device_not_found", OFFLINE, Effect::NotSent)
                    .with_next_step(OFFLINE_NEXT_STEP)
                    .with_raw_code(SafeRefusalCode::parse_or_unknown("device_not_found")),
            ),
            Sighting::Missing { complete } => {
                Err(self.unplugged_device_refusal(ctx, &names, complete).await)
            }
        }
    }

    async fn discover_requested(&self, names: &[&str]) -> Result<Sighting, PhoneError> {
        let report = self.adapter.discover_devices().await;
        if report.devices.is_empty()
            && let Some(first_err) = report.errors.first()
        {
            return Err(map_discovery_error(&first_err.error));
        }
        Ok(sight(report.devices, names, report.errors.is_empty()))
    }

    /// Has the host list a phone again that is back at the sidecar, so its bind is not read-only.
    pub(super) async fn relist_bound_phone(&self, ctx: &PhoneCallCtx, device: &DeviceDescriptor) {
        if device.platform != Platform::PhysicalAndroid
            || goat2_phone::is_companion_id(&device.device_id)
        {
            return;
        }
        let policy = self.access_policy();
        let listed = policy.ensure_android_phone_listed(&device.device_id);
        let end = (Instant::now() + RELIST_BUDGET).min(cell_end(ctx));
        let _ = tokio::time::timeout_at(end, listed).await;
    }

    async fn expects_phone(&self, names: &[&str]) -> bool {
        let policy = self.access_policy();
        for name in names {
            let serial = strip_android_transport_prefix(name).unwrap_or(name);
            if policy.expects_android_phone(serial).await {
                return true;
            }
        }
        false
    }

    /// Lists again until the phone can be bound or the wait is over, and returns what the last answer said. Dropping
    /// the call (a cancelled cell) ends the wait: it only reads.
    async fn await_requested_phone(
        &self,
        ctx: &PhoneCallCtx,
        names: &[&str],
        first: Sighting,
    ) -> Result<Sighting, PhoneError> {
        let now = Instant::now();
        let end = (now + REBIND_BUDGET).min(cell_end(ctx));
        let last_look = end.checked_sub(LAST_LOOK).unwrap_or(now);
        let mut last = Ok(first);
        for step in REBIND_STEPS {
            let now = Instant::now();
            if now >= last_look {
                break;
            }
            tokio::time::sleep_until((now + step).min(last_look)).await;
            let Ok(seen) = tokio::time::timeout_at(end, self.discover_requested(names)).await
            else {
                // The newest look never answered, so nothing proves the phone is gone: keep its lease.
                if let Ok(Sighting::Missing { complete }) = &mut last {
                    *complete = false;
                }
                break;
            };
            // A person may have stopped phone use meanwhile.
            self.require_readiness(&ctx.thread).await?;
            if matches!(seen, Ok(Sighting::Bindable(..))) {
                return seen;
            }
            last = seen;
        }
        last
    }
}
