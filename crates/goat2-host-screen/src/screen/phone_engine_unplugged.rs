//! A phone that was unplugged while this thread held its control lease (#6350).
//!
//! `screen.phone(id)` on a phone that is no longer connected refuses `device_not_found`, so the
//! agent never gets a binding to call `phone.releaseControl()` on and the daemon keeps the lease.
//! The bind refusal now releases a lease this thread still holds on that id (the daemon checks
//! owner and epoch, so another thread's lease is never touched) and points the agent at
//! `device.close`, which drops the phone from the open devices.

use super::*;

const UNPLUGGED_RELEASED: &str =
    "Requested phone device is not connected; this thread's control of it was released.";
const UNPLUGGED: &str = "Requested phone device is not connected.";
const UNPLUGGED_NEXT_STEP: &str = "If the phone was unplugged, call device.close({ deviceId, shutdown: false }) to drop it from the open devices; reconnect it and open it again to continue.";

impl Goat2PhoneEngine {
    /// The `device_not_found` refusal for binding `candidates` (the requested id, then its alias),
    /// after releasing a control lease this thread still holds on one of them. The release runs
    /// only when `discovery_complete` (every platform answered), so a failed refresh never
    /// releases a phone that may still be connected.
    pub(super) async fn unplugged_device_refusal(
        &self,
        ctx: &PhoneCallCtx,
        candidates: &[&str],
        discovery_complete: bool,
    ) -> PhoneError {
        let owner = format!("screen-cell:{}", ctx.thread.as_str());
        let mut released = false;
        for device_id in candidates.iter().filter(|_| discovery_complete) {
            let Some(lock) = self.adapter.lock_state(device_id).await else {
                continue;
            };
            if lock.owner.as_deref() != Some(owner.as_str()) || lock.control_epoch == 0 {
                continue;
            }
            match self
                .adapter
                .release_control(device_id, Some(&owner), Some(lock.control_epoch))
                .await
            {
                Ok(_) => released = true,
                Err(err) => tracing::warn!(
                    target: "goat2_host_screen::screen::phone_port::engine",
                    code = err.error_code(),
                    "could not release the control lease of an unplugged phone"
                ),
            }
        }
        let message = if released {
            UNPLUGGED_RELEASED
        } else {
            UNPLUGGED
        };
        PhoneError::new("device_not_found", message, Effect::NotSent)
            .with_next_step(UNPLUGGED_NEXT_STEP)
            .with_raw_code(SafeRefusalCode::parse_or_unknown("device_not_found"))
    }
}
