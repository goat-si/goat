//! Phones that connect to this host themselves (the Android companion app) instead of being found
//! by the `agent-iphone` sidecar.

use std::sync::Arc;

use async_trait::async_trait;

use crate::protocol::{DeviceDescriptor, PhoneDriver};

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
