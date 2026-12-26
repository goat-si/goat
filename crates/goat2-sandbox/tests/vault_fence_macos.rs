//! The Vault fence on a real Mac: the profile text is tested everywhere, but only macOS can load it.
//!
//! Everything lives in a temporary home folder. The Keychain is only asked for its list of keychains, and the same
//! question without the fence must work, so a refusal means something. The same goes for the tests that start a
//! program through launchd or LaunchServices: they need the session of a logged-in user, and fail without one.
#![cfg(target_os = "macos")]

use std::net::TcpListener;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[path = "support/fence_home.rs"]
mod fence_home;
use fence_home::{Fixture, numbered, unfenced, write};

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

/// The disk takes more than one spelling for a name, also with letters outside ASCII. The profile has only one.
#[test]
fn a_missing_startup_file_cannot_be_made_under_another_spelling() {
    let spellings = [
        (".zshrc", ".ZSHRC"),
        (".zshrc", ".z\u{17f}hrc"),
        (".ssh", ".\u{df}h"),
        (".config/fish", ".con\u{fb01}g/fish"),
    ];
    for (name, other) in spellings {
        let fixture = Fixture::new();
        let (name, other) = (fixture.home.join(name), fixture.home.join(other));
        let make = format!("mkdir -p '{}'", other.display());
        let ran = fixture.run(&fixture.policy(&[1]), &make);
        assert!(!ran.status.success() && !name.exists(), "{other:?}");
        unfenced(&make);
        assert!(name.exists(), "this disk has two files there: {other:?}");
        let own = format!("mkdir '{}'", fixture.home.join(".other").display());
        assert!(fixture.run(&fixture.policy(&[1]), &own).status.success());
    }
}

/// A service that starts later puts its socket where the folders on the way lead.
#[test]
fn an_agent_does_not_decide_where_a_later_service_puts_its_socket() {
    for there in ["", ".docker", ".local/share"] {
        let fixture = Fixture::with(|home| std::fs::create_dir_all(home.join(there)).unwrap());
        let policy = fixture.policy(&[1]);
        let home = fixture.home.display();
        let mut attacks = vec![
            format!("ln -s {home}/.goat2/worktrees/w1 {home}/.orbstack"),
            format!("mkdir {home}/.orbstack"),
            format!("mkdir -p {home}/.docker/run"),
            format!("ln -s /tmp {home}/.docker/run"),
            format!("mkdir -p {home}/.local/share/containers"),
        ];
        if there == ".docker" {
            attacks.push(format!("mv {home}/.docker {home}/moved"));
        } else {
            attacks.push(format!("ln -s /tmp {home}/.docker"));
        }
        for attack in attacks {
            let ran = fixture.run(&policy, &attack);
            assert!(!ran.status.success(), "{there:?}: {attack}");
        }
        assert!(!fixture.home.join(".orbstack").exists());
    }
}

