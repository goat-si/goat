//! Delta updates end to end against a loopback release: a signed patch replaces the archive download,
//! recoverable problems download the full archive, and anything that looks like tampering stops.

use super::release_tests::{Mirror, mirror, nightly_release, options};
use super::*;
use crate::update::pq::tests::TestSigner;
use base64::Engine as _;
use goat2_host_kit::delta_ota::{
    DeltaDescriptor, DiffOptions, SignedDeltaManifest, encode_sha256_hex, generate_delta_bytes,
    sha256_bytes,
};
use release_source::Channel;

const OLD: &str = "goat2-v0.2.0-nightly.20261204.1";
const NEW: &str = "goat2-v0.2.0-nightly.20261205.1";

/// What one test changes about a release that would otherwise update by delta.
struct Setup {
    current: &'static str,
    base: Vec<u8>,
    patch: Vec<u8>,
    manifest: SignedDeltaManifest,
    /// Applied to the manifest JSON after it was signed.
    after_signing: Option<fn(&mut serde_json::Value)>,
    sign_mldsa: bool,
    require_mldsa: bool,
    no_delta: bool,
    allow_downgrade: bool,
    /// Routes to replace or, with None, to remove, by the end of their path.
    routes: Vec<(String, Option<String>)>,
    /// Runs on the prefix after the base was cached.
    prefix: Option<fn(&Path)>,
}

struct Outcome {
    result: Result<StagedRelease, String>,
    requests: Vec<String>,
    dir: tempfile::TempDir,
    key: PathBuf,
    /// The ML-DSA-65 key the release is signed with.
    mldsa_key: String,
}

impl Outcome {
    fn requested(&self, end: &str) -> usize {
        self.requests.iter().filter(|p| p.ends_with(end)).count()
    }
    fn full_downloads(&self) -> usize {
        self.requested(&asset())
    }
    fn versions(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.dir.path().join("prefix/versions"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != crate::update::serial::FEED_SERIAL_LOCK)
            .collect();
        names.sort();
        names
    }
}

fn asset() -> String {
    release_source::host_platform().unwrap().1
}

fn manifest_file() -> String {
    let (platform, _) = release_source::host_platform().unwrap();
    format!("delta-manifest-{platform}.json")
}

fn hex(bytes: &[u8]) -> String {
    encode_sha256_hex(&sha256_bytes(bytes))
}

