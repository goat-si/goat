use super::*;

#[test]
fn labels_and_settings_issues_match_v1() {
    assert_eq!(antigravity_auth_label("oauth-personal"), "Google account");
    assert_eq!(antigravity_auth_label("gemini-api-key"), "Gemini API key");
    let none = AntigravityProbeSettings::default();
    assert_eq!(antigravity_auth_config_issue("oauth-personal", &none), None);
    assert_eq!(
        antigravity_auth_config_issue("gemini-api-key", &none),
        Some("Enter a Gemini API key in the Antigravity provider settings.")
    );
    let gcp = AntigravityProbeSettings {
        api_key_set: false,
        gcp_project: "p".into(),
        gcp_location: "l".into(),
    };
    assert_eq!(antigravity_auth_config_issue("agent-platform", &gcp), None);
    assert!(antigravity_auth_config_issue("oauth-business", &none).is_some());
}

#[test]
fn resolution_prefers_custom_then_runtime_then_agy() {
    let dir = tempfile::tempdir().unwrap();
    let env = std::collections::BTreeMap::from([(
        "PATH".to_owned(),
        dir.path().to_string_lossy().into_owned(),
    )]);
    assert_eq!(
        resolve_antigravity_executable(None, Path::new("agy_acp_server"), &env),
        Err(NOT_INSTALLED)
    );
    // Only an executable file counts (v1 AntigravityInstallationLookup.ts:60-70): on Windows
    // one with a PATHEXT extension (an extensionless `agy` is not a program there). The
    // lookup names the file with PATHEXT's spelling (`.CMD`), as v1's `which` does.
    let agy = dir
        .path()
        .join(if cfg!(windows) { "agy.CMD" } else { "agy" });
    std::fs::write(&agy, b"").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(
        resolve_antigravity_executable(None, Path::new("agy_acp_server"), &env),
        Ok(agy)
    );
    assert_eq!(
        resolve_antigravity_executable(
            Some(Path::new("/goat2-no/agy")),
            Path::new("agy_acp_server"),
            &env
        ),
        Err(CUSTOM_MISSING)
    );
}

#[cfg(unix)]
fn executable(path: &Path, body: &[u8]) {
    crate::test_script::write_script(path, std::str::from_utf8(body).unwrap());
}

/// `agy` installed into a user folder that the PATH of an app started outside a terminal lacks
/// (Google's installer, npm, Volta, pnpm, Bun) is still found, in that order, and nothing is
/// found while no folder has it.
#[cfg(unix)]
#[test]
fn agy_outside_the_app_path_is_found_in_the_usual_user_folders() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let env = std::collections::BTreeMap::from([
        ("PATH".to_owned(), elsewhere.to_string_lossy().into_owned()),
        ("HOME".to_owned(), home.to_string_lossy().into_owned()),
    ]);
    let program = Path::new("agy_acp_server");
    assert_eq!(
        resolve_antigravity_runtime(None, program, &env, None),
        Err(NOT_INSTALLED)
    );
    for folder in [
        ".bun/bin",
        ".local/share/pnpm",
        ".volta/bin",
        ".npm-global/bin",
        ".local/bin",
    ] {
        let bin = home.join(folder);
        std::fs::create_dir_all(&bin).unwrap();
        executable(&bin.join("agy"), b"#!/bin/sh\n");
        let found = resolve_antigravity_runtime(None, program, &env, None).unwrap();
        assert_eq!(found.executable, bin.join("agy"), "{folder}");
        assert!(!found.managed);
    }
}