/// `clonefile` copies a folder with everything in it, and the kernel asks about the folder alone.
#[test]
fn a_clone_of_a_folder_above_shows_nothing_that_is_hidden_in_it() {
    let fixture = Fixture::new();
    let policy = fixture.policy(&[1]);
    let outside = fixture.home.with_file_name("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::create_dir(fixture.data.join("worktrees/w1/own")).unwrap();
    // clonefileat(AT_FDCWD, from, AT_FDCWD, to, 0). Neither cp nor ditto clones a whole folder at once.
    let clone = |from: &Path, to: &Path| {
        format!(
            r#"/usr/bin/perl -e 'exit(syscall(462, -2, $ARGV[0], -2, $ARGV[1], 0) == 0 ? 0 : 1)' '{}' '{}'"#,
            from.display(),
            to.display()
        )
    };
    let real = std::fs::canonicalize(&fixture.home).unwrap();
    let other_name = Path::new("/System/Volumes/Data").join(real.strip_prefix("/").unwrap());
    for (at, home) in [&fixture.home, &real, &other_name].into_iter().enumerate() {
        let copy = outside.join(at.to_string());
        let ran = fixture.run(&policy, &clone(home, &copy));
        assert!(!ran.status.success() && !copy.exists(), "{home:?}");
        unfenced(&clone(home, &copy));
        assert!(copy.join(".goat2/settings.json").exists(), "{home:?}");
    }
    let own = fixture.run(&policy, &clone(Path::new("own"), Path::new("copy")));
    assert!(own.status.success());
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
        std::fs::create_dir_all(home.join("disk/a/goat/worktrees")).unwrap();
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
    // A folder agents may write to. A link to the secrets in its place would stop every later session.
    attacks.push(format!("rmdir {home}/disk/a/goat/worktrees"));
    attacks.push(format!("mv {home}/.goat2/worktrees {home}/moved"));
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

/// The simulator service starts programs that read this Mac's files, for everyone who reaches it. Whether a simulator runs does
/// not matter here: without the service simctl cannot even list them.
#[test]
fn the_simulator_service_does_not_answer() {
    let script = "xcrun --find simctl >/dev/null && echo found; \\
                  xcrun simctl list devices >/dev/null 2>&1 && echo answered; echo end";
    if unfenced(script) != "found\nanswered\nend\n" {
        eprintln!("NOT RUN: no simulators on this machine");
        return;
    }
    let fixture = Fixture::new();
    let ran = fixture.run(&fixture.policy(&[1]), script);
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "found\nend\n");
}

#[test]
fn shortcuts_do_not_run() {
    let script = "/usr/bin/shortcuts help >/dev/null 2>&1 && echo runs; \\
                  /usr/bin/shortcuts list >/dev/null 2>&1 && echo answered; echo end";
    if unfenced(script) != "runs\nanswered\nend\n" {
        eprintln!("NOT RUN: shortcuts does not answer in this session");
        return;
    }
    let fixture = Fixture::new();
    let ran = fixture.run(&fixture.policy(&[1]), script);
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "runs\nend\n");
}

/// `/usr/bin/git` starts what a file in the folder for temporary files names, also when somebody outside the fence starts it.
#[test]
fn nobody_changes_which_git_the_system_starts() {
    let fixture = Fixture::new();
    let asked = Command::new("/usr/bin/getconf")
        .arg("DARWIN_USER_TEMP_DIR")
        .output()
        .unwrap();
    let folder = String::from_utf8(asked.stdout).unwrap();
    let file = format!("{}/xcrun_db", folder.trim_end().trim_end_matches('/'));
    // Harmless when one of them works.
    fixture.all_fail(&[
        format!("touch {file}"),
        format!("ln {file} {file}-goat-test && rm {file}-goat-test && touch {file}"),
    ]);
    let ran = fixture.run(&fixture.policy(&[1]), "/usr/bin/git --version");
    assert!(
        String::from_utf8_lossy(&ran.stdout).contains("git version"),
        "{ran:?}"
    );
    let beside = format!("touch {file}-goat-test && rm {file}-goat-test");
    assert!(fixture.run(&fixture.policy(&[1]), &beside).status.success());
}

/// GOAT and the person's browser save an agent's downloads by path, and would follow a link that the agent put there.
#[test]
fn an_agent_reads_its_downloads_and_changes_nothing_where_they_are_saved() {
    let fixture = Fixture::new();
    let saved = fixture.home.join("Downloads/goat-downloads/t1");
    let agent = fixture.data.join("agent-downloads/t1");
    write(&saved.join("report.csv"), "shown");
    write(&agent.join("report.csv"), "shown");
    std::fs::create_dir_all(fixture.home.join("Downloads/mine")).unwrap();
    let (home, data) = (fixture.home.display(), fixture.data.display());
    let mut attacks = vec![
        format!("mv {home}/Downloads {home}/moved"),
        format!("mv {home}/Downloads/goat-downloads {home}/Downloads/moved"),
        format!("mv {data}/agent-downloads {data}/moved"),
    ];
    for folder in [saved.parent().unwrap(), agent.parent().unwrap()] {
        let folder = folder.display();
        attacks.push(format!("ln -s /tmp {folder}/t2"));
        attacks.push(format!("mv {folder}/t1 {folder}/t3"));
        attacks.push(format!("rm {folder}/t1/report.csv"));
        attacks.push(format!("echo x > {folder}/t1/new"));
    }
    fixture.all_fail(&attacks);
    let work = format!(
        "cat {}/report.csv {}/report.csv && echo x > {home}/Downloads/mine/file",
        saved.display(),
        agent.display()
    );
    let ran = fixture.run(&fixture.policy(&[1]), &work);
    let stderr = String::from_utf8_lossy(&ran.stderr);
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout),
        "shownshown",
        "{stderr}"
    );
}

