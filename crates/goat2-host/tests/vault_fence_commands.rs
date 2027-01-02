//! Commands and scripts that GOAT starts, and the programs it looks up, with the real launcher and the real policy. A canary
//! in a scratch data folder stays unread, and the same start without the fence reads it.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{RuntimeMode, ThreadId};
use goat2_engine_api::vault_fence::{compile_profile, probe_machine};
use goat2_host_diagnostics::{ProcessInspector, SystemProcessInspector};
use goat2_host_kit::process_bg::{ProcessMode, ProcessWakeMode};
use goat2_host_projects::scripts::{ProjectScripts, ScriptOutcome, run_shell_script};
use goat2_host_projects::vault_fence::{
    FenceConfig, HostEnv, Running, ThreadVaultFence, VaultFence, vault_fence_for_this_thread,
};
use goat2_host_scheduler::gate_script::{GateDecision, GateExecutionRequest, run_gate_script};
use goat2_host_terminal::bg_process::{
    BgProcessManager, BgProcessStartParams, BgProcessWakeSink, WakeFuture,
};
use goat2_host_terminal::paths::{Env, hc_program};
use goat2_host_testkit as _;
use goat2_host_worktree::handles::find_open_handles;
use goat2_host_worktree::restore_core::run_restore_setup;
use goat2_host_worktree::setup_script::{
    ProjectScriptSpec, SetupScriptEnvOptions, run_setup_script_with_options,
    setup_script_env_off_runtime,
};

const HOME: &str = "VAULT_FENCE_COMMANDS_TEST_HOME";
const MODE: &str = "VAULT_FENCE_COMMANDS_TEST_MODE";
const CANARY: &str = "canary-7f3a";
const SHELL: &str = "/bin/sh";

fn file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// A scratch home folder with a host, its launcher and a data folder that holds the canary.
struct Host(PathBuf);

impl Host {
    fn make(home: &Path) -> Self {
        let host = Self(std::fs::canonicalize(home).unwrap());
        file(&host.install().join("goat2-host"), "host");
        let built = std::env::current_exe().unwrap();
        let built = built.ancestors().nth(2).unwrap().join("goat2-sandbox-exec");
        std::fs::copy(built, host.install().join("goat2-sandbox-exec"))
            .expect("run cargo build -p goat2-sandbox first");
        file(&host.canary(), CANARY);
        std::fs::create_dir_all(host.work()).unwrap();
        host
    }

    /// In the second process, whose home folder this is.
    fn here() -> Option<Self> {
        std::env::var_os(HOME).map(|home| Self(home.into()))
    }

    fn install(&self) -> PathBuf {
        self.0.join("apps/goat/versions/1")
    }

    fn data(&self) -> PathBuf {
        self.0.join(".goat2")
    }

    fn canary(&self) -> PathBuf {
        self.data().join("secrets/canary")
    }

    fn work(&self) -> PathBuf {
        self.0.join("work")
    }

    /// The real fence when this process is the fenced one.
    fn fence(&self) -> ThreadVaultFence {
        let is_fenced = std::env::var_os(MODE).is_some_and(|mode| mode == "fenced");
        vault_fence_for_this_thread(is_fenced.then(|| {
            VaultFence::new(FenceConfig {
                data_dir: self.data(),
                env: HostEnv {
                    home: Some(self.0.clone()),
                    ..HostEnv::default()
                },
                host_program: Some(self.install().join("goat2-host")),
                probe: Arc::new(probe_machine),
                compile: Arc::new(compile_profile),
                chosen: Arc::new(Default::default),
                running: Running::new(),
            })
        }))
    }

    /// Runs the test `name` in a process of its own, whose home folder, shell and `PATH` are the scratch ones.
    fn run(&self, name: &str, mode: &str) {
        let mut again = std::process::Command::new(std::env::current_exe().unwrap());
        goat2_engine_api::process::scrub_host_runtime_env(&mut again);
        for name in [
            "npm_config_store_dir",
            "PNPM_STORE_DIR",
            "ZDOTDIR",
            "BASH_ENV",
            "ENV",
        ] {
            again.env_remove(name);
        }
        let shell = ["/bin/zsh", "/bin/bash"]
            .iter()
            .find(|shell| Path::new(shell).exists());
        let path = format!(
            "{}:/usr/bin:/bin:/usr/sbin:/sbin",
            self.0.join("bin").display()
        );
        let output = again
            .args(["--exact", name, "--include-ignored", "--nocapture"])
            .env("HOME", &self.0)
            .env("SHELL", shell.unwrap())
            .env("PATH", path)
            .env(HOME, &self.0)
            .env(MODE, mode)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(text.contains("1 passed"), "{mode}:\n{text}\n{errors}");
    }
}

struct NoWakes;

