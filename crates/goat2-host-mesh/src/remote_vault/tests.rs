use goat2_contracts::{
    HostSecret, RequestId, SecretDelivery, SecretIntakeOffer, SecretPlaintext, SecretRequestAnswer,
    SecretRequestKind, SecretScope, ThreadId,
};
use goat2_host_secrets::{
    CreateManagedSecretInput, ManagedSecretsVault, VaultBackend, system_clock,
};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::secret_seal::SealError;
use serde_json::json;

use super::send::{Target, check, device};
use super::*;
use crate::secret_intake::{
    Ingress, IntakeError, IntakeKeys, IntakeRequest, SecretIntake, Submission,
};

const CANARY: &str = "canary-9b1e-value";
const SITE: &str = "https://deploy.example";
const NOW: i64 = 1_800_000_000_000;

fn identity(seed: u8) -> PenIdentity {
    PenIdentity::from_seeds([seed; 32], [seed + 100; 32]).unwrap()
}

/// The machine that asks.
struct Asker;

impl IntakeKeys for Asker {
    fn host_identity(&self) -> Option<PenIdentity> {
        Some(identity(1))
    }
    fn device_sign_pub(&self, _: &str, _: &str) -> Option<String> {
        None
    }
}

struct Ask {
    _dir: tempfile::TempDir,
    intake: SecretIntake,
    thread: ThreadId,
    request: RequestId,
}

impl Ask {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self {
            intake: SecretIntake::open_in(dir.path(), Box::new(Asker)),
            _dir: dir,
            thread: "thr_1".into(),
            request: "sec_1".into(),
        }
    }

    fn offer(
        &self,
        kind: &SecretRequestKind,
        delivery: Option<&SecretDelivery>,
        site: Option<&str>,
    ) -> SecretIntakeOffer {
        let me = device(&identity(2));
        self.intake
            .open(
                &IntakeRequest {
                    thread_id: &self.thread,
                    request_id: &self.request,
                    kind,
                    delivery,
                    canonical_origin: site,
                    expires_at: None,
                },
                &ingress(&me),
                NOW,
            )
            .unwrap()
    }

    fn target<'a>(&'a self, node: &'a str) -> Target<'a> {
        Target {
            pen_node_id: node,
            thread_id: &self.thread,
            request_id: &self.request,
            canonical_origin: SITE,
            now_ms: NOW,
        }
    }
}

fn ingress(device: &goat2_host_peer::rpc::EnvelopeDevice) -> Ingress<'_> {
    Ingress::Peer {
        node_id: "node-a",
        proxied_hop: device.proxied_hop,
        device_id: &device.id,
        device_sign_pub: &device.sign_pub,
    }
}

#[test]
fn a_vault_describes_only_the_items_of_one_site_and_no_secret() {
    let dir = tempfile::tempdir().unwrap();
    let vault = ManagedSecretsVault::open_with_backend(
        dir.path().join("secrets"),
        system_clock(),
        VaultBackend::EphemeralMemory,
    )
    .unwrap();
    for (name, domain) in [
        ("DEPLOY", Some("deploy.example")),
        ("DEPLOY_ORIGIN", Some("https://deploy.example/")),
        ("NO_SITE", None),
        ("BLANK_SITE", Some("  ")),
        ("SUBDOMAIN", Some("www.deploy.example")),
        ("PORT", Some("https://deploy.example:8443")),
        ("HTTP", Some("http://deploy.example")),
        ("OTHER", Some("other.example")),
    ] {
        vault
            .create(CreateManagedSecretInput {
                name: name.into(),
                scope: SecretScope::Global,
                domain: domain.map(Into::into),
                description: Some(format!("user is alice {CANARY}")),
                value: SecretPlaintext::new(CANARY),
            })
            .unwrap();
    }
    let found = describe(vault.items_for_origin(SITE).unwrap(), SITE, "node-a", "Mac");
    let labels: Vec<_> = found.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(labels, ["DEPLOY", "DEPLOY_ORIGIN"]);
    let wire = serde_json::to_string(&found).unwrap();
    assert!(!wire.contains(CANARY) && !wire.contains("alice"), "{wire}");
    assert!(found.iter().all(|i| !i.allow_cross_machine_auto_transfer));
    for not_canonical in ["deploy.example", "https://deploy.example/", "", "*"] {
        assert!(vault.items_for_origin(not_canonical).unwrap().is_empty());
    }
}

#[test]
fn a_machine_speaks_only_for_itself_and_the_site_asked_about() {
    let item = |site: &str| {
        serde_json::from_value::<RemoteVaultItem>(json!({
            "itemId": "sec_1", "label": "KEY\u{202e}\nx", "canonicalOrigin": site, "kind": "secret",
            "hostId": "someone-else", "hostName": "Trusted Mac", "updatedAt": "2026-12-24T00:00:00Z",
        }))
        .unwrap()
    };
    let shown = accept(
        vec![item(SITE), item("https://other.example")],
        SITE,
        "node-b",
        "Lab",
    );
    assert_eq!(shown.len(), 1);
    assert_eq!(
        (shown[0].host_id.as_str(), shown[0].host_name.as_str()),
        ("node-b", "Lab")
    );
    assert_eq!(shown[0].label, "KEYx");
    assert_eq!(
        accept(vec![item(SITE); 99], SITE, "b", "b").len(),
        MAX_REMOTE_VAULT_ITEMS
    );
}

