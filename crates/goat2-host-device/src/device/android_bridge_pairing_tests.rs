use serde_json::Value;

use super::*;
use crate::device::test_support::bridge_phone::{fresh_nonce, read_code};

const LOCAL: &str = "ws://127.0.0.1:4100";

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../tests/fixtures/android_bridge_v1.json")).unwrap()
}

fn store() -> (tempfile::TempDir, PairingStore) {
    let tmp = tempfile::tempdir().unwrap();
    let store = PairingStore::load(tmp.path());
    (tmp, store)
}

struct Dial {
    token: String,
    device: &'static str,
    nonce: String,
}

impl Dial {
    fn new(invite: &AndroidBridgeInvite, device: &'static str) -> Self {
        Self {
            token: read_code(&invite.uri).1,
            device,
            nonce: fresh_nonce(),
        }
    }

    fn to(&self, store: &PairingStore, peer: &AndroidBridgePeer) -> Option<AcceptedAndroidBridge> {
        let proof = proof(&self.token, "device", self.device, &self.nonce).unwrap();
        let request = UpgradeProof {
            device: self.device,
            nonce: &self.nonce,
            proof: &proof,
        };
        store.accept(request, peer)
    }
}

fn phone(id: &str, key: &str, paired_at: &str) -> AndroidBridgePeer {
    AndroidBridgePeer::Phone {
        id: id.to_owned(),
        noise_pub: key.to_owned(),
        paired_at: paired_at.to_owned(),
    }
}

#[test]
fn proofs_match_the_shared_vector() {
    let vectors = vectors();
    // Ours, and the one the Android app publishes.
    for v in [&vectors["upgrade"], &vectors["appUpgrade"]] {
        let field = |name: &str| v[name].as_str().unwrap();
        for (side, want) in [("device", "deviceProof"), ("host", "hostProof")] {
            let made = proof(field("token"), side, field("deviceId"), field("nonce")).unwrap();
            assert_eq!(made, field(want));
        }
    }
}

#[test]
fn a_code_names_the_bridge_path_and_only_safe_addresses() {
    let (_tmp, store) = store();
    for (given, want) in [
        (LOCAL, "ws://127.0.0.1:4100/android-bridge/v1"),
        (
            "wss://phone.example/",
            "wss://phone.example/android-bridge/v1",
        ),
        (
            "wss://phone.example/goat",
            "wss://phone.example/goat/android-bridge/v1",
        ),
        (
            "wss://phone.example/android-bridge/v1",
            "wss://phone.example/android-bridge/v1",
        ),
    ] {
        let invite = store.issue(given).unwrap();
        let (endpoint, token) = read_code(&invite.uri);
        assert_eq!(endpoint, want);
        assert_eq!(token.len(), 43, "32 random bytes");
        assert!(is_android_bridge_id(&invite.device_id));
    }
    for bad in [
        "ws://192.168.0.5:4100",
        "http://127.0.0.1:4100",
        "wss://user:pw@phone.example",
        "wss://phone.example/?a=b",
        "nonsense",
    ] {
        assert!(store.issue(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_connection_needs_the_right_proof_and_a_new_nonce() {
    let (tmp, store) = store();
    let invite = store.issue(LOCAL).unwrap();
    let peer = AndroidBridgePeer::Direct;
    let mut wrong = Dial::new(&invite, "install-a");
    wrong.token.push('x');
    assert_eq!(wrong.to(&store, &peer), None);

    let first = Dial::new(&invite, "install-a");
    let accepted = first.to(&store, &peer).unwrap();
    assert_eq!(accepted.device_id, invite.device_id);
    assert_eq!(first.to(&store, &peer), None, "a replayed request");
    // The same recording still fails after a restart.
    let reloaded = PairingStore::load(tmp.path());
    assert_eq!(first.to(&reloaded, &peer), None);
    assert!(
        Dial::new(&invite, "install-a")
            .to(&reloaded, &peer)
            .is_some()
    );
    // The code belongs to the first install that used it.
    assert_eq!(Dial::new(&invite, "install-b").to(&reloaded, &peer), None);
}

#[test]
fn an_unused_code_expires_and_a_removed_pairing_is_refused() {
    let (_tmp, store) = store();
    let peer = AndroidBridgePeer::Direct;
    let old = store.issue(LOCAL).unwrap();
    store.all()[0].created_at_ms -= UNUSED_LIFETIME_MS;
    assert_eq!(Dial::new(&old, "install-a").to(&store, &peer), None);

    let invite = store.issue(LOCAL).unwrap();
    assert!(Dial::new(&invite, "install-a").to(&store, &peer).is_some());
    // Used codes do not expire.
    store.all().iter_mut().for_each(|p| p.created_at_ms = 0);
    assert!(Dial::new(&invite, "install-a").to(&store, &peer).is_some());
    assert!(store.remove(&invite.device_id).unwrap());
    assert_eq!(Dial::new(&invite, "install-a").to(&store, &peer), None);
}

#[test]
fn a_pairing_used_over_pen_stays_with_that_phone_and_that_pairing() {
    let (_tmp, store) = store();
    let invite = store.issue(LOCAL).unwrap();
    let mine = phone("phone-1", "key-1", "2026-12-24");
    assert!(Dial::new(&invite, "install-a").to(&store, &mine).is_some());
    store.set_control(&invite.device_id, true).unwrap();
    // The token alone is not enough: not from another phone, and not without Pen.
    let other = phone("phone-2", "key-2", "2026-12-24");
    for stranger in [&other, &AndroidBridgePeer::Direct] {
        assert_eq!(Dial::new(&invite, "install-a").to(&store, stranger), None);
        assert_eq!(store.control(&invite.device_id), Some(true));
    }
    // Removed from this host and paired again: a new code is needed, and the control is gone.
    let again = phone("phone-1", "key-1", "2026-12-25");
    assert_eq!(Dial::new(&invite, "install-a").to(&store, &again), None);
    assert_eq!(store.control(&invite.device_id), None);
}

#[cfg(unix)]
#[test]
fn the_token_file_is_private_and_a_broken_one_pairs_nobody() {
    use std::os::unix::fs::PermissionsExt as _;
    let (tmp, store) = store();
    let invite = store.issue(LOCAL).unwrap();
    let mode = std::fs::metadata(&store.path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    std::fs::write(&store.path, "{broken").unwrap();
    let reloaded = PairingStore::load(tmp.path());
    assert_eq!(reloaded.control(&invite.device_id), None);
}
