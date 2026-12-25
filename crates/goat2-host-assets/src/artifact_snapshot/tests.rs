//! RED-first tests of the P2 and P4 cores (see the devlog for the failing-first runs).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::{
    ArtifactCapabilities, ArtifactChange, ArtifactId, ArtifactKind, ArtifactOrigin, ArtifactRecord,
    ArtifactSnapshotErrorCode as Code, ArtifactSnapshotTransport, ArtifactStatus,
    ArtifactVersionId, ArtifactVersionRecord, PublishedSnapshotId,
};
use tempfile::TempDir;

use super::keys::{OfflineSnapshotKey, OwnerDeviceRootKey, PublishRootKey};
use super::offline::{self, LatestVersion, ResyncAction, SealRequest};
use super::published::{
    OwnerReview, PublishGate, PublishRequest, PublishedSnapshotStore, RedactionScan,
    shared_redaction,
};
use super::revocation::{RevocationScope, RevocationStore};
use super::sha256_hex;

const GITHUB_TOKEN: &str = "ghp_0123456789abcdefghijklmnopqrstuvwxyzAB";

/// The review of `text` under the title every fixture artifact has.
fn scan(text: &str) -> RedactionScan {
    super::published::scan("Plan", text, &shared_redaction())
}

fn record(ai: bool) -> ArtifactRecord {
    ArtifactRecord {
        artifact_id: ArtifactId::new(format!("art_{}", "1".repeat(32))),
        title: "Plan".into(),
        kind: ArtifactKind::Markdown,
        status: ArtifactStatus::Active,
        project_id: None,
        thread_id: None,
        latest_version: 1,
        latest_version_id: ArtifactVersionId::new(format!("artv_{}", "2".repeat(32))),
        capabilities: ArtifactCapabilities {
            ai,
            ..Default::default()
        },
        origin: ArtifactOrigin::Local,
        starred: false,
        version_count: None,
        pinned_count: 0,
        purpose: None,
        purpose_source: None,
        source_kind: None,
        source_id: None,
        archived_at_ms: None,
        last_opened_at_ms: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    }
}

fn version(text: &str) -> ArtifactVersionRecord {
    ArtifactVersionRecord {
        artifact_id: ArtifactId::new(format!("art_{}", "1".repeat(32))),
        version: 1,
        version_id: ArtifactVersionId::new(format!("artv_{}", "2".repeat(32))),
        content_sha256: sha256_hex(text.as_bytes()),
        raw_bytes: text.len() as u64,
        stored_bytes: 1,
        pinned: true,
        change: ArtifactChange::Create,
        created_at_ms: 1,
    }
}

fn secret_text() -> String {
    format!("# Notes\ntoken = {GITHUB_TOKEN}\nsee /Users/jun/Developer/plan.md\nplain line\n")
}

struct Fixture {
    _dir: TempDir,
    root: std::path::PathBuf,
    now: Arc<AtomicU64>,
    store: PublishedSnapshotStore,
}

fn fixture() -> Fixture {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("published");
    let now = Arc::new(AtomicU64::new(1_000));
    let clock_now = now.clone();
    let store = PublishedSnapshotStore::open(
        &root,
        PublishRootKey::from_bytes([7; 32]).signing_key(),
        Arc::new(move || clock_now.load(Ordering::SeqCst)),
    )
    .unwrap();
    Fixture {
        _dir: dir,
        root,
        now,
        store,
    }
}

fn publish(
    f: &Fixture,
    text: &str,
    review: Option<&OwnerReview>,
) -> Result<goat2_contracts::PublishedSnapshotRecord, super::SnapshotError> {
    let artifact = record(false);
    let version = version(text);
    f.store.create(PublishRequest {
        artifact: &artifact,
        version: &version,
        text,
        review,
        ttl_ms: 60_000,
    })
}

fn snapshot_folders(f: &Fixture) -> usize {
    std::fs::read_dir(f.root.join("snapshots")).unwrap().count()
}

