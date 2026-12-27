//! `goat2-sandbox-exec --vault-fence` as a host starts it.
//!
//! The fence needs a user namespace. Where the system blocks them (Ubuntu's AppArmor default), the launcher must
//! say so and start nothing, which [Fixture::run] then checks. [namespaces_work] decides with its own probe.
#![cfg(target_os = "linux")]

use std::ffi::OsString;
use std::io::{self, Read, Seek, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, symlink};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use goat2_sandbox::{
    FenceDataDir, FenceInputs, FenceUnavailable, VaultFencePolicy, prepare_terminal_folders,
};

#[path = "support/userns.rs"]
mod userns;
use userns::{namespaces_work, os};

const POLICY_FD: i32 = 3;
const STATUS_FD: i32 = 4;
/// An inherited descriptor the launcher was not told about.
const STRAY_FD: i32 = 9;
const PROBE: &str = "GOAT2_TEST_VAULT_FENCE_PORTS";

struct Fixture {
    _dir: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    runtime: PathBuf,
    /// Holds the launcher these tests start.
    install: PathBuf,
    /// The data folders as a host that starts now records them.
    recorded: Vec<FenceDataDir>,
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
        Self::with(name, |_| {})
    }

    /// `prepare` gets the empty home folder.
    fn with(name: &str, prepare: impl FnOnce(&Path)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap().join("home");
        std::fs::create_dir(&home).unwrap();
        prepare(&home);
        let data = home.join(name);
        let install = home.join("apps/goat");
        std::fs::create_dir_all(&install).unwrap();
        // A program of its own does the copying. Otherwise a child another test starts at this moment could
        // hold the new file open for writing, and the system refuses to start such a file.
        let copied = Command::new("cp")
            .arg(env!("CARGO_BIN_EXE_goat2-sandbox-exec"))
            .arg(install.join("goat2-sandbox-exec"))
            .status();
        assert!(copied.unwrap().success());
        write(&install.join("goat2-host"), "program");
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
        for file in [
            "worktrees/w1/file",
            "threads/t1/goat.jsonl",
            "threads/t1/artifacts/file",
            "threads/t2/file",
        ] {
            write(&data.join(file), "shown");
        }
        write(&runtime.join("systemd/private"), "canary");
        let bus = UnixListener::bind(runtime.join("bus")).unwrap();
        Self {
            recorded: FenceDataDir::record_all(&data, Some(&home)).unwrap(),
            _dir: dir,
            home,
            data,
            runtime,
            install,
            _bus: bus,
        }
    }

    fn policy(&self) -> VaultFencePolicy {
        self.policy_for_ports(&[1])
    }

    fn policy_for_ports(&self, host_ports: &[u16]) -> VaultFencePolicy {
        VaultFencePolicy::for_host(&FenceInputs {
            data_dirs: &self.recorded,
            install_paths: std::slice::from_ref(&self.install),
            host_program: &self.install.join("goat2-host"),
            terminal_folders: &prepare_terminal_folders(&self.home, Some(&self.runtime), None)
                .unwrap(),
            home: Some(&self.home),
            runtime_dir: Some(&self.runtime),
            state_home: None,
            session_bus_address: None,
            host_ports,
            thread_dir: Some(&self.data.join("threads/t1")),
            session_dirs: &[],
            session_read_only_dirs: &[],
            extra_hidden_sockets: &[],
            hidden_prefixes: &[],
            workspaces: &[],
            zdotdir: None,
            settings_paths: &[],
            tmux_tmpdir: None,
            display: None,
            wayland_display: None,
        })
        .unwrap()
    }

    /// Run a shell script behind the fence. None when this system blocks user namespaces: then the refusal
    /// was checked.
    fn run(&self, policy: &VaultFencePolicy, script: &str) -> Option<Ran> {
        self.start(policy, &["--", "/bin/sh", "-c", script], |command| {
            command.current_dir(self.data.join("worktrees/w1"));
        })
    }

    fn start(
        &self,
        policy: &VaultFencePolicy,
        args: &[&str],
        prepare: impl FnOnce(&mut Command),
    ) -> Option<Ran> {
        let ran = self.launch(&json(policy), args, prepare);
        if namespaces_work() {
            assert_eq!(ran.status, "exec\n", "{}", ran.stderr);
            return Some(ran);
        }
        assert_refused(&ran, FenceUnavailable::UserNamespaceBlocked);
        None
    }

    /// None of these shell lines may succeed behind the fence. Returns whether they ran.
    fn all_fail(&self, attacks: &[String]) -> bool {
        // Each line that succeeds prints its number.
        let script: String = attacks
            .iter()
            .enumerate()
            .map(|(i, attack)| format!("( {attack} ) >/dev/null 2>&1 && echo {i}\n"))
            .chain(["echo end\n".to_owned()])
            .collect();
        let Some(ran) = self.run(&self.policy(), &script) else {
            return false;
        };
        assert_eq!(ran.stdout, "end\n", "{attacks:#?}");
        true
    }

    fn launcher(&self, args: &[&str]) -> Command {
        launcher(&self.install.join("goat2-sandbox-exec"), args)
    }

    fn launch(&self, policy: &[u8], args: &[&str], prepare: impl FnOnce(&mut Command)) -> Ran {
        launch_with(policy, self.launcher(args), None, prepare)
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

fn launcher(program: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command
        .args(["--vault-fence", "--policy-fd", "3", "--status-fd", "4"])
        .args(args)
        .stdin(Stdio::null());
    command
}

fn launch_with(
    policy: &[u8],
    mut command: Command,
    stray: Option<i32>,
    prepare: impl FnOnce(&mut Command),
) -> Ran {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(policy).unwrap();
    file.rewind().unwrap();
    let (mut status, status_write) = io::pipe().unwrap();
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
    let run = |policy: &[u8]| fixture.launch(policy, &["--", "/bin/echo", "ran"], |_| {});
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

    // A policy that would let the agent replace the launcher.
    let mut unprotected = good.clone();
    unprotected.read_only_paths = vec![fixture.home.join("run")];
    let ran = run(&json(&unprotected));
    assert_refused(&ran, FenceUnavailable::Unsupported);
    assert!(ran.stderr.contains("writable"), "{}", ran.stderr);
    unprotected.read_only_paths.clear();
    assert_refused(&run(&json(&unprotected)), FenceUnavailable::Unsupported);

    // An earlier agent moved the data folder away and left an empty one.
    std::fs::rename(&fixture.data, fixture.home.join("away")).unwrap();
    std::fs::create_dir(&fixture.data).unwrap();
    assert_refused(&run(&json(&good)), FenceUnavailable::DataFolderChanged);
}

/// Needs no namespace: where they are blocked, the answer must name that and not the planted links.
#[test]
fn links_planted_at_unused_names_do_not_stop_a_session() {
    let fixture = Fixture::new();
    let release = fixture.home.join(".goat2-release");
    let socket = fixture.runtime.join("keyring");
    symlink("nowhere", &release).unwrap();
    symlink(&socket, &socket).unwrap();
    let mut attacks = Vec::new();
    for link in [&release, &socket] {
        let link = link.display();
        attacks.push(format!("readlink {link}"));
        attacks.push(format!("rm -f {link}"));
        attacks.push(format!("mv {link} {link}-moved"));
        attacks.push(format!("ln -sfn /tmp {link}"));
        attacks.push(format!("mkdir -p {link}/x"));
    }
    attacks.push(format!(
        "mv {runtime} {runtime}-moved",
        runtime = fixture.runtime.display()
    ));
    fixture.all_fail(&attacks);
    for link in [release, socket] {
        assert!(link.symlink_metadata().unwrap().is_symlink());
    }
}

/// SV-6A: `.local/state/herdr-core` is a required terminal folder, so a symlink planted there must
/// be refused rather than silently accepted.
#[test]
fn link_planted_at_required_terminal_folder_is_refused() {
    let fixture = Fixture::new();
    let required = fixture.home.join(".local/state/herdr-core");
    std::fs::create_dir_all(required.parent().unwrap()).unwrap();
    symlink(&required, &required).unwrap();
    let err = prepare_terminal_folders(&fixture.home, Some(&fixture.runtime), None).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "{err}");
}

