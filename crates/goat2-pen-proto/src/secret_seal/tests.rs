use super::*;

const NOW: i64 = 1_797_900_000_000;
const CANARY: &[u8] = b"canary-7f3a-value";

type MetaChange = (&'static str, fn(&mut Meta));
type EnvelopeChange = (&'static str, Box<dyn Fn(&mut Envelope)>);

fn host() -> PenIdentity {
    PenIdentity::from_seeds([1; 32], [2; 32]).unwrap()
}

fn device() -> PenIdentity {
    PenIdentity::from_seeds([3; 32], [4; 32]).unwrap()
}

fn request() -> OfferRequest<'static> {
    OfferRequest {
        thread_id: "thr_1",
        request_id: "req_1",
        kind: "login",
        delivery: None,
        canonical_origin: Some("https://example.com"),
        now_ms: NOW,
        ttl_ms: MAX_TTL_MS,
    }
}

fn expected(host_id: &str) -> Expected<'_> {
    Expected {
        host_id,
        thread_id: "thr_1",
        request_id: "req_1",
        kind: "login",
        delivery: None,
        canonical_origin: Some("https://example.com"),
        now_ms: NOW,
    }
}

fn sign_with(id: &PenIdentity) -> impl FnOnce(&[u8]) -> Result<[u8; 64], SealError> + '_ {
    |bytes| Ok(id.sign_ed25519(bytes)?)
}

fn offered() -> (IntakeKey, VerifiedOffer) {
    let (key, offer) = issue_offer(&host(), &request()).unwrap();
    (
        key,
        verify_offer(offer, &expected(&host().node_id())).unwrap(),
    )
}

fn sealed(offer: &VerifiedOffer, plain: &[u8]) -> Envelope {
    let device = device();
    seal(offer, "dev_1", device.sign_pub(), plain, sign_with(&device)).unwrap()
}

fn resigned(mut envelope: Envelope) -> Envelope {
    envelope.device_sig = device()
        .sign_ed25519(&device_bytes(&envelope).unwrap())
        .unwrap();
    envelope
}

/// Every way to change one field of the metadata.
fn meta_changes() -> Vec<MetaChange> {
    vec![
        ("version", |m| m.version = 2),
        ("suite", |m| m.suite.push('x')),
        ("host_id", |m| m.host_id = device().node_id()),
        ("thread_id", |m| m.thread_id = "thr_2".into()),
        ("request_id", |m| m.request_id = "req_2".into()),
        ("kind", |m| m.kind = "secret".into()),
        ("delivery", |m| m.delivery = Some("file".into())),
        ("canonical_origin", |m| {
            m.canonical_origin = Some("https://example.org".into())
        }),
        ("no origin", |m| m.canonical_origin = None),
        ("expires_at", |m| m.expires_at -= 1),
        ("intake_pub", |m| m.intake_pub = *device().noise_pub()),
    ]
}

#[test]
fn a_sealed_value_opens_only_with_its_key() {
    let (key, offer) = offered();
    let envelope = verify_envelope(sealed(&offer, CANARY), device().sign_pub()).unwrap();
    assert_eq!(open(key, &envelope).unwrap().as_slice(), CANARY);

    let (other_key, _) = offered();
    assert_eq!(
        open(other_key, &envelope).unwrap_err(),
        SealError::WrongRequest
    );
}

#[test]
fn every_offer_field_is_signed_and_compared() {
    let host_id = host().node_id();
    for (name, change) in meta_changes() {
        let (_, mut offer) = issue_offer(&host(), &request()).unwrap();
        change(&mut offer.meta);
        assert!(
            verify_offer(offer.clone(), &expected(&host_id)).is_err(),
            "{name} unsigned"
        );
        if name == "version" || name == "suite" || name == "expires_at" || name == "intake_pub" {
            continue;
        }
        // Signed by the right host, so only the comparison with the shown request can refuse it.
        offer.host_sig = host()
            .sign_ed25519(&offer_bytes(&offer.meta).unwrap())
            .unwrap();
        let refused = verify_offer(offer, &expected(&host_id)).unwrap_err();
        let want = if name == "host_id" {
            SealError::WrongHost
        } else {
            SealError::WrongRequest
        };
        assert_eq!(refused, want, "{name} signed");
    }
}

#[test]
fn an_offer_must_come_from_the_pinned_host() {
    let (_, offer) = issue_offer(&device(), &request()).unwrap();
    let pinned = host().node_id();
    assert_eq!(
        verify_offer(offer.clone(), &expected(&pinned)).unwrap_err(),
        SealError::WrongHost
    );
    let mut renamed = offer;
    renamed.meta.host_id.clone_from(&pinned);
    renamed.host_sig = device()
        .sign_ed25519(&offer_bytes(&renamed.meta).unwrap())
        .unwrap();
    assert_eq!(
        verify_offer(renamed, &expected(&pinned)).unwrap_err(),
        SealError::WrongHost
    );
}

