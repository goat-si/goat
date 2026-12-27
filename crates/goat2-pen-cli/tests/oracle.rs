//! T2 CLI output on both channels, byte for byte against Go pen/ at 2b747c0bf5.

use serde::Deserialize;
use std::{
    path::Path,
    process::{Command, Output},
};
#[derive(Deserialize)]
struct Scenario {
    argv: Vec<String>,
    env: std::collections::BTreeMap<String, String>,
    channels: Vec<String>,
    comparison: String,
}
fn invoke(
    binary: &Path,
    args: &[String],
    envs: &std::collections::BTreeMap<String, String>,
    prefix: &str,
) -> Output {
    let scratch = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(binary);
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", scratch.path())
        .env("USERPROFILE", scratch.path())
        .env(format!("{prefix}HOME"), scratch.path().join("pen"));
    for (k, v) in envs {
        cmd.env(format!("{prefix}{k}"), v);
    }
    let mut output = cmd.args(args).output().unwrap();
    let path = scratch.path().to_string_lossy();
    fn mask(bytes: &[u8], path: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut rest = bytes;
        while let Some(pos) = rest.windows(path.len()).position(|w| w == path) {
            out.extend_from_slice(&rest[..pos]);
            out.extend_from_slice(b"<HOME>");
            rest = &rest[pos + path.len()..];
        }
        out.extend_from_slice(rest);
        out
    }
    output.stdout = mask(&output.stdout, path.as_bytes());
    output.stderr = mask(&output.stderr, path.as_bytes());
    output
}
#[derive(Deserialize)]
struct Recorded {
    argv: Vec<String>,
    env: std::collections::BTreeMap<String, String>,
    channel: String,
    exit: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

#[test]
fn t2_go_oracle() {
    let cases: Vec<Scenario> = serde_json::from_str(include_str!("scenarios/t2.json")).unwrap();
    let recorded: Vec<Recorded> =
        serde_json::from_str(include_str!("go_recorded/t2.json")).unwrap();
    let mut recorded = recorded.into_iter();
    for c in cases {
        assert_eq!(c.comparison, "exact");
        for channel in &c.channels {
            let baseline = recorded.next().expect("Go transcript for the case");
            assert_eq!(
                (&baseline.argv, &baseline.env, &baseline.channel),
                (&c.argv, &c.env, channel)
            );
            let (binary, prefix) = match channel.as_str() {
                "dev" => (env!("CARGO_BIN_EXE_goat2-dev-pen-rust"), "GOAT2_DEV_PEN_"),
                "release" => (env!("CARGO_BIN_EXE_goat2-pen-rust"), "GOAT2_PEN_"),
                _ => panic!("unknown channel {channel}"),
            };
            let rust = invoke(Path::new(binary), &c.argv, &c.env, prefix);
            assert_eq!(
                (baseline.exit, baseline.stdout, baseline.stderr),
                (rust.status.code(), rust.stdout, rust.stderr),
                "{channel} {:?}",
                c.argv
            );
        }
    }
    assert!(recorded.next().is_none(), "unexpected extra Go transcript");
}
