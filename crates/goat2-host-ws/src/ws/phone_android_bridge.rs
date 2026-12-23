//! The Android companion bridge on the paired-phone router: a paired phone's companion app opens
//! `/android-bridge/v1` over Pen 2. Pen proved the phone's key and [Phones] lists it; the bridge's own
//! pairing proof is checked on top, and is bound to this pairing of this phone.

use super::*;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use goat2_host_device::{ANDROID_BRIDGE_PATH, AndroidBridgePeer, DeviceService};

#[derive(Clone)]
struct BridgeApp {
    auth: PhoneAuth,
    devices: Arc<DeviceService>,
}

pub(super) fn router(auth: PhoneAuth, devices: Option<Arc<DeviceService>>) -> Router {
    let Some(devices) = devices else {
        return Router::new();
    };
    Router::new()
        .route(ANDROID_BRIDGE_PATH, axum::routing::get(upgrade_bridge))
        .with_state(BridgeApp { auth, devices })
}

async fn upgrade_bridge(
    State(app): State<BridgeApp>,
    ConnectInfo(PhoneAddr(delivery)): ConnectInfo<PhoneAddr>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    // Only a phone a person paired here: no temporary web session, no same-account browser.
    let PhoneDeliveryClient::Client(client) = delivery.as_ref() else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let phones = app.auth.phones.clone();
    let listed = !client.account_verified && phones.lists(&client.id, &client.noise_pub);
    let (true, Some(paired_at)) = (listed, phones.paired_at(&client.id, &client.noise_pub)) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let peer = AndroidBridgePeer::Phone {
        id: client.id.clone(),
        noise_pub: client.noise_pub.clone(),
        paired_at,
    };
    let gate = app.auth.gate.clone();
    let client = Arc::new(client.clone());
    let cancelled = async move {
        let (mut cancel, watcher) = spawn_phone_cancel_watcher(phones, &gate, client);
        let _watcher = AbortOnDrop(watcher);
        let _ = cancel.wait_for(|ended| *ended).await;
    };
    goat2_host_device::accept_android_bridge(&app.devices, &headers, ws, &peer, cancelled)
}

#[cfg(test)]
#[path = "phone_android_bridge_tests.rs"]
mod tests;
