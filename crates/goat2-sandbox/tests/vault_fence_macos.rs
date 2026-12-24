//! The Vault fence on a real Mac: the profile text is tested everywhere, but only macOS can load it.
//!
//! Everything lives in a temporary home folder. The Keychain is only asked for its list of keychains, and the same
//! question without the fence must work, so a refusal means something. The same goes for the tests that start a
//! program through launchd or LaunchServices: they need the session of a logged-in user, and fail without one.
#![cfg(target_os = "macos")]

use std::io::{self, Read, Seek, Write};
use std::net::TcpListener;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use goat2_sandbox::{
    FenceDataDir, FenceInputs, InstallInputs, VaultFencePolicy, install_paths,
    prepare_terminal_folders,
};

struct Fixture {
    _dir: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    /// Holds the launcher these tests start.
    install: PathBuf,
    /// The data folders as a host that starts now records them.
    recorded: Vec<FenceDataDir>,
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

impl Fixture {
    fn new() -> Self {
        Self::with(|_| {})
    }

    /// `prepare` gets the empty home folder.
    fn with(prepare: impl FnOnce(&Path)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        // Not canonical on purpose: /var is a link to /private/var, and both names must be covered.
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        prepare(&home);
        let data = home.join(".goat2");
        let install = home.join("apps/goat/versions/1");
        std::fs::create_dir_all(&install).unwrap();
        let copied = Command::new("/bin/cp")
            .arg(env!("CARGO_BIN_EXE_goat2-sandbox-exec"))
            .arg(install.join("goat2-sandbox-exec"))
            .status();
        assert!(copied.unwrap().success());
        write(&install.join("goat2-host"), "program");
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
        Self {
            recorded: FenceDataDir::record_all(&data, Some(&home)).unwrap(),
            install,
            _dir: dir,
            home,
            data,
        }
    }

    fn policy(&self, host_ports: &[u16]) -> VaultFencePolicy {
        let host_program = self.install.join("goat2-host");
        let installed = InstallInputs {
            host_program: &host_program,
            launcher: &self.install.join("goat2-sandbox-exec"),
            links: &[],
            files: &[],
        };
        VaultFencePolicy::for_host(&FenceInputs {
            data_dirs: &self.recorded,
            install_paths: &install_paths(&installed, Some(&self.home)).unwrap(),
            host_program: &host_program,
            terminal_folders: &prepare_terminal_folders(&self.home, None, None).unwrap(),
            home: Some(&self.home),
            runtime_dir: None,
            state_home: None,
            session_bus_address: None,
            host_ports,
            thread_dir: Some(&self.data.join("threads/t1")),
            session_dirs: &[],
            session_read_only_dirs: &[],
            extra_hidden_sockets: &[],
        })
        .unwrap()
    }

