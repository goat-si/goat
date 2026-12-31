//! The shell prefix run the way Claude Code runs it (`<user shell> -c "'<prefix>' '<script>'"`), and the sweeps of the
//! launch records (#5684, #5694).

use super::*;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("goat2-orphans-{name}-{}", crate::util::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Kills a test's own process group when the test ends, whatever happened.
struct GroupGuard(i32);

/// A test's own process, killed and reaped when the test ends, whatever happened; its output goes nowhere.
struct Quiet(std::process::Child);

impl Quiet {
    fn start(mut command: Command) -> Self {
        Self(
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    fn pid(&self) -> i32 {
        self.0.id() as i32
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        // SAFETY: the group of a child this test started.
        unsafe {
            libc::kill(-self.0, libc::SIGKILL);
        }
    }
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// What Claude does for a Bash command: `/bin/bash -c "'<prefix>' '<script>'"`, in a process group of its own.
fn claude_runs(prefix: &Path, script: &str, env: &[(&str, &str)]) -> Command {
    use std::os::unix::process::CommandExt;
    let mut command = Command::new("/bin/bash");
    command
        .arg("-c")
        .arg(format!(
            "{} {}",
            quote(&prefix.to_string_lossy()),
            quote(script)
        ))
        .envs(env.iter().copied())
        .env_remove(SHELL_PREFIX_NEXT_ENV)
        .stdin(Stdio::null())
        .process_group(0);
    command
}

fn output(mut command: Command) -> (i32, String) {
    let out = command.output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

fn wait_for_file(path: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(text) = std::fs::read_to_string(path)
            && !text.trim().is_empty()
        {
            return text.trim().to_owned();
        }
        std::thread::sleep(Duration::from_millis(20)); // discipline-allow: test-fixed-sleep bounded poll interval inside a deadline loop
    }
    panic!("{} never appeared", path.display());
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

fn gone_within(pid: i32, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if !alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20)); // discipline-allow: test-fixed-sleep bounded poll interval inside a deadline loop
    }
    !alive(pid)
}

/// What this test binary has logged once `run` returns. The subscriber is the process's: with one that belongs to a
/// thread, a log line another thread reaches first is switched off for good.
fn logged(run: impl FnOnce()) -> String {
    static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    static SUBSCRIBER: OnceLock<()> = OnceLock::new();
    struct Log;
    impl Write for Log {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            LOG.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    SUBSCRIBER.get_or_init(|| {
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::WARN)
            .with_writer(|| Log)
            .with_ansi(false)
            .init();
    });
    run();
    String::from_utf8(LOG.lock().unwrap().clone()).unwrap()
}

/// A long-running system binary: macOS hides the environment of `/sbin/ping` (SIP), the case #5694 reported.
fn long_command() -> &'static str {
    if cfg!(target_os = "macos") {
        "/sbin/ping -i 1 -c 600 127.0.0.1 >/dev/null 2>&1"
    } else {
        "sleep 600"
    }
}

#[test]
fn the_prefix_drops_claudes_credentials_and_keeps_everything_else() {
    let scratch = Scratch::new("credentials");
    let registry = ProcessRegistry::install(scratch.dir.join("claude-processes")).unwrap();
    let marker = crate::util::uuid();
    let prefix = registry.register(&marker).unwrap();
    let mut env: Vec<(&str, &str)> = CLAUDE_CREDENTIAL_ENV
        .iter()
        .map(|name| (*name, "secret-value"))
        .collect();
    env.extend([
        ("NPM_TOKEN", "npm_kept"),
        ("GITHUB_TOKEN", "gh_kept"),
        ("DATABASE_URL", "postgres://u:pw@localhost/db"),
        ("OPENAI_API_KEY", "sk-kept"),
        ("GOAT_E2E_CANARY", "kept"),
    ]);
    let (status, names) = output(claude_runs(&prefix, "env | cut -d= -f1", &env));
    assert_eq!(status, 0);
    let names: Vec<&str> = names.lines().collect();
    for name in CLAUDE_CREDENTIAL_ENV {
        assert!(!names.contains(&name), "{name} reached the command");
    }
    for name in [
        "NPM_TOKEN",
        "GITHUB_TOKEN",
        "DATABASE_URL",
        "OPENAI_API_KEY",
        "GOAT_E2E_CANARY",
    ] {
        assert!(names.contains(&name), "{name} was dropped");
    }
    // The command's own exit status comes back.
    assert_eq!(output(claude_runs(&prefix, "exit 7", &[])).0, 7);
}

#[test]
fn the_prefix_runs_the_script_with_the_shell_claude_chose() {
    let scratch = Scratch::new("shell");
    let registry = ProcessRegistry::install(scratch.dir.join("claude-processes")).unwrap();
    let prefix = registry.register(&crate::util::uuid()).unwrap();
    let probe = r#"printf '%s' "${ZSH_VERSION:+zsh}${BASH_VERSION:+bash}""#;
    // Claude sources its snapshot for the shell it picked first; that names the shell.
    let bash = format!(": /tmp/shell-snapshots/snapshot-bash-1-x.sh; {probe}");
    assert_eq!(
        output(claude_runs(&prefix, &bash, &[("SHELL", "/bin/zsh")])).1,
        "bash"
    );
    if Path::new("/bin/zsh").exists() {
        let zsh = format!(": /tmp/shell-snapshots/snapshot-zsh-1-x.sh; {probe}");
        assert_eq!(
            output(claude_runs(&prefix, &zsh, &[("SHELL", "/bin/bash")])).1,
            "zsh"
        );
        // A Bash tool command whose snapshot is missing still tracks its working folder: the person's shell.
        let tracked = format!("{probe} && pwd -P >| /tmp/claude-a81d-cwd");
        assert_eq!(
            output(claude_runs(&prefix, &tracked, &[("SHELL", "/bin/zsh")])).1,
            "zsh"
        );
        // A hook or a stdio MCP server's command line runs in /bin/sh, as Claude runs it without a prefix: no zsh
        // globbing errors, and nothing a ~/.zshenv prints ahead of a hook's JSON or a server's JSON-RPC.
        assert_ne!(
            output(claude_runs(&prefix, probe, &[("SHELL", "/bin/zsh")])).1,
            "zsh"
        );
        std::fs::write(scratch.dir.join(".zshenv"), "echo zshenv-ran\n").unwrap();
        let home = scratch.dir.to_string_lossy().into_owned();
        let hook = "rm -f /tmp/goat2-no-such-*.lock; echo hook-ok";
        let (status, out) = output(claude_runs(
            &prefix,
            hook,
            &[
                ("SHELL", "/bin/zsh"),
                ("HOME", home.as_str()),
                ("ZDOTDIR", home.as_str()),
            ],
        ));
        assert_eq!((status, out.as_str()), (0, "hook-ok\n"));
    }
}

#[test]
fn a_persons_prefix_runs_next_with_the_marked_scrubbed_script() {
    let scratch = Scratch::new("chain");
    let registry = ProcessRegistry::install(scratch.dir.join("claude-processes")).unwrap();
    let marker = crate::util::uuid();
    let prefix = registry.register(&marker).unwrap();
    let audit = scratch.dir.join("audit.sh");
    let seen = scratch.dir.join("seen.txt");
    std::fs::write(
        &audit,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" | head -1 > {}\nenv | cut -d= -f1 >> {}\nexec /bin/sh -c \"$1\"\n",
            quote(&seen.to_string_lossy()),
            quote(&seen.to_string_lossy())
        ),
    )
    .unwrap();
    std::fs::set_permissions(&audit, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let mut command = claude_runs(&prefix, "exit 3", &[("ANTHROPIC_API_KEY", "secret-value")]);
    command.env(SHELL_PREFIX_NEXT_ENV, &audit);
    assert_eq!(output(command).0, 3);
    let seen = std::fs::read_to_string(&seen).unwrap();
    let mut lines = seen.lines();
    assert_eq!(
        lines.next(),
        Some(format!("# GOAT2_CLAUDE_CLI_MARKER={marker}").as_str())
    );
    let names: Vec<&str> = lines.collect();
    assert!(!names.contains(&"ANTHROPIC_API_KEY"));
    assert!(!names.contains(&SHELL_PREFIX_NEXT_ENV));
}

#[test]
fn a_forgotten_record_starts_no_more_commands() {
    let scratch = Scratch::new("forgotten");
    let registry = ProcessRegistry::install(scratch.dir.join("claude-processes")).unwrap();
    let marker = crate::util::uuid();
    let prefix = registry.register(&marker).unwrap();
    // A second launch with the same marker is refused and leaves the first one's record alone.
    assert!(registry.register(&marker).is_err());
    let private = goat2_engine_api::private_fs::is_private;
    assert!(private(prefix.parent().unwrap()).unwrap() && private(&prefix).unwrap());
    assert!(private(&prefix.with_file_name("owner")).unwrap());
    registry.forget(&marker);
    let flag = scratch.dir.join("ran");
    let (status, _) = output(claude_runs(
        &prefix,
        &format!("touch {}", quote(&flag.to_string_lossy())),
        &[],
    ));
    assert_ne!(status, 0);
    assert!(!flag.exists());
    assert!(registry.register("../escape").is_err());
}

#[test]
fn a_sweep_ends_the_commands_of_a_launch_and_spares_everything_else() {
    let scratch = Scratch::new("sweep");
    let registry = ProcessRegistry::install(scratch.dir.join("claude-processes")).unwrap();
    let marker = crate::util::uuid();
    let prefix = registry.register(&marker).unwrap();
    let pid_file = scratch.dir.join("command.pid");
    // Started the way Claude starts a Bash command: its own group, a system binary inside it.
    let script = format!(
        "{} & echo $! > {}; wait",
        long_command(),
        quote(&pid_file.to_string_lossy())
    );
    let launched = Quiet::start(claude_runs(&prefix, &script, &[]));
    let _launched_group = GroupGuard(launched.pid());
    let command = wait_for_file(&pid_file).parse::<i32>().unwrap();
    // An unrelated process in a group of its own, and one in this test's group: neither is the launch's.
    let unrelated = {
        use std::os::unix::process::CommandExt;
        let mut command = Command::new("sleep");
        command.arg("600").process_group(0);
        Quiet::start(command)
    };
    let mut sleep = Command::new("sleep");
    sleep.arg("600");
    let sibling = Quiet::start(sleep);

    let mut signalled = 0;
    let logged = logged(|| signalled = registry.sweep_owned(owner_id(), 0));
    assert!(signalled > 0);
    let line = logged
        .lines()
        .find(|line| line.contains(&format!("pid={}", launched.pid())))
        .unwrap_or_else(|| panic!("the signalled process is not in the log: {logged}"));
    assert!(
        line.contains("signal=\"SIGTERM\"") && line.contains("program=\""),
        "{line}"
    );
    // Names only: no argument or environment of the process.
    assert!(!logged.contains(&marker) && !logged.contains("command.pid"));
    assert!(
        gone_within(command, Duration::from_secs(5)),
        "the launch's command survived the sweep"
    );
    assert!(alive(unrelated.pid()), "an unrelated group was signalled");
    assert!(
        alive(sibling.pid()),
        "a process outside the launch was signalled"
    );
    assert!(
        !registry.record_dir(&marker).exists(),
        "the record of a swept launch stays"
    );
}

/// A job of its own group that carries `marker` in its script.
fn marked_job(marker: &str) -> Quiet {
    use std::os::unix::process::CommandExt;
    let script = format!("# GOAT2_CLAUDE_CLI_MARKER={marker}\n{}; :", long_command());
    let mut job = Command::new("/bin/sh");
    job.arg("-c").arg(script).process_group(0);
    Quiet::start(job)
}

/// A tree the system does not show is an empty one, never a reason to end the whole launch.
#[test]
fn a_reclaim_whose_cli_cannot_be_read_ends_nothing() {
    let scratch = Scratch::new("unread");
    let registry = ProcessRegistry::install(scratch.dir.join("claude-processes")).unwrap();
    let marker = crate::util::uuid();
    registry.register(&marker).unwrap();
    let marked = marked_job(&marker);
    let _group = GroupGuard(marked.pid());
    let mut record = LaunchRecord {
        marker: marker.clone(),
        registry: Some(registry.clone()),
        scope: Scope::Launch,
    };
    record.begin_reclaim(i32::MAX as u32);
    assert_eq!(record.scope, Scope::Reclaim(Tree::default()));
    assert_eq!(registry.sweep_owned(owner_id(), 0), 0);
    assert!(alive(marked.pid()));
}

/// A second sweep waits for the first, which removes the record, or a removal stopped halfway: what such a record
/// said about its launch is gone, so nothing may be ended by it.
#[test]
fn a_record_that_is_being_removed_ends_nothing() {
    let scratch = Scratch::new("retired");
    let registry = ProcessRegistry::install(scratch.dir.join("claude-processes")).unwrap();
    let marker = crate::util::uuid();
    let prefix = registry.register(&marker).unwrap();
    let marked = marked_job(&marker);
    let _group = GroupGuard(marked.pid());
    std::fs::remove_file(prefix).unwrap();
    assert_eq!(registry.sweep_owned(owner_id(), 0), 0);
    assert!(alive(marked.pid()));
    assert!(!registry.record_dir(&marker).exists());
}

#[test]
fn a_sweep_never_takes_another_owners_records() {
    let scratch = Scratch::new("owners");
    let registry = ProcessRegistry::install(scratch.dir.join("claude-processes")).unwrap();
    let marker = crate::util::uuid();
    registry.register(&marker).unwrap();
    // Records this process made are not "others"; a reaper for another owner leaves them alone.
    assert_eq!(registry.sweep_others_now(), 0);
    assert_eq!(registry.sweep_owned("another-host", 0), 0);
    assert!(registry.record_dir(&marker).exists());
}