// ---- P2: redaction review and immutable published snapshots ----

#[test]
fn scan_reports_secrets_and_home_paths_and_publishes_redacted_text_with_its_own_hash() {
    let text = secret_text();
    let result = scan(&text);
    let kinds: Vec<_> = result.findings.iter().map(|f| (f.line, f.kind)).collect();
    assert!(
        kinds.contains(&(2, super::published::FindingKind::Secret)),
        "{kinds:?}"
    );
    assert!(
        kinds.contains(&(3, super::published::FindingKind::LocalPath)),
        "{kinds:?}"
    );
    assert!(!result.published_text.contains(GITHUB_TOKEN));
    assert!(!result.published_text.contains("/Users/jun"));
    assert!(result.published_text.contains("plain line"));
    assert_ne!(result.published_sha256, result.source_sha256);
    assert_eq!(
        result.published_sha256,
        sha256_hex(result.published_text.as_bytes())
    );
    // Windows homes, JSON-escaped or not, are found too.
    assert!(!scan(r#"{"p":"C:\\Users\\jun\\x"}"#).findings.is_empty());
    assert!(scan("nothing to see").findings.is_empty());
}

#[test]
fn publish_without_an_owner_review_of_this_exact_scan_is_refused_and_writes_nothing() {
    let f = fixture();
    let text = secret_text();
    assert_eq!(
        publish(&f, &text, None).unwrap_err().code,
        Code::RedactionReviewRequired
    );
    // A review of another text's scan does not cover this one.
    let stale = OwnerReview {
        review_sha256: scan("other text").review_sha256,
    };
    assert_eq!(
        publish(&f, &text, Some(&stale)).unwrap_err().code,
        Code::RedactionReviewRequired
    );
    assert_eq!(snapshot_folders(&f), 0);
}

#[test]
fn reviewed_publish_is_redacted_tls_only_and_served_back_verbatim() {
    let f = fixture();
    let text = secret_text();
    let review = OwnerReview {
        review_sha256: scan(&text).review_sha256,
    };
    let record = publish(&f, &text, Some(&review)).unwrap();
    assert!(record.snapshot_id.is_well_formed());
    assert_eq!(record.transport, ArtifactSnapshotTransport::TlsNotE2ee);
    assert_eq!(record.source_content_sha256, sha256_hex(text.as_bytes()));
    assert_ne!(
        record.published_content_sha256,
        record.source_content_sha256
    );
    assert_eq!(record.redactions, 2);
    let (served, body) = f.store.serve(&record.snapshot_id).unwrap();
    assert_eq!(served, record);
    assert!(!body.contains(GITHUB_TOKEN));
    assert_eq!(sha256_hex(body.as_bytes()), record.published_content_sha256);
    // Two publishes of the same version are two snapshots, never one rewritten.
    let again = publish(&f, &text, Some(&review)).unwrap();
    assert_ne!(again.snapshot_id, record.snapshot_id);
    assert_eq!(snapshot_folders(&f), 2);
}

#[test]
fn publish_refuses_mismatched_text_ai_artifacts_and_bad_lifetimes() {
    let f = fixture();
    let text = "hello";
    let review = OwnerReview {
        review_sha256: scan(text).review_sha256,
    };
    let artifact = record(false);
    let wrong = version("other");
    let err = f
        .store
        .create(PublishRequest {
            artifact: &artifact,
            version: &wrong,
            text,
            review: Some(&review),
            ttl_ms: 1,
        })
        .unwrap_err();
    assert_eq!(err.code, Code::IntegrityFailed);
    let ai = record(true);
    let v = version(text);
    let err = f
        .store
        .create(PublishRequest {
            artifact: &ai,
            version: &v,
            text,
            review: Some(&review),
            ttl_ms: 1,
        })
        .unwrap_err();
    assert_eq!(err.code, Code::CapabilityNotPublishable);
    for ttl_ms in [0, goat2_contracts::ARTIFACT_PUBLISH_MAX_TTL_MS + 1] {
        let err = f
            .store
            .create(PublishRequest {
                artifact: &artifact,
                version: &v,
                text,
                review: Some(&review),
                ttl_ms,
            })
            .unwrap_err();
        assert_eq!(err.code, Code::InvalidRequest);
    }
}

#[test]
fn a_changed_published_copy_or_manifest_is_never_served() {
    let f = fixture();
    let text = "hello";
    let review = OwnerReview {
        review_sha256: scan(text).review_sha256,
    };
    let a = publish(&f, text, Some(&review)).unwrap();
    let b = publish(&f, text, Some(&review)).unwrap();
    let folder = |id: &PublishedSnapshotId| f.root.join("snapshots").join(id.as_str());
    std::fs::write(folder(&a.snapshot_id).join("content.txt"), "changed").unwrap();
    assert_eq!(
        f.store.serve(&a.snapshot_id).unwrap_err().code,
        Code::IntegrityFailed
    );
    let manifest = folder(&b.snapshot_id).join("manifest.json");
    let edited = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace("\"redactions\": 0", "\"redactions\": 9");
    std::fs::write(&manifest, edited).unwrap();
    assert_eq!(
        f.store.serve(&b.snapshot_id).unwrap_err().code,
        Code::IntegrityFailed
    );
}

#[test]
fn expired_and_revoked_snapshots_are_refused_and_revoke_deletes_the_copy() {
    let f = fixture();
    let review = OwnerReview {
        review_sha256: scan("x").review_sha256,
    };
    let a = publish(&f, "x", Some(&review)).unwrap();
    let b = publish(&f, "x", Some(&review)).unwrap();
    f.store.revoke(&a.snapshot_id).unwrap();
    assert_eq!(
        f.store.serve(&a.snapshot_id).unwrap_err().code,
        Code::Revoked
    );
    assert!(
        !f.root
            .join("snapshots")
            .join(a.snapshot_id.as_str())
            .exists()
    );
    f.now.store(b.expires_at_ms, Ordering::SeqCst);
    assert_eq!(
        f.store.serve(&b.snapshot_id).unwrap_err().code,
        Code::Expired
    );
}

#[test]
fn an_unreadable_or_missing_revocation_list_fails_closed() {
    let f = fixture();
    let review = OwnerReview {
        review_sha256: scan("x").review_sha256,
    };
    let a = publish(&f, "x", Some(&review)).unwrap();
    let list = f.store.revocations().path().to_path_buf();
    std::fs::write(&list, "{not json").unwrap();
    assert_eq!(
        f.store.serve(&a.snapshot_id).unwrap_err().code,
        Code::RevocationUnavailable
    );
    // A revoke against a list it cannot read changes nothing (and does not rewrite the list).
    assert_eq!(
        f.store.revoke(&a.snapshot_id).unwrap_err().code,
        Code::RevocationUnavailable
    );
    assert_eq!(std::fs::read_to_string(&list).unwrap(), "{not json");
    assert!(
        f.root
            .join("snapshots")
            .join(a.snapshot_id.as_str())
            .exists()
    );
    std::fs::remove_file(&list).unwrap();
    assert_eq!(
        f.store.serve(&a.snapshot_id).unwrap_err().code,
        Code::RevocationUnavailable
    );
    // Reopening a store that already holds snapshots does not recreate a lost list.
    let reopened = PublishedSnapshotStore::open(
        &f.root,
        PublishRootKey::from_bytes([7; 32]).signing_key(),
        Arc::new(|| 1_000),
    )
    .unwrap();
    assert_eq!(
        reopened.serve(&a.snapshot_id).unwrap_err().code,
        Code::RevocationUnavailable
    );
}

#[test]
fn the_publish_gate_is_off_by_default_and_takes_only_https() {
    let off = PublishGate::default();
    assert!(!off.is_configured());
    assert_eq!(off.target().unwrap_err().code, Code::PublishNotConfigured);
    assert_eq!(PublishGate::from_setting(Some("  ")).unwrap(), off);
    for bad in [
        "http://share.trygoat.ai",
        "https://u:p@share.trygoat.ai",
        "not a url",
    ] {
        assert_eq!(
            PublishGate::from_setting(Some(bad)).unwrap_err().code,
            Code::InvalidRequest
        );
    }
    let on = PublishGate::from_setting(Some("https://share.trygoat.ai/api")).unwrap();
    assert_eq!(
        on.target().unwrap().url().host_str(),
        Some("share.trygoat.ai")
    );
}

// ---- P4: owner-device offline snapshots ----

struct Offline {
    _dir: TempDir,
    revocations: RevocationStore,
    key: OfflineSnapshotKey,
}

fn offline_fixture() -> Offline {
    let dir = TempDir::new().unwrap();
    let revocations = RevocationStore::create_offline(&dir.path().join("offline"), 1).unwrap();
    let key = OwnerDeviceRootKey::from_bytes([9; 32]).device_key("dev_phone", 1);
    Offline {
        _dir: dir,
        revocations,
        key,
    }
}

fn seal(o: &Offline, text: &str, now: u64) -> offline::OfflineSnapshotEnvelope {
    let artifact = record(false);
    let v = version(text);
    offline::seal(
        &o.key,
        SealRequest {
            artifact: &artifact,
            version: &v,
            text,
            ttl_ms: 10_000,
        },
        now,
    )
    .unwrap()
}

#[test]
fn offline_snapshot_round_trips_and_hides_its_text() {
    let o = offline_fixture();
    let text = "# offline plan\nsecret-ish body";
    let env = seal(&o, text, 100);
    assert_eq!(
        env.header.transport,
        ArtifactSnapshotTransport::E2eeOwnerDevice
    );
    assert_eq!(env.header.device_id, "dev_phone");
    assert!(!env.ciphertext.contains("offline plan"));
    assert_eq!(
        offline::open(&o.key, &env, &o.revocations, 200).unwrap(),
        text
    );
    // The envelope survives a JSON round trip (how a device stores it).
    let stored: offline::OfflineSnapshotEnvelope =
        serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
    assert_eq!(
        offline::open(&o.key, &stored, &o.revocations, 200).unwrap(),
        text
    );
}

#[test]
fn tampered_header_or_ciphertext_does_not_open() {
    let o = offline_fixture();
    let env = seal(&o, "body", 100);
    let mut header_edit = env.clone();
    header_edit.header.version = 2;
    assert_eq!(
        offline::open(&o.key, &header_edit, &o.revocations, 200)
            .unwrap_err()
            .code,
        Code::IntegrityFailed
    );
    let mut expiry_edit = env.clone();
    expiry_edit.header.expires_at_ms += 1_000_000;
    assert_eq!(
        offline::open(&o.key, &expiry_edit, &o.revocations, 200)
            .unwrap_err()
            .code,
        Code::IntegrityFailed
    );
    let mut body_edit = env.clone();
    let mut raw = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        &body_edit.ciphertext,
    )
    .unwrap();
    raw[0] ^= 1;
    body_edit.ciphertext = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, raw);
    assert_eq!(
        offline::open(&o.key, &body_edit, &o.revocations, 200)
            .unwrap_err()
            .code,
        Code::IntegrityFailed
    );
}

