use std::io::Read;
use std::path::Path;
use std::time::Instant;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::super::test_support::write_script;
use super::super::{FenceFailure, FenceOutcome, FenceStartError};
use super::*;

/// Reads the policy as the real launcher does, byte by byte, and keeps it in `policy`.
const READ_POLICY: &str = r#"
[ "$1 $2 $3" = "--vault-fence --agent-stdio --" ] || exit 9
shift 3
read -r length
dd bs=1 count="$length" of="$here/policy" 2>/dev/null
"#;

/// A scratch folder with a launcher in it.
pub(super) struct Fixture {
    dir: tempfile::TempDir,
    pub(super) request: FenceRequest,
}

/// A launcher that runs `body`, with `$here` as its scratch folder.
pub(super) fn launcher(body: &str, policy: &[u8]) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let launcher = dir.path().join("launcher");
    write_script(
        &launcher,
        &format!("here='{}'\n{body}", dir.path().display()),
    );
    let request = FenceRequest::new(launcher, policy);
    Fixture { dir, request }
}

/// A launcher that does what the real one does when the fence is up.
fn working() -> Fixture {
    launcher(
        &format!("{READ_POLICY}\nprintf 'exec\\n'\nexec \"$@\""),
        b"{\"a\":1}",
    )
}

impl Fixture {
    fn path(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join(name)
    }

    fn shell(&self, script: &str) -> FencedCommand {
        FencedCommand::new(self.request.clone(), "/bin/sh").args(["-c", script])
    }

    fn failed(&self, code: &str) {
        let code = code.to_owned();
        assert_eq!(self.request.outcome(), Some(FenceOutcome::Failed { code }));
    }