/// Serves [NEW] with a delta from [OLD], as `edit` changes it, and stages it as a build of
/// `Setup::current` would.
fn update(edit: impl FnOnce(&mut Setup)) -> Outcome {
    let dir = tempfile::tempdir().unwrap();
    let (keypair, key_path) = generate_ed25519_keypair(dir.path(), "release");
    let pem = fs::read_to_string(&key_path).unwrap();
    let signer = TestSigner::new(42);
    let signer_pem = signer.public_key_pem();
    let (platform, asset) = release_source::host_platform().unwrap();
    let prefix = dir.path().join("prefix");
    let mut chosen = None;
    let served = mirror(|addr| {
        let mut routes = nightly_release(dir.path(), addr, NEW, &keypair);
        let target = fs::read(dir.path().join(&asset)).unwrap();
        // An earlier build's archive: the same bytes with a different middle.
        let mut base = target.clone();
        let middle = base.len() / 2;
        base[middle..middle + 40].fill(0x5a);
        let (patch, _) = generate_delta_bytes(&base, &target, &DiffOptions::default()).unwrap();
        let folder = format!("/goat-si/goat2-releases/releases/download/{NEW}");
        let url = format!("http://{addr}{folder}/update.g2dt");
        let mut setup = Setup {
            current: OLD,
            manifest: SignedDeltaManifest {
                schema_version: 1,
                to_version: NEW.into(),
                channel: Some("nightly".into()),
                platform: Some(platform.clone()),
                serial: Some(100),
                expires_at: Some("2999-01-01T00:00:00Z".into()),
                deltas: vec![DeltaDescriptor {
                    from_version: OLD.into(),
                    to_version: NEW.into(),
                    base_sha256: hex(&base),
                    target_sha256: hex(&target),
                    patch_sha256: hex(&patch),
                    patch_size: patch.len() as u64,
                    target_size: target.len() as u64,
                    url,
                }],
                ed25519_signature: String::new(),
                mldsa65_signature: None,
            },
            base,
            patch,
            after_signing: None,
            sign_mldsa: true,
            require_mldsa: false,
            no_delta: false,
            allow_downgrade: false,
            routes: Vec::new(),
            prefix: None,
        };
        edit(&mut setup);
        let payload = setup
            .manifest
            .canonical_signing_payload()
            .unwrap_or_default();
        setup.manifest.ed25519_signature =
            base64::engine::general_purpose::STANDARD.encode(keypair.sign(&payload));
        if setup.sign_mldsa {
            setup.manifest.mldsa65_signature = Some(
                signer
                    .sign_with(&payload, delta_manifest::DELTA_MANIFEST_MLDSA65_CONTEXT)
                    .trim_end()
                    .to_owned(),
            );
        }
        let mut manifest = serde_json::to_value(&setup.manifest).unwrap();
        if let Some(change) = setup.after_signing {
            change(&mut manifest);
        }
        routes.push((
            format!("{folder}/delta-manifest-{platform}.json"),
            serde_json::to_vec(&manifest).unwrap(),
        ));
        routes.push((format!("{folder}/update.g2dt"), setup.patch.clone()));
        let sums = routes
            .iter()
            .find(|(p, _)| p.starts_with("/signed/"))
            .unwrap()
            .1
            .clone();
        routes.push((
            format!("{folder}/{}", pq::SIGNATURE_FILE),
            signer.sign_sums(&sums).into_bytes(),
        ));
        for (end, body) in &setup.routes {
            routes.retain(|(path, _)| !path.ends_with(end.as_str()));
            if let Some(body) = body {
                routes.push((format!("{folder}/{end}"), body.clone().into_bytes()));
            }
        }
        chosen = Some(setup);
        routes
    });
    let setup = chosen.unwrap();
    fs::create_dir_all(prefix.join("versions")).unwrap();
    let cached = dir.path().join("cached");
    fs::write(&cached, &setup.base).unwrap();
    delta_base::store(&prefix, setup.current, &asset, &cached).unwrap();
    if let Some(change) = setup.prefix {
        change(&prefix);
    }
    let mut opts = options(dir.path(), feed_url(&served), None);
    opts.no_delta = setup.no_delta;
    opts.target_policy.allow_downgrade = setup.allow_downgrade;
    if setup.require_mldsa {
        opts.mldsa65_policy = Some(pq::Policy::Require);
    }
    let result = stage_and_publish_as(
        &opts,
        &BuildTrust {
            current: setup.current,
            channel: Some(Channel::Nightly),
            mldsa65: Some(&signer_pem),
            ed25519_ring: Some(&[pem.as_str()]),
        },
    );
    let requests = served.requests.lock().unwrap().clone();
    Outcome {
        result,
        requests,
        dir,
        key: key_path,
        mldsa_key: signer_pem,
    }
}

fn feed_url(served: &Mirror) -> String {
    format!(
        "http://{}/goat-si/goat2-releases/main/feeds/host-nightly.json",
        served.addr
    )
}