#[test]
fn expired_revoked_retired_and_unverifiable_snapshots_are_refused() {
    let o = offline_fixture();
    let env = seal(&o, "body", 100);
    assert_eq!(
        offline::open(&o.key, &env, &o.revocations, env.header.expires_at_ms)
            .unwrap_err()
            .code,
        Code::Expired
    );
    let other = seal(&o, "body", 100);
    o.revocations
        .revoke(env.header.snapshot_id.as_str(), 150)
        .unwrap();
    assert_eq!(
        offline::open(&o.key, &env, &o.revocations, 200)
            .unwrap_err()
            .code,
        Code::Revoked
    );
    assert!(offline::open(&o.key, &other, &o.revocations, 200).is_ok());
    o.revocations.retire_epochs_below(2).unwrap();
    assert_eq!(
        offline::open(&o.key, &other, &o.revocations, 200)
            .unwrap_err()
            .code,
        Code::Revoked
    );
    // An unreadable list refuses every snapshot.
    let fresh = offline_fixture();
    let env = seal(&fresh, "body", 100);
    std::fs::write(fresh.revocations.path(), "garbage").unwrap();
    assert_eq!(
        offline::open(&fresh.key, &env, &fresh.revocations, 200)
            .unwrap_err()
            .code,
        Code::RevocationUnavailable
    );
}