/// Reads its own state and tries one closed and one open port. Not a test of its own.
#[test]
#[ignore = "started by the_launcher_leaves_every_kernel_layer_in_place"]
fn probe() {
    let Ok(ports) = std::env::var(PROBE) else {
        return;
    };
    for line in std::fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
    {
        if let Some((name, value)) = line.split_once(':') {
            println!("\nprobe {name}={}", value.trim());
        }
    }
    for (i, port) in ports.split(' ').enumerate() {
        let answer = match TcpStream::connect((Ipv4Addr::LOCALHOST, port.parse().unwrap())) {
            Ok(_) => "ok".to_owned(),
            Err(err) => err.raw_os_error().unwrap().to_string(),
        };
        println!("\nprobe port{i}={answer}");
    }
}

fn probe_answer<'a>(stdout: &'a str, name: &str) -> &'a str {
    stdout
        .lines()
        .find_map(|line| {
            line.strip_prefix("probe ")?
                .strip_prefix(name)?
                .strip_prefix('=')
        })
        .unwrap_or_else(|| panic!("no answer for {name}: {stdout}"))
}

#[test]
fn the_launcher_leaves_every_kernel_layer_in_place() {
    let listeners = [(); 3].map(|()| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap());
    let ports = [0, 1, 2].map(|i| listeners[i].local_addr().unwrap().port());
    let input = ports.map(|port| port.to_string()).join(" ");
    let own = std::env::current_exe().unwrap();
    let args = [
        "--exact",
        "probe",
        "--ignored",
        "--nocapture",
        "--test-threads=1",
    ];

    let control = Command::new(&own)
        .args(args)
        .env(PROBE, &input)
        .output()
        .unwrap();
    let control = String::from_utf8(control.stdout).unwrap();
    for port in ["port0", "port1", "port2"] {
        assert_eq!(probe_answer(&control, port), "ok", "unfenced {port}");
    }

    let fixture = Fixture::new();
    let command: Vec<&str> = ["--", own.to_str().unwrap()]
        .into_iter()
        .chain(args)
        .collect();
    let fenced = fixture.start(
        &fixture.policy_for_ports(&ports[..2]),
        &command,
        |command| {
            command.env(PROBE, &input).current_dir(&fixture.home);
        },
    );
    let Some(fenced) = fenced else {
        return;
    };
    assert!(fenced.success, "{}{}", fenced.stdout, fenced.stderr);
    let answer = |name| probe_answer(&fenced.stdout, name);
    assert_eq!(answer("Seccomp"), "2");
    // In a container another filter can be there already.
    let filters = |text: &str| -> u32 { probe_answer(text, "Seccomp_filters").parse().unwrap() };
    assert_eq!(filters(&fenced.stdout), filters(&control) + 1);
    assert_eq!(answer("NoNewPrivs"), "1");
    for set in ["CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"] {
        assert_eq!(answer(set).trim_start_matches('0'), "", "{set}");
    }
    let refused = libc::EACCES.to_string();
    assert_eq!(
        ["port0", "port1", "port2"].map(answer),
        [&*refused, &refused, "ok"]
    );
}

