//! Dual Ed25519 + ML-DSA-65 verification end to end through [stage_and_publish_trusting]: the staged
//! goat2-host runs only when every signature this host requires passed over the same SHA256SUMS.

use super::*;
use crate::update::pq::tests::TestSigner;
use release_source::Channel;

struct Release {
    dir: tempfile::TempDir,
    archive: PathBuf,
    sums: PathBuf,
    ed_key: PathBuf,
    sentinel: PathBuf,
    signer: TestSigner,
}

/// An archive whose goat2-host leaves a sentinel when it runs, its SHA256SUMS, the Ed25519
/// SHA256SUMS.sig and the ML-DSA-65 SHA256SUMS.mldsa65.sig beside it.
fn release() -> Release {
    let dir = tempfile::tempdir().unwrap();
    let sentinel = dir.path().join("executed-sentinel");
    let script = format!(
        "#!/bin/sh\necho executed > '{}'\necho '{{\"version\":\"9.9.9\"}}'\n",
        sentinel.display()
    );
    let archive = dir.path().join("release.tar.gz");
    archive_with_script(&archive, script.as_bytes());
    let sums = dir.path().join("SHA256SUMS");
    fs::write(
        &sums,
        format!("{}  release.tar.gz\n", digest(&archive).unwrap()),
    )
    .unwrap();
    let (ed, ed_key) = generate_ed25519_keypair(dir.path(), "release");
    sign_ed25519(&ed, &sums, &dir.path().join("SHA256SUMS.sig"));
    let signer = TestSigner::new(42);
    fs::write(
        dir.path().join(pq::SIGNATURE_FILE),
        signer.sign_sums(&fs::read(&sums).unwrap()),
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("data")).unwrap();
    Release {
        dir,
        archive,
        sums,
        ed_key,
        sentinel,
        signer,
    }
}

impl Release {
    fn options(&self) -> Options {
        Options {
            archive: Some(self.archive.clone()),
            sha256: None,
            signature: None,
            public_key: Some(self.ed_key.clone()),
            mldsa65_signature: None,
            mldsa65_public_key: None,
            base_url: None,
            version: "latest".into(),
            prefix: self.dir.path().join("prefix"),
            data_dir: self.dir.path().join("data"),
            yes: false,
            stage_only: true,
            restart_unmanaged: false,
            not_after_ms: None,
        }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn ran(&self) -> bool {
        self.sentinel.exists()
    }
    /// Stages as a nightly build carrying this release's ML-DSA-65 key; asserts a refusal never ran
    /// the staged binary.
    fn stage_pq(&self, options: &Options) -> Result<StagedRelease, String> {
        let pem = self.signer.public_key_pem();
        let result = stage_and_publish_trusting(options, Some(Channel::Nightly), Some(&pem));
        if result.is_err() {
            assert!(
                !self.ran(),
                "refused update must never run the staged binary"
            );
        }
        result
    }
}

#[test]
fn both_signatures_valid_stages_and_runs_the_binary() {
    let r = release();
    let staged = r.stage_pq(&r.options()).unwrap();
    assert_eq!(staged.version, "9.9.9");
    assert!(r.ran());
}

#[test]
fn a_stripped_ml_dsa_signature_is_refused() {
    let r = release();
    fs::remove_file(r.path(pq::SIGNATURE_FILE)).unwrap();
    let err = r.stage_pq(&r.options()).unwrap_err();
    assert!(err.contains("ML-DSA-65"), "{err}");
    // Empty is the same as missing.
    fs::write(r.path(pq::SIGNATURE_FILE), b"").unwrap();
    assert!(r.stage_pq(&r.options()).is_err());
}

#[test]
fn a_corrupt_oversized_or_foreign_ml_dsa_signature_is_refused() {
    let r = release();
    let sums = fs::read(&r.sums).unwrap();
    let good = fs::read_to_string(r.path(pq::SIGNATURE_FILE)).unwrap();
    let mut flipped = good.clone().into_bytes();
    flipped[10] = if flipped[10] == b'A' { b'B' } else { b'A' };
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("bit flip", flipped),
        (
            "oversized",
            vec![b'A'; pq::MAX_SIGNATURE_FILE_BYTES as usize + 1],
        ),
        (
            "other key",
            TestSigner::new(43).sign_sums(&sums).into_bytes(),
        ),
        // An older release's genuine signature: valid key, other bytes.
        (
            "other sums",
            r.signer.sign_sums(b"ffff  old.tar.gz\n").into_bytes(),
        ),
        // The Ed25519 signature copied into the ML-DSA slot.
        (
            "ed25519 in the slot",
            fs::read(r.path("SHA256SUMS.sig")).unwrap(),
        ),
    ];
    for (label, bytes) in cases {
        fs::write(r.path(pq::SIGNATURE_FILE), bytes).unwrap();
        assert!(r.stage_pq(&r.options()).is_err(), "{label}");
    }
    // A symlink to a good signature is not a regular file.
    let real = r.path("real.mldsa65.sig");
    fs::write(&real, &good).unwrap();
    fs::remove_file(r.path(pq::SIGNATURE_FILE)).unwrap();
    std::os::unix::fs::symlink(&real, r.path(pq::SIGNATURE_FILE)).unwrap();
    assert!(r.stage_pq(&r.options()).is_err(), "symlink");
}

