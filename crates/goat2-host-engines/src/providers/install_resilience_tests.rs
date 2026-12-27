//! Installs that fail although the same command works in a terminal: what an earlier npm left behind, a prefix
//! with folders of root's, an npm GOAT stops half way, and another GOAT installing the same CLI.

use std::path::Path;

use super::*;

fn executable(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A machine with a fake npm that keeps npm's own rule: it moves the present copy to
/// `.codex-Ab12Cd34` and fails with ENOTEMPTY (217) while something is there, and links the program last.
struct Machine {
    dir: tempfile::TempDir,
}

const LEFTOVER: &str = ".codex-Ab12Cd34";

impl Machine {
    fn new() -> Self {
        let machine = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let root = machine.dir.path().display().to_string();
        executable(
            &machine.path("bin/npm"),
            &r#"#!/bin/sh
if [ "$1" = prefix ]; then echo 'ROOT/global'; exit 0; fi
printf '%s\n' "$*" >> 'ROOT/calls'
prefix='ROOT/global'; last=
for a in "$@"; do [ "$last" = --prefix ] && prefix=$a; last=$a; done
scope=$prefix/lib/node_modules/@openai
link() { mkdir -p "$prefix/bin" && echo '#!/bin/sh' > "$prefix/bin/codex" && chmod +x "$prefix/bin/codex"; }
if [ "$1" = rebuild ]; then link; exit 0; fi
[ ! -e 'ROOT/offline' ] || { echo 'npm error code ENOTFOUND' >&2; exit 1; }
if [ -e "$scope/codex" ] && [ -e "$scope/.codex-Ab12Cd34" ]; then
  echo 'npm error code ENOTEMPTY' >&2; exit 217
fi
mkdir -p "$scope/codex" || { echo 'npm error code EACCES' >&2; exit 243; }
echo new > "$scope/codex/package.json"
link
"#
            .replace("ROOT", &root),
        );
        machine
    }

    fn path(&self, below: &str) -> PathBuf {
        self.dir.path().join(below)
    }

    fn scope(&self) -> PathBuf {
        self.path("global/lib/node_modules/@openai")
    }

    fn package(&self, name: &str, text: &str) {
        let folder = self.scope().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("package.json"), text).unwrap();
    }

    /// The program npm links once an install is complete.
    fn link(&self) -> PathBuf {
        self.path("global/bin/codex")
    }

    fn installed(&self) -> String {
        std::fs::read_to_string(self.scope().join("codex/package.json")).unwrap_or_default()
    }

    fn calls(&self) -> Vec<String> {
        let calls = std::fs::read_to_string(self.path("calls")).unwrap_or_default();
        calls.lines().map(str::to_owned).collect()
    }

    /// Runs the Codex recipe: its exit code. `stopped`: GOAT ended the last install before npm did.
    fn install(&self, repair: Option<&Path>, stopped: bool) -> Option<i32> {
        let mut cmd = self.command(repair, stopped);
        let out = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.output()).unwrap();
        out.status.code()
    }

    fn command(&self, repair: Option<&Path>, stopped: bool) -> std::process::Command {
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(script(recipe_for("codex").unwrap()))
            .arg("goat2-install")
            .arg(self.path("work"))
            .arg(repair.unwrap_or(Path::new("")))
            .arg(if stopped { "stopped" } else { "" })
            .env("HOME", self.path("home"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            );
        cmd
    }
}

#[test]
fn a_stopped_installs_leftover_is_cleared_and_the_install_tried_again() {
    for repair in [true, false] {
        let machine = Machine::new();
        machine.package("codex", "old");
        machine.package(LEFTOVER, "older");
        executable(&machine.link(), "#!/bin/sh");
        // Folders of other packages and names npm does not make stay.
        machine.package(".codex-notes", "mine");
        machine.package(".other-Ab12Cd34", "other");
        let global = machine.path("global");
        assert_eq!(machine.install(repair.then_some(&global), true), Some(0));
        assert_eq!(machine.installed().trim(), "new");
        assert!(!machine.scope().join(LEFTOVER).exists());
        assert!(machine.scope().join(".codex-notes").exists());
        assert!(machine.scope().join(".other-Ab12Cd34").exists());
        assert_eq!(machine.calls().len(), 2, "{:?}", machine.calls());
    }
}

/// A leftover this young may belong to an npm a person runs in a terminal right now.
#[test]
fn a_leftover_npm_may_still_be_using_stays() {
    let machine = Machine::new();
    machine.package("codex", "old");
    machine.package(LEFTOVER, "older");
    assert_eq!(machine.install(None, false), Some(217));
    assert!(machine.scope().join(LEFTOVER).exists());
    assert_eq!(machine.installed(), "old");
    assert_eq!(machine.calls().len(), 1);
}