#[test]
fn another_device_or_epoch_cannot_open_and_a_forged_device_id_does_not_help() {
    let o = offline_fixture();
    let env = seal(&o, "body", 100);
    let root = OwnerDeviceRootKey::from_bytes([9; 32]);
    let laptop = root.device_key("dev_laptop", 1);
    assert_eq!(
        offline::open(&laptop, &env, &o.revocations, 200)
            .unwrap_err()
            .code,
        Code::WrongKey
    );
    let next_epoch = root.device_key("dev_phone", 2);
    assert_eq!(
        offline::open(&next_epoch, &env, &o.revocations, 200)
            .unwrap_err()
            .code,
        Code::WrongKey
    );
    // Another owner's root with the same device id and epoch passes the header check but not the AEAD.
    let stranger = OwnerDeviceRootKey::from_bytes([8; 32]).device_key("dev_phone", 1);
    assert_eq!(
        offline::open(&stranger, &env, &o.revocations, 200)
            .unwrap_err()
            .code,
        Code::IntegrityFailed
    );
}

#[test]
fn offline_and_publish_hierarchies_never_share_a_key() {
    let bytes = [5u8; 32];
    let publish = PublishRootKey::from_bytes(bytes).signing_key().raw();
    let device = OwnerDeviceRootKey::from_bytes(bytes).device_key("dev_phone", 1);
    assert_ne!(publish, device.raw());
    // An offline envelope does not open with key material from the publish hierarchy, even when
    // both roots are the same bytes and the header names the right device and epoch.
    let o = offline_fixture();
    let o = Offline { key: device, ..o };
    let revocations = &o.revocations;
    let env = seal(&o, "body", 100);
    let impostor = OfflineSnapshotKey::from_raw_for_test("dev_phone", 1, publish);
    assert_eq!(
        offline::open(&impostor, &env, revocations, 200)
            .unwrap_err()
            .code,
        Code::IntegrityFailed
    );
    assert_eq!(
        offline::open(&o.key, &env, revocations, 200).unwrap(),
        "body"
    );
    // The two scopes keep separate revocation lists.
    let published = RevocationStore::open(o._dir.path(), RevocationScope::Published, true).unwrap();
    published
        .revoke(env.header.snapshot_id.as_str(), 1)
        .unwrap();
    assert_eq!(
        offline::open(&o.key, &env, revocations, 200).unwrap(),
        "body"
    );
}