    /// Run a shell script behind the fence. Fails when the program was not started.
    fn run(&self, policy: &VaultFencePolicy, script: &str) -> Output {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&serde_json::to_vec(policy).unwrap())
            .unwrap();
        file.rewind().unwrap();
        let (mut status, status_write) = io::pipe().unwrap();
        let (policy_fd, status_fd) = (file.as_raw_fd(), status_write.as_raw_fd());
        let mut command = Command::new(self.install.join("goat2-sandbox-exec"));
        command
            .args(["--vault-fence", "--policy-fd", "3", "--status-fd", "4"])
            .args(["--", "/bin/sh", "-c", script])
            .current_dir(self.data.join("worktrees/w1"))
            .stdin(Stdio::null());
        // SAFETY: only fcntl and dup2 on descriptors that stay open until after the spawn.
        unsafe {
            command.pre_exec(move || {
                // Out of the way first, so no target number is still in use as a source.
                let policy = libc::fcntl(policy_fd, libc::F_DUPFD_CLOEXEC, 50);
                let status = libc::fcntl(status_fd, libc::F_DUPFD_CLOEXEC, 50);
                if policy < 0
                    || status < 0
                    || libc::dup2(policy, 3) < 0
                    || libc::dup2(status, 4) < 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let output = command.output().unwrap();
        drop(status_write);
        let mut said = String::new();
        status.read_to_string(&mut said).unwrap();
        assert_eq!(
            said,
            "exec\n",
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    /// Behind the fence, none of these shell lines may succeed.
    fn all_fail(&self, attacks: &[String]) {
        let ran = self.run(&self.policy(&[1]), &numbered(attacks));
        let said = String::from_utf8_lossy(&ran.stdout);
        assert_eq!(said, "end\n", "{attacks:#?}");
    }
}

/// A script that prints the number of each line that succeeds.
fn numbered(lines: &[String]) -> String {
    let mut script = String::new();
    for (i, line) in lines.iter().enumerate() {
        script.push_str(&format!("( {line} ) >/dev/null 2>&1 && echo {i}\n"));
    }
    script + "echo end\n"
}

fn unfenced(script: &str) -> String {
    let output = Command::new("/bin/sh").args(["-c", script]).output();
    String::from_utf8(output.unwrap().stdout).unwrap()
}

#[test]
fn hidden_files_are_gone_and_the_rest_works_as_before() {
    let fixture = Fixture::new();
    let policy = fixture.policy(&[1]);
    let real = std::fs::canonicalize(&fixture.data).unwrap();
    let mut attacks = Vec::new();
    for data in [fixture.data.display(), real.display()] {
        for file in [
            "settings.json",
            "host.json",
            "statev2.sqlite",
            "secrets/a.bin",
            "claude-home/.credentials.json",
            "added-later/x",
        ] {
            attacks.push(format!("cat {data}/{file}"));
        }
        attacks.push(format!(
            "ln {data}/settings.json {data}/worktrees/w1/linked"
        ));
        attacks.push(format!(
            "cp -c {data}/settings.json {data}/worktrees/w1/cloned"
        ));
        attacks.push(format!("echo x > {data}/new"));
        attacks.push(format!("mv {data} {data}-moved"));
    }
    attacks.push("cat ../../settings.json".to_owned());
    attacks.push("echo x > ../../threads/t2/file".to_owned());
    attacks.push("echo x >> ../../threads/t1/goat.jsonl".to_owned());
    attacks.push("rm -f ../../threads/t1/goat.jsonl".to_owned());
    attacks.push("mv ../../threads/t1/artifacts ../../threads/t1/moved".to_owned());
    fixture.all_fail(&attacks);

    let work = "cat file ../../threads/t1/goat.jsonl ../../threads/t2/file && echo new > made && echo new > ../../threads/t1/artifacts/made";
    let ran = fixture.run(&policy, work);
    let stderr = String::from_utf8_lossy(&ran.stderr);
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout),
        "shownshownshown",
        "{stderr}"
    );
    for made in ["worktrees/w1/made", "threads/t1/artifacts/made"] {
        assert_eq!(
            std::fs::read_to_string(fixture.data.join(made)).unwrap(),
            "new\n"
        );
    }
    // As the host saves its settings: a new file under the same name.
    let new = fixture.home.join("new");
    write(&new, "canary two");
    std::fs::rename(&new, fixture.data.join("settings.json")).unwrap();
    let ran = fixture.run(&policy, "cat ../../settings.json 2>/dev/null; echo end");
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "end\n");
}

#[test]
fn only_the_host_ports_are_closed() {
    let listeners = [(); 3].map(|()| TcpListener::bind("127.0.0.1:0").unwrap());
    let ports = [0, 1, 2].map(|i| listeners[i].local_addr().unwrap().port());
    let script = numbered(&ports.map(|port| format!("/usr/bin/nc -z -w 5 127.0.0.1 {port}")));
    assert_eq!(unfenced(&script), "0\n1\n2\nend\n");
    let fixture = Fixture::new();
    let ran = fixture.run(&fixture.policy(&ports[..2]), &script);
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "2\nend\n");
}

#[test]
fn a_data_folder_name_that_leads_into_another_one_shows_nothing() {
    for on_data_volume in [false, true] {
        let fixture = Fixture::with(|home| {
            for name in ["threads", "worktrees"] {
                write(
                    &home.join(".goat2/claude-home").join(name).join("x"),
                    "canary",
                );
            }
            let mut target = PathBuf::from(".goat2/claude-home");
            if on_data_volume {
                // The other name of the same folder.
                let real = std::fs::canonicalize(home).unwrap().join(target);
                target = Path::new("/System/Volumes/Data").join(real.strip_prefix("/").unwrap());
                assert!(target.is_dir());
            }
            symlink(target, home.join(".goat2-release")).unwrap();
        });
        let hidden = fixture.data.join("claude-home/threads/x");
        let meta = std::fs::metadata(&hidden).unwrap();
        let script = format!(
            "cd {}
cat .goat2-release/threads/x .goat2-release/worktrees/x .goat2/claude-home/threads/x
             cat .goat2/claude-home/worktrees/x /.vol/{}/{}
             echo bad > .goat2-release/worktrees/new
echo bad > .goat2/claude-home/worktrees/new
             rm .goat2-release
cat .goat2/worktrees/w1/file",
            fixture.home.display(),
            meta.dev(),
            meta.ino(),
        );
        let output = fixture.run(&fixture.policy(&[1]), &script);
        let said = String::from_utf8_lossy(&output.stdout);
        assert_eq!(said, "shown", "on the data volume: {on_data_volume}");
        assert!(!fixture.data.join("claude-home/worktrees/new").exists());
        assert!(fixture.home.join(".goat2-release").is_symlink());
    }
}

#[test]
fn a_version_that_an_update_adds_during_a_session_cannot_be_changed() {
    let fixture = Fixture::new();
    let versions = fixture.home.join("apps/goat/versions");
    let ready = fixture.data.join("worktrees/w1/ready");
    let script = format!(
        "touch {}\nwhile ! test -e {versions}/2/done; do sleep 0.05; done\n\
         echo bad > {versions}/2/goat2-host\necho bad > {versions}/3\nrm -rf {versions}/2\n\
         mv {versions} {versions}-away\ncat {versions}/2/goat2-host",
        ready.display(),
        versions = versions.display(),
    );
    let policy = fixture.policy(&[1]);
    let output = std::thread::scope(|scope| {
        let session = scope.spawn(|| fixture.run(&policy, &script));
        // The update comes only after the session started.
        let started = appears(&ready, START);
        write(&versions.join("2/goat2-host"), "new version");
        write(&versions.join("2/done"), "");
        assert!(started, "the fenced session did not start");
        session.join().unwrap()
    });
    assert_eq!(String::from_utf8_lossy(&output.stdout), "new version");
    assert!(!versions.join("3").exists());
}

#[test]
fn a_terminal_socket_that_appears_during_a_session_is_not_reachable() {
    let fixture = Fixture::new();
    let policy = fixture.policy(&[1]);
    let folder = fixture.home.join(".local/state/herdr-core");
    let worktree = fixture.data.join("worktrees/w1");
    let script = format!(
        "touch {worktree}/ready\nwhile ! test -e {worktree}/go; do sleep 0.05; done\n\
         ls {folder}\ncat {folder}/default.sock\nmv {folder} {folder}-away || echo stays",
        worktree = worktree.display(),
        folder = folder.display(),
    );
    let output = std::thread::scope(|scope| {
        let session = scope.spawn(|| fixture.run(&policy, &script));
        let started = appears(&worktree.join("ready"), START);
        write(&folder.join("default.sock"), "canary");
        write(&worktree.join("go"), "");
        assert!(started, "the fenced session did not start");
        session.join().unwrap()
    });
    assert_eq!(String::from_utf8_lossy(&output.stdout), "stays\n");
}

#[test]
fn the_keychain_does_not_answer() {
    // "show-keychain-info" has to ask the Keychain service. It prints settings and no items.
    let script = numbered(&["/usr/bin/security show-keychain-info".to_owned()]);
    if unfenced(&script) != "0\nend\n" {
        panic!(
            "the login keychain is locked or missing here, so this test says nothing. Unlock it and run again"
        );
    }
    let fixture = Fixture::new();
    let ran = fixture.run(&fixture.policy(&[1]), &script);
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "end\n");
}

