//! --vault-fence --agent-stdio as a host starts an agent: one pair of pipes carries the policy, the launcher's
//! answer and then everything the program says.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::io::{Read, Write};
use std::os::unix::fs::symlink;
use std::process::{Command, Output, Stdio};

use goat2_sandbox::{FenceUnavailable, VaultFencePolicy};

#[path = "support/fence_home.rs"]
mod fence_home;
use fence_home::Fixture;
#[cfg(target_os = "linux")]
#[path = "support/userns.rs"]
mod userns;

/// Whether this system can put up the fence. The launcher must refuse otherwise.
fn can_fence() -> bool {
    #[cfg(target_os = "linux")]
    return userns::namespaces_work();
    #[cfg(target_os = "macos")]
    true
}

fn framed(policy: &VaultFencePolicy) -> Vec<u8> {
    let policy = serde_json::to_vec(policy).unwrap();
    let mut out = format!("{}\n", policy.len()).into_bytes();
    out.extend(policy);
    out
}

/// Write input, close standard input and wait. A launcher that refuses may stop reading earlier.
fn finish(mut command: Command, input: &[u8]) -> Output {
    let mut child = command.spawn().unwrap();
    let _ = child.stdin.take().unwrap().write_all(input);
    child.wait_with_output().unwrap()
}

fn said(output: &Output) -> (&str, &str) {
    (
        std::str::from_utf8(&output.stdout).unwrap(),
        std::str::from_utf8(&output.stderr).unwrap(),
    )
}

#[test]
fn the_program_gets_every_byte_after_the_policy() {
    let fixture = Fixture::new();
    let mut input = framed(&fixture.policy(&[1]));
    input.extend(b"for the agent\nand more");
    let output = finish(fixture.agent_stdio(&["/bin/cat"]), &input);
    let (stdout, stderr) = said(&output);
    if can_fence() {
        assert_eq!(stdout, "exec\nfor the agent\nand more", "{stderr}");
        assert!(output.status.success());
    } else {
        assert_eq!(stdout, "fence:user_namespace_blocked\n", "{stderr}");
        assert!(!output.status.success());
    }
}

/// 1 is an answer for some programs, such as git, so a program that never ran needs another code.
#[test]
#[cfg(target_os = "macos")]
fn a_program_that_cannot_run_behind_the_fence_has_a_code_of_its_own() {
    let fixture = Fixture::new();
    let output = finish(
        fixture.agent_stdio(&["/nonexistent/program"]),
        &framed(&fixture.policy(&[1])),
    );
    let (stdout, stderr) = said(&output);
    assert_eq!(stdout, "exec\n", "{stderr}");
    assert_eq!(output.status.code(), Some(126), "{stderr}");
}

/// The host sends the first message only after the answer, so the answer may not wait for more input.
#[test]
fn the_answer_comes_while_standard_input_is_still_open() {
    let fixture = Fixture::new();
    let mut child = fixture.agent_stdio(&["/bin/cat"]).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    input.write_all(&framed(&fixture.policy(&[1]))).unwrap();
    let mut answer = Vec::new();
    while answer.last() != Some(&b'\n') {
        let mut byte = [0];
        output.read_exact(&mut byte).unwrap();
        answer.push(byte[0]);
    }
    if can_fence() {
        assert_eq!(answer, b"exec\n");
        input.write_all(b"later").unwrap();
    }
    drop(input);
    let mut rest = String::new();
    output.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, if can_fence() { "later" } else { "" });
    child.wait().unwrap();
}

