use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};

use goat2_contracts::{SealedSecretEnvelope, SecretRouteTrustKind as Kind};
use goat2_pen_proto::identity::PenIdentity;
use serde_json::{Value, json};

use super::*;
use crate::secret_intake::RevokedSource;
use crate::secret_intake::tests::{NOW, answer_from_phone_3, intake, person, phone, sign_pub};
use crate::secret_route;

const VALUE: &[u8] = b"canary-7f3a-value";
const DAY: i64 = 24 * 60 * 60 * 1000;

fn binding(offer_id: &str) -> Binding {
    Binding {
        offer_id: offer_id.into(),
        approval_offer_hash: [7; 32],
        sink: Sink::ProviderCredential {
            instance_id: "codex-2".into(),
            flow_id: "flow_1".into(),
            interaction_id: "int_1".into(),
            field: "api_key".into(),
            destination_origin: "https://api.example.com".into(),
        },
        config_revision: 41,
        durability: Durability::Once,
        allowed_callers: AllowedCallers::PersonStarted,
    }
}

fn with_sink(offer_id: &str, sink: Sink) -> Binding {
    Binding {
        sink,
        ..binding(offer_id)
    }
}

fn mcp(offer_id: &str) -> Binding {
    with_sink(
        offer_id,
        Sink::McpEnvSecret {
            server_id: "github".into(),
            env_key: "GITHUB_TOKEN".into(),
            executable_sha256: [21; 32],
            argv_sha256: [22; 32],
        },
    )
}

fn every_sink() -> Vec<Binding> {
    vec![
        binding("offer_provider"),
        mcp("offer_mcp"),
        with_sink(
            "offer_oauth",
            Sink::OAuthCallback {
                flow_id: "flow_1".into(),
                state_hash: [23; 32],
                redirect_uri: "https://example.com/callback".into(),
            },
        ),
        with_sink(
            "offer_connector",
            Sink::ConnectorSecret {
                connector_id: "slack".into(),
                field: "bot_token".into(),
                destination_origin: "https://slack.com".into(),
            },
        ),
        with_sink(
            "offer_browser",
            Sink::BrowserFill {
                origin: "http://localhost:3000".into(),
                field_hint: String::new(),
            },
        ),
    ]
}

fn route(kind: Kind, pen_lock_enabled: Option<bool>) -> SecretRouteTrust {
    SecretRouteTrust {
        kind,
        pen_lock_enabled,
        ..secret_route::sealed_through(None, "target")
    }
}

fn direct() -> SecretRouteTrust {
    secret_route::to_this_host(secret_route::Viewer::OtherDevice, "target")
}

/// What a device does with an offer for something its person approved.
fn sealed(
    offer: &SecretIntakeOfferV2,
    approved: &Binding,
    device_id: &str,
    device: &PenIdentity,
) -> SealedSecretEnvelopeV2 {
    let plain = Offer {
        meta: wire::plain_meta(&offer.meta).unwrap(),
        host_sign_pub: crate::secret_intake::wire::bytes(&offer.host_sign_pub).unwrap(),
        host_sig: crate::secret_intake::wire::bytes(&offer.host_sig).unwrap(),
    };
    let verified = v2::verify_offer(plain, &person(1).node_id(), approved).unwrap();
    let prepared = v2::prepare(&verified, device_id, device.sign_pub(), VALUE).unwrap();
    let signature = device.sign_ed25519(prepared.bytes_to_sign()).unwrap();
    let made = prepared.finish(signature).unwrap();
    serde_json::from_value(json!({
        "meta": offer.meta,
        "deviceId": made.device_id,
        "deviceKeyId": wire::text(made.device_key_id),
        "ephemeralPub": wire::text(made.ephemeral_pub),
        "nonce": wire::text(made.nonce),
        "ciphertext": wire::text(&made.ciphertext),
        "deviceSig": wire::text(made.device_sig),
    }))
    .unwrap()
}

/// The offer for phone_3 and its answer.
fn answered(host: &SecretIntake, binding: &Binding) -> SealedSecretEnvelopeV2 {
    let route = direct();
    let sender = BoundSender {
        ingress: phone("phone_3"),
        route: &route,
    };
    let offer = host.open_bound(binding, None, &sender, NOW).unwrap();
    sealed(&offer, binding, "phone_3", &person(3))
}

