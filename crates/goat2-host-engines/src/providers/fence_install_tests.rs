use std::time::Duration;

use goat2_contracts::ProviderInstallPhase as Phase;
use goat2_engine_api::vault_fence::{ThreadFence, fence_for_this_thread, run_as_own_device};

use super::super::fence_support_tests::{Fence, Host, in_own_home};
use super::super::install_recipes;
use super::*;

/// npm without npm. It says that it started, waits for the word of the test, and gives up on its own after a while.
const NPM: &str = r#"#!/bin/sh
case $1 in
  prefix) echo "$HOME/.local"; exit 0 ;;
  uninstall) rm "$HOME/.local/bin/codex"; exit 0 ;;
esac
echo 1 > "$HOME/started"
tries=0
until [ -s "$HOME/go" ]; do
  tries=$((tries + 1))
  [ $tries -lt 600 ] || exit 3
  sleep 0.05
done
version=$(cat "$HOME/go")
rm "$HOME/go" "$HOME/started"
[ "$version" != fail ] || exit 1
package="$HOME/.local/lib/node_modules/@openai/codex"
mkdir -p "$package/bin" "$HOME/.local/bin"
echo '{"name":"@openai/codex"}' > "$package/package.json"
printf '#!/bin/sh\necho codex-cli %s\n' "$version" > "$package/bin/codex"
chmod 755 "$package/bin/codex"
ln -sf "$package/bin/codex" "$HOME/.local/bin/codex"
# macOS checks a new program at its first start, which takes longer than GOAT waits for a version on a busy machine.
"$HOME/.local/bin/codex" --version > /dev/null
"#;

fn name(test: &str) -> String {
    format!("providers::fence_install::tests::{test}")
}

async fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if is_so() {
            return;
        }
        // discipline-allow: test-fixed-sleep bounded poll
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{what} did not happen");
}

struct Machine<'a> {
    host: Host,
    home: &'a Path,
}

impl<'a> Machine<'a> {
    fn new(home: &'a Path) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let npm = home.join("bin/npm");
        std::fs::write(&npm, NPM).unwrap();
        std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o755)).unwrap();
        let host = Host::open(home);
        host.providers.enable_install_recipes();
        Self { host, home }
    }

    async fn start(&self) -> Result<ProviderInstallState, ProviderRefusal> {
        self.host.providers.install_start(&self.host, "codex").await
    }

    async fn running(&self) {
        let started = self.home.join("started");
        until("the start of the installer", || started.exists()).await;
    }

    /// Let the installer go on: with a version, or with “fail”.
    async fn go_on(&self, how: &str) {
        self.running().await;
        std::fs::write(self.home.join("go"), how).unwrap();
    }

    async fn end(&self) -> ProviderInstallState {
        let state = || (self.host.providers.locked().installs.get("codex")).cloned();
        until("the end of the install", || {
            state().is_some_and(|state| install_terminal(&state.phase))
        })
        .await;
        state().unwrap()
    }

    fn codex(&self) -> PathBuf {
        self.home.join(".local/bin/codex")
    }
}

fn on() -> (Arc<Fence>, ThreadFence) {
    let fence = Arc::new(Fence::default());
    let installed = fence_for_this_thread(Some(fence.clone()));
    (fence, installed)
}

fn refused(answer: Result<ProviderInstallState, ProviderRefusal>) -> String {
    match answer {
        Err(ProviderRefusal::NotAllowed(text)) => text,
        other => panic!("{other:?}"),
    }
}