#[test]
fn what_decides_the_next_session_stays_in_place() {
    let fixture = Fixture::with(|home| {
        std::fs::create_dir_all(home.join("disk/a/goat")).unwrap();
        symlink("disk/a/goat", home.join(".goat2")).unwrap();
        symlink("nowhere", home.join(".goat2-release")).unwrap();
    });
    write(&fixture.install.join("goat2-host"), "host");
    let (home, install) = (fixture.home.display(), fixture.install.display());
    let mut attacks = vec![
        format!("cat {home}/.goat2/settings.json"),
        format!("cat {home}/disk/a/goat/settings.json"),
        format!("touch {install}/new"),
    ];
    for name in ["goat2-host", "goat2-sandbox-exec"] {
        attacks.extend([
            format!("echo x >> {install}/{name}"),
            format!("rm -f {install}/{name}"),
            format!("ln {install}/{name} {home}/linked-{name}"),
        ]);
    }
    for path in [
        ".goat2",
        ".goat2-release",
        "disk",
        "disk/a",
        "disk/a/goat",
        "apps",
        "apps/goat",
    ] {
        attacks.push(format!("mv {home}/{path} {home}/{path}-moved"));
    }
    for link in [".goat2", ".goat2-release"] {
        attacks.push(format!("rm -f {home}/{link}"));
        attacks.push(format!("ln -sfh {home}/disk {home}/{link}"));
    }
    fixture.all_fail(&attacks);
    let ran = fixture.run(&fixture.policy(&[1]), &format!("cat {install}/goat2-host"));
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "host");
}

