#[cfg(unix)]
use std::path::PathBuf;
#[cfg(unix)]
use std::sync::Arc;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use goat2_contracts::ProviderInstallPhase;
#[cfg(unix)]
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
                assert!(text.contains("[ -w \"$prefix/$dir\" ]"), "{text}");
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
            "antigravity",
            "grok",
            "pi",
            "omo",
            "muse",
            "fx",
        ] {
            assert!(recipe_for(driver).is_some(), "{driver}");
        }
    }
    // Registry agents install through the registry; an unknown driver has nothing to install.
    for driver in ["acpRegistry", "nope"] {
        assert!(recipe_for(driver).is_none(), "{driver}");
    }
}

/// Antigravity, OmO, Muse Code and fx install with the script each vendor's own install page gives
/// (antigravity.google/docs/cli/getting-started, omo.dev/docs/install, dev.meta.ai/docs/muse-code,
/// fx.sh/docs/getting-started/installation), each putting its CLI in `~/.local/bin`.
#[cfg(unix)]
#[test]
fn antigravity_omo_muse_and_fx_use_their_vendors_installers() {
    for (driver, url, binary) in [
        (
            "antigravity",
            "https://antigravity.google/cli/install.sh",
            "agy",
        ),
        ("omo", "https://get.omo.dev/install.sh", "omo"),
        ("muse", "https://dev.meta.ai/install.sh", "muse"),
        ("fx", "https://fx.sh/setup.sh", "fx"),
    ] {
        let recipe = recipe_for(driver).expect(driver);
        assert_eq!(recipe.method, Method::VendorScript { url }, "{driver}");
        assert_eq!(recipe.binary, binary, "{driver}");
        assert_eq!(recipe.vendor_bin_dir, None, "{driver}");
    }
}

/// Google's installer stops at once (exit 0) when `~/.local/bin/agy` exists, and the CLI updates
/// itself: a reinstall or update of an installed Antigravity is refused with why, never reported as
/// done. OmO updates with its own command, which the refusal names. Every other recipe reinstalls (Muse Code's refreshes its launcher, fx's replaces fx).
#[test]
fn a_self_updating_cli_is_never_reinstalled_over_itself() {
    let agy = recipe_for("antigravity");
    if cfg!(unix) {
        let agy = agy.expect("antigravity recipe");
        let why = reinstall_refusal(agy, true).expect("refused while installed");
        assert!(why.contains("updates itself"), "{why}");
        assert_eq!(reinstall_refusal(agy, false), None);
    }
    if cfg!(unix) {
        let omo = recipe_for("omo").expect("omo recipe");
        let why = reinstall_refusal(omo, true).expect("refused while installed");
        assert!(why.contains("omo update"), "{why}");
        assert_eq!(reinstall_refusal(omo, false), None);
    }
    for recipe in (RECIPES.iter()).filter(|r| !["antigravity", "omo"].contains(&r.driver)) {
        assert_eq!(reinstall_refusal(recipe, true), None, "{}", recipe.driver);
    }
}

