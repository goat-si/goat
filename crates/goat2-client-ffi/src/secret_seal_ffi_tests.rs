use super::*;
use goat2_mobile_transport::pen::identity::PenIdentity;
use goat2_mobile_transport::pen::machine_check::HostRun;
use serde_json::{Value, json};

/// The file that goat2-pen-proto checks its own output against.
const VECTOR: &str = include_str!("../../goat2-pen-proto/src/secret_seal/vector_v1.json");
const NOW: i64 = 1_797_900_000_000;

fn vector() -> Value {
    serde_json::from_str(VECTOR).unwrap()
}

fn text(vector: &Value, field: &str) -> String {
    vector[field].as_str().unwrap().to_owned()
}

fn unhex(vector: &Value, field: &str) -> Vec<u8> {
    let hex = text(vector, field);
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

fn b64(vector: &Value, field: &str) -> String {
    URL_SAFE_NO_PAD.encode(unhex(vector, field))
}

/// The offer as a host sends it, from the fields of the vector.
fn offer_json(vector: &Value) -> Value {
    json!({
        "meta": {
            "version": 1, "suite": vector["suite"], "hostId": vector["hostId"], "threadId": vector["threadId"],
            "requestId": vector["requestId"], "kind": vector["kind"], "canonicalOrigin": vector["canonicalOrigin"],
            "expiresAt": vector["expiresAt"], "intakePub": b64(vector, "intakePub"),
        },
        "hostSignPub": b64(vector, "hostSignPub"),
        "hostSig": b64(vector, "hostSig"),
    })
}

fn check(vector: &Value) -> SecretOfferCheck {
    SecretOfferCheck {
        offer_json: offer_json(vector).to_string(),
        pinned_node_id: text(vector, "hostId"),
        thread_id: text(vector, "threadId"),
        request_id: text(vector, "requestId"),
        kind: text(vector, "kind"),
        delivery: None,
        canonical_origin: Some(text(vector, "canonicalOrigin")),
        now_ms: NOW,
    }
}

fn device() -> PenIdentity {
    PenIdentity::from_seeds([3; 32], [4; 32]).unwrap()
}

fn sign(bytes: &[u8]) -> Vec<u8> {
    device().sign_ed25519(bytes).unwrap().to_vec()
}

fn prepared(plain: &[u8]) -> Arc<PreparedSecretEnvelope> {
    let offer = verify_secret_offer(check(&vector())).unwrap();
    offer
        .prepare("dev_1".into(), device().sign_pub().to_vec(), plain)
        .unwrap()
}

#[test]
fn the_envelope_matches_the_vector_byte_for_byte() {
    let vector = vector();
    let offer = verify_secret_offer(check(&vector)).unwrap();
    let fixed = secret_seal::prepare_fixed(
        &offer.offer,
        &text(&vector, "deviceId"),
        &unhex(&vector, "deviceSignPub").try_into().unwrap(),
        text(&vector, "plain").as_bytes(),
        &unhex(&vector, "ephemeralSecret").try_into().unwrap(),
        unhex(&vector, "nonce").try_into().unwrap(),
    )
    .unwrap();
    let prepared = offer.prepared(fixed);
    assert_eq!(prepared.bytes_to_sign(), unhex(&vector, "deviceBytes"));
    let signature = sign(&prepared.bytes_to_sign());
    assert_eq!(signature, unhex(&vector, "deviceSig"));
    let envelope: Value = serde_json::from_str(&prepared.finish(signature, NOW).unwrap()).unwrap();
    let expected = json!({
        "meta": offer_json(&vector)["meta"],
        "deviceId": vector["deviceId"],
        "deviceKeyId": b64(&vector, "deviceKeyId"),
        "ephemeralPub": b64(&vector, "ephemeralPub"),
        "nonce": b64(&vector, "nonce"),
        "ciphertext": b64(&vector, "ciphertext"),
        "deviceSig": b64(&vector, "deviceSig"),
    });
    assert_eq!(envelope, expected);
    serde_json::from_value::<SealedSecretEnvelope>(envelope).expect("the host reads it");
}

#[test]
fn each_difference_from_the_request_on_screen_is_refused() {
    use SecretSealFfiError as E;
    type Change = fn(&mut SecretOfferCheck);
    let cases: [(&str, Change, E); 9] = [
        (
            "pin",
            |c| c.pinned_node_id = device().node_id(),
            E::WrongHost,
        ),
        ("no pin", |c| c.pinned_node_id.clear(), E::WrongHost),
        ("thread", |c| c.thread_id = "thr_2".into(), E::WrongRequest),
        (
            "request",
            |c| c.request_id = "req_2".into(),
            E::WrongRequest,
        ),
        ("kind", |c| c.kind = "secret".into(), E::WrongRequest),
        (
            "delivery",
            |c| c.delivery = Some("file".into()),
            E::WrongRequest,
        ),
        ("origin", |c| c.canonical_origin = None, E::WrongRequest),
        ("late", |c| c.now_ms += 10 * 60 * 1000, E::Expired),
        ("early", |c| c.now_ms -= 10 * 60 * 1000, E::LifetimeTooLong),
    ];
    for (name, change, want) in cases {
        let mut changed = check(&vector());
        change(&mut changed);
        assert_eq!(verify_secret_offer(changed).err(), Some(want), "{name}");
    }
}

/// A hub that answers with its own key, under its own id or under the id of the target.
#[test]
fn an_offer_of_a_hub_is_refused_for_the_pinned_target() {
    use goat2_mobile_transport::pen::secret_seal::{OfferRequest, issue_offer};
    let vector = vector();
    let hub = PenIdentity::from_seeds([7; 32], [8; 32]).unwrap();
    let request = OfferRequest {
        thread_id: "thr_1",
        request_id: "req_1",
        kind: "login",
        delivery: None,
        canonical_origin: Some("https://example.com"),
        now_ms: NOW,
        ttl_ms: 60_000,
    };
    let (_key, offer) = issue_offer(&hub, &request).unwrap();
    for host_id in [hub.node_id(), text(&vector, "hostId")] {
        let mut json = offer_json(&vector);
        json["meta"]["hostId"] = json!(host_id);
        json["meta"]["expiresAt"] = json!(offer.meta.expires_at);
        json["meta"]["intakePub"] = json!(URL_SAFE_NO_PAD.encode(offer.meta.intake_pub));
        json["hostSignPub"] = json!(URL_SAFE_NO_PAD.encode(offer.host_sign_pub));
        json["hostSig"] = json!(URL_SAFE_NO_PAD.encode(offer.host_sig));
        let refused = verify_secret_offer(SecretOfferCheck {
            offer_json: json.to_string(),
            ..check(&vector)
        });
        assert_eq!(refused.err(), Some(SecretSealFfiError::WrongHost));
    }
}

#[test]
fn an_envelope_finishes_once_and_only_in_time_and_with_the_right_signature() {
    use SecretSealFfiError as E;
    let done = prepared(b"value");
    let signature = sign(&done.bytes_to_sign());
    assert!(done.finish(signature.clone(), NOW).is_ok());
    assert_eq!(done.finish(signature, NOW), Err(E::AlreadyFinished));

    let cancelled = prepared(b"value");
    cancelled.discard();
    let signature = sign(&cancelled.bytes_to_sign());
    assert_eq!(cancelled.finish(signature, NOW), Err(E::AlreadyFinished));

    let late = prepared(b"value");
    let signature = sign(&late.bytes_to_sign());
    let end = vector()["expiresAt"].as_i64().unwrap();
    assert_eq!(late.finish(signature, end), Err(E::Expired));

    for wrong in [Vec::new(), vec![0; 64], sign(b"something else")] {
        let envelope = prepared(b"value");
        assert_eq!(envelope.finish(wrong, NOW), Err(E::BadSignature));
    }
}

#[test]
fn no_error_shows_the_value() {
    let offer = verify_secret_offer(check(&vector())).unwrap();
    let canary = "canary-7f3a".repeat(8_000);
    let long = offer.prepare(
        "dev_1".into(),
        device().sign_pub().to_vec(),
        canary.as_bytes(),
    );
    let error = long.err().unwrap();
    assert_eq!(error, SecretSealFfiError::TooLong);
    assert!(!format!("{error} {error:?}").contains("canary"));
    let key = offer.prepare("dev_1".into(), vec![1; 31], b"value").err();
    assert_eq!(key, Some(SecretSealFfiError::BadKey));
    for broken in ["", "{}", "{\"canary\":1}"] {
        let refused = verify_secret_offer(SecretOfferCheck {
            offer_json: broken.into(),
            ..check(&vector())
        });
        assert_eq!(refused.err(), Some(SecretSealFfiError::Malformed));
    }
}

fn record(environment: &str, node: &str, noise: &str) -> MachineRecordKeys {
    MachineRecordKeys {
        environment_id: environment.into(),
        node_id: node.into(),
        noise_pub_b64: noise.into(),
    }
}

#[test]
fn only_a_checked_machine_with_unchanged_keys_is_pinned() {
    use MachinePinProvenance::{AccountAdded, DirectPaired, SasVerified};
    let pin = |provenance| MachinePin {
        environment_id: "env-b".into(),
        node_id: "node-b".into(),
        noise_pub_b64: "key-b".into(),
        provenance,
    };
    let target = || record("env-b", "node-b", "key-b");
    let hub = || Some(record("env-h", "node-h", "key-h"));
    assert!(machine_pin_is_valid(pin(DirectPaired), target(), hub()));
    assert!(machine_pin_is_valid(pin(SasVerified), target(), None));
    assert!(!machine_pin_is_valid(pin(AccountAdded), target(), hub()));
    for moved in [
        record("env-x", "node-b", "key-b"),
        record("env-b", "node-x", "key-b"),
        record("env-b", "node-b", "key-x"),
    ] {
        assert!(!machine_pin_is_valid(pin(DirectPaired), moved, hub()));
    }
    // The hub's own record under the target's id, or the target's id claimed by the hub.
    for same in [
        record("env-b", "node-h", "key-h"),
        record("env-h", "node-b", "key-h"),
        record("env-h", "node-h", "key-b"),
    ] {
        assert!(!machine_pin_is_valid(
            pin(DirectPaired),
            target(),
            Some(same)
        ));
    }
    let empty = MachinePin {
        environment_id: String::new(),
        node_id: String::new(),
        noise_pub_b64: String::new(),
        provenance: DirectPaired,
    };
    assert!(!machine_pin_is_valid(empty, record("", "", ""), None));
}

struct Checked {
    host: HostRun,
    opening: MachineCheckOpening,
    saved: MachineRecordKeys,
    phone: String,
}

fn started() -> Checked {
    let id = PenIdentity::from_seeds([1; 32], [2; 32]).unwrap();
    let phone = device();
    let keys = MachineKeys {
        sign_pub: *id.sign_pub(),
        noise_pub: *id.noise_pub(),
    };
    let (host, opening) = HostRun::start("run-1", keys, *phone.noise_pub()).unwrap();
    Checked {
        host,
        opening: MachineCheckOpening {
            run_id: opening.run_id,
            host_sign_pub_b64: URL_SAFE_NO_PAD.encode(opening.keys.sign_pub),
            host_noise_pub_b64: URL_SAFE_NO_PAD.encode(opening.keys.noise_pub),
            commit_b64: URL_SAFE_NO_PAD.encode(opening.commit),
        },
        saved: record("env-b", &id.node_id(), &id.noise_pub_b64()),
        phone: phone.noise_pub_b64(),
    }
}

#[test]
fn a_check_shows_the_hosts_digits_and_pins_the_saved_keys() {
    let Checked {
        host,
        opening,
        saved,
        phone,
    } = started();
    let session = saved.noise_pub_b64.clone();
    let run = start_machine_check(opening, saved.clone(), session, phone, NOW).unwrap();
    assert_eq!(run.run_id(), "run-1");
    let nonce: [u8; 32] = field(&run.phone_nonce_b64()).unwrap();
    let (number, shown) = host.reveal(&nonce).unwrap();
    let number = URL_SAFE_NO_PAD.encode(number);
    assert_eq!(run.code(number.clone(), NOW + 1).unwrap(), shown);
    let pin = run.confirmed(number.clone(), NOW + 1).unwrap();
    assert_eq!(pin.provenance, MachinePinProvenance::SasVerified);
    assert!(machine_pin_is_valid(pin, saved, None));

    let wrong = URL_SAFE_NO_PAD.encode([7; 32]);
    assert_eq!(
        run.confirmed(wrong, NOW),
        Err(MachineCheckFfiError::BadCommit)
    );
    for late in [NOW + MACHINE_CHECK_TTL_MS + 1, NOW - 1] {
        let ended = run.confirmed(number.clone(), late);
        assert_eq!(ended, Err(MachineCheckFfiError::Expired));
    }
}

#[test]
fn a_check_refuses_other_keys_than_the_saved_ones() {
    let other = PenIdentity::from_seeds([7; 32], [8; 32]).unwrap();
    let start = |change: fn(&mut Checked, &PenIdentity), session: Option<String>| {
        let mut checked = started();
        change(&mut checked, &other);
        let session = session.unwrap_or_else(|| checked.saved.noise_pub_b64.clone());
        start_machine_check(checked.opening, checked.saved, session, checked.phone, NOW).err()
    };
    let refused = Some(MachineCheckFfiError::OtherMachine);
    assert_eq!(start(|_, _| {}, None), None);
    assert_eq!(start(|_, _| {}, Some(other.noise_pub_b64())), refused);
    assert_eq!(start(|c, o| c.saved.node_id = o.node_id(), None), refused);
    let swap_noise =
        |c: &mut Checked, o: &PenIdentity| c.opening.host_noise_pub_b64 = o.noise_pub_b64();
    assert_eq!(start(swap_noise, None), refused);
    let swap_sign =
        |c: &mut Checked, o: &PenIdentity| c.opening.host_sign_pub_b64 = o.sign_pub_b64();
    assert_eq!(start(swap_sign, None), refused);
}