#[test]
fn an_offer_lives_for_a_limited_time() {
    let host_id = host().node_id();
    let (_, offer) = issue_offer(&host(), &request()).unwrap();
    let at = |now_ms| {
        verify_offer(
            offer.clone(),
            &Expected {
                now_ms,
                ..expected(&host_id)
            },
        )
        .map(|_| ())
    };
    assert_eq!(at(NOW + MAX_TTL_MS - 1), Ok(()));
    assert_eq!(at(NOW + MAX_TTL_MS), Err(SealError::Expired));
    assert_eq!(at(NOW - CLOCK_ALLOWANCE_MS), Ok(()));
    assert_eq!(
        at(NOW - CLOCK_ALLOWANCE_MS - 1),
        Err(SealError::LifetimeTooLong)
    );
    for ttl_ms in [i64::MIN, 0, MAX_TTL_MS + 1] {
        let refused = issue_offer(
            &host(),
            &OfferRequest {
                ttl_ms,
                ..request()
            },
        )
        .unwrap_err();
        assert_eq!(refused, SealError::LifetimeTooLong);
    }
}

#[test]
fn every_envelope_field_is_signed_and_bound_to_the_key() {
    let mut changes: Vec<EnvelopeChange> = meta_changes()
        .into_iter()
        .map(|(name, change)| {
            let change: Box<dyn Fn(&mut Envelope)> = Box::new(move |e| change(&mut e.meta));
            (name, change)
        })
        .collect();
    changes.push(("device_id", Box::new(|e| e.device_id = "dev_2".into())));
    changes.push((
        "ephemeral_pub",
        Box::new(|e| e.ephemeral_pub = *device().noise_pub()),
    ));
    changes.push(("nonce", Box::new(|e| e.nonce[0] ^= 1)));
    changes.push(("ciphertext", Box::new(|e| e.ciphertext[0] ^= 1)));
    changes.push(("tag", Box::new(|e| *e.ciphertext.last_mut().unwrap() ^= 1)));
    for (name, change) in changes {
        let (key, offer) = offered();
        let mut envelope = sealed(&offer, CANARY);
        change(&mut envelope);
        assert!(
            verify_envelope(envelope.clone(), device().sign_pub()).is_err(),
            "{name} unsigned"
        );
        // A device that signs the change itself still cannot make it open.
        if let Ok(verified) = verify_envelope(resigned(envelope), device().sign_pub()) {
            assert!(open(key, &verified).is_err(), "{name} signed");
        }
    }
}

#[test]
fn only_the_registered_device_key_is_accepted() {
    let (_, offer) = offered();
    let envelope = sealed(&offer, CANARY);
    assert_eq!(
        verify_envelope(envelope.clone(), host().sign_pub()).unwrap_err(),
        SealError::BadKey
    );
    let mut claimed = envelope;
    claimed.device_key_id = device_key_id(host().sign_pub());
    assert_eq!(
        verify_envelope(claimed, host().sign_pub()).unwrap_err(),
        SealError::BadSignature
    );
}

#[test]
fn a_signer_that_signs_other_bytes_or_refuses_gives_no_envelope() {
    let (_, offer) = offered();
    let device = device();
    let altered = seal(&offer, "dev_1", device.sign_pub(), CANARY, |bytes| {
        let mut other = bytes.to_vec();
        other[0] ^= 1;
        Ok(device.sign_ed25519(&other)?)
    });
    assert_eq!(altered.unwrap_err(), SealError::BadSignature);
    let refused = seal(&offer, "dev_1", device.sign_pub(), CANARY, |_| {
        Err(SealError::SigningRefused)
    });
    assert_eq!(refused.unwrap_err(), SealError::SigningRefused);
}

#[test]
fn length_shows_only_the_bucket() {
    let (_, offer) = offered();
    for (len, bucket) in [
        (0, 256),
        (1, 256),
        (252, 256),
        (253, 1024),
        (1020, 1024),
        (1021, 4096),
        (65_532, 65_536),
    ] {
        let plain = vec![7u8; len];
        assert_eq!(
            sealed(&offer, &plain).ciphertext.len(),
            bucket + TAG_BYTES,
            "{len}"
        );
        assert_eq!(
            unpad(&pad(&plain).unwrap()).unwrap().as_slice(),
            plain,
            "{len}"
        );
    }
    let device = device();
    let too_long = seal(
        &offer,
        "dev_1",
        device.sign_pub(),
        &[7; MAX_PLAIN_BYTES + 1],
        sign_with(&device),
    );
    assert_eq!(too_long.unwrap_err(), SealError::TooLong);
}

#[test]
fn padding_must_be_exact() {
    let good = pad(CANARY).unwrap();
    let cases: [(&str, Vec<u8>); 6] = [
        ("empty", Vec::new()),
        ("no bucket", good[..255].to_vec()),
        ("nonzero padding", {
            let mut p = good.to_vec();
            p[255] = 1;
            p
        }),
        ("length past the end", {
            let mut p = good.to_vec();
            p[..4].copy_from_slice(&253u32.to_be_bytes());
            p
        }),
        ("largest length", {
            let mut p = good.to_vec();
            p[..4].copy_from_slice(&u32::MAX.to_be_bytes());
            p
        }),
        ("larger bucket than needed", {
            let mut p = good.to_vec();
            p.resize(1024, 0);
            p
        }),
    ];
    for (name, padded) in cases {
        assert_eq!(unpad(&padded).unwrap_err(), SealError::Malformed, "{name}");
    }
}