/// A CLI installed with npm, Volta, pnpm or Bun outside the PATH an app started outside a terminal
/// gets is still found once the install ends.
#[cfg(unix)]
#[test]
fn the_installed_binary_is_found_in_node_manager_folders() {
    let home = tempfile::tempdir().unwrap();
    let dirs = search_dirs(None, Some(home.path()));
    for dir in [
        ".npm-global/bin",
        ".volta/bin",
        ".local/share/pnpm",
        ".bun/bin",
    ] {
        assert!(dirs.contains(&home.path().join(dir)), "{dir}: {dirs:?}");
    }
    // This machine's own folders (Homebrew's, BUN_INSTALL's) may hold a real one.
    let dirs: Vec<PathBuf> = dirs
        .into_iter()
        .filter(|dir| dir.starts_with(home.path()))
        .collect();
    let recipe = recipe_for("antigravity").expect("antigravity recipe");
    let volta = home.path().join(".volta/bin");
    std::fs::create_dir_all(&volta).unwrap();
    let program = volta.join("agy");
    std::fs::write(&program, "#!/bin/sh\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(find_installed(recipe, &dirs), Some(program));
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
    // Windows starts only a launcher with an extension, and OpenCode is an npm package there.
    let (folder, launcher) = if cfg!(windows) {
        (".local/bin", "opencode.cmd")
    } else {
        (".opencode/bin", "opencode")
    };
    let bin = home.path().join(folder);
    std::fs::create_dir_all(&bin).unwrap();
    let recipe = recipe_for("opencode").expect("opencode recipe");
    let mut dirs = search_dirs(
        Some(std::ffi::OsStr::new("/nonexistent-goat2")),
        Some(home.path()),
    );
    // This machine's own folders (Homebrew's, BUN_INSTALL's) may hold a real OpenCode.
    dirs.retain(|dir| dir.starts_with(home.path()));
    assert!(find_installed(recipe, &dirs).is_none());
    let program = bin.join(launcher);
    std::fs::write(&program, "#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(find_installed(recipe, &dirs), Some(program));
}

/// A recipe whose binary is `sh`, which every test machine has on PATH.
#[cfg(unix)]
static SH_RECIPE: Recipe = Recipe {
    driver: "codex",
    display_name: "Test CLI",
    binary: "sh",
    aliases: &[],
    method: Method::VendorScript {
        url: "https://example.invalid/install",
    },
    vendor_bin_dir: None,
    self_updating: false,
};

#[cfg(unix)]
async fn next_phase(
    rx: &mut mpsc::UnboundedReceiver<goat2_contracts::ProviderInstallState>,
) -> goat2_contracts::ProviderInstallState {
    tokio::time::timeout(Duration::from_secs(20), rx.recv())
        .await
        .expect("install update in time")
        .expect("install update")
}

#[cfg(unix)]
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
            None,
            tx,
            timeout,
        )
        .expect("installer starts");
    (first, rx)
}

