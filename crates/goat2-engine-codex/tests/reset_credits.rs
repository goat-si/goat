//! EngineFactory::consume_reset_credit for Codex (src/reset_credits.rs) against a scripted app-server that
//! writes down every frame it was sent.
#![cfg(unix)]

mod support;
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::ProviderInstanceId;
use goat2_engine_api::{
    ConsumeResetCreditOutcome, ConsumeResetCreditRequest, EngineError, EngineFactory,
    ProviderTarget,
};
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
use serde_json::{Value, json};
use support::schema::SchemaBook;

/// Answers each request from the file named after its method. A redemption marks its time in "running", so
/// a second one on the same scene shows up in "overlaps".
const SCRIPT: &str = r#"#!/bin/sh
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$FAKE_DIR/sent"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) answer=initialize ;;
    *'"method":"account/read"'*) answer=account ;;
    *'"method":"account/rateLimits/read"'*) answer=limits ;;
    *'"method":"account/rateLimitResetCredit/consume"'*)
      answer=consume
      mkdir "$FAKE_DIR/running" 2>/dev/null || echo overlap >> "$FAKE_DIR/overlaps"
      sleep 0.3
      rmdir "$FAKE_DIR/running" 2>/dev/null ;;
    *) continue ;;
  esac
  printf '{"id":%s,%s}\n' "$id" "$(cat "$FAKE_DIR/$answer")"
done
"#;

struct Scene {
    dir: tempfile::TempDir,
    factory: CodexEngineFactory,
}

impl Scene {
    /// A ChatGPT account "acct-1" whose redemption answers consume.
    fn new(consume: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("codex");
        test_script::write_script(&program, SCRIPT);
        let scene = Self {
            factory: CodexEngineFactory::new(CodexEngineOptions {
                program,
                env_set: vec![("FAKE_DIR".into(), dir.path().into())],
                kill_grace: Duration::from_millis(500),
                client_version: "0.0.0".into(),
                ..CodexEngineOptions::default()
            }),
            dir,
        };
        scene.answer(
            "initialize",
            r#""result":{"userAgent":"codex/0.180.0","codexHome":"/redacted","platformFamily":"unix","platformOs":"linux"}"#,
        );
        scene.answer(
            "account",
            r#""result":{"account":{"type":"chatgpt","email":"a@example.com","planType":"plus"},"requiresOpenaiAuth":true}"#,
        );
        scene.answer(
            "limits",
            r#""result":{"accountId":"acct-1","rateLimits":{"limitId":"codex","primary":{"usedPercent":100}}}"#,
        );
        scene.answer("consume", consume);
        scene
    }