#[test]
fn absent_empty_and_shifted_fields_have_different_bytes() {
    let (_, offer) = issue_offer(&host(), &request()).unwrap();
    let bytes = |change: fn(&mut Meta)| {
        let mut meta = offer.meta.clone();
        change(&mut meta);
        offer_bytes(&meta).unwrap()
    };
    assert_ne!(
        bytes(|m| m.canonical_origin = None),
        bytes(|m| m.canonical_origin = Some(String::new()))
    );
    assert_ne!(
        bytes(|m| {
            m.thread_id = "ab".into();
            m.request_id = "c".into();
        }),
        bytes(|m| {
            m.thread_id = "a".into();
            m.request_id = "bc".into();
        }),
    );
    assert_ne!(
        bytes(|m| {
            m.delivery = Some("x".into());
            m.canonical_origin = None;
        }),
        bytes(|m| {
            m.delivery = None;
            m.canonical_origin = Some("x".into());
        }),
    );
}

#[test]
fn nothing_printed_shows_a_key_or_value() {
    let (key, offer) = offered();
    let secret = format!("{:?}", key.secret);
    let envelope = sealed(&offer, CANARY);
    let cipher = format!("{:?}", &envelope.ciphertext[..8]);
    let printed = format!("{key:?} {offer:?} {envelope:?}");
    for hidden in [secret.as_str(), cipher.trim_matches(['[', ']']), "canary"] {
        assert!(!printed.contains(hidden));
    }
    assert!(printed.contains("req_1"));
}

#[test]
fn errors_have_fixed_text() {
    let (key, offer) = offered();
    let mut envelope = sealed(&offer, CANARY);
    envelope.ciphertext[0] ^= 1;
    let verified = verify_envelope(resigned(envelope), device().sign_pub()).unwrap();
    let error = open(key, &verified).unwrap_err();
    assert_eq!(error.to_string(), "secret envelope: decryption failed");
}

/// The bytes other implementations must reproduce. scripts in other languages read the same file.
#[test]
fn the_fixed_vector_matches_byte_for_byte() {
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let (host, device) = (host(), device());
    let (key, offer) = issue_offer_with(&host, &request(), &[5; 32]).unwrap();
    let offer_signed = offer_bytes(&offer.meta).unwrap();
    let host_sig = offer.host_sig;
    let verified = verify_offer(offer, &expected(&host.node_id())).unwrap();
    let prepared = prepare_fixed(
        &verified,
        "dev_1",
        device.sign_pub(),
        b"correct horse",
        &[6; 32],
        [7; 12],
    )
    .unwrap();
    let signature = device.sign_ed25519(prepared.bytes_to_sign()).unwrap();
    let envelope = prepared.finish(signature, NOW).unwrap();
    let made = serde_json::json!({
        "suite": SUITE_V1,
        "hostSignSeed": hex(&[1; 32]),
        "hostSignPub": hex(host.sign_pub()),
        "hostId": host.node_id(),
        "deviceSignSeed": hex(&[3; 32]),
        "deviceSignPub": hex(device.sign_pub()),
        "deviceId": "dev_1",
        "deviceKeyId": hex(&envelope.device_key_id),
        "threadId": "thr_1",
        "requestId": "req_1",
        "kind": "login",
        "delivery": null,
        "canonicalOrigin": "https://example.com",
        "expiresAt": envelope.meta.expires_at,
        "intakeSecret": hex(&[5; 32]),
        "intakePub": hex(&envelope.meta.intake_pub),
        "ephemeralSecret": hex(&[6; 32]),
        "ephemeralPub": hex(&envelope.ephemeral_pub),
        "nonce": hex(&envelope.nonce),
        "plain": "correct horse",
        "offerBytes": hex(&offer_signed),
        "hostSig": hex(&host_sig),
        "keyInfoBytes": hex(&bound_bytes(PURPOSE_KEY, &envelope).unwrap()),
        "aeadBytes": hex(&bound_bytes(PURPOSE_AEAD, &envelope).unwrap()),
        "ciphertext": hex(&envelope.ciphertext),
        "deviceBytes": hex(&device_bytes(&envelope).unwrap()),
        "deviceSig": hex(&envelope.device_sig),
    });
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/secret_seal/vector_v1.json"
    );
    if std::env::var_os("GOAT2_SEAL_VECTOR_BLESS").is_some() {
        std::fs::write(path, serde_json::to_string_pretty(&made).unwrap() + "\n").unwrap();
    }
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(made, saved);
    let opened = open(key, &verify_envelope(envelope, device.sign_pub()).unwrap()).unwrap();
    assert_eq!(opened.as_slice(), b"correct horse");
}