    /// The process id a child wrote, once it has. This proves that the child runs.
    pub(super) fn pid(&self, name: &str) -> i32 {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let text = std::fs::read_to_string(self.path(name)).unwrap_or_default();
            if let Some(pid) = text.strip_suffix('\n') {
                return pid.parse().unwrap();
            }
            // discipline-allow: test-wall-clock upper limit of a poll for the child's own sign that it runs
            assert!(Instant::now() < deadline, "the child never started");
            // discipline-allow: test-fixed-sleep pause between two polls, bounded by the deadline above
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

pub(super) fn failure(error: &io::Error) -> &FenceFailure {
    &FenceStartError::of(error)
        .unwrap_or_else(|| panic!("not a fence failure: {error}"))
        .failure
}

/// Waits until a process is gone. One that was killed stays until its parent has read its status. For a child nobody holds
/// any more Tokio does that, so this must not block the runtime.
pub(super) async fn gone(pid: i32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    // SAFETY: signal 0 only asks whether the process exists.
    while unsafe { libc::kill(pid, 0) } == 0 {
        if Instant::now() > deadline {
            return false;
        }
        // discipline-allow: test-fixed-sleep pause between two polls, bounded by the deadline above
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    true
}

async fn read_all(stream: Option<impl tokio::io::AsyncRead + Unpin>) -> String {
    let mut text = String::new();
    stream.unwrap().read_to_string(&mut text).await.unwrap();
    text
}

#[tokio::test]
async fn a_refusal_starts_nothing_and_leaves_nothing_running() {
    let body = format!(
        "{READ_POLICY}\nsleep 600 >/dev/null 2>&1 </dev/null &\necho $! > \"$here/left\"\n\
         printf 'fence:kernel_too_old\\n'\necho 'Landlock 3 at /home/me' >&2\nexit 1"
    );
    let fixture = launcher(&body, b"{}");
    let ran = fixture.path("ran");
    let starting = fixture
        .shell(&format!("touch '{}'", ran.display()))
        .spawn()
        .unwrap();
    let error = starting.confirm().await.unwrap_err();
    assert_eq!(failure(&error).code(), "kernel_too_old");
    fixture.failed("kernel_too_old");
    assert!(!error.to_string().contains("/home/me"), "{error}");
    let detail = FenceStartError::of(&error).unwrap().detail();
    assert_eq!(detail, "Landlock 3 at /home/me");
    assert!(gone(fixture.pid("left")).await);
    assert!(!ran.exists());
}

#[tokio::test]
async fn an_answer_before_the_whole_policy_is_not_a_start() {
    // More than a pipe holds, so the end of it cannot be on its way when the launcher answers.
    let policy = vec![b' '; 200 * 1024];
    let body = "echo $$ > \"$here/pid\"\nprintf 'exec\\n'\nexec sleep 600";
    let fixture = launcher(body, &policy);
    let error = fixture
        .shell("exit 0")
        .spawn()
        .unwrap()
        .confirm()
        .await
        .unwrap_err();
    assert_eq!(failure(&error), &FenceFailure::UnexpectedAnswer);
    fixture.failed("launcher_unexpected_answer");
    assert!(gone(fixture.pid("pid")).await);

    let fixture = launcher(body, &policy);
    let error = fixture
        .shell("exit 0")
        .spawn_std()
        .unwrap()
        .confirm_blocking()
        .unwrap_err();
    assert_eq!(failure(&error), &FenceFailure::UnexpectedAnswer);
    assert!(gone(fixture.pid("pid")).await);

    // A refusal needs no policy.
    let fixture = launcher("printf 'fence:unsupported\\n'", &policy);
    let error = fixture
        .shell("exit 0")
        .spawn()
        .unwrap()
        .confirm()
        .await
        .unwrap_err();
    assert_eq!(failure(&error).code(), "unsupported");
}

#[tokio::test]
async fn only_the_two_answers_count() {
    for (says, expected) in [
        ("", "launcher_closed"),
        ("exec", "launcher_closed"),
        ("fence:unsupported", "launcher_closed"),
        ("exec \\n", "launcher_unexpected_answer"),
        ("\\n", "launcher_unexpected_answer"),
        ("fence:\\n", "launcher_unexpected_answer"),
        ("fence:/home/me\\n", "launcher_unexpected_answer"),
        ("fence:a\\nexec\\n", "launcher_unexpected_answer"),
        (&"x".repeat(500), "launcher_unexpected_answer"),
    ] {
        let body = format!("{READ_POLICY}\nprintf '{says}'");
        let fixture = launcher(&body, b"{}");
        let error = fixture
            .shell("exit 0")
            .spawn()
            .unwrap()
            .confirm()
            .await
            .unwrap_err();
        assert_eq!(failure(&error).code(), expected, "{says:?}");
        fixture.failed(expected);
        let fixture = launcher(&body, b"{}");
        let error = fixture
            .shell("exit 0")
            .spawn_std()
            .unwrap()
            .confirm_blocking()
            .unwrap_err();
        assert_eq!(failure(&error).code(), expected, "{says:?}, blocking");
    }
}

#[tokio::test]
async fn both_streams_belong_to_the_program_after_the_answer() {
    // The answer and the first output arrive in one piece.
    let body = format!("{READ_POLICY}\nprintf 'exec\\nfirst\\n'\nexec \"$@\"");
    let fixture = launcher(&body, b"{\"a\":1}");
    let command = fixture.shell("cat; echo problem >&2").keep_stdin();
    let mut child = command.spawn().unwrap().confirm().await.unwrap();
    assert_eq!(
        fixture.request.outcome(),
        None,
        "only the engine can confirm"
    );
    let mut stdin = child.stdin.take().expect("kept");
    stdin.write_all(b"fence:from_the_engine\n").await.unwrap();
    drop(stdin);
    assert_eq!(
        read_all(child.stdout.take()).await,
        "first\nfence:from_the_engine\n"
    );
    assert_eq!(read_all(child.stderr.take()).await, "problem\n");
    assert!(child.wait().await.unwrap().success());
    assert_eq!(std::fs::read(fixture.path("policy")).unwrap(), b"{\"a\":1}");
    fixture.request.record_confirmed().unwrap();
}

#[tokio::test]
async fn standard_input_ends_with_the_policy_unless_it_is_kept() {
    let fixture = working();
    let mut child = fixture
        .shell("cat; echo end")
        .spawn()
        .unwrap()
        .confirm()
        .await
        .unwrap();
    assert!(child.stdin.is_none());
    let read = tokio::time::timeout(Duration::from_secs(10), read_all(child.stdout.take()));
    assert_eq!(read.await.expect("cat still waits for input"), "end\n");
    child.wait().await.unwrap();
}

#[tokio::test]
async fn merged_output_is_one_stream_in_order() {
    let fixture = working();
    let mut child = FencedCommand::merged(fixture.request.clone(), "/bin/sh")
        .args([
            "-c",
            "echo one; echo two >&2; echo \"$1\"",
            "sh",
            "a 'b' $c",
        ])
        .spawn()
        .unwrap()
        .confirm()
        .await
        .unwrap();
    assert!(child.stderr.is_none());
    assert_eq!(read_all(child.stdout.take()).await, "one\ntwo\na 'b' $c\n");
    child.wait().await.unwrap();
}

#[tokio::test]
async fn a_silent_launcher_is_stopped_in_time() {
    let body = "sleep 600 &\necho $! > \"$here/helper\"\necho $$ > \"$here/pid\"\nexec sleep 600";
    for blocking in [false, true] {
        let fixture = launcher(body, b"{}");
        let command = fixture
            .shell("exit 0")
            .answer_timeout(Duration::from_millis(200));
        // The limit starts with the wait for the answer, so the launcher is known to run first.
        let error = if blocking {
            let starting = command.spawn_std().unwrap();
            fixture.pid("pid");
            starting.confirm_blocking().unwrap_err()
        } else {
            let starting = command.spawn().unwrap();
            fixture.pid("pid");
            starting.confirm().await.unwrap_err()
        };
        assert_eq!(failure(&error), &FenceFailure::TimedOut);
        fixture.failed("launcher_timed_out");
        assert!(gone(fixture.pid("pid")).await && gone(fixture.pid("helper")).await);
    }
}

#[tokio::test]
async fn a_start_nobody_waits_for_is_ended_with_its_group() {
    let body = "sleep 600 &\necho $! > \"$here/helper\"\necho $$ > \"$here/pid\"\nexec sleep 600";
    let fixture = launcher(body, b"{}");
    let starting = fixture.shell("exit 0").spawn().unwrap();
    fixture.pid("pid");
    drop(starting);
    assert!(gone(fixture.pid("helper")).await && gone(fixture.pid("pid")).await);

    let fixture = launcher(body, b"{}");
    let starting = fixture.shell("exit 0").spawn_std().unwrap();
    fixture.pid("pid");
    drop(starting);
    assert!(gone(fixture.pid("helper")).await && gone(fixture.pid("pid")).await);
}

#[tokio::test]
async fn the_program_leads_a_process_group_of_its_own() {
    let fixture = working();
    let starting = fixture.shell("read -r line").keep_stdin().spawn().unwrap();
    let pid = starting.id();
    let mut child = starting.confirm().await.unwrap();
    assert_eq!(child.id(), Some(pid), "the launcher became the program");
    // SAFETY: only reads the group of a child that still runs, because its input is open.
    let group = unsafe { libc::getpgid(pid as i32) };
    drop(child.stdin.take());
    child.wait().await.unwrap();
    assert_eq!(group, pid as i32);
}

/// No runtime exists here. The host uses this form at its start, before it may have threads.
#[test]
fn the_blocking_form_needs_no_runtime() {
    // Larger than a pipe, so the policy has to be written in pieces while the launcher reads.
    let policy = vec![b'p'; 100 * 1024];
    let body = "shift 3\nread -r length\nhead -c \"$length\" > \"$here/policy\"\n\
         printf 'exec\\nfirst\\n'\nexec \"$@\"";
    let fixture = launcher(body, &policy);
    let mut child = fixture
        .shell("sleep 0.2; cat")
        .spawn_std()
        .unwrap()
        .confirm_blocking()
        .unwrap();
    assert!(child.stdin.is_none());
    let mut text = String::new();
    // This read waits, so the pipe no longer returns at once.
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    assert_eq!(text, "first\n");
    assert!(child.wait().unwrap().success());
    assert_eq!(std::fs::read(fixture.path("policy")).unwrap(), policy);

    let fixture = launcher(
        "printf 'fence:hard_linked_secret\\n'\necho why >&2\nexit 1",
        b"{}",
    );
    let error = fixture
        .shell("exit 0")
        .spawn_std()
        .unwrap()
        .confirm_blocking()
        .unwrap_err();
    assert_eq!(failure(&error).code(), "hard_linked_secret");
    assert_eq!(FenceStartError::of(&error).unwrap().detail(), "why");
    fixture.failed("hard_linked_secret");
}

/// What the launcher itself gets, after everything a caller can set.
#[tokio::test]
async fn planted_loader_variables_never_reach_the_launcher() {
    let body = format!(
        "echo \"${{LD_PRELOAD-gone}} ${{GLIBC_TUNABLES-gone}} $KEPT\" > \"$here/env\"\n\
         {READ_POLICY}\nprintf 'exec\\n'\nexec \"$@\""
    );
    let fixture = launcher(&body, b"{}");
    let mut command = fixture.shell("exit 0");
    let set = [
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "DYLD_INSERT_LIBRARIES",
        "GLIBC_TUNABLES",
    ];
    command
        .as_std_mut()
        .envs(set.map(|name| (name, "/tmp/planted")))
        .env("KEPT", "kept");
    let inherited = ["DYLD_FRAMEWORK_PATH", "PATH"].map(OsString::from);
    remove_loader_variables(command.as_std_mut(), inherited);
    let names: Vec<_> = command.as_std_mut().get_envs().collect();
    // macOS itself drops DYLD variables for /bin/sh, so the script cannot show those.
    for name in set.into_iter().chain(["DYLD_FRAMEWORK_PATH"]) {
        assert!(names.contains(&(OsStr::new(name), None)), "{name}");
    }
    assert!(!names.iter().any(|(name, _)| *name == "PATH"));
    let mut child = command.spawn().unwrap().confirm().await.unwrap();
    child.wait().await.unwrap();
    assert_eq!(
        std::fs::read_to_string(fixture.path("env")).unwrap(),
        "gone gone kept\n"
    );
}

#[test]
fn host_variables_are_removed_before_the_callers_are_set() {
    let request = FenceRequest::new("/opt/goat/goat2-sandbox-exec", &b"{}"[..]);
    let mut command = FencedCommand::new(request.clone(), "/bin/sh");
    command.as_std_mut().env("GOAT2_DATA_DIR", "/scratch");
    let value = |command: &mut FencedCommand, name: &str| {
        let mut envs = command.as_std_mut().get_envs();
        envs.find(|(key, _)| *key == name)
            .map(|(_, value)| value.map(OsStr::to_os_string))
    };
    assert_eq!(value(&mut command, "GOAT2_HOST_TOKEN"), Some(None));
    assert_eq!(value(&mut command, "ELECTRON_RUN_AS_NODE"), Some(None));
    assert_eq!(
        value(&mut command, "GOAT2_DATA_DIR"),
        Some(Some("/scratch".into()))
    );
}

#[test]
fn a_start_that_cannot_work_is_named_before_the_launcher_runs() {
    let fixture = launcher("touch \"$here/launched\"", b"{}");
    let start = |program: &Path, folder: Option<&Path>| {
        let mut command = FencedCommand::new(fixture.request.clone(), program);
        if let Some(folder) = folder {
            command.as_std_mut().current_dir(folder);
        }
        command.spawn_std().err().expect("no start")
    };
    let missing = fixture.path("missing");
    let plain = fixture.path("plain");
    std::fs::write(&plain, "text").unwrap();
    assert_eq!(
        start(Path::new("sh"), None).kind(),
        io::ErrorKind::InvalidInput
    );
    assert_eq!(start(&missing, None).kind(), io::ErrorKind::NotFound);
    assert_eq!(start(&plain, None).kind(), io::ErrorKind::PermissionDenied);
    let folder = start(Path::new("/bin/sh"), Some(&missing));
    assert!(folder.to_string().contains("working folder"), "{folder}");
    assert!(!fixture.path("launched").exists());
    assert_eq!(
        fixture.request.outcome(),
        None,
        "nothing was tried, so another start may be"
    );
}

#[test]
fn a_launcher_that_cannot_run_is_a_fence_failure_and_never_a_plain_start() {
    for launcher in ["/nonexistent/goat2-sandbox-exec", "goat2-sandbox-exec"] {
        let request = FenceRequest::new(launcher, &b"{}"[..]);
        let error = FencedCommand::new(request.clone(), "/bin/sh")
            .spawn_std()
            .err()
            .unwrap();
        assert!(
            matches!(failure(&error), FenceFailure::LauncherFailed(_)),
            "{error}"
        );
        let code = "launcher_failed".to_owned();
        assert_eq!(request.outcome(), Some(FenceOutcome::Failed { code }));
    }
}

#[tokio::test]
async fn a_request_is_good_for_one_start() {
    let fixture = working();
    let mut child = fixture
        .shell("exit 0")
        .spawn()
        .unwrap()
        .confirm()
        .await
        .unwrap();
    child.wait().await.unwrap();
    let error = fixture
        .shell("exit 0")
        .spawn()
        .err()
        .expect("a second start");
    assert_eq!(failure(&error), &FenceFailure::AlreadyUsed);
}

/// Enters the folder it was given as the real launcher does. The shell has no command for that.
const ENTER_FOLDER: &str = r#"
[ "$1 $2 $3 $5" = "--vault-fence --agent-stdio --folder-fd --" ] || exit 9
folder=$4
shift 5
read -r length
dd bs=1 count="$length" of=/dev/null 2>/dev/null
printf 'exec\n'
exec /usr/bin/perl -e 'open(DIR, "<&=", shift) or die "$!"; chdir(DIR) or die "$!"; exec @ARGV' "$folder" "$@"
"#;

/// A folder whose file `name` says which one it is.
fn marked(path: &Path, says: &str) {
    std::fs::create_dir(path).unwrap();
    std::fs::write(path.join("name"), says).unwrap();
}

#[tokio::test]
async fn a_start_in_an_open_folder_does_not_follow_its_name() {
    for blocking in [false, true] {
        let fixture = launcher(ENTER_FOLDER, b"{}");
        let place = fixture.path("work");
        marked(&place, "opened");
        let opened = std::fs::File::open(&place).unwrap();
        let command = FencedCommand::in_folder(fixture.request.clone(), "/bin/cat", &opened);
        let command = command.unwrap().args(["name"]);
        // Once before the launcher runs and once while it waits for the policy.
        std::fs::rename(&place, fixture.path("moved")).unwrap();
        marked(&place, "planted");
        let swap_again = || {
            std::fs::rename(fixture.path("moved"), fixture.path("moved again")).unwrap();
            marked(&fixture.path("moved"), "planted too");
        };
        let output = if blocking {
            let starting = command.spawn_std().unwrap();
            swap_again();
            starting.confirm_blocking().unwrap().wait_with_output()
        } else {
            let starting = command.spawn().unwrap();
            swap_again();
            let child = starting.confirm().await.unwrap();
            child.wait_with_output().await
        };
        let output = output.unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.stdout, b"opened", "blocking {blocking}: {said}");
        // SAFETY: only reads the flags of a descriptor that is open.
        let flags = unsafe { libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(&opened), libc::F_GETFD) };
        assert_eq!(flags, libc::FD_CLOEXEC, "other children do not get it");
    }
}

#[test]
fn an_open_folder_is_the_only_working_folder() {
    let fixture = launcher("touch \"$here/launched\"", b"{}");
    let file = fixture.path("file");
    std::fs::write(&file, "text").unwrap();
    let file = std::fs::File::open(&file).unwrap();
    let error = FencedCommand::in_folder(fixture.request.clone(), "/bin/sh", &file)
        .err()
        .expect("no folder");
    assert_eq!(error.kind(), io::ErrorKind::NotADirectory);
    let folder = std::fs::File::open(fixture.dir.path()).unwrap();
    let mut command =
        FencedCommand::in_folder(fixture.request.clone(), "/bin/sh", &folder).unwrap();
    command.as_std_mut().current_dir("/");
    let error = command.spawn_std().err().expect("two working folders");
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(!fixture.path("launched").exists());
    assert_eq!(fixture.request.outcome(), None);
}

/// Far more than a pipe holds, on both streams.
#[tokio::test]
async fn discarded_output_never_stops_the_program() {
    let script = "head -c 1000000 /dev/zero && head -c 1000000 /dev/zero >&2 && exit 7";
    let command = |fixture: &Fixture| {
        FencedCommand::discarded(fixture.request.clone(), "/bin/sh").args(["-c", script])
    };
    let fixture = working();
    let mut child = command(&fixture).spawn().unwrap().confirm().await.unwrap();
    assert!(child.stdout.is_none() && child.stderr.is_none() && child.stdin.is_none());
    let ended = tokio::time::timeout(Duration::from_secs(10), child.wait()).await;
    let status = ended.expect("the program waits for a reader").unwrap();
    assert_eq!(
        status.code(),
        Some(7),
        "it was not stopped by a closed pipe"
    );

    let fixture = working();
    let starting = command(&fixture).spawn_std().unwrap();
    let mut child = starting.confirm_blocking().unwrap();
    assert!(child.stdout.is_none() && child.stderr.is_none() && child.stdin.is_none());
    let deadline = Instant::now() + Duration::from_secs(10);
    super::pipes::wait_for_exit(&child, deadline).expect("the program waits for a reader");
    assert_eq!(child.wait().unwrap().code(), Some(7));

    // A refusal is still read.
    let fixture = launcher("printf 'fence:kernel_too_old\\n'\necho why >&2", b"{}");
    let error = command(&fixture).spawn().unwrap().confirm().await;
    let error = error.unwrap_err();
    assert_eq!(failure(&error).code(), "kernel_too_old");
    assert_eq!(FenceStartError::of(&error).unwrap().detail(), "why");
}
