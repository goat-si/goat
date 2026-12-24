//! ML-DSA-65 release verification: real keys, real signatures, and every way a signature may be
//! missing, malformed, swapped or made for something else.
use super::*;
use base64::engine::general_purpose::STANDARD;
use ml_dsa::{B32, SigningKey};

const FIXTURE: &str = include_str!("tests/mldsa65_interop.json");

fn fixture() -> serde_json::Value {
    serde_json::from_str(FIXTURE).unwrap()
}

fn signing_key(seed: [u8; 32]) -> SigningKey<MlDsa65> {
    SigningKey::<MlDsa65>::from_seed(&B32::from(seed))
}

pub(crate) fn public_key_pem(key: &SigningKey<MlDsa65>) -> String {
    let mut der = SPKI_PREFIX.to_vec();
    der.extend_from_slice(&key.expanded_key().verifying_key().encode());
    let b64 = STANDARD.encode(&der);
    let lines: Vec<&str> = b64
        .as_bytes()
        .chunks(64)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect();
    format!(
        "-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n",
        lines.join("\n")
    )
}

pub(crate) fn signature_file(key: &SigningKey<MlDsa65>, payload: &[u8], ctx: &[u8]) -> String {
    let sig = key.expanded_key().sign_deterministic(payload, ctx).unwrap();
    format!("{}\n", STANDARD.encode(sig.encode()))
}

/// A test signer: a key from a fixed seed, its PEM, and signatures with the release context.
pub(crate) struct TestSigner {
    key: SigningKey<MlDsa65>,
}

impl TestSigner {
    pub(crate) fn new(seed_byte: u8) -> Self {
        Self {
            key: signing_key([seed_byte; 32]),
        }
    }
    pub(crate) fn public_key_pem(&self) -> String {
        public_key_pem(&self.key)
    }
    pub(crate) fn sign_sums(&self, sums: &[u8]) -> String {
        self.sign_with(sums, SHA256SUMS_CONTEXT)
    }
    pub(crate) fn sign_with(&self, payload: &[u8], context: &[u8]) -> String {
        signature_file(&self.key, payload, context)
    }
}

const SUMS: &[u8] = b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  goat2-host-linux-x64.tar.gz\n";

#[test]
fn node_openssl_signer_and_rust_verifier_agree_on_keys_and_signatures() {
    let fx = fixture();
    let seed: [u8; 32] = (0..32)
        .map(|i| {
            u8::from_str_radix(&fx["seedHex"].as_str().unwrap()[i * 2..i * 2 + 2], 16).unwrap()
        })
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let sums = fx["sha256sums"].as_str().unwrap().as_bytes();
    assert_eq!(
        fx["context"].as_str().unwrap().as_bytes(),
        SHA256SUMS_CONTEXT
    );
    // Same FIPS 204 KeyGen from the same seed: Node's SPKI equals ours byte for byte.
    let key = signing_key(seed);
    assert_eq!(fx["publicKeyPem"].as_str().unwrap(), public_key_pem(&key));
    let trusted = parse_public_key_pem(fx["publicKeyPem"].as_str().unwrap().as_bytes()).unwrap();
    // Node (the release signer) -> Rust verifier.
    let node_sig = format!("{}\n", fx["nodeSignatureBase64"].as_str().unwrap());
    verify_sums(sums, node_sig.as_bytes(), &trusted).unwrap();
    // Rust signer -> the fixture Node verifies (scripts/release/mldsa65-interop.test.ts).
    let rust_sig = signature_file(&key, sums, SHA256SUMS_CONTEXT);
    assert_eq!(
        rust_sig.trim_end(),
        fx["rustDeterministicSignatureBase64"].as_str().unwrap(),
        "regenerate the fixture's rustDeterministicSignatureBase64 with this value"
    );
    verify_sums(sums, rust_sig.as_bytes(), &trusted).unwrap();
    // The Node signature binds the context and the bytes.
    assert!(verify_sums(b"other", node_sig.as_bytes(), &trusted).is_err());
}