#[test]
fn resync_keeps_replaces_or_drops() {
    let o = offline_fixture();
    let env = seal(&o, "body", 100);
    let same = LatestVersion {
        version: 1,
        content_sha256: env.header.content_sha256.clone(),
    };
    assert_eq!(
        offline::resync(&env.header, Some(&same), &o.revocations, 200),
        ResyncAction::Keep
    );
    let newer = LatestVersion {
        version: 3,
        content_sha256: "f".repeat(64),
    };
    assert_eq!(
        offline::resync(&env.header, Some(&newer), &o.revocations, 200),
        ResyncAction::Replace { latest_version: 3 }
    );
    let rewritten = LatestVersion {
        version: 1,
        content_sha256: "e".repeat(64),
    };
    assert_eq!(
        offline::resync(&env.header, Some(&rewritten), &o.revocations, 200),
        ResyncAction::Replace { latest_version: 1 }
    );
    assert_eq!(
        offline::resync(&env.header, None, &o.revocations, 200),
        ResyncAction::Drop {
            code: Code::NotFound
        }
    );
    assert_eq!(
        offline::resync(
            &env.header,
            Some(&same),
            &o.revocations,
            env.header.expires_at_ms
        ),
        ResyncAction::Drop {
            code: Code::Expired
        }
    );
    std::fs::write(o.revocations.path(), "x").unwrap();
    assert_eq!(
        offline::resync(&env.header, Some(&same), &o.revocations, 200),
        ResyncAction::Drop {
            code: Code::RevocationUnavailable
        }
    );
}