/// v1 resolve (AntigravityInstallation.ts:272-308) and completedRelease (:189-226): the
/// active managed release wins over PATH, with the version from its install record; a record
/// that does not match its files is "incomplete"; a custom executable wins over both.
#[cfg(unix)]
#[test]
fn an_active_managed_release_wins_over_path() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    executable(&bin.join("agy"), b"#!/bin/sh\n");
    let env =
        std::collections::BTreeMap::from([("PATH".to_owned(), bin.to_string_lossy().into_owned())]);
    let managed = managed_directory(dir.path());
    let program = Path::new("agy_acp_server");
    let path_only = resolve_antigravity_runtime(None, program, &env, Some(&managed)).unwrap();
    assert_eq!(
        (path_only.executable, path_only.managed),
        (bin.join("agy"), false)
    );

    let id = "d".repeat(64);
    let release = managed.join("versions").join(&id);
    std::fs::create_dir_all(&release).unwrap();
    executable(&release.join("antigravity"), b"runtime");
    std::fs::write(
        managed.join("active.json"),
        // With a UTF-8 BOM, as a Windows editor saves it (windows-utf8-bom-json-parse).
        format!("\u{FEFF}{{\"releaseId\":\"{id}\"}}"),
    )
    .unwrap();
    let record = |bytes: u64| {
        serde_json::json!({"releaseId": id, "version": "1.5.18", "harness": null,
            "executable": {"name": "antigravity", "bytes": bytes}})
        .to_string()
    };
    std::fs::write(release.join(RELEASE_RECORD), record(7)).unwrap();
    let resolved = resolve_antigravity_runtime(None, program, &env, Some(&managed)).unwrap();
    assert_eq!(resolved.executable, release.join("antigravity"));
    assert_eq!(resolved.version.as_deref(), Some("1.5.18"));
    assert!(resolved.managed);

    std::fs::write(release.join(RELEASE_RECORD), record(8)).unwrap();
    assert_eq!(
        resolve_antigravity_runtime(None, program, &env, Some(&managed)),
        Err(MANAGED_INCOMPLETE)
    );
    let custom = resolve_antigravity_runtime(Some(&bin.join("agy")), program, &env, Some(&managed));
    assert_eq!(custom.unwrap().executable, bin.join("agy"));
}

/// The catalog check is bounded: an agent that never answers ends as v1's timeout message
/// (on tokio's paused clock; the bound is below the engine's own handshake timeout).
#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn a_catalog_check_that_hangs_times_out() {
    use crate::agents::antigravity::{Antigravity, AntigravityInstallation, AntigravityLaunch};
    use crate::agents::antigravity_auth::AntigravityProfile;
    let dir = tempfile::tempdir().unwrap();
    let agent = dir.path().join("agy");
    executable(&agent, b"#!/bin/sh\nexec sleep 30\n");
    let flavor = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(agent.clone()),
            profile: AntigravityProfile::new(&dir.path().join("profile"), "true".into()),
            runtime_temp_directory: None,
            base_env: Some(Default::default()),
        }),
        ..Default::default()
    };
    let factory = AcpEngineFactory::new(std::sync::Arc::new(flavor));
    let spec = super::super::probe_spec(dir.path(), None);
    let started = tokio::time::Instant::now();
    let timeout = std::time::Duration::from_millis(300);
    let outcome = check_catalog(
        factory,
        spec,
        timeout,
        CATALOG_MODEL_PROBE_STEP_TIMEOUT,
        &mut None,
    )
    .await;
    assert_eq!(outcome, Err(REFRESH_TIMED_OUT.to_owned()));
    assert_eq!(started.elapsed(), timeout);
}