fn submission<'a>(
    envelope: &'a SealedSecretEnvelopeV2,
    current: &'a Binding,
) -> BoundSubmission<'a> {
    BoundSubmission {
        envelope,
        current,
        scope: "sink:codex-2",
    }
}

/// phone_3 submits, and commit counts its calls.
fn submit(
    host: &SecretIntake,
    envelope: &SealedSecretEnvelopeV2,
    current: &Binding,
    commits: &AtomicUsize,
) -> SecretEnvelopeReceipt {
    let route = direct();
    let sender = BoundSender {
        ingress: phone("phone_3"),
        route: &route,
    };
    host.submit_bound(&submission(envelope, current), &sender, NOW, |value| {
        assert_eq!(value.value, VALUE);
        assert_eq!(value.binding, current);
        commits.fetch_add(1, Ordering::SeqCst);
        Commit::Stored
    })
}

#[test]
fn every_kind_of_destination_gets_its_value_once_also_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let commits = AtomicUsize::new(0);
    let mut sent = Vec::new();
    for (n, binding) in every_sink().into_iter().enumerate() {
        let envelope = answered(&host, &binding);
        let receipt = submit(&host, &envelope, &binding, &commits);
        assert_eq!(receipt, SecretEnvelopeReceipt::Accepted);
        assert_eq!(commits.load(Ordering::SeqCst), n + 1);
        sent.push((binding, envelope));
    }
    let restarted = intake(dir.path());
    let route = direct();
    let sender = BoundSender {
        ingress: phone("phone_3"),
        route: &route,
    };
    for host in [&host, &restarted] {
        for (binding, envelope) in &sent {
            let receipt = submit(host, envelope, binding, &commits);
            assert_eq!(receipt, SecretEnvelopeReceipt::Rejected);
            let again = host.open_bound(binding, None, &sender, NOW);
            assert_eq!(again.unwrap_err(), IntakeError::AlreadyUsed);
        }
    }
    assert_eq!(commits.load(Ordering::SeqCst), sent.len());
}

#[test]
fn a_changed_envelope_is_refused_before_the_offer_is_used() {
    let other_key = "B".repeat(43);
    let cases: [(Binding, &str, Value); 13] = [
        (binding("a"), "/meta/approvalOfferHash", json!(other_key)),
        (
            binding("a"),
            "/meta/sink/destinationOrigin",
            json!("https://api.example.col"),
        ),
        (binding("a"), "/meta/sink/instanceId", json!("codex-3")),
        (mcp("a"), "/meta/sink/executableSha256", json!(other_key)),
        (mcp("a"), "/meta/sink/argvSha256", json!(other_key)),
        (mcp("a"), "/meta/sink/envKey", json!("LD_PRELOAD")),
        (binding("a"), "/meta/configRevision", json!(40)),
        (binding("a"), "/meta/durability", json!("keep")),
        (
            binding("a"),
            "/meta/allowedCallers",
            json!({"type": "named_bots", "botIds": ["bot_1"]}),
        ),
        (binding("a"), "/meta/nonce", json!("B".repeat(22))),
        (binding("a"), "/meta/bootId", json!("B".repeat(22))),
        (binding("a"), "/meta/expiresAtMs", json!(NOW + 1)),
        (binding("a"), "/meta/offerId", json!("b")),
    ];
    for (binding, path, value) in cases {
        let dir = tempfile::tempdir().unwrap();
        let host = intake(dir.path());
        let commits = AtomicUsize::new(0);
        let envelope = answered(&host, &binding);
        let mut changed = serde_json::to_value(&envelope).unwrap();
        *changed.pointer_mut(path).unwrap() = value;
        let changed: SealedSecretEnvelopeV2 = serde_json::from_value(changed).unwrap();
        // Also when this host would now offer exactly the changed binding.
        let as_changed = wire::plain_meta(&changed.meta).unwrap().binding;
        for current in [&binding, &as_changed] {
            let receipt = submit(&host, &changed, current, &commits);
            assert_eq!(receipt, SecretEnvelopeReceipt::Rejected, "{path}");
        }
        assert!(!host.ledger().unwrap().is_offer_used("a").unwrap());
        assert_eq!(commits.load(Ordering::SeqCst), 0, "{path}");
        let receipt = submit(&host, &envelope, &binding, &commits);
        assert_eq!(receipt, SecretEnvelopeReceipt::Accepted, "{path}");
    }
}

