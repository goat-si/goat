//! `goat2-sandbox-exec --vault-fence` as a host starts it.
//!
//! The fence needs a user namespace. Where the system blocks them (Ubuntu's AppArmor default), the launcher must
//! say so and start nothing, which [Fixture::run] then checks. [namespaces_work] decides with its own probe.
#![cfg(target_os = "linux")]

use std::ffi::OsString;
use std::io::{self, Read, Seek, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use goat2_sandbox::{FenceInputs, FenceUnavailable, VaultFencePolicy};

#[path = "support/userns.rs"]
mod userns;
use userns::{namespaces_work, os};

const POLICY_FD: i32 = 3;
const STATUS_FD: i32 = 4;
/// An inherited descriptor the launcher was not told about.
const STRAY_FD: i32 = 9;

struct Fixture {
    _dir: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    runtime: PathBuf,
    _bus: UnixListener,
}

struct Ran {
    status: String,
    stdout: String,
    stderr: String,
    success: bool,
}

impl Fixture {
    fn new() -> Self {
        Self::with_data(".goat2")
    }

    fn with_data(name: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap().join("home");
        let data = home.join(name);
        let runtime = home.join("run");
        for file in [
            "secrets/a.bin",
            "settings.json",
            "host.json",
            "statev2.sqlite",
            "claude-home/.credentials.json",
            "added-later/x",
        ] {
            write(&data.join(file), "canary");
        }
        for file in ["worktrees/w1/file", "threads/t1/file", "threads/t2/file"] {
            write(&data.join(file), "shown");
        }
        write(&runtime.join("systemd/private"), "canary");
        let bus = UnixListener::bind(runtime.join("bus")).unwrap();
        Self {
            _dir: dir,
            home,
            data,
            runtime,
            _bus: bus,
        }
    }

    fn policy(&self) -> VaultFencePolicy {
        VaultFencePolicy::for_host(&FenceInputs {
            data_dir: &self.data,
            home: Some(&self.home),
            runtime_dir: Some(&self.runtime),
            state_home: None,
            session_bus_address: None,
            host_port: Some(1),
            session_dirs: &[self.data.join("threads/t1")],
            session_read_only_dirs: &[],
            extra_hidden_sockets: &[],
        })
        .unwrap()
    }

    /// Run a shell script behind the fence. None when this system blocks user namespaces: then the refusal
    /// was checked.
    fn run(&self, policy: &VaultFencePolicy, script: &str) -> Option<Ran> {
        let ran = launch(&json(policy), &["--", "/bin/sh", "-c", script], |command| {
            command.current_dir(self.data.join("worktrees/w1"));
        });
        if namespaces_work() {
            assert_eq!(ran.status, "exec\n", "{}", ran.stderr);
            return Some(ran);
        }
        assert_refused(&ran, FenceUnavailable::UserNamespaceBlocked);
        None
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn json(policy: &VaultFencePolicy) -> Vec<u8> {
    serde_json::to_vec(policy).unwrap()
}

fn assert_refused(ran: &Ran, reason: FenceUnavailable) {
    assert_eq!(ran.status, reason.status_line(), "{}", ran.stderr);
    assert_eq!(FenceUnavailable::from_status(&ran.status), Some(reason));
    assert!(!ran.success);
    assert_eq!(ran.stdout, "", "nothing may have run");
}

/// Give the launcher its descriptors at fixed numbers.
fn hand_over(command: &mut Command, fds: Vec<(i32, i32)>) {
    // SAFETY: only dup2 and fcntl on descriptors that stay open until after the spawn.
    unsafe {
        command.pre_exec(move || {
            // Out of the way first, so no target number is still in use as a source.
            let mut moved = [0i32; 4];
            for (slot, (from, _)) in moved.iter_mut().zip(&fds) {
                *slot = libc::fcntl(*from, libc::F_DUPFD_CLOEXEC, 50);
                if *slot < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            for (from, (_, to)) in moved.iter().zip(&fds) {
                os(if libc::dup2(*from, *to) < 0 { -1 } else { 0 })?;
            }
            Ok(())
        });
    }
}

fn launcher(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_goat2-sandbox-exec"));
    command
        .args(["--vault-fence", "--policy-fd", "3", "--status-fd", "4"])
        .args(args)
        .stdin(Stdio::null());
    command
}

fn launch(policy: &[u8], args: &[&str], prepare: impl FnOnce(&mut Command)) -> Ran {
    launch_with(policy, args, None, prepare)
}

fn launch_with(
    policy: &[u8],
    args: &[&str],
    stray: Option<i32>,
    prepare: impl FnOnce(&mut Command),
) -> Ran {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(policy).unwrap();
    file.rewind().unwrap();
    let (mut status, status_write) = io::pipe().unwrap();
    let mut command = launcher(args);
    prepare(&mut command);
    let mut fds = vec![
        (file.as_raw_fd(), POLICY_FD),
        (status_write.as_raw_fd(), STATUS_FD),
    ];
    fds.extend(stray.map(|fd| (fd, STRAY_FD)));
    hand_over(&mut command, fds);
    let output = command.output().unwrap();
    drop(status_write);
    let mut text = String::new();
    status.read_to_string(&mut text).unwrap();
    Ran {
        status: text,
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        success: output.status.success(),
    }
}

#[test]
fn what_cannot_be_fenced_is_refused_before_anything_runs() {
    let fixture = Fixture::new();
    let run = |policy: &[u8]| launch(policy, &["--", "/bin/echo", "ran"], |_| {});
    let good = fixture.policy();

    let mut unknown: serde_json::Value = serde_json::to_value(&good).unwrap();
    unknown["bypass"] = true.into();
    for bad in [&b"not json"[..], unknown.to_string().as_bytes()] {
        assert_refused(&run(bad), FenceUnavailable::Unsupported);
    }

    let mut overlapping = good.clone();
    overlapping
        .visible_subdirs
        .push(fixture.data.join("secrets"));
    assert_refused(&run(&json(&overlapping)), FenceUnavailable::Unsupported);

    let copy = fixture.home.join("copy");
    std::fs::hard_link(fixture.data.join("secrets/a.bin"), &copy).unwrap();
    assert_refused(&run(&json(&good)), FenceUnavailable::HardLinkedSecret);
    std::fs::remove_file(copy).unwrap();
}

#[test]
fn check_only_answers_whether_this_system_gives_the_fence() {
    let fixture = Fixture::new();
    let ran = launch(&json(&fixture.policy()), &["--check-only"], |command| {
        command.current_dir(&fixture.home);
    });
    if namespaces_work() {
        assert!(ran.success, "{}", ran.stderr);
        assert_eq!((&*ran.status, &*ran.stdout), ("", ""));
    } else {
        assert_refused(&ran, FenceUnavailable::UserNamespaceBlocked);
    }
}

/// Ends the launcher when the test fails while it still waits.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn other_processes_cannot_look_into_the_launcher() {
    // SAFETY: infallible query.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("running as root: the owner of /proc files says nothing here");
        return;
    }
    // The launcher waits for its policy on this pipe.
    let (policy_read, policy_write) = io::pipe().unwrap();
    let (_status, status_write) = io::pipe().unwrap();
    let mut command = launcher(&["--check-only"]);
    command.stdout(Stdio::null()).stderr(Stdio::null());
    hand_over(
        &mut command,
        vec![
            (policy_read.as_raw_fd(), POLICY_FD),
            (status_write.as_raw_fd(), STATUS_FD),
        ],
    );
    let child = Running(command.spawn().unwrap());
    // The kernel gives these files to root while a process has PR_SET_DUMPABLE 0.
    let environ = format!("/proc/{}/environ", child.0.id());
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::metadata(&environ).unwrap().uid() != 0 {
        assert!(Instant::now() < deadline, "the launcher stayed dumpable");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(std::fs::read(&environ).is_err());
    drop(policy_write);
}

#[test]
fn hidden_files_are_gone_and_the_rest_works_as_before() {
    for name in [".goat2", "elsewhere/goat"] {
        let fixture = Fixture::with_data(name);
        let data = fixture.data.display();
        let runtime = fixture.runtime.display();
        // Each line that succeeds prints its number. None may.
        let attacks = [
            format!("cat {data}/settings.json"),
            format!("cat {data}/host.json"),
            format!("cat {data}/statev2.sqlite"),
            format!("cat {data}/secrets/a.bin"),
            format!("cat {data}/claude-home/.credentials.json"),
            format!("cat {data}/added-later/x"),
            "cat ../../settings.json".to_owned(),
            format!("cat {runtime}/systemd/private"),
            format!("test -S {runtime}/bus"),
            format!("echo x > {data}/new"),
            "echo x > ../../threads/t2/file".to_owned(),
            format!("mv {data} {data}-moved"),
            format!("umount {data}"),
            format!("unshare -Urm umount {data}"),
            format!("cat /proc/{}/environ", std::process::id()),
            format!("ls /proc/{}/root/", std::process::id()),
        ];
        let script: String = attacks
            .iter()
            .enumerate()
            .map(|(i, attack)| format!("( {attack} ) >/dev/null 2>&1 && echo {i}\n"))
            .chain(["echo end\n".to_owned()])
            .collect();
        let Some(ran) = fixture.run(&fixture.policy(), &script) else {
            continue;
        };
        assert_eq!(ran.stdout, "end\n", "{attacks:#?}");

        let work = format!(
            "cat file ../../threads/t1/file ../../threads/t2/file && echo new > made \
             && echo new > ../../threads/t1/made && ls -A {data} && pwd"
        );
        let ran = fixture.run(&fixture.policy(), &work).unwrap();
        assert_eq!(
            ran.stdout,
            format!("shownshownshownthreads\nworktrees\n{data}/worktrees/w1\n"),
            "{}",
            ran.stderr
        );
        for made in ["worktrees/w1/made", "threads/t1/made"] {
            assert_eq!(
                std::fs::read_to_string(fixture.data.join(made)).unwrap(),
                "new\n"
            );
        }
        for file in ["settings.json", "secrets/a.bin"] {
            assert_eq!(
                std::fs::read_to_string(fixture.data.join(file)).unwrap(),
                "canary"
            );
        }
    }
}

#[test]
fn environment_and_process_group_stay_and_stray_descriptors_do_not() {
    let fixture = Fixture::new();
    let folder: OwnedFd = std::fs::File::open(&fixture.data).unwrap().into();
    let script = "echo $KEPT; cut -d' ' -f5 /proc/$$/stat; \
                  cat /proc/self/fd/9/settings.json 2>/dev/null; ls /proc/$$/fd | tr '\\n' ' '";
    let ran = launch_with(
        &json(&fixture.policy()),
        &["--", "/bin/sh", "-c", script],
        Some(folder.as_raw_fd()),
        |command| {
            command.env("KEPT", "a value").current_dir(&fixture.home);
        },
    );
    if !namespaces_work() {
        assert_refused(&ran, FenceUnavailable::UserNamespaceBlocked);
        return;
    }
    // SAFETY: infallible query.
    let group = unsafe { libc::getpgrp() };
    assert_eq!(
        ran.stdout,
        format!("a value\n{group}\n0 1 2 "),
        "{}",
        ran.stderr
    );
}

#[test]
fn a_file_the_host_replaces_stays_hidden_from_a_running_program() {
    let fixture = Fixture::new();
    let settings = fixture.data.join("settings.json");
    let (go, new) = (fixture.home.join("go"), fixture.home.join("new"));
    write(&new, "canary two");
    let script = format!(
        "echo started > {home}/started; i=0; while [ ! -e {go} ] && [ $i -lt 100 ]; do sleep 0.1; i=$((i+1)); done; \
         cat {settings} 2>/dev/null; echo end",
        home = fixture.home.display(),
        go = go.display(),
        settings = settings.display(),
    );
    std::thread::scope(|scope| {
        let ran = scope.spawn(|| fixture.run(&fixture.policy(), &script));
        if namespaces_work() {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !fixture.home.join("started").exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            // As the host saves its settings.
            std::fs::rename(&new, &settings).unwrap();
            write(&go, "");
        }
        if let Some(ran) = ran.join().unwrap() {
            assert_eq!(ran.stdout, "end\n");
        }
    });
}

#[test]
fn a_program_or_working_folder_that_would_be_hidden_is_refused() {
    let fixture = Fixture::new();
    let hidden = fixture.data.join("added-later");
    let program: OsString = hidden.join("x").into();
    std::fs::set_permissions(
        hidden.join("x"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let policy = json(&fixture.policy());
    let in_hidden = launch(&policy, &["--", "/bin/echo", "ran"], |command| {
        command.current_dir(&hidden);
    });
    let hidden_program = launch(&policy, &["--"], |command| {
        command.arg(&program).current_dir(&fixture.home);
    });
    for ran in [in_hidden, hidden_program] {
        let expected = if namespaces_work() {
            FenceUnavailable::Unsupported
        } else {
            FenceUnavailable::UserNamespaceBlocked
        };
        assert_refused(&ran, expected);
    }
}