#[test]
fn valid_signature_verifies_and_any_tampering_fails() {
    let signer = TestSigner::new(7);
    let key = parse_public_key_pem(signer.public_key_pem().as_bytes()).unwrap();
    let sig = signer.sign_sums(SUMS);
    verify_sums(SUMS, sig.as_bytes(), &key).unwrap();
    // No trailing newline is fine too.
    verify_sums(SUMS, sig.trim_end().as_bytes(), &key).unwrap();

    let mut sums = SUMS.to_vec();
    sums[3] ^= 1;
    assert!(
        verify_sums(&sums, sig.as_bytes(), &key).is_err(),
        "tampered SHA256SUMS"
    );
    let mut appended = SUMS.to_vec();
    appended.extend_from_slice(b"ffff  evil\n");
    assert!(
        verify_sums(&appended, sig.as_bytes(), &key).is_err(),
        "appended line"
    );

    let mut bytes = STANDARD.decode(sig.trim_end()).unwrap();
    for at in [0, 100, SIGNATURE_BYTES - 1] {
        bytes[at] ^= 0x01;
        let flipped = format!("{}\n", STANDARD.encode(&bytes));
        assert!(
            verify_sums(SUMS, flipped.as_bytes(), &key).is_err(),
            "bit flip at {at}"
        );
        bytes[at] ^= 0x01;
    }

    let other = parse_public_key_pem(TestSigner::new(8).public_key_pem().as_bytes()).unwrap();
    assert!(
        verify_sums(SUMS, sig.as_bytes(), &other).is_err(),
        "wrong key"
    );
}

#[test]
fn signatures_made_for_another_context_never_verify() {
    let signer = TestSigner::new(9);
    let key = parse_public_key_pem(signer.public_key_pem().as_bytes()).unwrap();
    for ctx in [
        &b""[..],
        b"goat2-release-sha256sums-v2",
        b"goat2-desktop-feed-v1",
    ] {
        let sig = signature_file(&signer.key, SUMS, ctx);
        assert!(
            verify_sums(SUMS, sig.as_bytes(), &key).is_err(),
            "context {ctx:?}"
        );
    }
}

#[test]
fn signature_files_are_strict() {
    let signer = TestSigner::new(10);
    let key = parse_public_key_pem(signer.public_key_pem().as_bytes()).unwrap();
    let sig = signer.sign_sums(SUMS);
    let b64 = sig.trim_end();
    let raw = STANDARD.decode(b64).unwrap();
    let bad: Vec<(&str, Vec<u8>)> = vec![
        ("empty", Vec::new()),
        ("raw binary", raw.clone()),
        ("two newlines", format!("{b64}\n\n").into_bytes()),
        ("leading space", format!(" {b64}\n").into_bytes()),
        (
            "inner newline",
            format!("{}\n{}\n", &b64[..64], &b64[64..]).into_bytes(),
        ),
        (
            "missing last character",
            b64.as_bytes()[..b64.len() - 1].to_vec(),
        ),
        (
            "truncated",
            STANDARD.encode(&raw[..SIGNATURE_BYTES - 1]).into_bytes(),
        ),
        ("trailing data", {
            let mut longer = raw.clone();
            longer.push(0);
            STANDARD.encode(&longer).into_bytes()
        }),
        (
            "url-safe alphabet",
            base64::engine::general_purpose::URL_SAFE
                .encode(&raw)
                .into_bytes(),
        ),
        // Cross-signature: an Ed25519 signature file in the ML-DSA slot.
        (
            "ed25519 signature",
            format!("{}\n", STANDARD.encode([0x5a; 64])).into_bytes(),
        ),
        (
            "oversized",
            vec![b'A'; MAX_SIGNATURE_FILE_BYTES as usize + 1],
        ),
    ];
    for (label, file) in bad {
        assert!(
            verify_sums(SUMS, &file, &key).is_err(),
            "{label} must be refused"
        );
    }
    // A non-canonical last base64 character (nonzero trailing bits) is refused.
    let last = b64.trim_end_matches('=');
    let pad = &b64[last.len()..];
    let (head, tail) = last.split_at(last.len() - 1);
    let alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let idx = alphabet.find(tail).unwrap();
    let tweaked = alphabet.as_bytes()[idx | 1] as char;
    if tweaked.to_string() != tail {
        let non_canonical = format!("{head}{tweaked}{pad}");
        assert!(
            verify_sums(SUMS, non_canonical.as_bytes(), &key).is_err(),
            "non-canonical"
        );
    }
}