#[test]
fn a_config_change_after_the_approval_refuses_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let approved = mcp("offer_1");
    let envelope = answered(&host, &approved);
    let commits = AtomicUsize::new(0);
    let Sink::McpEnvSecret {
        server_id, env_key, ..
    } = approved.sink.clone()
    else {
        unreachable!()
    };
    let new_program = Sink::McpEnvSecret {
        server_id,
        env_key,
        executable_sha256: [99; 32],
        argv_sha256: [22; 32],
    };
    for now in [
        Binding {
            config_revision: 42,
            ..approved.clone()
        },
        with_sink("offer_1", new_program),
    ] {
        let receipt = submit(&host, &envelope, &now, &commits);
        assert_eq!(receipt, SecretEnvelopeReceipt::Rejected);
    }
    assert_eq!(commits.load(Ordering::SeqCst), 0);
}

#[test]
fn one_of_many_concurrent_answers_is_stored() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(intake(dir.path()));
    let envelope = Arc::new(answered(&host, &binding("offer_1")));
    let (barrier, commits) = (Arc::new(Barrier::new(32)), Arc::new(AtomicUsize::new(0)));
    let callers: Vec<_> = (0..32)
        .map(|_| {
            let (host, envelope) = (host.clone(), envelope.clone());
            let (barrier, commits) = (barrier.clone(), commits.clone());
            std::thread::spawn(move || {
                barrier.wait();
                submit(&host, &envelope, &binding("offer_1"), &commits)
            })
        })
        .collect();
    let receipts: Vec<_> = callers.into_iter().map(|c| c.join().unwrap()).collect();
    let accepted = receipts
        .iter()
        .filter(|receipt| **receipt == SecretEnvelopeReceipt::Accepted);
    assert_eq!(accepted.count(), 1);
    assert_eq!(commits.load(Ordering::SeqCst), 1);
}

#[test]
fn one_approval_is_used_by_one_device_only() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let (approved, route) = (binding("offer_1"), direct());
    let first = answered(&host, &approved);
    let other = BoundSender {
        ingress: phone("phone_4"),
        route: &route,
    };
    let offer = host.open_bound(&approved, None, &other, NOW).unwrap();
    let second = sealed(&offer, &approved, "phone_4", &person(4));
    let commits = AtomicUsize::new(0);
    // The envelope of one device from the connection of another.
    let stolen = host.submit_bound(&submission(&first, &approved), &other, NOW, |_| {
        Commit::Stored
    });
    assert_eq!(stolen, SecretEnvelopeReceipt::Rejected);
    let receipt = submit(&host, &first, &approved, &commits);
    assert_eq!(receipt, SecretEnvelopeReceipt::Accepted);
    let late = host.submit_bound(&submission(&second, &approved), &other, NOW, |_| {
        commits.fetch_add(1, Ordering::SeqCst);
        Commit::Stored
    });
    assert_eq!(late, SecretEnvelopeReceipt::Rejected);
    assert_eq!(commits.load(Ordering::SeqCst), 1);
}

