//! P0-03: a curtain transition of one device never invalidates another device's frames, while a
//! global transition, and every transition of the device itself, still does.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::json;

use crate::{
    ActionEffect, CommandReceipt, CommandVerdict, Goat2PhoneAdapter, Goat2PhoneConfig,
    PrivacyCurtainGate,
};

fn gate() -> Arc<PrivacyCurtainGate> {
    Arc::new(PrivacyCurtainGate::new())
}

#[test]
fn transitions_of_device_b_leave_the_snapshot_of_device_a_alone() {
    let gate = gate();
    let healthy = gate.snapshot("device-a");
    gate.set_observation_curtain("device-b", true);
    assert_eq!(gate.snapshot("device-a"), healthy, "B's curtain came up");
    gate.set_observation_curtain("device-b", false);
    assert_eq!(gate.snapshot("device-a"), healthy, "B's curtain went down");
    let hold = gate.acquire_device_hold("device-b");
    assert_eq!(gate.snapshot("device-a"), healthy, "a hold on B began");
    drop(hold);
    assert_eq!(gate.snapshot("device-a"), healthy, "a hold on B ended");
}

#[test]
fn a_device_sees_its_own_raise_and_clear_in_any_letter_case() {
    let gate = gate();
    let before = gate.snapshot("00008140-ABC");
    gate.set_observation_curtain("00008140-abc", true);
    let up = gate.snapshot("00008140-ABC");
    assert!(up.active);
    gate.set_observation_curtain(" 00008140-Abc ", false);
    let after = gate.snapshot("00008140-ABC");
    assert!(!after.active);
    assert_ne!(after, before, "a raise and clear in between must show");
    drop(gate.acquire_device_hold("00008140-aBC"));
    assert_ne!(gate.snapshot("00008140-ABC"), after, "so must a hold");
}

#[test]
fn a_global_raise_and_clear_reaches_every_device() {
    let gate = gate();
    let (a, b) = (gate.snapshot("device-a"), gate.snapshot("device-b"));
    gate.set_global_curtain(true);
    assert!(gate.snapshot("device-a").active && gate.snapshot("never-seen").active);
    gate.set_global_curtain(false);
    assert_ne!(gate.snapshot("device-a"), a);
    assert_ne!(gate.snapshot("device-b"), b);
}

/// Reads device A once while `during` runs, and returns the answer with the number of reads.
async fn read_a_while(during: impl Fn(&Arc<PrivacyCurtainGate>)) -> (CommandReceipt, usize) {
    let adapter = Goat2PhoneAdapter::new(Goat2PhoneConfig::default());
    let gate = adapter.privacy_curtain();
    let reads = AtomicUsize::new(0);
    let (receipt, _) = adapter
        .observe_sidecar_with_transition_retries("device-a", 0, Duration::ZERO, || async {
            reads.fetch_add(1, Ordering::SeqCst);
            during(&gate);
            CommandReceipt {
                verdict: CommandVerdict::Confirmed,
                effect: ActionEffect::Done,
                snapshot_id: None,
                error_code: None,
                nothing_sent: false,
                detail: json!({ "deviceId": "device-a" }),
            }
        })
        .await;
    (receipt, reads.load(Ordering::SeqCst))
}

#[tokio::test]
async fn a_read_of_a_survives_transitions_of_b_and_not_its_own() {
    let (kept, reads) = read_a_while(|gate| {
        gate.set_observation_curtain("device-b", true);
        drop(gate.acquire_device_hold("device-b"));
        gate.set_observation_curtain("device-b", false);
    })
    .await;
    assert_eq!(
        (kept.verdict, reads),
        (CommandVerdict::Confirmed, 1),
        "{:?}",
        kept.detail
    );

    for own in [true, false] {
        let (refused, _) = read_a_while(|gate| {
            if own {
                gate.set_observation_curtain("device-a", true);
                gate.set_observation_curtain("device-a", false);
            } else {
                gate.set_global_curtain(true);
                gate.set_global_curtain(false);
            }
        })
        .await;
        assert_eq!(
            refused.error_code.as_deref(),
            Some("privacy_curtain_active")
        );
    }
}