/// npm was killed after it moved the old copy away: that copy is the only one that works, also when the new one
/// already has its package.json, and the link a later npm put back (seen with npm 10.9.9 killed in the download).
#[test]
fn the_only_working_copy_is_put_back_when_the_install_cannot_finish() {
    for (half, linked) in [(None, false), (Some("half"), false), (Some("half"), true)] {
        let machine = Machine::new();
        std::fs::create_dir_all(machine.scope().join("codex")).unwrap();
        if let Some(text) = half {
            machine.package("codex", text);
        }
        if linked {
            executable(&machine.link(), "#!/bin/sh\nexit 1");
        }
        machine.package(LEFTOVER, "old");
        std::fs::write(machine.path("offline"), "").unwrap();
        assert_eq!(machine.install(None, true), Some(1), "{half:?}");
        assert_eq!(machine.installed(), "old", "{half:?}");
        let link = std::fs::read_to_string(machine.link()).unwrap();
        assert!(!link.contains("exit 1"), "{half:?}: it can be started");
        assert!(!machine.scope().join(LEFTOVER).exists());
    }
}

/// npm was killed while it deleted the copy it had replaced: the new one is complete and stays.
#[test]
fn a_copy_that_works_is_never_replaced_by_a_leftover() {
    let machine = Machine::new();
    machine.package("codex", "finished");
    executable(&machine.link(), "#!/bin/sh");
    machine.package(LEFTOVER, "older");
    std::fs::write(machine.path("offline"), "").unwrap();
    assert_eq!(machine.install(None, true), Some(1));
    assert_eq!(machine.installed(), "finished");
}

/// Two leftovers: once one is back in place and starts, the other cannot take its place.
#[test]
fn one_copy_put_back_is_enough() {
    let machine = Machine::new();
    machine.package("codex", "half");
    machine.package(LEFTOVER, "old");
    machine.package(".codex-Zz99Zz99", "older");
    std::fs::write(machine.path("offline"), "").unwrap();
    assert_eq!(machine.install(None, true), Some(1));
    assert_eq!(machine.installed(), "old");
}

/// The signal that stops an install also ends the program being tried out. That says nothing about its copy.
#[test]
fn a_cancel_while_a_copy_is_tried_out_changes_nothing() {
    use std::os::unix::process::CommandExt;
    let machine = Machine::new();
    machine.package("codex", "good");
    machine.package(LEFTOVER, "half");
    let started = machine.path("started");
    executable(
        &machine.link(),
        &format!("#!/bin/sh\ntouch '{}'\nexec sleep 30", started.display()),
    );
    let mut cmd = machine.command(None, true);
    cmd.process_group(0);
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(20);
    while !started.exists() && std::time::Instant::now() < until {
        // discipline-allow: test-fixed-sleep bounded poll for the program's own proof that it started
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(started.exists());
    // SAFETY: the child is unreaped, so the group is still its own.
    unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGTERM) };
    assert_eq!(child.wait().unwrap().code(), Some(143));
    assert_eq!(machine.installed(), "good");
    assert!(machine.scope().join(LEFTOVER).exists());
    assert_eq!(machine.calls().len(), 1, "{:?}", machine.calls());
}

/// A `~/.cache` of root's: a vendor's installer worked there before GOAT had a lock for it, and npm's says why not.
#[tokio::test]
async fn a_lock_folder_that_cannot_be_made_stops_only_npm() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("cache"), "a file").unwrap();
    let lock = Some(dir.path().join("cache/locks/npm-global.lock"));
    let installs = Arc::new(RecipeInstalls::default().with_npm_lock(lock));
    let (_, mut rx) = run(&installs, "exit 0", Duration::from_secs(60));
    assert_eq!(end(&mut rx).await.phase, ProviderInstallPhase::Succeeded);
    let (_, mut rx) = run_recipe(&installs, &NPM_RECIPE, "exit 0", None);
    let failed = end(&mut rx).await;
    assert_eq!(failed.phase, ProviderInstallPhase::Failed);
    let message = failed.message.unwrap_or_default();
    assert!(message.contains("~/.cache/goat2/locks"), "{message}");
}

/// One `sudo npm install -g` leaves folders of root's in a prefix the person otherwise owns.
#[test]
fn a_prefix_with_a_folder_this_user_cannot_change_is_not_used() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: geteuid has no preconditions. Root may write everywhere, so there is nothing to test.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    for locked in ["lib/node_modules", "lib/node_modules/@openai", "bin"] {
        let machine = Machine::new();
        let folder = machine.path("global").join(locked);
        std::fs::create_dir_all(&folder).unwrap();
        let mode = |m| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(m));
        mode(0o555).unwrap();
        let code = machine.install(None, false);
        mode(0o755).unwrap();
        assert_eq!(code, Some(0), "{locked}");
        let package = "home/.local/lib/node_modules/@openai/codex/package.json";
        assert!(machine.path(package).is_file(), "{locked}");
    }
}

