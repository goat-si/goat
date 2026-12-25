use super::*;
use async_trait::async_trait;
use serde_json::json;

pub(super) struct FakeOp {
    answer: Result<Vec<u8>, RunFailure>,
    pub(super) calls: Mutex<Vec<Vec<String>>>,
    /// Holds a run until the test lets it go on.
    gate: Option<tokio::sync::Semaphore>,
}

impl FakeOp {
    pub(super) fn new(answer: Result<Vec<u8>, RunFailure>) -> Arc<Self> {
        Arc::new(Self {
            answer,
            calls: Mutex::default(),
            gate: None,
        })
    }

    fn failing(stderr: &str) -> Arc<Self> {
        let stderr = stderr.to_owned();
        Self::new(Err(RunFailure::Failed { stderr }))
    }
}

#[async_trait]
impl Run for FakeOp {
    async fn run(&self, _: &str, _: &[String]) -> Result<Vec<u8>, ()> {
        unreachable!("a test runs with a time limit")
    }

    async fn run_within(
        &self,
        program: &str,
        args: &[String],
        _: Duration,
    ) -> Result<Vec<u8>, RunFailure> {
        assert_eq!(program, "op");
        self.calls.lock().unwrap().push(args.to_vec());
        if let Some(gate) = &self.gate {
            gate.acquire().await.unwrap().forget();
        }
        self.answer.clone()
    }
}

fn accounts(dir: &tempfile::TempDir) -> ProviderAccounts {
    ProviderAccounts::with_run(dir.path(), "op", FakeOp::new(Ok(b"[]".to_vec())))
}

pub(super) fn work() -> OnePasswordAccount {
    OnePasswordAccount {
        id: "work".into(),
        label: Some("Work".into()),
        account: "team.1password.com".into(),
        vault: Some("Dev".into()),
    }
}

fn file(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join(PROVIDERS_FILE)
}

#[test]
fn an_edit_keeps_every_other_entry() {
    let dir = tempfile::tempdir().unwrap();
    let before = json!({
        "aws": { "kind": "aws_secrets_manager", "config": { "profile": "prod" } },
        "later": { "kind": "from_a_newer_goat", "config": [1] },
        "home": { "kind": "one_password", "note": "kept", "config": { "account": "my.1password.com", "extra": true } }
    });
    std::fs::write(file(&dir), before.to_string()).unwrap();
    let accounts = accounts(&dir);
    let start = accounts.list().unwrap();
    assert_eq!(start.accounts.len(), 1);

    let added = accounts.set(&work(), &start.revision).unwrap();
    let ids: Vec<_> = added.accounts.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["home", "work"]);
    assert_eq!(accounts.list().unwrap(), added);
    let changed = OnePasswordAccount {
        id: "home".into(),
        label: None,
        account: "other.1password.com".into(),
        vault: None,
    };
    let changed = accounts.set(&changed, &added.revision).unwrap();
    let removed = accounts.remove("work", &changed.revision).unwrap();
    assert_eq!(removed.accounts.len(), 1);

    let mut expected = before;
    expected["home"]["config"]["account"] = json!("other.1password.com");
    let after: Value = serde_json::from_slice(&std::fs::read(file(&dir)).unwrap()).unwrap();
    assert_eq!(after, expected);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(file(&dir)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn an_edit_from_an_older_list_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let accounts = accounts(&dir);
    let empty = accounts.list().unwrap().revision;
    accounts.set(&work(), &empty).unwrap();
    for late in [
        accounts.set(&work(), &empty),
        accounts.remove("work", &empty),
    ] {
        assert_eq!(late, Err(ProviderAccountsError::Changed));
    }
    assert_eq!(accounts.list().unwrap().accounts, [work()]);
}

#[test]
fn a_damaged_file_is_reported_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let accounts = accounts(&dir);
    for text in ["{ \"work\": ", "[]"] {
        std::fs::write(file(&dir), text).unwrap();
        assert_eq!(accounts.list(), Err(ProviderAccountsError::Damaged));
        let set = accounts.set(&work(), &revision_of(text.as_bytes()));
        assert_eq!(set, Err(ProviderAccountsError::Damaged));
        assert_eq!(std::fs::read_to_string(file(&dir)).unwrap(), text);
    }
}

