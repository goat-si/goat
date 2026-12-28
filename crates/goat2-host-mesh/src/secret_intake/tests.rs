use std::path::Path;
use std::sync::{Arc, Barrier};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::secret_seal::{Expected, seal, verify_offer};

use super::*;

pub(super) const NOW: i64 = 1_797_900_000_000;
const ORIGIN: &str = "https://example.com";
const VALUE: &[u8] = b"canary-7f3a-value";

pub(super) fn person(seed: u8) -> PenIdentity {
    PenIdentity::from_seeds([seed; 32], [seed + 100; 32]).unwrap()
}

pub(super) fn sign_pub(id: &PenIdentity) -> String {
    URL_SAFE_NO_PAD.encode(id.sign_pub())
}

/// Phones "phone_3" and "phone_4" are listed with the keys of those seeds.
pub(super) struct Keys;

impl IntakeKeys for Keys {
    fn host_identity(&self) -> Option<PenIdentity> {
        Some(person(1))
    }
    fn device_sign_pub(&self, id: &str, noise_pub: &str) -> Option<String> {
        let seed = match id {
            "phone_3" => 3,
            "phone_4" => 4,
            _ => return None,
        };
        (noise_pub == "noise").then(|| sign_pub(&person(seed)))
    }
}

pub(super) fn phone(id: &str) -> Ingress<'_> {
    Ingress::PairedDevice {
        id,
        noise_pub: "noise",
    }
}

pub(super) fn intake(dir: &Path) -> SecretIntake {
    SecretIntake::open_in(dir, Box::new(Keys))
}

struct Ids {
    thread: ThreadId,
    request: RequestId,
    kind: SecretRequestKind,
}

fn ids(thread: &str, request: &str) -> Ids {
    Ids {
        thread: thread.into(),
        request: request.into(),
        kind: SecretRequestKind::Login,
    }
}

impl Ids {
    fn request(&self) -> IntakeRequest<'_> {
        IntakeRequest {
            thread_id: &self.thread,
            request_id: &self.request,
            kind: &self.kind,
            delivery: None,
            canonical_origin: Some(ORIGIN),
            expires_at: None,
        }
    }
    fn submission<'a>(&'a self, envelope: &'a SealedSecretEnvelope) -> Submission<'a> {
        Submission {
            thread_id: &self.thread,
            request_id: &self.request,
            scope: "project:p",
            envelope,
        }
    }
}

/// What a phone does with an offer. Returns the envelope and the bytes it signed.
fn sealed(
    offer: &SecretIntakeOffer,
    device_id: &str,
    device: &PenIdentity,
) -> (SealedSecretEnvelope, Vec<u8>) {
    let meta = &offer.meta;
    let plain = Offer {
        meta: Meta {
            version: meta.version,
            suite: meta.suite.clone(),
            host_id: meta.host_id.clone(),
            thread_id: meta.thread_id.as_str().to_owned(),
            request_id: meta.request_id.as_str().to_owned(),
            kind: meta.kind.as_str().to_owned(),
            delivery: None,
            canonical_origin: meta.canonical_origin.clone(),
            expires_at: meta.expires_at,
            intake_pub: wire::bytes(&meta.intake_pub).unwrap(),
        },
        host_sign_pub: wire::bytes(&offer.host_sign_pub).unwrap(),
        host_sig: wire::bytes(&offer.host_sig).unwrap(),
    };
    let expected = Expected {
        host_id: &person(1).node_id(),
        thread_id: meta.thread_id.as_str(),
        request_id: meta.request_id.as_str(),
        kind: "login",
        delivery: None,
        canonical_origin: Some(ORIGIN),
        now_ms: NOW,
    };
    let offered = verify_offer(plain, &expected).unwrap();
    let mut signed = Vec::new();
    let made = seal(&offered, device_id, device.sign_pub(), VALUE, |bytes| {
        signed = bytes.to_vec();
        Ok(device.sign_ed25519(bytes)?)
    })
    .unwrap();
    let envelope = SealedSecretEnvelope {
        meta: meta.clone(),
        device_id: made.device_id,
        device_key_id: URL_SAFE_NO_PAD.encode(made.device_key_id),
        ephemeral_pub: URL_SAFE_NO_PAD.encode(made.ephemeral_pub),
        nonce: URL_SAFE_NO_PAD.encode(made.nonce),
        ciphertext: URL_SAFE_NO_PAD.encode(made.ciphertext),
        device_sig: URL_SAFE_NO_PAD.encode(made.device_sig),
    };
    (envelope, signed)
}

