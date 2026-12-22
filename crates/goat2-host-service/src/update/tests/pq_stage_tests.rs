//! Dual Ed25519 + ML-DSA-65 verification end to end through [stage_and_publish_trusting]: the staged
//! goat2-host runs only when every signature this host requires passed over the same SHA256SUMS.

use super::*;
use crate::update::pq::tests::TestSigner;
use release_source::Channel;

#[test]
fn update_mldsa_key_path_environment_is_used_and_release_builds_refuse_it() {
    const CHILD: &str = "GOAT2_TEST_MLDSA_KEY_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let release = release();
        let mut opts = release.options();
        opts.mldsa65_policy = Some(pq::Policy::Require);
        let result = stage_and_publish_trusting(&opts, None, None);
        if let Err(error) = result {
            panic!("environment key should enable required verification: {error}");
        }
        let error = match stage_and_publish_trusting(&opts, Some(Channel::Nightly), None) {
            Err(error) => error,
            Ok(_) => panic!("release build accepted override"),
        };
        assert!(error.contains("built-in ML-DSA-65"), "{error}");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("key.pem");
    fs::write(&key, TestSigner::new(42).public_key_pem()).unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    goat2_engine_api::process::scrub_host_runtime_env(&mut child);
    let status = child
        .arg("update_mldsa_key_path_environment_is_used_and_release_builds_refuse_it")
        .env(CHILD, "1")
        .env(pq::PUBLIC_KEY_PATH_ENV, key)
        .status()
        .unwrap();
    assert!(status.success());
}

/// A key path that is not valid Unicode is still a key path: it is read (and fails) or refused,
/// never treated as unset, which would let the update go ahead without the ML-DSA-65 key.
#[cfg(unix)]
#[test]
fn update_mldsa_key_path_environment_that_is_not_unicode_is_never_ignored() {
    use std::os::unix::ffi::OsStringExt;
    const CHILD: &str = "GOAT2_TEST_MLDSA_KEY_NON_UNICODE_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let release = release();
        let opts = release.options();
        for channel in [None, Some(Channel::Nightly)] {
            if stage_and_publish_trusting(&opts, channel, None).is_ok() {
                panic!("a non-Unicode key path was ignored on {channel:?}");
            }
        }
        assert!(!release.sentinel.exists(), "the staged goat2-host ran");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut raw = dir.path().as_os_str().to_os_string().into_vec();
    raw.extend_from_slice(b"/key-\xff.pem");
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    goat2_engine_api::process::scrub_host_runtime_env(&mut child);
    let status = child
        .arg("update_mldsa_key_path_environment_that_is_not_unicode_is_never_ignored")
        .env(CHILD, "1")
        .env(pq::PUBLIC_KEY_PATH_ENV, std::ffi::OsString::from_vec(raw))
        .status()
        .unwrap();
    assert!(status.success());
}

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
            mldsa65_policy: None,
            base_url: None,
            version: "latest".into(),
            prefix: self.dir.path().join("prefix"),
            data_dir: self.dir.path().join("data"),
            yes: false,
            stage_only: true,
            restart_unmanaged: false,
            interrupt_running: false,
            no_delta: false,
            not_after_ms: None,
            go_file: None,
            fence_file: None,
            target_policy: Default::default(),
        }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn ran(&self) -> bool {
        self.sentinel.exists()
    }
    /// Stages as a nightly build carrying this release's ML-DSA-65 key under `policy`; asserts a
    /// refusal never ran the staged binary.
    fn stage_as(&self, options: &Options, policy: pq::Policy) -> Result<StagedRelease, String> {
        let pem = self.signer.public_key_pem();
        let mut options = options.clone();
        options.mldsa65_policy = Some(policy);
        let result = stage_and_publish_trusting(&options, Some(Channel::Nightly), Some(&pem));
        if result.is_err() {
            assert!(
                !self.ran(),
                "refused update must never run the staged binary"
            );
        }
        result
    }
    /// [Release::stage_as] under the build's default policy (nightly: prefer).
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
    /// Asserts `options` is refused under prefer AND require, and returns require's error.
    fn refused_in_both(&self, options: &Options, label: &str) -> String {
        let prefer = self.stage_as(options, pq::Policy::Prefer);
        assert!(prefer.is_err(), "{label}: prefer must refuse");
        self.stage_as(options, pq::Policy::Require)
            .expect_err(&format!("{label}: require must refuse"))
    }
}

