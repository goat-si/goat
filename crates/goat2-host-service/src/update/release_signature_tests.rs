//! Hybrid release signatures: deterministic throwaway keys built here from fixed seeds (never a
//! committed or production key).

use super::*;
use base64::Engine as _;
use ml_dsa::SigningKey;
use ring::signature::{Ed25519KeyPair, KeyPair as _};

const SUMS: &[u8] = b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  goat2-host-linux-x64.tar.gz\n";

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

pub(crate) struct Ed {
    pub(crate) pair: Ed25519KeyPair,
}

impl Ed {
    pub(crate) fn new(seed: u8) -> Self {
        Self {
            pair: Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap(),
        }
    }
    /// SPKI PEM, as release-public-key.pem holds it.
    pub(crate) fn key(&self) -> Vec<u8> {
        let mut der = super::super::ED25519_SPKI_PREFIX.to_vec();
        der.extend_from_slice(self.pair.public_key().as_ref());
        format!(
            "-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n",
            b64(&der)
        )
        .into_bytes()
    }
    /// Base64, as the release pipeline writes SHA256SUMS.sig.
    pub(crate) fn sign(&self, payload: &[u8]) -> Vec<u8> {
        format!("{}\n", b64(self.pair.sign(payload).as_ref())).into_bytes()
    }
}

pub(crate) struct Pq {
    pub(crate) key: SigningKey<MlDsa65>,
}

impl Pq {
    pub(crate) fn new(seed: u8) -> Self {
        Self {
            key: SigningKey::<MlDsa65>::from_seed(&[seed; 32].into()),
        }
    }
    pub(crate) fn raw_key(&self) -> Vec<u8> {
        self.key.expanded_key().verifying_key().encode().to_vec()
    }
    /// SPKI PEM (RFC 9881), as release-public-key-mldsa65.pem would hold it.
    pub(crate) fn key(&self) -> Vec<u8> {
        let mut der = MLDSA65_SPKI_PREFIX.to_vec();
        der.extend_from_slice(&self.raw_key());
        let body = b64(&der)
            .as_bytes()
            .chunks(64)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        format!("-----BEGIN PUBLIC KEY-----\n{body}\n-----END PUBLIC KEY-----\n").into_bytes()
    }
    pub(crate) fn sign_with(&self, payload: &[u8], ctx: &[u8]) -> Vec<u8> {
        let sig = self
            .key
            .expanded_key()
            .sign_deterministic(payload, ctx)
            .unwrap();
        format!("{}\n", b64(&sig.encode())).into_bytes()
    }
    pub(crate) fn sign(&self, payload: &[u8]) -> Vec<u8> {
        self.sign_with(payload, MLDSA65_CONTEXT)
    }
}

/// A hybrid release: both signatures over the same SHA256SUMS bytes.
#[test]
fn both_valid_signatures_verify_as_hybrid() {
    let (ed, pq) = (Ed::new(1), Pq::new(2));
    let verified = verify_sums(
        SUMS,
        &ed.sign(SUMS),
        &ed.key(),
        Some(&pq.sign(SUMS)),
        Some(&pq.key()),
        Some(HybridReason::StableBuild),
    );
    assert_eq!(verified, Ok(Verified::Hybrid));
    // The raw key, SPKI DER and raw signature encodings verify too.
    let raw_sig = pq
        .key
        .expanded_key()
        .sign_deterministic(SUMS, MLDSA65_CONTEXT)
        .unwrap();
    let mut der = MLDSA65_SPKI_PREFIX.to_vec();
    der.extend_from_slice(&pq.raw_key());
    for key in [pq.raw_key(), der.clone(), b64(&der).into_bytes()] {
        verify_mldsa65(SUMS, &raw_sig.encode(), &key).unwrap();
    }
}

/// A Stable build or a Stable release refuses SHA256SUMS signed with Ed25519 alone, whether this
/// host has an ML-DSA-65 key (the signature is missing) or not (it cannot check one).
#[test]
fn stable_refuses_a_release_without_the_mldsa65_half() {
    let (ed, pq) = (Ed::new(1), Pq::new(2));
    for reason in [HybridReason::StableBuild, HybridReason::StableRelease] {
        let no_sig = verify_sums(
            SUMS,
            &ed.sign(SUMS),
            &ed.key(),
            None,
            Some(&pq.key()),
            Some(reason),
        )
        .unwrap_err();
        assert!(no_sig.contains(MLDSA65_SUMS_SIGNATURE_FILE), "{no_sig}");
        let no_key = verify_sums(
            SUMS,
            &ed.sign(SUMS),
            &ed.key(),
            Some(&pq.sign(SUMS)),
            None,
            Some(reason),
        )
        .unwrap_err();
        assert!(no_key.contains(RELEASE_MLDSA65_PUBLIC_KEY_FILE), "{no_key}");
        let neither =
            verify_sums(SUMS, &ed.sign(SUMS), &ed.key(), None, None, Some(reason)).unwrap_err();
        assert!(neither.contains("Stable"), "{neither}");
    }
    assert_eq!(
        required_reason("goat2-v1.0.0", None, false, false),
        Some(HybridReason::StableBuild)
    );
    assert_eq!(
        required_reason(
            "goat2-v1.0.0-nightly.20261205.1",
            Some("goat2-v1.0.0"),
            false,
            false
        ),
        Some(HybridReason::StableRelease)
    );
}

