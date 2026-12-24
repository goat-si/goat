//! The release source end to end: a nightly host feed and the release public key beside goat2-host.

use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// A loopback release mirror; 404 for any path it does not serve.
pub(super) struct Mirror {
    pub(super) addr: std::net::SocketAddr,
    /// Every path asked for, in order.
    pub(super) requests: Arc<std::sync::Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Mirror {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A mirror serving the routes (path -> body) `routes` builds for its address.
pub(super) fn mirror(
    routes: impl FnOnce(std::net::SocketAddr) -> Vec<(String, Vec<u8>)>,
) -> Mirror {
    use std::io::Read as _;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let routes: std::collections::HashMap<String, Vec<u8>> = routes(addr).into_iter().collect();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    let thread = std::thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("")
                        .to_owned();
                    seen.lock().unwrap().push(path.clone());
                    match routes.get(&path) {
                        // A route whose body is "REDIRECT <url>" answers 302 to that URL.
                        Some(body) if body.starts_with(b"REDIRECT ") => {
                            let location = String::from_utf8_lossy(&body[9..]).into_owned();
                            let header = format!(
                                "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            );
                            let _ = stream.write_all(header.as_bytes());
                        }
                        // A route whose body is "STATUS <code>" answers that status, empty.
                        Some(body) if body.starts_with(b"STATUS ") => {
                            let code = String::from_utf8_lossy(&body[7..]).into_owned();
                            let header = format!(
                                "HTTP/1.1 {code} Status\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            );
                            let _ = stream.write_all(header.as_bytes());
                        }
                        Some(body) => {
                            let header = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(header.as_bytes());
                            let _ = stream.write_all(body);
                        }
                        None => {
                            let _ = stream.write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            );
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    Mirror {
        addr,
        requests,
        stop,
        thread: Some(thread),
    }
}

/// A server archive whose goat2-host reports `tag`, as the packager lays it out.
fn release_archive(out: &Path, tag: &str) {
    let (key, _) = release_source::host_platform().unwrap();
    let root = out
        .parent()
        .unwrap()
        .join(format!("src-{}", uuid::Uuid::new_v4().simple()));
    let stem = root.join(format!("goat2-host-{key}"));
    fs::create_dir_all(&stem).unwrap();
    write_server_pieces(&stem);
    fs::write(
        stem.join("goat2-host"),
        format!("#!/bin/sh\necho '{{\"version\":\"{tag}\"}}'\n"),
    )
    .unwrap();
    let status = std::process::Command::new("tar")
        .arg("-czf")
        .arg(out)
        .arg("-C")
        .arg(&root)
        .arg(format!("goat2-host-{key}"))
        .status()
        .unwrap();
    assert!(status.success());
}

/// The files a GitHub nightly serves under `releases/download/<tag>/` and its host feed at
/// `feeds/host-nightly.json` (scripts/release/publish-release.ts repositorySyncTargets), the sums
/// signed with `keypair`.
pub(super) fn nightly_release(
    dir: &Path,
    addr: std::net::SocketAddr,
    tag: &str,
    keypair: &ring::signature::Ed25519KeyPair,
) -> Vec<(String, Vec<u8>)> {
    use base64::Engine as _;
    let (key, asset) = release_source::host_platform().unwrap();
    let archive = dir.join(&asset);
    release_archive(&archive, tag);
    let sum = digest(&archive).unwrap();
    let release = format!("/goat-si/goat2-releases/releases/download/{tag}");
    let url = |file: &str| format!("http://{addr}{release}/{file}");
    let feed = serde_json::json!({
        "schemaVersion": 1,
        "tag": tag,
        "version": tag.trim_start_matches("goat2-v"),
        "channel": "nightly",
        "commit": "0".repeat(40),
        "shortSha": "0".repeat(12),
        "sha256sumsUrl": url("SHA256SUMS"),
        "archives": {
            key: {"fileName": asset, "url": url(&asset), "sha256": sum, "size": 1},
        },
    });
    let feed = serde_json::to_vec(&feed).unwrap();
    // The release lists its host feed in SHA256SUMS like every other file it publishes.
    let feed_sum: String = Sha256::digest(&feed)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let sums = format!("{sum}  {asset}\n{feed_sum}  host-nightly.json\n");
    let sig = format!(
        "{}\n",
        base64::engine::general_purpose::STANDARD.encode(keypair.sign(sums.as_bytes()))
    );
    vec![
        (
            "/goat-si/goat2-releases/main/feeds/host-nightly.json".to_owned(),
            feed,
        ),
        (format!("{release}/{asset}"), fs::read(&archive).unwrap()),
        // GitHub serves release files through a redirect to a signed URL with a query.
        (
            format!("{release}/SHA256SUMS"),
            format!("REDIRECT http://{addr}/signed/SHA256SUMS?X-Amz-Signature=abc").into_bytes(),
        ),
        (
            "/signed/SHA256SUMS?X-Amz-Signature=abc".to_owned(),
            sums.into_bytes(),
        ),
        (format!("{release}/SHA256SUMS.sig"), sig.into_bytes()),
    ]
}

pub(super) fn options(dir: &Path, base_url: String, public_key: Option<PathBuf>) -> Options {
    let data_dir = dir.join("data");
    fs::create_dir_all(&data_dir).unwrap();
    Options {
        archive: None,
        sha256: None,
        signature: None,
        public_key,
        mldsa65_signature: None,
        mldsa65_public_key: None,
        mldsa65_policy: None,
        base_url: Some(base_url),
        version: "latest".into(),
        prefix: dir.join("prefix"),
        data_dir,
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

/// A nightly build follows the host feed (GitHub's releases/latest skips prereleases): the feed
/// names the tag, the archive for this machine and SHA256SUMS; the signed sums are verified and
/// the staged goat2-host must report the tag.
#[test]
fn a_nightly_updates_from_the_host_feed() {
    let dir = tempfile::tempdir().unwrap();
    let tag = "goat2-v0.2.0-nightly.20261204.1";
    let (keypair, key_path) = generate_ed25519_keypair(dir.path(), "nightly");
    let mirror = mirror(|addr| nightly_release(dir.path(), addr, tag, &keypair));
    let feed = format!(
        "http://{}/goat-si/goat2-releases/main/feeds/host-nightly.json",
        mirror.addr
    );

    let staged =
        stage_and_publish(&options(dir.path(), feed.clone(), Some(key_path.clone()))).unwrap();
    assert_eq!(staged.version, tag);
    assert!(staged.target.join("goat2-host").is_file());

    // The feed names one release: asking it for another version is refused, naming it.
    let mut other = options(dir.path(), feed, Some(key_path));
    other.version = "goat2-v0.1.0".into();
    let err = stage_and_publish(&other).unwrap_err();
    assert!(err.contains("goat2-v0.1.0"), "{err}");
}

/// With no --public-key and no key in the environment, the release key the server archive ships
/// beside goat2-host (release-public-key.pem) verifies the release; explicit options still win;
/// with none at all the error names every place a key may come from.
#[test]
fn the_release_key_beside_goat2_host_is_the_default() {
    let dir = tempfile::tempdir().unwrap();
    let (_, key_path) = generate_ed25519_keypair(dir.path(), "shipped");
    let version_dir = dir.path().join("versions/goat2-v0.2.0");
    fs::create_dir_all(&version_dir).unwrap();
    fs::copy(&key_path, version_dir.join(RELEASE_PUBLIC_KEY_FILE)).unwrap();
    let no_env = |_: &str| None;
    let bare = options(dir.path(), "https://example.invalid/".into(), None);

    let found = resolve_public_key_bytes_from(&bare, no_env, Some(&version_dir)).unwrap();
    assert_eq!(found, fs::read(&key_path).unwrap());

    let (_, other_key) = generate_ed25519_keypair(dir.path(), "explicit");
    let explicit = options(
        dir.path(),
        "https://example.invalid/".into(),
        Some(other_key.clone()),
    );
    assert_eq!(
        resolve_public_key_bytes_from(&explicit, no_env, Some(&version_dir)).unwrap(),
        fs::read(&other_key).unwrap()
    );
    let inline = |name: &str| (name == "GOAT2_RELEASE_PUBLIC_KEY").then(|| "inline-key".to_owned());
    assert_eq!(
        resolve_public_key_bytes_from(&bare, inline, Some(&version_dir)).unwrap(),
        b"inline-key"
    );

    let empty = dir.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    let err = resolve_public_key_bytes_from(&bare, no_env, Some(&empty)).unwrap_err();
    assert!(
        err.contains(RELEASE_PUBLIC_KEY_FILE) && err.contains("--public-key"),
        "{err}"
    );
    // A link there is not the shipped key.
    let linked = dir.path().join("linked");
    fs::create_dir_all(&linked).unwrap();
    std::os::unix::fs::symlink(&key_path, linked.join(RELEASE_PUBLIC_KEY_FILE)).unwrap();
    assert!(resolve_public_key_bytes_from(&bare, no_env, Some(&linked)).is_err());
}

/// A `.curlrc` with `location` must not make curl follow a redirect before [next_hop] checks it:
/// the arguments start with `-q`. The same request without `-q` does follow it here, so the
/// hostile config is in effect for this test.
#[test]
fn a_curlrc_cannot_turn_redirects_back_on() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join(".curlrc"), "location\n").unwrap();
    let mirror = mirror(|addr| {
        vec![
            (
                "/first".to_owned(),
                format!("REDIRECT http://{addr}/second").into_bytes(),
            ),
            ("/second".to_owned(), b"second".to_vec()),
        ]
    });
    let url = url::Url::parse(&format!("http://{}/first", mirror.addr)).unwrap();
    let out = dir.path().join("out");
    let run = |args: &[String]| {
        let output = std::process::Command::new("curl")
            .args(args)
            .env("HOME", &home)
            .env("CURL_HOME", &home)
            .env("XDG_CONFIG_HOME", &home)
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let args = curl_args_for_url(&url, out.to_str().unwrap()).unwrap();
    assert_eq!(args[0], "-q");
    let written = run(&args);
    assert!(written.starts_with("302 "), "{written}");
    assert!(next_hop(&url, &written).unwrap().is_some());

    let without_q: Vec<String> = args
        .iter()
        .skip(1)
        .filter(|a| *a != "--max-redirs" && *a != "0")
        .cloned()
        .collect();
    let followed = run(&without_q);
    assert!(
        followed.starts_with("200"),
        "the .curlrc is in effect: {followed}"
    );
}

/// A host that trusts an ML-DSA-65 key fetches SHA256SUMS.mldsa65.sig beside SHA256SUMS (host feed
/// and plain release base alike). Only an HTTP 404 (also after an allowed redirect) is "absent":
/// prefer then stages on Ed25519 alone and require refuses. An inflated, empty or foreign signature,
/// a server error and a redirect off the allowed hosts are refused under both policies.
#[test]
fn a_pq_host_downloads_the_ml_dsa_signature_under_both_policies() {
    type MakeSig<'a> = &'a dyn Fn(&[u8], std::net::SocketAddr) -> Vec<u8>;
    use crate::update::pq::Policy;
    use crate::update::pq::tests::TestSigner;
    let tag = "goat2-v0.2.0-nightly.20261204.1";
    let release = format!("/goat-si/goat2-releases/releases/download/{tag}");
    let signer = TestSigner::new(77);
    let pem = signer.public_key_pem();
    let nightly = Some(release_source::Channel::Nightly);

    // mldsa: None strips the file, Some(body) serves body.
    let run = |mldsa: Option<MakeSig>, via_feed: bool, policy: Policy| {
        let dir = tempfile::tempdir().unwrap();
        let (keypair, key_path) = generate_ed25519_keypair(dir.path(), "nightly");
        let mirror = mirror(|addr| {
            let mut routes = nightly_release(dir.path(), addr, tag, &keypair);
            let sums = routes
                .iter()
                .find(|(path, _)| path.starts_with("/signed/SHA256SUMS"))
                .map(|(_, body)| body.clone())
                .unwrap();
            if let Some(make) = mldsa {
                routes.push((
                    format!("{release}/{}", pq::SIGNATURE_FILE),
                    make(&sums, addr),
                ));
            }
            routes.push(("/base/latest".to_owned(), format!("{tag}\n").into_bytes()));
            let served: Vec<(String, Vec<u8>)> = routes
                .iter()
                .filter_map(|(path, body)| {
                    path.strip_prefix(&format!("{release}/"))
                        .map(|file| (format!("/base/{tag}/{file}"), body.clone()))
                })
                .map(|(path, body)| {
                    if path.ends_with("/SHA256SUMS") {
                        (path, sums.clone())
                    } else {
                        (path, body)
                    }
                })
                .collect();
            routes.extend(served);
            routes
        });
        let base = if via_feed {
            format!(
                "http://{}/goat-si/goat2-releases/main/feeds/host-nightly.json",
                mirror.addr
            )
        } else {
            format!("http://{}/base/", mirror.addr)
        };
        let mut opts = options(dir.path(), base, Some(key_path));
        opts.mldsa65_policy = Some(policy);
        let result = stage_and_publish_trusting(&opts, nightly, Some(&pem));
        let published = dir.path().join("prefix/versions").join(tag).exists();
        (result, published)
    };

    let good = |sums: &[u8], _| signer.sign_sums(sums).into_bytes();
    let other_release = |_: &[u8], _| signer.sign_sums(b"ffff  older.tar.gz\n").into_bytes();
    let oversized = |_: &[u8], _| vec![b'A'; pq::MAX_SIGNATURE_FILE_BYTES as usize + 1];
    let empty = |_: &[u8], _| Vec::new();
    let server_error = |_: &[u8], _| b"STATUS 500".to_vec();
    let forbidden = |_: &[u8], _| b"STATUS 403".to_vec();
    let off_host = |_: &[u8], _| b"REDIRECT http://example.invalid/SHA256SUMS.mldsa65.sig".to_vec();
    // An allowed redirect (same loopback mirror) whose target is missing: absent, like a plain 404.
    let to_missing = |_: &[u8], addr: std::net::SocketAddr| {
        format!("REDIRECT http://{addr}/nothing/here.sig").into_bytes()
    };
    for via_feed in [true, false] {
        for policy in [Policy::Prefer, Policy::Require] {
            let (ok, published) = run(Some(&good), via_feed, policy);
            assert_eq!(ok.unwrap().version, tag, "feed={via_feed} {policy:?}");
            assert!(published);
            for (label, case) in [
                ("other release", &other_release as MakeSig),
                ("oversized", &oversized as MakeSig),
                ("empty", &empty as MakeSig),
                ("HTTP 500", &server_error as MakeSig),
                ("HTTP 403", &forbidden as MakeSig),
                ("redirect off host", &off_host as MakeSig),
            ] {
                let (result, published) = run(Some(case), via_feed, policy);
                assert!(result.is_err(), "{label} feed={via_feed} {policy:?}");
                assert!(
                    !published,
                    "{label} feed={via_feed} {policy:?} must publish nothing"
                );
            }
        }
        for (label, case) in [
            ("404", None),
            ("404 after a redirect", Some(&to_missing as MakeSig)),
        ] {
            let (ok, published) = run(case, via_feed, Policy::Prefer);
            assert_eq!(ok.unwrap().version, tag, "{label} feed={via_feed} prefer");
            assert!(published);
            let (result, published) = run(case, via_feed, Policy::Require);
            let err = result.unwrap_err();
            assert!(
                err.contains(pq::SIGNATURE_FILE),
                "{label} feed={via_feed}: {err}"
            );
            assert!(
                !published,
                "{label} feed={via_feed} require must publish nothing"
            );
        }
    }
}

/// The ML-DSA signature URL replaces the last path segment of the SHA256SUMS URL; a query, a
/// fragment or another file name is refused instead of being glued onto.
#[test]
fn the_ml_dsa_signature_url_sits_beside_sha256sums() {
    let parse = |s: &str| url::Url::parse(s).unwrap();
    assert_eq!(
        mldsa_signature_url_beside(&parse(
            "https://github.com/o/r/releases/download/t/SHA256SUMS"
        ))
        .unwrap()
        .as_str(),
        "https://github.com/o/r/releases/download/t/SHA256SUMS.mldsa65.sig"
    );
    for bad in [
        "https://github.com/o/r/releases/download/t/SHA256SUMS?x=1",
        "https://github.com/o/r/releases/download/t/SHA256SUMS#f",
        "https://github.com/o/r/releases/download/t/OTHERSHA256SUMS",
        "https://github.com/o/r/releases/download/t/sums",
    ] {
        assert!(mldsa_signature_url_beside(&parse(bad)).is_err(), "{bad}");
    }
}

/// Stages the nightly `tag` from its host feed as a build of `current` would, with `edit` applied to
/// the options and the routes, trusting `ring` (the release-build Ed25519 ring; the test key when None).
fn stage_from_feed_as(
    current: &str,
    tag: &str,
    ring: Option<&[&str]>,
    edit: impl FnOnce(&mut Options),
    routes_edit: impl FnOnce(&mut Vec<(String, Vec<u8>)>),
) -> Result<StagedRelease, String> {
    let dir = tempfile::tempdir().unwrap();
    let (keypair, key_path) = generate_ed25519_keypair(dir.path(), "release");
    let pem = fs::read_to_string(&key_path).unwrap();
    let own_ring = [pem.as_str()];
    let mirror = mirror(|addr| {
        let mut routes = nightly_release(dir.path(), addr, tag, &keypair);
        routes_edit(&mut routes);
        routes
    });
    let feed = format!(
        "http://{}/goat-si/goat2-releases/main/feeds/host-nightly.json",
        mirror.addr
    );
    // A release build never takes --public-key; a ring of None here means "the release key".
    let mut opts = options(dir.path(), feed, None);
    edit(&mut opts);
    stage_and_publish_as(
        &opts,
        &BuildTrust {
            current,
            // The ML-DSA-65 policy of a nightly: a stable build requires the owner's ML-DSA-65 key, which
            // no build has yet (pq.rs EMBEDDED_RELEASE_MLDSA65_PUBLIC_KEY_PEM). The target policy compares
            // against `current` whatever this says.
            channel: Some(release_source::Channel::Nightly),
            mldsa65: None,
            ed25519_ring: Some(ring.unwrap_or(&own_ring)),
        },
    )
}

/// Issue #4762: the automatic and fleet updates pass `--version <v>` resolved from an unsigned feed;
/// an older release named that way is refused like `latest`, unless --allow-downgrade.
#[test]
fn an_explicit_older_version_is_refused_without_allow_downgrade() {
    let tag = "goat2-v0.2.0-nightly.20261204.1";
    let now = "goat2-v0.2.0-nightly.20261206.1";
    let explicit = |o: &mut Options| o.version = tag.into();
    let err = stage_from_feed_as(now, tag, None, explicit, |_| {}).unwrap_err();
    assert!(err.contains("--allow-downgrade"), "{err}");
    let err = stage_from_feed_as(now, tag, None, |_| {}, |_| {}).unwrap_err();
    assert!(err.contains("--allow-downgrade"), "{err}");
    let staged = stage_from_feed_as(
        now,
        tag,
        None,
        |o| {
            o.version = tag.into();
            o.target_policy.allow_downgrade = true;
        },
        |_| {},
    )
    .unwrap();
    assert_eq!(staged.version, tag);
    // Same channel and newer: no flag needed.
    let older_build = "goat2-v0.1.0-nightly.20261201.1";
    assert_eq!(
        stage_from_feed_as(older_build, tag, None, explicit, |_| {})
            .unwrap()
            .version,
        tag
    );
}

/// Issue #4762: a stable host never takes a nightly (both are signed by the same key), however new.
#[test]
fn a_stable_build_refuses_a_nightly_without_allow_channel_switch() {
    let tag = "goat2-v0.2.0-nightly.20261204.1";
    let stable = "goat2-v0.1.0";
    let err = stage_from_feed_as(stable, tag, None, |_| {}, |_| {}).unwrap_err();
    assert!(err.contains("--allow-channel-switch"), "{err}");
    let staged = stage_from_feed_as(
        stable,
        tag,
        None,
        |o| o.target_policy.allow_channel_switch = true,
        |_| {},
    )
    .unwrap();
    assert_eq!(staged.version, tag);
}

/// Issue #4762: the host feed is trusted only when its exact bytes are listed in the signed SHA256SUMS:
/// a rewritten feed (here: its channel field) is refused before anything it names is staged.
#[test]
fn a_feed_not_listed_in_the_signed_sums_is_refused() {
    let tag = "goat2-v0.2.0-nightly.20261204.1";
    let now = "goat2-v0.1.0-nightly.20261201.1";
    let rewrite = |routes: &mut Vec<(String, Vec<u8>)>| {
        let (_, body) = routes
            .iter_mut()
            .find(|(path, _)| path.ends_with("/feeds/host-nightly.json"))
            .unwrap();
        let mut feed: serde_json::Value = serde_json::from_slice(body).unwrap();
        feed["commit"] = serde_json::Value::String("f".repeat(40));
        *body = serde_json::to_vec(&feed).unwrap();
    };
    let err = stage_from_feed_as(now, tag, None, |_| {}, rewrite).unwrap_err();
    assert!(err.contains("release feed"), "{err}");
    // A feed whose channel field disagrees with its tag is refused when it is read.
    let lying = |routes: &mut Vec<(String, Vec<u8>)>| {
        let (_, body) = routes
            .iter_mut()
            .find(|(path, _)| path.ends_with("/feeds/host-nightly.json"))
            .unwrap();
        let mut feed: serde_json::Value = serde_json::from_slice(body).unwrap();
        feed["channel"] = serde_json::Value::String("stable".into());
        *body = serde_json::to_vec(&feed).unwrap();
    };
    let err = stage_from_feed_as(now, tag, None, |_| {}, lying).unwrap_err();
    assert!(err.contains("channel"), "{err}");
}

/// Issue #4762: a release build verifies with its built-in Ed25519 ring only. A key named by hand is
/// Issue #4762: a release build verifies with its built-in Ed25519 ring only. A key named by hand is
/// refused unless it is in the ring, and a ring of two keys (rotation) accepts either.
#[test]
fn a_release_build_trusts_its_built_in_ring_only() {
    let tag = "goat2-v0.2.0-nightly.20261204.1";
    let now = "goat2-v0.1.0-nightly.20261201.1";
    let dir = tempfile::tempdir().unwrap();
    let (_, other_path) = generate_ed25519_keypair(dir.path(), "other");
    let other = fs::read_to_string(&other_path).unwrap();
    // A ring without the signing key: refused.
    let err = stage_from_feed_as(now, tag, Some(&[other.as_str()]), |_| {}, |_| {}).unwrap_err();
    assert!(err.contains("signature"), "{err}");
    // --public-key naming a key outside the ring: refused before anything is fetched.
    let err = stage_from_feed_as(
        now,
        tag,
        None,
        |o| o.public_key = Some(other_path.clone()),
        |_| {},
    )
    .unwrap_err();
    assert!(err.contains("built-in Ed25519"), "{err}");

    // Rotation: the release signs with the second key of a two-key ring.
    let bare = options(dir.path(), "https://example.invalid/".into(), None);
    let (signer_pair, signer_path) = generate_ed25519_keypair(dir.path(), "signer");
    let signer = fs::read_to_string(&signer_path).unwrap();
    let ring = [other.as_str(), signer.as_str()];
    let keys = resolve_public_keys_from(&bare, |_| None, None, Some(&ring)).unwrap();
    assert_eq!(keys.len(), 2);
    let payload = b"0000  goat2-host-linux-x64.tar.gz\n";
    let signature = signer_pair.sign(payload);
    verify_release_signature_any(payload, signature.as_ref(), &keys).unwrap();
    assert!(verify_release_signature_any(payload, signature.as_ref(), &keys[..1]).is_err());
    // The environment cannot add a key, and the file beside goat2-host is never read.
    let (_, stranger) = generate_ed25519_keypair(dir.path(), "stranger");
    let stranger_pem = fs::read_to_string(&stranger).unwrap();
    let env_inline =
        |name: &str| (name == "GOAT2_RELEASE_PUBLIC_KEY").then(|| stranger_pem.clone());
    assert!(resolve_public_keys_from(&bare, env_inline, None, Some(&ring)).is_err());
    let path_str = stranger.to_string_lossy().into_owned();
    let env_path = |name: &str| (name == "GOAT2_RELEASE_PUBLIC_KEY_PATH").then(|| path_str.clone());
    assert!(resolve_public_keys_from(&bare, env_path, None, Some(&ring)).is_err());
    // Naming a key that is in the ring is harmless.
    let ring_path = signer_path.to_string_lossy().into_owned();
    let env_ring =
        |name: &str| (name == "GOAT2_RELEASE_PUBLIC_KEY_PATH").then(|| ring_path.clone());
    assert_eq!(
        resolve_public_keys_from(&bare, env_ring, None, Some(&ring)).unwrap(),
        keys
    );
    let shipped_dir = dir.path().join("shipped");
    fs::create_dir_all(&shipped_dir).unwrap();
    fs::copy(&stranger, shipped_dir.join(RELEASE_PUBLIC_KEY_FILE)).unwrap();
    assert_eq!(
        resolve_public_keys_from(&bare, |_| None, Some(&shipped_dir), Some(&ring)).unwrap(),
        keys
    );
    // The compiled-in ring parses and holds the key Desktop bundles.
    let built_in = resolve_public_keys_from(
        &bare,
        |_| None,
        None,
        Some(EMBEDDED_RELEASE_ED25519_PUBLIC_KEYS),
    )
    .unwrap();
    let desktop = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/desktop/resources/release-public-key.pem"),
    )
    .unwrap();
    assert_eq!(
        built_in[0],
        decode_ed25519_public_key(&desktop).unwrap().to_vec()
    );
}

/// #4768: `--stage-only` keeps the verified archive and its signed checksums; the activation that
/// follows verifies them again offline and publishes the same version, with the mirror gone (the
/// dialog's detached `update --yes` used to download the whole release a second time).
#[test]
fn a_staged_release_is_activated_again_offline_without_a_second_download() {
    let dir = tempfile::tempdir().unwrap();
    let tag = "goat2-v0.2.0-nightly.20261209.1";
    let (keypair, key_path) = generate_ed25519_keypair(dir.path(), "nightly");
    let mirror = mirror(|addr| nightly_release(dir.path(), addr, tag, &keypair));
    let feed = format!(
        "http://{}/goat-si/goat2-releases/main/feeds/host-nightly.json",
        mirror.addr
    );
    let staged = stage_and_publish(&options(dir.path(), feed, Some(key_path.clone()))).unwrap();
    drop(mirror);

    let prefix = dir.path().join("prefix");
    let kept = activation::kept_release(&prefix, tag).expect("the staged release was kept");
    let mut offline = options(dir.path(), String::new(), Some(key_path));
    offline.base_url = None;
    offline.archive = Some(kept.clone());
    offline.version = tag.to_owned();
    let again = stage_and_publish(&offline).unwrap();
    assert_eq!(again, staged);

    // The kept archive is verified like any other: a changed byte is refused.
    let mut bytes = fs::read(&kept).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    fs::write(&kept, bytes).unwrap();
    assert!(stage_and_publish(&offline).is_err());
}
