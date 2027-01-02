use goat2_contracts::ServerProviderEntry;
use serde_json::json;

use super::*;
use crate::cli::args::{CliCommand, DoctorCommand};
use crate::cli::output::format_outcome;
use crate::providers::cli_scan::{Cli, Copy};

fn record(pid: u32, started_at_ms: u64) -> HostJson {
    HostJson {
        pid,
        // No port of a program that runs here: one test asks it whether it is the host.
        port: 0,
        started_at_ms,
        version: "1.0.0".into(),
        token: Some("host-token-3f9a".into()),
        ..HostJson::default()
    }
}

fn state(lock: bool, record: Option<HostJson>, answering: bool, gone: bool) -> HostState {
    HostState {
        lock: Ok(lock),
        record,
        unreadable: false,
        answering,
        gone,
        now_ms: 1_000_000,
    }
}

#[test]
fn the_lock_the_record_and_the_answer_are_read_together() {
    let old = || Some(record(41, 0));
    for (host, status, says) in [
        (
            state(true, old(), true, false),
            Status::Ok,
            "is running (process 41",
        ),
        (
            state(true, old(), false, false),
            Status::Fail,
            "does not answer",
        ),
        (
            state(true, Some(record(41, 990_000)), false, false),
            Status::Warn,
            "a moment ago",
        ),
        (
            state(true, old(), false, true),
            Status::Fail,
            "not the GOAT recorded",
        ),
        (
            state(true, None, false, false),
            Status::Fail,
            "not the GOAT recorded",
        ),
        (
            state(false, None, false, false),
            Status::Ok,
            "is not running.",
        ),
        (
            state(false, old(), false, true),
            Status::Ok,
            "without cleaning up",
        ),
        (
            state(false, old(), false, false),
            Status::Warn,
            "process 41",
        ),
    ] {
        let checks = process(&host);
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].status, status, "{checks:?}");
        assert!(checks[0].summary.contains(says), "{checks:?}");
        assert_eq!(checks[0].fix.is_some(), status > Status::Ok, "{checks:?}");
    }
    let mut broken = state(false, None, false, false);
    broken.unreadable = true;
    assert_eq!(process(&broken)[0].status, Status::Fail);
}

#[test]
fn a_full_disk_and_another_version_are_said() {
    assert_eq!(space(Some(1_000)).unwrap().status, Status::Fail);
    assert_eq!(space(Some(1_000_000_000)).unwrap().status, Status::Warn);
    assert_eq!(space(Some(90_000_000_000)).unwrap().status, Status::Ok);
    assert_eq!(space(None), None);
    assert_eq!(versions("1.0.0", "1.0.0"), None);
    assert_eq!(versions("1.0.0", "2.0.0").unwrap().status, Status::Warn);
}

fn copy(path: &str, on_path: bool, version: Option<&str>) -> Copy {
    Copy {
        path: path.into(),
        on_path,
        version: version.map(str::to_owned),
        held: false,
    }
}

fn codex(copies: Vec<Copy>) -> Cli {
    Cli {
        driver: "codex",
        display_name: "Codex",
        npm_package: Some("@openai/codex"),
        copies,
    }
}

fn entry(probe: serde_json::Value) -> ServerProviderEntry {
    let mut all = json!({
        "installed": true, "version": "0.180.0", "status": "ready",
        "auth": {"status": "authenticated"}, "models": [], "checkedAt": "2026-12-24T00:00:00Z",
    });
    for (name, value) in probe.as_object().unwrap() {
        all[name] = value.clone();
    }
    serde_json::from_value(json!({
        "instanceId": "codex", "driver": "codex", "enabled": true,
        "capabilities": goat2_host_engines::engine::codex::codex_capabilities(),
        "probe": all,
    }))
    .unwrap()
}

/// The checks of one Codex, as (id, status, summary, fix).
fn codex_checks(copies: Vec<Copy>, host: Option<ServerProviderEntry>) -> Vec<Check> {
    let entries: Vec<ServerProviderEntry> = host.into_iter().collect();
    providers::checks(&[codex(copies)], Ok(&entries))
}