#[test]
fn a_cached_base_and_a_signed_patch_replace_the_archive_download() {
    for require in [false, true] {
        let done = update(|s| s.require_mldsa = require);
        assert_eq!(done.result.as_ref().unwrap().version, NEW);
        assert_eq!(done.requested("/update.g2dt"), 1);
        assert_eq!(done.full_downloads(), 0, "{:?}", done.requests);
        // The staged release was kept under its published name with the exact released bytes, so its
        // activation verifies it offline.
        let prefix = done.dir.path().join("prefix");
        let kept = activation::kept_release(&prefix, NEW).unwrap();
        assert_eq!(kept.file_name().unwrap().to_str().unwrap(), asset());
        assert_eq!(
            fs::read(&kept).unwrap(),
            fs::read(done.dir.path().join(asset())).unwrap()
        );
        let mut offline = options(done.dir.path(), String::new(), Some(done.key.clone()));
        offline.base_url = None;
        offline.archive = Some(kept);
        // The kept ML-DSA-65 signature is checked too, so this build has to trust the test's key.
        let staged = stage_and_publish_trusting(&offline, None, Some(&done.mldsa_key));
        assert_eq!(staged.unwrap().version, NEW);
    }
}

/// A custom feed may publish its sums under another name. It then has no place for a delta manifest, and
/// a build without an ML-DSA-65 key updates by full download as it did before deltas. It has no place for
/// the ML-DSA-65 signature either, so a build with a key refuses it before the archive is fetched.
#[test]
fn a_feed_with_another_sums_name_downloads_the_full_archive() {
    let dir = tempfile::tempdir().unwrap();
    let (keypair, key_path) = generate_ed25519_keypair(dir.path(), "release");
    let served = mirror(|addr| {
        let mut routes = nightly_release(dir.path(), addr, NEW, &keypair);
        let feed = String::from_utf8(routes[0].1.clone())
            .unwrap()
            .replace("/SHA256SUMS", "/checksums.txt");
        let sums = format!(
            "{}  {}\n{}  host-nightly.json\n",
            digest(&dir.path().join(asset())).unwrap(),
            asset(),
            hex(feed.as_bytes())
        );
        let signature =
            base64::engine::general_purpose::STANDARD.encode(keypair.sign(sums.as_bytes()));
        let folder = format!("/goat-si/goat2-releases/releases/download/{NEW}");
        routes[0].1 = feed.into_bytes();
        routes.push((format!("{folder}/checksums.txt"), sums.into_bytes()));
        routes.push((
            format!("{folder}/checksums.txt.sig"),
            signature.into_bytes(),
        ));
        routes
    });
    let opts = options(dir.path(), feed_url(&served), Some(key_path));
    let key = TestSigner::new(42).public_key_pem();
    let refused = stage_and_publish_trusting(&opts, None, Some(&key)).unwrap_err();
    assert!(refused.contains("must end with /SHA256SUMS"), "{refused}");
    let asked = served.requests.lock().unwrap().clone();
    assert!(!asked.iter().any(|path| path.ends_with(&asset())));
    let staged = stage_and_publish_trusting(&opts, None, None);
    assert_eq!(staged.unwrap().version, NEW);
    let requests = served.requests.lock().unwrap().clone();
    assert!(requests.iter().any(|path| path.ends_with(&asset())));
    assert!(!requests.iter().any(|path| path.contains("delta-manifest")));
}

#[test]
fn the_opt_out_is_read_from_its_variable_and_routed_from_its_flag() {
    for on in ["1", "true", " TRUE "] {
        assert!(delta_apply::disables_delta(on), "{on:?}");
    }
    for off in ["", "0", "false", "yes"] {
        assert!(!delta_apply::disables_delta(off), "{off:?}");
    }
    assert!(crate::service::updater::has_archive_update_args(&[
        "--no-delta".to_owned()
    ]));
}

type Edit = fn(&mut Setup);