#[test]
fn ml_dsa_never_stands_in_for_a_bad_ed25519_signature() {
    let r = release();
    let mut sig = fs::read(r.path("SHA256SUMS.sig")).unwrap();
    sig[0] ^= 0xff;
    fs::write(r.path("SHA256SUMS.sig"), sig).unwrap();
    assert!(r.stage_pq(&r.options()).is_err());
    fs::remove_file(r.path("SHA256SUMS.sig")).unwrap();
    assert!(r.stage_pq(&r.options()).is_err());
}

#[test]
fn tampered_sums_or_archive_fail_with_both_signatures_present() {
    let r = release();
    let original = fs::read(&r.sums).unwrap();
    fs::write(&r.sums, format!("{}  release.tar.gz\n", "0".repeat(64))).unwrap();
    assert!(r.stage_pq(&r.options()).is_err(), "tampered sums");
    fs::write(&r.sums, &original).unwrap();
    let mut archive = fs::read(&r.archive).unwrap();
    let last = archive.len() - 1;
    archive[last] ^= 0xff;
    fs::write(&r.archive, archive).unwrap();
    assert!(r.stage_pq(&r.options()).is_err(), "tampered archive");
}

#[test]
fn the_per_archive_ed25519_mode_is_refused_when_ml_dsa_is_required() {
    let r = release();
    // Only <archive>.sig beside the archive: the Ed25519-only direct mode.
    let solo = r.path("solo");
    fs::create_dir_all(&solo).unwrap();
    let archive = solo.join("release.tar.gz");
    fs::copy(&r.archive, &archive).unwrap();
    let bytes = fs::read(&archive).unwrap();
    let (ed, ed_key) = generate_ed25519_keypair(&solo, "direct");
    fs::write(solo.join("release.tar.gz.sig"), ed.sign(&bytes).as_ref()).unwrap();
    let mut options = r.options();
    options.sha256 = Some(digest(&archive).unwrap());
    options.archive = Some(archive);
    options.public_key = Some(ed_key);
    let err = r.stage_pq(&options).unwrap_err();
    assert!(err.contains("ML-DSA-65"), "{err}");
    // The same release is fine for a nightly without an ML-DSA key (the mode still exists there).
    assert!(stage_and_publish_trusting(&options, Some(Channel::Nightly), None).is_ok());
}

#[test]
fn an_explicit_ml_dsa_signature_path_is_honoured() {
    let r = release();
    let moved = r.path("elsewhere.sig");
    fs::rename(r.path(pq::SIGNATURE_FILE), &moved).unwrap();
    let mut options = r.options();
    options.mldsa65_signature = Some(moved);
    r.stage_pq(&options).unwrap();
}

#[test]
fn channel_policy_holds_end_to_end() {
    let r = release();
    let pem = r.signer.public_key_pem();
    // Stable without a built-in key: refused before anything runs, even with valid signatures.
    let err = stage_and_publish_trusting(&r.options(), Some(Channel::Stable), None).unwrap_err();
    assert!(err.contains("stable"), "{err}");
    assert!(!r.ran());
    // A release build ignores no override: it refuses one.
    let key_file = r.path("override.pem");
    fs::write(&key_file, &pem).unwrap();
    let mut overridden = r.options();
    overridden.mldsa65_public_key = Some(key_file.clone());
    for channel in [Channel::Stable, Channel::Nightly] {
        assert!(stage_and_publish_trusting(&overridden, Some(channel), Some(&pem)).is_err());
        assert!(stage_and_publish_trusting(&overridden, Some(channel), None).is_err());
    }
    assert!(!r.ran());
    // --mldsa65-signature without any trusted key is a mistake, not a silent Ed25519 update.
    let mut stray = r.options();
    stray.mldsa65_signature = Some(r.path(pq::SIGNATURE_FILE));
    assert!(stage_and_publish_trusting(&stray, Some(Channel::Nightly), None).is_err());
    assert!(!r.ran());
    // A local build may pin a key by hand, and then requires it: strip the signature and it refuses.
    fs::remove_file(r.path(pq::SIGNATURE_FILE)).unwrap();
    assert!(stage_and_publish_trusting(&overridden, None, None).is_err());
    assert!(!r.ran());
    // A nightly without an ML-DSA key updates on Ed25519 alone (the transition before the key ships).
    stage_and_publish_trusting(&r.options(), Some(Channel::Nightly), None).unwrap();
    assert!(r.ran());
}