/// The second host opens the same folder while the first one is still storing, as after a crash at that moment.
#[test]
fn a_commit_that_was_cut_off_is_unknown_and_never_repeated() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let (approved, route) = (binding("offer_1"), direct());
    let envelope = answered(&host, &approved);
    let sender = BoundSender {
        ingress: phone("phone_3"),
        route: &route,
    };
    let commits = AtomicUsize::new(0);
    host.submit_bound(&submission(&envelope, &approved), &sender, NOW, |_| {
        let restarted = intake(dir.path());
        for _ in 0..2 {
            let receipt = submit(&restarted, &envelope, &approved, &commits);
            assert_eq!(receipt, SecretEnvelopeReceipt::UnknownOutcome);
        }
        let again = restarted.open_bound(&approved, None, &sender, NOW);
        assert_eq!(again.unwrap_err(), IntakeError::AlreadyUsed);
        // Somebody else learns nothing about it.
        let other = BoundSender {
            ingress: phone("phone_4"),
            route: &route,
        };
        let mut theirs = serde_json::to_value(&envelope).unwrap();
        theirs["deviceId"] = json!("phone_4");
        let theirs = serde_json::from_value(theirs).unwrap();
        let receipt = restarted.submit_bound(&submission(&theirs, &approved), &other, NOW, |_| {
            Commit::Stored
        });
        assert_eq!(receipt, SecretEnvelopeReceipt::Rejected);
        Commit::Stored
    });
    assert_eq!(commits.load(Ordering::SeqCst), 0);
}

#[test]
fn a_commit_that_fails_says_only_what_is_certain() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let route = direct();
    let sender = BoundSender {
        ingress: phone("phone_3"),
        route: &route,
    };
    let cases: [(&str, fn() -> Commit, SecretEnvelopeReceipt); 3] = [
        (
            "refused",
            || Commit::Refused,
            SecretEnvelopeReceipt::Rejected,
        ),
        (
            "unknown",
            || Commit::Unknown,
            SecretEnvelopeReceipt::UnknownOutcome,
        ),
        (
            "panic",
            || panic!("the store failed"),
            SecretEnvelopeReceipt::UnknownOutcome,
        ),
    ];
    for (id, commit, expected) in cases {
        let approved = binding(id);
        let envelope = answered(&host, &approved);
        let submission = submission(&envelope, &approved);
        let first = host.submit_bound(&submission, &sender, NOW, |_| commit());
        assert_eq!(first, expected, "{id}");
        let commits = AtomicUsize::new(0);
        let again = submit(&host, &envelope, &approved, &commits);
        assert_eq!(again, expected, "{id}");
        assert_eq!(commits.load(Ordering::SeqCst), 0, "{id}");
    }
}

#[test]
fn nothing_is_decrypted_without_the_row_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let approved = binding("offer_1");
    let envelope = answered(&host, &approved);
    let commits = AtomicUsize::new(0);
    let pragma = |sql| host.ledger().unwrap().lock().execute_batch(sql).unwrap();
    pragma("PRAGMA query_only=ON");
    let receipt = submit(&host, &envelope, &approved, &commits);
    assert_eq!(receipt, SecretEnvelopeReceipt::Rejected);
    pragma("PRAGMA query_only=OFF");
    let receipt = submit(&host, &envelope, &approved, &commits);
    assert_eq!(receipt, SecretEnvelopeReceipt::Rejected);
    assert_eq!(commits.load(Ordering::SeqCst), 0);
}

#[test]
fn the_row_is_on_disk_before_the_value_is_handed_over() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let approved = binding("offer_1");
    let envelope = answered(&host, &approved);
    let route = direct();
    let sender = BoundSender {
        ingress: phone("phone_3"),
        route: &route,
    };
    let receipt = host.submit_bound(&submission(&envelope, &approved), &sender, NOW, |_| {
        let path = crate::secret_intake::BurnLedger::path(dir.path());
        let used: i64 = rusqlite::Connection::open(path)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM consumed", [], |row| row.get(0))
            .unwrap();
        assert_eq!(used, 1);
        Commit::Stored
    });
    assert_eq!(receipt, SecretEnvelopeReceipt::Accepted);
}