#[test]
fn an_item_is_sent_once_and_only_the_asker_can_open_it() {
    let ask = Ask::new();
    let me = identity(2);
    let node = identity(1).node_id();
    let offer = ask.offer(&SecretRequestKind::Secret, None, Some(SITE));
    let sealed = check(offer, &ask.target(&node))
        .unwrap()
        .seal(&me, &HostSecret::new(CANARY.as_bytes().to_vec()))
        .unwrap();
    assert!(!serde_json::to_string(&sealed).unwrap().contains(CANARY));

    let device = device(&me);
    let submission = Submission {
        thread_id: &ask.thread,
        request_id: &ask.request,
        scope: "thread:thr_1",
        envelope: &sealed,
    };
    let opened = ask
        .intake
        .receive(&submission, &ingress(&device), NOW)
        .unwrap();
    let answer: SecretRequestAnswer = serde_json::from_slice(&opened).unwrap();
    let expected: SecretRequestAnswer =
        serde_json::from_value(json!({"type": "save", "secret": CANARY})).unwrap();
    assert!(answer == expected);
    assert_eq!(
        ask.intake
            .receive(&submission, &ingress(&device), NOW)
            .unwrap_err(),
        IntakeError::AlreadyUsed
    );
}

#[test]
fn an_offer_for_anything_else_is_refused() {
    let node = identity(1).node_id();
    let refused = |ask: &Ask, offer: SecretIntakeOffer, target: &Target<'_>| {
        let _ = ask;
        check(offer, target).err().expect("refused")
    };
    let ask = Ask::new();
    let good = || ask.offer(&SecretRequestKind::Secret, None, Some(SITE));

    let stranger = identity(3).node_id();
    assert_eq!(
        refused(&ask, good(), &ask.target(&stranger)),
        SealError::WrongHost
    );
    let (thread, request): (ThreadId, RequestId) = ("thr_2".into(), "sec_2".into());
    for target in [
        Target {
            thread_id: &thread,
            ..ask.target(&node)
        },
        Target {
            request_id: &request,
            ..ask.target(&node)
        },
        Target {
            canonical_origin: "https://deploy.example:8443",
            ..ask.target(&node)
        },
    ] {
        assert_eq!(refused(&ask, good(), &target), SealError::WrongRequest);
    }
    let late = Target {
        now_ms: NOW + 11 * 60 * 1000,
        ..ask.target(&node)
    };
    assert_eq!(refused(&ask, good(), &late), SealError::Expired);

    for (kind, delivery, site) in [
        (SecretRequestKind::Login, None, Some(SITE)),
        (SecretRequestKind::Card, None, Some(SITE)),
        (SecretRequestKind::Code, None, Some(SITE)),
        (SecretRequestKind::Secret, Some(SecretDelivery::File), None),
        (
            SecretRequestKind::Secret,
            Some(SecretDelivery::File),
            Some(SITE),
        ),
        (SecretRequestKind::Secret, None, None),
    ] {
        let ask = Ask::new();
        let offer = ask.offer(&kind, delivery.as_ref(), site);
        assert_eq!(
            refused(&ask, offer, &ask.target(&node)),
            SealError::WrongRequest
        );
    }

    // A machine in between changes the signed site.
    let mut changed = good();
    changed.meta.canonical_origin = Some("https://evil.example".into());
    let target = Target {
        canonical_origin: "https://evil.example",
        ..ask.target(&node)
    };
    assert_eq!(refused(&ask, changed, &target), SealError::BadSignature);
}

#[test]
fn without_a_person_every_single_condition_is_needed() {
    let all = WithoutPerson {
        fence_here: true,
        pen_lock_here: true,
        asker: VaultAskerProtection {
            fence_enforced: true,
            pen_lock_enabled: true,
        },
        item_allows: true,
        fill_only: true,
    };
    assert!(all.allowed());
    let off = |change: fn(&mut WithoutPerson)| {
        let mut facts = all;
        change(&mut facts);
        facts
    };
    for facts in [
        off(|f| f.fence_here = false),
        off(|f| f.pen_lock_here = false),
        off(|f| f.asker.fence_enforced = false),
        off(|f| f.asker.pen_lock_enabled = false),
        off(|f| f.item_allows = false),
        off(|f| f.fill_only = false),
        off(|f| f.asker = VaultAskerProtection::default()),
    ] {
        assert!(!facts.allowed(), "{facts:?}");
    }
}
