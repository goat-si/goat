use super::*;
use crate::forge::credentials::CredentialMetadata;
use crate::forge::native::replay::{Exchange, ReplayServer};
use crate::secrets::SecretValue;

const TOKEN: &str = "canary-token-of-this-machine";
const ROUTE: &str = "/repos/goat-si/private/releases/assets/7";
const SIGNED: &str = "/file/7?sig=five-minutes";

fn account() -> CredentialSnapshot {
    let metadata = CredentialMetadata {
        provider: "github".into(),
        origin: "https://github.com".into(),
        account: Some("jun".into()),
        secret_kind: None,
    };
    CredentialSnapshot::external(metadata, SecretValue::new(TOKEN)).unwrap()
}

fn with_token(path: &str, status: u16) -> Exchange {
    Exchange::new("GET", path, status).expect_header("authorization", &format!("Bearer {TOKEN}"))
}

#[tokio::test]
async fn a_release_file_is_read_without_the_token_from_a_file_host_in_one_step() {
    let file = |status| Exchange::new("GET", SIGNED, status).expect_absent("authorization");
    let files = ReplayServer::start(
        vec![
            file(200).body_text("PK-app"),
            file(200).body_text(&"x".repeat(65)),
            file(302).header("location", "{{origin}}/third"),
            file(403),
        ],
        TOKEN,
    )
    .await;
    let elsewhere = ReplayServer::start(Vec::new(), TOKEN).await;
    let sent_to = |server: &ReplayServer| {
        let to = format!("{}{SIGNED}", server.origin());
        with_token(ROUTE, 302).header("location", &to)
    };
    let api = ReplayServer::start(
        vec![
            sent_to(&files),
            sent_to(&files),
            sent_to(&files),
            sent_to(&files),
            sent_to(&elsewhere),
            with_token(ROUTE, 302),
            with_token(ROUTE, 404),
            with_token(ROUTE, 200).body_text("PK-direct"),
        ],
        TOKEN,
    )
    .await;
    let account = account();
    let is_file_host = |to: &url::Url| to.origin().ascii_serialization() == files.origin();
    let read = || asset(api.origin(), is_file_host, &account, ROUTE, 64);

    assert_eq!(read().await.unwrap(), b"PK-app");
    for refused in [
        ForgeError::PayloadTooLarge,
        ForgeError::Transport,
        ForgeError::Forbidden,
        ForgeError::Transport,
        ForgeError::Transport,
        ForgeError::NotFound,
    ] {
        let error = read().await.unwrap_err();
        assert_eq!(error, refused);
        let said = format!("{error} {error:?}");
        assert!(!said.contains(TOKEN) && !said.contains("five-minutes"));
    }
    assert_eq!(read().await.unwrap(), b"PK-direct");
    assert!(elsewhere.received().is_empty());
    api.finish().unwrap();
    files.finish().unwrap();
}

#[tokio::test]
async fn a_release_is_found_by_its_tag_or_as_the_latest_one() {
    let shown = json!({
        "tag_name": "v1.2.0", "target_commitish": "main", "draft": false, "prerelease": false,
        "assets": [
            {"id": 7, "name": "app-v1.2.0.zip", "digest": "sha256:ab", "size": 1},
            {"id": 8, "name": "SHA256SUMS", "digest": null}
        ]
    });
    let releases = "/repos/goat-si/private/releases";
    let found = |which: &str| with_token(&format!("{releases}/{which}"), 200);
    let api = ReplayServer::start(
        vec![
            found("latest").body_text(&shown.to_string()),
            found("tags/v1.2.0").body_text(&shown.to_string()),
            with_token(&format!("{releases}/tags/a%2Fb%3Fc"), 404),
        ],
        TOKEN,
    )
    .await;
    let account = account();
    for which in [&["latest"][..], &["tags", "v1.2.0"]] {
        let read = release(api.origin(), &account, "goat-si/private", which).await;
        let read = read.unwrap();
        assert_eq!((read.tag_name.as_str(), read.assets[0].id), ("v1.2.0", 7));
        assert_eq!(read.assets[0].digest.as_deref(), Some("sha256:ab"));
        assert_eq!(read.assets[1].digest, None);
    }
    let odd = release(
        api.origin(),
        &account,
        "goat-si/private",
        &["tags", "a/b?c"],
    )
    .await;
    assert_eq!(odd.unwrap_err(), ForgeError::NotFound);
    api.finish().unwrap();
}