#[test]
fn only_direct_or_pen_locked_routes_are_taken() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let hub = person(8).node_id();
    let (hub_key, phone_key) = (sign_pub(&person(8)), sign_pub(&person(9)));
    let peer = |device_id, device_sign_pub| Ingress::Peer {
        node_id: &hub,
        proxied_hop: 0,
        device_id,
        device_sign_pub,
    };
    let own = phone("phone_3");
    let itself = peer(&hub, &hub_key);
    let forwarded = peer("hub_phone", &phone_key);
    let locks = [None, Some(false), Some(true)];
    let kinds = [
        Kind::Local,
        Kind::DirectEncrypted,
        Kind::DirectUnpinnedSas,
        Kind::PenRelaySealed,
        Kind::HubForwardedSealed,
        Kind::HubWebRelayed,
        Kind::Unverified,
        Kind::Unknown("carrier_pigeon".into()),
    ];
    let mut allowed = Vec::new();
    for (name, ingress) in [("own", own), ("itself", itself), ("forwarded", forwarded)] {
        for (kind, lock) in kinds
            .iter()
            .flat_map(|k| locks.map(|lock| (k.clone(), lock)))
        {
            let text = kind.as_str().to_owned();
            let route = route(kind, lock);
            let sender = BoundSender {
                ingress,
                route: &route,
            };
            match host.open_bound(&binding("offer_1"), None, &sender, NOW) {
                Ok(_) => allowed.push(format!("{name} {text} {lock:?}")),
                Err(error) => assert_eq!(error, IntakeError::RouteRefused),
            }
        }
    }
    assert_eq!(
        allowed,
        [
            "own direct_encrypted None",
            "own direct_encrypted Some(false)",
            "own direct_encrypted Some(true)",
            "own pen_relay_sealed Some(true)",
            "itself direct_encrypted None",
            "itself direct_encrypted Some(false)",
            "itself direct_encrypted Some(true)",
            "itself pen_relay_sealed Some(true)",
            "forwarded hub_forwarded_sealed Some(true)",
        ]
    );
}

#[test]
fn a_page_of_another_machine_cannot_submit_even_a_good_envelope() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let approved = binding("offer_1");
    let envelope = answered(&host, &approved);
    let commits = AtomicUsize::new(0);
    for lock in [None, Some(false), Some(true)] {
        let route = route(Kind::HubWebRelayed, lock);
        let sender = BoundSender {
            ingress: phone("phone_3"),
            route: &route,
        };
        let receipt = host.submit_bound(&submission(&envelope, &approved), &sender, NOW, |_| {
            commits.fetch_add(1, Ordering::SeqCst);
            Commit::Stored
        });
        assert_eq!(receipt, SecretEnvelopeReceipt::Rejected);
    }
    assert_eq!(commits.load(Ordering::SeqCst), 0);
    let receipt = submit(&host, &envelope, &approved, &commits);
    assert_eq!(receipt, SecretEnvelopeReceipt::Accepted, "still open");
}

#[test]
fn a_machine_that_speaks_for_itself_signs_with_its_own_key() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let node = person(8).node_id();
    let (own_key, other_key) = (sign_pub(&person(8)), sign_pub(&person(9)));
    let route = direct();
    let open = |device_sign_pub| {
        let ingress = Ingress::Peer {
            node_id: &node,
            proxied_hop: 0,
            device_id: &node,
            device_sign_pub,
        };
        let sender = BoundSender {
            ingress,
            route: &route,
        };
        host.open_bound(&binding("offer_1"), None, &sender, NOW)
            .map(|_| ())
    };
    assert_eq!(open(&other_key), Err(IntakeError::UnknownDevice));
    assert_eq!(open(&own_key), Ok(()));
}

#[test]
fn only_the_clock_of_the_target_ends_an_offer() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let route = direct();
    let sender = BoundSender {
        ingress: phone("phone_3"),
        route: &route,
    };
    let approved = binding("offer_1");
    let open = |ends| host.open_bound(&approved, Some(ends), &sender, NOW);
    assert_eq!(open(NOW).unwrap_err(), IntakeError::Expired);
    let offer = open(NOW + 60_000).unwrap();
    assert_eq!(offer.meta.expires_at_ms, NOW + 60_000);
    let envelope = sealed(&offer, &approved, "phone_3", &person(3));
    let at = |now_ms| {
        host.submit_bound(&submission(&envelope, &approved), &sender, now_ms, |_| {
            Commit::Stored
        })
    };
    assert_eq!(at(NOW + 60_000), SecretEnvelopeReceipt::Rejected);
    assert_eq!(at(NOW + 59_999), SecretEnvelopeReceipt::Accepted);
}