#[test]
fn both_signatures_valid_stages_and_runs_the_binary_under_both_policies() {
    for policy in [pq::Policy::Prefer, pq::Policy::Require] {
        let r = release();
        let staged = r.stage_as(&r.options(), policy).unwrap();
        assert_eq!(staged.version, "9.9.9", "{policy:?}");
        assert!(r.ran(), "{policy:?}");
    }
}

/// Phase 1 accepts a release without the ML-DSA-65 file on Ed25519 alone; phase 2 refuses it.
#[test]
fn an_ed25519_only_release_passes_prefer_and_fails_require() {
    let r = release();
    fs::remove_file(r.path(pq::SIGNATURE_FILE)).unwrap();
    let err = r.stage_as(&r.options(), pq::Policy::Require).unwrap_err();
    assert!(err.contains("ML-DSA-65"), "{err}");
    // An empty file is there, so it is checked and refused, whatever the policy.
    fs::write(r.path(pq::SIGNATURE_FILE), b"").unwrap();
    r.refused_in_both(&r.options(), "empty");
    // A directory or a dangling symlink in the slot is there too, never "absent".
    fs::remove_file(r.path(pq::SIGNATURE_FILE)).unwrap();
    fs::create_dir(r.path(pq::SIGNATURE_FILE)).unwrap();
    r.refused_in_both(&r.options(), "directory");
    fs::remove_dir(r.path(pq::SIGNATURE_FILE)).unwrap();
    std::os::unix::fs::symlink(r.path("nowhere"), r.path(pq::SIGNATURE_FILE)).unwrap();
    r.refused_in_both(&r.options(), "dangling symlink");
    fs::remove_file(r.path(pq::SIGNATURE_FILE)).unwrap();
    // A path given by hand must exist.
    let mut explicit = r.options();
    explicit.mldsa65_signature = Some(r.path("missing.sig"));
    r.refused_in_both(&explicit, "explicit missing path");
    // Truly absent: prefer stages on Ed25519 alone (the default for a nightly too).
    let staged = r.stage_as(&r.options(), pq::Policy::Prefer).unwrap();
    assert_eq!(staged.version, "9.9.9");
    assert!(r.ran());
    let r = release();
    fs::remove_file(r.path(pq::SIGNATURE_FILE)).unwrap();
    r.stage_pq(&r.options()).unwrap();
}

/// An unreadable folder around the sibling slot is an error, never "absent" (plan audit P1).
#[test]
fn a_sibling_that_cannot_be_checked_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let r = release();
    let sub = r.path("locked");
    fs::create_dir(&sub).unwrap();
    for name in ["release.tar.gz", "SHA256SUMS", "SHA256SUMS.sig"] {
        fs::copy(r.path(name), sub.join(name)).unwrap();
    }
    let mut options = r.options();
    options.archive = Some(sub.join("release.tar.gz"));
    // Search permission off: stat of anything inside fails with EACCES (root ignores it; skip then).
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o600)).unwrap();
    let blocked = fs::symlink_metadata(sub.join(pq::SIGNATURE_FILE))
        .is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied);
    if blocked {
        let err = sibling_signature_if_present(&sub.join(pq::SIGNATURE_FILE)).unwrap_err();
        assert!(err.contains("cannot check"), "{err}");
        r.refused_in_both(&options, "unreadable folder");
    }
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        sibling_signature_if_present(&sub.join(pq::SIGNATURE_FILE))
            .unwrap()
            .is_none()
    );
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
        ("truncated", {
            let line = good.trim_end();
            format!("{}\n", &line[..line.len() - 4]).into_bytes()
        }),
        ("trailing data", format!("{good}junk\n").into_bytes()),
        (
            "two newlines",
            format!("{}\n\n", good.trim_end()).into_bytes(),
        ),
    ];
    for (label, bytes) in cases {
        fs::write(r.path(pq::SIGNATURE_FILE), bytes).unwrap();
        r.refused_in_both(&r.options(), label);
    }
    // A symlink to a good signature is not a regular file.
    let real = r.path("real.mldsa65.sig");
    fs::write(&real, &good).unwrap();
    fs::remove_file(r.path(pq::SIGNATURE_FILE)).unwrap();
    std::os::unix::fs::symlink(&real, r.path(pq::SIGNATURE_FILE)).unwrap();
    r.refused_in_both(&r.options(), "symlink");
}