/// Tampering with either signature or with SHA256SUMS is refused; a good ML-DSA-65 signature
/// does not rescue a bad Ed25519 one, nor the other way round.
#[test]
fn tampering_with_either_signature_or_the_sums_is_refused() {
    let (ed, pq) = (Ed::new(1), Pq::new(2));
    let mut bad_ed = ed.pair.sign(SUMS).as_ref().to_vec();
    bad_ed[0] ^= 1;
    let err = verify_sums(
        SUMS,
        &b64(&bad_ed).into_bytes(),
        &ed.key(),
        Some(&pq.sign(SUMS)),
        Some(&pq.key()),
        None,
    )
    .unwrap_err();
    assert!(err.contains("verification failed"), "{err}");

    let mut bad_pq = pq
        .key
        .expanded_key()
        .sign_deterministic(SUMS, MLDSA65_CONTEXT)
        .unwrap()
        .encode()
        .to_vec();
    bad_pq[10] ^= 1;
    let err = verify_sums(
        SUMS,
        &ed.sign(SUMS),
        &ed.key(),
        Some(&bad_pq),
        Some(&pq.key()),
        None,
    )
    .unwrap_err();
    assert!(err.contains("ML-DSA-65"), "{err}");
    // Not base64 and not 3309 raw bytes.
    assert!(
        verify_sums(
            SUMS,
            &ed.sign(SUMS),
            &ed.key(),
            Some(b"garbage"),
            Some(&pq.key()),
            None
        )
        .is_err()
    );

    let mut other = SUMS.to_vec();
    other[0] = b'f';
    // Both signatures are over the original bytes: the Ed25519 half fails first ...
    assert!(
        verify_sums(
            &other,
            &ed.sign(SUMS),
            &ed.key(),
            Some(&pq.sign(SUMS)),
            Some(&pq.key()),
            None
        )
        .is_err()
    );
    // ... and with a fresh Ed25519 signature over the tampered bytes the ML-DSA-65 half fails.
    let err = verify_sums(
        &other,
        &ed.sign(&other),
        &ed.key(),
        Some(&pq.sign(SUMS)),
        Some(&pq.key()),
        None,
    )
    .unwrap_err();
    assert!(err.contains("ML-DSA-65"), "{err}");
}

/// The FIPS 204 context binds the signature to SHA256SUMS: the same key signing the same bytes
/// with another context, or none, does not verify. A different key does not either.
#[test]
fn the_mldsa65_signature_needs_the_release_context_and_key() {
    let (ed, pq) = (Ed::new(1), Pq::new(2));
    for ctx in [b"".as_slice(), b"goat2-release-sha256sums-v2", b"other"] {
        let err = verify_sums(
            SUMS,
            &ed.sign(SUMS),
            &ed.key(),
            Some(&pq.sign_with(SUMS, ctx)),
            Some(&pq.key()),
            None,
        )
        .unwrap_err();
        assert!(err.contains("ML-DSA-65"), "{err}");
    }
    let stranger = Pq::new(3);
    assert!(
        verify_sums(
            SUMS,
            &ed.sign(SUMS),
            &ed.key(),
            Some(&stranger.sign(SUMS)),
            Some(&pq.key()),
            None
        )
        .is_err()
    );
    // An Ed25519 key is not an ML-DSA-65 key.
    assert!(decode_mldsa65_public_key(&ed.key()).is_err());
}

/// Downgrade: once this host trusts an ML-DSA-65 key, or this prefix took a hybrid release, an
/// Ed25519-only release is refused even on Nightly and even when the caller names no reason.
#[test]
fn a_trusted_key_or_the_pin_refuses_a_downgrade_to_ed25519_only() {
    let (ed, pq) = (Ed::new(1), Pq::new(2));
    let nightly = "goat2-v0.2.0-nightly.20261205.1";
    let err =
        verify_sums(SUMS, &ed.sign(SUMS), &ed.key(), None, Some(&pq.key()), None).unwrap_err();
    assert!(err.contains("Ed25519 only"), "{err}");
    assert_eq!(
        required_reason(nightly, Some(nightly), true, false),
        Some(HybridReason::KeyTrusted)
    );

    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path().join("prefix");
    assert!(!is_pinned(&prefix));
    pin(&prefix).unwrap();
    assert!(is_pinned(&prefix));
    pin(&prefix).unwrap();
    let reason = required_reason(nightly, Some(nightly), false, is_pinned(&prefix));
    assert_eq!(reason, Some(HybridReason::Pinned));
    let err = verify_sums(SUMS, &ed.sign(SUMS), &ed.key(), None, None, reason).unwrap_err();
    assert!(err.contains("downgrade"), "{err}");
}