#[test]
fn a_binding_that_nobody_could_check_is_not_offered() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let route = direct();
    let sender = BoundSender {
        ingress: phone("phone_3"),
        route: &route,
    };
    let fill = |origin: &str| {
        with_sink(
            "offer_1",
            Sink::BrowserFill {
                origin: origin.into(),
                field_hint: "password".into(),
            },
        )
    };
    let callback = |uri: &str| {
        with_sink(
            "offer_1",
            Sink::OAuthCallback {
                flow_id: "flow_1".into(),
                state_hash: [1; 32],
                redirect_uri: uri.into(),
            },
        )
    };
    let env = |env_key: &str| {
        with_sink(
            "offer_1",
            Sink::McpEnvSecret {
                server_id: "s".into(),
                env_key: env_key.into(),
                executable_sha256: [1; 32],
                argv_sha256: [2; 32],
            },
        )
    };
    let refused = [
        binding(" "),
        Binding {
            approval_offer_hash: [0; 32],
            ..binding("offer_1")
        },
        Binding {
            allowed_callers: AllowedCallers::NamedBots(Vec::new()),
            ..binding("offer_1")
        },
        Binding {
            allowed_callers: AllowedCallers::NamedBots(vec![String::new()]),
            ..binding("offer_1")
        },
        fill("http://example.com"),
        fill("https://example.com/"),
        fill("https://EXAMPLE.com"),
        callback("https://example.com"),
        callback("https://user@example.com/callback"),
        callback("https://example.com/callback#token"),
        callback("http://localhost:1234/callback"),
        callback("goat://callback"),
        env(""),
        env("1A"),
        env("A=B"),
    ];
    for binding in refused {
        let error = host.open_bound(&binding, None, &sender, NOW).unwrap_err();
        assert_eq!(error, IntakeError::InvalidBinding);
    }
    let loopback = format!(
        "http://127.0.0.1:1234{}",
        goat2_contracts::MCP_OAUTH_CALLBACK_PATH
    );
    for uri in ["https://example.com/cb?a=b", &loopback] {
        host.open_bound(&callback(uri), None, &sender, NOW).unwrap();
    }
}

#[test]
fn a_machine_that_had_version_2_is_never_sent_version_1() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let new = |cap: &str| [SECRET_ENVELOPES_V2, MESH_CAP_UI_SECRET_ENVELOPES].contains(&cap);
    let old = |cap: &str| cap == MESH_CAP_UI_SECRET_ENVELOPES;
    let none = |_: &str| false;
    assert_eq!(
        host.choose_envelope_version("a", old, NOW),
        Ok(EnvelopeVersion::V1)
    );
    assert_eq!(
        host.choose_envelope_version("a", none, NOW),
        Err(IntakeError::PeerOutdated)
    );
    assert_eq!(
        host.choose_envelope_version("a", new, NOW),
        Ok(EnvelopeVersion::V2)
    );
    let restarted = intake(dir.path());
    for host in [&host, &restarted] {
        for now_ms in [0, NOW, NOW + 400 * DAY] {
            for less in [&old as &dyn Fn(&str) -> bool, &none] {
                assert_eq!(
                    host.choose_envelope_version("a", less, now_ms),
                    Err(IntakeError::PeerDowngraded)
                );
            }
        }
        assert_eq!(
            host.choose_envelope_version("b", old, NOW),
            Ok(EnvelopeVersion::V1),
            "every machine by itself"
        );
        assert_eq!(
            host.choose_envelope_version("a", new, NOW),
            Ok(EnvelopeVersion::V2)
        );
    }
}