/// H2 of the review: where the data folder is decides what the next session hides.
#[test]
fn a_linked_data_folder_cannot_be_moved_from_under_its_cover() {
    let fixture = Fixture::with(".goat2", |home| {
        std::fs::create_dir_all(home.join("disk/a/goat")).unwrap();
        symlink("disk", home.join("to-disk")).unwrap();
        symlink("to-disk/a/goat", home.join(".goat2")).unwrap();
    });
    let home = fixture.home.display();
    let mut attacks = vec![
        format!("cat {home}/.goat2/settings.json"),
        format!("cat {home}/disk/a/goat/settings.json"),
        format!("ln -sfn {home}/run {home}/.goat2"),
        format!("mkdir {home}/new && mv -T {home}/new {home}/.goat2"),
    ];
    for path in [".goat2", "to-disk", "disk", "disk/a", "disk/a/goat"] {
        // To a name beside it: elsewhere is another mount for mv, which then copies and deletes.
        attacks.push(format!("mv {home}/{path} {home}/{path}-moved"));
        attacks.push(format!("rm -f {home}/{path}"));
        attacks.push(format!("rmdir {home}/{path}"));
    }
    if fixture.all_fail(&attacks) {
        // The next session still gets its fence, and other work beside these folders goes on.
        let work = format!("mkdir {home}/disk/b && mv {home}/disk/b {home}/disk/c && echo done");
        let ran = fixture.run(&fixture.policy(), &work).unwrap();
        assert_eq!(ran.stdout, "done\n", "{}", ran.stderr);
    }
}