/// The rollout D-2026-12-03-K allows: a Nightly or dev build with no ML-DSA-65 key and no pin
/// accepts Ed25519 alone; an ML-DSA-65 signature it cannot check changes nothing.
#[test]
fn nightly_without_a_key_accepts_ed25519_only() {
    let (ed, pq) = (Ed::new(1), Pq::new(2));
    let nightly = "goat2-v0.2.0-nightly.20261205.1";
    for (running, release) in [
        (nightly, Some(nightly)),
        ("dev", None),
        ("0.0.0", Some("latest")),
    ] {
        assert_eq!(required_reason(running, release, false, false), None);
    }
    assert_eq!(
        verify_sums(SUMS, &ed.sign(SUMS), &ed.key(), None, None, None),
        Ok(Verified::Ed25519Only)
    );
    assert_eq!(
        verify_sums(
            SUMS,
            &ed.sign(SUMS),
            &ed.key(),
            Some(&pq.sign(SUMS)),
            None,
            None
        ),
        Ok(Verified::Ed25519Only)
    );
    // Ed25519 itself is still checked.
    assert!(verify_sums(SUMS, &Ed::new(9).sign(SUMS), &ed.key(), None, None, None).is_err());
}

/// The key resolves like the Ed25519 one: explicit path, path env, inline env, then the file
/// beside goat2-host; none anywhere is None (not an error); a link there is refused.
#[test]
fn the_mldsa65_key_resolves_like_the_ed25519_key() {
    let dir = tempfile::tempdir().unwrap();
    let pq = Pq::new(2);
    let beside = dir.path().join("versions/goat2-v0.2.0");
    fs::create_dir_all(&beside).unwrap();
    fs::write(beside.join(RELEASE_MLDSA65_PUBLIC_KEY_FILE), pq.key()).unwrap();
    let explicit = dir.path().join("explicit.pem");
    fs::write(&explicit, Pq::new(4).key()).unwrap();
    let no_env = |_: &str| None;

    assert_eq!(
        resolve_mldsa65_public_key_from(None, no_env, Some(&beside)).unwrap(),
        Some(pq.key())
    );
    assert_eq!(
        resolve_mldsa65_public_key_from(Some(&explicit), no_env, Some(&beside)).unwrap(),
        Some(Pq::new(4).key())
    );
    let path_env =
        |name: &str| (name == MLDSA65_PUBLIC_KEY_PATH_ENV).then(|| explicit.display().to_string());
    assert_eq!(
        resolve_mldsa65_public_key_from(None, path_env, Some(&beside)).unwrap(),
        Some(Pq::new(4).key())
    );
    let inline = |name: &str| (name == MLDSA65_PUBLIC_KEY_ENV).then(|| "inline".to_owned());
    assert_eq!(
        resolve_mldsa65_public_key_from(None, inline, Some(&beside)).unwrap(),
        Some(b"inline".to_vec())
    );
    let empty = dir.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    assert_eq!(
        resolve_mldsa65_public_key_from(None, no_env, Some(&empty)).unwrap(),
        None
    );
    assert_eq!(
        resolve_mldsa65_public_key_from(None, no_env, None).unwrap(),
        None
    );
    #[cfg(unix)]
    {
        let linked = dir.path().join("linked");
        fs::create_dir_all(&linked).unwrap();
        std::os::unix::fs::symlink(&explicit, linked.join(RELEASE_MLDSA65_PUBLIC_KEY_FILE))
            .unwrap();
        assert!(resolve_mldsa65_public_key_from(None, no_env, Some(&linked)).is_err());
    }
}

/// The update lock admits one holder per prefix (two handles, as two processes would hold it) and
/// is free again once dropped; every OS (flock on unix, LockFileEx on Windows).
#[test]
fn the_prefix_lock_admits_one_update_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path().join("prefix");
    let first = lock_prefix(&prefix).unwrap();
    // A concurrent fork can retain this open file description until exec.
    #[cfg(unix)]
    let _inherited = first.file.try_clone().unwrap();
    let err = lock_prefix(&prefix).unwrap_err();
    assert!(
        err.contains("another goat2-host update is running"),
        "{err}"
    );
    drop(first);
    drop(lock_prefix(&prefix).unwrap());
}