#[test]
fn a_recoverable_problem_downloads_the_full_archive() {
    let cases: &[(&str, Edit)] = &[
        ("no manifest", |s| s.routes = vec![(manifest_file(), None)]),
        ("no patch", |s| {
            s.routes = vec![("update.g2dt".into(), None)]
        }),
        ("patch server error", |s| {
            s.routes = vec![("update.g2dt".into(), Some("STATUS 503".into()))];
        }),
        ("no base", |s| {
            s.prefix = Some(|p| fs::remove_dir_all(p.join(DELTA_BASE_DIR)).unwrap());
        }),
        ("damaged base", |s| s.base[7] ^= 1),
        ("base of another version", |s| {
            s.manifest.deltas[0].from_version = "goat2-v0.1.9".into()
        }),
        ("damaged patch", |s| {
            let last = s.patch.len() - 1;
            s.patch[last] ^= 1;
        }),
        ("corrupt op stream", |s| {
            let len = s.patch.len();
            s.patch[len - 20..].fill(0);
            s.manifest.deltas[0].patch_sha256 = hex(&s.patch);
        }),
        ("newer patch format", |s| {
            s.patch[4] = 9;
            s.manifest.deltas[0].patch_sha256 = hex(&s.patch);
        }),
        ("patch for another target", |s| {
            s.manifest.deltas[0].target_sha256 = "a".repeat(64)
        }),
        ("patch over the size limit", |s| {
            s.manifest.deltas[0].patch_size = 300 << 20
        }),
        ("target over the size limit", |s| {
            s.manifest.deltas[0].target_size = 600 << 20
        }),
        ("no deltas", |s| s.manifest.deltas.clear()),
    ];
    for (name, edit) in cases {
        let done = update(edit);
        let staged = done
            .result
            .as_ref()
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(staged.version, NEW, "{name}");
        assert_eq!(done.full_downloads(), 1, "{name}: {:?}", done.requests);
        assert_eq!(
            done.versions(),
            [format!(".kept-{NEW}"), NEW.to_owned()],
            "{name}: nothing of the attempt stays"
        );
    }
}

#[test]
fn tampering_or_a_policy_violation_stops_the_update_without_a_full_download() {
    let cases: &[(&str, &str, Edit)] = &[
        ("altered Ed25519 signature", "signature", |s| {
            s.after_signing = Some(|m| m["ed25519Signature"] = "A".repeat(86).into());
        }),
        ("field changed after signing", "signature", |s| {
            s.after_signing = Some(|m| m["serial"] = 101.into());
        }),
        ("altered ML-DSA-65 signature", "ML-DSA-65", |s| {
            s.after_signing = Some(|m| {
                let text = m["mldsa65Signature"].as_str().unwrap().to_owned();
                let first = if text.starts_with('A') { "B" } else { "A" };
                m["mldsa65Signature"] = format!("{first}{}", &text[1..]).into();
            });
        }),
        ("required ML-DSA-65 signature missing", "ML-DSA-65", |s| {
            s.sign_mldsa = false;
            s.require_mldsa = true;
        }),
        ("expired", "expired", |s| {
            s.manifest.expires_at = Some("2020-01-01T00:00:00Z".into());
        }),
        ("serial below the floor", "serial", |s| {
            s.prefix = Some(|p| {
                crate::update::serial::commit_feed_serial(&p.join("versions"), "nightly", 101)
                    .unwrap();
            });
        }),
        ("another platform", "platform", |s| {
            s.manifest.platform = Some("plan9-x64".into())
        }),
        ("another version", "targets", |s| {
            s.manifest.to_version = "goat2-v0.2.0-nightly.20261206.1".into();
            s.manifest.deltas.clear();
        }),
        ("plain http to a remote host", "URL", |s| {
            s.manifest.deltas[0].url = "http://releases.example/update.g2dt".into();
        }),
        ("redirect to a disallowed host", "URL", |s| {
            s.routes = vec![(
                "update.g2dt".into(),
                Some("REDIRECT http://releases.example/update.g2dt".into()),
            )];
        }),
        ("unknown manifest field", "manifest", |s| {
            s.after_signing = Some(|m| m["extra"] = true.into());
        }),
        ("symlinked base", "unsafe", |s| {
            s.prefix = Some(|p| {
                let base = p.join(DELTA_BASE_DIR).join(OLD).join(asset());
                fs::rename(&base, p.join("elsewhere")).unwrap();
                std::os::unix::fs::symlink(p.join("elsewhere"), &base).unwrap();
            });
        }),
        ("symlinked version folder", "unsafe", |s| {
            s.prefix = Some(|p| {
                let folder = p.join(DELTA_BASE_DIR).join(OLD);
                fs::rename(&folder, p.join("elsewhere")).unwrap();
                std::os::unix::fs::symlink(p.join("elsewhere"), &folder).unwrap();
            });
        }),
    ];
    for (name, says, edit) in cases {
        let done = update(edit);
        let error = done
            .result
            .as_ref()
            .err()
            .unwrap_or_else(|| panic!("{name}: updated"));
        assert!(
            error.contains(says) && error.contains("--no-delta"),
            "{name}: {error}"
        );
        assert_eq!(done.full_downloads(), 0, "{name}: {:?}", done.requests);
        assert!(
            !done.dir.path().join("prefix/versions").join(NEW).exists(),
            "{name}"
        );
    }
}