/// "phone_3" answers req_1 of thr_1.
pub(super) fn answer_from_phone_3(host: &SecretIntake) {
    let ids = ids("thr_1", "req_1");
    let offer = host.open(&ids.request(), &phone("phone_3"), NOW).unwrap();
    let (envelope, _) = sealed(&offer, "phone_3", &person(3));
    let value = host.receive(&ids.submission(&envelope), &phone("phone_3"), NOW);
    assert_eq!(value.unwrap().as_slice(), VALUE);
}

fn corrupt(envelope: &SealedSecretEnvelope) -> SealedSecretEnvelope {
    let mut bad = envelope.clone();
    let mut cipher = URL_SAFE_NO_PAD.decode(&bad.ciphertext).unwrap();
    *cipher.last_mut().unwrap() ^= 1;
    bad.ciphertext = URL_SAFE_NO_PAD.encode(cipher);
    bad
}

#[test]
fn an_answer_opens_once_also_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let ids = ids("thr_1", "req_1");
    let offer = host.open(&ids.request(), &phone("phone_3"), NOW).unwrap();
    assert_eq!(
        host.open(&ids.request(), &phone("phone_3"), NOW + 5)
            .unwrap(),
        offer
    );
    let (envelope, _) = sealed(&offer, "phone_3", &person(3));
    let submission = ids.submission(&envelope);
    let value = host.receive(&submission, &phone("phone_3"), NOW).unwrap();
    assert_eq!(value.as_slice(), VALUE);

    let used = Err(IntakeError::AlreadyUsed);
    assert_eq!(
        host.receive(&submission, &phone("phone_3"), NOW)
            .map(|_| ()),
        used
    );
    assert_eq!(
        host.open(&ids.request(), &phone("phone_4"), NOW)
            .map(|_| ()),
        used
    );
    drop(host);
    let host = intake(dir.path());
    assert_eq!(
        host.receive(&submission, &phone("phone_3"), NOW)
            .map(|_| ()),
        used
    );
    assert_eq!(
        host.open(&ids.request(), &phone("phone_3"), NOW)
            .map(|_| ()),
        used
    );
}

#[test]
fn a_linked_machine_passes_on_its_phones_answer_once() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let ids = ids("thr_1", "req_1");
    let key = sign_pub(&person(9));
    let peer = |proxied_hop| Ingress::Peer {
        node_id: "hub",
        proxied_hop,
        device_id: "hub_phone",
        device_sign_pub: &key,
    };
    assert_eq!(
        host.open(&ids.request(), &peer(1), NOW).unwrap_err(),
        IntakeError::Forwarded
    );
    let offer = host.open(&ids.request(), &peer(0), NOW).unwrap();
    let (envelope, _) = sealed(&offer, "hub_phone", &person(9));
    let submission = ids.submission(&envelope);
    assert_eq!(
        host.receive(&submission, &peer(1), NOW).unwrap_err(),
        IntakeError::Forwarded
    );
    // The key the linked machine names must be the one that signed.
    let other = sign_pub(&person(8));
    let wrong = Ingress::Peer {
        node_id: "hub",
        proxied_hop: 0,
        device_id: "hub_phone",
        device_sign_pub: &other,
    };
    assert_eq!(
        host.receive(&submission, &wrong, NOW).unwrap_err(),
        SealError::BadKey.into()
    );
    assert_eq!(
        host.receive(&submission, &peer(0), NOW).unwrap().as_slice(),
        VALUE
    );

    assert_eq!(
        host.revoke(RevokedSource::Device("hub_phone"), NOW),
        Ok(0),
        "not a phone of this machine"
    );
    assert_eq!(host.revoke(RevokedSource::Node("hub"), NOW), Ok(1));
    assert_eq!(
        host.ledger()
            .unwrap()
            .is_blocked("project:p", true, true, NOW),
        Ok(true)
    );
}