#[test]
fn ml_dsa_never_stands_in_for_a_bad_ed25519_signature() {
    let r = release();
    let good = fs::read(r.path("SHA256SUMS.sig")).unwrap();
    let mut flipped = good.clone();
    flipped[0] ^= 0xff;
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("bit flip", flipped),
        ("truncated", good[..good.len() - 1].to_vec()),
        ("empty", Vec::new()),
        ("oversized", vec![0x5a; MAX_SIGNATURE_BYTES as usize + 1]),
        // The ML-DSA-65 signature copied into the Ed25519 slot.
        (
            "ml-dsa in the slot",
            fs::read(r.path(pq::SIGNATURE_FILE)).unwrap(),
        ),
    ];
    // The ML-DSA-65 signature beside it stays valid in every case: it never rescues Ed25519.
    for (label, bytes) in cases {
        fs::write(r.path("SHA256SUMS.sig"), bytes).unwrap();
        r.refused_in_both(&r.options(), label);
        assert!(r.stage_pq(&r.options()).is_err(), "{label}: default policy");
    }
    fs::remove_file(r.path("SHA256SUMS.sig")).unwrap();
    r.refused_in_both(&r.options(), "missing");
}

#[test]
fn tampered_sums_or_archive_fail_with_both_signatures_present() {
    let r = release();
    let original = fs::read(&r.sums).unwrap();
    fs::write(&r.sums, format!("{}  release.tar.gz\n", "0".repeat(64))).unwrap();
    r.refused_in_both(&r.options(), "tampered sums");
    fs::write(&r.sums, &original).unwrap();
    let mut archive = fs::read(&r.archive).unwrap();
    let last = archive.len() - 1;
    archive[last] ^= 0xff;
    fs::write(&r.archive, archive).unwrap();
    r.refused_in_both(&r.options(), "tampered archive");
}

#[test]
fn the_per_archive_ed25519_mode_passes_prefer_and_is_refused_under_require() {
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
    let err = r.stage_as(&options, pq::Policy::Require).unwrap_err();
    assert!(err.contains("ML-DSA-65"), "{err}");
    // A path given by hand is never silently ignored: this mode has no SHA256SUMS to check it over.
    let mut explicit = options.clone();
    explicit.mldsa65_signature = Some(r.path(pq::SIGNATURE_FILE));
    let err = r.refused_in_both(&explicit, "explicit signature in direct mode");
    assert!(err.contains("--mldsa65-signature"), "{err}");
    // Prefer has no ML-DSA-65 signature to check here: Ed25519 alone, key or not.
    r.stage_as(&options, pq::Policy::Prefer).unwrap();
    assert!(stage_and_publish_trusting(&options, Some(Channel::Nightly), None).is_ok());
}