/// Without this, damaging one file would be enough to get version 1.
#[test]
fn a_lost_record_does_not_make_a_machine_look_new() {
    let ledger_of = crate::secret_intake::BurnLedger::path;
    let ways: [fn(&Path); 2] = [
        |path| std::fs::write(path, b"not a database").unwrap(),
        |path| std::fs::remove_file(path).unwrap(),
    ];
    for lose in ways {
        let dir = tempfile::tempdir().unwrap();
        let new = |cap: &str| cap == SECRET_ENVELOPES_V2;
        let old = |cap: &str| cap == MESH_CAP_UI_SECRET_ENVELOPES;
        let host = intake(dir.path());
        host.choose_envelope_version("a", new, NOW).unwrap();
        // A ledger that cannot be read refuses too.
        std::fs::rename(ledger_of(dir.path()), dir.path().join("away")).unwrap();
        assert_eq!(
            host.choose_envelope_version("a", old, NOW),
            Err(IntakeError::LedgerUnavailable)
        );
        std::fs::rename(dir.path().join("away"), ledger_of(dir.path())).unwrap();
        drop(host);
        for end in ["-wal", "-shm"] {
            let mut side = ledger_of(dir.path()).into_os_string();
            side.push(end);
            let _ = std::fs::remove_file(side);
        }
        lose(&ledger_of(dir.path()));
        let host = intake(dir.path());
        let lost_at: i64 = host
            .ledger()
            .unwrap()
            .read(|conn| conn.query_row("SELECT at FROM peers_lost", [], |row| row.get(0)))
            .unwrap();
        for now_ms in [lost_at, lost_at + 6 * DAY] {
            assert_eq!(
                host.choose_envelope_version("a", old, now_ms),
                Err(IntakeError::PeerDowngraded)
            );
        }
        assert_eq!(
            host.choose_envelope_version("b", old, lost_at + 8 * DAY),
            Ok(EnvelopeVersion::V1)
        );
    }
}

#[test]
fn a_new_record_has_lost_nothing() {
    let dir = tempfile::tempdir().unwrap();
    drop(intake(dir.path()));
    let host = intake(dir.path());
    let old = |cap: &str| cap == MESH_CAP_UI_SECRET_ENVELOPES;
    assert_eq!(
        host.choose_envelope_version("a", old, NOW),
        Ok(EnvelopeVersion::V1)
    );
}

#[test]
fn both_versions_work_on_one_host_and_neither_reads_the_other() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let approved = binding("offer_1");
    let envelope = answered(&host, &approved);
    answer_from_phone_3(&host);
    let commits = AtomicUsize::new(0);
    let receipt = submit(&host, &envelope, &approved, &commits);
    assert_eq!(receipt, SecretEnvelopeReceipt::Accepted);

    let new = serde_json::to_value(&envelope).unwrap();
    assert!(serde_json::from_value::<SealedSecretEnvelope>(new.clone()).is_err());
    let old = json!({
        "meta": {
            "version": 1, "suite": "s", "hostId": "h", "threadId": "thr_1", "requestId": "req_1",
            "kind": "login", "expiresAt": 1, "intakePub": "A".repeat(43),
        },
        "deviceId": "phone_1", "deviceKeyId": "A".repeat(22), "ephemeralPub": "A".repeat(43),
        "nonce": "A".repeat(16), "ciphertext": "AAAA", "deviceSig": "A".repeat(86),
    });
    serde_json::from_value::<SealedSecretEnvelope>(old.clone()).unwrap();
    assert!(serde_json::from_value::<SealedSecretEnvelopeV2>(old).is_err());
    // Version 2 content that claims to be version 1.
    let mut claimed = new;
    claimed["meta"]["version"] = json!(1);
    let claimed = serde_json::from_value(claimed).unwrap();
    let next = binding("offer_2");
    answered(&host, &next);
    let receipt = submit(&host, &claimed, &next, &commits);
    assert_eq!(receipt, SecretEnvelopeReceipt::Rejected);
    assert_eq!(commits.load(Ordering::SeqCst), 1);
}

#[test]
fn a_revoked_sender_loses_its_offers_and_its_values_stay_blocked_until_removed() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let commits = AtomicUsize::new(0);
    let kept = Binding {
        durability: Durability::Keep,
        ..binding("kept")
    };
    let envelope = answered(&host, &kept);
    let receipt = submit(&host, &envelope, &kept, &commits);
    assert_eq!(receipt, SecretEnvelopeReceipt::Accepted);
    let waiting = binding("waiting");
    let open = answered(&host, &waiting);

    let burn = host.ledger().unwrap();
    let blocked = |now_ms| burn.is_blocked("sink:codex-2", true, true, now_ms).unwrap();
    assert!(!blocked(NOW));
    // Until the list of phones was compared, nobody knows whether the sender is still in it.
    let compared = |phones| burn.is_blocked("sink:codex-2", phones, true, NOW + 30 * DAY);
    assert_eq!((compared(false), compared(true)), (Ok(true), Ok(false)));
    assert_eq!(burn.phone_sources().unwrap(), ["phone_3".to_owned()].into());

    assert_eq!(host.revoke(RevokedSource::Device("phone_3"), NOW), Ok(1));
    let receipt = submit(&host, &open, &waiting, &commits);
    assert_eq!(receipt, SecretEnvelopeReceipt::Rejected);
    assert_eq!(commits.load(Ordering::SeqCst), 1);
    assert!(blocked(NOW) && blocked(NOW + 400 * DAY));
    assert!(!burn.is_blocked("project:p", true, true, NOW).unwrap());
    host.bound_value_removed("kept", NOW).unwrap();
    assert!(!blocked(NOW));
}