#[test]
fn a_refusal_before_the_burn_leaves_the_offer_open() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let (first, second) = (ids("thr_1", "req_1"), ids("thr_1", "req_2"));
    let offer = host.open(&first.request(), &phone("phone_3"), NOW).unwrap();
    host.open(&second.request(), &phone("phone_3"), NOW)
        .unwrap();
    let (envelope, _) = sealed(&offer, "phone_3", &person(3));
    let refused = |submission: Submission<'_>, ingress: Ingress<'_>| {
        host.receive(&submission, &ingress, NOW).unwrap_err()
    };
    let bad = corrupt(&envelope);
    assert_eq!(
        refused(first.submission(&bad), phone("phone_3")),
        SealError::BadSignature.into()
    );
    assert_eq!(
        refused(second.submission(&envelope), phone("phone_3")),
        SealError::WrongRequest.into()
    );
    assert_eq!(
        refused(
            ids("thr_2", "req_1").submission(&envelope),
            phone("phone_3")
        ),
        IntakeError::NotOpen
    );
    assert_eq!(
        refused(first.submission(&envelope), phone("phone_4")),
        IntakeError::UnknownDevice
    );
    assert_eq!(
        refused(first.submission(&envelope), phone("phone_5")),
        IntakeError::UnknownDevice
    );
    let old_pairing = Ingress::PairedDevice {
        id: "phone_3",
        noise_pub: "old",
    };
    assert_eq!(
        refused(first.submission(&envelope), old_pairing),
        IntakeError::UnknownDevice
    );
    for change in [
        |m: &mut goat2_contracts::SecretEnvelopeMeta| {
            m.canonical_origin = Some("https://example.org".into())
        },
        |m: &mut goat2_contracts::SecretEnvelopeMeta| m.host_id = "other".into(),
        |m: &mut goat2_contracts::SecretEnvelopeMeta| m.expires_at += 1,
    ] {
        let mut changed = envelope.clone();
        change(&mut changed.meta);
        assert_eq!(
            refused(first.submission(&changed), phone("phone_3")),
            SealError::WrongRequest.into()
        );
    }
    assert!(
        host.receive(&first.submission(&envelope), &phone("phone_3"), NOW)
            .is_ok()
    );
}

#[test]
fn a_failed_decryption_uses_the_request_up() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let ids = ids("thr_1", "req_1");
    let offer = host.open(&ids.request(), &phone("phone_3"), NOW).unwrap();
    let (good, mut signed) = sealed(&offer, "phone_3", &person(3));
    // The ciphertext ends the signed bytes, so the same change to both gives a valid signature.
    let mut bad = corrupt(&good);
    *signed.last_mut().unwrap() ^= 1;
    bad.device_sig = URL_SAFE_NO_PAD.encode(person(3).sign_ed25519(&signed).unwrap());
    let refused = |envelope| {
        host.receive(&ids.submission(envelope), &phone("phone_3"), NOW)
            .unwrap_err()
    };
    assert_eq!(refused(&bad), IntakeError::Unreadable);
    assert_eq!(refused(&good), IntakeError::AlreadyUsed);
}

#[test]
fn the_first_device_wins() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let ids = ids("thr_1", "req_1");
    let [one, two] = [("phone_3", 3), ("phone_4", 4)].map(|(id, seed)| {
        let offer = host.open(&ids.request(), &phone(id), NOW).unwrap();
        sealed(&offer, id, &person(seed)).0
    });
    assert_ne!(one.meta.intake_pub, two.meta.intake_pub);
    assert!(
        host.receive(&ids.submission(&two), &phone("phone_4"), NOW)
            .is_ok()
    );
    let late = host.receive(&ids.submission(&one), &phone("phone_3"), NOW);
    assert_eq!(late.unwrap_err(), IntakeError::AlreadyUsed);
}

#[test]
fn one_of_many_concurrent_answers_is_decrypted() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(intake(dir.path()));
    let request = ids("thr_1", "req_1");
    let offer = host
        .open(&request.request(), &phone("phone_3"), NOW)
        .unwrap();
    let envelope = Arc::new(sealed(&offer, "phone_3", &person(3)).0);
    let barrier = Arc::new(Barrier::new(32));
    let callers: Vec<_> = (0..32)
        .map(|_| {
            let (host, envelope, barrier) = (host.clone(), envelope.clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                let ids = ids("thr_1", "req_1");
                host.receive(&ids.submission(&envelope), &phone("phone_3"), NOW)
                    .map(|_| ())
            })
        })
        .collect();
    let results: Vec<_> = callers.into_iter().map(|c| c.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| **r == Err(IntakeError::AlreadyUsed))
            .count(),
        31
    );
}