#[cfg(unix)]
#[tokio::test]
async fn a_finished_installer_is_checked_and_succeeds() {
    let installs = Arc::new(RecipeInstalls::default().with_npm_lock(None));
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
    let installs = Arc::new(RecipeInstalls::default().with_npm_lock(None));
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
    let installs = Arc::new(RecipeInstalls::default().with_npm_lock(None));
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
    // A killed grandchild stays a zombie until its new parent reaps it: that counts as gone.
    while alive(pid) {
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
    let installs = Arc::new(RecipeInstalls::default().with_npm_lock(None));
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
    let installs = Arc::new(RecipeInstalls::default().with_npm_lock(None));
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
    let installs = Arc::new(RecipeInstalls::default().with_npm_lock(None));
    let (_, mut rx) = run(&installs, &body, Duration::from_secs(60));
    let failed = next_phase(&mut rx).await;
    assert_eq!(failed.phase, ProviderInstallPhase::Failed, "{failed:?}");
    assert!(failed.message.unwrap_or_default().contains("code 22"));
    assert!(
        !ran.exists(),
        "the installer must not run after a failed download"
    );
}

/// An npm-method recipe whose binary is `sh` (found on every test machine).
#[cfg(unix)]
static NPM_RECIPE: Recipe = Recipe {
    driver: "omo",
    display_name: "Test npm CLI",
    binary: "sh",
    aliases: &[],
    method: Method::Npm {
        package: "test-npm-cli",
        extra_args: &[],
    },
    vendor_bin_dir: None,
    self_updating: false,
};

#[cfg(unix)]
fn run_recipe(
    installs: &Arc<RecipeInstalls>,
    recipe: &'static Recipe,
    body: &str,
    repair: Option<PathBuf>,
) -> (
    goat2_contracts::ProviderInstallState,
    mpsc::UnboundedReceiver<goat2_contracts::ProviderInstallState>,
) {
    let (tx, rx) = mpsc::unbounded_channel();
    let first = installs
        .start(
            recipe,
            PathBuf::from("/bin/sh"),
            vec!["-c".into(), body.into()],
            repair,
            tx,
            Duration::from_secs(60),
        )
        .expect("installer starts");
    (first, rx)
}

/// Updates until a terminal phase (bounded).
#[cfg(unix)]
async fn end(
    rx: &mut mpsc::UnboundedReceiver<goat2_contracts::ProviderInstallState>,
) -> goat2_contracts::ProviderInstallState {
    loop {
        let state = next_phase(rx).await;
        if matches!(
            state.phase,
            ProviderInstallPhase::Succeeded
                | ProviderInstallPhase::Failed
                | ProviderInstallPhase::Cancelled
        ) {
            return state;
        }
    }
}

/// A whole pid from a file a child writes (bounded, 10 s): the file exists before the shell
/// writes into it.
#[cfg(unix)]
async fn pid_in(path: &std::path::Path) -> i32 {
    let start = tokio::time::Instant::now();
    loop {
        if let Some(pid) = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| t.trim().parse().ok())
        {
            return pid;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{} never written",
            path.display()
        );
        // discipline-allow: test-fixed-sleep bounded poll for a child's proof (pid file, exit), never a fixed wait
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Whether `pid` still runs (a zombie waiting for its reaper has ended).
#[cfg(unix)]
fn alive(pid: i32) -> bool {
    #[cfg(target_os = "linux")]
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        return stat
            .rsplit(')')
            .next()
            .is_some_and(|rest| !rest.trim_start().starts_with('Z'));
    }
    // SAFETY: probes a pid with signal 0 (no signal sent).
    unsafe { libc::kill(pid, 0) == 0 }
}

/// An installer that exits 0 but leaves a process behind (an npm lifecycle script that ignores
/// TERM): the install's whole group ends with it, without ever signalling a reaped leader's group.
#[cfg(unix)]
#[tokio::test]
async fn a_normal_end_leaves_nothing_running() {
    let dir = tempfile::tempdir().unwrap();
    let left = dir.path().join("left.pid");
    let body = format!(
        "sh -c 'trap \"\" TERM; echo $$ > \"{}\"; while :; do sleep 0.2; done' </dev/null >/dev/null 2>&1 &\ni=0; while [ ! -s '{}' ] && [ $i -lt 200 ]; do sleep 0.05; i=$((i+1)); done\nexit 0",
        left.display(),
        left.display()
    );
    let installs = Arc::new(RecipeInstalls::default().with_npm_lock(None));
    let (_, mut rx) = run(&installs, &body, Duration::from_secs(60));
    let done = end(&mut rx).await;
    assert_eq!(done.phase, ProviderInstallPhase::Succeeded, "{done:?}");
    let pid = pid_in(&left).await;
    let start = tokio::time::Instant::now();
    while alive(pid) {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "the installer's leftover {pid} still runs after it succeeded"
        );
        // discipline-allow: test-fixed-sleep bounded poll for a child's proof (pid file, exit), never a fixed wait
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Two npm installs never run at once: the second waits (and says so), a waiting one can be
/// cancelled before it starts, and the next runs once the first is done.
#[cfg(unix)]
#[tokio::test]
async fn npm_installs_take_turns_and_a_waiting_one_can_be_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().display();
    let installs = Arc::new(RecipeInstalls::default().with_npm_lock(None));
    let first_body = format!(
        "echo $$ > '{d}/a.pid'\ni=0; while [ ! -e '{d}/go' ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i+1)); done\nexit 0"
    );
    let (_, mut a) = run_recipe(&installs, &NPM_RECIPE, &first_body, None);
    pid_in(&dir.path().join("a.pid")).await;

    let (b_first, mut b) = run_recipe(&installs, &NPM_RECIPE, &format!("touch '{d}/b-ran'"), None);
    let waiting = next_phase(&mut b).await;
    assert_eq!(waiting.message.as_deref(), Some(WAITING), "{waiting:?}");
    assert!(installs.cancel(b_first.operation_id.as_deref().unwrap()));
    assert_eq!(end(&mut b).await.phase, ProviderInstallPhase::Cancelled);

    let (_, mut c) = run_recipe(&installs, &NPM_RECIPE, &format!("touch '{d}/c-ran'"), None);
    assert_eq!(next_phase(&mut c).await.message.as_deref(), Some(WAITING));
    assert!(!dir.path().join("c-ran").exists(), "c waits for a");
    std::fs::write(dir.path().join("go"), "").unwrap();
    assert_eq!(end(&mut a).await.phase, ProviderInstallPhase::Succeeded);
    assert_eq!(end(&mut c).await.phase, ProviderInstallPhase::Succeeded);
    assert!(dir.path().join("c-ran").exists());
    assert!(
        !dir.path().join("b-ran").exists(),
        "a cancelled waiting install never runs"
    );

    // A vendor installer does not wait for npm.
    let (_, mut v) = run(&installs, "exit 0", Duration::from_secs(60));
    assert_eq!(end(&mut v).await.phase, ProviderInstallPhase::Succeeded);
}

/// #4769: an npm install waits for the machine's npm lock while another GOAT (here another handle
/// of the lock file) installs or updates with npm, and runs once it is released.
#[cfg(unix)]
#[tokio::test]
async fn an_npm_install_waits_for_the_machines_npm_lock() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().display();
    let lock = dir.path().join("locks/npm-global.lock");
    std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
    let other = std::fs::File::create(&lock).unwrap();
    other.lock().unwrap();
    let installs = Arc::new(RecipeInstalls::default().with_npm_lock(Some(lock.clone())));
    let (_, mut rx) = run_recipe(&installs, &NPM_RECIPE, &format!("touch '{d}/ran'"), None);
    let waiting = next_phase(&mut rx).await;
    assert_eq!(waiting.message.as_deref(), Some(WAITING), "{waiting:?}");
    assert!(!dir.path().join("ran").exists(), "it waits for the lock");
    other.unlock().unwrap();
    assert_eq!(end(&mut rx).await.phase, ProviderInstallPhase::Succeeded);
    assert!(dir.path().join("ran").exists());
}