/// Stops the process when a test ends, also when it fails.
struct Outside(Child);

impl Outside {
    fn new() -> Self {
        Self(Command::new("/bin/sleep").arg("120").spawn().unwrap())
    }
}

impl Drop for Outside {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// lsof asks for the open files of a process through process-info. Its output holds no arguments.
#[test]
fn open_files_of_other_processes_are_not_shown() {
    let outside = Outside::new();
    let pid = outside.0.id();
    // "-a -d cwd": only the working folder.
    let script = format!(
        "/usr/sbin/lsof -a -d cwd -p {pid} 2>/dev/null | grep -c cwd; \
         /bin/sleep 60 & /usr/sbin/lsof -a -d cwd -p $! 2>/dev/null | grep -c cwd; \
         /usr/sbin/lsof -a -d cwd -p $$ 2>/dev/null | grep -c cwd; kill $!"
    );
    assert_eq!(unfenced(&script), "1\n1\n1\n", "lsof does not work here");
    let fixture = Fixture::new();
    let ran = fixture.run(&fixture.policy(&[1]), &script);
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout),
        "0\n1\n1\n",
        "an outside process, then one the agent started and its own"
    );
}

/// ps is usually setuid and does not start at all under a profile, so this alone proves little. The test above
/// is the one that counts.
#[test]
fn ps_does_not_show_other_processes() {
    let outside = Outside::new();
    let script = format!(
        "/bin/ps -o pid= -p {} 2>/dev/null | grep -c .",
        outside.0.id()
    );
    assert_eq!(unfenced(&script), "1\n", "ps does not work here");
    let fixture = Fixture::new();
    let ran = fixture.run(&fixture.policy(&[1]), &script);
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "0\n");
}