#[test]
fn copies_of_a_cli_are_told_apart() {
    let good = || copy("/a/codex", true, Some("0.180.0"));
    for (copies, status, says) in [
        (vec![good()], Status::Ok, "Codex 0.180.0 at /a/codex."),
        (
            vec![good(), copy("/b/codex", true, Some("0.180.0"))],
            Status::Ok,
            "Codex 0.180.0",
        ),
        (
            vec![good(), copy("/b/codex", true, Some("0.170.0"))],
            Status::Warn,
            "another copy after it, 0.170.0, at /b/codex",
        ),
        (
            vec![copy("/b/codex", true, None), good()],
            Status::Warn,
            "at /b/codex, does not start. GOAT uses 0.180.0 at /a/codex",
        ),
        (
            vec![copy("/b/codex", true, None)],
            Status::Warn,
            "does not start or say its version",
        ),
        (
            vec![copy("/c/codex", false, Some("0.180.0"))],
            Status::Warn,
            "not on this terminal's PATH",
        ),
    ] {
        let checks = codex_checks(copies, None);
        assert_eq!(checks[0].id, "providers.codex.cli");
        assert_eq!(checks[0].status, status, "{checks:?}");
        assert!(checks[0].summary.contains(says), "{checks:?}");
        assert_eq!(checks[0].fix.is_some(), status > Status::Ok, "{checks:?}");
    }
    let absent = codex_checks(Vec::new(), None);
    assert_eq!(absent.len(), 1);
    assert_eq!(absent[0].status, Status::Skipped);
    assert_eq!(absent[0].summary, "Not installed: Codex.");
}

#[test]
fn the_running_host_and_this_terminal_are_compared() {
    let here = || vec![copy("/a/codex", true, Some("0.180.0"))];
    let missing = json!({"installed": false, "version": null, "status": "error"});
    let signed_out = json!({"status": "error", "auth": {"status": "unauthenticated"}});
    for (copies, probe, status, says, fix) in [
        (here(), json!({}), Status::Ok, "", ""),
        (
            here(),
            missing.clone(),
            Status::Fail,
            "GOAT does not find Codex",
            "/a/codex",
        ),
        (
            Vec::new(),
            missing.clone(),
            Status::Fail,
            "turned on in GOAT and not installed",
            "npm install -g @openai/codex@latest",
        ),
        // The host has a PATH of its own: what it uses is no fault of this terminal's.
        (
            Vec::new(),
            json!({"binaryPath": "/host/codex"}),
            Status::Ok,
            "GOAT uses Codex at /host/codex",
            "",
        ),
        // Not checked yet: nothing says that there is one.
        (
            Vec::new(),
            json!({"version": null, "status": "warning"}),
            Status::Fail,
            "not installed",
            "npm install",
        ),
        (
            vec![copy("/b/codex", true, None)],
            json!({"binaryPath": "/host/codex"}),
            Status::Warn,
            "does not start",
            "--version",
        ),
        (
            vec![copy("/c/codex", false, Some("0.180.0"))],
            json!({}),
            Status::Ok,
            "GOAT finds it",
            "",
        ),
        // The CLI updated itself after the host's last check.
        (
            here(),
            json!({"version": "0.170.0", "binaryPath": "/a/codex"}),
            Status::Ok,
            "",
            "",
        ),
        (
            vec![copy("/c/codex", false, None)],
            missing,
            Status::Fail,
            "/c/codex does not start",
            "--version",
        ),
        (
            here(),
            signed_out,
            Status::Warn,
            "not signed in",
            "goat2 provider login codex",
        ),
        (
            here(),
            json!({"status": "error", "message": "bad config OPENAI_API_KEY=sk-proj-abcdefghijklmnopqrstuvwxyz123456"}),
            Status::Fail,
            "bad config",
            "goat2 provider check codex",
        ),
        (
            here(),
            json!({"version": "0.170.0", "binaryPath": "/old/codex"}),
            Status::Warn,
            "GOAT runs Codex 0.170.0 from /old/codex, and this terminal 0.180.0",
            "Restart GOAT",
        ),
    ] {
        let checks = codex_checks(copies, Some(entry(probe)));
        let worst = checks.iter().max_by_key(|check| check.status).unwrap();
        assert_eq!(worst.status, status, "{checks:?}");
        assert!(worst.summary.contains(says), "{checks:?}");
        assert!(
            worst.fix.as_deref().unwrap_or("").contains(fix),
            "{checks:?}"
        );
        assert!(
            !format!("{checks:?}").contains("sk-proj-abcdef"),
            "{checks:?}"
        );
    }
    let why = "GOAT is not running.".to_owned();
    let checks = providers::checks(&[codex(here())], Err(&why));
    let last = checks.last().unwrap();
    assert_eq!((last.status, &last.summary), (Status::Skipped, &why));
}