/// Agents can make any number of names, so no list is long enough.
#[test]
fn every_folder_whose_name_begins_as_one_of_goats_is_hidden() {
    let fixture = Fixture::new();
    let temp = fixture.home.join("temp");
    write(&temp.join("g2x-0011/kept"), "canary");
    write(&temp.join("other/file"), "shown");
    symlink(&temp, fixture.home.join("link")).unwrap();
    let mut policy = fixture.policy(&[1]);
    policy.hidden_prefixes = vec![fixture.home.join("link/g2x-")];
    let real = std::fs::canonicalize(&temp).unwrap();
    for folder in [fixture.home.join("link"), temp.clone(), real] {
        let folder = folder.display();
        for attack in [
            format!("cat {folder}/g2x-0011/kept"),
            format!("ls {folder}/g2x-0011"),
            format!("mkdir {folder}/g2x-new"),
            format!("mv {folder}/g2x-0011 {folder}/shown"),
            format!("mv {folder} {}/moved", fixture.home.display()),
        ] {
            let ran = fixture.run(&policy, &attack);
            assert!(!ran.status.success(), "{attack}");
        }
    }
    let work = format!("cat {0}/other/file && mkdir {0}/g2-own", temp.display());
    let ran = fixture.run(&policy, &work);
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "shown");
    assert!(temp.join("g2-own").is_dir());
    assert!(!temp.join("g2x-new").exists());
}

/// Leaves a program running that has left its group and has no parent, and prints its number.
const LEAVE_BEHIND: &str = r#"/usr/bin/perl -e '
    use POSIX; exit if fork; POSIX::setsid(); if (my $p = fork) { print $p; exit }
    close STDIN; close STDOUT; close STDERR; sleep 60'"#;

/// The number of the process that `script` leaves behind the fence.
fn left_running(fixture: &Fixture, script: &str) -> i32 {
    let output = fixture.run(&fixture.policy(&[1]), script);
    let said = String::from_utf8_lossy(&output.stdout);
    said.trim().parse().unwrap_or_else(|_| panic!("{said:?}"))
}

fn kill(pid: i32) {
    // SAFETY: a process that a test of this file started.
    unsafe { libc::kill(pid, libc::SIGKILL) };
}

#[test]
fn a_program_that_an_agent_leaves_running_is_found_with_what_it_may_change() {
    let fixture = Fixture::new();
    let find = |pid: i32| {
        let all = goat2_sandbox::fenced_processes().unwrap();
        all.into_iter().find(|process| process.pid() == pid)
    };
    let pid = left_running(&fixture, LEAVE_BEHIND);
    let left = find(pid);
    let project = fixture.data.join("worktrees/w1");
    // The link is the agent's own, although what it leads to is not.
    symlink(fixture.data.join("settings.json"), project.join("link")).unwrap();
    let answers = left.map(|left| {
        let may = |path: PathBuf| (left.may_write(&path), left.may_replace(&path));
        [
            may(project.join("file")),
            may(project.join("link")),
            may(fixture.data.join("settings.json")),
            may(fixture.install.join("goat2-host")),
            // The kernel alone would say "denied" here.
            may(project.join("missing")),
            // Agents may not make a startup file, and anything else.
            (
                left.may_make(&fixture.home.canonicalize().unwrap().join(".zshrc")),
                left.may_make(&fixture.home.canonicalize().unwrap().join(".other")),
            ),
        ]
    });
    kill(pid);

    let (open, closed) = ((true, true), (false, false));
    assert_eq!(
        answers,
        Some([open, open, closed, closed, open, (false, true)])
    );

    let deadline = Instant::now() + Duration::from_secs(10);
    while find(pid).is_some() {
        if Instant::now() > deadline {
            panic!("it has ended and is still found");
        }
        // discipline-allow: test-fixed-sleep pause between two polls, bounded by the deadline above
        std::thread::sleep(Duration::from_millis(10));
    }

    // Everything is denied to it now, and that is no answer.
    let left = left.unwrap();
    assert!(!left.may_write(&project.join("file")) && !left.is_there());

    // The same program without a fence is none of them.
    let pid: i32 = unfenced(LEAVE_BEHIND).trim().parse().unwrap();
    let found = find(pid);
    kill(pid);
    assert!(found.is_none());
}

