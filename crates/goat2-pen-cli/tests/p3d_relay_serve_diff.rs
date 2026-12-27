//! P3-D: `relay serve` refuses a bad command line exactly as Go's `goat2-pen relay serve` does (exit code, stdout,
//! stderr with the flag package's usage), and `-h` prints the same usage. Both binaries run with a scratch `HOME`
//! and a cleared environment; neither gets far enough to listen. The webhook listener is only in the Rust relay (#6402), so
//! its flags are taken out of the Rust usage before the comparison, and nothing else is.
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
            .env("GOTOOLCHAIN", "local")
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

/// The decoder's own words after "invalid JSON: " differ between Go's encoding/json and serde_json (a documented
/// difference); everything before them, the exit code and stdout must match.
fn json_reason((code, out, err): (Option<i32>, String, String)) -> (Option<i32>, String, String) {
    let err = match err.find("invalid JSON: ") {
        Some(i) => format!("{}invalid JSON: <decoder message>\n", &err[..i]),
        None => err,
    };
    (code, out, err)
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

/// The flags only the Rust relay has, in the usage's order.
const RUST_ONLY_FLAGS: [&str; 6] = [
    "webhook-cert",
    "webhook-host",
    "webhook-key",
    "webhook-listen",
    "webhook-state",
    "webhook-store-deadline-ms",
];

/// Takes the entries of [RUST_ONLY_FLAGS] (the flag's line and its indented description) out of a printed usage. A usage
/// lists all of them or, when none was printed, none: any other Rust-only flag stays in and fails the comparison.
fn without_rust_only_flags(
    (code, out, err): (Option<i32>, String, String),
) -> (Option<i32>, String, String) {
    let mut taken = Vec::new();
    let mut skipping = false;
    let mut kept = String::new();
    for line in err.split_inclusive('\n') {
        if let Some(entry) = line.strip_prefix("  -") {
            let name = entry.split_whitespace().next().unwrap_or_default();
            skipping = RUST_ONLY_FLAGS.contains(&name);
            if skipping {
                taken.push(name.to_owned());
            }
        } else if !line.starts_with("    ") {
            skipping = false;
        }
        if !skipping {
            kept.push_str(line);
        }
    }
    assert!(
        taken.is_empty() || taken == RUST_ONLY_FLAGS,
        "the usage lists {taken:?} of the Rust-only flags"
    );
    (code, out, kept)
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
    // A key list whose `x` is a number beside a good `pub`: Go refuses it as invalid JSON.
    let keys = tempfile::tempdir().unwrap();
    let numeric_x = keys.path().join("numeric-x.json");
    std::fs::write(
        &numeric_x,
        r#"{"keys":[{"kid":"k","pub":"AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE","x":7}]}"#,
    )
    .unwrap();
    let numeric_x = numeric_x.to_str().unwrap().to_owned();
    let plain = ["--plain", "--listen", "127.0.0.1:0"];
    let with = |extra: &[&str]| -> Vec<String> {
        plain.iter().chain(extra).map(|a| (*a).to_owned()).collect()
    };
    let more: Vec<Vec<String>> = vec![
        with(&["--ws-ticket-allowed-origins", "https://x%zz.test"]),
        with(&["--ws-ticket-allowed-origins", "https://x%41.test"]),
        with(&["--ws-ticket-allowed-origins", "https://a.test?q=1"]),
        with(&["--ws-ticket-allowed-origins", "https://a.test:x"]),
        with(&["--ws-ticket-allowed-origins", "http://[::2]:80"]),
        with(&["--ws-ticket-allowed-origins", "https://a:b:443"]),
        with(&["--ws-ticket-allowed-origins", "https://a[::1]:443"]),
        with(&["--ws-ticket-allowed-origins", "https://[[::1]"]),
        with(&["--ws-ticket-allowed-origins", "https://[::1][::2]"]),
        with(&["--ws-ticket-allowed-origins", "https://a:42:"]),
        with(&["--ws-ticket-allowed-origins", "https://[1.2.3.4]"]),
        with(&["--ws-ticket-allowed-origins", "https://[fe80::1%25]"]),
        with(&[
            "--ws-ticket-allowed-origins",
            "http://[fe80::1%25eth0]:8443",
        ]),
        with(&["--entitlement-keys-file", &numeric_x]),
        with(&[
            "--quota-fps",
            "-1",
            "--max-sockets",
            "0x10",
            "--max-per-ip",
            "0",
        ]),
        with(&["--max-sockets", "1_000", "--max-per-ip", "0"]),
        vec!["--quota-fps".into(), "+NaN".into()],
        vec!["--quota-fps".into(), "-nan".into()],
        vec!["--quota-fps".into(), "+Inf".into()],
    ];
    let all: Vec<Vec<&str>> = cases
        .iter()
        .map(|c| c.to_vec())
        .chain(more.iter().map(|c| c.iter().map(String::as_str).collect()))
        .collect();
    let mut diffs = Vec::new();
    let mut recorded = Vec::new();
    for args in &all {
        let g = json_reason(run(go(), home.path(), args));
        let stable_args: Vec<String> = args
            .iter()
            .map(|arg| {
                arg.replace(&home.path().to_string_lossy().to_string(), "<HOME>")
                    .replace(&keys.path().to_string_lossy().to_string(), "<KEYS>")
            })
            .collect();
        recorded.push((stable_args, g.clone()));
        let r = without_rust_only_flags(json_reason(run(rust(), home.path(), args)));
        if g != r {
            diffs.push(format!("{args:?}\n  go:   {g:?}\n  rust: {r:?}"));
        }
    }
    assert!(
        diffs.is_empty(),
        "{} of {} differ:\n{}",
        diffs.len(),
        all.len(),
        diffs.join("\n")
    );
    if std::env::var_os("PEN_GO_RECORD").is_some() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/go_recorded/p3d_relay_serve.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_vec(&recorded).unwrap()).unwrap();
    }
    let leftover: Vec<_> = std::fs::read_dir(home.path()).unwrap().collect();
    assert!(
        leftover.is_empty(),
        "a refused relay serve wrote into the home: {leftover:?}"
    );
}
