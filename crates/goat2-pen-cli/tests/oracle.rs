use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::OnceLock,
};
#[derive(Deserialize)]
struct Scenario {
    argv: Vec<String>,
    env: std::collections::BTreeMap<String, String>,
    channels: Vec<String>,
    comparison: String,
}
struct Oracles {
    release: PathBuf,
    dev: PathBuf,
}
fn oracles() -> &'static Oracles {
    static ORACLES: OnceLock<Oracles> = OnceLock::new();
    ORACLES.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let scratch = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pen-oracle");
        std::fs::create_dir_all(&scratch).unwrap();
        let exe = std::env::consts::EXE_SUFFIX;
        let release = scratch.join(format!("release{exe}"));
        let dev = scratch.join(format!("dev{exe}"));
        // the build children never see this host's runtime variables
        let scrubbed = |program: &str| {
            let mut cmd = Command::new(program);
            goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
            cmd
        };
        // A copy of pen/ for this run alone: devsrc.sh refuses a folder it did not make, so a fixed path left by an
        // earlier run or a cached target/ (self-hosted runners keep it) would fail the build. Removed after the build.
        let src_dir = tempfile::Builder::new()
            .prefix("devsrc-")
            .tempdir_in(&scratch)
            .unwrap();
        let src = src_dir.path().join("devsrc");
        let status = scrubbed("go")
            .current_dir(root.join("pen"))
            .args(["build", "-o"])
            .arg(&release)
            .arg(".")
            .status()
            .expect("go is required");
        assert!(status.success(), "Go release build failed");
        // through sh, so the script also runs where a .sh file is not executable by itself (Windows with Git sh).
        // Git sh reads a `\` in devsrc.sh's `find -path "$dst/install/*"` pattern as an escape, so it gets `/` paths.
        let sh_path = |p: &Path| -> String {
            let p = p.to_str().expect("utf-8 path");
            if cfg!(windows) {
                p.replace('\\', "/")
            } else {
                p.to_owned()
            }
        };
        let status = scrubbed("sh")
            .arg(sh_path(&root.join("pen/scripts/devsrc.sh")))
            .arg(sh_path(&src))
            .status()
            .unwrap();
        assert!(status.success(), "devsrc failed");
        let status = scrubbed("go")
            .current_dir(&src)
            .args([
                "build",
                "-ldflags",
                "-X github.com/goat-si/goat/apps/pen/internal/state.Channel=dev",
                "-o",
            ])
            .arg(&dev)
            .arg(".")
            .status()
            .expect("go is required");
        assert!(status.success(), "Go Dev build failed");
        drop(src_dir);
        Oracles { release, dev }
    })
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
#[derive(Serialize)]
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
    let oracle = oracles();
    let mut recorded = Vec::new();
    for c in cases {
        for channel in &c.channels {
            assert_eq!(c.comparison, "exact");
            let (go, rust, prefix) = if channel == "dev" {
                (
                    &oracle.dev,
                    env!("CARGO_BIN_EXE_goat2-dev-pen-rust"),
                    "GOAT2_DEV_PEN_",
                )
            } else {
                (
                    &oracle.release,
                    env!("CARGO_BIN_EXE_goat2-pen-rust"),
                    "GOAT2_PEN_",
                )
            };
            let a = invoke(go, &c.argv, &c.env, prefix);
            recorded.push(Recorded {
                argv: c.argv.clone(),
                env: c.env.clone(),
                channel: channel.clone(),
                exit: a.status.code(),
                stdout: a.stdout.clone(),
                stderr: a.stderr.clone(),
            });
            let b = invoke(Path::new(rust), &c.argv, &c.env, prefix);
            assert_eq!(
                (a.status.code(), a.stdout, a.stderr),
                (b.status.code(), b.stdout, b.stderr),
                "{channel} {:?}",
                c.argv
            );
        }
    }
    if std::env::var_os("PEN_GO_RECORD").is_some() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/go_recorded/t2.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_vec(&recorded).unwrap()).unwrap();
    }
}
