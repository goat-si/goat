//! The fake codex answers the host's title-generation calls (mcp list, exec) without taking a
//! recording claim, so the app-server process a scenario's turn needs still gets claim-0
//! (lane D, after goat2 ac5d421 started automatic titles).
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn fake() -> Command {
    let transcript = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scenarios/simple_turn/transcripts/codex.ndjson");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_goat2-parity-fake-codex"));
    cmd.env("GOAT2_PARITY_FAKE_TRANSCRIPT", transcript);
    cmd
}

/// Removes the test's folder however the test ends.
struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn title_calls_take_no_claim_and_the_app_server_still_gets_claim_0() {
    let dir =
        Dir(std::env::temp_dir().join(format!("goat2-parity-fake-exec-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let fake_dir = dir.0.join("fake");
    let answer = dir.0.join("answer.json");

    let mcp = fake()
        .env("GOAT2_PARITY_FAKE_DIR", &fake_dir)
        .args(["-c", "x=1", "mcp", "list", "--json"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(mcp.status.success(), "{mcp:?}");
    assert_eq!(String::from_utf8_lossy(&mcp.stdout).trim(), "[]");

    let mut exec = fake()
        .env("GOAT2_PARITY_FAKE_DIR", &fake_dir)
        .args([
            "exec",
            "--ephemeral",
            "--model",
            "m",
            "--output-schema",
            "s.json",
        ])
        .arg("--output-last-message")
        .arg(&answer)
        .arg("-")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    exec.stdin
        .take()
        .unwrap()
        .write_all(b"Generate a title")
        .unwrap();
    assert!(exec.wait().unwrap().success());
    let title: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&answer).unwrap()).unwrap();
    assert!(title["title"].is_string(), "{title}");
    assert_eq!(title["needsRefinement"], false);
    let calls = std::fs::read_to_string(fake_dir.join("exec-calls.jsonl")).unwrap();
    assert_eq!(calls.lines().count(), 2, "{calls}");
    let claims = |d: &Path| {
        std::fs::read_dir(d)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("claim-")
            })
            .count()
    };
    assert_eq!(claims(&fake_dir), 0, "a title call took a claim");

    // The app-server opens the recording and claims its first session; closing stdin ends it.
    let server = fake()
        .env("GOAT2_PARITY_FAKE_DIR", &fake_dir)
        .arg("app-server")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    let _ = server;
    assert!(
        fake_dir.join("claim-0").is_file(),
        "the app-server got claim-0"
    );
    assert_eq!(claims(&fake_dir), 1);
}
