use std::collections::HashMap;
use std::ffi::OsString;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::*;

const TOKEN: &str = "CANARY-gitea-token-1";

/// Answers the viewer read from a fixed (origin, token) -> account table; no network.
#[derive(Default)]
struct FakeReader {
    accounts: HashMap<(String, String), String>,
    calls: Mutex<Vec<String>>,
}

#[async_trait]
impl GiteaAccountReader for FakeReader {
    async fn account(&self, origin: &str, token: &SecretValue) -> Result<String, CredentialError> {
        self.calls.lock().unwrap().push(origin.to_owned());
        self.accounts
            .get(&(origin.to_owned(), token.expose().to_owned()))
            .cloned()
            .ok_or(CredentialError::Unavailable)
    }
}

fn reader(entries: &[(&str, &str, &str)]) -> Arc<FakeReader> {
    Arc::new(FakeReader {
        accounts: entries
            .iter()
            .map(|(o, t, a)| (((*o).to_owned(), (*t).to_owned()), (*a).to_owned()))
            .collect(),
        calls: Mutex::default(),
    })
}

fn env(pairs: &[(&str, &str)]) -> Option<HashMap<String, OsString>> {
    Some(
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), OsString::from(*v)))
            .collect(),
    )
}

fn credentials(
    pairs: &[(&str, &str)],
    tea: Option<&str>,
    reader: Arc<FakeReader>,
) -> (Arc<GiteaCredentials>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yml");
    if let Some(text) = tea {
        std::fs::write(&path, text).unwrap();
    }
    let config = GiteaCredentialConfig {
        env: env(pairs),
        tea_config: Some(path),
    };
    (GiteaCredentials::new(config, reader), dir)
}

fn tea(logins: &str) -> String {
    format!(
        "logins:\n{logins}preferences:\n    editor: false\n    flag_defaults:\n        remote: \"\"\n"
    )
}

#[tokio::test]
async fn environment_token_is_bound_to_its_server_url_and_verified() {
    let fake = reader(&[("https://gitea.example.com", TOKEN, "alice")]);
    let (creds, _dir) = credentials(
        &[
            ("GITEA_TOKEN", TOKEN),
            ("GITEA_SERVER_URL", "https://gitea.example.com/"),
        ],
        None,
        fake.clone(),
    );
    let source = creds
        .source_for("Gitea.Example.com")
        .await
        .expect("configured host");
    let snapshot = source.snapshot().await.unwrap();
    assert_eq!(snapshot.identity().provider(), "forgejo");
    assert_eq!(snapshot.identity().origin(), "https://gitea.example.com");
    assert_eq!(snapshot.identity().account(), Some("alice"));
    assert_eq!(snapshot.value().map(SecretValue::expose), Some(TOKEN));
    // Another host never gets this token, and is not even called Gitea.
    assert!(creds.source_for("github.com").await.is_none());
    assert!(creds.resolve("github.com").await.is_err());
    assert!(!format!("{snapshot:?}{creds:?}{:?}", creds.config).contains(TOKEN));
}

#[tokio::test]
async fn a_token_without_a_server_url_configures_nothing() {
    let (creds, _dir) = credentials(&[("GITEA_TOKEN", TOKEN)], None, reader(&[]));
    assert!(creds.source_for("gitea.example.com").await.is_none());
    assert!(creds.resolve("gitea.example.com").await.is_err());
}

#[tokio::test]
async fn gt_host_variable_without_scheme_binds_https() {
    let fake = reader(&[("https://git.corp.test", TOKEN, "bob")]);
    let (creds, _dir) = credentials(
        &[("GITEA_TOKEN", TOKEN), ("GITEA_CLI_HOST", "git.corp.test")],
        None,
        fake,
    );
    let snapshot = creds.resolve("git.corp.test").await.unwrap();
    assert_eq!(snapshot.identity().origin(), "https://git.corp.test");
}

#[tokio::test]
async fn tea_default_login_wins_and_ambiguous_logins_fail_closed() {
    let logins = tea(concat!(
        "    - name: one\n      url: http://gitea.local:3000\n      token: tok-one\n      default: false\n      user: one\n",
        "    - name: two\n      url: \"http://gitea.local:3000\"\n      token: 'tok-two'\n      default: true\n      user: two\n      created: 1700000000\n",
    ));
    let fake = reader(&[
        ("http://gitea.local:3000", "tok-one", "one"),
        ("http://gitea.local:3000", "tok-two", "two"),
    ]);
    let (creds, _dir) = credentials(&[], Some(&logins), fake);
    let snapshot = creds.resolve("gitea.local:3000").await.unwrap();
    assert_eq!(snapshot.identity().origin(), "http://gitea.local:3000");
    assert_eq!(snapshot.identity().account(), Some("two"));
    // The port is part of the host: the default-port host is a different server.
    assert!(creds.source_for("gitea.local").await.is_none());

    let ambiguous = logins.replace("default: true", "default: false");
    let (creds, _dir) = credentials(&[], Some(&ambiguous), reader(&[]));
    assert!(creds.source_for("gitea.local:3000").await.is_some());
    assert!(matches!(
        creds.resolve("gitea.local:3000").await,
        Err(CredentialError::Unavailable)
    ));
}