    fn answer(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join(name), text).unwrap();
    }

    fn sent(&self) -> Vec<Value> {
        read(&self.dir.path().join("sent"))
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn methods(&self) -> Vec<String> {
        self.sent()
            .iter()
            .filter_map(|frame| frame["method"].as_str().map(str::to_owned))
            .collect()
    }

    async fn redeem(&self) -> Result<ConsumeResetCreditOutcome, EngineError> {
        self.redeem_as("codex", request()).await
    }

    async fn redeem_as(
        &self,
        instance: &str,
        req: ConsumeResetCreditRequest,
    ) -> Result<ConsumeResetCreditOutcome, EngineError> {
        // No deadline of its own: the driver bounds both halves.
        let target = target(instance);
        self.factory.consume_reset_credit(&target, req).await
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn target(instance: &str) -> ProviderTarget {
    ProviderTarget {
        instance_id: ProviderInstanceId::new(instance),
        launch: None,
        home: None::<PathBuf>,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

fn request() -> ConsumeResetCreditRequest {
    ConsumeResetCreditRequest {
        credit_id: Some("credit-1".into()),
        idempotency_key: "attempt-1".into(),
        expected_account_id: Some("acct-1".into()),
    }
}

const CONSUME: &str = "account/rateLimitResetCredit/consume";

#[tokio::test]
async fn a_redemption_checks_the_account_and_then_sends_the_credit_and_its_key() {
    let scene = Scene::new(r#""result":{"outcome":"reset"}"#);
    assert_eq!(
        scene.redeem().await.unwrap(),
        ConsumeResetCreditOutcome::Reset
    );
    assert_eq!(
        scene.methods(),
        [
            "initialize",
            "initialized",
            "account/read",
            "account/rateLimits/read",
            CONSUME
        ]
    );
    let sent = scene.sent();
    let frame = sent.last().unwrap();
    assert_eq!(
        frame["params"],
        json!({"creditId": "credit-1", "idempotencyKey": "attempt-1"})
    );
    SchemaBook::load()
        .validate("ClientRequest", frame)
        .expect("the request fits the pinned schema");
}

#[tokio::test]
async fn without_a_credit_id_the_provider_picks_the_credit() {
    let scene = Scene::new(r#""result":{"outcome":"reset"}"#);
    let any = ConsumeResetCreditRequest {
        credit_id: None,
        ..request()
    };
    scene.redeem_as("codex", any).await.unwrap();
    assert_eq!(
        scene.sent().last().unwrap()["params"],
        json!({"idempotencyKey": "attempt-1"})
    );
}

#[tokio::test]
async fn every_outcome_of_the_pinned_schema_is_known_and_another_one_is_an_error() {
    let mut book = SchemaBook::load();
    for (name, outcome) in [
        ("reset", ConsumeResetCreditOutcome::Reset),
        ("nothingToReset", ConsumeResetCreditOutcome::NothingToReset),
        ("noCredit", ConsumeResetCreditOutcome::NoCredit),
        (
            "alreadyRedeemed",
            ConsumeResetCreditOutcome::AlreadyRedeemed,
        ),
    ] {
        book.validate(
            "v2/ConsumeAccountRateLimitResetCreditResponse",
            &json!({"outcome": name}),
        )
        .unwrap();
        let scene = Scene::new(&format!(r#""result":{{"outcome":"{name}"}}"#));
        assert_eq!(scene.redeem().await.unwrap(), outcome, "{name}");
    }
    let scene = Scene::new(r#""result":{"outcome":"partly"}"#);
    let error = scene.redeem().await.unwrap_err();
    assert!(matches!(error, EngineError::Transport(_)), "{error}");
}

#[tokio::test]
async fn a_codex_without_the_call_is_unsupported_and_another_error_is_not() {
    let scene = Scene::new(r#""error":{"code":-32601,"message":"Method not found"}"#);
    let error = scene.redeem().await.unwrap_err();
    assert!(matches!(error, EngineError::Unsupported(_)), "{error}");

    let scene = Scene::new(
        r#""error":{"code":-32603,"message":"backend said no to sk-test-Secret0123456789abcdef"}"#,
    );
    let error = scene.redeem().await.unwrap_err();
    assert!(matches!(error, EngineError::Transport(_)), "{error}");
    assert!(!error.to_string().contains("Secret0123456789"), "{error}");
}

#[tokio::test]
async fn nothing_is_redeemed_on_another_account_or_one_codex_does_not_name() {
    for limits in [
        r#""result":{"accountId":"acct-2","rateLimits":null}"#,
        r#""result":{"rateLimits":null}"#,
        r#""error":{"code":-32603,"message":"unavailable"}"#,
    ] {
        let scene = Scene::new(r#""result":{"outcome":"reset"}"#);
        scene.answer("limits", limits);
        let error = scene.redeem().await.unwrap_err();
        assert!(!matches!(error, EngineError::Unsupported(_)), "{error}");
        assert!(!error.to_string().contains("acct-"), "{error}");
        assert!(!scene.methods().iter().any(|m| m == CONSUME), "{limits}");
    }
}

/// Neither side may leave the account open: two missing names are not the same account.
#[tokio::test]
async fn nothing_is_redeemed_when_the_caller_names_no_account() {
    for limits in [
        r#""result":{"accountId":"acct-1","rateLimits":null}"#,
        r#""result":{"rateLimits":null}"#,
    ] {
        let scene = Scene::new(r#""result":{"outcome":"reset"}"#);
        scene.answer("limits", limits);
        let unnamed = ConsumeResetCreditRequest {
            expected_account_id: None,
            ..request()
        };
        let error = scene.redeem_as("codex", unnamed).await.unwrap_err();
        assert!(matches!(error, EngineError::NotAllowed(_)), "{error}");
        assert!(!scene.methods().iter().any(|m| m == CONSUME), "{limits}");
    }
}

#[tokio::test]
async fn nothing_is_redeemed_without_a_chatgpt_sign_in() {
    for account in [
        r#""result":{"account":{"type":"apiKey"},"requiresOpenaiAuth":true}"#,
        r#""result":{"account":null,"requiresOpenaiAuth":true}"#,
    ] {
        let scene = Scene::new(r#""result":{"outcome":"reset"}"#);
        scene.answer("account", account);
        let error = scene.redeem().await.unwrap_err();
        assert!(matches!(error, EngineError::NotAllowed(_)), "{error}");
        assert!(!scene.methods().iter().any(|m| m == CONSUME), "{account}");
    }
}

#[tokio::test]
async fn one_instance_redeems_one_at_a_time() {
    let scene = Scene::new(r#""result":{"outcome":"reset"}"#);
    let (a, b, c) = tokio::join!(scene.redeem(), scene.redeem(), scene.redeem());
    for outcome in [a, b, c] {
        assert_eq!(outcome.unwrap(), ConsumeResetCreditOutcome::Reset);
    }
    assert_eq!(read(&scene.dir.path().join("overlaps")), "");
    let consumed = scene.methods().iter().filter(|m| *m == CONSUME).count();
    assert_eq!(consumed, 3);
}