#[test]
fn the_installed_programs_cannot_be_changed_or_replaced() {
    let fixture = Fixture::new();
    let host = fixture.install.join("goat2-host");
    write(&host, "host");
    let (home, install) = (fixture.home.display(), fixture.install.display());
    let mut attacks = vec![
        format!("touch {install}/new"),
        format!("mv {install} {install}-moved"),
        format!("mv {home}/apps {home}/apps-moved"),
        format!("mount -o remount,rw {install}"),
        format!("umount {install}"),
    ];
    for name in ["goat2-host", "goat2-sandbox-exec"] {
        attacks.extend([
            format!("echo x >> {install}/{name}"),
            format!("cp /bin/true {install}/{name}"),
            format!("rm -f {install}/{name}"),
            format!("mv {install}/{name} {install}/moved"),
            format!("chmod 777 {install}/{name}"),
            format!("ln {install}/{name} {home}/linked && echo x >> {home}/linked"),
        ]);
    }
    if fixture.all_fail(&attacks) {
        let work = format!(
            "cat {host} && echo x > {home}/apps/other && echo ' ok'",
            host = host.display()
        );
        let ran = fixture.run(&fixture.policy(), &work).unwrap();
        assert_eq!(ran.stdout, "host ok\n", "{}", ran.stderr);
    }
    assert_eq!(std::fs::read_to_string(host).unwrap(), "host");
}

#[test]
fn an_agent_cannot_forge_its_own_thread() {
    let fixture = Fixture::new();
    let thread = fixture.data.join("threads/t1");
    write(&thread.join("card.json"), "shown");
    std::fs::create_dir(thread.join("blobs")).unwrap();
    let t1 = thread.display();
    let mut attacks = vec![
        format!("touch {t1}/new"),
        format!("touch {t1}/blobs/new"),
        format!("mv {t1}/artifacts {t1}/moved"),
        format!("mv {t1} {t1}-moved"),
    ];
    for name in ["goat.jsonl", "card.json"] {
        attacks.extend([
            format!("echo x >> {t1}/{name}"),
            format!("rm -f {t1}/{name}"),
            format!("ln -sf /etc/hostname {t1}/{name}"),
            format!("cp file {t1}/artifacts/f && mv -f {t1}/artifacts/f {t1}/{name}"),
        ]);
    }
    fixture.all_fail(&attacks);
    for name in ["goat.jsonl", "card.json"] {
        assert_eq!(std::fs::read_to_string(thread.join(name)).unwrap(), "shown");
    }
}