/// Pool review of 58fbfdc75a (P1): a refresh queued behind a check is handed to a new task
/// when the check ends or its holder is aborted; a sign-in's recheck between that handoff and
/// the task's first step takes the check over, so the task starts no session and the sign-in
/// keeps the check, with the refresh still queued: the sign-in's end runs it once (pool
/// review of 5bb8359c74, P2). The current-thread runtime runs the spawned task only once the
/// test awaits, which places the recheck in that gap without a sleep. The runtime records
/// each process start, so the test counts the agy processes that ran; every wait is bounded
/// only as a hang guard.
#[cfg(unix)]
#[tokio::test]
async fn a_rerun_a_sign_in_took_over_before_it_ran_starts_no_session() {
    use crate::agents::antigravity::{Antigravity, AntigravityInstallation, AntigravityLaunch};
    use crate::agents::antigravity_account::CatalogCheck;
    use crate::agents::antigravity_auth::AntigravityProfile;
    const GUARD: std::time::Duration = std::time::Duration::from_secs(20);
    let dir = tempfile::tempdir().unwrap();
    let agent = dir.path().join("agy");
    let marker = dir.path().join("starts");
    // Counted: the sessions it was started for (`agy acp ..`), not the one read of its version.
    let script = format!("#!/bin/sh\necho \"$1\" >> '{}'\nexit 1\n", marker.display());
    executable(&agent, script.as_bytes());
    let started = || {
        std::fs::read_to_string(&marker)
            .unwrap_or_default()
            .lines()
            .filter(|subcommand| *subcommand == "acp")
            .count()
    };
    let flavor = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(agent.clone()),
            profile: AntigravityProfile::new(&dir.path().join("profile"), "true".into()),
            runtime_temp_directory: None,
            base_env: Some(Default::default()),
        }),
        ..Default::default()
    };
    let factory = AcpEngineFactory::new(std::sync::Arc::new(flavor));
    let accounts = factory.flavor().antigravity_accounts().unwrap();
    let profile = factory.flavor().account_profile();
    let (seen, mut starts) = tokio::sync::mpsc::unbounded_channel();
    accounts.watch_check_starts(seen, None);
    let (changed, mut ended) = tokio::sync::mpsc::unbounded_channel();
    accounts.on_change(std::sync::Arc::new(move |id: &str| {
        let _ = changed.send(id.to_owned());
    }));
    let config = ProbeConfig::default();
    for (round, aborted) in [false, true].into_iter().enumerate() {
        let claim = accounts.request_catalog(&profile).expect("starts");
        assert_eq!(accounts.request_catalog(&profile), None); // a refresh queued behind it
        let hold = hold_catalog(&factory, &config, &agent, claim).unwrap();
        if aborted {
            drop(hold);
        } else {
            hold.end(Ok(()));
        }
        let sign_in = accounts.recheck(&profile).expect("kept");
        let step = tokio::time::timeout(GUARD, starts.recv());
        let (rerun, current) = step
            .await
            .expect("hang guard")
            .expect("the rerun task runs");
        assert_ne!(rerun, claim, "aborted: {aborted}");
        assert!(
            !current,
            "aborted: {aborted}: the superseded rerun started a session"
        );
        assert_eq!(accounts.catalog(&profile), CatalogCheck::Running);
        assert_eq!(
            started(),
            round,
            "aborted: {aborted}: no agy process started"
        );
        // The sign-in still holds the check, the refresh still queued: the sign-in's end runs
        // it once, as a fresh claim that starts agy.
        hold_catalog(&factory, &config, &agent, sign_in)
            .unwrap()
            .end(Ok(()));
        let step = tokio::time::timeout(GUARD, starts.recv());
        let (next, current) = step.await.expect("hang guard").expect("the refresh runs");
        assert!(
            current && next != rerun && next != sign_in,
            "aborted: {aborted}"
        );
        let end = tokio::time::timeout(GUARD, ended.recv());
        assert_eq!(
            end.await.expect("hang guard").as_deref(),
            Some("antigravity")
        );
        assert_eq!(
            started(),
            round + 1,
            "aborted: {aborted}: one agy process per refresh"
        );
        assert!(matches!(
            accounts.catalog(&profile),
            CatalogCheck::Failed { .. }
        ));
        assert!(starts.try_recv().is_err() && ended.try_recv().is_err());
    }
}

/// Pool review of c1867db9a1 (P2): a queued refresh's run passed its start check, and a
/// sign-in takes the check over before that run starts agy (the test seam holds the run right
/// after `start_run`). The sign-in's run starts only once the superseded run has stopped,
/// which starts no agy, and the refresh is still owed: it runs once after the sign-in's check.
/// The agent records each process start; every wait is bounded only as a hang guard.
#[cfg(unix)]
#[tokio::test]
async fn a_sign_in_taking_over_a_started_rerun_waits_for_it_and_keeps_the_refresh() {
    use crate::agents::antigravity::{Antigravity, AntigravityInstallation, AntigravityLaunch};
    use crate::agents::antigravity_auth::AntigravityProfile;
    const GUARD: std::time::Duration = std::time::Duration::from_secs(20);
    let dir = tempfile::tempdir().unwrap();
    let agent = dir.path().join("agy");
    let marker = dir.path().join("starts");
    // Counted: the sessions it was started for (`agy acp ..`), not the one read of its version.
    let script = format!("#!/bin/sh\necho \"$1\" >> '{}'\nexit 1\n", marker.display());
    executable(&agent, script.as_bytes());
    let started = || {
        std::fs::read_to_string(&marker)
            .unwrap_or_default()
            .lines()
            .filter(|subcommand| *subcommand == "acp")
            .count()
    };
    let flavor = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(agent.clone()),
            profile: AntigravityProfile::new(&dir.path().join("profile"), "true".into()),
            runtime_temp_directory: None,
            base_env: Some(Default::default()),
        }),
        ..Default::default()
    };
    let factory = AcpEngineFactory::new(std::sync::Arc::new(flavor));
    let accounts = factory.flavor().antigravity_accounts().unwrap();
    let profile = factory.flavor().account_profile();
    let gate = std::sync::Arc::new(tokio::sync::Semaphore::new(0));
    let (seen, mut starts) = tokio::sync::mpsc::unbounded_channel();
    accounts.watch_check_starts(seen, Some(gate.clone()));
    let (changed, mut ended) = tokio::sync::mpsc::unbounded_channel();
    accounts.on_change(std::sync::Arc::new(move |id: &str| {
        let _ = changed.send(id.to_owned());
    }));
    let config = ProbeConfig::default();
    type Starts = tokio::sync::mpsc::UnboundedReceiver<(
        crate::agents::antigravity_account::CatalogClaim,
        bool,
    )>;
    async fn next_start(
        starts: &mut Starts,
    ) -> (crate::agents::antigravity_account::CatalogClaim, bool) {
        let step = tokio::time::timeout(GUARD, starts.recv());
        step.await.expect("hang guard").expect("a run reports")
    }

    let claim = accounts.request_catalog(&profile).expect("starts");
    assert_eq!(accounts.request_catalog(&profile), None); // a refresh queued behind it
    hold_catalog(&factory, &config, &agent, claim)
        .unwrap()
        .end(Ok(()));
    let (rerun, current) = next_start(&mut starts).await;
    assert!(
        current,
        "the refresh's run passed start_run and is held there"
    );
    let sign_in = accounts.recheck(&profile).expect("kept");
    gate.close(); // every run goes on from here
    let mut hold = hold_catalog(&factory, &config, &agent, sign_in).unwrap();
    let start = tokio::time::timeout(GUARD, hold.start_run());
    assert!(start.await.expect("hang guard"), "the sign-in's run starts");
    assert_eq!(next_start(&mut starts).await, (sign_in, true));
    assert_eq!(started(), 0, "the superseded run started agy");
    let outcome = catalog_check_within(&factory, &config, &agent, GUARD).await;
    assert_eq!(started(), 1, "only the sign-in's agy ran");
    hold.end(outcome);
    let (next, current) = next_start(&mut starts).await;
    assert!(
        current && next != rerun && next != sign_in,
        "the refresh still runs"
    );
    let end = tokio::time::timeout(GUARD, ended.recv());
    assert_eq!(
        end.await.expect("hang guard").as_deref(),
        Some("antigravity")
    );
    assert_eq!(started(), 2, "one agy for the sign-in, one for the refresh");
    assert!(starts.try_recv().is_err() && ended.try_recv().is_err());
}