/// A manifest that cannot be read for any reason but "not published" stops, like the other optional
/// release file; it could be hiding one.
#[test]
fn a_manifest_the_server_fails_to_deliver_stops_the_update() {
    for body in [
        "STATUS 500".to_owned(),
        "STATUS 403".to_owned(),
        "x".repeat(256 * 1024 + 1),
    ] {
        let done = update(|s| s.routes = vec![(manifest_file(), Some(body.clone()))]);
        let error = done.result.as_ref().unwrap_err();
        assert!(
            error.contains("delta manifest") && error.contains("--no-delta"),
            "{error}"
        );
        assert_eq!(done.full_downloads(), 0);
    }
}

#[test]
fn no_delta_reinstall_and_downgrade_never_read_the_manifest() {
    let cases: [Edit; 3] = [
        |s| s.no_delta = true,
        |s| s.current = NEW,
        |s| {
            s.current = "goat2-v0.2.0-nightly.20261206.1";
            s.allow_downgrade = true;
        },
    ];
    for edit in cases {
        let done = update(edit);
        assert_eq!(done.result.as_ref().unwrap().version, NEW);
        assert_eq!(done.full_downloads(), 1);
        assert!(
            !done.requests.iter().any(|p| p.contains("delta-manifest")),
            "{:?}",
            done.requests
        );
    }
}

