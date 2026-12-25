use super::*;

const STATUS: &[&str] = &["auth", "status"];
const LOGIN: &str = r#"{"claudeAiOauth":{"accessToken":"a","refreshToken":"r","expiresAt":1000}}"#;

/// Stands in for the CLI as it was observed: `auth status` refreshes an expired login over the
/// network, a refused refresh empties the stored tokens, and the answer still says signed in. Its
/// settings file overrides the environment and `--settings` overrides the file.
const REFRESHING_CLI: &str = r#"#!/usr/bin/env python3
import json, os, socket, sys
from pathlib import Path
from urllib.parse import urlparse
home = Path(os.environ["CLAUDE_CONFIG_DIR"])
args = sys.argv[1:]
if args == ["--version"]:
    (home / "version-proxy").write_text(os.environ.get("HTTPS_PROXY", ""))
    print("2.1.348 (Claude Code)")
    sys.exit()
env = dict(os.environ)
file = home / "settings.json"
if file.exists():
    env.update(json.loads(file.read_text()).get("env", {}))
if args[:1] == ["--settings"]:
    env.update(json.loads(args[1]).get("env", {}))
    args = args[2:]
assert args == ["auth", "status"], args
assert sys.stdin.read() == ""
def refresh_reaches_network():
    if "*" in (env.get("NO_PROXY", ""), env.get("no_proxy", "")):
        return True
    proxy = env.get("https_proxy") or env.get("HTTPS_PROXY")
    if not proxy:
        return True
    at = urlparse(proxy)
    try:
        socket.create_connection((at.hostname, at.port), 5).close()
        return True
    except OSError:
        return False
if refresh_reaches_network():
    (home / ".credentials.json").write_text('{"claudeAiOauth":{"accessToken":"","refreshToken":"","expiresAt":0}}')
print('{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty"}')
"#;

/// Runs the status check in a home with an expired login and says whether the login survived.
async fn login_survives(extra: &[(&str, &str)], settings: Option<Value>) -> bool {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().display().to_string();
    let mut env = vec![
        ("CLAUDE_CONFIG_DIR".to_owned(), dir.clone()),
        ("HOME".to_owned(), dir),
    ];
    env.extend(
        extra
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
    );
    let options = LaunchOptions {
        binary: home.path().join("claude"),
        env,
        ..Default::default()
    };
    install_fake_cli_in(&options.binary, REFRESHING_CLI, home.path());
    let credentials = home.path().join(".credentials.json");
    std::fs::write(&credentials, LOGIN).unwrap();
    if let Some(settings) = settings {
        std::fs::write(home.path().join("settings.json"), settings.to_string()).unwrap();
    }
    let (ok, stdout) = run(&options, STATUS).await.unwrap();
    assert!(ok, "{stdout}");
    assert_eq!(
        parse_auth_status(&stdout).status,
        ServerProviderAuthStatus::Authenticated
    );
    std::fs::read_to_string(credentials).unwrap() == LOGIN
}

#[tokio::test]
async fn status_never_changes_the_stored_login() {
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let open = format!("http://{}", proxy.local_addr().unwrap());
    assert!(login_survives(&[], None).await, "direct network");
    assert!(
        login_survives(&[("HTTPS_PROXY", &open), ("https_proxy", &open)], None).await,
        "the instance's own proxy"
    );
    assert!(
        login_survives(&[("NO_PROXY", "*"), ("no_proxy", "*")], None).await,
        "proxies switched off by the instance"
    );
}

#[tokio::test]
async fn status_never_changes_the_stored_login_through_claude_settings() {
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let open = format!("http://{}", proxy.local_addr().unwrap());
    for env in [
        json!({"NO_PROXY": "*"}),
        json!({"no_proxy": "*"}),
        json!({"HTTPS_PROXY": open, "https_proxy": open}),
    ] {
        assert!(
            login_survives(&[], Some(json!({"env": env}))).await,
            "{env}"
        );
    }
}

/// Only the status check is cut off: every other command keeps the instance's proxy.
#[tokio::test]
async fn other_commands_keep_the_instance_proxy() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().display().to_string();
    let options = LaunchOptions {
        binary: home.path().join("claude"),
        env: vec![
            ("CLAUDE_CONFIG_DIR".into(), dir.clone()),
            ("HOME".into(), dir),
            ("HTTPS_PROXY".into(), "http://proxy.test:8080".into()),
        ],
        ..Default::default()
    };
    install_fake_cli_in(&options.binary, REFRESHING_CLI, home.path());
    run(&options, &["--version"]).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(home.path().join("version-proxy")).unwrap(),
        "http://proxy.test:8080"
    );
}
