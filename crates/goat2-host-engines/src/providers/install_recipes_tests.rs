use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::ProviderInstallPhase;
use tokio::sync::mpsc;

use super::*;

#[test]
fn every_recipe_runs_as_this_user_with_an_official_source() {
    for recipe in RECIPES {
        let text = script(recipe);
        assert!(!text.contains("sudo"), "{}: {text}", recipe.driver);
        match &recipe.method {
            Method::Npm { package, .. } => {
                assert!(text.contains(&format!("'{package}@latest'")), "{text}");
                assert!(text.contains("missing npm"), "{text}");
                // npm's own prefix only when this user can write it, else ~/.local.
                assert!(text.contains("[ -w \"$prefix\" ]"), "{text}");
                assert!(text.contains("--prefix \"$HOME/.local\""), "{text}");
            }
            Method::VendorScript { url } => {
                assert!(url.starts_with("https://"), "{url}");
                assert!(text.contains("--proto '=https'"), "{text}");
                // Downloaded whole first, run only after curl succeeded: never piped.
                assert!(!text.contains("| bash"), "{text}");
                assert!(text.contains("-o \"$tmp\""), "{text}");
                assert!(text.contains("missing curl"), "{text}");
            }
        }
    }
    if cfg!(unix) {
        for driver in [
            "codex",
            "claudeAgent",
            "cursor",
            "opencode",
            "grok",
            "pi",
            "omo",
        ] {
            assert!(recipe_for(driver).is_some(), "{driver}");
        }
    }
    // No official non-interactive installer: set up by hand (the provider's own page).
    for driver in ["antigravity", "muse", "fx", "acpRegistry", "nope"] {
        assert!(recipe_for(driver).is_none(), "{driver}");
    }
}

#[test]
fn opencode_is_linked_into_the_folder_the_host_searches() {
    let recipe = recipe_for("opencode").expect("opencode recipe");
    let text = script(recipe);
    assert!(text.contains(".opencode/bin"), "{text}");
    assert!(text.contains("ln -s"), "{text}");
}

#[test]
fn failures_are_summaries_naming_what_is_missing() {
    let recipe = recipe_for("codex").expect("codex recipe");
    let missing = describe_failure(recipe, Some(90), "noise\nGOAT2_MISSING\tnpm\n");
    assert!(missing.contains("Node.js"), "{missing}");
    let net = describe_failure(
        recipe,
        Some(1),
        "npm ERR! getaddrinfo ENOTFOUND registry.npmjs.org",
    );
    assert!(net.contains("network"), "{net}");
    let perm = describe_failure(
        recipe,
        Some(243),
        "npm ERR! Error: EACCES: permission denied, mkdir '/usr/lib/x'",
    );
    assert!(
        perm.contains("permissions") && !perm.contains("/usr/lib"),
        "{perm}"
    );
    let other = describe_failure(recipe, Some(7), "secret-looking output sk-123");
    assert!(
        !other.contains("sk-123"),
        "raw output never leaves: {other}"
    );
    assert!(describe_failure(recipe, None, "").contains("10 minutes"));
}