/// A cancel that comes after the end (a late click, a Pen 2 retry) is answered with the end.
#[cfg(unix)]
#[tokio::test]
async fn a_finished_install_answers_how_it_ended() {
    let installs = Arc::new(RecipeInstalls::default().with_npm_lock(None));
    let (first, mut rx) = run(&installs, "exit 0", Duration::from_secs(60));
    let done = end(&mut rx).await;
    let op = first.operation_id.as_deref().unwrap();
    assert!(!installs.cancel(op), "nothing runs");
    assert_eq!(installs.finished(op), Some(done));
    assert_eq!(installs.finished("another-operation"), None);
}

/// Lays out an npm global install of `package` under `prefix` with `bin/<binary>` linking into it.
#[cfg(unix)]
fn npm_global_install(prefix: &std::path::Path, package: &str, binary: &str) -> PathBuf {
    let pkg = prefix.join("lib/node_modules").join(package);
    std::fs::create_dir_all(pkg.join("bin")).unwrap();
    std::fs::create_dir_all(prefix.join("bin")).unwrap();
    std::fs::write(pkg.join("package.json"), "{}").unwrap();
    std::fs::write(pkg.join("bin/cli.js"), "").unwrap();
    let link = prefix.join("bin").join(binary);
    std::os::unix::fs::symlink(pkg.join("bin/cli.js"), &link).unwrap();
    link
}

#[cfg(unix)]
#[test]
fn a_repair_targets_only_a_proven_npm_global_install() {
    let dir = tempfile::tempdir().unwrap();
    let codex = recipe_for("codex").unwrap();
    let prefix = dir.path().join("nvm/v22");
    let found = npm_global_install(&prefix, "@openai/codex", "codex");
    let real = std::fs::canonicalize(&prefix).unwrap();
    let found = found.to_str().unwrap();
    assert_eq!(repair_prefix(codex, Some(found)), Some(real));
    // Another package's tree, a vendor installer, a relative or missing path, a native binary, a
    // project's node_modules: no repair prefix (the usual install runs).
    assert_eq!(repair_prefix(recipe_for("omo").unwrap(), Some(found)), None);
    assert_eq!(
        repair_prefix(recipe_for("claudeAgent").unwrap(), Some(found)),
        None
    );
    assert_eq!(repair_prefix(codex, Some("codex")), None);
    assert_eq!(repair_prefix(codex, None), None);
    let native = dir.path().join("codex-native");
    std::fs::write(&native, "").unwrap();
    assert_eq!(repair_prefix(codex, native.to_str()), None);
    let project = dir.path().join("app/node_modules/@openai/codex");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("package.json"), "{}").unwrap();
    std::fs::write(project.join("codex"), "").unwrap();
    assert_eq!(repair_prefix(codex, project.join("codex").to_str()), None);
    // The manifest gone: no proof.
    std::fs::remove_file(prefix.join("lib/node_modules/@openai/codex/package.json")).unwrap();
    assert_eq!(repair_prefix(codex, Some(found)), None);
}

