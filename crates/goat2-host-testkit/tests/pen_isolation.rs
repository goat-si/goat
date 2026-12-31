//! Guard: no test process reaches the user's Pen node or ssh files (P0 2026-12-22,
//! docs/design/devlog/2026-12-22-pen-ssh-config-isolation.md), nor their home folder (2027-01-01: tests held their
//! update and install locks, and on Linux asked their running hosts to end fenced agent sessions). The testkit sets
//! this before main, whatever the shell that runs the tests exports.

use std::path::Path;
use std::process::Command;

use goat2_host_testkit::{private_tempdir, test_self_exe};

/// Set on the re-run of this test with a shell's variables that name the user's own node.
const PROBE: &str = "GOAT2_TESTKIT_PEN_ENV_PROBE";

#[test]
fn a_test_process_never_names_the_users_pen_node_or_ssh_folder() {
    assert_eq!(std::env::var("GOAT2_MANAGED_PEN").as_deref(), Ok("off"));
    for pen in ["GOAT2_PEN", "GOAT2_DEV_PEN"] {
        assert_eq!(std::env::var_os(format!("{pen}_HOME")), None);
        assert_eq!(
            std::env::var(format!("{pen}_HOSTKEYS")).as_deref(),
            Ok("none")
        );
        let dir = std::env::var_os(format!("{pen}_SSH_DIR")).expect("an ssh folder");
        let dir = Path::new(&dir);
        assert!(
            dir.ends_with("testkit/pen-ssh") && !dir.components().any(|c| c.as_os_str() == ".ssh"),
            "{}",
            dir.display()
        );
    }
    if std::env::var_os(PROBE).is_some() {
        return;
    }
    let mut probe = Command::new(test_self_exe());
    probe
        .args([
            "--exact",
            "a_test_process_never_names_the_users_pen_node_or_ssh_folder",
        ])
        .env(PROBE, "1")
        .env("GOAT2_MANAGED_PEN", "on");
    for pen in ["GOAT2_PEN", "GOAT2_DEV_PEN"] {
        probe
            .env(format!("{pen}_HOME"), "/home/owner/.goat2/pen")
            .env(format!("{pen}_SSH_DIR"), "/home/owner/.ssh")
            .env(format!("{pen}_HOSTKEYS"), "/etc/ssh/ssh_host_*_key.pub");
    }
    let out = probe.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// Set on the re-runs of the next test.
const HOME_PROBE: &str = "GOAT2_TESTKIT_HOME_PROBE";

#[test]
fn a_test_program_never_has_the_home_of_the_person_who_runs_it() {
    const NAMES: [&str; 4] = ["HOME", "USERPROFILE", "XDG_CONFIG_HOME", "GOAT2_DATA_DIR"];
    if std::env::var_os(HOME_PROBE).is_some() {
        let found = NAMES.map(|name| std::env::var(name).unwrap_or_default());
        std::fs::write(Path::new(&found[0]).join("left-by-a-test"), "x").unwrap();
        println!("found={}|", found.join("|"));
        // As a program with a failed test ends.
        std::process::exit(0);
    }
    let found = |probe: &mut Command| -> Vec<String> {
        let this = "a_test_program_never_has_the_home_of_the_person_who_runs_it";
        probe.args(["--exact", this, "--nocapture"]);
        let out = probe.env(HOME_PROBE, "1").output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        let (_, found) = said.split_once("found=").expect("the probe's answer");
        found.split('|').map(str::to_owned).collect()
    };
    // Not in a folder of tempfile, which a test may have chosen.
    let person = format!("person-{}", std::process::id());
    let person = Path::new(env!("CARGO_TARGET_TMPDIR")).join(person);
    std::fs::create_dir_all(&person).unwrap();
    let mut shell = Command::new(test_self_exe());
    shell.env_remove("GOAT2_TESTKIT_HOME");
    let seen = found(shell.envs(NAMES.map(|name| (name, &person))));
    let left = std::fs::read_dir(&person).unwrap().count();
    std::fs::remove_dir_all(&person).unwrap();
    assert_eq!(left, 0, "the test wrote into the person's home");
    assert!(!seen.contains(&person.display().to_string()), "{seen:?}");
    assert!(!Path::new(&seen[0]).exists(), "{} stayed", seen[0]);

    // A test decides for the programs it starts, also for one that gets nothing but a home.
    let chosen = private_tempdir();
    for has_nothing_else in [false, true] {
        let mut child = Command::new(test_self_exe());
        if has_nothing_else {
            child.env_clear();
        }
        let home = found(child.env("HOME", chosen.path())).remove(0);
        assert_eq!(Path::new(&home), chosen.path());
    }
}