#[test]
fn an_explicit_ml_dsa_signature_path_is_honoured() {
    let r = release();
    let moved = r.path("elsewhere.sig");
    fs::rename(r.path(pq::SIGNATURE_FILE), &moved).unwrap();
    let mut options = r.options();
    options.mldsa65_signature = Some(moved);
    r.stage_as(&options, pq::Policy::Require).unwrap();
    // A download fetches the file itself; a hand-given path there is refused, never ignored.
    let r = release();
    let mut download = r.options();
    download.archive = None;
    download.base_url = Some("https://example.com/releases/".into());
    download.mldsa65_signature = Some(r.path(pq::SIGNATURE_FILE));
    let err = r.refused_in_both(&download, "explicit signature on a download");
    assert!(err.contains("--archive"), "{err}");
}

#[test]
fn channel_policy_holds_end_to_end() {
    let r = release();
    let pem = r.signer.public_key_pem();
    // Stable without a built-in key: refused before anything runs, even with valid signatures.
    let err = stage_and_publish_trusting(&r.options(), Some(Channel::Stable), None).unwrap_err();
    assert!(err.contains("stable"), "{err}");
    assert!(!r.ran());
    // Stable never lowers to prefer, from the variable or the flag (both land in mldsa65_policy).
    let mut lowered = r.options();
    lowered.mldsa65_policy = Some(pq::Policy::Prefer);
    let err = stage_and_publish_trusting(&lowered, Some(Channel::Stable), Some(&pem)).unwrap_err();
    assert!(err.contains("stable"), "{err}");
    // A nightly without a key cannot honour require: refused, never Ed25519 alone.
    let mut required = r.options();
    required.mldsa65_policy = Some(pq::Policy::Require);
    assert!(stage_and_publish_trusting(&required, Some(Channel::Nightly), None).is_err());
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
    // A local build may pin a key by hand: with the signature stripped, require refuses (prefer
    // would accept Ed25519 alone, checked below on a nightly).
    fs::remove_file(r.path(pq::SIGNATURE_FILE)).unwrap();
    overridden.mldsa65_policy = Some(pq::Policy::Require);
    assert!(stage_and_publish_trusting(&overridden, None, None).is_err());
    assert!(!r.ran());
    // A nightly without an ML-DSA key updates on Ed25519 alone (the transition before the key ships).
    stage_and_publish_trusting(&r.options(), Some(Channel::Nightly), None).unwrap();
    assert!(r.ran());
}

/// A stable build carrying the key (phase 2 by default, nothing set): both signatures stage; a
/// missing, corrupt or foreign ML-DSA-65 signature next to a valid Ed25519 one is refused before
/// the staged binary runs.
#[test]
fn a_stable_build_with_the_key_requires_ml_dsa_end_to_end() {
    let stable = |r: &Release| {
        let pem = r.signer.public_key_pem();
        let result = stage_and_publish_trusting(&r.options(), Some(Channel::Stable), Some(&pem));
        if result.is_err() {
            assert!(!r.ran(), "refused update must never run the staged binary");
        }
        result
    };
    let r = release();
    assert_eq!(stable(&r).unwrap().version, "9.9.9");
    assert!(r.ran());

    let r = release();
    fs::remove_file(r.path(pq::SIGNATURE_FILE)).unwrap();
    let err = stable(&r).unwrap_err();
    assert!(err.contains(pq::SIGNATURE_FILE), "{err}");

    let r = release();
    let mut flipped = fs::read(r.path(pq::SIGNATURE_FILE)).unwrap();
    flipped[20] = if flipped[20] == b'A' { b'B' } else { b'A' };
    fs::write(r.path(pq::SIGNATURE_FILE), flipped).unwrap();
    assert!(stable(&r).is_err());

    let r = release();
    let sums = fs::read(&r.sums).unwrap();
    fs::write(
        r.path(pq::SIGNATURE_FILE),
        TestSigner::new(44).sign_sums(&sums),
    )
    .unwrap();
    assert!(
        stable(&r).is_err(),
        "signed by a key this build does not trust"
    );
}
