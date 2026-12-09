//! The release source end to end: a nightly host feed and the release public key beside goat2-host.

use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// A loopback release mirror; 404 for any path it does not serve.
struct Mirror {
    addr: std::net::SocketAddr,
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
fn mirror(routes: impl FnOnce(std::net::SocketAddr) -> Vec<(String, Vec<u8>)>) -> Mirror {
    use std::io::Read as _;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let routes: std::collections::HashMap<String, Vec<u8>> = routes(addr).into_iter().collect();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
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
fn nightly_release(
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
    let sums = format!("{sum}  {asset}\n");
    let sig = format!(
        "{}\n",
        base64::engine::general_purpose::STANDARD.encode(keypair.sign(sums.as_bytes()))
    );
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
    vec![
        (
            "/goat-si/goat2-releases/main/feeds/host-nightly.json".to_owned(),
            serde_json::to_vec(&feed).unwrap(),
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

fn options(dir: &Path, base_url: String, public_key: Option<PathBuf>) -> Options {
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
        not_after_ms: None,
        go_file: None,
        fence_file: None,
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
