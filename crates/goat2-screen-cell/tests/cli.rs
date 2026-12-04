//! `--help` and `--version` print and exit 0: the release smoke test runs `goat2-screen-cell --help` on a bare
//! Ubuntu 22.04 (goat2-release.yml "Smoke-test Linux binaries"); nightly .5 (run 47385966405) stopped there.

use std::process::{Command, Stdio};

fn run(arg: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_goat2-screen-cell"))
        .arg(arg)
        .env_clear()
        .stdin(Stdio::null())
        .output()
        .expect("run goat2-screen-cell")
}

#[test]
fn help_prints_usage_and_exits_zero() {
    for arg in ["--help", "-h"] {
        let out = run(arg);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{arg}: {:?} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            stdout.contains("Usage: goat2-screen-cell"),
            "{arg}: {stdout}"
        );
        assert!(stdout.contains("--selftest"), "{arg}: {stdout}");
    }
}

#[test]
fn version_prints_the_binary_name_and_version_and_exits_zero() {
    let out = run("--version");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{:?} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let line = stdout.trim_end();
    assert!(
        line.starts_with("goat2-screen-cell ") && line.len() > "goat2-screen-cell ".len(),
        "{stdout}"
    );
}