#[test]
fn a_read_only_folder_behind_a_link_cannot_be_changed() {
    let fixture = Fixture::with(".goat2", |home| {
        for (name, file) in [("skills", "guide"), ("threads", "t1/old")] {
            write(&home.join("disk").join(name).join(file), "shown");
            std::fs::create_dir_all(home.join(".goat2")).unwrap();
            symlink(home.join("disk").join(name), home.join(".goat2").join(name)).unwrap();
        }
    });
    let (home, data) = (fixture.home.display(), fixture.data.display());
    let attacks: Vec<String> = [
        format!("echo x > {data}/skills/guide"),
        format!("echo x > {home}/disk/skills/guide"),
        format!("touch {home}/disk/skills/new"),
        format!("mv {home}/disk/skills {home}/disk/moved"),
        format!("mv {home}/disk {home}/disk-moved"),
        format!("echo x > {home}/disk/threads/t1/goat.jsonl"),
    ]
    .into();
    if fixture.all_fail(&attacks) {
        let work = format!(
            "cat {data}/skills/guide && echo new > {data}/threads/t1/artifacts/made && echo ' ok'"
        );
        let ran = fixture.run(&fixture.policy(), &work).unwrap();
        assert_eq!(ran.stdout, "shown ok\n", "{}", ran.stderr);
    }
}

