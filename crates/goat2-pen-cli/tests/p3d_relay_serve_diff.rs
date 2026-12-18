//! P3-D: `relay serve` refuses a bad command line exactly as Go's `goat2-pen relay serve` does (exit code, stdout,
//! stderr with the flag package's usage), and `-h` prints the same usage. Both binaries run with a scratch `HOME`
//! and a cleared environment; neither gets far enough to listen.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// The Go oracle, built once for this test binary from this checkout.
fn go() -> &'static Path {
    static GO: OnceLock<PathBuf> = OnceLock::new();
    GO.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pen-oracle-p3d/goat2-pen");
        let mut cmd = Command::new("go");
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        let ok = cmd
            .current_dir(root.join("pen"))
            .args(["build", "-o"])
            .arg(&out)
            .arg(".")
            .status()
            .expect("go is required")
            .success();
        assert!(ok, "Go release build failed");
        out
    })
}

fn rust() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_goat2-pen-rust"))
}

fn run(bin: &Path, home: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let mut cmd = Command::new(bin);
    cmd.env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .arg("relay")
        .arg("serve")
        .args(args);
    let out = cmd.output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn p3d_bad_relay_serve_command_lines_match_go() {
    let home = tempfile::tempdir().unwrap();
    let key = "k=AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
    let cases: &[&[&str]] = &[
        &[],
        &["-h"],
        &["--help"],
        &["--bogus"],
        &["-listen"],
        &["--plain=maybe"],
        &["---plain"],
        &["--max-sockets", "lots"],
        &["--max-sockets", "99999999999999999999"],
        &["--quota-fps", "1e400"],
        &["--quota-fps", "-1", "--plain", "--listen", "127.0.0.1:0"],
        &["--plain", "--listen", "127.0.0.1:0", "extra"],
        &["--plain", "--listen", "127.0.0.1:0", "--", "extra"],
        &["--listen", ":0"],
        &["--plain", "--cert", "c", "--key", "k"],
        &["--autocert", "1-2-3-4.sslip.io"],
        &["--autocert", "1.2.3.4", "--cache", "/tmp/x"],
        &["--plain", "--cache", "/tmp/x"],
        &["--cert", "c"],
        &["--plain", "--public-origin", "wss://relay.example/x"],
        &["--plain", "--public-origin", "wss://Relay.example:443"],
        &["--cert", "c", "--key", "k", "--listen", ":8443"],
        &["--plain", "--listen", ":8080"],
        &[
            "--autocert",
            "a.sslip.io",
            "--cache",
            "/tmp/x",
            "--public-origin",
            "wss://b.sslip.io",
        ],
        &[
            "--autocert",
            "a.sslip.io",
            "--cache",
            "/tmp/x",
            "--listen",
            ":8443",
        ],
        &["--plain", "--listen", "127.0.0.1:0", "--max-sockets", "0"],
        &["--plain", "--listen", "127.0.0.1:0", "--max-per-ip", "-1"],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--metered-cap-mib",
            "-1",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--control-rate-kib",
            "0",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--meter-state",
            "/tmp/m",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--traffic-nodes",
            "abc",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--entitlement-key",
            "broken",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--entitlement-key",
            "k=AAAA",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--entitlement-key",
            key,
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--entitlement-key",
            key,
            "--require-entitlement",
            "--allow-anonymous-uplink",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--allow-anonymous-uplink",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--entitlement-room",
            "abcdefghijklmnopqrstuvwxyz",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--entitlement-key",
            key,
            "--entitlement-room",
            "Bad",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--entitlement-issuer",
            "iss",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--entitlement-keys-file",
            "/nonexistent/keys",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--ws-ticket-allowed-origins",
            "http://evil.example",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--ws-ticket-allowed-origins",
            "https://a.test/",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--ws-ticket-allowed-origins",
            "a,,b",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--trust-proxy-cidrs",
            "not-a-cidr",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--admin-listen",
            "0.0.0.0:9090",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--admin-listen",
            "nohostport",
        ],
        &[
            "--plain",
            "--listen",
            "127.0.0.1:0",
            "--admin-token",
            "same",
            "--admin-stream-token",
            "same",
        ],
    ];
    let mut diffs = Vec::new();
    for args in cases {
        let g = run(go(), home.path(), args);
        let r = run(rust(), home.path(), args);
        if g != r {
            diffs.push(format!("{args:?}\n  go:   {g:?}\n  rust: {r:?}"));
        }
    }
    assert!(
        diffs.is_empty(),
        "{} of {} differ:\n{}",
        diffs.len(),
        cases.len(),
        diffs.join("\n")
    );
    let leftover: Vec<_> = std::fs::read_dir(home.path()).unwrap().collect();
    assert!(
        leftover.is_empty(),
        "a refused relay serve wrote into the home: {leftover:?}"
    );
}