#[test]
fn a_lost_revocation_list_or_folder_is_never_recreated_behind_the_callers_back() {
    let dir = TempDir::new().unwrap();
    let folder = dir.path().join("offline");
    let first = RevocationStore::create_offline(&folder, 1).unwrap();
    first.revoke("offs_x", 1).unwrap();
    // A second create on the same folder is refused.
    assert_eq!(
        RevocationStore::create_offline(&folder, 1)
            .unwrap_err()
            .code,
        Code::AlreadyExists
    );
    // The list goes missing: opening it again creates nothing and every check fails closed.
    std::fs::remove_file(first.path()).unwrap();
    let again = RevocationStore::open_offline(&folder);
    assert_eq!(
        again.check("offs_x", 1).unwrap_err().code,
        Code::RevocationUnavailable
    );
    assert!(!again.path().exists());
    // The whole folder goes missing: the same.
    std::fs::remove_dir_all(&folder).unwrap();
    let gone = RevocationStore::open_offline(&folder);
    assert_eq!(
        gone.check("offs_x", 1).unwrap_err().code,
        Code::RevocationUnavailable
    );
    assert!(!folder.exists());
    // Making a new list after a loss is explicit and starts at a new key epoch, so envelopes sealed
    // before it (epoch 1) stay refused.
    let fresh = RevocationStore::create_offline(&folder, 2).unwrap();
    assert!(matches!(
        fresh.check("offs_x", 1).unwrap(),
        super::revocation::RevocationStatus::Revoked { .. }
    ));
    // The published store does not recreate a lost list either once it holds a snapshots folder.
    let f = fixture();
    std::fs::remove_file(f.store.revocations().path()).unwrap();
    let reopened = PublishedSnapshotStore::open(
        &f.root,
        PublishRootKey::from_bytes([7; 32]).signing_key(),
        Arc::new(|| 1_000),
    )
    .unwrap();
    assert!(!reopened.revocations().path().exists());
}