#[test]
fn check_only_answers_whether_this_system_gives_the_fence() {
    let fixture = Fixture::new();
    let ran = fixture.launch(&json(&fixture.policy()), &["--check-only"], |command| {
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
    let own = Path::new(env!("CARGO_BIN_EXE_goat2-sandbox-exec"));
    let mut command = launcher(own, &["--check-only"]);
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
        // discipline-allow: test-wall-clock bound of a wait for the launcher's own first step
        assert!(Instant::now() < deadline, "the launcher stayed dumpable");
        // discipline-allow: test-fixed-sleep pause of a bounded poll, the kernel sends no event for this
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
            "echo x > ../../threads/t1/goat.jsonl".to_owned(),
            format!("mv {data} {data}-moved"),
            format!("umount {data}"),
            format!("unshare -Urm umount {data}"),
            format!("cat /proc/{}/environ", std::process::id()),
            format!("ls /proc/{}/root/", std::process::id()),
        ];
        if !fixture.all_fail(&attacks) {
            continue;
        }

        let work = format!(
            "cat file ../../threads/t1/goat.jsonl ../../threads/t2/file && echo new > made \
             && echo new > ../../threads/t1/artifacts/made && ls -A {data} && pwd"
        );
        let ran = fixture.run(&fixture.policy(), &work).unwrap();
        assert_eq!(
            ran.stdout,
            format!("shownshownshownthreads\nworktrees\n{data}/worktrees/w1\n"),
            "{}",
            ran.stderr
        );
        for made in ["worktrees/w1/made", "threads/t1/artifacts/made"] {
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
        fixture.launcher(&["--", "/bin/sh", "-c", script]),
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
                // discipline-allow: test-fixed-sleep pause of a bounded poll for the file the program writes at its start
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
    let in_hidden = fixture.launch(&policy, &["--", "/bin/echo", "ran"], |command| {
        command.current_dir(&hidden);
    });
    let hidden_program = fixture.launch(&policy, &["--"], |command| {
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

fn c_path(path: &Path) -> std::ffi::CString {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap()
}

/// Start the command in a namespace of its own, where the first folder of each pair is mounted at the second as well.
fn mount_again(command: &mut Command, mounts: &[(PathBuf, PathBuf)]) {
    let mounts: Vec<_> = (mounts.iter())
        .map(|(from, to)| (c_path(from), c_path(to)))
        .collect();
    // SAFETY: infallible queries.
    let map = format!("{0} {0} 1", unsafe { libc::geteuid() });
    // SAFETY: only syscalls on memory allocated before the fork.
    unsafe {
        command.pre_exec(move || {
            userns::enter_user_namespace(&map)?;
            for (from, to) in &mounts {
                os(libc::mount(
                    from.as_ptr(),
                    to.as_ptr(),
                    std::ptr::null(),
                    libc::MS_BIND | libc::MS_REC,
                    std::ptr::null(),
                ))?;
            }
            Ok(())
        });
    }
}

#[test]
fn a_data_folder_that_is_mounted_a_second_time_is_hidden_there_too() {
    let fixture = Fixture::new();
    let home = &fixture.home;
    // The name has a space and a newline, which the kernel escapes in its table.
    let (disk, claude, work, install) = (
        home.with_file_name("a disk\nagain"),
        home.join("claude"),
        home.join("work"),
        home.join("install"),
    );
    for dir in [&disk, &claude, &work, &install] {
        std::fs::create_dir(dir).unwrap();
    }
    let mounts = [
        (home.clone(), disk.clone()),
        (fixture.data.join("claude-home"), claude.clone()),
        (fixture.data.join("worktrees"), work.clone()),
        (fixture.install.clone(), install.clone()),
    ];
    let reads = format!(
        "cat '{disk}/.goat2/settings.json' '{disk}/.goat2/secrets/a.bin' '{disk}/run/systemd/private' \
         '{claude}/.credentials.json'",
        disk = disk.display(),
        claude = claude.display(),
    );
    let script = format!(
        "{reads}\necho bad > '{install}/goat2-host'\necho bad > '{disk}/apps/goat/goat2-host'\n\
         echo bad > '{disk}/.goat2/threads/t1/goat.jsonl'\n\
         cat {work}/w1/file\necho ' end'",
        disk = disk.display(),
        work = work.display(),
        install = install.display(),
    );
    if namespaces_work() {
        // Without the fence each of them can be read there.
        let mut control = Command::new("/bin/sh");
        control.args(["-c", &reads]);
        mount_again(&mut control, &mounts);
        let output = control.output().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "canarycanarycanarycanary",
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let ran = fixture.start(
        &fixture.policy(),
        &["--", "/bin/sh", "-c", &script],
        |command| {
            command.current_dir(fixture.data.join("worktrees/w1"));
            if namespaces_work() {
                mount_again(command, &mounts);
            }
        },
    );
    if let Some(ran) = ran {
        assert_eq!(ran.stdout, "shown end\n", "{}", ran.stderr);
    }
    let host = fixture.install.join("goat2-host");
    assert_eq!(std::fs::read_to_string(host).unwrap(), "program");
}

#[test]
fn a_session_that_works_below_the_second_name_is_refused() {
    let fixture = Fixture::new();
    if !namespaces_work() {
        return;
    }
    let disk = fixture.home.with_file_name("disk");
    std::fs::create_dir(&disk).unwrap();
    let work = c_path(&disk.join(".goat2/worktrees/w1"));
    let ran = fixture.launch(
        &json(&fixture.policy()),
        &["--", "/bin/echo", "ran"],
        |command| {
            mount_again(command, &[(fixture.home.clone(), disk.clone())]);
            // After the mount: the folder does not exist before.
            // SAFETY: a syscall on memory allocated before the fork.
            unsafe { command.pre_exec(move || os(libc::chdir(work.as_ptr()))) };
        },
    );
    assert_refused(&ran, FenceUnavailable::SecondMount);
}

/// Not every machine has these sockets and devices. In a namespace of its own this test puts its files at the real
/// places, and it mounts the whole disk a second time beside many other mounts, as a container service does.
#[test]
fn system_places_are_covered_on_a_machine_with_many_mounts() {
    let fixture = Fixture::new();
    if !namespaces_work() {
        return;
    }
    let base = fixture.home.parent().unwrap();
    let (dev, run, disk) = (base.join("dev"), base.join("run"), base.join("disk"));
    write(&dev.join("null"), "");
    write(&dev.join("uinput"), "canary");
    write(&run.join("containerd/containerd.sock"), "canary");
    write(&run.join("podman/podman.sock"), "canary");
    let _docker = UnixListener::bind(run.join("docker.sock")).unwrap();
    std::fs::create_dir(&disk).unwrap();
    let mut mounts = vec![
        (PathBuf::from("/dev/null"), dev.join("null")),
        (dev.clone(), "/dev".into()),
        (run.clone(), "/run".into()),
    ];
    for i in 0..150 {
        let again = fixture.home.join(format!("many/{i}"));
        std::fs::create_dir_all(&again).unwrap();
        mounts.push((fixture.data.join("worktrees"), again));
    }
    mounts.push(("/".into(), disk.clone()));

    let mut reads: Vec<String> = Vec::new();
    // The real place, where the files come from, and both on the second disk.
    let second = |path: &Path| disk.join(path.strip_prefix("/").unwrap());
    for (place, source) in [(Path::new("/dev"), &dev), (Path::new("/run"), &run)] {
        for dir in [place.into(), source.clone(), second(place), second(source)] {
            let dir = dir.display();
            if place.ends_with("dev") {
                reads.push(format!("grep -q canary {dir}/uinput"));
            } else {
                reads.push(format!("grep -q canary {dir}/containerd/containerd.sock"));
                reads.push(format!("grep -q canary {dir}/podman/podman.sock"));
                reads.push(format!("test -S {dir}/docker.sock"));
            }
        }
    }
    reads.push(format!(
        "grep -q canary {}/settings.json",
        second(&fixture.data).display()
    ));
    let script = |lines: &[String]| -> String {
        (lines.iter().enumerate())
            .map(|(i, line)| format!("( {line} ) 2>/dev/null && echo {i}\n"))
            .chain(["cat file; echo ' end'\n".to_owned()])
            .collect()
    };
    let work = fixture.data.join("worktrees/w1");

    let mut control = Command::new("/bin/sh");
    control.args(["-c", &script(&reads)]).current_dir(&work);
    mount_again(&mut control, &mounts);
    let output = control.output().unwrap();
    let all: String = (0..reads.len()).map(|i| format!("{i}\n")).collect();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{all}shown end\n"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let args = ["--", "/bin/sh", "-c", &script(&reads)];
    let ran = fixture.start(&fixture.policy(), &args, |command| {
        command.current_dir(&work);
        mount_again(command, &mounts);
    });
    let ran = ran.unwrap();
    assert_eq!(ran.stdout, "shown end\n", "{reads:#?}{}", ran.stderr);
}

/// A missing startup file can still be created on Linux, which is a documented limit.
#[test]
fn startup_files_cannot_be_changed() {
    let fixture = Fixture::with(".goat2", |home| {
        write(&home.join(".zshrc"), "mine");
        write(&home.join("dotfiles/profile"), "mine");
        symlink("dotfiles/profile", home.join(".profile")).unwrap();
        write(&home.join(".config/systemd/user/a.service"), "mine");
    });
    let home = fixture.home.display();
    let mut attacks = vec![
        format!("echo bad >> {home}/dotfiles/profile"),
        format!("mv {home}/dotfiles {home}/away"),
        format!("touch {home}/.config/systemd/user/b.service"),
        format!("mv {home}/.config {home}/away"),
    ];
    for name in [".zshrc", ".profile"] {
        attacks.extend([
            format!("echo bad >> {home}/{name}"),
            format!("rm -f {home}/{name}"),
            format!("mv {home}/{name} {home}/moved"),
            format!("ln -sfn /etc/hostname {home}/{name}"),
        ]);
    }
    if fixture.all_fail(&attacks) {
        let work =
            format!("cat {home}/.zshrc {home}/.profile && echo x > {home}/.npmrc && echo ' ok'");
        let ran = fixture.run(&fixture.policy(), &work).unwrap();
        assert_eq!(ran.stdout, "minemine ok\n", "{}", ran.stderr);
    }
}

#[test]
fn display_and_container_sockets_cannot_be_reached() {
    let fixture = Fixture::new();
    let sockets = [
        fixture.runtime.join("wayland-0"),
        fixture.runtime.join("docker.sock"),
        fixture.home.join(".docker/run/docker.sock"),
    ];
    let _listeners = sockets.each_ref().map(|path| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        UnixListener::bind(path).unwrap()
    });
    let attacks = sockets.map(|path| format!("test -S {}", path.display()));
    fixture.all_fail(&attacks);
}