#[test]
fn a_ledger_that_cannot_be_written_ends_the_offer_without_decrypting() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let ids = ids("thr_1", "req_1");
    let offer = host.open(&ids.request(), &phone("phone_3"), NOW).unwrap();
    let (envelope, _) = sealed(&offer, "phone_3", &person(3));
    let send = || {
        host.receive(&ids.submission(&envelope), &phone("phone_3"), NOW)
            .unwrap_err()
    };
    host.ledger()
        .unwrap()
        .lock()
        .execute_batch("PRAGMA query_only=ON")
        .unwrap();
    assert_eq!(send(), IntakeError::BurnUncertain);
    host.ledger()
        .unwrap()
        .lock()
        .execute_batch("PRAGMA query_only=OFF")
        .unwrap();
    assert_eq!(send(), IntakeError::NotOpen);
}

#[test]
fn an_offer_ends_with_the_request_and_with_real_time() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let ids = ids("thr_1", "req_1");
    let ends = |expires_at| IntakeRequest {
        expires_at: Some(expires_at),
        ..ids.request()
    };
    for expires_at in [i64::MIN, NOW] {
        let refused = host
            .open(&ends(expires_at), &phone("phone_3"), NOW)
            .unwrap_err();
        assert_eq!(refused, IntakeError::Expired);
    }
    let offer = host.open(&ends(NOW + 40), &phone("phone_3"), NOW).unwrap();
    assert_eq!(offer.meta.expires_at, NOW + 40);
    let (envelope, _) = sealed(&offer, "phone_3", &person(3));
    let at = |now_ms| {
        host.receive(&ids.submission(&envelope), &phone("phone_3"), now_ms)
            .unwrap_err()
    };
    assert_eq!(at(NOW + 40), IntakeError::Expired);
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(at(NOW), IntakeError::Expired, "the wall clock stood still");
}

#[test]
fn a_revoke_ends_open_offers_of_that_source_only() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let ids = ids("thr_1", "req_1");
    let [gone, kept] = [("phone_3", 3), ("phone_4", 4)].map(|(id, seed)| {
        let offer = host.open(&ids.request(), &phone(id), NOW).unwrap();
        sealed(&offer, id, &person(seed)).0
    });
    assert_eq!(host.revoke(RevokedSource::Device("phone_3"), NOW), Ok(0));
    let refused = host.receive(&ids.submission(&gone), &phone("phone_3"), NOW);
    assert_eq!(refused.unwrap_err(), IntakeError::NotOpen);
    assert!(
        host.receive(&ids.submission(&kept), &phone("phone_4"), NOW)
            .is_ok()
    );
}

#[test]
fn one_linked_machine_cannot_take_every_offer() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let ids = ids("thr_1", "req_1");
    let key = sign_pub(&person(9));
    let open = |node: &str, device: &str| {
        let peer = Ingress::Peer {
            node_id: node,
            proxied_hop: 0,
            device_id: device,
            device_sign_pub: &key,
        };
        host.open(&ids.request(), &peer, NOW).map(|_| ())
    };
    for n in 0..MAX_OFFERS_PER_NODE {
        assert_eq!(open("hub", &format!("d{n}")), Ok(()));
    }
    assert_eq!(open("hub", "one more"), Err(IntakeError::TooManyOffers));
    assert_eq!(open("hub", "d0"), Ok(()));
    assert!(host.open(&ids.request(), &phone("phone_3"), NOW).is_ok());

    let left = MAX_OFFERS_PER_REQUEST - MAX_OFFERS_PER_NODE - 1;
    for n in 0..left {
        assert_eq!(open(&format!("node_{n}"), "d"), Ok(()));
    }
    let last = host.open(&ids.request(), &phone("phone_4"), NOW);
    assert_eq!(last.unwrap_err(), IntakeError::TooManyOffers);
}