#[test]
fn a_revoked_machine_loses_its_offers_too() {
    let dir = tempfile::tempdir().unwrap();
    let host = intake(dir.path());
    let (approved, key) = (binding("offer_1"), sign_pub(&person(9)));
    let route = route(Kind::HubForwardedSealed, Some(true));
    let sender = BoundSender {
        ingress: Ingress::Peer {
            node_id: "hub",
            proxied_hop: 0,
            device_id: "hub_phone",
            device_sign_pub: &key,
        },
        route: &route,
    };
    let offer = host.open_bound(&approved, None, &sender, NOW).unwrap();
    let envelope = sealed(&offer, &approved, "hub_phone", &person(9));
    // The machine is no longer in the mesh.
    host.compare_nodes(&["other".to_owned()].into(), NOW);
    let receipt = host.submit_bound(&submission(&envelope, &approved), &sender, NOW, |_| {
        Commit::Stored
    });
    assert_eq!(receipt, SecretEnvelopeReceipt::Rejected);
    assert!(!host.ledger().unwrap().is_offer_used("offer_1").unwrap());
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The value, also as hex, base64 or a list of numbers, is in nothing that leaves the intake.
#[test]
fn the_value_appears_in_no_receipt_error_debug_text_log_or_file() {
    let dir = tempfile::tempdir().unwrap();
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let mut seen = String::new();
    tracing::subscriber::with_default(subscriber, || {
        let host = intake(dir.path());
        let route = direct();
        let sender = BoundSender {
            ingress: phone("phone_3"),
            route: &route,
        };
        let ends: [fn() -> Commit; 4] = [
            || Commit::Stored,
            || Commit::Refused,
            || Commit::Unknown,
            || panic!("the store failed"),
        ];
        for (n, end) in ends.into_iter().enumerate() {
            let approved = binding(&format!("offer_{n}"));
            let envelope = answered(&host, &approved);
            seen += &format!("{envelope:?} {}", serde_json::to_string(&envelope).unwrap());
            for _ in 0..2 {
                let submission = submission(&envelope, &approved);
                seen += &format!("{submission:?} {sender:?}");
                let receipt = host.submit_bound(&submission, &sender, NOW, |value| {
                    seen += &format!("{value:?}");
                    end()
                });
                let text = serde_json::to_string(&receipt).unwrap();
                assert!(
                    [r#""accepted""#, r#""rejected""#, r#""unknown_outcome""#]
                        .contains(&text.as_str())
                );
                seen += &format!("{text} {receipt:?}");
            }
            let error = host.open_bound(&approved, None, &sender, NOW).unwrap_err();
            let shown = crate::secret_intake::command::intake_error(error);
            seen += &format!("{error:?} {error} {shown:?}");
        }
    });
    seen += &String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(
        seen.contains("a bound secret answer was refused"),
        "log works"
    );
    for entry in std::fs::read_dir(dir.path().join("mesh")).unwrap() {
        seen += &String::from_utf8_lossy(&std::fs::read(entry.unwrap().path()).unwrap());
    }
    let numbers = format!("{VALUE:?}");
    let hidden = [
        "canary".to_owned(),
        crate::secret_intake::wire::hex(&VALUE[..6]),
        wire::text(&VALUE[..6]),
        numbers[1..20].to_owned(),
    ];
    for hidden in hidden {
        assert!(!seen.contains(&hidden), "{hidden}");
    }
}