#[test]
fn json_and_text_carry_the_same_report_and_exit_code() {
    let command = CliCommand::Doctor(DoctorCommand::Check);
    let report = |status| {
        let check = Check::new(Area::Host, "host.process", status, "GOAT does not answer.");
        Report::new(
            "1.0.0".into(),
            "~/.goat2".into(),
            vec![check.fix("Quit GOAT.")],
        )
    };
    for (status, exit, said) in [(Status::Fail, 1, "error"), (Status::Warn, 0, "ok")] {
        let outcome = outcome(report(status));
        let out = format_outcome(&outcome, Some(&command), true);
        assert_eq!(out.exit_code, exit);
        let json: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(json["status"], said);
        assert_eq!(json["checks"][0]["fix"], "Quit GOAT.");
        assert_eq!(json["health"], serde_json::to_value(status).unwrap());
        let out = format_outcome(&outcome, Some(&command), false);
        assert_eq!(out.exit_code, exit);
        assert!(out.stdout.contains("Fix: Quit GOAT."), "{}", out.stdout);
    }
    let failed = format_outcome(&outcome(report(Status::Fail)), Some(&command), true);
    assert!(failed.stdout.contains("\"problems_found\""));
}

/// The checks of a data folder leave every file in it as it was.
#[tokio::test]
async fn a_stopped_goats_data_folder_is_checked_without_changing_it() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = Store::open(dir.path(), Default::default()).unwrap();
        store.close().unwrap();
    }
    let stale = serde_json::to_vec(&record(u32::MAX - 7, 0)).unwrap();
    std::fs::write(dir.path().join("host.json"), stale).unwrap();
    let files = || {
        let mut files: Vec<(String, u64)> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| {
                (
                    e.file_name().to_string_lossy().into_owned(),
                    e.metadata().unwrap().len(),
                )
            })
            .collect();
        files.sort();
        files
    };
    let before = files();
    let host = HostState::read(dir.path());
    let checks = host_checks(dir.path(), &host);
    let read_through = |path: &Path| {
        goat2_thread_store::sqlite_space::quick_check_at_rest(path).map_err(|e| e.to_string())
    };
    let databases = data_dir::database_checks(dir.path(), true, &read_through);
    assert_eq!(databases[0].status, Status::Ok, "{databases:?}");
    assert!(
        databases[0].summary.contains("1 read through"),
        "{databases:?}"
    );
    assert!(!format!("{checks:?}").contains("host-token-3f9a"));
    assert_eq!(files(), before);
}

#[test]
fn doctor_version_mismatch_names_bundled_path_and_fix_command() {
    let mismatch = versions("2.0.0", "1.0.0").expect("mismatch produces warning");
    assert_eq!(mismatch.status, Status::Warn);
    let fix = mismatch.fix.as_deref().unwrap_or("");
    assert!(
        fix.contains("ln -sfn") || fix.contains("Copy-Item"),
        "expected actionable fix command for stale CLI, got fix={fix:?}"
    );

    let invoked = Path::new("/tmp/stale-bin/goat2");
    let bundled = Path::new("/Applications/GOAT 2.app/Contents/Resources/bin/goat2");
    let check = versions_with_paths("0.2.0", "0.1.0", Some(invoked), Some(bundled))
        .expect("CLI != host version must warn");
    assert_eq!(check.id, "host.version");
    assert_eq!(check.status, Status::Warn);
    assert!(check.summary.contains("0.1.0"), "{check:?}");
    assert!(check.summary.contains("0.2.0"), "{check:?}");
    assert!(check.summary.contains("/tmp/stale-bin/goat2"), "{check:?}");
    assert!(
        check
            .summary
            .contains("/Applications/GOAT 2.app/Contents/Resources/bin/goat2"),
        "{check:?}"
    );
    let fix = check.fix.as_deref().unwrap_or("");
    if cfg!(windows) {
        assert!(fix.contains("Copy-Item -Force"), "{fix}");
    } else {
        assert!(
            fix.contains(
                "ln -sfn '/Applications/GOAT 2.app/Contents/Resources/bin/goat2' /tmp/stale-bin/goat2"
            ),
            "{fix}"
        );
    }

    // Matching versions produce a clean pass (no host.version warning).
    assert_eq!(
        versions_with_paths("0.2.0", "0.2.0", Some(invoked), Some(bundled)),
        None
    );
    // Empty host version produces no spurious warning.
    assert_eq!(
        versions_with_paths("", "0.2.0", Some(invoked), Some(bundled)),
        None
    );
}