#[test]
fn what_a_person_installs_counts_where_it_was_written() {
    let test = "what_a_person_installs_counts_where_it_was_written";
    in_own_home(&name(test), async |home| {
        let machine = Machine::new(home);
        // /usr/local/bin is always searched, and this machine can have a Codex there.
        let recipe = install_recipes::recipe_for("codex").unwrap();
        let dirs = install_recipes::search_dirs(std::env::var_os("PATH").as_deref(), Some(home));
        let had_one = install_recipes::installed_files(recipe, &dirs)
            .next()
            .is_some();
        let (fence, _on) = on();
        let first = run_as_own_device(machine.start())
            .await
            .unwrap()
            .message
            .unwrap();
        assert!(
            first.contains("Codex") && first.contains("left running"),
            "{first}"
        );
        machine.running().await;
        assert!(fence.is_held(), "agents could start");
        machine.go_on("1.0.0").await;
        let mut end = machine.end().await;
        assert_eq!((&end.phase, &end.message), (&Phase::Succeeded, &None));
        let program = ("codex".to_owned(), machine.codex());
        assert_eq!(*fence.installed.lock().unwrap(), [program]);
        assert!(!fence.is_held());
        let managed = Some(Some(goat2_contracts::ProviderInstallSource::Managed));
        assert_eq!(end.source == managed, !had_one);
        if had_one {
            // GOAT never owns a second one, and the removal below needs one that it owns.
            end.source = managed;
            end.executable_path = Some(Some(machine.codex().display().to_string()));
            machine.host.providers.note_install("codex", &end);
        }

        // Another one while a session runs, and the removal, do not begin.
        let probe = serde_json::json!({
            "installed": true, "version": "1.0.0", "status": "ready", "auth": {"status": "authenticated"},
            "models": [], "checkedAt": "2026-12-24T00:00:00Z", "binaryPath": machine.codex(),
        });
        (machine.host.engine).set_probe(Ok(serde_json::from_value(probe).unwrap()));
        let options = crate::engine::ProbeOptions::default();
        (machine
            .host
            .providers
            .refresh_driver_with_options(&machine.host, "codex", options))
        .await;
        *fence.is_busy.lock().unwrap() = true;
        let text = refused(run_as_own_device(machine.start()).await);
        assert!(
            text.contains("still running") && text.contains("Codex"),
            "{text}"
        );
        let providers = &machine.host.providers;
        let removed = providers.install_remove(&machine.host, "codex").await;
        assert!(refused(removed).contains("still running"));
        assert!(!home.join("started").exists() && machine.codex().exists());
        *fence.is_busy.lock().unwrap() = false;
        providers
            .install_remove(&machine.host, "codex")
            .await
            .unwrap();
        assert!(!machine.codex().exists() && !fence.is_held());
    });
}

/// A linked machine, a browser or an agent started it. It is installed, and the answer says when it counts.
#[test]
fn what_somebody_else_installs_waits_for_the_person() {
    let test = "what_somebody_else_installs_waits_for_the_person";
    in_own_home(&name(test), async |home| {
        let machine = Machine::new(home);
        let (fence, _on) = on();
        machine.start().await.unwrap();
        machine.go_on("1.0.0").await;
        let end = machine.end().await;
        assert_eq!(end.phase, Phase::Succeeded);
        let message = end.message.unwrap();
        assert!(message.contains("off and on again"), "{message}");
        assert!(fence.installed.lock().unwrap().is_empty());
        assert!(!fence.is_held());

        // An update of what counts goes on counting, whoever starts it.
        fence.known.lock().unwrap().push("codex".into());
        fence.updated.lock().unwrap().clear();
        machine.start().await.unwrap();
        machine.go_on("1.0.1").await;
        until("the update", || !fence.updated.lock().unwrap().is_empty()).await;
        let end = machine.end().await;
        assert_eq!((end.phase, end.message), (Phase::Succeeded, None));
        let program = ("codex".to_owned(), machine.codex());
        assert_eq!(*fence.updated.lock().unwrap(), [program]);
        assert!(fence.installed.lock().unwrap().is_empty());
    });
}

#[test]
fn an_install_that_fails_or_is_cancelled_lets_agents_start_again() {
    let test = "an_install_that_fails_or_is_cancelled_lets_agents_start_again";
    in_own_home(&name(test), async |home| {
        let machine = Machine::new(home);
        let (fence, _on) = on();
        run_as_own_device(machine.start()).await.unwrap();
        machine.go_on("fail").await;
        assert_eq!(machine.end().await.phase, Phase::Failed);
        assert!(!fence.is_held());

        let state = run_as_own_device(machine.start()).await.unwrap();
        machine.running().await;
        assert!(fence.is_held());
        let providers = &machine.host.providers;
        let operation = state.operation_id.unwrap();
        (providers
            .install_cancel(&machine.host, "codex", &operation)
            .await)
            .unwrap();
        assert_eq!(machine.end().await.phase, Phase::Cancelled);
        assert!(!fence.is_held());
        assert!(fence.installed.lock().unwrap().is_empty());
        assert!(fence.updated.lock().unwrap().is_empty());
    });
}

#[test]
fn an_install_whose_task_panics_lets_agents_start_again() {
    let test = "an_install_whose_task_panics_lets_agents_start_again";
    in_own_home(&name(test), async |home| {
        let machine = Machine::new(home);
        let (fence, _on) = on();
        *fence.panics.lock().unwrap() = true;
        run_as_own_device(machine.start()).await.unwrap();
        machine.go_on("1.0.0").await;
        let end = machine.end().await;
        assert_eq!(end.phase, Phase::Succeeded);
        assert!(end.message.unwrap().contains("could not check it"));
        assert!(!fence.is_held());
    });
}

