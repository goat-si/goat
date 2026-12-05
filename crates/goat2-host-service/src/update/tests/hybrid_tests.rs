//! Hybrid release signatures end to end through [stage_and_publish_as]: local releases with
//! sibling SHA256SUMS / SHA256SUMS.sig / SHA256SUMS.mldsa65.sig and a nightly host feed. Keys are
//! throwaway and deterministic (release_signature::tests::{Ed, Pq}, fixed seeds).

use super::release_signature::tests::{Ed, Pq};
use super::release_signature::{HYBRID_PIN_FILE, MLDSA65_SUMS_SIGNATURE_FILE};
use super::release_tests::{mirror, nightly_release};
use super::*;

const NIGHTLY: &str = "goat2-v0.2.0-nightly.20261205.1";
const NIGHTLY_2: &str = "goat2-v0.2.0-nightly.20261205.2";
const STABLE: &str = "goat2-v1.0.0";

/// Keys on disk as the release ships them (PEM files).
struct Keys {
    ed: Ed,
    pq: Pq,
    ed_path: PathBuf,
    pq_path: PathBuf,
}

fn keys(dir: &Path) -> Keys {
    let (ed, pq) = (Ed::new(11), Pq::new(12));
    let ed_path = dir.join("release-public-key.pem");
    let pq_path = dir.join("release-public-key-mldsa65.pem");
    fs::write(&ed_path, ed.key()).unwrap();
    fs::write(&pq_path, pq.key()).unwrap();
    Keys {
        ed,
        pq,
        ed_path,
        pq_path,
    }
}

/// A local release folder: an archive whose goat2-host reports `tag` (and touches `ran` when a
/// sentinel is asked for), SHA256SUMS, its Ed25519 signature and, when `hybrid`, its ML-DSA-65 one.
fn local_release(dir: &Path, name: &str, tag: &str, keys: &Keys, hybrid: bool) -> PathBuf {
    let folder = dir.join(name);
    fs::create_dir_all(&folder).unwrap();
    let archive = folder.join("release.tar.gz");
    let ran = folder.join("ran");
    let script = format!(
        "#!/bin/sh\ntouch '{}'\necho '{{\"version\":\"{tag}\"}}'\n",
        ran.display()
    );
    archive_with_script(&archive, script.as_bytes());
    let sums = format!("{}  release.tar.gz\n", digest(&archive).unwrap());
    fs::write(folder.join("SHA256SUMS"), &sums).unwrap();
    fs::write(folder.join("SHA256SUMS.sig"), keys.ed.sign(sums.as_bytes())).unwrap();
    if hybrid {
        fs::write(
            folder.join(MLDSA65_SUMS_SIGNATURE_FILE),
            keys.pq.sign(sums.as_bytes()),
        )
        .unwrap();
    }
    archive
}

fn local_options(dir: &Path, archive: &Path, keys: &Keys, with_pq_key: bool) -> Options {
    let data_dir = dir.join("data");
    fs::create_dir_all(&data_dir).unwrap();
    Options {
        archive: Some(archive.to_path_buf()),
        sha256: None,
        signature: None,
        public_key: Some(keys.ed_path.clone()),
        mldsa65_signature: None,
        mldsa65_public_key: with_pq_key.then(|| keys.pq_path.clone()),
        base_url: None,
        version: "latest".into(),
        prefix: dir.join("prefix"),
        data_dir,
        yes: false,
        stage_only: true,
        restart_unmanaged: false,
        not_after_ms: None,
    }
}

