//! Phones that connect to this host themselves (the Android companion app) instead of being found
//! by the `agent-iphone` sidecar.

use std::sync::Arc;

use async_trait::async_trait;

use crate::protocol::{DeviceDescriptor, PhoneDriver};

/// How a companion phone's device id starts. The host makes these ids.
pub const COMPANION_ID_PREFIX: &str = "bridge-";

/// Whether `device_id` is a companion phone's, connected or not. adb serials, device UDIDs and
/// simulator ids never look like it, so such an id is never handed to adb or the sidecar.
pub fn is_companion_id(device_id: &str) -> bool {
    device_id
        .strip_prefix(COMPANION_ID_PREFIX)
        .is_some_and(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Where the host puts a companion phone's driver while the phone is connected. The phone's session
/// (control lease, pause, emergency stop, taint, open wait-auth handoff) outlives the connection, so
/// dropping the link and dialing again never clears a safety state.
#[async_trait]
pub trait CompanionDriverRegistrar: Send + Sync {
    /// The phone connected, or connected again.
    async fn register_companion(&self, descriptor: DeviceDescriptor, driver: Arc<dyn PhoneDriver>);

    /// The phone's connection ended: its control lease ends and it leaves the device list.
    async fn unregister_companion(&self, device_id: &str);
}
