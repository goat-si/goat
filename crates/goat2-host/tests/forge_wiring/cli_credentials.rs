//! The forge reads the user's GitHub CLI login when GOAT stores no credential (lane F, 2026-12-07:
//! the PR panel said "No forge credential is configured for this host." on a Mac signed in with gh).
//! A fake gh answers; nothing reads the real environment, keychain or network.

use super::*;
use goat2_host::forge::cli_credentials::CliCredentialConfig;

const FAKE_GH: &str = r#"#!/bin/sh
# The fake finds its own tools; the PATH it was given may hold none (and never a real gh).
PATH=$PATH:/usr/bin:/bin; export PATH
dir="$(dirname "$0")"
case "$1 $2" in
  "auth token")
    if [ "$5" = "--user" ]; then
      if [ -f "$dir/token-$4-$6" ]; then cat "$dir/token-$4-$6"; exit 0; fi
      exit 1
    fi
    if [ -f "$dir/token-$4" ]; then cat "$dir/token-$4"; exit 0; fi
    echo "no oauth token found for $4" >&2; exit 1;;
  "api --hostname")
    [ "$GH_TOKEN" = "tok-octocat-cli" ] && { echo octocat; exit 0; }
    [ "$GH_TOKEN" = "tok-bob-cli" ] && { echo bob; exit 0; }
    echo "HTTP 401: Bad credentials" >&2; exit 1;;
esac
exit 1
"#;

fn fake_gh(dir: &Path) -> CliCredentialConfig {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("gh"), FAKE_GH).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    CliCredentialConfig {
        gh_program: None,
        // A service PATH without gh's folder (as launchd's lacks Homebrew); gh is found in an install
        // folder. Not /usr/bin: Linux machines often have a real gh there.
        env: Some(std::collections::HashMap::from([
            (
                "PATH".to_owned(),
                std::ffi::OsString::from("/nonexistent-goat-test-path"),
            ),
            ("HOME".to_owned(), dir.as_os_str().to_owned()),
        ])),
        search_dirs: Some(vec![bin]),
        timeout: None,
    }
}

#[tokio::test]
async fn settings_choice_reaches_gh_and_unavailable_choice_fails_closed() {
    let (_repo_dir, _bare, work) = init_repo_with_origin();
    run_git(
        &work,
        &[
            "remote",
            "set-url",
            "origin",
            "git@github.com:owner/repo.git",
        ],
    );
    let data = tempfile::tempdir().unwrap();
    let gh_home = tempfile::tempdir().unwrap();
    let cli = fake_gh(gh_home.path());
    std::fs::write(
        gh_home.path().join("bin/token-github.com-bob"),
        "tok-bob-cli\n",
    )
    .unwrap();
    let backend = Arc::new(MockScopedBackend {
        calls: AtomicUsize::new(0),
        involvements: Mutex::new(Vec::new()),
        detail: Mutex::new(sample_detail(PullRequestChecksState::Passing, "success")),
        expected_token: "tok-bob-cli".into(),
    });
    let (host, mut ws, server) = start_ws_host_with_config(
        data.path(),
        Some(cli_host_config(backend.clone(), Some(cli))),
    )
    .await;
    let _thread = start_thread(&host, &work).await;
    let cwd = work.to_string_lossy().into_owned();
    send_json(&mut ws, json!({"type":"update_settings","reqId":"choose-bob","clientRequestId":"choose-bob","githubAccountChoices":{"GitHub.com":"bob","other.example":"carol"}})).await;
    assert_eq!(
        recv_until(&mut ws, |v| v["reqId"] == "choose-bob").await["ok"],
        true
    );
    send_json(&mut ws, json!({"type":"update_settings","reqId":"patch-bob","clientRequestId":"patch-bob","githubAccountChoicePatch":{"GitHub.com":"bob"}})).await;
    assert_eq!(
        recv_until(&mut ws, |v| v["reqId"] == "patch-bob").await["ok"],
        true
    );
    let saved: Value =
        serde_json::from_slice(&std::fs::read(data.path().join("settings.json")).unwrap()).unwrap();
    assert_eq!(
        saved["settings"]["githubAccountChoices"]["other.example"],
        "carol"
    );
    send_json(&mut ws, json!({"type":"update_settings","reqId":"invalid-host","clientRequestId":"invalid-host","githubAccountChoices":{"https://evil":"bob"}})).await;
    assert_eq!(
        recv_until(&mut ws, |v| v["reqId"] == "invalid-host").await["ok"],
        false
    );
    send_json(&mut ws, get_frame("read-bob", &cwd)).await;
    let read_bob = recv_until(&mut ws, |v| v["reqId"] == "read-bob").await;
    assert_eq!(read_bob["ok"], true, "{read_bob}");
    let calls = backend.calls.load(Ordering::SeqCst);
    send_json(&mut ws, json!({"type":"update_settings","reqId":"choose-missing","clientRequestId":"choose-missing","githubAccountChoices":{"github.com":"missing"}})).await;
    assert_eq!(
        recv_until(&mut ws, |v| v["reqId"] == "choose-missing").await["ok"],
        true
    );
    send_json(&mut ws, get_frame("read-missing", &cwd)).await;
    let reply = recv_until(&mut ws, |v| v["reqId"] == "read-missing").await;
    assert_eq!(reply["ok"], false);
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("missing")
    );
    send_json(&mut ws, json!({"type":"pull_request_list","reqId":"list-missing","clientRequestId":"list-missing","cwd":cwd,"state":"all","involvement":"all","limit":20})).await;
    let list = recv_until(&mut ws, |v| v["reqId"] == "list-missing").await;
    assert!(
        list["error"]["message"]
            .as_str()
            .unwrap()
            .contains("missing")
    );
    assert_eq!(backend.calls.load(Ordering::SeqCst), calls);
    host.shutdown().await;
    server.abort();
}