#[test]
fn the_installed_binary_is_found_in_the_user_folders_too() {
    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join(".opencode/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let recipe = recipe_for("opencode").expect("opencode recipe");
    let dirs = search_dirs(
        Some(std::ffi::OsStr::new("/nonexistent-goat2")),
        Some(home.path()),
    );
    assert!(find_installed(recipe, &dirs).is_none());
    let program = bin.join("opencode");
    std::fs::write(&program, "#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(find_installed(recipe, &dirs), Some(program));
}

/// A recipe whose binary is `sh`, which every test machine has on PATH.
static SH_RECIPE: Recipe = Recipe {
    driver: "codex",
    display_name: "Test CLI",
    binary: "sh",
    aliases: &[],
    method: Method::VendorScript {
        url: "https://example.invalid/install",
    },
    vendor_bin_dir: None,
};

async fn next_phase(
    rx: &mut mpsc::UnboundedReceiver<goat2_contracts::ProviderInstallState>,
) -> goat2_contracts::ProviderInstallState {
    tokio::time::timeout(Duration::from_secs(20), rx.recv())
        .await
        .expect("install update in time")
        .expect("install update")
}

fn run(
    installs: &Arc<RecipeInstalls>,
    body: &str,
    timeout: Duration,
) -> (
    goat2_contracts::ProviderInstallState,
    mpsc::UnboundedReceiver<goat2_contracts::ProviderInstallState>,
) {
    let (tx, rx) = mpsc::unbounded_channel();
    let first = installs
        .start(
            &SH_RECIPE,
            PathBuf::from("/bin/sh"),
            vec!["-c".into(), body.into()],
            tx,
            timeout,
        )
        .expect("installer starts");
    (first, rx)
}

#[cfg(unix)]
#[tokio::test]
async fn a_finished_installer_is_checked_and_succeeds() {
    let installs = Arc::new(RecipeInstalls::default());
    let (first, mut rx) = run(
        &installs,
        "echo installing; exit 0",
        Duration::from_secs(60),
    );
    assert_eq!(first.phase, ProviderInstallPhase::Downloading);
    assert!(first.operation_id.is_some());
    assert_eq!(
        next_phase(&mut rx).await.phase,
        ProviderInstallPhase::Verifying
    );
    let done = next_phase(&mut rx).await;
    assert_eq!(done.phase, ProviderInstallPhase::Succeeded, "{done:?}");
    assert_eq!(done.operation_id, first.operation_id);
}

#[cfg(unix)]
#[tokio::test]
async fn a_missing_prerequisite_fails_with_its_name_and_no_raw_output() {
    let installs = Arc::new(RecipeInstalls::default());
    let (_, mut rx) = run(
        &installs,
        "echo private-output-7c2; printf 'GOAT2_MISSING\\tcurl\\n'; exit 90",
        Duration::from_secs(60),
    );
    let failed = next_phase(&mut rx).await;
    assert_eq!(failed.phase, ProviderInstallPhase::Failed);
    let message = failed.message.unwrap_or_default();
    assert!(message.contains("curl"), "{message}");
    assert!(!message.contains("private-output-7c2"), "{message}");
}

#[cfg(unix)]
#[tokio::test]
async fn cancel_kills_the_installer_and_reports_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let ready = dir.path().join("ready");
    let child_pid = dir.path().join("child.pid");
    let work_file = dir.path().join("work");
    let installs = Arc::new(RecipeInstalls::default());
    // The installer starts a grandchild (as a vendor script does), writes into its private folder
    // (its first argument) and proves it started.
    let body = format!(
        "sleep 60 & echo $! > '{}'; echo \"$1\" > '{}'; echo partial > \"$1/installer.sh\"; echo started > '{}'; wait",
        child_pid.display(),
        work_file.display(),
        ready.display()
    );
    let (first, mut rx) = run(&installs, &body, Duration::from_secs(120));
    // Wait (bounded) for the installer to prove it started before cancelling it.
    let started = tokio::time::Instant::now();
    while !ready.exists() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "installer never started"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(installs.cancel(first.operation_id.as_deref().unwrap()));
    let cancelled = next_phase(&mut rx).await;
    assert_eq!(cancelled.phase, ProviderInstallPhase::Cancelled);
    // The whole process group is gone, grandchild included.
    let pid: i32 = std::fs::read_to_string(&child_pid)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let gone = tokio::time::Instant::now();
    // SAFETY: probes a pid with signal 0 (no signal sent).
    while unsafe { libc::kill(pid, 0) } == 0 {
        assert!(
            gone.elapsed() < Duration::from_secs(10),
            "grandchild {pid} still runs"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !installs.cancel(first.operation_id.as_deref().unwrap()),
        "no longer running"
    );
    // The private folder, with the partly downloaded script, is gone although the shell was killed.
    let work = std::fs::read_to_string(&work_file).unwrap();
    let work = std::path::Path::new(work.trim());
    assert!(work.starts_with(std::env::temp_dir()), "{}", work.display());
    assert!(!work.exists(), "{} left behind", work.display());
}

#[cfg(unix)]
#[tokio::test]
async fn an_installer_past_its_deadline_is_stopped_and_fails() {
    let installs = Arc::new(RecipeInstalls::default());
    let (_, mut rx) = run(&installs, "sleep 60", Duration::from_millis(300));
    let failed = next_phase(&mut rx).await;
    assert_eq!(failed.phase, ProviderInstallPhase::Failed);
    assert!(
        failed
            .message
            .unwrap_or_default()
            .contains("did not finish")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn an_installer_that_fills_stderr_while_stdout_stays_open_still_finishes() {
    let installs = Arc::new(RecipeInstalls::default());
    // 1 MB on stderr, far more than a pipe holds, while the shell keeps stdout open.
    let (_, mut rx) = run(
        &installs,
        "head -c 1048576 /dev/zero >&2; echo done; exit 0",
        Duration::from_secs(120),
    );
    assert_eq!(
        next_phase(&mut rx).await.phase,
        ProviderInstallPhase::Verifying
    );
    assert_eq!(
        next_phase(&mut rx).await.phase,
        ProviderInstallPhase::Succeeded
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_failed_download_never_runs_the_installer_and_fails() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let ran = dir.path().join("bash-ran");
    for (name, body) in [
        ("curl", "#!/bin/sh\nexit 22\n".to_owned()),
        ("bash", format!("#!/bin/sh\ntouch '{}'\n", ran.display())),
    ] {
        let path = bin.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let recipe = recipe_for("claudeAgent").expect("claude recipe");
    let body =
        format!("PATH='{}':DOLLARPATH\n{}", bin.display(), script(recipe)).replace("DOLLAR", "$");
    let installs = Arc::new(RecipeInstalls::default());
    let (_, mut rx) = run(&installs, &body, Duration::from_secs(60));
    let failed = next_phase(&mut rx).await;
    assert_eq!(failed.phase, ProviderInstallPhase::Failed, "{failed:?}");
    assert!(failed.message.unwrap_or_default().contains("code 22"));
    assert!(
        !ran.exists(),
        "the installer must not run after a failed download"
    );
}
