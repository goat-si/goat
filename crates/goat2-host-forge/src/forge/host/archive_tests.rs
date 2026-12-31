use super::*;
use crate::forge::credentials::CredentialMetadata;
use crate::forge::native::replay::{Exchange, ReplayServer};
use crate::secrets::SecretValue;

const TOKEN: &str = "canary-token-of-this-machine";
const ROUTE: &str = "/repos/goat-si/private/zipball/0123";

fn account() -> CredentialSnapshot {
    let metadata = CredentialMetadata {
        provider: "github".into(),
        origin: "https://github.com".into(),
        account: Some("jun".into()),
        secret_kind: None,
    };
    CredentialSnapshot::external(metadata, SecretValue::new(TOKEN)).unwrap()
}

/// The token goes to the API only. The address it answers with is used once, without the token, and only on the host
/// GitHub keeps its archives on.
#[tokio::test]
async fn an_archive_is_read_without_the_token_and_only_where_archives_are() {
    let zip = |status| {
        let zip = Exchange::new("GET", "/legacy.zip/0123?token=five-minutes", status);
        zip.expect_absent("authorization").body_text("PK-archive")
    };
    let archives = ReplayServer::start(vec![zip(200), zip(503)], TOKEN).await;
    let elsewhere = ReplayServer::start(Vec::new(), TOKEN).await;
    let there = |server: &ReplayServer, path: &str| {
        let to = format!("{}{path}", server.origin());
        let asked = Exchange::new("GET", ROUTE, 302).header("location", &to);
        asked.expect_header("authorization", &format!("Bearer {TOKEN}"))
    };
    let moved = Exchange::new("GET", ROUTE, 301).header("location", "{{origin}}/moved");
    let api = ReplayServer::start(
        vec![
            there(&archives, "/legacy.zip/0123?token=five-minutes"),
            there(&archives, "/legacy.zip/0123?token=five-minutes"),
            there(&elsewhere, "/legacy.zip/0123?token=five-minutes"),
            Exchange::new("GET", ROUTE, 404),
            moved,
        ],
        TOKEN,
    )
    .await;
    let account = account();
    let read = || archive(api.origin(), archives.origin(), &account, ROUTE, 1024);

    assert_eq!(read().await.unwrap(), b"PK-archive");
    let busy = read().await.unwrap_err();
    assert!(!format!("{busy} {busy:?}").contains("five-minutes"));
    for refused in [
        ForgeError::Transport,
        ForgeError::NotFound,
        ForgeError::Transport,
    ] {
        let error = read().await.unwrap_err();
        assert_eq!(error, refused);
        let said = format!("{error} {error:?}");
        assert!(!said.contains(TOKEN) && !said.contains("five-minutes"));
    }
    assert!(elsewhere.received().is_empty());
    api.finish().unwrap();
    archives.finish().unwrap();
}
