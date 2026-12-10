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