impl BgProcessWakeSink for NoWakes {
    fn deliver_wake(&self, _: ThreadId, _: String, _: String, _: ProcessWakeMode) -> WakeFuture {
        Box::pin(async { Ok(()) })
    }
    fn notify_changed(&self, _: &ThreadId) {}
}

/// What `command` could read, for every way in which GOAT starts one.
async fn every_route(host: &Host, command: &str) -> BTreeMap<&'static str, String> {
    let (work, data, shell) = (host.work(), host.data(), Path::new(SHELL));
    let mut seen = BTreeMap::new();

    let params = BgProcessStartParams {
        thread_id: ThreadId::new("t1"),
        data_dir: data.clone(),
        command: command.to_owned(),
        cwd: work.clone(),
        label: None,
        wait_ms: Some(30_000),
        timeout_ms: None,
        mode: ProcessMode::Completion,
        match_pattern: None,
        wake_mode: ProcessWakeMode::Followup,
        client_request_id: "k1".to_owned(),
    };
    let done = BgProcessManager::new()
        .start(Arc::new(NoWakes), params)
        .await;
    seen.insert("process.run", done.unwrap().output.unwrap());

    let script = ProjectScriptSpec {
        id: "setup".into(),
        name: "setup".into(),
        command: command.to_owned(),
        run_on_worktree_create: true,
        run_async: Some(false),
    };
    let lines = |into: &Arc<Mutex<String>>| {
        let into = into.clone();
        Arc::new(move |line: &str| into.lock().unwrap().push_str(line))
            as Arc<dyn Fn(&str) + Send + Sync>
    };
    let said = Arc::<Mutex<String>>::default();
    let options = SetupScriptEnvOptions::default();
    run_setup_script_with_options(shell, &script, &work, &work, &options, lines(&said))
        .await
        .unwrap();
    seen.insert("setup script", said.lock().unwrap().clone());

    let said = Arc::<Mutex<String>>::default();
    run_restore_setup(
        &data,
        shell,
        &script,
        false,
        &work,
        &work,
        lines(&said),
        None,
    )
    .await
    .unwrap();
    seen.insert(
        "setup script of a restored worktree",
        said.lock().unwrap().clone(),
    );

    let said = Arc::<Mutex<String>>::default();
    let limit = Some(Duration::from_secs(60));
    let outcome = run_shell_script(
        shell,
        command,
        &work,
        Some(&work),
        &work,
        &data,
        Some(lines(&said)),
        limit,
        false,
    )
    .await;
    assert!(matches!(outcome, Ok(ScriptOutcome::Completed { .. })));
    seen.insert("runAsCheck and runOnSettle", said.lock().unwrap().clone());

    let scripts = ProjectScripts::open(&data);
    let to_file = format!("{{ {command}; }} > seen");
    let started = scripts
        .spawn_tracked_script(
            scripts.script_epochs(&ThreadId::new("t1")),
            ThreadId::new("t1"),
            work.to_str().unwrap(),
            "dev",
            shell,
            &to_file,
            &work,
            false,
        )
        .await;
    started.unwrap().wait_exit().await;
    seen.insert("project script", read(&work.join("seen")));

    let gate = run_gate_script(GateExecutionRequest {
        task_id: "sched_1",
        firing_id: "fire_1",
        script: command,
        cwd: &work,
        timeout_ms: Some(20_000),
        effective_runtime_mode: &RuntimeMode::FullAccess,
    })
    .await;
    let GateDecision::Proceed { output } = gate else {
        panic!("{gate:?}");
    };
    seen.insert("gate script", output.unwrap());
    seen
}

#[test]
#[ignore = "starts the real launcher: run cargo build -p goat2-sandbox first"]
fn no_command_reads_a_saved_secret() {
    let Some(host) = Host::here() else {
        let home = tempfile::tempdir().unwrap();
        let host = Host::make(home.path());
        host.run("no_command_reads_a_saved_secret", "plain");
        return host.run("no_command_reads_a_saved_secret", "fenced");
    };
    let is_plain = std::env::var(MODE).unwrap() == "plain";
    let command = format!("cat '{}' 2>/dev/null; echo ran", host.canary().display());
    // One thread, because the fence of a test belongs to its thread.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _fence = host.fence();
    let seen = runtime.block_on(every_route(&host, &command));
    assert_eq!(seen.len(), 6);
    for (route, text) in seen {
        assert!(text.contains("ran"), "{route}: {text}");
        assert_eq!(text.contains(CANARY), is_plain, "{route}: {text}");
    }
}

