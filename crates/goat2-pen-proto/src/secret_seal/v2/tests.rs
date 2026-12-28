use super::*;
use crate::secret_seal as v1;

const NOW: i64 = 1_797_900_000_000;
const TTL: i64 = v1::MAX_TTL_MS;
const CANARY: &[u8] = b"canary-7f3a-value";
const BOOT: [u8; 16] = [9; 16];

type Change = (&'static str, fn(&mut Meta));
type EnvelopeChange = fn(&mut Envelope);

fn host() -> PenIdentity {
    PenIdentity::from_seeds([1; 32], [2; 32]).unwrap()
}

fn device() -> PenIdentity {
    PenIdentity::from_seeds([3; 32], [4; 32]).unwrap()
}

fn provider() -> Sink {
    Sink::ProviderCredential {
        instance_id: "codex-2".into(),
        flow_id: "flow_1".into(),
        interaction_id: "int_1".into(),
        field: "api_key".into(),
        destination_origin: "https://api.example.com".into(),
    }
}

fn mcp() -> Sink {
    Sink::McpEnvSecret {
        server_id: "github".into(),
        env_key: "GITHUB_TOKEN".into(),
        executable_sha256: [21; 32],
        argv_sha256: [22; 32],
    }
}

fn oauth() -> Sink {
    Sink::OAuthCallback {
        flow_id: "flow_1".into(),
        state_hash: [23; 32],
        redirect_uri: "https://example.com/callback".into(),
    }
}

fn binding(sink: Sink) -> Binding {
    Binding {
        offer_id: "offer_1".into(),
        approval_offer_hash: [7; 32],
        sink,
        config_revision: 41,
        durability: Durability::Once,
        allowed_callers: AllowedCallers::NamedBots(vec!["bot_1".into(), "bot_2".into()]),
    }
}

fn offered(sink: Sink) -> (IntakeKey, VerifiedOffer) {
    let binding = binding(sink);
    let (key, offer) = issue_offer(&host(), binding.clone(), BOOT, NOW, TTL).unwrap();
    let offer = verify_offer(offer, &host().node_id(), &binding).unwrap();
    (key, offer)
}

fn sealed(offer: &VerifiedOffer) -> Envelope {
    let prepared = prepare(offer, "dev_1", device().sign_pub(), CANARY).unwrap();
    let signature = device().sign_ed25519(prepared.bytes_to_sign()).unwrap();
    prepared.finish(signature).unwrap()
}

fn resigned(mut envelope: Envelope) -> Envelope {
    let signed = device_bytes(&envelope).unwrap();
    envelope.device_sig = device().sign_ed25519(signed.bytes()).unwrap();
    envelope
}

/// One changed bit or word in every field of the metadata, with the sink it applies to.
fn changes() -> Vec<(Sink, Change)> {
    let mut all: Vec<(Sink, Change)> = vec![
        (
            provider(),
            ("destination_origin", |m| {
                let Sink::ProviderCredential {
                    destination_origin, ..
                } = &mut m.binding.sink
                else {
                    unreachable!()
                };
                // One bit: "m" becomes "l".
                *destination_origin = "https://api.example.col".into();
            }),
        ),
        (
            provider(),
            ("sink field", |m| {
                let Sink::ProviderCredential { field, .. } = &mut m.binding.sink else {
                    unreachable!()
                };
                field.push('2');
            }),
        ),
        (
            mcp(),
            ("executable_sha256", |m| {
                let Sink::McpEnvSecret {
                    executable_sha256, ..
                } = &mut m.binding.sink
                else {
                    unreachable!()
                };
                executable_sha256[31] ^= 1;
            }),
        ),
        (
            mcp(),
            ("argv_sha256", |m| {
                let Sink::McpEnvSecret { argv_sha256, .. } = &mut m.binding.sink else {
                    unreachable!()
                };
                argv_sha256[0] ^= 1;
            }),
        ),
        (
            mcp(),
            ("env_key", |m| {
                let Sink::McpEnvSecret { env_key, .. } = &mut m.binding.sink else {
                    unreachable!()
                };
                *env_key = "LD_PRELOAD".into();
            }),
        ),
        (
            oauth(),
            ("state_hash", |m| {
                let Sink::OAuthCallback { state_hash, .. } = &mut m.binding.sink else {
                    unreachable!()
                };
                state_hash[5] ^= 128;
            }),
        ),
        (
            oauth(),
            ("redirect_uri", |m| {
                let Sink::OAuthCallback { redirect_uri, .. } = &mut m.binding.sink else {
                    unreachable!()
                };
                redirect_uri.push('/');
            }),
        ),
    ];
    let general: Vec<Change> = vec![
        ("version", |m| m.version = 1),
        ("suite", |m| m.suite.push('x')),
        ("host_id", |m| m.host_id = device().node_id()),
        ("offer_id", |m| m.binding.offer_id = "offer_2".into()),
        ("approval_offer_hash", |m| {
            m.binding.approval_offer_hash[0] ^= 1
        }),
        ("sink kind", |m| m.binding.sink = mcp()),
        ("config_revision", |m| m.binding.config_revision ^= 1),
        ("durability", |m| m.binding.durability = Durability::Keep),
        ("allowed_callers", |m| {
            m.binding.allowed_callers = AllowedCallers::PersonStarted
        }),
        ("named bot", |m| {
            m.binding.allowed_callers = AllowedCallers::NamedBots(vec!["bot_1bot_2".into()])
        }),
        ("nonce", |m| m.nonce[15] ^= 1),
        ("boot_id", |m| m.boot_id[0] ^= 1),
        ("expires_at_ms", |m| m.expires_at_ms ^= 1),
        ("intake_pub", |m| m.intake_pub = *device().noise_pub()),
    ];
    all.extend(general.into_iter().map(|change| (provider(), change)));
    all
}

#[test]
fn a_sealed_value_opens_only_with_its_key() {
    for sink in [provider(), mcp(), oauth()] {
        let (key, offer) = offered(sink.clone());
        let envelope = verify_envelope(sealed(&offer), device().sign_pub()).unwrap();
        assert_eq!(open(key, &envelope).unwrap().as_slice(), CANARY);
        // The same approval again has another nonce and key.
        let (other, _) = offered(sink);
        assert_eq!(open(other, &envelope).unwrap_err(), SealError::WrongRequest);
    }
}

#[test]
fn a_changed_envelope_fails_before_it_is_decrypted() {
    for (sink, (name, change)) in changes() {
        let (key, offer) = offered(sink);
        let mut envelope = sealed(&offer);
        change(&mut envelope.meta);
        assert!(
            verify_envelope(envelope.clone(), device().sign_pub()).is_err(),
            "{name} unsigned"
        );
        // The device signs the change itself. The key was made for another offer, so nothing is decrypted.
        if let Ok(verified) = verify_envelope(resigned(envelope), device().sign_pub()) {
            assert_eq!(
                open(key, &verified).unwrap_err(),
                SealError::WrongRequest,
                "{name} signed"
            );
        }
    }
}

/// The two checks above are taken away, so only the key derivation and the AEAD data can notice.
#[test]
fn the_encryption_itself_covers_every_field() {
    for (sink, (name, change)) in changes() {
        let (mut key, offer) = offered(sink);
        let mut envelope = sealed(&offer);
        change(&mut envelope.meta);
        key.meta = envelope.meta.clone();
        let refused = open(key, &VerifiedEnvelope(envelope)).unwrap_err();
        assert_eq!(refused, SealError::Decrypt, "{name}");
    }
}

/// The AEAD data alone, with the right key.
#[test]
fn the_aead_data_covers_every_field() {
    for (sink, (name, change)) in changes() {
        let (key, offer) = offered(sink);
        let envelope = sealed(&offer);
        let shared = x25519_dh(&key.secret, &envelope.ephemeral_pub).unwrap();
        let message_key = message_key(&shared, &envelope).unwrap();
        let mut changed = envelope.clone();
        change(&mut changed.meta);
        let data = bound_bytes(PURPOSE_AEAD, &changed).unwrap();
        let opened = decrypt(
            &message_key,
            envelope.nonce,
            data.bytes(),
            &envelope.ciphertext,
        );
        assert_eq!(opened.unwrap_err(), SealError::Decrypt, "{name}");
    }
}

#[test]
fn a_changed_offer_is_never_sealed_to() {
    let host_id = host().node_id();
    for (sink, (name, change)) in changes() {
        let binding = binding(sink);
        let (_, mut offer) = issue_offer(&host(), binding.clone(), BOOT, NOW, TTL).unwrap();
        change(&mut offer.meta);
        assert!(
            verify_offer(offer.clone(), &host_id, &binding).is_err(),
            "{name} unsigned"
        );
        let approved = offer.meta.binding == binding;
        // The right host signs it, but it is not what the person approved.
        offer.host_sig = host()
            .sign_ed25519(offer_bytes(&offer.meta).unwrap().bytes())
            .unwrap();
        if !approved {
            let refused = verify_offer(offer, &host_id, &binding).unwrap_err();
            assert_eq!(refused, SealError::WrongRequest, "{name} signed");
        }
    }
}

#[test]
fn an_offer_must_come_from_the_pinned_host() {
    let binding = binding(provider());
    let (_, offer) = issue_offer(&device(), binding.clone(), BOOT, NOW, TTL).unwrap();
    let pinned = host().node_id();
    let refused = verify_offer(offer.clone(), &pinned, &binding).unwrap_err();
    assert_eq!(refused, SealError::WrongHost);
    let mut renamed = offer;
    renamed.meta.host_id.clone_from(&pinned);
    let refused = verify_offer(renamed, &pinned, &binding).unwrap_err();
    assert_eq!(refused, SealError::WrongHost);
}

#[test]
fn device_and_ciphertext_are_covered() {
    let changes: [(&str, EnvelopeChange); 5] = [
        ("device_id", |e| e.device_id = "dev_2".into()),
        ("ephemeral_pub", |e| e.ephemeral_pub = *device().noise_pub()),
        ("nonce", |e| e.nonce[0] ^= 1),
        ("ciphertext", |e| e.ciphertext[0] ^= 1),
        ("tag", |e| *e.ciphertext.last_mut().unwrap() ^= 1),
    ];
    for (name, change) in changes {
        let (key, offer) = offered(provider());
        let mut envelope = sealed(&offer);
        change(&mut envelope);
        let refused = verify_envelope(envelope.clone(), device().sign_pub()).unwrap_err();
        assert_eq!(refused, SealError::BadSignature, "{name}");
        let verified = verify_envelope(resigned(envelope), device().sign_pub()).unwrap();
        assert_eq!(
            open(key, &verified).unwrap_err(),
            SealError::Decrypt,
            "{name}"
        );
    }
    let (_, offer) = offered(provider());
    let refused = verify_envelope(sealed(&offer), host().sign_pub()).unwrap_err();
    assert_eq!(refused, SealError::BadKey);
}

#[test]
fn a_signature_over_other_bytes_gives_no_envelope() {
    let (_, offer) = offered(provider());
    let prepared = prepare(&offer, "dev_1", device().sign_pub(), CANARY).unwrap();
    let other = device().sign_ed25519(b"other").unwrap();
    assert_eq!(prepared.finish(other).unwrap_err(), SealError::BadSignature);
}

#[test]
fn a_host_never_offers_for_longer_than_allowed() {
    for ttl_ms in [i64::MIN, 0, TTL + 1] {
        let refused = issue_offer(&host(), binding(provider()), BOOT, NOW, ttl_ms);
        assert_eq!(refused.unwrap_err(), SealError::LifetimeTooLong);
    }
}

#[test]
fn different_sinks_and_callers_have_different_bytes() {
    let all = [
        AllowedCallers::PersonStarted,
        AllowedCallers::NamedBots(vec!["ab".into(), "c".into()]),
        AllowedCallers::NamedBots(vec!["a".into(), "bc".into()]),
        AllowedCallers::NamedBots(vec!["abc".into()]),
        AllowedCallers::NamedBots(vec!["person_started".into()]),
    ];
    let bytes: std::collections::BTreeSet<Vec<u8>> = all
        .iter()
        .map(|callers| callers.bytes().unwrap().bytes().to_vec())
        .collect();
    assert_eq!(bytes.len(), all.len());

    let fill = |origin: &str, hint: &str| Sink::BrowserFill {
        origin: origin.into(),
        field_hint: hint.into(),
    };
    let sinks = [
        fill("ab", "c"),
        fill("a", "bc"),
        fill("abc", ""),
        Sink::ConnectorSecret {
            connector_id: "ab".into(),
            field: "c".into(),
            destination_origin: String::new(),
        },
    ];
    let bytes: std::collections::BTreeSet<Vec<u8>> = sinks
        .iter()
        .map(|sink| sink.bytes().unwrap().bytes().to_vec())
        .collect();
    assert_eq!(bytes.len(), sinks.len());
}

/// A signature made for one version never counts for the other, also when the version field is changed.
#[test]
fn the_versions_share_no_purpose() {
    let theirs = [
        v1::PURPOSE_OFFER,
        v1::PURPOSE_KEY,
        v1::PURPOSE_AEAD,
        v1::PURPOSE_DEVICE,
    ];
    let ours = [PURPOSE_OFFER, PURPOSE_KEY, PURPOSE_AEAD, PURPOSE_DEVICE];
    assert!(ours.iter().all(|purpose| !theirs.contains(purpose)));
    assert_ne!(VERSION, v1::VERSION);
}

#[test]
fn nothing_printed_shows_a_key_or_value() {
    let (key, offer) = offered(oauth());
    let secret = format!("{:?}", **key.secret);
    let prepared = prepare(&offer, "dev_1", device().sign_pub(), CANARY).unwrap();
    let envelope = sealed(&offer);
    let cipher = format!("{:?}", &envelope.ciphertext[..8]);
    let mut printed = format!("{key:?} {offer:?} {prepared:?} {envelope:?}");
    printed += &format!(
        "{:?}",
        verify_envelope(envelope, device().sign_pub()).unwrap()
    );
    let hidden = [
        secret.trim_matches(['[', ']']),
        cipher.trim_matches(['[', ']']),
        "canary",
        "example.com",
    ];
    for hidden in hidden {
        assert!(!printed.contains(hidden));
    }
    assert!(printed.contains("offer_1"));
}

/// The bytes other implementations must reproduce.
#[test]
fn the_fixed_vector_matches_byte_for_byte() {
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let made: Vec<_> = [
        ("provider_credential", provider()),
        ("mcp_env_secret", mcp()),
        ("oauth_callback", oauth()),
    ]
    .into_iter()
    .map(|(name, sink)| {
        let binding = binding(sink);
        let (key, offer) = issue_offer_with(
            &host(),
            binding.clone(),
            ([8; 16], BOOT),
            NOW + TTL,
            &[5; 32],
        )
        .unwrap();
        let offer_signed = offer_bytes(&offer.meta).unwrap();
        let host_sig = offer.host_sig;
        let verified = verify_offer(offer, &host().node_id(), &binding).unwrap();
        let prepared = prepare_with(
            &verified,
            "dev_1",
            device().sign_pub(),
            b"correct horse",
            &[6; 32],
            [7; 12],
        )
        .unwrap();
        let signature = device().sign_ed25519(prepared.bytes_to_sign()).unwrap();
        let envelope = prepared.finish(signature).unwrap();
        let vector = serde_json::json!({
            "sink": name,
            "offerBytes": hex(offer_signed.bytes()),
            "hostSig": hex(&host_sig),
            "keyInfoBytes": hex(bound_bytes(PURPOSE_KEY, &envelope).unwrap().bytes()),
            "aeadBytes": hex(bound_bytes(PURPOSE_AEAD, &envelope).unwrap().bytes()),
            "ciphertext": hex(&envelope.ciphertext),
            "deviceSig": hex(&envelope.device_sig),
        });
        let opened = open(
            key,
            &verify_envelope(envelope, device().sign_pub()).unwrap(),
        );
        assert_eq!(opened.unwrap().as_slice(), b"correct horse");
        vector
    })
    .collect();
    let made = serde_json::Value::Array(made);
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/secret_seal/vector_v2.json"
    );
    if std::env::var_os("GOAT2_SEAL_VECTOR_BLESS").is_some() {
        std::fs::write(path, serde_json::to_string_pretty(&made).unwrap() + "\n").unwrap();
    }
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(made, saved);
}