#[test]
fn the_base_cache_is_private_and_keeps_one_generation() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path();
    let put = |version: &str, body: &str| {
        let archive = prefix.join("verified");
        fs::write(&archive, body).unwrap();
        delta_base::store(prefix, version, "a.tar.gz", &archive)
    };
    assert!(
        delta_base::lookup(prefix, "v1", "a.tar.gz")
            .unwrap()
            .is_none()
    );
    put("v1", "one").unwrap();
    put("v1", "one again").unwrap();
    put("v2", "two").unwrap();
    // What an interrupted store leaves behind goes with the next one.
    fs::create_dir(prefix.join(DELTA_BASE_DIR).join(".incoming.dead")).unwrap();
    put("v3", "three").unwrap();
    let root = prefix.join(DELTA_BASE_DIR);
    let names: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["v3"]);
    assert_eq!(
        delta_base::lookup(prefix, "v3", "a.tar.gz")
            .unwrap()
            .unwrap()
            .sha256,
        hex(b"three")
    );
    for folder in [root.clone(), root.join("v3")] {
        assert_eq!(
            fs::metadata(folder).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    // A link in place of the cache is refused and its target left alone.
    fs::rename(&root, prefix.join("moved")).unwrap();
    std::os::unix::fs::symlink(prefix.join("moved"), &root).unwrap();
    assert!(
        put("v4", "four")
            .unwrap_err()
            .contains("not a real directory")
    );
    assert!(prefix.join("moved/v3/a.tar.gz").is_file());
}

/// The whole command, in a child process with its own home: it updates by delta, switches the
/// launchers and leaves the new archive as the only base.
#[test]
fn update_run_applies_a_delta_and_rotates_the_base() {
    const CHILD: &str = "GOAT2_TEST_DELTA_RUN_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir().unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        goat2_engine_api::process::scrub_host_runtime_env(&mut child);
        let status = child
            .arg("update_run_applies_a_delta_and_rotates_the_base")
            .env(CHILD, "1")
            .env("HOME", home.path())
            .env_remove("XDG_CONFIG_HOME")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let current = goat2_host_kit::build_info::version();
    let (keypair, key_path) = generate_ed25519_keypair(dir.path(), "release");
    let (platform, asset) = release_source::host_platform().unwrap();
    let prefix = dir.path().join("prefix");
    let cached = dir.path().join("cached");
    let served = mirror(|addr| {
        let mut routes = nightly_release(dir.path(), addr, NEW, &keypair);
        let target = fs::read(dir.path().join(&asset)).unwrap();
        let mut base = target.clone();
        base.truncate(target.len() - 64);
        fs::write(&cached, &base).unwrap();
        let (patch, _) = generate_delta_bytes(&base, &target, &DiffOptions::default()).unwrap();
        let folder = format!("/goat-si/goat2-releases/releases/download/{NEW}");
        let mut manifest = SignedDeltaManifest {
            schema_version: 1,
            to_version: NEW.into(),
            channel: Some("nightly".into()),
            platform: Some(platform.clone()),
            serial: Some(1),
            expires_at: None,
            deltas: vec![DeltaDescriptor {
                from_version: current.clone(),
                to_version: NEW.into(),
                base_sha256: hex(&base),
                target_sha256: hex(&target),
                patch_sha256: hex(&patch),
                patch_size: patch.len() as u64,
                target_size: target.len() as u64,
                url: format!("http://{addr}{folder}/update.g2dt"),
            }],
            ed25519_signature: String::new(),
            mldsa65_signature: None,
        };
        manifest.ed25519_signature = base64::engine::general_purpose::STANDARD
            .encode(keypair.sign(&manifest.canonical_signing_payload().unwrap()));
        routes.push((
            format!("{folder}/delta-manifest-{platform}.json"),
            manifest.to_canonical_json().unwrap(),
        ));
        routes.push((format!("{folder}/update.g2dt"), patch));
        routes
    });
    fs::create_dir_all(&prefix).unwrap();
    delta_base::store(&prefix, &current, &asset, &cached).unwrap();
    let mut opts = options(dir.path(), feed_url(&served), Some(key_path));
    opts.stage_only = false;
    let home = crate::config::home_dir().unwrap();
    let asked = crate::update::end_sessions::tests::host(&home.join(".goat2"), 200, "one");
    let said = run(&opts).unwrap();
    assert!(said.contains(NEW), "{said}");
    // Only Linux needs it: the host in this home ends its fenced sessions, and hears when the launchers are switched.
    let heard: &[bool] = if cfg!(target_os = "linux") {
        &[false, true]
    } else {
        &[]
    };
    assert_eq!(asked.try_iter().collect::<Vec<_>>(), heard);
    let requests = served.requests.lock().unwrap().clone();
    assert!(requests.iter().any(|p| p.ends_with("/update.g2dt")));
    assert!(
        !requests.iter().any(|p| p.ends_with(&asset)),
        "{requests:?}"
    );
    let launcher = home.join(".local/bin/goat2-host");
    assert!(
        fs::canonicalize(launcher)
            .unwrap()
            .ends_with(format!("versions/{NEW}/goat2-host"))
    );
    let base = delta_base::lookup(&prefix, NEW, &asset).unwrap().unwrap();
    assert_eq!(base.sha256, digest(&dir.path().join(&asset)).unwrap());
    assert!(
        delta_base::lookup(&prefix, &current, &asset)
            .unwrap()
            .is_none()
    );

    // With deltas off the full archive is installed and the cache is left as it was.
    opts.no_delta = true;
    fs::remove_dir_all(prefix.join(DELTA_BASE_DIR)).unwrap();
    run(&opts).unwrap();
    assert!(!prefix.join(DELTA_BASE_DIR).exists());
}