#[test]
fn concurrent_revokes_from_separate_handles_are_all_kept() {
    let dir = TempDir::new().unwrap();
    let folder = dir.path().join("offline");
    RevocationStore::create_offline(&folder, 1).unwrap();
    let workers: Vec<_> = (0..4)
        .map(|w| {
            let folder = folder.clone();
            std::thread::spawn(move || {
                let handle = RevocationStore::open_offline(&folder);
                for i in 0..25 {
                    handle.revoke(&format!("offs_{w}_{i}"), 1).unwrap();
                }
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap();
    }
    let reader = RevocationStore::open_offline(&folder);
    for w in 0..4 {
        for i in 0..25 {
            assert!(
                matches!(
                    reader.check(&format!("offs_{w}_{i}"), 1).unwrap(),
                    super::revocation::RevocationStatus::Revoked { .. }
                ),
                "offs_{w}_{i} was lost"
            );
        }
    }
}

#[test]
fn every_multiline_secret_is_reported_even_next_to_a_line_secret() {
    let pem = "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA0Z3VS5JJcds3xfn/ygWyF8PbnGy0AHB7MhgHcTz6sE2I2yPB\naFDrBz9vFqU4yJ4hd7Jtcq1F2kPWm2bW7Qe4kA==\n-----END RSA PRIVATE KEY-----";
    let text = format!("token = {GITHUB_TOKEN}\n{pem}\n");
    let result = scan(&text);
    assert!(
        !result.published_text.contains("MIIEowIBAAKCAQEA"),
        "{}",
        result.published_text
    );
    let line_one = result.findings.iter().any(|f| f.line == 1);
    let pem = result.findings.iter().any(|f| f.line == 0 || f.line >= 2);
    assert!(
        line_one && pem,
        "a secret is not reported: {:?}",
        result.findings
    );
}

// ---- P2 wiring: titles, listing and ending an artifact's links ----

#[test]
fn a_copy_has_a_redacted_title_and_a_rename_after_the_review_refuses_it() {
    let f = fixture();
    let text = "hello";
    let version = version(text);
    let mut artifact = record(false);
    artifact.title = format!("Notes {GITHUB_TOKEN} /Users/jun/plan");
    let review = OwnerReview {
        review_sha256: f.store.scan(&artifact.title, text).review_sha256,
    };
    let publish = |artifact: &ArtifactRecord| {
        f.store.create(PublishRequest {
            artifact,
            version: &version,
            text,
            review: Some(&review),
            ttl_ms: 60_000,
        })
    };
    let shared = publish(&artifact).unwrap();
    assert!(!shared.title.contains(GITHUB_TOKEN) && !shared.title.contains("jun"));
    assert!(shared.title.starts_with("Notes "));
    artifact.title = "Renamed".into();
    assert_eq!(
        publish(&artifact).unwrap_err().code,
        Code::RedactionReviewRequired
    );
}

#[test]
fn a_secret_the_person_approved_is_found_and_taken_out() {
    let f = fixture();
    let store = f.store.with_redactor(Arc::new(|t| {
        goat2_secret_redaction::redact_text(t).replace("open sesame", "[secret]")
    }));
    let scan = store.scan("open sesame", "a\nsay open sesame\n");
    assert_eq!(scan.findings.len(), 1);
    assert_eq!(scan.findings[0].line, 2);
    assert_eq!(scan.published_title, "[secret]");
    assert_eq!(scan.published_text, "a\nsay [secret]\n");
}

#[test]
fn live_copies_are_newest_first_and_end_by_expiry_revoke_or_artifact() {
    let f = fixture();
    let text = "hello";
    let review = OwnerReview {
        review_sha256: scan(text).review_sha256,
    };
    let first = publish(&f, text, Some(&review)).unwrap();
    f.now.store(2_000, Ordering::SeqCst);
    let second = publish(&f, text, Some(&review)).unwrap();
    let ids = |f: &Fixture| -> Vec<_> {
        f.store
            .live()
            .unwrap()
            .into_iter()
            .map(|r| r.snapshot_id)
            .collect()
    };
    assert_eq!(
        ids(&f),
        [second.snapshot_id.clone(), first.snapshot_id.clone()]
    );
    // The first one expires at 61,000: it leaves the list and its copy is deleted.
    f.now.store(61_000, Ordering::SeqCst);
    assert_eq!(ids(&f), std::slice::from_ref(&second.snapshot_id));
    assert_eq!(snapshot_folders(&f), 1);
    let other = ArtifactId::new(format!("art_{}", "9".repeat(32)));
    assert_eq!(f.store.revoke_artifact(&other).unwrap(), 0);
    assert_eq!(f.store.revoke_artifact(&second.artifact_id).unwrap(), 1);
    assert!(ids(&f).is_empty());
    assert_eq!(
        f.store.serve(&second.snapshot_id).unwrap_err().code,
        Code::Revoked
    );
    std::fs::write(f.store.revocations().path(), "{not json").unwrap();
    publish(&f, text, Some(&review)).unwrap();
    assert_eq!(
        f.store.live().unwrap_err().code,
        Code::RevocationUnavailable
    );
}
