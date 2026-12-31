//! Guard: no test program has the home folder of the person who runs it (2027-01-01: tests held that person's update and
//! install locks, and on Linux asked their running hosts to end fenced agent sessions).

use std::path::Path;
use std::process::Command;

use goat2_host_testkit::test_self_exe;

/// Set on the re-runs of this test.
const PROBE: &str = "GOAT2_TESTKIT_HOME_PROBE";
/// What names a person's folders in their shell.
const NAMES: [&str; 5] = [
    "HOME",
    "USERPROFILE",
    "XDG_CONFIG_HOME",
    "GOAT2_DATA_DIR",
    "GOAT2_HOME",
];

/// Runs this test again and answers what that program found in [NAMES].
fn names_seen(probe: &mut Command) -> Vec<String> {
    let out = probe
        .args([
            "--exact",
            "a_test_program_never_has_the_home_of_the_person_who_runs_it",
        ])
        .arg("--nocapture")
        .env(PROBE, "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{said}");
    let seen = said.split("seen=").nth(1).expect("the probe's answer");
    let seen = seen.lines().next().unwrap().split('|');
    seen.map(str::to_owned).collect()
}

#[test]
fn a_test_program_never_has_the_home_of_the_person_who_runs_it() {
    if std::env::var_os(PROBE).is_some() {
        let home = std::env::var_os("HOME").unwrap();
        std::fs::write(Path::new(&home).join("left-by-a-test"), "x").unwrap();
        println!(
            "seen={}",
            NAMES
                .map(|name| std::env::var(name).unwrap_or_default())
                .join("|")
        );
        // As a program with a failed test ends.
        std::process::exit(0);
    }
    // Not in a folder of tempfile, which a test may have chosen.
    let person = format!("person-{}", std::process::id());
    let person = Path::new(env!("CARGO_TARGET_TMPDIR")).join(person);
    std::fs::create_dir_all(&person).unwrap();
    let mut shell = Command::new(test_self_exe());
    shell
        .env_remove("GOAT2_TESTKIT_HOME")
        .envs(NAMES.map(|name| (name, &person)));
    let seen = names_seen(&mut shell);
    let left = std::fs::read_dir(&person).unwrap().count();
    std::fs::remove_dir_all(&person).unwrap();
    assert_eq!(left, 0, "the test wrote into the person's home");
    assert!(!seen.contains(&person.display().to_string()), "{seen:?}");
    assert!(!Path::new(&seen[0]).exists(), "{} was left behind", seen[0]);

    // A test decides for the programs it starts, also for one that gets nothing but a home.
    let chosen = goat2_host_testkit::private_tempdir();
    let home = chosen.path().display().to_string();
    for clear in [false, true] {
        let mut child = Command::new(test_self_exe());
        if clear {
            child.env_clear();
        }
        assert_eq!(
            names_seen(child.env("HOME", &home))[0],
            home,
            "cleared: {clear}"
        );
    }
}