/// The launcher with the flag that gives the program a session of its own.
fn new_session(fixture: &Fixture, program: &[&str]) -> Command {
    let plain = fixture.agent_stdio(program);
    let mut command = Command::new(plain.get_program());
    command
        .args(["--vault-fence", "--agent-stdio", "--new-session", "--"])
        .args(program)
        .current_dir(&fixture.home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

#[test]
fn only_the_flag_gives_the_program_a_session_of_its_own() {
    let fixture = Fixture::new();
    let mut own = new_session(&fixture, &["/bin/cat"]).spawn().unwrap();
    let mut shared = fixture.agent_stdio(&["/bin/cat"]).spawn().unwrap();
    for (child, leads) in [(&mut own, true), (&mut shared, false)] {
        let mut input = child.stdin.take().unwrap();
        input.write_all(&framed(&fixture.policy(&[1]))).unwrap();
        let mut answer = [0; 5];
        let read = child.stdout.take().unwrap().read_exact(&mut answer);
        read.unwrap();
        let pid = child.id() as i32;
        // SAFETY: only reads the session of a child nobody has waited for.
        let session = unsafe { libc::getsid(pid) };
        drop(input);
        child.wait().unwrap();
        if can_fence() {
            assert_eq!(&answer, b"exec\n");
        }
        assert_eq!(session == pid, leads);
    }
}

/// A host that made the launcher a group leader could not stop what it starts, so nothing may start.
#[test]
fn a_session_that_cannot_be_made_is_a_refusal() {
    let fixture = Fixture::new();
    let mut command = new_session(&fixture, &["/bin/echo", "ran"]);
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let output = finish(command, &framed(&fixture.policy(&[1])));
    let (stdout, stderr) = said(&output);
    assert_eq!(stdout, "fence:unsupported\n", "{stderr}");
    assert!(stderr.contains("a session of its own"), "{stderr}");
    assert!(!output.status.success());
}

#[test]
fn a_bad_policy_or_frame_starts_nothing() {
    let fixture = Fixture::new();
    let good = framed(&fixture.policy(&[1]));
    let mut old = fixture.policy(&[1]);
    old.version -= 1;
    let refused = [
        Vec::new(),
        b"\n".to_vec(),
        b"no length\n{}".to_vec(),
        b"2\n{}".to_vec(),
        good[..good.len() - 1].to_vec(),
        framed(&old),
    ];
    for input in refused {
        let output = finish(fixture.agent_stdio(&["/bin/echo", "ran"]), &input);
        let (stdout, stderr) = said(&output);
        let expected = FenceUnavailable::Unsupported.status_line();
        assert_eq!(stdout, expected, "{stderr}");
        assert!(!output.status.success());
        assert!(stderr.starts_with("goat2-sandbox-exec: "), "{stderr}");
    }
}

/// The answer says only that the fence is up. The host sees a program that did not start by the end of its output.
#[test]
fn a_program_that_cannot_start_leaves_only_the_answer() {
    let fixture = Fixture::new();
    let program = fixture.home.join("no program");
    fence_home::write(&program, "text");
    let command = fixture.agent_stdio(&[program.to_str().unwrap()]);
    let output = finish(command, &framed(&fixture.policy(&[1])));
    let (stdout, stderr) = said(&output);
    // Linux looks for the program itself, before it answers.
    let expected = match (can_fence(), cfg!(target_os = "macos")) {
        (_, true) => "exec\n",
        (true, false) => "fence:unsupported\n",
        (false, false) => "fence:user_namespace_blocked\n",
    };
    assert_eq!(stdout, expected, "{stderr}");
    assert!(!output.status.success());
}

#[test]
fn the_machine_probe_says_whether_a_fence_can_be_put_up() {
    let fixture = Fixture::new();
    let mut probe = Command::new(fixture.install.join("goat2-sandbox-exec"));
    // It must not depend on folders another program can prepare.
    probe.arg("--probe-machine").env("TMPDIR", "/nowhere");
    let output = probe.output().unwrap();
    let (stdout, stderr) = said(&output);
    let sockets = FenceUnavailable::AbstractSocketsReachable.status_line();
    if can_fence() && cfg!(target_os = "linux") && stdout == sockets {
        // Linux 6.7 to 6.11: the fence works and leaves abstract sockets open.
        assert!(!output.status.success());
    } else if can_fence() {
        assert_eq!((stdout, stderr), ("exec\n", ""));
        assert!(output.status.success());
    } else {
        assert_eq!(stdout, "fence:user_namespace_blocked\n", "{stderr}");
        assert!(!output.status.success());
    }
}

/// The plan is made before any namespace, so the reason is the same on every system.
#[test]
fn a_link_that_would_take_the_work_folder_away_is_the_reason_given() {
    let fixture = Fixture::with(|home| {
        std::fs::create_dir_all(home.join("code/app")).unwrap();
        symlink("code/app", home.join(".goat2-release")).unwrap();
    });
    let mut policy = fixture.policy(&[1]);
    policy.workspaces = vec![fixture.home.join("code/app")];
    let output = finish(fixture.agent_stdio(&["/bin/echo", "ran"]), &framed(&policy));
    let (stdout, stderr) = said(&output);
    assert_eq!(stdout, "fence:workspace_in_data_folder\n", "{stderr}");
    assert!(stderr.contains(".goat2-release"), "{stderr}");
}

/// The child that enters the fence gives this answer. The parent may not add a second one.
#[test]
fn a_refused_machine_probe_answers_once() {
    let fixture = Fixture::new();
    let mut probe = Command::new(fixture.install.join("goat2-sandbox-exec"));
    // The launcher's folder has to be read-only, which the home folder cannot be.
    probe.arg("--probe-machine").env("HOME", &fixture.install);
    let output = probe.output().unwrap();
    let (stdout, stderr) = said(&output);
    assert_eq!(stdout, "fence:unsupported\n", "{stderr}");
    assert!(stderr.contains("holds the home folder"), "{stderr}");
    assert_eq!(output.status.code(), Some(1));
}

/// The launcher with an open folder. The descriptor stays open for the child without a hook, as the host does it.
fn in_open_folder(fixture: &Fixture, folder: &std::fs::File, program: &[&str]) -> Command {
    use std::os::fd::AsRawFd;
    let fd = folder.as_raw_fd();
    // SAFETY: changes a flag of a descriptor that is open.
    assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFD, 0) }, 0);
    let plain = fixture.agent_stdio(program);
    let mut command = Command::new(plain.get_program());
    command
        .args(["--vault-fence", "--agent-stdio", "--folder-fd"])
        .args([&fd.to_string(), "--"])
        .args(program)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