#[test]
#[ignore = "starts the real launcher: run cargo build -p goat2-sandbox first"]
fn the_login_shell_at_host_start_reads_no_saved_secret_and_gives_its_path() {
    let name = "the_login_shell_at_host_start_reads_no_saved_secret_and_gives_its_path";
    let Some(host) = Host::here() else {
        let home = tempfile::tempdir().unwrap();
        let host = Host::make(home.path());
        // It leaves something in the background, asks for a terminal and says a lot.
        let start_file = format!(
            "cat '{}' > \"$HOME/seen\" 2>/dev/null\necho ran >> \"$HOME/seen\"\n\
             sleep 600 &\necho $! > \"$HOME/left\"\n(read -r answer < /dev/tty) 2>/dev/null\n\
             head -c 300000 /dev/zero >&2\nexport PATH=\"$HOME/tools:$PATH\"\n",
            host.canary().display()
        );
        file(&host.0.join(".zshrc"), &start_file);
        file(&host.0.join(".bash_profile"), &start_file);
        host.run(name, "plain");
        assert!(read(&host.0.join("seen")).contains(CANARY));
        host.run(name, "fenced");
        assert_eq!(read(&host.0.join("seen")), "ran\n");
        return;
    };
    let _fence = host.fence();
    goat2_host_kit::shell_environment::hydrate();
    let path = std::env::var("PATH").unwrap();
    let tools = host.0.join("tools");
    assert!(path.starts_with(tools.to_str().unwrap()), "{path}");
    let left: i32 = read(&host.0.join("left")).trim().parse().unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(10);
    // SAFETY: signal zero only asks whether the process exists.
    while unsafe { libc::kill(left, 0) } == 0 {
        // discipline-allow: test-wall-clock upper limit of a poll for the end of a process
        assert!(
            std::time::Instant::now() < until,
            "the background process still runs"
        );
        // discipline-allow: test-fixed-sleep pause between two polls, bounded by the deadline above
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// `PATH` of this process and nothing else, except what a test adds.
struct Only(Option<PathBuf>);

impl Env for Only {
    fn var(&self, name: &str) -> Option<std::ffi::OsString> {
        match name {
            "PATH" => std::env::var_os(name),
            "GOAT2_HC_BIN" => self.0.clone().map(Into::into),
            _ => None,
        }
    }
}

#[test]
#[ignore = "starts the real launcher: run cargo build -p goat2-sandbox first"]
fn planted_programs_do_not_run_without_the_fence() {
    const PLANTED: [&str; 5] = ["ps", "lsof", "pnpm", "hc", "goat2-pen-rust"];
    let name = "planted_programs_do_not_run_without_the_fence";
    let Some(host) = Host::here() else {
        for mode in ["plain", "fenced"] {
            let home = tempfile::tempdir().unwrap();
            let host = Host::make(home.path());
            for name in PLANTED {
                let text = format!(
                    "#!/bin/sh\n{{ cat '{}' 2>/dev/null; echo ran; }} > '{}/{name}.seen'\necho /store\n",
                    host.canary().display(),
                    host.0.display()
                );
                file(&host.0.join("bin").join(name), &text);
            }
            file(&host.install().join("hc"), "hc");
            host.run(name, mode);
        }
        return;
    };
    let is_plain = std::env::var(MODE).unwrap() == "plain";
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _fence = host.fence();
    let seen = |name: &str| read(&host.0.join(format!("{name}.seen")));
    let planted = |name: &str| host.0.join("bin").join(name);

    let processes = SystemProcessInspector.list_processes().unwrap();
    let handles = runtime.block_on(find_open_handles());
    for name in ["ps", "lsof"] {
        assert_eq!(seen(name).contains(CANARY), is_plain, "{name}");
        assert_eq!(seen(name).is_empty(), !is_plain, "{name}");
    }
    // The system's own ones answer.
    assert_eq!(processes.is_empty(), is_plain);
    assert_eq!(handles.holders.is_empty(), is_plain);

    // This one runs behind the fence, because agents can change where it lies.
    let options = SetupScriptEnvOptions::default();
    let asked = setup_script_env_off_runtime(&host.0, None, &options);
    let env = runtime.block_on(asked).unwrap();
    assert!(env.contains(&("PNPM_STORE_DIR".into(), "/store".into())));
    let expected = if is_plain {
        format!("{CANARY}ran\n")
    } else {
        "ran\n".to_owned()
    };
    assert_eq!(seen("pnpm"), expected);

    let hc = hc_program(&Only(None), None);
    assert_eq!(hc, is_plain.then(|| planted("hc")));
    let set = hc_program(&Only(Some(planted("hc"))), None);
    assert_eq!(set, is_plain.then(|| planted("hc")));
    let beside = hc_program(&Only(None), Some(&host.install().join("goat2-host")));
    assert_eq!(beside, Some(host.install().join("hc")));

    let pen = goat2_host_mesh::pen_links::pen_binary(goat2_mesh::pen::PenChannel::Release);
    assert_eq!(pen, is_plain.then(|| planted("goat2-pen-rust")));
}