#[test]
fn public_keys_are_strict() {
    let pem = TestSigner::new(11).public_key_pem();
    parse_public_key_pem(pem.as_bytes()).unwrap();
    parse_public_key_pem(pem.replace('\n', "\r\n").as_bytes()).unwrap();
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    let der = STANDARD.decode(&body).unwrap();
    let as_pem = |der: &[u8]| {
        format!(
            "-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n",
            STANDARD.encode(der)
        )
    };
    let ed25519 = "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEAGb9ECWmEzf6FQbrBZ9w7lshQhqowtrbLDFw4rXAxZuE=\n-----END PUBLIC KEY-----\n";
    let mut wrong_oid = der.clone();
    wrong_oid[16] = 0x11; // ML-DSA-44's last OID arc
    let mut trailing = der.clone();
    trailing.push(0);
    let mut unused_bits = der.clone();
    unused_bits[21] = 1;
    let bad: Vec<(&str, String)> = vec![
        ("ed25519 key", ed25519.to_owned()),
        (
            "raw key bytes",
            String::from_utf8_lossy(&der[22..]).into_owned(),
        ),
        ("bare base64", body.clone()),
        ("wrong OID", as_pem(&wrong_oid)),
        ("trailing DER", as_pem(&trailing)),
        ("unused bits", as_pem(&unused_bits)),
        ("truncated", as_pem(&der[..der.len() - 1])),
        ("two blocks", format!("{pem}{pem}")),
        ("private label", pem.replace("PUBLIC KEY", "PRIVATE KEY")),
        ("space in body", pem.replacen("\n", "\n ", 2)),
        ("text after", format!("{pem}junk")),
    ];
    for (label, raw) in bad {
        assert!(
            parse_public_key_pem(raw.as_bytes()).is_err(),
            "{label} must be refused"
        );
    }
}

#[test]
fn trust_follows_the_build_channel_and_the_requested_policy() {
    use Policy::{Prefer, Require};
    let pem = TestSigner::new(12).public_key_pem();
    let other = TestSigner::new(13).public_key_pem();
    let stable = Some(Channel::Stable);
    let nightly = Some(Channel::Nightly);

    // Defaults: stable requires, nightly and local builds prefer.
    assert_eq!(policy_for(stable, None).unwrap(), Require);
    assert_eq!(policy_for(nightly, None).unwrap(), Prefer);
    assert_eq!(policy_for(None, None).unwrap(), Prefer);
    // Opt in to require anywhere; stable refuses prefer (no downgrade).
    for channel in [stable, nightly, None] {
        assert_eq!(policy_for(channel, Some(Require)).unwrap(), Require);
    }
    assert_eq!(policy_for(nightly, Some(Prefer)).unwrap(), Prefer);
    assert!(
        policy_for(stable, Some(Prefer))
            .unwrap_err()
            .contains("stable")
    );
    assert!(resolve_trust(stable, Some(&pem), None, Some(Prefer)).is_err());
    // Policy values are strict.
    assert_eq!(Policy::parse(" require\n").unwrap(), Require);
    for bad in ["", "Require", "off", "required", "prefer,require"] {
        assert!(Policy::parse(bad).is_err(), "{bad:?}");
    }
    for policy in [Prefer, Require] {
        assert_eq!(Policy::parse(policy.as_str()).unwrap(), policy);
    }

    // A built-in key is trusted on every channel.
    for channel in [stable, nightly, None] {
        assert!(
            resolve_trust(channel, Some(&pem), None, None)
                .unwrap()
                .key
                .is_some()
        );
    }
    // Without one: stable refuses, require refuses, nightly and local prefer on Ed25519 alone.
    assert!(
        resolve_trust(stable, None, None, None)
            .unwrap_err()
            .contains("stable")
    );
    for channel in [nightly, None] {
        let trust = resolve_trust(channel, None, None, None).unwrap();
        assert!(trust.key.is_none() && trust.policy == Prefer);
        assert!(resolve_trust(channel, None, None, Some(Require)).is_err());
    }
    // Overrides: local builds only, and they replace the built-in key there.
    for channel in [stable, nightly] {
        assert!(resolve_trust(channel, Some(&pem), Some(other.as_bytes()), None).is_err());
        assert!(resolve_trust(channel, None, Some(other.as_bytes()), None).is_err());
    }
    let local = resolve_trust(None, Some(&pem), Some(other.as_bytes()), None)
        .unwrap()
        .key
        .unwrap();
    let signer = TestSigner::new(13);
    verify_sums(SUMS, signer.sign_sums(SUMS).as_bytes(), &local).unwrap();
    // A broken built-in key or override is an error, never "no key".
    assert!(resolve_trust(nightly, Some("not a key"), None, None).is_err());
    assert!(resolve_trust(None, None, Some(b"not a key"), None).is_err());
}