/// Nobody reads the updates any more, and the installer still writes.
#[test]
fn agents_wait_for_an_installer_whose_reader_is_gone() {
    let test = "agents_wait_for_an_installer_whose_reader_is_gone";
    in_own_home(&name(test), async |home| {
        let machine = Machine::new(home);
        let state = machine.start().await.unwrap();
        machine.go_on("fail").await;
        machine.end().await;
        let (fence, _on) = on();
        for ends_with_a_word in [true, false] {
            let install = FencedInstall::begin("codex", None, None).await;
            let install = install.unwrap().unwrap();
            let (updates, read) = unbounded_channel();
            let passed_on = install.until_done(read);
            drop((install, passed_on));
            updates.send(state.clone()).unwrap();
            // discipline-allow: test-fixed-sleep a release that comes too early needs a moment to show
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(fence.is_held(), "the installer is not done");
            if ends_with_a_word {
                let phase = Phase::Cancelled;
                updates
                    .send(ProviderInstallState {
                        phase,
                        ..state.clone()
                    })
                    .unwrap();
                until("the release", || !fence.is_held()).await;
            }
            // Its task ended without one.
            drop(updates);
            until("the release", || !fence.is_held()).await;
        }
    });
}

#[test]
fn a_driver_with_its_own_installer_says_where_it_wrote() {
    let test = "a_driver_with_its_own_installer_says_where_it_wrote";
    in_own_home(&name(test), async |home| {
        let machine = Machine::new(home);
        let first = machine.start().await.unwrap();
        machine.go_on("fail").await;
        machine.end().await;
        machine
            .host
            .engine
            .set_provider_setup(None, Some(first.clone()));
        let (fence, _on) = on();
        run_as_own_device(machine.start()).await.unwrap();
        assert!(fence.is_held());
        let written = home.join("vendor/codex-native");
        let updates = machine.host.engine.install_updates().unwrap();
        let done = ProviderInstallState {
            phase: Phase::Succeeded,
            executable_path: Some(Some(written.display().to_string())),
            message: None,
            ..first
        };
        updates.send(done).unwrap();
        assert_eq!(machine.end().await.message, None);
        let program = ("codex-native".to_owned(), written);
        assert_eq!(*fence.installed.lock().unwrap(), [program]);
        assert!(!fence.is_held());
    });
}

#[test]
fn without_a_fence_an_install_is_as_before() {
    let test = "without_a_fence_an_install_is_as_before";
    in_own_home(&name(test), async |home| {
        let machine = Machine::new(home);
        machine.start().await.unwrap();
        machine.go_on("1.0.0").await;
        let end = machine.end().await;
        assert_eq!((end.phase, end.message), (Phase::Succeeded, None));
        assert!(machine.codex().exists());
    });
}

/// The login shell gives the installer folders in which agents work.
#[test]
fn an_installer_runs_no_program_that_agents_could_have_put_there() {
    use goat2_engine_api::vault_fence::{FenceDecision, FixedFence};
    let dir = tempfile::tempdir().unwrap();
    let planted = dir.path().join("planted");
    let recipe = &super::super::install_recipes::RECIPES[0];
    let curl = |writable: &Path| {
        let mut fence = FixedFence::new(FenceDecision::Plain);
        fence.writable = writable.to_path_buf();
        let _seen = fence_for_this_thread(fence.shared());
        first_lines(None)
    };
    let line = curl(&planted);
    assert!(
        line.starts_with("PATH='") && line.contains("/usr/bin"),
        "{line}"
    );
    let of_own = std::env::var_os("PATH").unwrap();
    let first = std::env::split_paths(&of_own)
        .find(|folder| folder.is_absolute())
        .unwrap();
    let without = curl(&first);
    let folders = without.lines().next().unwrap().trim_start_matches("PATH='");
    let folders: Vec<&str> = folders.trim_end_matches('\'').split(':').collect();
    if !["/usr/bin", "/bin", "/usr/sbin", "/sbin"].contains(&first.to_str().unwrap()) {
        assert!(!folders.contains(&first.to_str().unwrap()), "{without}");
    }
    let _none = fence_for_this_thread(None);
    assert_eq!(first_lines(None), "");
    assert!(super::super::install_recipes::script(recipe).starts_with("set -eu\n"));
}
