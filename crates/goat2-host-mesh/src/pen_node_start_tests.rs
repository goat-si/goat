//! The whole start in processes of their own (the selection is one per process): an empty or explicit settings file, the
//! executables on PATH, and what host_status, diagnostics and every consumer's lookup then say.

use super::*;
use goat2_contracts::{PenImplBlocked, PenImplChoice, PenImplSource};
use goat2_mesh::pen::PEN_IMPL_ENV;

const CHILD: &str = "PEN_START_CHILD";

fn run_child(name: &str, binaries: &[&str], settings: Option<&str>, forced: Option<&str>) {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    for b in binaries {
        use std::os::unix::fs::PermissionsExt as _;
        let p = bin.join(b);
        std::fs::write(&p, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    if let Some(settings) = settings {
        std::fs::write(
            data.join("settings.json"),
            format!("{{\"version\":1,\"settings\":{settings}}}"),
        )
        .unwrap();
    }
    let mut c = std::process::Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", name, "--ignored", "--nocapture"])
        .env_clear()
        .env("PATH", &bin)
        .env("HOME", dir.path())
        .env(CHILD, &data);
    // empty counts as unset; without it the testkit would pick Go for a process that links it
    c.env(PEN_IMPL_ENV, forced.unwrap_or(""));
    let out = c.output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("1 passed"),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn child_name(name: &str) -> String {
    format!("{}::{name}", module_path!().split_once("::").unwrap().1)
}

fn started() -> (ImplStart, HostDiagnostics) {
    let data = PathBuf::from(std::env::var_os(CHILD).expect("run by its parent test"));
    init_from_settings(&data);
    let d = HostDiagnostics::open(data, "env".into()).unwrap();
    (impl_start(PenChannel::Release, Some(&d)), d)
}

async fn problem(d: &HostDiagnostics) -> Option<String> {
    d.collect_snapshot(Default::default(), None, None, None, None)
        .await
        .pen_impl
        .and_then(|r| r.problem)
}

/// (a) and (c): no penImpl, and the "rust" of someone who opted in early, both run Rust and may fall back.
#[test]
fn an_omitted_and_an_explicit_rust_setting_run_rust() {
    for settings in [None, Some("{}"), Some("{\"penImpl\":\"rust\"}")] {
        run_child(
            &child_name("child_runs_rust"),
            &["goat2-pen", "goat2-pen-rust"],
            settings,
            None,
        );
    }
}

#[tokio::test]
#[ignore = "run by an_omitted_and_an_explicit_rust_setting_run_rust"]
async fn child_runs_rust() {
    let (start, d) = started();
    assert!(!start.pen_off);
    assert!(start.fallback.expect("may fall back").go_found);
    let status = impl_status();
    assert_eq!(
        (status.active, status.source, status.fallback_reason),
        (PenImplChoice::Rust, PenImplSource::Default, None)
    );
    assert!(
        crate::pen_links::pen_binary(PenChannel::Release)
            .unwrap()
            .ends_with("goat2-pen-rust")
    );
    assert_eq!(problem(&d).await, None);
}

/// (b): the opt-out runs Go although Rust is there.
#[test]
fn an_explicit_go_setting_runs_go() {
    run_child(
        &child_name("child_runs_go"),
        &["goat2-pen", "goat2-pen-rust"],
        Some("{\"penImpl\":\"go\"}"),
        None,
    );
}

#[tokio::test]
#[ignore = "run by an_explicit_go_setting_runs_go"]
async fn child_runs_go() {
    let (start, d) = started();
    assert!(!start.pen_off && start.fallback.is_none());
    let status = impl_status();
    assert_eq!(
        (status.active, status.source, status.fallback_reason),
        (PenImplChoice::Go, PenImplSource::Setting, None)
    );
    assert!(
        crate::pen_links::pen_binary(PenChannel::Release)
            .unwrap()
            .ends_with("goat2-pen")
    );
    assert_eq!(problem(&d).await, None);
}

/// (d): without goat2-pen-rust the default runs Go at once, and status and diagnostics say why.
#[test]
fn a_default_without_goat2_pen_rust_falls_back_to_go() {
    run_child(&child_name("child_falls_back"), &["goat2-pen"], None, None);
}

#[tokio::test]
#[ignore = "run by a_default_without_goat2_pen_rust_falls_back_to_go"]
async fn child_falls_back() {
    let (start, d) = started();
    assert!(!start.pen_off, "Pen stays on");
    assert!(start.fallback.is_none(), "one move per process");
    let status = impl_status();
    assert_eq!(status.active, PenImplChoice::Go);
    assert_eq!(status.source, PenImplSource::Default);
    assert_eq!(
        status.fallback_reason,
        Some(PenImplFallbackReason::BinaryMissing)
    );
    assert!(status.fallback_detail.unwrap().contains("goat2-pen-rust"));
    assert!(!goat2_mesh::pen::impl_selection().is_rust());
    assert!(
        crate::pen_links::pen_binary(PenChannel::Release)
            .unwrap()
            .ends_with("goat2-pen")
    );
    let why = problem(&d).await.unwrap();
    assert!(why.contains("fell back to Go goat2-pen"), "{why}");
    // a healthy Go reports no problem of its own: the reason stays, and another problem joins it
    let report = start.report.unwrap();
    (report.0)(None);
    assert_eq!(problem(&d).await.as_deref(), Some(why.as_str()));
    (report.0)(Some("something else".into()));
    assert_eq!(problem(&d).await.unwrap(), format!("{why}; something else"));
    // the host log carries it too
    let log = d.host_log().recent(50, None, None);
    assert!(
        log.iter()
            .any(|e| e.category == "pen_impl" && e.message.contains("fell back to Go")),
        "{log:?}"
    );
}

/// (f): forced by GOAT_PEN_IMPL=rust, a missing executable keeps Pen off: no Go instead.
#[test]
fn a_forced_rust_without_its_executable_fails_closed() {
    run_child(
        &child_name("child_fails_closed"),
        &["goat2-pen"],
        None,
        Some("rust"),
    );
}

#[tokio::test]
#[ignore = "run by a_forced_rust_without_its_executable_fails_closed"]
async fn child_fails_closed() {
    let (start, _d) = started();
    assert!(start.pen_off && start.fallback.is_none());
    assert!(!goat2_mesh::pen::fall_back_to_go(ImplFallback::new(
        PenImplFallbackReason::StartFailed,
        "refused"
    )));
    let status = impl_status();
    assert_eq!(
        (status.active, status.source, status.fallback_reason),
        (PenImplChoice::Rust, PenImplSource::Env, None)
    );
    assert_eq!(status.blocked, Some(PenImplBlocked::BinaryMissing));
    assert_eq!(crate::pen_links::pen_binary(PenChannel::Release), None);
}