fn cli_host_config(
    backend: Arc<MockScopedBackend>,
    cli: Option<CliCredentialConfig>,
) -> ForgeHostConfig {
    ForgeHostConfig {
        service: Some(ForgeService::with_credentials(backend)),
        pr_driver: Some(MockPrDriver::new()),
        poll: ForgePollCadence {
            open_interval: Duration::from_secs(600),
            checks_pending_interval: Duration::from_secs(600),
            merged_interval: Duration::from_secs(600),
        },
        cli_credentials: cli,
        ..Default::default()
    }
}

fn get_frame(id: &str, cwd: &str) -> Value {
    json!({
        "type": "pull_request_get", "reqId": id, "clientRequestId": id, "cwd": cwd,
        "pullRequest": {"host": "github.com", "repository": "owner/repo", "number": 42},
        "includeDetail": true, "refresh": true,
    })
}

#[tokio::test]
async fn pull_request_reads_use_the_gh_login_when_no_credential_is_stored() {
    let (_repo_dir, _bare, work) = init_repo_with_origin();
    run_git(
        &work,
        &[
            "remote",
            "set-url",
            "origin",
            "git@github.com:owner/repo.git",
        ],
    );
    let data = tempfile::tempdir().unwrap();
    let gh_home = tempfile::tempdir().unwrap();
    let cli = fake_gh(gh_home.path());
    let backend = Arc::new(MockScopedBackend {
        calls: AtomicUsize::new(0),
        involvements: Mutex::new(Vec::new()),
        detail: Mutex::new(sample_detail(PullRequestChecksState::Passing, "success")),
        expected_token: "tok-octocat-cli".into(),
    });
    let (host, mut ws, server) = start_ws_host_with_config(
        data.path(),
        Some(cli_host_config(backend.clone(), Some(cli))),
    )
    .await;
    let _thread = start_thread(&host, &work).await;
    let cwd = work.to_string_lossy().into_owned();

    // Not signed in: the panel says what to run on this host, and no read is dispatched.
    send_json(&mut ws, get_frame("signed-out", &cwd)).await;
    let reply = recv_until(&mut ws, |v| v["reqId"] == "signed-out").await;
    assert_eq!(reply["ok"], false, "{reply}");
    let message = reply["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("gh auth login --hostname github.com"),
        "{reply}"
    );
    send_json(&mut ws, json!({"type":"pull_request_list","reqId":"list-out","clientRequestId":"list-out","cwd":cwd,"state":"all","involvement":"all","limit":20})).await;
    let list = recv_until(&mut ws, |v| v["reqId"] == "list-out").await;
    assert_eq!(list["error"]["reason"], "authentication_required", "{list}");
    assert!(
        list["error"]["message"]
            .as_str()
            .unwrap()
            .contains("gh auth login"),
        "{list}"
    );
    assert_eq!(backend.calls.load(Ordering::SeqCst), 0);

    // gh auth login, then Retry: the same host now reads through the CLI token.
    std::fs::write(
        gh_home.path().join("bin").join("token-github.com"),
        "tok-octocat-cli\n",
    )
    .unwrap();
    send_json(&mut ws, get_frame("signed-in", &cwd)).await;
    let reply = recv_until(&mut ws, |v| v["reqId"] == "signed-in").await;
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["value"]["pullRequestDetail"]["headSha"], "deadbeef");
    send_json(&mut ws, json!({"type":"pull_request_list","reqId":"list-in","clientRequestId":"list-in","cwd":cwd,"state":"all","involvement":"all","limit":20})).await;
    let list = recv_until(&mut ws, |v| v["reqId"] == "list-in").await;
    assert_eq!(list["ok"], true, "{list}");
    assert!(backend.calls.load(Ordering::SeqCst) >= 2);
    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn without_the_cli_login_an_empty_store_keeps_the_old_answer() {
    // The base behavior this lane fixes: an empty store and no CLI login source.
    let (_repo_dir, _bare, work) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let backend = Arc::new(MockScopedBackend {
        calls: AtomicUsize::new(0),
        involvements: Mutex::new(Vec::new()),
        detail: Mutex::new(sample_detail(PullRequestChecksState::Passing, "success")),
        expected_token: "unused".into(),
    });
    let (host, mut ws, server) =
        start_ws_host_with_config(data.path(), Some(cli_host_config(backend.clone(), None))).await;
    let _thread = start_thread(&host, &work).await;
    send_json(&mut ws, get_frame("no-cli", &work.to_string_lossy())).await;
    let reply = recv_until(&mut ws, |v| v["reqId"] == "no-cli").await;
    assert_eq!(
        reply["error"]["message"], "No forge credential is configured for this host.",
        "{reply}"
    );
    assert_eq!(backend.calls.load(Ordering::SeqCst), 0);
    host.shutdown().await;
    server.abort();
}