/// GOAT2_RELEASE_MLDSA65_POLICY: unset or blank leaves the build's default; any value other than
/// prefer or require (a typo, "off", another case, non-Unicode bytes) is an error, never a default.
#[test]
fn the_policy_variable_fails_closed_on_anything_unexpected() {
    use std::ffi::OsStr;
    assert_eq!(policy_from_value(None).unwrap(), None);
    for blank in ["", "  ", "\n"] {
        assert_eq!(policy_from_value(Some(OsStr::new(blank))).unwrap(), None);
    }
    assert_eq!(
        policy_from_value(Some(OsStr::new("prefer"))).unwrap(),
        Some(Policy::Prefer)
    );
    assert_eq!(
        policy_from_value(Some(OsStr::new(" require\n"))).unwrap(),
        Some(Policy::Require)
    );
    for bad in [
        "off",
        "Require",
        "PREFER",
        "requier",
        "0",
        "false",
        "prefer require",
    ] {
        let err = policy_from_value(Some(OsStr::new(bad))).unwrap_err();
        assert!(err.contains(POLICY_ENV), "{bad:?}: {err}");
    }
    #[cfg(unix)]
    let not_unicode = {
        use std::os::unix::ffi::OsStrExt;
        OsStr::from_bytes(b"requir\xff").to_owned()
    };
    #[cfg(windows)]
    let not_unicode = {
        use std::os::windows::ffi::OsStringExt;
        // An unpaired surrogate after "require".
        let mut wide: Vec<u16> = "require".encode_utf16().collect();
        wide.push(0xd800);
        std::ffi::OsString::from_wide(&wide)
    };
    assert!(policy_from_value(Some(&not_unicode)).is_err());
}

/// The phase table: Ed25519 has already passed; this is the ML-DSA-65 half for every input.
#[test]
fn check_applies_the_two_phase_table() {
    use Policy::{Prefer, Require};
    let signer = TestSigner::new(21);
    let key = || Some(parse_public_key_pem(signer.public_key_pem().as_bytes()).unwrap());
    let good = signer.sign_sums(SUMS);
    let mut tampered_sums = SUMS.to_vec();
    tampered_sums[0] ^= 1;
    let mut flipped = STANDARD.decode(good.trim_end()).unwrap();
    flipped[50] ^= 1;
    let flipped = format!("{}\n", STANDARD.encode(&flipped));
    let truncated = format!(
        "{}\n",
        STANDARD.encode(&STANDARD.decode(good.trim_end()).unwrap()[..SIGNATURE_BYTES - 1])
    );
    let wrong_key = TestSigner::new(22).sign_sums(SUMS);
    let bad: [(&str, &[u8], &[u8]); 6] = [
        ("tampered SHA256SUMS", &tampered_sums, good.as_bytes()),
        ("tampered signature", SUMS, flipped.as_bytes()),
        ("wrong key", SUMS, wrong_key.as_bytes()),
        ("truncated", SUMS, truncated.as_bytes()),
        ("malformed", SUMS, b"not base64 at all\n"),
        ("empty", SUMS, b""),
    ];
    for policy in [Prefer, Require] {
        let trust = Trust { key: key(), policy };
        assert_eq!(
            check(&trust, SUMS, Some(good.as_bytes())).unwrap(),
            Outcome::Verified
        );
        for (label, sums, sig) in bad {
            assert!(
                check(&trust, sums, Some(sig)).is_err(),
                "{label} {policy:?}"
            );
        }
    }
    // Absent signature: prefer accepts on Ed25519 alone, require refuses.
    let prefer = Trust {
        key: key(),
        policy: Prefer,
    };
    assert_eq!(check(&prefer, SUMS, None).unwrap(), Outcome::Ed25519Only);
    let require = Trust {
        key: key(),
        policy: Require,
    };
    assert!(
        check(&require, SUMS, None)
            .unwrap_err()
            .contains(SIGNATURE_FILE)
    );
    // No key (prefer only, by construction): Ed25519 alone.
    let keyless = Trust {
        key: None,
        policy: Prefer,
    };
    assert_eq!(check(&keyless, SUMS, None).unwrap(), Outcome::Ed25519Only);
}

#[test]
fn the_built_in_key_and_the_committed_key_file_agree() {
    // The release workflow signs with ML-DSA-65 exactly when this file is committed
    // (scripts/release/release-types.ts RELEASE_MLDSA65_PUBLIC_KEY_REPO_PATH); the binaries must trust exactly it.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/update/release-mldsa65-public-key.pem");
    match EMBEDDED_RELEASE_MLDSA65_PUBLIC_KEY_PEM {
        Some(pem) => {
            parse_public_key_pem(pem.as_bytes()).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), pem);
        }
        None => assert!(
            !path.exists(),
            "{} is committed: set EMBEDDED_RELEASE_MLDSA65_PUBLIC_KEY_PEM to Some(include_str!(\"release-mldsa65-public-key.pem\"))",
            path.display()
        ),
    }
}