#[test]
fn a_field_that_op_could_read_as_an_option_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        file(&dir),
        json!({ "aws": { "kind": "aws_secrets_manager" } }).to_string(),
    )
    .unwrap();
    let accounts = accounts(&dir);
    let revision = accounts.list().unwrap().revision;
    type Edit = fn(&mut OnePasswordAccount);
    let cases: [(Edit, ProviderAccountsError); 7] = [
        (
            |a| a.id = "../work".into(),
            ProviderAccountsError::InvalidId,
        ),
        (
            |a| a.label = Some(" ".into()),
            ProviderAccountsError::InvalidLabel,
        ),
        (
            |a| a.label = Some("a\nb".into()),
            ProviderAccountsError::InvalidLabel,
        ),
        (
            |a| a.account = "--help".into(),
            ProviderAccountsError::InvalidAccount,
        ),
        (
            |a| a.vault = Some("-".into()),
            ProviderAccountsError::InvalidVault,
        ),
        (
            |a| a.vault = Some("--help".into()),
            ProviderAccountsError::InvalidVault,
        ),
        (|a| a.id = "aws".into(), ProviderAccountsError::NameTaken),
    ];
    for (edit, error) in cases {
        let mut account = work();
        edit(&mut account);
        assert_eq!(accounts.set(&account, &revision), Err(error));
    }
    let aws = accounts.remove("aws", &revision);
    assert_eq!(aws, Err(ProviderAccountsError::NotFound));
    assert_eq!(accounts.list().unwrap().revision, revision);
}

#[tokio::test]
async fn a_test_asks_for_the_vault_and_reads_no_item() {
    let dir = tempfile::tempdir().unwrap();
    let op = FakeOp::new(Ok(b"{}".to_vec()));
    let accounts = ProviderAccounts::with_run(dir.path(), "op", op.clone());
    let revision = accounts.list().unwrap().revision;
    let revision = accounts.set(&work(), &revision).unwrap().revision;
    assert_eq!(
        accounts.test("work").await,
        Ok(SecretProviderTestResult::Ok)
    );
    let any_vault = OnePasswordAccount {
        vault: None,
        ..work()
    };
    accounts.set(&any_vault, &revision).unwrap();
    assert_eq!(
        accounts.test("work").await,
        Ok(SecretProviderTestResult::Ok)
    );
    assert_eq!(
        accounts.test("home").await,
        Err(ProviderAccountsError::NotFound)
    );
    assert_eq!(
        *op.calls.lock().unwrap(),
        [
            vec![
                "vault",
                "get",
                "Dev",
                "--account=team.1password.com",
                "--format=json"
            ],
            vec![
                "vault",
                "list",
                "--account=team.1password.com",
                "--format=json"
            ],
        ]
    );
}

#[tokio::test]
async fn a_failed_test_says_why_when_that_is_clear() {
    use SecretProviderTestResult as Test;
    let failed = |text: &str| FakeOp::failing(text);
    for (op, expected) in [
        (FakeOp::new(Err(RunFailure::Missing)), Test::CliMissing),
        (FakeOp::new(Err(RunFailure::TimedOut)), Test::TimedOut),
        (FakeOp::new(Err(RunFailure::TooLarge)), Test::Failed),
        (
            failed("[ERROR] You are not currently signed in."),
            Test::SignedOut,
        ),
        (
            failed("[ERROR] \"Dev\" isn't a vault in this account."),
            Test::VaultNotFound,
        ),
        (failed("[ERROR] something new"), Test::Failed),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let accounts = ProviderAccounts::with_run(dir.path(), "op", op);
        let revision = accounts.list().unwrap().revision;
        accounts.set(&work(), &revision).unwrap();
        assert_eq!(accounts.test("work").await, Ok(expected));
    }
}

#[tokio::test]
async fn a_second_test_waits_for_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let op = Arc::new(FakeOp {
        answer: Ok(Vec::new()),
        calls: Mutex::default(),
        gate: Some(tokio::sync::Semaphore::new(0)),
    });
    let accounts = ProviderAccounts::with_run(dir.path(), "op", op.clone());
    let revision = accounts.list().unwrap().revision;
    accounts.set(&work(), &revision).unwrap();
    let first = accounts.test("work");
    let second = async {
        while op.calls.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        let busy = accounts.test("work").await;
        op.gate.as_ref().unwrap().add_permits(1);
        busy
    };
    let (first, second) = tokio::join!(first, second);
    assert_eq!(second, Ok(SecretProviderTestResult::Busy));
    assert_eq!(first, Ok(SecretProviderTestResult::Ok));
}