#[test]
fn antigravity_probe_sets_can_logout_from_agent_capability_and_auth_mode() {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    let agy = dir.path().join("agy");
    #[cfg(unix)]
    crate::test_script::write_script(&agy, "#!/bin/sh\nexit 0\n");
    // Windows runs only a file with a PATHEXT extension.
    #[cfg(not(unix))]
    let agy = dir.path().join("agy.cmd");
    #[cfg(not(unix))]
    std::fs::write(&agy, "@exit /b 0\r\n").unwrap();
    let profile_dir = dir.path().join("profile");
    let build = |auth: crate::agents::antigravity_auth::AntigravityAuthConfig, can_logout: bool| {
        let flavor = crate::agents::antigravity::Antigravity {
            auth,
            launch: Some(crate::agents::antigravity::AntigravityLaunch {
                installation: crate::agents::antigravity::AntigravityInstallation::external(
                    agy.clone(),
                ),
                profile: crate::agents::antigravity_auth::AntigravityProfile::new(
                    &profile_dir,
                    String::new(),
                ),
                runtime_temp_directory: None,
                base_env: None,
            }),
            ..crate::agents::antigravity::Antigravity::default()
        };
        flavor.accounts.session_started_with_logout(
            &profile_dir,
            &crate::wire::SessionSetup::default(),
            false,
            Some("1.6.0"),
            can_logout,
        );
        let accounts = flavor.accounts.clone();
        let factory = AcpEngineFactory::new(std::sync::Arc::new(flavor));
        let config = ProbeConfig {
            launch: Some(goat2_engine_api::LaunchSpec {
                binary: Some(agy.clone()),
                args: Vec::new(),
                env: std::collections::BTreeMap::new(),
            }),
            ..ProbeConfig::default()
        };
        let result = check_antigravity_provider(&factory, &config);
        let claim = accounts.request_catalog(&profile_dir).unwrap();
        let checking = check_antigravity_provider(&factory, &config);
        assert_eq!(
            checking.catalog_freshness,
            Some(goat2_contracts::CatalogFreshness::Cached)
        );
        assert!(
            accounts
                .end_catalog(&profile_dir, claim, Err("offline".into()))
                .is_none()
        );
        let failed = check_antigravity_provider(&factory, &config);
        assert_eq!(
            failed.catalog_freshness,
            Some(goat2_contracts::CatalogFreshness::Cached)
        );
        assert!(result.catalog_fetched_at.is_some());
        assert_eq!(result.catalog_fetched_at, failed.catalog_fetched_at);
        result
    };

    let oauth_logout = build(
        crate::agents::antigravity_auth::AntigravityAuthConfig::default(),
        true,
    );
    assert_eq!(
        oauth_logout.auth.status,
        ServerProviderAuthStatus::Authenticated
    );
    assert_eq!(oauth_logout.auth.can_logout, Some(true));

    let oauth_no_logout = build(
        crate::agents::antigravity_auth::AntigravityAuthConfig::default(),
        false,
    );
    assert_eq!(oauth_no_logout.auth.can_logout, Some(false));

    let api_key_mode = build(
        crate::agents::antigravity_auth::AntigravityAuthConfig {
            auth_method: crate::agents::antigravity_auth::AntigravityAuthMethod::GeminiApiKey,
            api_key: "test-key".into(),
            ..Default::default()
        },
        true,
    );
    assert_eq!(api_key_mode.auth.can_logout, Some(false));
}

