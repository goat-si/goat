//! Who may ask for an OpenCodex Child link: the identity binding against this machine's Pen view.

use super::*;
use crate::pen_links::{
    Bindings, IdentityAlerts, PeerTransport, PenLinks, Refusal as PenRefusal, TransportFuture,
};
use goat2_mesh::pen::{ServiceTarget, SnapshotMember};

struct Offline;

impl PeerTransport for Offline {
    fn open(&self, _: ServiceTarget) -> TransportFuture {
        Box::pin(std::future::pending())
    }
}

const HOME: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";

#[tokio::test]
async fn only_a_bound_enabled_member_with_its_proven_key_owns_the_forward() {
    let bindings = Arc::new(Bindings::in_memory());
    let alerts = Arc::new(IdentityAlerts::default());
    let links = PenLinks::with_transport(
        Arc::new(Offline),
        "here".into(),
        goat2_host_mesh::remote_links::RemoteLinks::new(),
        bindings.clone(),
        alerts.clone(),
        None,
    );
    let mut member = SnapshotMember {
        node_id: HOME.into(),
        noise_pub: "key".into(),
        name: "home".into(),
        online: false,
    };
    links.sync(std::slice::from_ref(&member));
    // A member without a device binding is not enough.
    assert!(verified_owner(&links, HOME, "key").is_none());
    // The fenced Child sync asks the same view whether a device is a bound member.
    assert!(!links.has_bound_member("device-home"));
    assert_eq!(links.bound_member_relayed("device-home"), None);
    bindings
        .check_and_bind("device-home", HOME, "2026-12-17T00:00:00Z")
        .unwrap();
    assert!(links.has_bound_member("device-home"));
    assert_eq!(links.bound_member_relayed("device-home"), Some(false));
    let owner = verified_owner(&links, HOME, "key").unwrap();
    assert_eq!(
        owner,
        LinkOwner {
            node_id: HOME.into(),
            device_id: "device-home".into(),
            noise_pub: "key".into(),
        }
    );
    // The session must have proven the key this machine's view holds, and nothing else.
    assert!(verified_owner(&links, HOME, "other-key").is_none());
    assert!(verified_owner(&links, HOME, "").is_none());
    assert!(verified_owner(&links, "bbbbbbbbbbbbbbbbbbbbbbbbbb", "key").is_none());
    // Disabled, under an identity alert, after a key rotation or once forgotten: refused.
    links.set_machine_enabled("device-home", false).unwrap();
    assert!(verified_owner(&links, HOME, "key").is_none());
    links.set_machine_enabled("device-home", true).unwrap();
    alerts.raise(
        HOME,
        "other",
        PenRefusal::NodeChanged {
            before: "device-home".into(),
        },
        None,
    );
    assert!(verified_owner(&links, HOME, "key").is_none());
    alerts.clear(HOME);
    assert!(verified_owner(&links, HOME, "key").is_some());
    member.noise_pub = "new-key".into();
    links.sync(&[member]);
    assert!(verified_owner(&links, HOME, "key").is_none());
    assert!(verified_owner(&links, HOME, "new-key").is_some());
    bindings.forget_device("device-home");
    assert!(!links.has_bound_member("device-home"));
    assert!(verified_owner(&links, HOME, "new-key").is_none());
    links.stop();
}

#[test]
fn refusals_keep_their_fixed_reasons() {
    let (code, reason, _, retryable) = refusal(Refusal::Busy);
    assert_eq!(
        (code, reason, retryable),
        (ErrorCode::Unavailable, "busy", true)
    );
    let (code, reason, _, _) = refusal(Refusal::NotOwner);
    assert_eq!((code, reason), (ErrorCode::PermissionDenied, "not_owner"));
    assert_eq!(not_allowed().1, "not_allowed");
    assert_eq!(not_pen_member().1, "not_pen_member");
}
