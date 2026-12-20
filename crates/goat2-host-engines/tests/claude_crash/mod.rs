//! A Claude host that dies by SIGKILL while its Claude CLI runs a command (#5694), started through GOAT's real Claude
//! launch (`claude_factory` with `record_launches`, as `claude_engine` builds it). The CLI is a stand-in that does with a Bash command what Claude Code does (measured with
//! Claude Code 2.1.346): it applies the `env` of its `--settings`, then starts `/bin/bash -c "'<prefix>' '<command>'"`
//! in a session of its own when `CLAUDE_CODE_SHELL_PREFIX` is set, else `/bin/bash -c '<command>'`.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use goat2_contracts::{EngineConfig, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadId};
use goat2_engine_api::{EngineFactory, McpEndpoint, SessionSpec};

/// The environment variable that turns a test binary run into the host child.
pub const HOST_CHILD_ENV: &str = "GOAT2_TEST_CLAUDE_CRASH_HOST";

/// What Claude does with a Bash command (see the module docs).
const FAKE_CLAUDE: &str = r#"#!/usr/bin/env python3
import json, os, subprocess, sys, time
args = sys.argv[1:]
if "--output-format" not in args:
    print("2.1.346 (Claude Code)")
    sys.exit(0)
env = dict(os.environ)
if "--settings" in args:
    at = len(args) - 1 - args[::-1].index("--settings")
    env.update({k: str(v) for k, v in json.loads(args[at + 1]).get("env", {}).items()})
out = os.environ["FAKE_OUT"]
command = os.environ["FAKE_COMMAND"]
prefix = env.get("CLAUDE_CODE_SHELL_PREFIX", "")
quote = lambda text: "'" + text.replace("'", "'\\''") + "'"
line = quote(prefix) + " " + quote(command) if prefix else command
subprocess.Popen(["/bin/bash", "-c", line], start_new_session=True, env=env,
                 stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
with open(os.path.join(out, "cli.pid"), "w") as f:
    f.write(str(os.getpid()))
time.sleep(600)  # discipline-allow: test-fixed-sleep the stand-in CLI idles like a booting Claude until the test kills its host
"#;

pub struct Crash {
    pub dir: PathBuf,
}

impl Crash {
    pub fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "goat2-claude-crash-{name}-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::create_dir_all(dir.join("out")).unwrap();
        let fake = dir.join("claude");
        std::fs::write(&fake, FAKE_CLAUDE).unwrap();
        std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        Self { dir }
    }

    pub fn data(&self) -> PathBuf {
        self.dir.join("data")
    }

    pub fn out(&self, name: &str) -> PathBuf {
        self.dir.join("out").join(name)
    }

    /// Starts this test binary as the host child, running `test` (a test that calls [host_child]).
    pub fn start_host(&self, test: &str, extra_env: &[(&str, &str)]) -> Host {
        Host(Some(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test, "--nocapture", "--test-threads=1"])
                .env(HOST_CHILD_ENV, &self.dir)
                .envs(extra_env.iter().copied())
                .stdin(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        ))
    }

    /// Waits (bounded) until the command and the CLI wrote their pids: the host is up and Claude's command runs.
    pub fn running(&self) -> Pids {
        Pids {
            cli: wait_for_pid(&self.out("cli.pid")),
            shell: wait_for_pid(&self.out("shell.pid")),
            command: wait_for_pid(&self.out("command.pid")),
        }
    }

    /// The variable names the command saw.
    pub fn command_env_names(&self) -> Vec<String> {
        wait_for_text(&self.out("names.txt"));
        std::fs::read_to_string(self.out("names.txt"))
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Records left under `<data>/claude-processes/live` (none when the folder does not exist).
    pub fn records_left(&self) -> usize {
        std::fs::read_dir(self.data().join("claude-processes/live"))
            .map(|entries| entries.count())
            .unwrap_or(0)
    }
}