/// npm answers SIGTERM by putting the old copy back; only one that does not end is killed.
#[tokio::test]
async fn a_cancelled_install_may_put_the_old_copy_back_first() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().display();
    let body = format!(
        "trap 'sleep 0.3; touch \"{d}/rolled-back\"; exit 1' TERM\necho $$ > '{d}/pid'\nwhile :; do sleep 0.05; done"
    );
    let lock = dir.path().join("npm-global.lock");
    let mark = dir.path().join("npm-sh.unfinished");
    let installs = Arc::new(RecipeInstalls::default().with_npm_lock(Some(lock)));
    let (first, mut rx) = run_recipe(&installs, &NPM_RECIPE, &body, None);
    pid_in(&dir.path().join("pid")).await;
    assert!(mark.exists());
    assert!(installs.cancel(first.operation_id.as_deref().unwrap()));
    assert_eq!(end(&mut rx).await.phase, ProviderInstallPhase::Cancelled);
    assert!(dir.path().join("rolled-back").exists());
    // It left nothing, so the next install takes no other npm's copy for a leftover.
    assert!(!mark.exists());

    std::fs::remove_file(dir.path().join("pid")).unwrap();
    let body = format!("trap '' TERM\necho $$ > '{d}/pid'\nwhile :; do sleep 0.05; done");
    let (second, mut rx) = run_recipe(&installs, &NPM_RECIPE, &body, None);
    pid_in(&dir.path().join("pid")).await;
    assert!(installs.cancel(second.operation_id.as_deref().unwrap()));
    assert_eq!(end(&mut rx).await.phase, ProviderInstallPhase::Cancelled);
    assert!(mark.exists(), "it had to be killed");
}

/// Two GOATs on one machine (or its fleet updater) never run one vendor's installer at once.
#[tokio::test]
async fn a_vendor_install_waits_for_the_machines_lock_of_that_cli() {
    let dir = tempfile::tempdir().unwrap();
    let locks = dir.path().join("locks");
    std::fs::create_dir_all(&locks).unwrap();
    let held = |name: &str| {
        let file = std::fs::File::create(locks.join(name)).unwrap();
        file.lock().unwrap();
        file
    };
    // Another CLI's installer and npm do not hold this one up.
    let _others = [held("cli-other.lock"), held("npm-global.lock")];
    let npm = Some(locks.join("npm-global.lock"));
    let installs = Arc::new(RecipeInstalls::default().with_npm_lock(npm));
    let (_, mut rx) = run(&installs, "exit 0", Duration::from_secs(60));
    assert_eq!(end(&mut rx).await.phase, ProviderInstallPhase::Succeeded);

    let same = held("cli-sh.lock");
    let ran = dir.path().join("ran");
    let go = dir.path().join("go");
    let body = format!(
        "touch '{}'; while [ ! -e '{}' ]; do sleep 0.05; done",
        ran.display(),
        go.display()
    );
    let (_, mut rx) = run(&installs, &body, Duration::from_secs(60));
    let waiting = next_phase(&mut rx).await;
    assert_eq!(waiting.message.as_deref(), Some(WAITING), "{waiting:?}");
    assert!(!ran.exists());
    same.unlock().unwrap();
    // Its turn came, so it no longer says that it waits.
    let installing = next_phase(&mut rx).await;
    assert_eq!(installing.phase, ProviderInstallPhase::Downloading);
    assert_ne!(installing.message.as_deref(), Some(WAITING));
    std::fs::write(&go, "").unwrap();
    assert_eq!(end(&mut rx).await.phase, ProviderInstallPhase::Succeeded);
    assert!(ran.exists());
}

#[test]
fn a_failure_with_a_fix_says_what_the_fix_is() {
    let codex = recipe_for("codex").unwrap();
    for (code, output, expected) in [
        (
            -4082,
            "npm error code EBUSY\nnpm error syscall rename",
            "in use",
        ),
        (1, "/bin/sh: cannot create codex: Text file busy", "in use"),
        (217, "npm error code ENOTEMPTY", "in use"),
        (127, "env: node: No such file or directory", "Node.js"),
        (
            1,
            "    + CategoryInfo          : SecurityError: (:) [], ParentContainsErrorRecordException\n    + FullyQualifiedErrorId : UnauthorizedAccess\n",
            "policy",
        ),
    ] {
        let message = describe_failure(codex, Some(code), output);
        assert!(message.contains(expected), "{output}: {message}");
        assert!(!message.contains("npm error"), "{message}");
    }
    // A vendor's script that misses some program says nothing about Node.js.
    let message = describe_failure(recipe_for("opencode").unwrap(), Some(127), "tar: not found");
    assert!(!message.contains("Node.js"), "{message}");
    // Not the policy: a file the installer could not open.
    let other = "+ FullyQualifiedErrorId : UnauthorizedAccessException,Microsoft.PowerShell";
    let message = describe_failure(codex, Some(1), other);
    assert!(!message.contains("policy"), "{message}");
}
