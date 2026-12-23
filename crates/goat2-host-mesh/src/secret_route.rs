//! How a secret typed on some device reaches the machine that asked for it, as this host sees it.
//!
//! A client shows this to the person. It is not proof: a machine in between could report anything, so clients also
//! judge by their own connection.

use std::path::Path;
use std::time::Duration;

use goat2_contracts::{MachinePath, SecretRouteTrust, SecretRouteTrustKind as Kind};
use serde_json::json;

const LOCK_READ_TIMEOUT: Duration = Duration::from_secs(2);

/// The connection that asks, without a sealed offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Viewer {
    /// The window of this computer.
    LocalWindow,
    /// Another device, over an encrypted Pen session with this host.
    OtherDevice,
    /// A browser that this host cannot place: maybe on another device, maybe without encryption.
    Unknown,
}

/// This host is the machine that asked.
pub fn to_this_host(viewer: Viewer, me: &str) -> SecretRouteTrust {
    trust(
        match viewer {
            Viewer::LocalWindow => Kind::Local,
            Viewer::OtherDevice => Kind::DirectEncrypted,
            Viewer::Unknown => Kind::Unverified,
        },
        me,
    )
}

/// This host passes the plain value on to target. path is the live Pen path between the two.
pub fn passed_on(
    viewer: Viewer,
    me: &str,
    target: &str,
    path: Option<&MachinePath>,
    pen_locked: bool,
) -> SecretRouteTrust {
    if viewer != Viewer::LocalWindow {
        return SecretRouteTrust {
            hub_name: Some(me.to_owned()),
            ..trust(Kind::HubWebRelayed, target)
        };
    }
    // The answer opens its own Pen stream, which may take a relay although the link that is up now is direct. So the
    // report never promises a direct one.
    match path {
        Some(MachinePath::Direct | MachinePath::Relay) => SecretRouteTrust {
            pen_lock_required: Some(true),
            pen_lock_enabled: Some(pen_locked),
            ..trust(Kind::PenRelaySealed, target)
        },
        _ => trust(Kind::Unverified, target),
    }
}

/// This host made an offer for a phone of a linked machine, which passes the sealed answer on.
pub fn sealed_through(hub: Option<String>, me: &str) -> SecretRouteTrust {
    SecretRouteTrust {
        hub_name: hub,
        ..trust(Kind::HubForwardedSealed, me)
    }
}

fn trust(kind: Kind, target: &str) -> SecretRouteTrust {
    SecretRouteTrust {
        kind,
        target_machine: target.to_owned(),
        pen_lock_required: None,
        pen_lock_enabled: None,
        pq_negotiated: None,
        hub_name: None,
        file_ttl_seconds: None,
    }
}

/// Whether pen lock is on. False when Pen does not say.
pub async fn pen_locked(data_dir: &Path) -> bool {
    crate::identity::pen_request_within(data_dir, json!({"op": "status"}), LOCK_READ_TIMEOUT)
        .await
        .is_ok_and(|status| status["locked"].as_bool() == Some(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_route_is_reported_as_agreed_with_the_clients() {
        let (me, target) = ("me", "target");
        let direct = Some(&MachinePath::Direct);
        let relay = Some(&MachinePath::Relay);
        let kinds = [
            (to_this_host(Viewer::LocalWindow, me), Kind::Local, "me"),
            (
                to_this_host(Viewer::OtherDevice, me),
                Kind::DirectEncrypted,
                "me",
            ),
            (
                passed_on(Viewer::LocalWindow, me, target, direct, false),
                Kind::PenRelaySealed,
                "target",
            ),
            (
                passed_on(Viewer::LocalWindow, me, target, relay, false),
                Kind::PenRelaySealed,
                "target",
            ),
            (
                passed_on(Viewer::LocalWindow, me, target, None, true),
                Kind::Unverified,
                "target",
            ),
            (
                passed_on(Viewer::OtherDevice, me, target, direct, true),
                Kind::HubWebRelayed,
                "target",
            ),
            (to_this_host(Viewer::Unknown, me), Kind::Unverified, "me"),
            (
                passed_on(Viewer::Unknown, me, target, direct, true),
                Kind::HubWebRelayed,
                "target",
            ),
            (
                passed_on(Viewer::OtherDevice, me, target, None, true),
                Kind::HubWebRelayed,
                "target",
            ),
            (
                sealed_through(Some("hub".into()), me),
                Kind::HubForwardedSealed,
                "me",
            ),
        ];
        for (made, kind, name) in kinds {
            assert_eq!((&made.kind, made.target_machine.as_str()), (&kind, name));
        }
        // The lock state is always there for a relayed route, so that a client can refuse to promise too much.
        for locked in [false, true] {
            let relayed = passed_on(Viewer::LocalWindow, me, target, relay, locked);
            assert_eq!(relayed.pen_lock_enabled, Some(locked));
        }
        let hub = passed_on(Viewer::OtherDevice, me, target, relay, true);
        assert_eq!(hub.hub_name.as_deref(), Some("me"));
    }

    #[tokio::test]
    async fn without_an_answer_from_pen_the_lock_counts_as_off() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!pen_locked(dir.path()).await);
    }
}