#[cfg(unix)]
#[test]
fn resolve_antigravity_runtime_falls_back_to_home_local_bin_agy() {
    let dir = tempfile::tempdir().unwrap();
    let local_bin = dir.path().join(".local").join("bin");
    std::fs::create_dir_all(&local_bin).unwrap();
    let agy = local_bin.join("agy");
    crate::test_script::write_script(&agy, "#!/bin/sh\necho 1.5.25\n");

    let mut env = std::collections::BTreeMap::new();
    env.insert("PATH".into(), "/nonexistent-path-only".into());
    env.insert("HOME".into(), dir.path().display().to_string());

    let found = resolve_antigravity_runtime(None, Path::new("agy_acp_server"), &env, None)
        .expect("should find ~/.local/bin/agy fallback");
    assert_eq!(found.executable, agy);
    assert!(!found.managed);
}

/// The version of a person's own `agy` is asked once for each version of its file, remembered for
/// later lookups, and never asked of the standalone server.
#[cfg(unix)]
#[test]
fn the_version_of_an_agy_is_asked_once_and_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let env = std::collections::BTreeMap::from([(
        "PATH".to_owned(),
        dir.path().to_string_lossy().into_owned(),
    )]);
    let runs = dir.path().join("runs");
    let install = |name: &str, answer: &str| {
        let body = format!("#!/bin/sh\necho x >> '{}'\n{answer}\n", runs.display());
        executable(&dir.path().join(name), body.as_bytes());
    };
    let count = || {
        std::fs::read_to_string(&runs)
            .unwrap_or_default()
            .lines()
            .count()
    };
    let resolve =
        || resolve_antigravity_runtime(None, Path::new("agy_acp_server"), &env, None).unwrap();
    install("agy", "echo 1.6.4");
    assert_eq!(resolve().version, None, "looking it up starts nothing");
    let asks = goat2_engine_api::macos_asks::test_support::ask_about(&dir.path().join("agy"));
    assert_eq!(resolve().with_cli_version(&env).version, None);
    assert_eq!(count(), 0, "macOS would ask a person about it");
    drop(asks);
    assert_eq!(
        resolve().with_cli_version(&env).version.as_deref(),
        Some("1.6.4")
    );
    assert_eq!(resolve().version.as_deref(), Some("1.6.4"));
    resolve().with_cli_version(&env);
    assert_eq!(count(), 1);
    install("agy", "echo 'agy version v1.7.0'");
    assert_eq!(resolve().version, None, "another file, not known yet");
    assert_eq!(
        resolve().with_cli_version(&env).version.as_deref(),
        Some("1.7.0")
    );
    // One that fails is not asked again either, until its file changes.
    install("agy", "exit 3");
    for _ in 0..2 {
        assert_eq!(resolve().with_cli_version(&env).version, None);
    }
    assert_eq!(count(), 3);
    install("agy_acp_server", "echo 1.6.4");
    assert_eq!(resolve().with_cli_version(&env).version, None);
    assert_eq!(count(), 3, "the standalone server is never started for it");
}

/// Asked from a session start, on either kind of tokio runtime.
#[cfg(unix)]
#[test]
fn the_version_of_an_agy_can_be_asked_on_a_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let agy = dir.path().join("agy");
    let env = std::collections::BTreeMap::new();
    let multi = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let single = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for (runtime, version) in [(multi, "1.6.5"), (single, "1.6.6")] {
        executable(&agy, format!("#!/bin/sh\necho {version}\n").as_bytes());
        let asked = runtime.block_on(async {
            ResolvedRuntime {
                executable: agy.clone(),
                version: None,
                managed: false,
            }
            .with_cli_version(&env)
        });
        assert_eq!(asked.version.as_deref(), Some(version));
    }
}