/// Valid both: a hybrid release stages and pins the prefix. Downgrade: a later Ed25519-only
/// release into that prefix is refused, with the ML-DSA-65 key (signature missing) and without
/// it (the pin), and nothing is published.
#[test]
fn a_hybrid_release_pins_the_prefix_and_a_later_ed25519_only_release_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let keys = keys(dir.path());
    let first = local_release(dir.path(), "r1", NIGHTLY, &keys, true);
    let staged =
        stage_and_publish_as(&local_options(dir.path(), &first, &keys, true), NIGHTLY).unwrap();
    assert_eq!(staged.version, NIGHTLY);
    assert!(dir.path().join("prefix").join(HYBRID_PIN_FILE).is_file());

    let second = local_release(dir.path(), "r2", NIGHTLY_2, &keys, false);
    for with_key in [true, false] {
        let err = stage_and_publish_as(
            &local_options(dir.path(), &second, &keys, with_key),
            NIGHTLY,
        )
        .unwrap_err();
        assert!(err.contains("ML-DSA-65"), "{err}");
        assert!(
            !dir.path().join("r2/ran").exists(),
            "refused before the binary runs"
        );
    }
    assert!(!dir.path().join("prefix/versions").join(NIGHTLY_2).exists());
}

/// A Stable build refuses a release signed with Ed25519 alone (with or without a key here) and
/// takes a hybrid one.
#[test]
fn a_stable_build_refuses_an_ed25519_only_release() {
    let dir = tempfile::tempdir().unwrap();
    let keys = keys(dir.path());
    let ed_only = local_release(dir.path(), "ed", NIGHTLY, &keys, false);
    for with_key in [false, true] {
        let mut options = local_options(dir.path(), &ed_only, &keys, with_key);
        options.prefix = dir.path().join(format!("prefix-{with_key}"));
        let err = stage_and_publish_as(&options, STABLE).unwrap_err();
        assert!(err.contains("ML-DSA-65"), "{err}");
        assert!(!dir.path().join("ed/ran").exists());
    }
    let hybrid = local_release(dir.path(), "hy", NIGHTLY_2, &keys, true);
    let mut options = local_options(dir.path(), &hybrid, &keys, true);
    options.prefix = dir.path().join("prefix-hybrid");
    assert_eq!(
        stage_and_publish_as(&options, STABLE).unwrap().version,
        NIGHTLY_2
    );
}

/// A Stable release needs both signatures even on a Nightly host without an ML-DSA-65 key:
/// refused before the binary runs when the version is named, and before publish when only the
/// verified binary tells.
#[test]
fn a_stable_release_needs_both_signatures_on_a_nightly_host() {
    let dir = tempfile::tempdir().unwrap();
    let keys = keys(dir.path());
    let archive = local_release(dir.path(), "st", STABLE, &keys, false);
    let mut named = local_options(dir.path(), &archive, &keys, false);
    named.version = STABLE.into();
    let err = stage_and_publish_as(&named, NIGHTLY).unwrap_err();
    assert!(err.contains("Stable"), "{err}");
    assert!(!dir.path().join("st/ran").exists());

    let err = stage_and_publish_as(&local_options(dir.path(), &archive, &keys, false), NIGHTLY)
        .unwrap_err();
    assert!(err.contains("Stable"), "{err}");
    assert!(!dir.path().join("prefix/versions").join(STABLE).exists());
}

/// Tampered ML-DSA-65 signature: refused before the binary runs, nothing published, no pin.
#[test]
fn a_tampered_mldsa65_signature_is_refused_before_the_binary_runs() {
    let dir = tempfile::tempdir().unwrap();
    let keys = keys(dir.path());
    let archive = local_release(dir.path(), "t", NIGHTLY, &keys, true);
    let sums = fs::read(dir.path().join("t/SHA256SUMS")).unwrap();
    fs::write(
        dir.path().join("t").join(MLDSA65_SUMS_SIGNATURE_FILE),
        Pq::new(99).sign(&sums),
    )
    .unwrap();
    let err = stage_and_publish_as(&local_options(dir.path(), &archive, &keys, true), NIGHTLY)
        .unwrap_err();
    assert!(err.contains("ML-DSA-65"), "{err}");
    assert!(!dir.path().join("t/ran").exists());
    assert!(!dir.path().join("prefix").join(HYBRID_PIN_FILE).exists());
    assert!(!dir.path().join("prefix/versions").join(NIGHTLY).exists());
}