#[tokio::test]
async fn tea_login_recording_another_user_yields_no_snapshot() {
    let logins = tea(
        "    - name: g\n      url: https://gitea.example.com\n      token: tok\n      user: alice\n",
    );
    let fake = reader(&[("https://gitea.example.com", "tok", "mallory")]);
    let (creds, _dir) = credentials(&[], Some(&logins), fake);
    assert!(creds.resolve("gitea.example.com").await.is_err());
}

#[tokio::test]
async fn subpath_nested_and_unreadable_tea_logins_are_skipped() {
    let logins = tea(concat!(
        "    - name: sub\n      url: https://example.com/gitea\n      token: tok-sub\n",
        "    - name: nested\n      url: https://nested.test\n      token: tok-n\n      extra:\n          key: v\n",
        "    - name: block\n      url: https://block.test\n      token: |\n          tok-b\n",
        "    - name: ok\n      url: https://ok.test\n      token: \"tok-\\\"ok\"\n",
    ));
    let logins = parse_tea_logins(&logins);
    let origins: Vec<&str> = logins.iter().map(|l| l.origin.as_str()).collect();
    assert_eq!(origins, ["https://ok.test"]);
    assert_eq!(logins[0].token.expose(), "tok-\"ok");
}

#[tokio::test]
async fn account_cache_is_keyed_by_origin_and_token() {
    let fake = reader(&[
        ("https://a.gitea.test", TOKEN, "alice"),
        ("https://b.gitea.test", TOKEN, "bob"),
    ]);
    let (creds, _dir) = credentials(
        &[
            ("GITEA_SERVER_TOKEN", TOKEN),
            ("GITEA_SERVER_URL", "https://a.gitea.test"),
            ("GITEA_TOKEN", TOKEN),
            ("GITEA_INSTANCE_URL", "https://b.gitea.test"),
        ],
        None,
        fake.clone(),
    );
    for _ in 0..2 {
        assert_eq!(
            creds
                .resolve("a.gitea.test")
                .await
                .unwrap()
                .identity()
                .account(),
            Some("alice")
        );
        assert_eq!(
            creds
                .resolve("b.gitea.test")
                .await
                .unwrap()
                .identity()
                .account(),
            Some("bob")
        );
    }
    assert_eq!(fake.calls.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_failed_or_invalid_account_read_yields_no_snapshot() {
    let (creds, _dir) = credentials(
        &[
            ("GITEA_TOKEN", TOKEN),
            ("GITEA_SERVER_URL", "https://gitea.example.com"),
        ],
        None,
        reader(&[]),
    );
    assert!(creds.resolve("gitea.example.com").await.is_err());
    let fake = reader(&[("https://gitea.example.com", TOKEN, "bad name")]);
    let (creds, _dir) = credentials(
        &[
            ("GITEA_TOKEN", TOKEN),
            ("GITEA_SERVER_URL", "https://gitea.example.com"),
        ],
        None,
        fake,
    );
    assert!(creds.resolve("gitea.example.com").await.is_err());
}

#[tokio::test]
async fn each_environment_token_is_bound_to_one_server_whatever_host_is_asked() {
    // GITEA_TOKEN belongs to server A (GITEA_CLI_HOST wins); GITEA_SERVER_URL names server B for
    // GITEA_SERVER_TOKEN. Resolving B must never send A's token to B.
    let fake = reader(&[
        ("https://a.gitea.test", "tok-a", "alice"),
        ("https://b.gitea.test", "tok-b", "bob"),
    ]);
    let pairs = [
        ("GITEA_TOKEN", "tok-a"),
        ("GITEA_CLI_HOST", "https://a.gitea.test"),
        ("GITEA_SERVER_TOKEN", "tok-b"),
        ("GITEA_SERVER_URL", "https://b.gitea.test"),
    ];
    let (creds, _dir) = credentials(&pairs, None, fake.clone());
    let b = creds.resolve("b.gitea.test").await.unwrap();
    assert_eq!(b.value().map(SecretValue::expose), Some("tok-b"));
    let a = creds.resolve("a.gitea.test").await.unwrap();
    assert_eq!(a.value().map(SecretValue::expose), Some("tok-a"));

    // Without GITEA_SERVER_TOKEN, GITEA_SERVER_URL does not make B a server for GITEA_TOKEN.
    let fake = reader(&[("https://b.gitea.test", "tok-a", "mallory")]);
    let (creds, _dir) = credentials(&[pairs[0], pairs[1], pairs[3]], None, fake.clone());
    assert!(creds.source_for("b.gitea.test").await.is_none());
    assert!(creds.resolve("b.gitea.test").await.is_err());
    assert!(fake.calls.lock().unwrap().is_empty());
}
