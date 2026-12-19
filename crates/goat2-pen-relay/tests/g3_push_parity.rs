//! Gate G3 end-to-end push notification test through the wired Rust relay (`PUT /v1/push/devices/<id>`,
//! `POST /v1/push/notify`, `DELETE /v1/push/devices/<id>`).
#![cfg(unix)]

mod g3_support;
mod p3a_support;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use futures_util::future::BoxFuture;
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_relay::extensions::push::http::{
    PushNotifyRequest, push_register_message, push_unregister_message,
};
use goat2_pen_relay::extensions::push::service::{PushConfig, PushNotifyResult, PushService};
use goat2_pen_relay::extensions::push::{
    PushMessage, PushOutcome, PushProvider, PushProviderError, PushTarget,
};
use goat2_pen_relay::policy::verifier::EntitlementVerifier;
use goat2_pen_relay::{Config, Relay, Wiring};
use tokio::sync::mpsc;

use g3_support::{http_req, make_ent};
use p3a_support::within;

#[tokio::test]
async fn g3_push_notifications_end_to_end_through_wired_relay() {
    struct Recorder(mpsc::UnboundedSender<(PushTarget, PushMessage)>);
    impl PushProvider for Recorder {
        fn send<'a>(
            &'a self,
            target: &'a PushTarget,
            message: &'a PushMessage,
        ) -> BoxFuture<'a, Result<PushOutcome, PushProviderError>> {
            let _ = self.0.send((target.clone(), message.clone()));
            Box::pin(async { Ok(PushOutcome::Delivered) })
        }
    }

    let seed = [81u8; 32];
    let pk = SigningKey::from_bytes(&seed).verifying_key().to_bytes();
    let verifier = Arc::new(EntitlementVerifier {
        keys: HashMap::from([("k1".to_owned(), pk.to_vec())]),
        ..EntitlementVerifier::default()
    });
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut providers: HashMap<String, Arc<dyn PushProvider>> = HashMap::new();
    providers.insert("ios".into(), Arc::new(Recorder(tx)));
    let push = Arc::new(
        PushService::new(PushConfig {
            providers,
            ..PushConfig::default()
        })
        .unwrap(),
    );

    let mut cfg = Config::default();
    cfg.policy.require_entitlement = true;
    let relay = Relay::new(
        cfg,
        Wiring {
            entitlements: Some(verifier),
            push: Some(Arc::clone(&push)),
            ..Wiring::default()
        },
    )
    .unwrap();
    let served = p3a_support::serve_with(relay, false, None).await;
    let addr = served.target.addr();

    // Register a phone device via PUT /v1/push/devices/dev-1.
    let phone = PenIdentity::from_seeds([82u8; 32], [85u8; 32]).unwrap();
    let phone_tok = make_ent(
        &seed,
        "acct-p",
        "",
        "j-phone",
        &["client", "push:register"],
        false,
        600,
    );
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let apns_tok = "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4";
    let reg_msg = push_register_message("dev-1", "acct-p", "ios", apns_tok, "production", ts);
    let reg_sig = encode_b64url(&phone.sign_ed25519(&reg_msg).unwrap());
    let reg_body = format!(
        r#"{{"deviceId":"dev-1","accountId":"acct-p","platform":"ios","pushToken":"{apns_tok}","environment":"production","signPub":"{}","noisePub":"{}","ts":{ts},"proof":"{reg_sig}"}}"#,
        phone.sign_pub_b64(),
        phone.noise_pub_b64(),
    );
    let (st, _, resp) = http_req(
        &addr,
        "PUT",
        "/v1/push/devices/dev-1",
        &[
            ("Authorization", &format!("Bearer {phone_tok}")),
            ("Content-Type", "application/json"),
        ],
        reg_body.as_bytes(),
    )
    .await;
    assert_eq!(st, 200, "register failed: {resp}");

    // Ring the doorbell via POST /v1/push/notify signed by a host with matching nodeId entitlement.
    let host = PenIdentity::from_seeds([83u8; 32], [84u8; 32]).unwrap();
    let host_tok = make_ent(
        &seed,
        "acct-p",
        &host.node_id(),
        "j-host",
        &["uplink", "push:notify"],
        false,
        600,
    );
    let notify_ts = ts + 1;
    let mut notify_req = PushNotifyRequest {
        account_id: "acct-p".into(),
        event_id: "evt-1".into(),
        kind: "needs_you".into(),
        ts_ms: notify_ts,
        pub_key: host.sign_pub_b64(),
        ..PushNotifyRequest::default()
    };
    notify_req.signature = encode_b64url(&host.sign_ed25519(&notify_req.signed_message()).unwrap());
    let (st, _, resp) = http_req(
        &addr,
        "POST",
        "/v1/push/notify",
        &[
            ("Authorization", &format!("Bearer {host_tok}")),
            ("Content-Type", "application/json"),
        ],
        &notify_req.to_json(),
    )
    .await;
    assert_eq!(st, 202, "notify failed: {resp}");
    assert_eq!(
        PushNotifyResult::from_json(resp.as_bytes())
            .unwrap()
            .accepted,
        1
    );
    let (target, msg) = within("push delivered", rx.recv()).await.unwrap();
    assert_eq!(target.token, apns_tok);
    assert_eq!(msg.event_id, "evt-1");

    // Unregister via DELETE /v1/push/devices/dev-1.
    let unreg_ts = notify_ts + 1;
    let unreg_msg = push_unregister_message("dev-1", "acct-p", unreg_ts);
    let unreg_sig = encode_b64url(&phone.sign_ed25519(&unreg_msg).unwrap());
    let (st, _, resp) = http_req(
        &addr,
        "DELETE",
        "/v1/push/devices/dev-1",
        &[
            ("Authorization", &format!("Bearer {phone_tok}")),
            ("X-Pen-Account-Id", "acct-p"),
            ("X-Pen-Sign-Pub", &phone.sign_pub_b64()),
            ("X-Pen-Timestamp", &unreg_ts.to_string()),
            ("X-Pen-Signature", &unreg_sig),
        ],
        b"",
    )
    .await;
    assert_eq!(st, 204, "unregister failed: {resp}");
    let _ = push.close().await;
}