#[test]
fn discover_bundled_cli_prefers_host_sibling_then_server_dir_and_skips_invoked_copy() {
    let dir = tempfile::tempdir().unwrap();
    let bin_name = cli_bin_filename();

    let stale_dir = dir.path().join("stale-bin");
    let app_bin_dir = dir.path().join("app/Contents/Resources/bin");
    let server_ver_dir = dir
        .path()
        .join("home/.local/share/goat2-host/versions/0.2.0");
    std::fs::create_dir_all(&stale_dir).unwrap();
    std::fs::create_dir_all(&app_bin_dir).unwrap();
    std::fs::create_dir_all(&server_ver_dir).unwrap();

    let stale_cli = stale_dir.join(bin_name);
    let host_exe = app_bin_dir.join(if cfg!(windows) {
        "goat2-host.exe"
    } else {
        "goat2-host"
    });
    let sibling_cli = app_bin_dir.join(bin_name);
    let server_cli = server_ver_dir.join(bin_name);
    std::fs::write(&stale_cli, b"stale").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stale_cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(&host_exe, b"host").unwrap();
    std::fs::write(&sibling_cli, b"bundled").unwrap();
    std::fs::write(&server_cli, b"server").unwrap();

    // 1. Sibling of running goat2-host wins first.
    let found = discover_bundled_cli(
        "0.2.0",
        Some(&host_exe),
        Some(&dir.path().join("home")),
        None,
        Some(&stale_cli),
    );
    assert_eq!(found.as_deref(), Some(sibling_cli.as_path()));

    // 2. When host_exe is unavailable, falls back to server install versions/<ver>/goat2 on Unix.
    #[cfg(not(windows))]
    {
        let found_server = discover_bundled_cli(
            "0.2.0",
            None,
            Some(&dir.path().join("home")),
            None,
            Some(&stale_cli),
        );
        assert_eq!(found_server.as_deref(), Some(server_cli.as_path()));
    }

    // 3. Never suggests the stale invoked binary itself as the bundled replacement.
    let self_only = discover_bundled_cli(
        "0.2.0",
        Some(&stale_dir.join("goat2-host")),
        None,
        None,
        Some(&stale_cli),
    );
    assert_eq!(self_only, None);

    // 4. invoked_cli_path_from resolves bare command name on PATH.
    let resolved = invoked_cli_path_from(
        Some(std::ffi::OsStr::new(bin_name)),
        Some(stale_dir.as_os_str()),
        None,
    );
    assert_eq!(resolved.as_deref(), Some(stale_cli.as_path()));
}

#[test]
fn doctor_report_surfaces_hook_validation_checks_for_json_and_toml() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let work = dir.path().join("work");
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    std::fs::create_dir_all(work.join(".claude")).unwrap();

    let non_exec = work.join("hook-script.sh");
    std::fs::write(&non_exec, "#!/bin/sh\necho ok\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    std::fs::write(
        work.join(".claude/settings.json"),
        json!({
            "hooks": {
                "SessinStart": [{
                    "matcher": "(unclosed",
                    "hooks": [
                        { "type": "command", "command": non_exec.display().to_string(), "timeout": -1 }
                    ]
                }]
            }
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        home.join(".codex/config.toml"),
        "[[hooks.PostTolUse]]\nmatcher = \"[bad\"\nhooks = [{ type = \"command\", command = \"/no/such/codex-hook\", timeout = 9999 }]\n",
    )
    .unwrap();

    let places = hook_validation::StartupHookPlaces::with_dirs(
        home,
        Some(work),
        Vec::new(),
        Some(std::ffi::OsString::new()),
    );
    let checks =
        hook_validation::doctor_hook_checks(&places, Some(&goat2_host_skills::parse_toml_to_json));
    let report = Report::new("1.0.0".into(), "~/.goat2".into(), checks);
    let command = CliCommand::Doctor(DoctorCommand::Check);
    let json_out = format_outcome(&outcome(report.clone()), Some(&command), true);
    let human_out = format_outcome(&outcome(report), Some(&command), false);

    assert_eq!(
        json_out.exit_code, 0,
        "hook warnings should not exit non-zero"
    );
    let parsed: serde_json::Value = serde_json::from_str(&json_out.stdout).unwrap();
    assert_eq!(parsed["health"], "warn");
    let ids: Vec<&str> = parsed["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    for expected in [
        "hooks.claude.unknownEvent",
        "hooks.claude.invalidMatcher",
        "hooks.claude.invalidTimeout",
        "hooks.codex.unknownEvent",
        "hooks.codex.invalidMatcher",
        "hooks.codex.missingBinary",
        "hooks.codex.invalidTimeout",
    ] {
        assert!(ids.contains(&expected), "{expected}: {ids:?}");
    }
    #[cfg(unix)]
    assert!(ids.contains(&"hooks.claude.nonExecutableBinary"), "{ids:?}");
    assert!(human_out.stdout.contains("Hooks"), "{}", human_out.stdout);
    assert!(
        human_out.stdout.contains("SessionStart"),
        "{}",
        human_out.stdout
    );
}