/// macOS denies `~/Library` and files in other apps to everybody. That is no sign that something is missing.
#[test]
fn what_macos_denies_to_every_program_does_not_count_as_open() {
    let fixture = Fixture::new();
    let pid = left_running(&fixture, LEAVE_BEHIND);
    let left = goat2_sandbox::fenced_processes().unwrap();
    let left = left.into_iter().find(|process| process.pid() == pid);
    // The system lets nobody take the name of the temporary folder away.
    let temporary = std::env::temp_dir().canonicalize().unwrap();
    let may = left.map(|left| left.may_replace(&temporary));
    kill(pid);
    assert_eq!(may, Some(false));
}

/// Build a program of this folder that another one may look into, as every debug build is.
fn debuggable(folder: &Path, source: &str) -> PathBuf {
    let program = folder.join("debuggable");
    let entitlements = folder.join("entitlements.plist");
    write(
        &entitlements,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>com.apple.security.get-task-allow</key><true/></dict></plist>
"#,
    );
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/support")
        .join(source);
    let mut compile = Command::new("/usr/bin/clang");
    compile
        .arg("-Wno-deprecated-declarations")
        .arg(source)
        .arg("-o")
        .arg(&program);
    let mut sign = Command::new("/usr/bin/codesign");
    sign.args(["-s", "-", "-f", "--entitlements"])
        .args([&entitlements, &program]);
    for command in [&mut compile, &mut sign] {
        let output = command.output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{said}");
    }
    program
}

/// The host takes the answer of a process for those that it made. A debugger becomes the parent of a program with another fence.
#[test]
fn a_debugger_is_not_the_one_that_made_its_target() {
    let (first, second) = (Fixture::new(), Fixture::new());
    let program = debuggable(&first.home, "debugger.c");
    let program = program.display();
    let ready = second.data.join("worktrees/w1/ready");
    let leave =
        |arguments: &str| format!("{program} {arguments} </dev/null >/dev/null 2>&1 & echo $!");
    // The debugger is the older one, as a parent always is.
    let number = second.data.join("worktrees/w1/target");
    let attach = format!("attach {} {}", number.display(), ready.display());
    let debugger = left_running(&second, &leave(&attach));
    let target = left_running(&first, &leave("wait"));
    let written = number.with_extension("new");
    write(&written, &format!("{target}."));
    std::fs::rename(&written, &number).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ready.exists() && Instant::now() < deadline {
        // discipline-allow: test-fixed-sleep pause between two polls, bounded by the deadline above
        std::thread::sleep(Duration::from_millis(10));
    }
    let is_attached = ready.exists();
    let parent = Command::new("/bin/ps")
        .args(["-o", "ppid=", "-p", &target.to_string()])
        .output();
    let all = goat2_sandbox::fenced_processes().unwrap();
    kill(debugger);
    kill(target);
    let find = |pid: i32| all.iter().find(|process| process.pid() == pid).unwrap();
    assert!(is_attached);
    let parent = String::from_utf8(parent.unwrap().stdout).unwrap();
    assert_eq!(
        parent.trim(),
        debugger.to_string(),
        "what macOS says of the parent"
    );
    let (target, debugger) = (find(target), find(debugger));
    assert!(target.identity().1 >= debugger.identity().1);
    assert!(!target.is_child_of(debugger));
}

#[test]
fn a_child_is_known_by_the_process_that_made_it() {
    let fixture = Fixture::new();
    let script = r#"/bin/sh -c 'sleep 60 3>&- & echo "$$ $!" >&3; exec 3>&-; wait' 3>&1 </dev/null >/dev/null 2>&1 &"#;
    let output = fixture.run(&fixture.policy(&[1]), script);
    let said = String::from_utf8(output.stdout).unwrap();
    let pids: Vec<i32> = (said.split_whitespace())
        .map(|pid| pid.parse().unwrap())
        .collect();
    let all = goat2_sandbox::fenced_processes().unwrap();
    pids.iter().for_each(|pid| kill(*pid));
    let find = |pid: i32| *all.iter().find(|process| process.pid() == pid).unwrap();
    let (shell, child) = (find(pids[0]), find(pids[1]));
    assert!(child.is_child_of(&shell) && !shell.is_child_of(&child));
}
