//! Bitbucket adapter tests that need no recorded fixture.

use serde_json::json;

use super::*;
use crate::forge::native::providers::v1_wire::replay_support::admitted_from;

fn credential(origin: &str, kind: &str) -> Admitted {
    admitted_from(&json!({"credential": {"provider": "bitbucket", "origin": origin, "account": "me@example.test", "secretKind": kind, "value": "token"}})).unwrap()
}

#[tokio::test]
async fn admission_refuses_foreign_hosts_paths_and_untyped_secrets() {
    let provider = Bitbucket::new(&NativeContext::default());
    let good = credential("https://bitbucket.org", "accessToken");
    for (host, repository) in [
        ("evil.example", "acme/web"),
        ("bitbucket.org", "acme/../web"),
        ("bitbucket.org", "acme"),
        ("bitbucket.org", "a b/web"),
    ] {
        let params = json!({"cwd": "/", "host": host, "repository": repository, "number": 7});
        let answer = provider
            .call(WireCall {
                method: "pr.get",
                params: &params,
                credential: &good,
            })
            .await;
        assert_eq!(answer, Err(ForgeError::Unavailable), "{host} {repository}");
    }
    // An untyped Bitbucket secret cannot be admitted at all (CredentialSnapshot refuses it).
    let params =
        json!({"cwd": "/", "host": "bitbucket.org", "repository": "acme/web", "number": 7});
    let answer = provider
        .call(WireCall {
            method: "pr.checkout_info",
            params: &params,
            credential: &good,
        })
        .await;
    assert_eq!(answer, Err(ForgeError::CheckoutUnsupported));
    for method in [
        "pr.list",
        "pr.diff_file_contents",
        "pr.activity",
        "pr.routing_identity",
    ] {
        let answer = provider
            .call(WireCall {
                method,
                params: &params,
                credential: &good,
            })
            .await;
        assert_eq!(answer, Err(ForgeError::Unavailable), "{method}");
    }
}

#[test]
fn cloud_credentials_read_from_the_api_authority() {
    let provider = Bitbucket::new(&NativeContext::default());
    let good = credential("https://bitbucket.org", "apiToken");
    let bound = provider.bound("bitbucket.org", "acme/web", &good).unwrap();
    assert_eq!(bound.api_origin, "https://api.bitbucket.org");
    assert!(bound.auth().is_some());
    assert!(
        Bitbucket::check_link(
            &good,
            "acme/web",
            7,
            "https://bitbucket.org/acme/web/pull-requests/7/"
        )
        .is_ok()
    );
    assert!(
        Bitbucket::check_link(
            &good,
            "acme/web",
            7,
            "https://bitbucket.org/acme/web/pull-requests/8"
        )
        .is_err()
    );
    assert!(
        Bitbucket::check_link(
            &good,
            "acme/web",
            7,
            "https://evil.example/acme/web/pull-requests/7"
        )
        .is_err()
    );
}

/// A credential replaced while the first upstream read of a write is out sends nothing more: the
/// fence is checked again at the HTTP send boundary, so the PUT never reaches the server.
#[tokio::test]
async fn a_credential_replaced_mid_write_never_sends_the_write() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use crate::forge::credentials::{CredentialMetadata, CredentialSnapshot, SecretKind};
    use crate::forge::native::ForgeHttpConfig;
    use crate::forge::{DispatchFence, State};
    use crate::secrets::SecretValue;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let authority = listener.local_addr().unwrap().to_string();
    let origin = format!("http://{authority}");
    let stale = Arc::new(AtomicBool::new(false));
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let server = {
        let stale = stale.clone();
        let seen = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut head = Vec::new();
                let mut chunk = [0u8; 4096];
                while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                    match socket.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => head.extend_from_slice(&chunk[..read]),
                    }
                }
                let line = String::from_utf8_lossy(&head)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_owned();
                seen.lock().unwrap().push(line);
                // The credential is replaced while this request is out.
                stale.store(true, Ordering::SeqCst);
                let body = r#"{"reviewers":[{"uuid":"{b}"}]}"#;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        })
    };
    let context = NativeContext {
        http: ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..Default::default()
        },
        credential_context: None,
    };
    let provider = Bitbucket::with_api_base(&context, &format!("{origin}/2.0"));
    let snapshot = CredentialSnapshot::external(
        CredentialMetadata {
            provider: "bitbucket".into(),
            origin: origin.clone(),
            account: Some("me@example.test".into()),
            secret_kind: Some(SecretKind::AccessToken),
        },
        SecretValue::new("token"),
    )
    .unwrap();
    let fenced = credential(&origin, "accessToken").with_fence(DispatchFence {
        snapshot,
        state: Arc::new(Mutex::new(State::default())),
        invalidated: stale,
    });
    let params = json!({
        "cwd": "/", "host": authority, "repository": "acme/web", "number": 7,
        "reviewers": [{"id": "{c}", "kind": "user"}], "requested": true,
    });
    let answer = provider
        .call(WireCall {
            method: "pr.request_reviewers",
            params: &params,
            credential: &fenced,
        })
        .await;
    server.abort();
    assert_eq!(answer, Err(ForgeError::Invalidated));
    assert!(!fenced.wrote());
    assert_eq!(
        *seen.lock().unwrap(),
        vec!["GET /2.0/repositories/acme/web/pullrequests/7 HTTP/1.1".to_owned()]
    );
}