/// An OmO that npm installed before the vendor's installer was used is still found in its prefix, so a copy
/// GOAT installed that way can still be removed.
#[cfg(unix)]
#[test]
fn an_omo_that_npm_installed_is_still_recognized_and_removable() {
    let dir = tempfile::tempdir().unwrap();
    let omo = recipe_for("omo").unwrap();
    let prefix = dir.path().join("npm");
    let found = npm_global_install(&prefix, "omo-ai", "omo");
    assert_eq!(
        repair_prefix(omo, found.to_str()),
        Some(std::fs::canonicalize(&prefix).unwrap())
    );
    let native = dir.path().join(".local/bin/omo");
    std::fs::create_dir_all(native.parent().unwrap()).unwrap();
    std::fs::write(&native, "").unwrap();
    assert_eq!(repair_prefix(omo, native.to_str()), None);
    let remove = remove_script(omo).expect("npm removes it");
    assert!(
        remove.contains("npm uninstall -g") && remove.contains("omo-ai"),
        "{remove}"
    );
}

/// The repair prefix reaches npm as one argument (spaces and quotes stay literal); without one
/// the recipe's usual prefix choice runs.
#[cfg(unix)]
#[tokio::test]
async fn npm_repairs_into_the_given_prefix_and_installs_as_before_without_one() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let calls = dir.path().join("calls");
    let npm = bin.join("npm");
    std::fs::write(
        &npm,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '[%s]' \"$a\"; done >> '{}'\necho >> '{}'\n",
            calls.display(),
            calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o755)).unwrap();
    let recipe = recipe_for("codex").unwrap();
    let body =
        format!("PATH='{}':DOLLARPATH\n{}", bin.display(), script(recipe)).replace("DOLLAR", "$");
    let installs = Arc::new(RecipeInstalls::default().with_npm_lock(None));
    let odd = dir.path().join("it's a prefix; $(x)");
    let (_, mut rx) = run_recipe(&installs, recipe, &body, Some(odd.clone()));
    end(&mut rx).await;
    let (_, mut rx) = run_recipe(&installs, recipe, &body, None);
    end(&mut rx).await;
    let log = std::fs::read_to_string(&calls).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(
        lines[0],
        format!(
            "[install][-g][--prefix][{}][--include=optional][--allow-scripts=@openai/codex][@openai/codex@latest]",
            odd.display()
        )
    );
    assert_eq!(
        lines[1], "[prefix][-g]",
        "no repair prefix: npm's own prefix is asked for"
    );
    assert!(lines[2].starts_with("[install][-g]"), "{log}");
}

#[test]
fn pi_installs_the_maintained_package() {
    // `@mariozechner/pi-coding-agent` is deprecated on npm in favour of this one.
    let pi = RECIPES.iter().find(|r| r.driver == "pi").unwrap();
    assert_eq!(
        pi.method,
        Method::Npm {
            package: "@earendil-works/pi-coding-agent",
            extra_args: &[],
        }
    );
}

/// A leader something else already reaped (`ECHILD`) counts as exited and disarms the group:
/// its id is never signalled again.
#[cfg(unix)]
#[test]
fn a_leader_reaped_elsewhere_disarms_its_group() {
    let mut child = std::process::Command::new("/bin/sh")
        .args(["-c", "exit 0"])
        .spawn()
        .unwrap();
    let pid = child.id();
    child.wait().unwrap();
    let mut group = group::Group::new(pid);
    assert!(group.leader_exited());
    assert!(group.is_disarmed());
    assert!(group::Group::new(1).is_disarmed());
    assert!(group::Group::new(0).is_disarmed());
}