impl Drop for Crash {
    fn drop(&mut self) {
        // A failed run may leave the dead host's Claude processes behind: the production sweep ends exactly those
        // (identity-checked), never a pid the test already saw exit. A passing run has nothing left to sweep.
        if std::thread::panicking()
            && let Ok(registry) = goat2_engine_claude::process::orphans::ProcessRegistry::install(
                self.data().join("claude-processes"),
            )
        {
            registry.sweep_others_now();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub struct Pids {
    pub cli: i32,
    pub shell: i32,
    pub command: i32,
}

fn wait_for_text(path: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Ok(text) = std::fs::read_to_string(path)
            && !text.trim().is_empty()
        {
            return text;
        }
        std::thread::sleep(Duration::from_millis(25)); // discipline-allow: test-fixed-sleep bounded poll interval inside a deadline loop
    }
    panic!("{} never appeared", path.display());
}

fn wait_for_pid(path: &Path) -> i32 {
    wait_for_text(path).trim().parse().unwrap()
}

pub fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// A process outside every Claude launch, in a group of its own, killed when the test ends however it ends. Its
/// output goes nowhere, so a failed test cannot hold the test runner's pipes open.
pub struct Unrelated(Child);

impl Unrelated {
    pub fn start() -> Self {
        use std::os::unix::process::CommandExt;
        Self(
            Command::new("sleep")
                .arg("600")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .process_group(0)
                .spawn()
                .unwrap(),
        )
    }

    pub fn pid(&self) -> i32 {
        self.0.id() as i32
    }
}

impl Drop for Unrelated {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn gone_within(pid: i32, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if !alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25)); // discipline-allow: test-fixed-sleep bounded poll interval inside a deadline loop
    }
    !alive(pid)
}

/// The host child; SIGKILLed and reaped when the test drops it early (a failed wait), so it never outlives the test.
pub struct Host(Option<Child>);

impl Drop for Host {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            // SAFETY: the host child this test started and has not reaped, so its pid is still its own.
            unsafe {
                libc::kill(child.id() as i32, libc::SIGKILL);
            }
            let _ = child.wait();
        }
    }
}

/// SIGKILL, the way the issue's host died, and reap it.
pub fn sigkill(host: Host) {
    drop(host);
}

/// The host child: GOAT's Claude driver, as the host builds it, starts a session whose CLI starts one long command;
/// the session never finishes booting (the stand-in never answers), so the host is killed mid-run.
pub async fn host_child(dir: &Path) {
    let long = if cfg!(target_os = "macos") {
        // A SIP-protected system binary, as in the issue: its environment is hidden on macOS.
        "/sbin/ping -i 1 -c 600 127.0.0.1 >/dev/null 2>&1"
    } else {
        "sleep 600"
    };
    let out = dir.join("out");
    let q = |path: PathBuf| format!("'{}'", path.display());
    let command = format!(
        "echo $$ > {}; env | cut -d= -f1 > {}; {long} & echo $! > {}; wait",
        q(out.join("shell.pid")),
        q(out.join("names.txt")),
        q(out.join("command.pid")),
    );
    let mut factory = goat2_host_engines::engine::claude::claude_factory(
        &dir.join("data"),
        Some(&dir.join("claude")),
    );
    goat2_host_engines::engine::claude::record_launches(&mut factory, &dir.join("data"));
    factory.options.boot_timeout = Duration::from_secs(600);
    factory.options.launch.env.extend([
        ("FAKE_OUT".to_owned(), out.display().to_string()),
        ("FAKE_COMMAND".to_owned(), command),
        // As if the person exported their key before starting GOAT (#5684).
        (
            "ANTHROPIC_API_KEY".to_owned(),
            "sk-ant-test-not-a-real-key".to_owned(),
        ),
    ]);
    let spec = SessionSpec::new(
        ThreadId::from("thread-crash"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("claudeAgent"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::from("claudeAgent"),
                model: "claude-sonnet-4-5".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: dir.join("out").display().to_string(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:4555/mcp".into(),
            bearer_token: "test-bearer-0123456789".into(),
        },
    );
    let _ = factory.start(spec).await;
}