/// The D-2026-12-03-K rollout: a Nightly host with no ML-DSA-65 key takes an Ed25519-only
/// Nightly and pins nothing. The direct `<archive>.sig` form (no SHA256SUMS) still works there and
/// is refused once a key is trusted.
#[test]
fn a_nightly_host_without_a_key_still_takes_ed25519_only() {
    let dir = tempfile::tempdir().unwrap();
    let keys = keys(dir.path());
    let archive = local_release(dir.path(), "n", NIGHTLY, &keys, false);
    let staged =
        stage_and_publish_as(&local_options(dir.path(), &archive, &keys, false), NIGHTLY).unwrap();
    assert_eq!(staged.version, NIGHTLY);
    assert!(!dir.path().join("prefix").join(HYBRID_PIN_FILE).exists());

    let direct = dir.path().join("direct");
    fs::create_dir_all(&direct).unwrap();
    let direct_archive = direct.join("release.tar.gz");
    fs::copy(&archive, &direct_archive).unwrap();
    let mut sig = direct_archive.clone().into_os_string();
    sig.push(".sig");
    fs::write(&sig, keys.ed.sign(&fs::read(&direct_archive).unwrap())).unwrap();
    let mut direct_options = local_options(dir.path(), &direct_archive, &keys, false);
    direct_options.sha256 = Some(digest(&direct_archive).unwrap());
    direct_options.prefix = dir.path().join("prefix-direct");
    assert_eq!(
        stage_and_publish_as(&direct_options, NIGHTLY)
            .unwrap()
            .version,
        NIGHTLY
    );

    direct_options.prefix = dir.path().join("prefix-direct-key");
    direct_options.mldsa65_public_key = Some(keys.pq_path.clone());
    let err = stage_and_publish_as(&direct_options, NIGHTLY).unwrap_err();
    assert!(err.contains("ML-DSA-65"), "{err}");
}

/// The host feed download fetches SHA256SUMS.mldsa65.sig beside SHA256SUMS.sig when a key is
/// trusted: a hybrid feed stages and pins; the same feed without it is refused.
#[test]
fn a_hybrid_host_feed_needs_its_mldsa65_signature() {
    let dir = tempfile::tempdir().unwrap();
    let keys = keys(dir.path());
    let pq_sig = std::sync::Arc::new(std::sync::Mutex::new(None::<Vec<u8>>));
    let release = format!("/goat-si/goat2-releases/releases/download/{NIGHTLY}");
    let serve = |with_pq: bool, sub: &str| {
        let sub_dir = dir.path().join(sub);
        fs::create_dir_all(&sub_dir).unwrap();
        let (ed_pair, pq) = (&keys.ed.pair, &keys.pq);
        let release = release.clone();
        let pq_sig = std::sync::Arc::clone(&pq_sig);
        mirror(move |addr| {
            let mut routes = nightly_release(&sub_dir, addr, NIGHTLY, ed_pair);
            let sums = routes
                .iter()
                .find(|(path, _)| path.starts_with("/signed/SHA256SUMS"))
                .map(|(_, body)| body.clone())
                .unwrap();
            if with_pq {
                let sig = pq.sign(&sums);
                *pq_sig.lock().unwrap() = Some(sig.clone());
                routes.push((format!("{release}/{MLDSA65_SUMS_SIGNATURE_FILE}"), sig));
            }
            routes
        })
    };
    let feed_options = |addr: std::net::SocketAddr, prefix: &str| {
        let data_dir = dir.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();
        Options {
            archive: None,
            sha256: None,
            signature: None,
            public_key: Some(keys.ed_path.clone()),
            mldsa65_signature: None,
            mldsa65_public_key: Some(keys.pq_path.clone()),
            base_url: Some(format!(
                "http://{addr}/goat-si/goat2-releases/main/feeds/host-nightly.json"
            )),
            version: "latest".into(),
            prefix: dir.path().join(prefix),
            data_dir,
            yes: false,
            stage_only: true,
            restart_unmanaged: false,
            not_after_ms: None,
        }
    };

    let hybrid = serve(true, "feed-hybrid");
    let staged = stage_and_publish_as(&feed_options(hybrid.addr, "p-hybrid"), NIGHTLY).unwrap();
    assert_eq!(staged.version, NIGHTLY);
    assert!(pq_sig.lock().unwrap().is_some());
    assert!(dir.path().join("p-hybrid").join(HYBRID_PIN_FILE).is_file());
    drop(hybrid);

    let ed_only = serve(false, "feed-ed");
    let err = stage_and_publish_as(&feed_options(ed_only.addr, "p-ed"), NIGHTLY).unwrap_err();
    assert!(
        !dir.path().join("p-ed/versions").join(NIGHTLY).exists(),
        "{err}"
    );
}

