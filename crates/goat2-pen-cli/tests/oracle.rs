//! Go pen/ at 2b747c0bf5 supplies the flag, channel and argument escaping cases.

use std::process::Command;

#[test]
fn channel_flags_and_unknown_arguments_match_go() {
    for (binary, prefix) in [
        (env!("CARGO_BIN_EXE_goat2-dev-pen-rust"), "GOAT2_DEV_PEN_"),
        (env!("CARGO_BIN_EXE_goat2-pen-rust"), "GOAT2_PEN_"),
    ] {
        let scratch = tempfile::tempdir().unwrap();
        let run = |args: &[&str], pq: Option<&str>| {
            let mut cmd = Command::new(binary);
            cmd.env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("HOME", scratch.path())
                .env("USERPROFILE", scratch.path())
                .env(format!("{prefix}HOME"), scratch.path().join("pen"));
            if let Some(value) = pq {
                cmd.env(format!("{prefix}PQ"), value);
            }
            cmd.args(args).output().unwrap()
        };
        for args in [["--require-pq", "version"], ["version", "--require-pq"]] {
            let output = run(&args, None);
            assert_eq!(output.status.code(), Some(0));
            assert_eq!(output.stdout, b"pen dev\n");
            assert!(output.stderr.is_empty());
        }
        let required = run(&["version"], Some("require"));
        assert_eq!(required.status.code(), Some(0));
        assert!(required.stderr.is_empty());
        assert_eq!(run(&["--require-pq"], None).status.code(), Some(2));
        let invalid = run(&["version"], Some("bogus"));
        assert_eq!(invalid.status.code(), Some(0));
        assert_eq!(invalid.stdout, b"pen dev\n");
        assert_eq!(
            String::from_utf8(invalid.stderr).unwrap(),
            format!(
                "goat2-pen: {prefix}PQ=\"bogus\" is not off, prefer or require; using require (classical sessions are refused)\n"
            )
        );
        for (arg, quoted) in [
            ("a \"b\\ c", r#""a \"b\\ c""#),
            (
                "a\u{200b}b\u{a0}c\u{378}d\u{fdd0}e\u{f0000}",
                r#""a\u200bb\u00a0c\u0378d\ufdd0e\U000f0000""#,
            ),
        ] {
            let output = run(&[arg], None);
            assert_eq!(output.status.code(), Some(2));
            assert!(output.stdout.is_empty());
            assert_eq!(
                String::from_utf8(output.stderr).unwrap().lines().next(),
                Some(format!("pen: unknown command {quoted}").as_str())
            );
        }
    }
}