#[test]
fn a_program_starts_in_the_open_folder_and_not_at_its_old_name() {
    let fixture = Fixture::new();
    let work = fixture.home.join("code/app");
    fence_home::write(&work.join("name"), "opened");
    let folder = std::fs::File::open(&work).unwrap();
    std::fs::rename(&work, fixture.home.join("code/moved")).unwrap();
    fence_home::write(&work.join("name"), "planted");
    // The descriptor itself does not reach the program.
    let fd = std::os::fd::AsRawFd::as_raw_fd(&folder);
    let script = format!("cat name; pwd -P; [ -e /dev/fd/{fd} ] && echo open; exit 0");
    let command = in_open_folder(&fixture, &folder, &["/bin/sh", "-c", &script]);
    let output = finish(command, &framed(&fixture.policy(&[1])));
    let (stdout, stderr) = said(&output);
    if can_fence() {
        let moved = std::fs::canonicalize(fixture.home.join("code/moved")).unwrap();
        let expected = format!("exec\nopened{}\n", moved.display());
        assert_eq!(stdout, expected, "{stderr}");
        assert!(output.status.success());
    } else {
        assert_eq!(stdout, "fence:user_namespace_blocked\n", "{stderr}");
    }
}

/// The program could not use such a folder, or would be at another place.
#[test]
fn an_open_folder_that_is_hidden_or_no_folder_is_a_refusal() {
    let fixture = Fixture::new();
    let mut paths = vec![
        fixture.data.join("secrets"),
        fixture.data.join("settings.json"),
    ];
    if cfg!(target_os = "linux") {
        // An empty folder lies over this one, so its name leads to another folder.
        paths.push(fixture.data.clone());
    }
    for path in paths {
        let opened = std::fs::File::open(&path).unwrap();
        let command = in_open_folder(&fixture, &opened, &["/bin/echo", "ran"]);
        let output = finish(command, &framed(&fixture.policy(&[1])));
        let (stdout, stderr) = said(&output);
        assert!(stdout.starts_with("fence:"), "{path:?}: {stdout} {stderr}");
        assert!(!output.status.success());
    }
}
