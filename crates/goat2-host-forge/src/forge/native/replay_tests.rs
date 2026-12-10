use serde_json::{Value, json};

use super::replay::{ContractFixture, ReplayTarget, forge_error_code, run_contract};
use super::{ForgeAuth, ForgeHttpClient, ForgeHttpConfig, ForgeRequest};
use crate::forge::ForgeError;

const TOKEN: &str = "replay-test-token-CANARY";

fn client(origin: &str) -> ForgeHttpClient {
    ForgeHttpClient::new(
        origin,
        ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..ForgeHttpConfig::default()
        },
    )
    .unwrap()
}

/// A tiny native "provider" for the harness fixture: read the title twice, the second time
/// conditionally, and answer in the helper's shape.
async fn title(
    target: ReplayTarget,
    requests: usize,
    auth_bearer: bool,
) -> Result<Value, ForgeError> {
    let http = client(&target.origin);
    let path = format!(
        "/repos/{}/pulls/{}",
        target.params["repository"].as_str().unwrap(),
        target.params["number"]
    );
    let mut last = None;
    for _ in 0..requests {
        let auth = if auth_bearer {
            ForgeAuth::bearer(&target.token)
        } else {
            ForgeAuth::token(&target.token)
        };
        let response = http
            .send(
                ForgeRequest::get(http.url(&path).unwrap())
                    .auth(auth)
                    .header("accept", "application/vnd.github+json")
                    .credential_scope("harness-credential")
                    .conditional(),
            )
            .await?
            .error_for_status()?;
        last = Some(response);
    }
    let response = last.unwrap();
    let body: Value = response.json()?;
    Ok(json!({"title": body["title"], "url": body["html_url"], "cached": response.from_cache()}))
}

#[tokio::test]
async fn a_native_call_matching_the_recording_passes_and_exposes_raw_requests() {
    let fixture = ContractFixture::load("harness/pull-request-title.json");
    let received = run_contract(&fixture, TOKEN, |target| title(target, 2, true))
        .await
        .unwrap();
    assert_eq!(received.len(), 2);
    let raw = String::from_utf8(received[0].raw.clone()).unwrap();
    assert!(
        raw.starts_with("GET /repos/acme/repo/pulls/7 HTTP/1.1\r\n"),
        "{raw}"
    );
    assert!(raw.contains(&format!("authorization: Bearer {TOKEN}\r\n")));
    assert_eq!(received[1].header("if-none-match"), Some("\"v1\""));
}

#[tokio::test]
async fn a_different_header_fails_without_printing_the_token() {
    let fixture = ContractFixture::load("harness/pull-request-title.json");
    let error = run_contract(&fixture, TOKEN, |target| title(target, 2, false))
        .await
        .unwrap_err();
    assert!(
        error.contains("exchange 0: header authorization differs"),
        "{error}"
    );
    assert!(!error.contains(TOKEN), "{error}");
}

#[tokio::test]
async fn missing_and_extra_requests_fail() {
    let fixture = ContractFixture::load("harness/pull-request-title.json");
    let missing = run_contract(&fixture, TOKEN, |target| title(target, 1, true))
        .await
        .unwrap_err();
    assert!(
        missing.contains("1 recorded exchange(s) never requested"),
        "{missing}"
    );
    let extra = run_contract(&fixture, TOKEN, |target| title(target, 3, true))
        .await
        .unwrap_err();
    assert!(
        extra.contains("unexpected request GET /repos/acme/repo/pulls/7"),
        "{extra}"
    );
}

#[tokio::test]
async fn an_answer_unlike_the_helpers_fails() {
    let fixture = ContractFixture::load("harness/pull-request-title.json");
    let error = run_contract(&fixture, TOKEN, |target| async move {
        let mut answer = title(target, 2, true).await?;
        answer["cached"] = json!(false);
        Ok(answer)
    })
    .await
    .unwrap_err();
    assert!(
        error.contains("answer differs from the helper's"),
        "{error}"
    );
}

#[tokio::test]
async fn a_token_in_the_answer_fails() {
    let fixture = ContractFixture::parse(
        r#"{"name":"echo","provider":"harness","rpc":{"method":"m","result":{"v":"{{token}}"}},"exchanges":[]}"#,
    )
    .unwrap();
    let error = run_contract(&fixture, TOKEN, |target| async move {
        Ok(json!({"v": target.token.expose()}))
    })
    .await
    .unwrap_err();
    assert!(error.contains("the answer contains the token"), "{error}");
    assert!(!error.contains(TOKEN));
}

#[tokio::test]
async fn helper_failures_replay_as_error_codes() {
    let fixture = ContractFixture::parse(
        r#"{"name":"missing","provider":"harness","rpc":{"method":"pr.get","error":"not_found"},
            "exchanges":[{"request":{"method":"GET","path":"/repos/acme/gone"},"response":{"status":404}}]}"#,
    )
    .unwrap();
    let call = |target: ReplayTarget| async move {
        let http = client(&target.origin);
        http.send(ForgeRequest::get(http.url("/repos/acme/gone").unwrap()))
            .await?
            .error_for_status()?;
        Ok(json!(null))
    };
    run_contract(&fixture, TOKEN, call).await.unwrap();
    let error = run_contract(&fixture, TOKEN, |target| async move {
        call(target).await.map_err(|_| ForgeError::Transport)
    })
    .await
    .unwrap_err();
    assert!(
        error.contains("native failed with transport where the helper failed with not_found"),
        "{error}"
    );
    assert_eq!(
        forge_error_code(&ForgeError::RateLimited { retry_at: Some(1) }),
        "rate_limited"
    );
}

#[test]
fn fixtures_with_live_looking_tokens_or_no_answer_are_refused() {
    let base = |auth: &str| {
        format!(
            r#"{{"name":"n","provider":"p","rpc":{{"method":"m","result":null}},"exchanges":[{{"request":{{"method":"GET","path":"/","headers":{{"authorization":"{auth}"}}}},"response":{{"status":200}}}}]}}"#
        )
    };
    for auth in [
        "Bearer ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        "token github_pat_11ABCDEFGHIJKLMNOPQRSTUV",
        "glpat-abcdefghijklmnopqrstuvwx",
        "Bearer abcdefghijklmnop1234",
        "Basic dXNlcjpwYXNzd29yZHBhc3N3b3Jk",
    ] {
        let error = ContractFixture::parse(&base(auth)).unwrap_err();
        assert!(error.contains("looks like a real token"), "{auth}: {error}");
    }
    assert!(
        ContractFixture::parse(&base("Bearer {{token}}")).is_err(),
        "result null is no answer"
    );
    let ok = base("Bearer {{token}}").replace(r#""result":null"#, r#""result":{}"#);
    assert!(ContractFixture::parse(&ok).is_ok());
    let both = ok.replace(r#""result":{}"#, r#""result":{},"error":"busy""#);
    assert!(
        ContractFixture::parse(&both)
            .unwrap_err()
            .contains("exactly one")
    );
}