/// The CLI names the ML-DSA-65 signature and key for a local archive.
#[test]
fn the_mldsa65_flags_parse() {
    let dir = tempfile::tempdir().unwrap();
    let arg = |p: PathBuf| p.to_string_lossy().into_owned();
    let base = vec![
        "--archive".to_owned(),
        arg(dir.path().join("release.tar.gz")),
        "--prefix".to_owned(),
        arg(dir.path().join("prefix")),
        "--data-dir".to_owned(),
        arg(dir.path().join("data")),
    ];
    let mut args = base.clone();
    args.extend([
        "--mldsa65-signature".to_owned(),
        arg(dir.path().join("s.sig")),
        "--mldsa65-public-key".to_owned(),
        arg(dir.path().join("k.pem")),
    ]);
    let parsed = Options::parse(args).unwrap();
    assert_eq!(parsed.mldsa65_signature, Some(dir.path().join("s.sig")));
    assert_eq!(parsed.mldsa65_public_key, Some(dir.path().join("k.pem")));
    let mut missing = base;
    missing.push("--mldsa65-public-key".to_owned());
    assert!(
        Options::parse(missing)
            .unwrap_err()
            .contains("--mldsa65-public-key")
    );
}

/// One update per prefix at a time (review R1 P1): while another update holds the prefix, from
/// verification through activation, a second one, Ed25519-only or hybrid, is refused before its
/// binary runs and publishes nothing. So an Ed25519-only update cannot finish after a concurrent
/// hybrid one pinned the prefix: it either finished before, or it now meets the pin.
#[test]
fn a_concurrent_update_of_the_same_prefix_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let keys = keys(dir.path());
    let ed_only = local_release(dir.path(), "ed", NIGHTLY, &keys, false);
    let hybrid = local_release(dir.path(), "hy", NIGHTLY_2, &keys, true);
    let prefix = dir.path().join("prefix");

    // Another update (a separate lock handle: the same as another process) holds the prefix.
    let in_flight = super::release_signature::lock_prefix(&prefix).unwrap();
    for (archive, name) in [(&ed_only, "ed"), (&hybrid, "hy")] {
        let err = stage_and_publish_as(&local_options(dir.path(), archive, &keys, true), NIGHTLY)
            .unwrap_err();
        assert!(
            err.contains("another goat2-host update is running"),
            "{err}"
        );
        assert!(!dir.path().join(name).join("ran").exists());
    }
    let mut run_options = local_options(dir.path(), &ed_only, &keys, false);
    run_options.stage_only = false;
    run_options.yes = true;
    let err = run(&run_options).unwrap_err();
    assert!(
        err.contains("another goat2-host update is running"),
        "{err}"
    );
    assert!(!prefix.join("versions").exists());
    assert!(!prefix.join(HYBRID_PIN_FILE).exists());
    drop(in_flight);

    // The hybrid update runs alone and pins; the Ed25519-only one that follows meets the pin.
    stage_and_publish_as(&local_options(dir.path(), &hybrid, &keys, true), NIGHTLY).unwrap();
    let err = stage_and_publish_as(&local_options(dir.path(), &ed_only, &keys, false), NIGHTLY)
        .unwrap_err();
    assert!(err.contains("downgrade"), "{err}");
    assert!(!prefix.join("versions").join(NIGHTLY).exists());
}