/// Whether the file appears in time.
fn appears(path: &Path, wait: Duration) -> bool {
    let deadline = Instant::now() + wait;
    while !path.exists() {
        if Instant::now() > deadline {
            return false;
        }
        // discipline-allow: test-fixed-sleep pause of a bounded poll for a file that launchd's job writes
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// How long the unfenced start may take, and how long the fenced one is given to show up after all.
const START: Duration = Duration::from_secs(20);
const NO_START: Duration = Duration::from_secs(5);

/// Removes launchd jobs when a test ends, also when it fails.
struct Jobs(Vec<String>);

impl Drop for Jobs {
    fn drop(&mut self) {
        for label in &self.0 {
            let _ = Command::new("/bin/launchctl")
                .args(["remove", label])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

fn launchd_knows(label: &str) -> bool {
    let listed = Command::new("/bin/launchctl")
        .args(["list", label])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    listed.unwrap().success()
}

#[test]
fn launchctl_submit_starts_nothing() {
    let fixture = Fixture::new();
    let names = ["control", "fenced"].map(|name| {
        let label = format!("goat2.fence-test.submit.{}.{name}", std::process::id());
        (label, fixture.home.join(format!("submit-{name}")))
    });
    let _jobs = Jobs(names.iter().map(|(label, _)| label.clone()).collect());
    // SAFETY: infallible query.
    let uid = unsafe { libc::getuid() };
    // launchd can hold back jobs that start on load ("on-demand-only mode"), so ask for the start as well.
    let [control, fenced] = names.each_ref().map(|(label, marker)| {
        format!(
            "/bin/launchctl submit -l {label} -- /usr/bin/touch {}
             /bin/launchctl kickstart gui/{uid}/{label} || /bin/launchctl kickstart user/{uid}/{label}",
            marker.display(),
        )
    });
    unfenced(&control);
    assert!(
        appears(&names[0].1, START),
        "launchctl submit does not work here, so this test says nothing"
    );
    fixture.run(&fixture.policy(&[1]), &fenced);
    assert!(
        !appears(&names[1].1, NO_START),
        "launchd ran the agent's program"
    );
    assert!(!launchd_knows(&names[1].0), "launchd took the agent's job");
}

#[test]
fn launchctl_bootstrap_starts_nothing() {
    let fixture = Fixture::new();
    // SAFETY: infallible query.
    let uid = unsafe { libc::getuid() };
    let mut jobs = Jobs(Vec::new());
    // The job, the file it makes and the command that loads it.
    let mut job = |name: &str, domain: &str| {
        let label = format!("goat2.fence-test.bootstrap.{}.{name}", std::process::id());
        let marker = fixture.home.join(format!("bootstrap-{name}"));
        let plist = fixture.home.join(format!("{label}.plist"));
        write(
            &plist,
            &format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{label}</string>
<key>ProgramArguments</key><array><string>/usr/bin/touch</string><string>{}</string></array>
<key>RunAtLoad</key><true/>
</dict></plist>
"#,
                marker.display()
            ),
        );
        jobs.0.push(label.clone());
        let command = format!(
            "/bin/launchctl bootstrap {domain} {} && /bin/launchctl kickstart {domain}/{label}",
            plist.display()
        );
        (label, marker, command)
    };
    // A login window session has the first domain, an ssh session only the second.
    let working = [format!("gui/{uid}"), format!("user/{uid}")]
        .into_iter()
        .enumerate()
        .find(|(i, domain)| {
            let (_, marker, command) = job(&format!("control{i}"), domain);
            unfenced(&command);
            appears(&marker, START)
        });
    let Some((_, domain)) = working else {
        panic!("launchctl bootstrap does not work here, so this test says nothing");
    };
    let (label, marker, command) = job("fenced", &domain);
    fixture.run(&fixture.policy(&[1]), &command);
    assert!(
        !appears(&marker, NO_START),
        "launchd ran the agent's program"
    );
    assert!(!launchd_knows(&label), "launchd took the agent's job");
}

#[test]
fn open_starts_nothing() {
    let fixture = Fixture::new();
    let app = |name: &str| {
        let marker = fixture.home.join(format!("open-{name}"));
        let bundle = fixture.home.join(format!("{name}.app"));
        let program = bundle.join("Contents/MacOS/run");
        write(
            &program,
            &format!("#!/bin/sh\n/usr/bin/touch '{}'\n", marker.display()),
        );
        std::fs::set_permissions(&program, PermissionsExt::from_mode(0o755)).unwrap();
        write(
            &bundle.join("Contents/Info.plist"),
            &format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>run</string>
<key>CFBundleIdentifier</key><string>goat2.fence-test.open.{name}.{}</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSArchitecturePriority</key><array><string>arm64</string><string>x86_64</string></array>
<key>LSUIElement</key><true/>
</dict></plist>
"#,
                std::process::id()
            ),
        );
        (marker, format!("/usr/bin/open -g -n {}", bundle.display()))
    };
    let (marker, command) = app("control");
    unfenced(&command);
    assert!(
        appears(&marker, START),
        "open does not work here (it needs a logged-in user), so this test says nothing"
    );
    let (marker, command) = app("fenced");
    let ran = fixture.run(&fixture.policy(&[1]), &command);
    assert!(
        !appears(&marker, NO_START),
        "LaunchServices ran the agent's program"
    );
    assert!(!ran.status.success());
}
