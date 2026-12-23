use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use super::*;

/// G36 live: a real helper answers its own grants without prompting.
#[tokio::test]
#[ignore = "real macOS: needs GOAT2_CUA_HELPER (a built GOAT 2 Computer Use .app)"]
async fn a_helper_answers_its_own_grants() {
    let app = std::env::var_os(super::super::driver::HELPER_ENV).expect("GOAT2_CUA_HELPER");
    let app = HelperApp::at(Path::new(&app)).expect("a signed GOAT 2 helper");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let grants = grants(&app, false, deadline).await.expect("grants");
    eprintln!("grants: {grants:?}");
}

#[test]
fn greeting_parser_requires_protocol_1_and_matching_bundle_id() {
    let ok = parse_greeting_line(
        r#"{"type":"hello","protocol":1,"pid":123,"bundleId":"si.goat.goat2.nightly.computer-use"}"#,
        "si.goat.goat2.nightly.computer-use",
    )
    .unwrap();
    assert_eq!(ok.pid, 123);
    assert_eq!(ok.bundle_id, "si.goat.goat2.nightly.computer-use");

    // Wrong protocol version rejected.
    assert!(matches!(
        parse_greeting_line(
            r#"{"type":"hello","protocol":2,"pid":123,"bundleId":"si.goat.goat2.nightly.computer-use"}"#,
            "si.goat.goat2.nightly.computer-use",
        ),
        Err(HelperProbeError::InvalidHello(_))
    ));
    // Missing protocol rejected.
    assert!(matches!(
        parse_greeting_line(
            r#"{"type":"hello","pid":123,"bundleId":"si.goat.goat2.nightly.computer-use"}"#,
            "si.goat.goat2.nightly.computer-use",
        ),
        Err(HelperProbeError::InvalidHello(_))
    ));
    // Bundle ID mismatch rejected.
    assert!(matches!(
        parse_greeting_line(
            r#"{"type":"hello","protocol":1,"pid":123,"bundleId":"com.evil.helper"}"#,
            "si.goat.goat2.nightly.computer-use",
        ),
        Err(HelperProbeError::InvalidHello(_))
    ));
    // Explicit refusal parsed cleanly.
    assert!(matches!(
        parse_greeting_line(
            r#"{"type":"refused","reason":"untrusted_parent","message":"not team U9ATA49N28"}"#,
            "si.goat.goat2.nightly.computer-use",
        ),
        Err(HelperProbeError::Refused { ref reason, .. }) if reason == "untrusted_parent"
    ));
}

// ---- Zero legacy fallback & atomic installer tests ----

/// GOAT 2's helper hello features (`main.swift` runService with frame capture available).
fn goat2_features() -> Vec<String> {
    [
        "watch",
        "frames",
        "framesPrivacy",
        "captureCheck",
        "sessions",
        "overlayAck",
    ]
    .map(str::to_owned)
    .to_vec()
}

#[test]
fn goat2_helper_features_name_what_an_older_generation_lacks() {
    assert!(missing_goat2_helper_features(&goat2_features()).is_empty());
    // GOAT 2's helper without frame capture: no frames, so framesPrivacy is not required.
    let no_frames = ["watch", "sessions", "overlayAck"]
        .map(str::to_owned)
        .to_vec();
    assert!(missing_goat2_helper_features(&no_frames).is_empty());
    // An older generation lacking overlayAck and framesPrivacy is rejected.
    let legacy = ["watch", "frames", "captureCheck", "sessions"]
        .map(str::to_owned)
        .to_vec();
    assert_eq!(
        missing_goat2_helper_features(&legacy),
        vec!["overlayAck", "framesPrivacy"]
    );
    assert_eq!(
        missing_goat2_helper_features(&[]),
        vec!["sessions", "overlayAck"]
    );
    assert_eq!(
        hello_features(&json!({"features": ["watch", 3, null, "sessions"]})),
        vec!["watch".to_owned(), "sessions".to_owned()]
    );
    assert!(hello_features(&json!({"features": "watch"})).is_empty());
}

#[test]
fn greeting_parser_keeps_the_hello_features() {
    let hello = parse_greeting_line(
        r#"{"type":"hello","protocol":1,"pid":5,"bundleId":"si.goat.goat2.computer-use","features":["watch","sessions","overlayAck"]}"#,
        "si.goat.goat2.computer-use",
    )
    .unwrap();
    assert_eq!(hello.features, ["watch", "sessions", "overlayAck"]);
    assert!(require_goat2_helper_features(&hello).is_ok());
}

/// Zero legacy fallback: packaged hosts use only GOAT 2's own helper bundle.
#[tokio::test]
async fn goat2_own_helper_resolves_without_legacy_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("GOAT 2 (Dev).app");
    let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
    FakeInstallerOps::write_fake_bundle(
        &source,
        &FakeBundleMeta {
            cdhash: "gen1".into(),
            team: None,
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    let bundled = HelperApp {
        app: source.clone(),
        executable: source.join("Contents/MacOS/GOAT Computer Use"),
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        source: HelperSource::Bundled,
    };
    let data = dir.path().join("data");
    let resolution = resolve_packaged_helper(
        PackagedHelperInput {
            app_bundle: app,
            bundled: Some(bundled),
            data_dir: &data,
            busy: false,
        },
        &FakeInstallerOps::new(None),
    )
    .await;
    let helper = resolution.helper.expect("GOAT 2 helper");
    assert_eq!(helper.source, HelperSource::Bundled);
    assert_eq!(helper.app, source);
    assert_eq!(resolution.diagnostic_reason, None);
}

/// Negative zero-fallback test: when a packaged build is missing its own bundled helper, it
/// fails closed with an actionable diagnostic and NEVER scans or executes legacy helper paths
/// under `~/.goat/desktop*/userdata/computer-use-helper/`.
#[tokio::test]
async fn packaged_host_missing_bundled_helper_fails_closed_and_never_touches_legacy_paths() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let marker = dir.path().join("legacy-executed.marker");

    // Plant plausible legacy helper bundles at both historical v1 paths with executable traps.
    for rel in [
        ".goat/desktop-nightly/userdata/computer-use-helper/GOAT Computer Use.app",
        ".goat/desktop/userdata/computer-use-helper/GOAT Computer Use.app",
    ] {
        let legacy_bundle = home.join(rel);
        let macos = legacy_bundle.join("Contents/MacOS");
        let driver_dir = legacy_bundle.join("Contents/Resources/cua-driver");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::create_dir_all(&driver_dir).unwrap();
        #[cfg(unix)]
        {
            let trap = format!("#!/bin/sh\necho touched >> {:?}\nexit 0\n", marker);
            super::super::test_script::write_fake_executable(
                &macos.join("GOAT Computer Use"),
                &trap,
            );
            super::super::test_script::write_fake_executable(&driver_dir.join("cua-driver"), &trap);
        }
        #[cfg(not(unix))]
        {
            std::fs::write(macos.join("GOAT Computer Use"), b"legacy").unwrap();
            std::fs::write(driver_dir.join("cua-driver"), b"legacy").unwrap();
        }
    }

    let app = dir.path().join("GOAT 2.app");
    let host_exe = app.join("Contents/Resources/bin/goat2-host");
    std::fs::create_dir_all(host_exe.parent().unwrap()).unwrap();
    std::fs::write(&host_exe, b"host").unwrap();
    let data = dir.path().join("data");

    // Direct packaged-helper call fails closed with actionable diagnostic.
    let direct = resolve_packaged_helper(
        PackagedHelperInput {
            app_bundle: app.clone(),
            bundled: None,
            data_dir: &data,
            busy: false,
        },
        &FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM)),
    )
    .await;
    assert_eq!(direct.helper, None);
    let note = direct
        .diagnostic_reason
        .as_deref()
        .expect("missing bundled helper must report actionable diagnostic");
    assert!(
        note.contains("Contents/Helpers") && note.contains("reinstall"),
        "{note}"
    );

    // Full resolve_helper call passing the legacy home directory also fails closed and never
    // executes any legacy binary.
    let resolved = resolve_helper(&data, Some(&host_exe), Some(&home), None, false).await;
    assert_eq!(resolved.helper, None);
    assert!(
        resolved
            .diagnostic_reason
            .as_deref()
            .is_some_and(|n| n.contains("Contents/Helpers")),
        "{resolved:?}"
    );
    assert!(
        !marker.exists(),
        "legacy helper paths must never be executed"
    );
}

/// Negative zero-fallback test: when GOAT 2's bundled helper fails signature/policy checks,
/// packaged resolution fails closed with the refusal diagnostic rather than falling back.
#[tokio::test]
async fn packaged_host_with_unusable_bundled_helper_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("GOAT 2 (Dev).app");
    let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
    FakeInstallerOps::write_fake_bundle(
        &source,
        &FakeBundleMeta {
            cdhash: "badteam1".into(),
            team: Some("EVIL123456".into()),
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    let bundled = HelperApp {
        app: source.clone(),
        executable: source.join("Contents/MacOS/GOAT Computer Use"),
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        source: HelperSource::Bundled,
    };
    let data = dir.path().join("data");
    let resolution = resolve_packaged_helper(
        PackagedHelperInput {
            app_bundle: app,
            bundled: Some(bundled),
            data_dir: &data,
            busy: false,
        },
        &FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM)),
    )
    .await;
    assert_eq!(resolution.helper, None);
    let note = resolution
        .diagnostic_reason
        .as_deref()
        .expect("policy failure diagnostic");
    assert!(note.contains("own team"), "{note}");
}

struct FakeBundleMeta {
    cdhash: String,
    team: Option<String>,
    bundle_id: String,
    driver: String,
    valid_seal: bool,
}

struct FakeInstallerOps {
    app_team: Option<String>,
    versions: Mutex<HashMap<String, String>>,
    downgrade_override: std::sync::atomic::AtomicBool,
    grants_by_cdhash: Mutex<HashMap<String, HelperGrants>>,
    fail_probe_cdhash: Mutex<Option<String>>,
    copy_tamper: Mutex<bool>,
    busy: std::sync::atomic::AtomicBool,
    become_busy_on_probe: std::sync::atomic::AtomicBool,
}

