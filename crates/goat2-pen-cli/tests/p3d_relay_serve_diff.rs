//! Go pen/ at 2b747c0bf5 recorded the arguments, exit codes and diagnostics for relay serve.
//! The Rust relay has additional flags, so the help listing is excluded.
#![cfg(unix)]

use std::process::Command;

/// The decoder's own words after "invalid JSON: " differ between Go's encoding/json and serde_json (a documented
/// difference); everything before them, the exit code and stdout must match.
fn json_reason((code, out, err): (Option<i32>, String, String)) -> (Option<i32>, String, String) {
    let err = match err.find("invalid JSON: ") {
        Some(i) => format!("{}invalid JSON: <decoder message>\n", &err[..i]),
        None => err,
    };
    (code, out, err)
}

fn diagnostic(stderr: &str) -> String {
    let Some((error, usage)) = stderr.split_once("Usage of goat2-pen relay serve:\n") else {
        return stderr.to_owned();
    };
    let suffix: String = usage
        .split_inclusive('\n')
        .skip_while(|line| line.starts_with(' '))
        .collect();
    format!("{error}Usage of goat2-pen relay serve:\n{suffix}")
}

#[test]
fn p3d_bad_relay_serve_command_lines_match_go() {
    let home = tempfile::tempdir().unwrap();
    // A key list whose `x` is a number beside a good `pub`: Go refuses it as invalid JSON.
    let keys = tempfile::tempdir().unwrap();
    let numeric_x = keys.path().join("numeric-x.json");
    std::fs::write(
        &numeric_x,
        r#"{"keys":[{"kid":"k","pub":"AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE","x":7}]}"#,
    )
    .unwrap();
    type Recording = Vec<(Vec<String>, (Option<i32>, String, String))>;
    let recorded: Recording =
        serde_json::from_str(include_str!("go_recorded/p3d_relay_serve.json")).unwrap();
    assert_eq!(recorded.len(), 66);
    for (args, expected) in recorded {
        let out = Command::new(env!("CARGO_BIN_EXE_goat2-pen-rust"))
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", "/usr/bin:/bin")
            .args(["relay", "serve"])
            .args(args.iter().map(|a| match a.as_str() {
                "<KEYS>/numeric-x.json" => numeric_x.as_os_str(),
                _ => std::ffi::OsStr::new(a),
            }))
            .output()
            .unwrap();
        let actual = json_reason((
            out.status.code(),
            String::from_utf8(out.stdout).unwrap(),
            diagnostic(&String::from_utf8(out.stderr).unwrap()),
        ));
        assert_eq!(actual, expected, "{args:?}");
    }
    let leftover: Vec<_> = std::fs::read_dir(home.path()).unwrap().collect();
    assert!(
        leftover.is_empty(),
        "a refused relay serve wrote into the home: {leftover:?}"
    );
}