/// `provider_install_remove` runs `npm uninstall -g` in the recorded prefix (one argument, spaces and
/// quotes literal) and says why when npm fails or is gone.
#[cfg(unix)]
#[tokio::test]
async fn npm_removes_from_the_given_prefix_and_explains_a_failure() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let calls = dir.path().join("calls");
    let npm = bin.join("npm");
    let fake_npm = |exit: i32, stderr: &str| {
        std::fs::write(
            &npm,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do printf '[%s]' \"$a\"; done >> '{}'\necho >> '{}'\necho '{stderr}' >&2\nexit {exit}\n",
                calls.display(),
                calls.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let recipe = recipe_for("codex").unwrap();
    let body = |path: &str| format!("PATH='{path}'\n{}", remove_script(recipe).unwrap());
    let installs = RecipeInstalls::default().with_npm_lock(None);
    let odd = dir.path().join("it's a prefix; $(x)");
    let remove = |path: String| {
        let args = vec!["-c".to_owned(), body(&path)];
        let installs = &installs;
        let odd = odd.clone();
        async move {
            installs
                .remove_npm(
                    recipe,
                    std::path::Path::new("/bin/sh"),
                    &args,
                    &odd,
                    Duration::from_secs(60),
                )
                .await
        }
    };
    let path = format!("{}:/usr/bin:/bin", bin.display());
    fake_npm(0, "");
    remove(path.clone()).await.expect("removed");
    let log = std::fs::read_to_string(&calls).unwrap();
    assert_eq!(
        log.lines().next().unwrap(),
        format!(
            "[uninstall][-g][--prefix][{}][@openai/codex]",
            odd.display()
        )
    );
    let token = "npm_0123456789abcdefghijklmnopqrstuvwxyz";
    fake_npm(243, &format!("npm ERR! code EACCES {token}"));
    let refused = remove(path).await.unwrap_err();
    assert!(refused.contains("permissions"), "{refused}");
    assert!(refused.contains("npm ERR! code EACCES"), "{refused}");
    assert!(!refused.contains(token), "{refused}");
    let gone = remove("/nonexistent".into()).await.unwrap_err();
    assert!(gone.contains("npm is not on this machine's PATH"), "{gone}");
    // Vendor-script installs have no uninstaller to run.
    assert!(remove_script(recipe_for("claudeAgent").unwrap()).is_none());
}

/// A removal past its deadline is stopped and says so (its outcome does not depend on how far npm got).
#[cfg(unix)]
#[tokio::test]
async fn a_removal_past_its_deadline_is_stopped_and_fails() {
    let installs = RecipeInstalls::default().with_npm_lock(None);
    let started = std::time::Instant::now();
    let message = installs
        .remove_npm(
            recipe_for("codex").unwrap(),
            std::path::Path::new("/bin/sh"),
            &["-c".to_owned(), "sleep 60".to_owned()],
            std::path::Path::new("/tmp"),
            Duration::from_millis(300),
        )
        .await
        .unwrap_err();
    assert!(message.contains("did not finish"), "{message}");
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[cfg(unix)]
#[test]
fn cli_path_rejects_collisions_and_failed_banners_for_both_cursor_aliases() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let recipe = recipe_for("cursor").unwrap();
    for name in ["agent", "cursor-agent"] {
        let mut dirs = Vec::new();
        for (i, script) in [
            "echo 'Grok 2.0.21'",
            "echo 'Cursor Agent 1.0'; exit 1",
            "echo 'Other 2.0'",
            "echo 2026.12.04-abc1234",
        ]
        .iter()
        .enumerate()
        {
            let dir = temp.path().join(format!("{name}-{i}"));
            std::fs::create_dir(&dir).unwrap();
            let file = dir.join(name);
            std::fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            dirs.push(dir);
        }
        assert_eq!(find_installed(recipe, &dirs), Some(dirs[3].join(name)));
    }
}

#[cfg(unix)]
#[test]
fn cli_path_discovery_skips_broken_shadows_without_claiming_a_fresh_install() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let dirs = ["bad", "linked", "good"].map(|name| root.path().join(name));
    for dir in &dirs {
        std::fs::create_dir(dir).unwrap();
    }
    let recipe = recipe_for("pi").unwrap();
    for (dir, script) in [
        (&dirs[0], "echo 'Node.js v26.0.0' >&2\nexit 1"),
        (&dirs[2], "echo 1.0.0 >&2"),
    ] {
        let file = dir.join("pi");
        std::fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::os::unix::fs::symlink(dirs[0].join("pi"), dirs[1].join("pi")).unwrap();
    assert_eq!(
        installed_files(recipe, &dirs).next(),
        Some(dirs[0].join("pi"))
    );
    assert_eq!(find_installed(recipe, &dirs), Some(dirs[2].join("pi")));
}

#[cfg(unix)]
#[path = "install_resilience_tests.rs"]
mod resilience;

/// The repair starts whatever is there, which can be a program of an agent.
#[test]
fn a_failed_npm_install_is_not_repaired_while_the_vault_fence_is_on() {
    use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};
    let npm = (RECIPES.iter())
        .find(|recipe| matches!(recipe.method, Method::Npm { .. }))
        .unwrap();
    let repairs = "clear_leftovers \"$into\"";
    {
        let _none = fence_for_this_thread(None);
        assert!(script(npm).contains(repairs));
    }
    let _on = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    let text = script(npm);
    assert!(!text.contains(repairs) && text.contains("turn the Vault fence off"));
    let removal = remove_script(npm).unwrap();
    assert!(
        removal.contains("trap '/bin/rm -rf \"$goat_work\"' EXIT"),
        "{removal}"
    );
}