impl FakeInstallerOps {
    fn new(app_team: Option<&str>) -> Self {
        Self {
            app_team: app_team.map(str::to_owned),
            versions: Mutex::new(HashMap::new()),
            downgrade_override: std::sync::atomic::AtomicBool::new(false),
            grants_by_cdhash: Mutex::new(HashMap::new()),
            fail_probe_cdhash: Mutex::new(None),
            copy_tamper: Mutex::new(false),
            busy: std::sync::atomic::AtomicBool::new(false),
            become_busy_on_probe: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn write_fake_bundle(path: &Path, meta: &FakeBundleMeta) {
        std::fs::create_dir_all(path.join("Contents/MacOS")).unwrap();
        std::fs::write(path.join("Contents/MacOS/GOAT Computer Use"), b"bin").unwrap();
        let text = format!(
            "{}|{}|{}|{}|{}\n",
            meta.cdhash,
            meta.team.as_deref().unwrap_or(""),
            meta.bundle_id,
            meta.driver,
            meta.valid_seal
        );
        std::fs::write(path.join("meta.txt"), text).unwrap();
    }

    fn read_meta(path: &Path) -> Option<FakeBundleMeta> {
        let text = std::fs::read_to_string(path.join("meta.txt")).ok()?;
        let parts: Vec<&str> = text.trim().split('|').collect();
        if parts.len() != 5 {
            return None;
        }
        Some(FakeBundleMeta {
            cdhash: parts[0].to_owned(),
            team: (!parts[1].is_empty()).then(|| parts[1].to_owned()),
            bundle_id: parts[2].to_owned(),
            driver: parts[3].to_owned(),
            valid_seal: parts[4] == "true",
        })
    }
}

#[async_trait]
impl InstallerOps for FakeInstallerOps {
    async fn bundle_version(&self, bundle: &Path) -> Option<String> {
        self.versions
            .lock()
            .unwrap()
            .get(&Self::read_meta(bundle)?.cdhash)
            .cloned()
    }
    async fn bundle_display_name(&self, bundle: &Path) -> Option<String> {
        super::super::permissions::read_bundle_display_name(bundle)
    }
    fn allow_downgrade(&self) -> bool {
        self.downgrade_override.load(Ordering::SeqCst)
    }

    async fn signature(&self, bundle: &Path) -> Option<CodeSignatureInfo> {
        if let Some(name) = bundle.file_name().and_then(OsStr::to_str) {
            let app_bundle_id = match name {
                "GOAT 2 (Dev).app" => Some("si.goat.goat2.dev"),
                "GOAT 2 (Nightly).app" => Some("si.goat.goat2.nightly"),
                "GOAT 2.app" => Some("si.goat.goat2"),
                _ => None,
            };
            if let Some(bundle_id) = app_bundle_id {
                return Some(CodeSignatureInfo {
                    bundle_id: bundle_id.into(),
                    cdhash: "app001".into(),
                    team_id: self.app_team.clone(),
                });
            }
        }
        let meta = Self::read_meta(bundle)?;
        Some(CodeSignatureInfo {
            bundle_id: meta.bundle_id,
            cdhash: meta.cdhash,
            team_id: meta.team,
        })
    }

    async fn satisfies(&self, bundle: &Path, requirement: &str) -> bool {
        let Some(meta) = Self::read_meta(bundle) else {
            return false;
        };
        let Some(team) = meta.team else {
            return false;
        };
        meta.valid_seal
            && requirement.contains(&format!("\"{team}\""))
            && requirement.contains(&format!("\"{}\"", meta.bundle_id))
    }

    async fn copy_bundle(&self, from: &Path, to: &Path) -> Result<(), String> {
        let Some(mut meta) = Self::read_meta(from) else {
            return Err("source missing".into());
        };
        if *self.copy_tamper.lock().unwrap() {
            meta.valid_seal = false;
        }
        Self::write_fake_bundle(to, &meta);
        Ok(())
    }

    async fn driver_version_ok(&self, bundle: &Path) -> bool {
        Self::read_meta(bundle).is_some_and(|m| m.driver == pin::DRIVER_VERSION)
    }

    async fn same_driver(&self, a: &Path, b: &Path) -> bool {
        match (Self::read_meta(a), Self::read_meta(b)) {
            (Some(ma), Some(mb)) => ma.driver == mb.driver,
            _ => false,
        }
    }

    async fn probe(&self, bundle: &Path, bundle_id: &str) -> Result<(), String> {
        let meta = Self::read_meta(bundle).ok_or_else(|| "missing".to_owned())?;
        if self.become_busy_on_probe.load(Ordering::SeqCst) {
            self.busy.store(true, Ordering::SeqCst);
        }
        if self.fail_probe_cdhash.lock().unwrap().as_deref() == Some(meta.cdhash.as_str()) {
            return Err("probe refused".into());
        }
        if meta.bundle_id != bundle_id {
            return Err("bundle mismatch".into());
        }
        Ok(())
    }

    async fn grants(&self, bundle: &Path, _bundle_id: &str) -> Option<HelperGrants> {
        let meta = Self::read_meta(bundle)?;
        self.grants_by_cdhash
            .lock()
            .unwrap()
            .get(&meta.cdhash)
            .cloned()
    }

    async fn resolve_executable(&self, bundle: &Path) -> Option<PathBuf> {
        Some(bundle.join("Contents/MacOS/GOAT Computer Use"))
    }

    fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }
}

#[test]
fn version_order_and_floor_are_monotonic_and_symlink_safe() {
    let versions = [
        "0.69.0-goat.1",
        "0.69.0-goat.2",
        "0.69.0-goat.10",
        "0.69.0",
        "0.70.0-goat.1",
    ];
    for pair in versions.windows(2) {
        assert_eq!(
            compare_helper_versions(pair[0], pair[1]),
            Some(std::cmp::Ordering::Less)
        );
    }
    assert_eq!(compare_helper_versions("1.0", "1.0.0"), None);
    let dir = tempfile::tempdir().unwrap();
    write_version_floor(dir.path(), "0.69.0").unwrap();
    write_version_floor(dir.path(), "0.68.0").unwrap();
    assert_eq!(read_version_floor(dir.path()).as_deref(), Some("0.69.0"));
    write_version_floor(dir.path(), "0.70.0").unwrap();
    assert_eq!(read_version_floor(dir.path()).as_deref(), Some("0.70.0"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let floor = dir.path().join(HELPER_VERSION_FLOOR_FILE);
        assert_eq!(
            std::fs::metadata(&floor).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let target = dir.path().join("target");
        std::fs::write(&target, "untouched").unwrap();
        std::fs::remove_file(&floor).unwrap();
        symlink(&target, &floor).unwrap();
        assert_eq!(read_version_floor(dir.path()), None);
        assert!(write_version_floor(dir.path(), "1.0.0").is_err());
        assert_eq!(std::fs::read_to_string(target).unwrap(), "untouched");
    }
}

#[tokio::test]
async fn floor_refuses_downgrade_with_or_without_active_and_override_preserves_floor() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("GOAT 2 (Dev).app");
    let source = app.join("Contents/Helpers/helper.app");
    let root = dir.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
    let make = |hash: &str| FakeBundleMeta {
        cdhash: hash.into(),
        team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
        bundle_id: bundle_id.into(),
        driver: pin::DRIVER_VERSION.into(),
        valid_seal: true,
    };
    FakeInstallerOps::write_fake_bundle(&source, &make("gen1aaa"));
    ops.versions
        .lock()
        .unwrap()
        .insert("gen1aaa".into(), "1.0.0".into());
    write_version_floor(&root, "2.0.0").unwrap();
    let input = HelperInstallInput {
        app,
        source: source.clone(),
        root: root.clone(),
        bundle_id: bundle_id.into(),
        busy: false,
    };
    assert!(
        matches!(install_managed_helper(&input, &ops).await, HelperInstallResult::Unusable { message } if message.contains("Refused helper downgrade"))
    );
    let active = root.join(helper_app_dir_name(None, &source, bundle_id));
    FakeInstallerOps::write_fake_bundle(&active, &make("gen2aaa"));
    ops.versions
        .lock()
        .unwrap()
        .insert("gen2aaa".into(), "2.0.0".into());
    assert!(
        matches!(install_managed_helper(&input, &ops).await, HelperInstallResult::Found { path, note: Some(note), .. } if path == active && note.contains("kept existing"))
    );
    ops.downgrade_override.store(true, Ordering::SeqCst);
    assert!(
        matches!(install_managed_helper(&input, &ops).await, HelperInstallResult::Found { path, .. } if path == active)
    );
    assert_eq!(read_version_floor(&root).as_deref(), Some("2.0.0"));
}

#[tokio::test]
async fn ad_hoc_host_uses_bundled_helper_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("GOAT 2 (Dev).app");
    let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
    let root = dir.path().join("userdata/computer-use-helper");
    FakeInstallerOps::write_fake_bundle(
        &source,
        &FakeBundleMeta {
            cdhash: "gen1".into(),
            team: None,
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    let ops = FakeInstallerOps::new(None);
    let result = install_managed_helper(
        &HelperInstallInput {
            app,
            source: source.clone(),
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            root: root.clone(),
            busy: false,
        },
        &ops,
    )
    .await;
    assert_eq!(
        result,
        HelperInstallResult::Found {
            path: source,
            source: HelperSource::Bundled,
            note: None,
        }
    );
    assert!(!root.exists(), "ad-hoc host creates no managed install dir");
}

/// Review r1 P2: where the installer keeps the installed generation (busy, rejected update),
/// an older generation that lacks GOAT 2's features (its probe fails) gives way to GOAT 2's
/// bundled helper in place; the installed copy is left untouched.
// Generation links (`previous` / `rejected`) are symlinks, written only on Unix.
#[cfg(unix)]
#[tokio::test]
async fn an_older_installed_generation_is_never_kept_in_place_of_the_bundled_helper() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("GOAT 2 (Dev).app");
    let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
    let root = dir.path().join("userdata/computer-use-helper");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let app_name = helper_app_dir_name(None, &source, bundle_id);
    let active = root.join(&app_name);
    let meta = |cdhash: &str| FakeBundleMeta {
        cdhash: cdhash.into(),
        team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
        bundle_id: bundle_id.into(),
        driver: pin::DRIVER_VERSION.into(),
        valid_seal: true,
    };
    let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
    for (hash, version) in [("old1aaa", "1.0.0"), ("new2bbb", "2.0.0")] {
        ops.versions
            .lock()
            .unwrap()
            .insert(hash.into(), version.into());
    }
    let input = |busy| HelperInstallInput {
        app: app.clone(),
        source: source.clone(),
        bundle_id: bundle_id.into(),
        root: root.clone(),
        busy,
    };
    FakeInstallerOps::write_fake_bundle(&source, &meta("old1aaa"));
    assert_eq!(
        install_managed_helper(&input(false), &ops).await,
        HelperInstallResult::Found {
            path: active.clone(),
            source: HelperSource::Installed,
            note: None,
        }
    );
    // The installed generation is now older than GOAT 2 needs; GOAT 2 ships new2bbb.
    *ops.fail_probe_cdhash.lock().unwrap() = Some("old1aaa".into());
    FakeInstallerOps::write_fake_bundle(&source, &meta("new2bbb"));
    let bundled = |result: HelperInstallResult| match result {
        HelperInstallResult::Found {
            path,
            source: HelperSource::Bundled,
            note: Some(note),
        } => {
            assert_eq!(path, source);
            assert!(note.contains("failed its check (probe refused)"), "{note}");
        }
        other => panic!("expected the bundled helper, got {other:?}"),
    };
    bundled(install_managed_helper(&input(true), &ops).await);
    assert_eq!(
        FakeInstallerOps::read_meta(&active).unwrap().cdhash,
        "old1aaa"
    );
    // A grant-loss rollback leaves the rejected build in generations/ and links it.
    FakeInstallerOps::write_fake_bundle(
        &root.join("generations/new2bbb").join(&app_name),
        &meta("new2bbb"),
    );
    write_generation_link(&root, "rejected", Some("new2bbb")).unwrap();
    assert_eq!(
        read_generation_link(&root, "rejected").as_deref(),
        Some("new2bbb")
    );
    bundled(install_managed_helper(&input(false), &ops).await);
    assert_eq!(
        FakeInstallerOps::read_meta(&active).unwrap().cdhash,
        "old1aaa"
    );
}

// Generation links (`previous` / `rejected`) are symlinks, written only on Unix.
#[cfg(unix)]
#[tokio::test]
async fn developer_id_installer_stages_installs_upgrades_and_rolls_back_on_grant_loss() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("GOAT 2 (Dev).app");
    let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
    let root = dir.path().join("userdata/computer-use-helper");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let active = root.join(helper_app_dir_name(None, &source, bundle_id));

    // Gen 1: signed by U9ATA49N28, holds both grants.
    FakeInstallerOps::write_fake_bundle(
        &source,
        &FakeBundleMeta {
            cdhash: "gen1aaa".into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: bundle_id.into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
    for (hash, version) in [
        ("gen1aaa", "1.0.0"),
        ("gen2bbb", "2.0.0"),
        ("gen3ccc", "3.0.0"),
    ] {
        ops.versions
            .lock()
            .unwrap()
            .insert(hash.into(), version.into());
    }
    ops.grants_by_cdhash.lock().unwrap().insert(
        "gen1aaa".into(),
        HelperGrants {
            accessibility: true,
            screen_recording: true,
            ..Default::default()
        },
    );

    let input = HelperInstallInput {
        app: app.clone(),
        source: source.clone(),
        bundle_id: bundle_id.into(),
        root: root.clone(),
        busy: false,
    };

    // 1. Fresh install into fixed user-data path.
    let r1 = install_managed_helper(&input, &ops).await;
    assert_eq!(
        r1,
        HelperInstallResult::Found {
            path: active.clone(),
            source: HelperSource::Installed,
            note: None,
        }
    );
    assert_eq!(
        FakeInstallerOps::read_meta(&active).unwrap().cdhash,
        "gen1aaa"
    );

    assert_eq!(read_version_floor(&root).as_deref(), Some("1.0.0"));

    // 2. Gen 2 arrives while busy -> keeps running gen1 without swapping!
    FakeInstallerOps::write_fake_bundle(
        &source,
        &FakeBundleMeta {
            cdhash: "gen2bbb".into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: bundle_id.into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    let r_busy = install_managed_helper(
        &HelperInstallInput {
            busy: true,
            ..input.clone()
        },
        &ops,
    )
    .await;
    assert_eq!(
        r_busy,
        HelperInstallResult::Found {
            path: active.clone(),
            source: HelperSource::Installed,
            note: None,
        }
    );
    assert_eq!(
        FakeInstallerOps::read_meta(&active).unwrap().cdhash,
        "gen1aaa"
    );

    // 3. Gen 2 loses Screen Recording -> automatic rollback to gen1 + marked rejected!
    ops.grants_by_cdhash.lock().unwrap().insert(
        "gen2bbb".into(),
        HelperGrants {
            accessibility: true,
            screen_recording: false,
            ..Default::default()
        },
    );
    let r2 = install_managed_helper(&input, &ops).await;
    match r2 {
        HelperInstallResult::Found {
            path,
            source: src,
            note,
        } => {
            assert_eq!(path, active);
            assert_eq!(src, HelperSource::Installed);
            assert!(note.unwrap().contains("rolled back"));
        }
        other => panic!("expected rollback install, got {other:?}"),
    }
    assert_eq!(
        FakeInstallerOps::read_meta(&active).unwrap().cdhash,
        "gen1aaa"
    );
    assert_eq!(
        read_generation_link(&root, "rejected").as_deref(),
        Some("gen2bbb")
    );

    assert_eq!(read_version_floor(&root).as_deref(), Some("1.0.0"));

    // 4. Subsequent run sees gen2bbb is rejected -> keeps gen1aaa with no re-copy.
    let r3 = install_managed_helper(&input, &ops).await;
    assert_eq!(
        r3,
        HelperInstallResult::Found {
            path: active.clone(),
            source: HelperSource::Installed,
            note: None,
        }
    );
    assert_eq!(
        FakeInstallerOps::read_meta(&active).unwrap().cdhash,
        "gen1aaa"
    );

    // 5. Gen 3 preserves both grants -> upgrades cleanly and clears rejected link!
    FakeInstallerOps::write_fake_bundle(
        &source,
        &FakeBundleMeta {
            cdhash: "gen3ccc".into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: bundle_id.into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    ops.grants_by_cdhash.lock().unwrap().insert(
        "gen3ccc".into(),
        HelperGrants {
            accessibility: true,
            screen_recording: true,
            ..Default::default()
        },
    );
    let r4 = install_managed_helper(&input, &ops).await;
    assert_eq!(
        r4,
        HelperInstallResult::Found {
            path: active.clone(),
            source: HelperSource::Installed,
            note: None,
        }
    );
    assert_eq!(
        FakeInstallerOps::read_meta(&active).unwrap().cdhash,
        "gen3ccc"
    );
    assert_eq!(read_version_floor(&root).as_deref(), Some("3.0.0"));
    assert_eq!(read_generation_link(&root, "rejected"), None);
    assert_eq!(
        read_generation_link(&root, "previous").as_deref(),
        Some("gen1aaa")
    );
}

#[tokio::test]
async fn installer_cleans_staging_and_falls_back_on_tampered_copy_or_probe_failure() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("GOAT 2 (Dev).app");
    let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
    let root = dir.path().join("userdata/computer-use-helper");
    let bundle_id = "si.goat.goat2.dev.computer-use";

    FakeInstallerOps::write_fake_bundle(
        &source,
        &FakeBundleMeta {
            cdhash: "gen1aaa".into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: bundle_id.into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
    *ops.copy_tamper.lock().unwrap() = true;

    let input = HelperInstallInput {
        app,
        source: source.clone(),
        bundle_id: bundle_id.into(),
        root: root.clone(),
        busy: false,
    };
    let r = install_managed_helper(&input, &ops).await;
    match r {
        HelperInstallResult::Found {
            path,
            source: src,
            note,
        } => {
            assert_eq!(path, source);
            assert_eq!(src, HelperSource::Bundled);
            assert!(note.unwrap().contains("signature or driver check"));
        }
        other => panic!("expected bundled fallback, got {other:?}"),
    }
    // No leftover .staging-* directories!
    let leftover: Vec<_> = std::fs::read_dir(root.join("generations"))
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert!(leftover.is_empty(), "leftover staging dirs: {leftover:?}");
}

#[tokio::test]
async fn installer_aborts_swap_if_helper_becomes_busy_during_staging() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("GOAT 2 (Dev).app");
    let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
    let root = dir.path().join("userdata/computer-use-helper");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let active = root.join(helper_app_dir_name(None, &source, bundle_id));

    // Install gen1 first.
    FakeInstallerOps::write_fake_bundle(
        &source,
        &FakeBundleMeta {
            cdhash: "gen1aaa".into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: bundle_id.into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
    let input = HelperInstallInput {
        app,
        source: source.clone(),
        bundle_id: bundle_id.into(),
        root: root.clone(),
        busy: false,
    };
    assert_eq!(
        install_managed_helper(&input, &ops).await,
        HelperInstallResult::Found {
            path: active.clone(),
            source: HelperSource::Installed,
            note: None,
        }
    );

    // Gen2 arrives; helper starts mid-staging (during probe) -> swap must abort cleanly!
    FakeInstallerOps::write_fake_bundle(
        &source,
        &FakeBundleMeta {
            cdhash: "gen2bbb".into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: bundle_id.into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    ops.become_busy_on_probe.store(true, Ordering::SeqCst);
    let r = install_managed_helper(&input, &ops).await;
    assert_eq!(
        r,
        HelperInstallResult::Found {
            path: active.clone(),
            source: HelperSource::Installed,
            note: None,
        }
    );
    // Active is still gen1aaa and no leftover staging directories remain.
    assert_eq!(
        FakeInstallerOps::read_meta(&active).unwrap().cdhash,
        "gen1aaa"
    );
    let leftover: Vec<_> = std::fs::read_dir(root.join("generations"))
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert!(leftover.is_empty(), "leftover staging dirs: {leftover:?}");
}

#[tokio::test]
async fn installer_pins_dev_helpers_to_the_apps_team_and_refuses_ad_hoc_in_strict_or_release_modes()
{
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("GOAT 2 (Dev).app");
    let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
    let root = dir.path().join("userdata/computer-use-helper");

    // 1. A Dev app signed by another maintainer's team uses a helper signed by that same team.
    FakeInstallerOps::write_fake_bundle(
        &source,
        &FakeBundleMeta {
            cdhash: "maint1".into(),
            team: Some("MAINT12345".into()),
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    let maintainer_ops = FakeInstallerOps::new(Some("MAINT12345"));
    let res = install_managed_helper(
        &HelperInstallInput {
            app: app.clone(),
            source: source.clone(),
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            root: root.clone(),
            busy: false,
        },
        &maintainer_ops,
    )
    .await;
    assert!(matches!(res, HelperInstallResult::Found { .. }), "{res:?}");

    // 2. The same helper under a Dev app of a different team is refused: one team per app and helper.
    let other_ops = FakeInstallerOps::new(Some("OTHER67890"));
    let res = install_managed_helper(
        &HelperInstallInput {
            app: app.clone(),
            source: source.clone(),
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            root: root.clone(),
            busy: false,
        },
        &other_ops,
    )
    .await;
    assert!(
        matches!(res, HelperInstallResult::Unusable { ref message } if message.contains("own team")),
        "{res:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
    let adhoc_ops = FakeInstallerOps::new(None);

    // 3. Non-dev (release/nightly) ad-hoc helper is ALWAYS refused, even under an ad-hoc host.
    for non_dev_helper in [
        "si.goat.goat2.computer-use",
        "si.goat.goat2.nightly.computer-use",
    ] {
        FakeInstallerOps::write_fake_bundle(
            &source,
            &FakeBundleMeta {
                cdhash: "adhocrel".into(),
                team: None,
                bundle_id: non_dev_helper.into(),
                driver: pin::DRIVER_VERSION.into(),
                valid_seal: true,
            },
        );
        let res = install_managed_helper(
            &HelperInstallInput {
                app: app.clone(),
                source: source.clone(),
                bundle_id: non_dev_helper.into(),
                root: root.clone(),
                busy: false,
            },
            &adhoc_ops,
        )
        .await;
        assert!(
            matches!(res, HelperInstallResult::Unusable { .. }),
            "{non_dev_helper}: {res:?}"
        );
    }

    // 4. Dev signed mode (host signed with U9ATA49N28) REFUSES an ad-hoc bundled dev helper!
    FakeInstallerOps::write_fake_bundle(
        &source,
        &FakeBundleMeta {
            cdhash: "adhocdev".into(),
            team: None,
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    let signed_dev_ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
    let res = install_managed_helper(
        &HelperInstallInput {
            app: app.clone(),
            source: source.clone(),
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            root: root.clone(),
            busy: false,
        },
        &signed_dev_ops,
    )
    .await;
    assert!(
        matches!(res, HelperInstallResult::Unusable { .. }),
        "{res:?}"
    );

    // 5. Release app signed with U9ATA49N28 REFUSES a `.dev` helper even if U9ATA49N28-signed!
    let release_app = dir.path().join("GOAT 2.app");
    FakeInstallerOps::write_fake_bundle(
        &release_app,
        &FakeBundleMeta {
            cdhash: "relapp01".into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: "si.goat.goat2".into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    FakeInstallerOps::write_fake_bundle(
        &source,
        &FakeBundleMeta {
            cdhash: "signeddev".into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    let res = install_managed_helper(
        &HelperInstallInput {
            app: release_app,
            source: source.clone(),
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            root: root.clone(),
            busy: false,
        },
        &signed_dev_ops,
    )
    .await;
    assert!(
        matches!(res, HelperInstallResult::Unusable { .. }),
        "{res:?}"
    );

    // 6. A helper bundle ID masquerading as the host app is REFUSED.
    let fake_host = dir.path().join("FakeHost.app");
    FakeInstallerOps::write_fake_bundle(
        &fake_host,
        &FakeBundleMeta {
            cdhash: "fakehost01".into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: "si.goat.goat2.computer-use".into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    let res = install_managed_helper(
        &HelperInstallInput {
            app: fake_host,
            source,
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            root,
            busy: false,
        },
        &signed_dev_ops,
    )
    .await;
    assert!(
        matches!(res, HelperInstallResult::Unusable { .. }),
        "{res:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn probe_grants_captures_full_fields_and_bounded_stderr_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("fake-grants-helper");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    super::super::test_script::write_fake_executable(
        &exe,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys
sys.stderr.write("grant-probe: accessibility settled after 2 reads\n")
sys.stderr.write("grant-probe: inputMonitoring=false\n")
sys.stderr.flush()
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["watch", "sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()
line = sys.stdin.readline()
req = json.loads(line)
sys.stdout.write(json.dumps({{
    "id": req["id"],
    "result": {{
        "accessibility": True,
        "screenRecording": True,
        "inputMonitoring": False,
        "settled": True,
        "waitedMs": 45,
        "accessibilityReads": 2,
        "screenRecordingReads": 1,
    }}
}}) + "\n")
sys.stdout.flush()
"#,
            bundle_id = bundle_id,
        ),
    );
    let app = HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: HelperSource::Bundled,
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let grants = probe_grants(&app, false, deadline)
        .await
        .expect("probe_grants succeeds");
    assert!(grants.accessibility);
    assert!(grants.screen_recording);
    assert_eq!(grants.input_monitoring, Some(false));
    assert_eq!(grants.settled, Some(true));
    assert_eq!(grants.waited_ms, Some(45));
    assert_eq!(grants.accessibility_reads, Some(2));
    assert_eq!(grants.screen_recording_reads, Some(1));
    let stderr = grants
        .stderr_diagnostics
        .as_deref()
        .expect("stderr diagnostics captured");
    assert!(
        stderr.contains("accessibility settled after 2 reads"),
        "{stderr}"
    );
    assert!(stderr.contains("inputMonitoring=false"), "{stderr}");
}

/// Review r1 P2: a helper older than GOAT 2 needs gets no permissions request at all, so
/// `prompt` never puts up macOS prompts for a helper GOAT 2 refuses to run.
#[cfg(unix)]
#[tokio::test]
async fn probe_grants_sends_nothing_to_an_older_helper_generation() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("fake-goat1-grants-helper");
    let log = dir.path().join("requests.log");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    super::super::test_script::write_fake_executable(
        &exe,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["watch", "frames", "captureCheck", "sessions"]}}) + "\n")
sys.stdout.flush()
for line in sys.stdin:
    with open({log:?}, "a") as f:
        f.write(line)
"#,
            log = log.display().to_string(),
        ),
    );
    let app = HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: HelperSource::Bundled,
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let err = probe_grants(&app, true, deadline)
        .await
        .expect_err("an older helper generation is refused");
    assert!(
        matches!(&err, HelperProbeError::InvalidHello(why) if why.contains("older than GOAT 2 needs")),
        "{err:?}"
    );
    let logged = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(logged.is_empty(), "no request may reach it: {logged}");
}

#[cfg(unix)]
#[tokio::test]
async fn probe_hello_and_grants_include_stderr_diagnostics_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("failing-helper");
    super::super::test_script::write_fake_executable(
        &exe,
        "#!/bin/sh\necho 'tcc-read-error: dyld missing symbol' >&2\nexit 1\n",
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let err_hello = probe_hello(&exe, "si.goat.goat2.dev.computer-use", deadline)
        .await
        .expect_err("failing helper must error");
    assert!(
        matches!(err_hello, HelperProbeError::Closed { stderr: Some(_) }),
        "{err_hello:?}"
    );
    assert!(
        err_hello
            .to_string()
            .contains("tcc-read-error: dyld missing symbol"),
        "{err_hello}"
    );

    let app = HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: "si.goat.goat2.dev.computer-use".to_owned(),
        source: HelperSource::Bundled,
    };
    let err_grants = probe_grants(&app, false, deadline)
        .await
        .expect_err("failing helper must error on grants");
    assert!(
        matches!(err_grants, HelperProbeError::Closed { stderr: Some(_) }),
        "{err_grants:?}"
    );
    assert!(
        err_grants
            .to_string()
            .contains("tcc-read-error: dyld missing symbol"),
        "{err_grants}"
    );
}

#[test]
fn stat_fingerprint_cache_hits_and_invalidates_on_file_change_policy_or_ttl() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let app = dir.path().join("GOAT 2 (Dev).app");
    let source = app.join("Contents/Helpers/GOAT Computer Use.app");
    let source_driver = helper_driver_path(&source);
    std::fs::create_dir_all(source_driver.parent().unwrap()).unwrap();
    std::fs::write(&source_driver, b"driver-v1").unwrap();
    let host_exe = app.join("Contents/Resources/bin/goat2-host");
    std::fs::create_dir_all(host_exe.parent().unwrap()).unwrap();
    std::fs::write(&host_exe, b"host").unwrap();

    let helper_app = HelperApp {
        app: source.clone(),
        executable: source.join("Contents/MacOS/GOAT Computer Use"),
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        source: HelperSource::Bundled,
    };
    std::fs::create_dir_all(helper_app.executable.parent().unwrap()).unwrap();
    std::fs::write(&helper_app.executable, b"helper-v1").unwrap();

    let resolved = CachedLaunchResolution {
        helper: HelperResolution {
            helper: Some(helper_app),
            diagnostic_reason: None,
        },
        direct_driver: None,
    };
    let key = HelperCacheLookupKey {
        data_dir: data_dir.clone(),
        host_exe: Some(host_exe.clone()),
        helper_env: None,
        driver_env: None,
        policy: HelperPolicyKey {
            gatekeeper: GatekeeperPolicy::Advisory,
            allow_downgrade: false,
        },
    };
    let fps = collect_resolution_fingerprints(
        &data_dir,
        Some(&host_exe),
        Some(&app),
        Some(&source),
        &resolved,
        None,
    );
    let t0 = std::time::Instant::now();
    let mut cache = HelperResolutionCache::new(Duration::from_secs(120));
    cache.put(key.clone(), resolved.clone(), fps, false, t0);

    // 1. Immediate hit within TTL for both busy=false and busy=true.
    assert_eq!(
        cache.get(&key, false, t0 + Duration::from_secs(30)),
        Some(resolved.clone())
    );
    assert_eq!(
        cache.get(&key, true, t0 + Duration::from_secs(30)),
        Some(resolved.clone())
    );

    // 2. Policy change misses immediately.
    let strict_key = HelperCacheLookupKey {
        policy: HelperPolicyKey {
            gatekeeper: GatekeeperPolicy::EnforceRelease,
            allow_downgrade: false,
        },
        ..key.clone()
    };
    assert_eq!(
        cache.get(&strict_key, false, t0 + Duration::from_secs(1)),
        None
    );

    // 3. TTL expiry misses.
    assert_eq!(cache.get(&key, false, t0 + Duration::from_secs(121)), None);

    // 4. Modifying a tracked file (driver content/size/mtime) invalidates IMMEDIATELY within TTL.
    std::fs::write(&source_driver, b"driver-v2-longer-content").unwrap();
    assert_eq!(
        cache.get(&key, false, t0 + Duration::from_secs(1)),
        None,
        "modifying driver binary must immediately invalidate the stat-fingerprint cache"
    );
}

#[tokio::test]
async fn preverified_signatures_deduplicate_codesign_calls_in_installer() {
    use std::sync::atomic::AtomicUsize;

    struct CountingOps {
        inner: FakeInstallerOps,
        sig_calls: AtomicUsize,
        satisfies_calls: AtomicUsize,
    }

    #[async_trait]
    impl InstallerOps for CountingOps {
        async fn bundle_version(&self, bundle: &Path) -> Option<String> {
            self.inner.bundle_version(bundle).await
        }
        async fn signature(&self, bundle: &Path) -> Option<CodeSignatureInfo> {
            self.sig_calls.fetch_add(1, Ordering::SeqCst);
            self.inner.signature(bundle).await
        }
        async fn satisfies(&self, bundle: &Path, requirement: &str) -> bool {
            self.satisfies_calls.fetch_add(1, Ordering::SeqCst);
            self.inner.satisfies(bundle, requirement).await
        }
        async fn copy_bundle(&self, from: &Path, to: &Path) -> Result<(), String> {
            self.inner.copy_bundle(from, to).await
        }
        async fn driver_version_ok(&self, bundle: &Path) -> bool {
            self.inner.driver_version_ok(bundle).await
        }
        async fn same_driver(&self, a: &Path, b: &Path) -> bool {
            self.inner.same_driver(a, b).await
        }
        async fn probe(&self, bundle: &Path, bundle_id: &str) -> Result<(), String> {
            self.inner.probe(bundle, bundle_id).await
        }
        async fn grants(&self, bundle: &Path, bundle_id: &str) -> Option<HelperGrants> {
            self.inner.grants(bundle, bundle_id).await
        }
        async fn resolve_executable(&self, bundle: &Path) -> Option<PathBuf> {
            self.inner.resolve_executable(bundle).await
        }
        fn is_busy(&self) -> bool {
            self.inner.is_busy()
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("GOAT 2 (Dev).app");
    let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Dev).app");
    let root = dir.path().join("userdata/computer-use-helper");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    FakeInstallerOps::write_fake_bundle(
        &source,
        &FakeBundleMeta {
            cdhash: "gen1aaa".into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: bundle_id.into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    let ops = CountingOps {
        inner: FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM)),
        sig_calls: AtomicUsize::new(0),
        satisfies_calls: AtomicUsize::new(0),
    };
    let app_sig = ops.inner.signature(&app).await.unwrap();
    let source_sig = ops.inner.signature(&source).await.unwrap();
    let req =
        required_goat_requirement(&source_sig, Some(bundle_id), BundleTrustMode::StrictTeamPin)
            .unwrap();
    let input = HelperInstallInput {
        app,
        source,
        bundle_id: bundle_id.into(),
        root,
        busy: false,
    };

    // Install once with preverified app_sig, source_sig, and source requirement.
    let res = install_managed_helper_with_preverified(
        &input,
        &ops,
        PreverifiedSignatures {
            app_sig: Some(app_sig),
            source_sig: Some(source_sig),
            source_verified_requirement: Some(req),
        },
    )
    .await;
    assert!(matches!(
        res,
        HelperInstallResult::Found {
            source: HelperSource::Installed,
            ..
        }
    ));
    // Only the staged bundle needed `signature` + `satisfies` (1 each), zero redundant calls
    // for `app` or `source`!
    assert_eq!(ops.sig_calls.load(Ordering::SeqCst), 1);
    assert_eq!(ops.satisfies_calls.load(Ordering::SeqCst), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn probe_grants_sends_settle_false_single_pass() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("fake-settle-check-helper");
    let captured = dir.path().join("req.json");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    super::super::test_script::write_fake_executable(
        &exe,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()
line = sys.stdin.readline()
with open({captured:?}, "w") as f:
    f.write(line)
req = json.loads(line)
sys.stdout.write(json.dumps({{
    "id": req["id"],
    "result": {{
        "accessibility": True,
        "screenRecording": True,
        "settled": True,
        "waitedMs": 0,
        "accessibilityReads": 1,
        "screenRecordingReads": 1,
    }}
}}) + "\n")
sys.stdout.flush()
"#,
            captured = captured.display().to_string(),
        ),
    );
    let app = HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: HelperSource::Bundled,
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let grants = probe_grants(&app, false, deadline).await.unwrap();
    assert!(grants.complete());
    let req: Value = serde_json::from_str(&std::fs::read_to_string(&captured).unwrap()).unwrap();
    assert_eq!(req["params"]["prompt"], false);
    assert_eq!(req["params"]["settle"], false);
}

#[tokio::test]
async fn peer_lock_defers_swap_prunes_stale_and_blocks_rollback() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("GOAT 2 (Dev).app");
    let source_v1 = dir.path().join("src-v1/GOAT Computer Use.app");
    let source_v2 = dir.path().join("src-v2/GOAT Computer Use.app");
    let root = dir.path().join("computer-use-helper");
    let bundle_id = "si.goat.goat2.dev.computer-use";

    FakeInstallerOps::write_fake_bundle(
        &source_v1,
        &FakeBundleMeta {
            cdhash: "aabb01".into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: bundle_id.into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    FakeInstallerOps::write_fake_bundle(
        &source_v2,
        &FakeBundleMeta {
            cdhash: "aabb02".into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: bundle_id.into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );

    let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
    // 1. Seed initial v1 installation.
    let r1 = install_managed_helper(
        &HelperInstallInput {
            app: app.clone(),
            source: source_v1.clone(),
            bundle_id: bundle_id.into(),
            root: root.clone(),
            busy: false,
        },
        &ops,
    )
    .await;
    assert!(matches!(
        r1,
        HelperInstallResult::Found {
            source: HelperSource::Installed,
            ..
        }
    ));
    let active = root.join(helper_app_dir_name(None, &source_v1, bundle_id));
    assert_eq!(
        FakeInstallerOps::read_meta(&active).unwrap().cdhash,
        "aabb01"
    );

    // 2. While a live peer holds a lock in `<root>/locks/`, updating to v2 is deferred and
    //    existing active v1 remains untouched.
    let mut peer_guard = acquire_helper_peer_lock(&root, None, Some("peer-cli")).unwrap();
    assert!(peer_guard.path().is_file());
    let r_deferred = install_managed_helper(
        &HelperInstallInput {
            app: app.clone(),
            source: source_v2.clone(),
            bundle_id: bundle_id.into(),
            root: root.clone(),
            busy: false,
        },
        &ops,
    )
    .await;
    match r_deferred {
        HelperInstallResult::Found {
            path,
            source: HelperSource::Installed,
            note: Some(note),
        } => {
            assert_eq!(path, active);
            assert!(note.contains("Deferred updating"), "{note}");
            assert!(note.contains("peer-cli"), "{note}");
        }
        other => panic!("expected deferred install with peer note, got {other:?}"),
    }
    assert_eq!(
        FakeInstallerOps::read_meta(&active).unwrap().cdhash,
        "aabb01"
    );
    peer_guard.release();
    assert!(!peer_guard.path().exists());

    // 3. Stale dead-PID lock and pre-boot lock are pruned automatically; malformed recent lock
    //    fails safe.
    let locks_dir = root.join(HELPER_PEER_LOCKS_DIR);
    let dead_lock = locks_dir.join("999999-dead.lock");
    std::fs::write(&dead_lock, r#"{"pid": 999999, "owner": "crashed"}"#).unwrap();
    let holder = inspect_helper_peer_lock_with(&root, |_| false, || 0);
    assert!(holder.is_none());
    assert!(!dead_lock.exists(), "dead-PID stale lock should be pruned");

    let preboot_lock = locks_dir.join("42-preboot.lock");
    std::fs::write(&preboot_lock, r#"{"pid": 42}"#).unwrap();
    let future_boot = u64::MAX - 10_000;
    let holder = inspect_helper_peer_lock_with(&root, |_| true, || future_boot);
    assert!(holder.is_none());
    assert!(
        !preboot_lock.exists(),
        "pre-boot stale lock should be pruned"
    );

    let malformed_lock = locks_dir.join("bad.lock");
    std::fs::write(&malformed_lock, "not-valid-json-or-pid").unwrap();
    let holder = inspect_helper_peer_lock_with(&root, |_| false, || 0);
    assert!(holder.is_some(), "malformed recent lock must fail safe");
    std::fs::remove_file(&malformed_lock).unwrap();

    // 4. With stale locks gone, v2 installs cleanly.
    let r2 = install_managed_helper(
        &HelperInstallInput {
            app: app.clone(),
            source: source_v2.clone(),
            bundle_id: bundle_id.into(),
            root: root.clone(),
            busy: false,
        },
        &ops,
    )
    .await;
    assert!(matches!(
        r2,
        HelperInstallResult::Found {
            source: HelperSource::Installed,
            ..
        }
    ));
    assert_eq!(
        FakeInstallerOps::read_meta(&active).unwrap().cdhash,
        "aabb02"
    );
}

#[tokio::test]
async fn resolve_direct_driver_wires_provision_driver_and_fails_closed_when_packaged() {
    use super::super::provision::{ProvisionError, ProvisionOps, TargetPlatform};

    struct FixedVersionOps(String);
    #[async_trait]
    impl ProvisionOps for FixedVersionOps {
        async fn download_to_file(
            &self,
            _url: &str,
            _dest_file: &Path,
            _max_bytes: u64,
            _timeout: Duration,
        ) -> Result<String, ProvisionError> {
            Err(ProvisionError::DownloadFailed("offline test".into()))
        }
        async fn read_driver_version(&self, _driver_exe: &Path) -> Result<String, ProvisionError> {
            Ok(self.0.clone())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let bin_dir = dir.path().join("resources").join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let host_exe = bin_dir.join("goat2-host.exe");
    std::fs::write(&host_exe, b"host").unwrap();
    std::fs::write(bin_dir.join("cua-driver.exe"), b"drv").unwrap();
    std::fs::write(bin_dir.join("cua-cursor-theme.exe"), b"cur").unwrap();
    // Missing `cua-driver-uia.exe` companion!
    let ops = FixedVersionOps(format!("cua-driver {}", pin::DRIVER_VERSION));

    // 1. Packaged Windows build missing required companion fails closed and ignores GOAT2_CUA_DRIVER.
    let (exe, diag) = resolve_direct_driver_with_ops(
        &data_dir,
        &host_exe,
        Some(OsStr::new("/tmp/untrusted-driver.exe")),
        Some(TargetPlatform::WindowsX86_64),
        false,
        &ops,
    )
    .await;
    assert_eq!(
        exe, None,
        "packaged host must never fail open to driver_env"
    );
    assert!(
        diag.as_deref().unwrap_or("").contains("cua-driver-uia.exe"),
        "diagnostic should name missing companion: {diag:?}"
    );

    // 2. Adding the missing companion succeeds through provision_driver.
    std::fs::write(bin_dir.join("cua-driver-uia.exe"), b"uia").unwrap();
    let (exe, diag) = resolve_direct_driver_with_ops(
        &data_dir,
        &host_exe,
        Some(OsStr::new("/tmp/untrusted-driver.exe")),
        Some(TargetPlatform::WindowsX86_64),
        false,
        &ops,
    )
    .await;
    assert_eq!(exe, Some(bin_dir.join("cua-driver.exe")));
    assert_eq!(diag, None);

    // 3. Unpackaged host falls back to driver_env when neither bundled nor cached driver exists.
    let unpackaged_host = dir.path().join("dev-bin").join("goat2-host");
    std::fs::create_dir_all(unpackaged_host.parent().unwrap()).unwrap();
    std::fs::write(&unpackaged_host, b"dev").unwrap();
    let (exe, diag) = resolve_direct_driver_with_ops(
        &data_dir,
        &unpackaged_host,
        Some(OsStr::new("/custom/dev/cua-driver")),
        Some(TargetPlatform::LinuxX86_64),
        false,
        &ops,
    )
    .await;
    assert_eq!(exe, Some(PathBuf::from("/custom/dev/cua-driver")));
    assert_eq!(diag, None);

    // 4. Packaged Linux without bundled cua-driver never falls back to untrusted driver_env,
    //    and resolves cleanly once the pinned SHA-256 verified cache is populated.
    let linux_bin = dir.path().join("linux-pkg/resources/bin");
    std::fs::create_dir_all(&linux_bin).unwrap();
    let linux_host = linux_bin.join("goat2-host");
    std::fs::write(&linux_host, b"host").unwrap();
    let (exe, diag) = resolve_direct_driver_with_ops(
        &data_dir,
        &linux_host,
        Some(OsStr::new("/tmp/untrusted-linux-driver")),
        Some(TargetPlatform::LinuxX86_64),
        false,
        &ops,
    )
    .await;
    assert_eq!(exe, None, "packaged Linux must never trust driver_env");
    assert!(
        diag.as_deref()
            .unwrap_or("")
            .contains(super::super::provision::AUTO_INSTALL_ENV),
        "packaged Linux diagnostic should explain opt-in install: {diag:?}"
    );

    // Populate verified Linux cache and confirm packaged Linux resolves it.
    let linux_cache =
        super::super::provision::cache_dir_for(&data_dir, TargetPlatform::LinuxX86_64);
    let mut files = std::collections::BTreeMap::new();
    for rel in TargetPlatform::LinuxX86_64.required_entries() {
        let path = linux_cache.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let payload = format!("verified-{rel}");
        std::fs::write(&path, payload.as_bytes()).unwrap();
        let digest = <sha2::Sha256 as sha2::Digest>::digest(payload.as_bytes());
        let mut hex = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        files.insert((*rel).to_owned(), hex);
    }
    let archive = TargetPlatform::LinuxX86_64.archive();
    let manifest = serde_json::json!({
        "driver_version": pin::DRIVER_VERSION,
        "platform": TargetPlatform::LinuxX86_64.key(),
        "archive_name": archive.name,
        "archive_sha256": archive.sha256,
        "files": files,
    });
    std::fs::write(
        linux_cache.join(super::super::provision::VERIFIED_MANIFEST_FILE),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    let (exe, diag) = resolve_direct_driver_with_ops(
        &data_dir,
        &linux_host,
        Some(OsStr::new("/tmp/untrusted-linux-driver")),
        Some(TargetPlatform::LinuxX86_64),
        false,
        &ops,
    )
    .await;
    assert_eq!(exe, Some(linux_cache.join("cua-driver")));
    assert_eq!(diag, None);

    // 5. Packaged macOS server archive (`runtime-manifest.json` beside `goat2-host`, no
    //    bundled `cua-driver`) never trusts `driver_env`, reports actionable opt-in install
    //    when uncached, honors `auto_install=true`, and resolves from the verified cache.
    let mac_server_dir = dir.path().join("macos-server-archive");
    std::fs::create_dir_all(&mac_server_dir).unwrap();
    let mac_host = mac_server_dir.join("goat2-host");
    std::fs::write(&mac_host, b"host").unwrap();
    std::fs::write(mac_server_dir.join("runtime-manifest.json"), b"{}").unwrap();
    let (exe, diag) = resolve_direct_driver_with_ops(
        &data_dir,
        &mac_host,
        Some(OsStr::new("/tmp/untrusted-mac-driver")),
        Some(TargetPlatform::DarwinUniversal),
        false,
        &ops,
    )
    .await;
    assert_eq!(
        exe, None,
        "packaged macOS server archive must never trust driver_env"
    );
    assert!(
        diag.as_deref()
            .unwrap_or("")
            .contains(super::super::provision::AUTO_INSTALL_ENV),
        "packaged macOS server archive diagnostic should explain opt-in install: {diag:?}"
    );

    let (exe, diag) = resolve_direct_driver_with_ops(
        &data_dir,
        &mac_host,
        Some(OsStr::new("/tmp/untrusted-mac-driver")),
        Some(TargetPlatform::DarwinUniversal),
        true,
        &ops,
    )
    .await;
    assert_eq!(exe, None);
    assert!(
        diag.as_deref().unwrap_or("").contains("offline test"),
        "packaged macOS server archive with auto_install=true must reach downloader: {diag:?}"
    );

    let mac_cache =
        super::super::provision::cache_dir_for(&data_dir, TargetPlatform::DarwinUniversal);
    let mut mac_files = std::collections::BTreeMap::new();
    for rel in TargetPlatform::DarwinUniversal.required_entries() {
        let path = mac_cache.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let payload = format!("verified-mac-{rel}");
        std::fs::write(&path, payload.as_bytes()).unwrap();
        let digest = <sha2::Sha256 as sha2::Digest>::digest(payload.as_bytes());
        let mut hex = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        mac_files.insert((*rel).to_owned(), hex);
    }
    let mac_archive = TargetPlatform::DarwinUniversal.archive();
    let mac_manifest = serde_json::json!({
        "driver_version": pin::DRIVER_VERSION,
        "platform": TargetPlatform::DarwinUniversal.key(),
        "archive_name": mac_archive.name,
        "archive_sha256": mac_archive.sha256,
        "files": mac_files,
    });
    std::fs::write(
        mac_cache.join(super::super::provision::VERIFIED_MANIFEST_FILE),
        serde_json::to_string_pretty(&mac_manifest).unwrap(),
    )
    .unwrap();
    let (exe, diag) = resolve_direct_driver_with_ops(
        &data_dir,
        &mac_host,
        Some(OsStr::new("/tmp/untrusted-mac-driver")),
        Some(TargetPlatform::DarwinUniversal),
        false,
        &ops,
    )
    .await;
    assert_eq!(exe, Some(mac_cache.join("cua-driver")));
    assert_eq!(diag, None);
}

#[cfg(unix)]
#[tokio::test]
async fn shared_helper_service_manager_multiplexes_open_session_and_attaches_socket() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("fake-shared-service");
    let sock_path = dir.path().join("svc.sock");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    super::super::test_script::write_fake_executable(
        &exe,
        format!(
            r#"#!/usr/bin/env python3
import json, os, socket, sys, threading

sock_path = {sock_path:?}
try:
    os.unlink(sock_path)
except FileNotFoundError:
    pass
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(8)

launch_tok = "launch-secret-token-1234567890"
sessions = {{}}

def accept_loop():
    while True:
        try:
            conn, _ = srv.accept()
        except OSError:
            break
        conn.sendall((json.dumps({{"type": "challenge", "protocol": 1}}) + "\n").encode())
        buf = b""
        while not buf.endswith(b"\n"):
            ch = conn.recv(1)
            if not ch:
                break
            buf += ch
        if not buf:
            conn.close()
            continue
        req = json.loads(buf.decode())
        sid = req.get("session")
        if req.get("launch") == launch_tok and sid in sessions and sessions[sid] == req.get("token"):
            reply = {{
                "type": "attached",
                "channel": req.get("channel"),
                "servicePid": os.getpid(),
                "driverPid": os.getpid(),
                "generation": 1,
                "bundleId": {bundle_id:?},
            }}
            conn.sendall((json.dumps(reply) + "\n").encode())
            if req.get("channel") == "mcp":
                conn.sendall(b"PING\n")
        else:
            conn.sendall((json.dumps({{"type": "refused", "reason": "unauthorized"}}) + "\n").encode())
        conn.close()

threading.Thread(target=accept_loop, daemon=True).start()

sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()

for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    method = req["method"]
    params = req.get("params") or {{}}
    if method == "openSession":
        sessions[params["sessionId"]] = params["token"]
        res = {{"sessionId": params["sessionId"], "socketPath": sock_path, "servicePid": os.getpid(), "launch": launch_tok}}
        sys.stdout.write(json.dumps({{"id": rid, "result": res}}) + "\n")
    elif method == "stopSession":
        sys.stdout.write(json.dumps({{"id": rid, "result": {{"stopped": params.get("sessionId") in sessions}}}}) + "\n")
    elif method == "closeSession":
        sessions.pop(params.get("sessionId"), None)
        sys.stdout.write(json.dumps({{"id": rid, "result": {{}}}}) + "\n")
    sys.stdout.flush()
srv.close()
"#,
            sock_path = sock_path.display().to_string(),
        ),
    );

    let app = HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: HelperSource::Bundled,
    };
    let manager = HelperServiceManager::new();
    let manifest = dir.path().join("manifest.yaml");
    std::fs::write(&manifest, "version: 1\n").unwrap();

    let lease_a = manager
        .open_agent_session(&app, &manifest, &[])
        .await
        .expect("open session A");
    let lease_b = manager
        .open_agent_session(&app, &manifest, &[])
        .await
        .expect("open session B");

    // Both concurrent sessions share a single service process and generation.
    assert_eq!(
        lease_a.descriptor().service_pid,
        lease_b.descriptor().service_pid
    );
    assert_eq!(lease_a.descriptor().generation, 1);
    assert_eq!(lease_b.descriptor().generation, 1);
    assert_ne!(
        lease_a.descriptor().session_id,
        lease_b.descriptor().session_id
    );
    assert_eq!(manager.active_claims(bundle_id).await, 2);

    // Attach `"mcp"` channel and confirm handshake does not over-read subsequent bytes.
    let (mut stream, info) =
        attach_session_channel(lease_a.descriptor(), "mcp", Duration::from_secs(5))
            .await
            .expect("attach mcp channel");
    assert_eq!(info.channel, "mcp");
    assert_eq!(info.service_pid, lease_a.descriptor().service_pid);
    let mut ping = Vec::new();
    tokio::io::AsyncReadExt::read_to_end(&mut stream, &mut ping)
        .await
        .unwrap();
    assert_eq!(ping, b"PING\n");

    assert!(lease_a.stop().await.unwrap());
    lease_a.close().await;
    assert_eq!(manager.active_claims(bundle_id).await, 1);
    lease_b.close().await;
    assert_eq!(manager.active_claims(bundle_id).await, 0);
}

#[cfg(unix)]
#[tokio::test]
async fn shared_helper_service_drains_large_stderr_without_deadlock_and_bounds_stdout_line() {
    let dir = tempfile::tempdir().unwrap();
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let manifest = dir.path().join("manifest.yaml");
    std::fs::write(&manifest, "version: 1\n").unwrap();

    // 1. Service emits >128 KiB to stderr (exceeds OS pipe buffer) before and during
    //    openSession; must never deadlock because stderr is drained continuously.
    let noisy_exe = dir.path().join("noisy-stderr-service");
    super::super::test_script::write_fake_executable(
        &noisy_exe,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys
# Emit 160 KiB to stderr before hello (>64 KiB pipe buffer).
for i in range(160):
    sys.stderr.write(("noisy-diagnostic-" + str(i) + "-" + ("x" * 1000)) + "\n")
sys.stderr.flush()
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()
for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    method = req["method"]
    params = req.get("params") or {{}}
    if method == "openSession":
        for i in range(160):
            sys.stderr.write(("during-open-" + str(i) + "-" + ("y" * 1000)) + "\n")
        sys.stderr.flush()
        res = {{"sessionId": params["sessionId"], "socketPath": "/tmp/unused.sock", "servicePid": os.getpid(), "launch": "tok"}}
        sys.stdout.write(json.dumps({{"id": rid, "result": res}}) + "\n")
    else:
        sys.stdout.write(json.dumps({{"id": rid, "result": {{}}}}) + "\n")
    sys.stdout.flush()
"#
        ),
    );
    let noisy_app = HelperApp {
        app: dir.path().join("NoisyHelper.app"),
        executable: noisy_exe,
        bundle_id: bundle_id.to_owned(),
        source: HelperSource::Bundled,
    };
    let manager = HelperServiceManager::new();
    let lease = tokio::time::timeout(
        Duration::from_secs(5),
        manager.open_agent_session(&noisy_app, &manifest, &[]),
    )
    .await
    .expect("large stderr must not deadlock open_agent_session")
    .expect("open_agent_session should succeed");
    assert!(lease.is_alive());
    lease.close().await;
    assert_eq!(manager.active_claims(bundle_id).await, 0);

    // 2. Oversized stdout line (> MAX_LINE) fails cleanly, invalidates client, and drops claim.
    let giant_exe = dir.path().join("giant-line-service");
    super::super::test_script::write_fake_executable(
        &giant_exe,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()
for line in sys.stdin:
    sys.stdout.write("A" * (1024 * 1024 + 64) + "\n")
    sys.stdout.flush()
"#
        ),
    );
    let giant_app = HelperApp {
        app: dir.path().join("GiantHelper.app"),
        executable: giant_exe,
        bundle_id: bundle_id.to_owned(),
        source: HelperSource::Bundled,
    };
    let err = manager
        .open_agent_session(&giant_app, &manifest, &[])
        .await
        .err()
        .expect("oversized stdout line must fail");
    assert!(err.contains("exceeded"), "unexpected error: {err}");
    assert_eq!(manager.active_claims(bundle_id).await, 0);
}

#[cfg(unix)]
#[tokio::test]
async fn shared_helper_service_cancellation_releases_claim_and_error_never_kills_live_sibling() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join(MANAGED_HELPER_DIR);
    let installed_app_path = root.join("GOAT 2 Computer Use (Dev).app");
    std::fs::create_dir_all(&installed_app_path).unwrap();
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let manifest = dir.path().join("manifest.yaml");
    std::fs::write(&manifest, "version: 1\n").unwrap();

    // Subtest A: Mid-await cancellation of open_agent_session releases provisional claim and
    // releases the peer lock under `<root>/locks/`.
    let slow_exe = dir.path().join("slow-open-service");
    let slow_started = dir.path().join("slow.started");
    super::super::test_script::write_fake_executable(
        &slow_exe,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys, time
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()
for line in sys.stdin:
    req = json.loads(line)
    if req["method"] == "openSession":
        with open({started:?}, "w") as f:
            f.write("started\n")
        time.sleep(10)
    elif req["method"] == "closeSession":
        sys.stdout.write(json.dumps({{"id": req["id"], "result": {{}}}}) + "\n")
        sys.stdout.flush()
"#,
            started = slow_started.display().to_string(),
        ),
    );
    let slow_app = HelperApp {
        app: installed_app_path.clone(),
        executable: slow_exe,
        bundle_id: bundle_id.to_owned(),
        source: HelperSource::Installed,
    };
    let cancel_manager = std::sync::Arc::new(HelperServiceManager::new());
    let manifest_task = manifest.clone();
    let manager_task = cancel_manager.clone();
    let open_handle = tokio::spawn(async move {
        manager_task
            .open_agent_session(&slow_app, &manifest_task, &[])
            .await
    });

    // Wait deterministically until the helper has entered `openSession` so cancellation
    // always occurs mid-RPC under `ProvisionalClaimGuard` (never during Python startup).
    let start_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !slow_started.exists() {
        assert!(
            tokio::time::Instant::now() < start_deadline,
            "slow helper never entered openSession"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(cancel_manager.active_claims(bundle_id).await, 1);
    assert!(
        inspect_helper_peer_lock(&root).is_some(),
        "peer lock must be held while shared service is running"
    );

    open_handle.abort();
    let join_err = open_handle
        .await
        .err()
        .expect("aborted open_agent_session task must report cancellation");
    assert!(join_err.is_cancelled());

    // Mid-RPC cancellation invalidates the client immediately and last-claim release skips
    // `closeSession` to shut down the stalled helper + drop `<root>/locks/` well under 2s.
    let wait_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while cancel_manager.active_claims(bundle_id).await != 0
        || inspect_helper_peer_lock(&root).is_some()
    {
        assert!(
            tokio::time::Instant::now() < wait_deadline,
            "cancelled open_agent_session leaked claim={} or peer_lock={:?}",
            cancel_manager.active_claims(bundle_id).await,
            inspect_helper_peer_lock(&root)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(cancel_manager.active_claims(bundle_id).await, 0);
    assert!(inspect_helper_peer_lock(&root).is_none());

    // Subtest B: A failing second open_agent_session MUST NOT kill the shared service held by
    // a live sibling session.
    let sibling_exe = dir.path().join("fail-second-open-service");
    super::super::test_script::write_fake_executable(
        &sibling_exe,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()
opens = 0
sessions = set()
for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    method = req["method"]
    params = req.get("params") or {{}}
    if method == "openSession":
        opens += 1
        if opens == 2:
            sys.stdout.write(json.dumps({{"id": rid, "error": {{"code": "too_many_sessions", "message": "simulated failure"}}}}) + "\n")
        else:
            sessions.add(params["sessionId"])
            res = {{"sessionId": params["sessionId"], "socketPath": "/tmp/sib.sock", "servicePid": os.getpid(), "launch": "launch-tok"}}
            sys.stdout.write(json.dumps({{"id": rid, "result": res}}) + "\n")
    elif method == "stopSession":
        sys.stdout.write(json.dumps({{"id": rid, "result": {{"stopped": params.get("sessionId") in sessions}}}}) + "\n")
    elif method == "closeSession":
        sessions.discard(params.get("sessionId"))
        sys.stdout.write(json.dumps({{"id": rid, "result": {{}}}}) + "\n")
    sys.stdout.flush()
"#
        ),
    );
    let sibling_app = HelperApp {
        app: dir.path().join("SiblingHelper.app"),
        executable: sibling_exe,
        bundle_id: bundle_id.to_owned(),
        source: HelperSource::Bundled,
    };
    let sib_manager = HelperServiceManager::new();
    let lease_a = sib_manager
        .open_agent_session(&sibling_app, &manifest, &[])
        .await
        .expect("first session opens");
    assert_eq!(sib_manager.active_claims(bundle_id).await, 1);

    let err_b = sib_manager
        .open_agent_session(&sibling_app, &manifest, &[])
        .await
        .err()
        .expect("second session fails with JSON-RPC error");
    assert!(err_b.contains("simulated failure"), "{err_b}");

    // Sibling session A must remain completely alive on the SAME service process.
    assert_eq!(sib_manager.active_claims(bundle_id).await, 1);
    assert!(lease_a.is_alive(), "live sibling must remain alive");
    assert!(
        lease_a.stop().await.unwrap(),
        "stopSession on live sibling must still reach the running shared service"
    );
    lease_a.close().await;
    assert_eq!(sib_manager.active_claims(bundle_id).await, 0);
}

#[tokio::test]
async fn packaged_developer_id_nightly_runs_bundled_in_place_without_creating_managed_dir() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("GOAT 2 (Nightly).app");
    let source = app.join("Contents/Helpers/GOAT 2 Computer Use (Nightly).app");
    FakeInstallerOps::write_fake_bundle(
        &source,
        &FakeBundleMeta {
            cdhash: "nightlygen1".into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: "si.goat.goat2.nightly.computer-use".into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    std::fs::write(
        source.join("Contents/Info.plist"),
        r#"<plist><dict><key>CFBundleDisplayName</key><string>GOAT 2 Computer Use (Nightly)</string></dict></plist>"#,
    )
    .unwrap();
    let bundled = HelperApp {
        app: source.clone(),
        executable: source.join("Contents/MacOS/GOAT Computer Use"),
        bundle_id: "si.goat.goat2.nightly.computer-use".into(),
        source: HelperSource::Bundled,
    };
    let data = dir.path().join("data");
    let resolution = resolve_packaged_helper(
        PackagedHelperInput {
            app_bundle: app,
            bundled: Some(bundled),
            data_dir: &data,
            busy: false,
        },
        &FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM)),
    )
    .await;
    let helper = resolution
        .helper
        .expect("Developer ID nightly bundled helper must resolve");
    assert_eq!(helper.source, HelperSource::Bundled);
    assert_eq!(helper.app, source);
    assert_eq!(resolution.diagnostic_reason, None);
    assert!(
        !data.join(MANAGED_HELPER_DIR).exists(),
        "packaged Developer ID build must NOT copy into <dataDir>/computer-use-helper/"
    );
}

#[tokio::test]
async fn managed_copy_fallback_uses_cfbundle_display_name_not_legacy_name() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("GOAT 2 (Nightly).app");
    let source = app.join("Contents/Helpers/HelperSource.app");
    let root = dir.path().join("userdata/computer-use-helper");
    let bundle_id = "si.goat.goat2.nightly.computer-use";
    FakeInstallerOps::write_fake_bundle(
        &source,
        &FakeBundleMeta {
            cdhash: "nightlycopy1".into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: bundle_id.into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    std::fs::write(
        source.join("Contents/Info.plist"),
        r#"<plist><dict><key>CFBundleDisplayName</key><string>GOAT 2 Computer Use (Nightly)</string></dict></plist>"#,
    )
    .unwrap();
    let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));
    let result = install_managed_helper(
        &HelperInstallInput {
            app,
            source,
            bundle_id: bundle_id.into(),
            root: root.clone(),
            busy: false,
        },
        &ops,
    )
    .await;
    let expected = root.join("GOAT 2 Computer Use (Nightly).app");
    assert_eq!(
        result,
        HelperInstallResult::Found {
            path: expected.clone(),
            source: HelperSource::Installed,
            note: None,
        }
    );
    assert!(expected.is_dir());
    assert!(
        !root.join(LEGACY_MANAGED_HELPER_APP_NAME).exists(),
        "managed copy must not create legacy GOAT Computer Use.app"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn safe_upgrade_cleanup_removes_legacy_helper_only_when_unlocked() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join(MANAGED_HELPER_DIR);
    let legacy_active = root.join(LEGACY_MANAGED_HELPER_APP_NAME);
    let legacy_gen = root
        .join("generations/oldgen1")
        .join(LEGACY_MANAGED_HELPER_APP_NAME);
    std::fs::create_dir_all(&legacy_active).unwrap();
    std::fs::create_dir_all(&legacy_gen).unwrap();
    let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));

    // Busy -> must NOT clean up.
    assert!(!cleanup_legacy_managed_helper(&root, true, &ops));
    assert!(legacy_active.exists());

    // Active peer lock -> must NOT clean up.
    let mut peer_guard = acquire_helper_peer_lock(&root, None, Some("active-peer")).unwrap();
    assert!(!cleanup_legacy_managed_helper(&root, false, &ops));
    assert!(legacy_active.exists());
    peer_guard.release();

    // Unlocked and idle -> legacy copy and legacy-only generations are cleaned safely.
    assert!(cleanup_legacy_managed_helper(&root, false, &ops));
    assert!(!legacy_active.exists());
    assert!(!root.join("generations").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn safe_upgrade_cleanup_blocks_symlinks_and_preserves_siblings() {
    let dir = tempfile::tempdir().unwrap();
    let ops = FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM));

    // 1. Symlinked root must be refused without touching the target directory.
    let outside = dir.path().join("outside-target");
    std::fs::create_dir_all(outside.join(LEGACY_MANAGED_HELPER_APP_NAME)).unwrap();
    let symlink_root = dir.path().join("symlink-root");
    std::os::unix::fs::symlink(&outside, &symlink_root).unwrap();
    assert!(!cleanup_legacy_managed_helper(&symlink_root, false, &ops));
    assert!(outside.join(LEGACY_MANAGED_HELPER_APP_NAME).is_dir());

    // 2. Real root with a symlinked generation entry AND a generation dir containing both a
    // legacy bundle and a sibling bundle: symlink target must stay untouched, sibling must
    // stay untouched, and ONLY the legacy bundle inside the real generation dir is removed.
    let root = dir.path().join(MANAGED_HELPER_DIR);
    let generations = root.join("generations");
    let symlink_gen_target = dir.path().join("escaped-gen");
    std::fs::create_dir_all(symlink_gen_target.join(LEGACY_MANAGED_HELPER_APP_NAME)).unwrap();
    std::fs::create_dir_all(&generations).unwrap();
    std::os::unix::fs::symlink(&symlink_gen_target, generations.join("escape-link")).unwrap();

    let mixed_gen = generations.join("mixed-gen");
    let legacy_in_mixed = mixed_gen.join(LEGACY_MANAGED_HELPER_APP_NAME);
    let sibling_bundle = mixed_gen.join("GOAT 2 Computer Use (Nightly).app");
    std::fs::create_dir_all(&legacy_in_mixed).unwrap();
    std::fs::create_dir_all(&sibling_bundle).unwrap();
    std::fs::write(sibling_bundle.join("keep.txt"), "keep").unwrap();

    assert!(cleanup_legacy_managed_helper(&root, false, &ops));
    assert!(
        !legacy_in_mixed.exists(),
        "legacy bundle inside real generation dir should be removed"
    );
    assert!(
        sibling_bundle.join("keep.txt").is_file(),
        "sibling bundle inside generation dir must be preserved"
    );
    assert!(
        symlink_gen_target
            .join(LEGACY_MANAGED_HELPER_APP_NAME)
            .is_dir(),
        "symlinked generation target outside root must never be traversed or deleted"
    );
}

#[tokio::test]
async fn packaged_developer_id_bundled_fast_path_rejects_invalid_cdhash() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("GOAT 2.app");
    let source = app.join("Contents/Helpers/GOAT 2 Computer Use.app");
    let bundle_id = "si.goat.goat2.computer-use";
    FakeInstallerOps::write_fake_bundle(
        &app,
        &FakeBundleMeta {
            cdhash: "deadbeef01".into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: "si.goat.goat2".into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    FakeInstallerOps::write_fake_bundle(
        &source,
        &FakeBundleMeta {
            cdhash: "not-a-valid-hex-cdhash!".into(),
            team: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            bundle_id: bundle_id.into(),
            driver: pin::DRIVER_VERSION.into(),
            valid_seal: true,
        },
    );
    let bundled = HelperApp {
        app: source.clone(),
        executable: source.join("Contents/MacOS/GOAT Computer Use"),
        bundle_id: bundle_id.into(),
        source: HelperSource::Bundled,
    };
    let data = dir.path().join("data");
    let resolution = resolve_packaged_helper(
        PackagedHelperInput {
            app_bundle: app,
            bundled: Some(bundled),
            data_dir: &data,
            busy: false,
        },
        &FakeInstallerOps::new(Some(GOAT_DEVELOPER_ID_TEAM)),
    )
    .await;
    assert!(
        resolution.helper.is_none(),
        "Developer ID bundled fast-path must fail closed when cdhash is invalid"
    );
    assert!(resolution.diagnostic_reason.is_some());
}

#[tokio::test]
async fn non_bundled_host_exe_reports_honest_outside_app_bundle_diagnostic() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let fake_host = dir.path().join(".local/bin/goat2-host");
    std::fs::create_dir_all(fake_host.parent().unwrap()).unwrap();
    std::fs::write(&fake_host, b"#!/bin/sh\n").unwrap();

    let resolved = resolve_launch_cached(&data, Some(&fake_host), None, None, false).await;
    assert!(resolved.helper.helper.is_none());
    assert!(resolved.direct_driver.is_none());
    let reason = resolved
        .helper
        .diagnostic_reason
        .expect("non-bundled host without driver must emit diagnostic_reason");
    assert!(
        reason.contains("outside a GOAT 2 app bundle"),
        "expected honest outside-app-bundle diagnostic, got: {reason}"
    );
}

/// A shared helper service and everything it started end at host shutdown, for every generation
/// (one replaced executable keeps its old service for the leases on it), and the manager opens a
/// fresh service afterwards (#4771).
#[cfg(unix)]
#[tokio::test]
async fn shared_helper_service_shutdown_all_ends_every_generation_and_its_children() {
    fn write_service(exe: &Path, bundle_id: &str, child_pid_file: &Path) {
        super::super::test_script::write_fake_executable(
            exe,
            format!(
                r#"#!/usr/bin/env python3
import json, os, subprocess, sys
child = subprocess.Popen(["sleep", "300"])
with open({child_pid_file:?} + ".tmp", "w") as f:
    f.write(str(child.pid))
os.rename({child_pid_file:?} + ".tmp", {child_pid_file:?})
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()
for line in sys.stdin:
    req = json.loads(line)
    params = req.get("params") or {{}}
    if req["method"] == "openSession":
        res = {{"sessionId": params["sessionId"], "socketPath": "/nonexistent", "servicePid": os.getpid(), "launch": "x"}}
        sys.stdout.write(json.dumps({{"id": req["id"], "result": res}}) + "\n")
    else:
        sys.stdout.write(json.dumps({{"id": req["id"], "result": {{}}}}) + "\n")
    sys.stdout.flush()
# stdin closed: exit at once and leave the child running, as a service that forgets its driver
"#,
                child_pid_file = child_pid_file.display().to_string(),
            ),
        );
    }
    async fn read_pid(path: &Path) -> i32 {
        // The service proves its child started before the shutdown under test runs.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(text) = std::fs::read_to_string(path)
                && let Ok(pid) = text.trim().parse()
            {
                return pid;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "child pid file never appeared"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    fn gone(pid: i32) -> bool {
        // SAFETY: a liveness probe, no signal is sent.
        if unsafe { libc::kill(pid, 0) } != 0 {
            return true;
        }
        // A zombie waiting for an init that does not reap (containers) is gone too.
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            stat.rsplit(')')
                .next()
                .is_some_and(|rest| rest.trim_start().starts_with('Z'))
        })
    }
    async fn wait_gone(pid: i32) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if gone(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    let dir = tempfile::tempdir().unwrap();
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let (exe_a, exe_b) = (dir.path().join("svc-a"), dir.path().join("svc-b"));
    let (child_a, child_b) = (
        dir.path().join("child-a.pid"),
        dir.path().join("child-b.pid"),
    );
    write_service(&exe_a, bundle_id, &child_a);
    write_service(&exe_b, bundle_id, &child_b);
    let app = |executable: PathBuf| HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable,
        bundle_id: bundle_id.to_owned(),
        source: HelperSource::Bundled,
    };
    let manifest = dir.path().join("manifest.yaml");
    std::fs::write(&manifest, "version: 1\n").unwrap();
    let manager = HelperServiceManager::new();

    let lease_a = manager
        .open_agent_session(&app(exe_a.clone()), &manifest, &[])
        .await
        .expect("open on service A");
    // A replaced executable starts a second generation; A stays up for lease_a.
    let lease_b = manager
        .open_agent_session(&app(exe_b), &manifest, &[])
        .await
        .expect("open on service B");
    assert_ne!(
        lease_a.descriptor().generation,
        lease_b.descriptor().generation
    );
    let services = [
        lease_a.descriptor().service_pid as i32,
        lease_b.descriptor().service_pid as i32,
    ];
    let children = [read_pid(&child_a).await, read_pid(&child_b).await];

    manager.shutdown_all().await;

    for pid in services.into_iter().chain(children) {
        assert!(
            wait_gone(pid).await,
            "pid {pid} outlived the helper service shutdown"
        );
    }
    assert!(!lease_a.is_alive());
    assert!(!lease_b.is_alive());
    lease_a.close().await;
    lease_b.close().await;

    // The manager is process-wide: a later host in this process still gets a service.
    let _ = std::fs::remove_file(&child_a);
    let lease = manager
        .open_agent_session(&app(exe_a), &manifest, &[])
        .await
        .expect("open after shutdown_all");
    assert!(lease.is_alive());
    let child = read_pid(&child_a).await;
    manager.shutdown_all().await;
    assert!(wait_gone(child).await);
    lease.close().await;
}

/// A request that acts on an app: the caller learns whether the helper can have acted, from the lines a
/// real child process writes.
#[cfg(unix)]
#[tokio::test]
async fn a_checked_request_says_whether_the_helper_can_have_acted() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("fake-checked-service");
    let log = dir.path().join("methods.log");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    super::super::test_script::write_fake_executable(
        &exe,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys, time
def say(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()
say({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["sessions", "overlayAck"]}})
for line in sys.stdin:
    req = json.loads(line)
    rid, method = req["id"], req["method"]
    with open({log:?}, "a") as f:
        f.write(method + "\n")
    if method == "openSession":
        params = req["params"]
        say({{"id": rid, "result": {{"sessionId": params["sessionId"], "socketPath": "/tmp/unused", "servicePid": os.getpid(), "launch": "launch-secret-token-1234567890"}}}})
    elif method == "refuse":
        say({{"id": rid, "error": {{"code": "app_not_approved", "message": "Target app is not approved."}}}})
    elif method == "slow":
        time.sleep(1.5)
        say({{"id": rid, "result": {{}}}})
    elif method == "silent":
        pass
    else:
        say({{"id": rid, "result": {{"method": method}}}})
"#
        ),
    );
    let app = HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: HelperSource::Bundled,
    };
    let manager = HelperServiceManager::new();
    let manifest = dir.path().join("manifest.yaml");
    std::fs::write(&manifest, "version: 1\n").unwrap();
    let ask = async |method: &str, timeout_ms: u64, wait_ms: u64, allowed: bool| {
        manager
            .call_active_service_rpc_checked(
                bundle_id,
                method,
                json!({}),
                Duration::from_millis(timeout_ms),
                Duration::from_millis(wait_ms),
                &move || allowed,
            )
            .await
    };
    let not_sent = |result: Result<Value, ServiceCallError>| {
        assert!(
            matches!(result, Err(ServiceCallError::NotSent(_))),
            "{result:?}"
        );
    };
    not_sent(ask("press", 5_000, 5_000, true).await);
    let lease = manager
        .open_agent_session(&app, &manifest, &[])
        .await
        .expect("open session");

    assert_eq!(
        ask("press", 5_000, 5_000, true).await.unwrap()["method"],
        "press"
    );
    assert_eq!(
        ask("refuse", 5_000, 5_000, true).await,
        Err(ServiceCallError::Refused {
            code: "app_not_approved".into(),
            message: "Target app is not approved.".into(),
        })
    );
    // The text form names the code too, which callers match on.
    let text = manager
        .call_active_service_rpc(bundle_id, "refuse", json!({}), Duration::from_secs(5))
        .await
        .unwrap_err();
    assert!(text.contains("app_not_approved"), "{text}");
    not_sent(ask("withdrawn", 5_000, 5_000, false).await);
    let (slow, waited) = tokio::join!(ask("slow", 10_000, 5_000, true), async {
        // The slow request must hold the connection first.
        for _ in 0..1_000 {
            if std::fs::read_to_string(&log)
                .unwrap_or_default()
                .contains("slow")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        ask("behind", 5_000, 100, true).await
    });
    slow.expect("slow answer");
    not_sent(waited);
    // Last: a request without an answer ends the connection.
    assert!(matches!(
        ask("silent", 200, 5_000, true).await,
        Err(ServiceCallError::NoAnswer(_))
    ));
    not_sent(ask("press", 5_000, 5_000, true).await);
    let methods = std::fs::read_to_string(&log).unwrap();
    for never in ["withdrawn", "behind"] {
        assert!(!methods.contains(never), "{methods}");
    }
    lease.close().await;
}
