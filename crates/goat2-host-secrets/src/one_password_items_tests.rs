use super::super::tests::{FakeOp, work};
use super::*;
use serde_json::{Value, json};
use std::sync::Arc;

fn accounts(op: Arc<FakeOp>) -> (tempfile::TempDir, ProviderAccounts) {
    let dir = tempfile::tempdir().unwrap();
    let accounts = ProviderAccounts::with_run(dir.path(), "op", op);
    let start = accounts.list().unwrap();
    accounts.set(&work(), &start.revision).unwrap();
    (dir, accounts)
}

fn listed(id: &str, title: &str, category: &str) -> Value {
    json!({
        "id": id, "title": title, "category": category, "tags": ["tag-canary"], "version": 3,
        "vault": {"id": "vaultid1", "name": "Dev"}, "last_edited_by": "editor-canary",
        "updated_at": "2026-12-01T00:00:00Z", "additional_information": "user-canary@example.invalid",
        "urls": [{"href": "https://url-canary.example.invalid"}],
        "fields": [{"value": "value-canary"}],
    })
}

async fn list(items: Value) -> OnePasswordItems {
    let op = FakeOp::new(Ok(items.to_string().into_bytes()));
    accounts(op).1.items("work", None).await.unwrap()
}

#[tokio::test]
async fn keeps_only_what_a_reference_needs() {
    let found = list(json!([
        listed("item1", "GitHub token", "API_CREDENTIAL"),
        listed("item2", "Mail", "LOGIN"),
        listed("item3", "Passport", "PASSPORT"),
        {"id": "--help", "title": "bad", "vault": {"id": "v"}},
    ]))
    .await;
    let text = serde_json::to_string(&found).unwrap();
    assert!(!text.contains("canary"), "{text}");
    let references: Vec<_> = found.items.iter().map(|i| i.reference.as_deref()).collect();
    assert_eq!(
        references,
        [
            Some("op://vaultid1/item1/credential"),
            Some("op://vaultid1/item2/password"),
            None
        ]
    );
    assert!(found.items.iter().all(|item| !item.bot_can_read));
    assert_eq!((found.provider.as_str(), found.truncated), ("work", false));
    assert!(!format!("{found:?}").contains("GitHub"));
}

#[tokio::test]
async fn asks_op_for_the_list_and_nothing_else() {
    let op = FakeOp::new(Ok(b"[]".to_vec()));
    let (_dir, accounts) = accounts(op.clone());
    accounts.items("work", None).await.unwrap();
    accounts.items("work", Some("Other vault")).await.unwrap();
    let calls = op.calls.lock().unwrap().clone();
    let list = |vault: &str| {
        [
            "--cache=false",
            "item",
            "list",
            "--account=team.1password.com",
            vault,
            "--format=json",
        ]
        .map(str::to_owned)
        .to_vec()
    };
    assert_eq!(calls, [list("--vault=Dev"), list("--vault=Other vault")]);
}

#[tokio::test]
async fn titles_are_cleaned_and_masked_and_names_stay_apart() {
    let key = format!("ghp_{}", "a1B2".repeat(9));
    let found = list(json!([
        listed("a", "My\u{1b}[31m key\n\u{202e}x", "LOGIN"),
        listed("b", &format!("token {key}"), "LOGIN"),
        listed("c", "Prod DB", "DATABASE"),
        listed("d", "prod-db", "DATABASE"),
        listed("e", "PROD_DB_2", "DATABASE"),
        listed("f", "1st", "LOGIN"),
        listed("g", "비밀번호", "LOGIN"),
        listed("h", &"long ".repeat(100), "LOGIN"),
    ]))
    .await;
    assert!(!found.items[0].title.contains(['\u{1b}', '\n', '\u{202e}']));
    assert!(
        !found.items[1].title.contains(&key) && !found.items[1].suggested_name.contains("A1B2A1B2")
    );
    let names: Vec<_> = found.items[2..]
        .iter()
        .map(|i| i.suggested_name.as_str())
        .collect();
    assert_eq!(
        names[..5],
        [
            "PROD_DB",
            "PROD_DB_2",
            "PROD_DB_2_2",
            "SECRET_1ST",
            "SECRET"
        ]
    );
    assert!(
        names[5].len() <= MAX_NAME_CHARS && found.items[7].title.chars().count() <= MAX_TEXT_CHARS
    );
}

#[tokio::test]
async fn a_long_list_is_cut_and_says_so() {
    let many: Vec<Value> = (0..1001)
        .map(|n| listed(&format!("i{n}"), "x", "LOGIN"))
        .collect();
    let found = list(json!(many)).await;
    assert_eq!((found.items.len(), found.truncated), (MAX_ITEMS, true));
}

#[tokio::test]
async fn errors_are_fixed_sentences() {
    use OnePasswordItemsError as E;
    let failed = RunFailure::Failed {
        stderr: "[ERROR] canary@example.invalid is not signed in".into(),
    };
    for (answer, error) in [
        (Err(failed), E::Failed),
        (Err(RunFailure::Missing), E::CliMissing),
        (Err(RunFailure::TimedOut), E::TimedOut),
        (Err(RunFailure::TooLarge), E::TooLarge),
        (Ok(b"{\"canary\":1}".to_vec()), E::Unreadable),
    ] {
        let found = accounts(FakeOp::new(answer))
            .1
            .items("work", None)
            .await
            .unwrap_err();
        assert_eq!(found, error);
        assert!(!found.to_string().contains("canary") && !format!("{found:?}").contains("canary"));
    }
}

#[tokio::test]
async fn unknown_accounts_and_option_like_vaults_start_nothing() {
    let op = FakeOp::new(Ok(b"[]".to_vec()));
    let (_dir, accounts) = accounts(op.clone());
    let refused = |error| Err(OnePasswordItemsError::Account(error));
    assert_eq!(
        accounts.items("none", None).await,
        refused(ProviderAccountsError::NotFound)
    );
    for vault in ["-x", "--account=other", "a/b", ""] {
        assert_eq!(
            accounts.items("work", Some(vault)).await,
            refused(ProviderAccountsError::InvalidVault),
            "{vault}"
        );
    }
    assert!(op.calls.lock().unwrap().is_empty());
}
