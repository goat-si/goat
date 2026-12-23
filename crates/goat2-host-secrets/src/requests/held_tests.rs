use std::time::Duration;

use super::held::HeldStore;
use super::*;
use crate::store::FileSecretStore;

const CANARY: &str = "canary-5c2d-other-vault";
const SITE: &str = "https://deploy.example";

/// One request of one thread, for the project scope that ordinary answers use.
struct Ledger {
    request: Mutex<SecretRequest>,
    active: std::sync::atomic::AtomicBool,
    other_vault_blocked: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl SecretRequestLedger for Ledger {
    async fn load(
        &self,
        _: &ThreadId,
        request_id: &RequestId,
    ) -> Result<Option<LedgerRequest>, LedgerError> {
        let request = self.request.lock().unwrap().clone();
        Ok((request.request_id == *request_id).then(|| LedgerRequest {
            request,
            asker_active: self.active.load(Ordering::SeqCst),
        }))
    }
    async fn scope(&self, _: &ThreadId) -> Result<String, LedgerError> {
        Ok("project:p".into())
    }
    async fn other_vault_scope(&self, thread_id: &ThreadId) -> Result<String, LedgerError> {
        if self.other_vault_blocked.load(Ordering::SeqCst) {
            return Err(LedgerError("revoked".into()));
        }
        Ok(other_vault_scope(thread_id))
    }
    async fn record(&self, _: &ThreadId, record: &SecretRequest) -> Result<(), LedgerError> {
        self.request.lock().unwrap().status = record.status.clone();
        Ok(())
    }
}

struct Test {
    dir: tempfile::TempDir,
    ledger: Arc<Ledger>,
    service: SecretRequests,
}

fn setup(site: Option<&str>, delivery: Option<SecretDelivery>) -> Test {
    let dir = tempfile::tempdir().unwrap();
    let ledger = Arc::new(Ledger {
        request: Mutex::new(SecretRequest {
            request_id: "req_1".into(),
            kind: SecretRequestKind::Secret,
            label: "Key".into(),
            reason: "r".into(),
            placeholder: None,
            delivery,
            status: SecretRequestStatus::Pending,
            site_origin: site.map(Into::into),
            requested_by: "thr_1".into(),
            device: None,
        }),
        active: true.into(),
        other_vault_blocked: false.into(),
    });
    let store = Arc::new(FileSecretStore::open(dir.path().join("secrets")).unwrap());
    let service = SecretRequests::new(store, ledger.clone(), None, system_clock()).unwrap();
    Test {
        dir,
        ledger,
        service,
    }
}

fn input() -> SecretRequestAnswerInput {
    SecretRequestAnswerInput {
        thread_id: "thr_1".into(),
        request_id: "req_1".into(),
        answer: SecretRequestAnswer::Save {
            secret: CANARY.into(),
        },
    }
}

impl Test {
    fn on_disk(&self) -> bool {
        fn holds(dir: &Path) -> bool {
            std::fs::read_dir(dir).unwrap().flatten().any(|entry| {
                let path = entry.path();
                if path.is_dir() {
                    return holds(&path);
                }
                let bytes = std::fs::read(&path).unwrap();
                bytes.windows(CANARY.len()).any(|w| w == CANARY.as_bytes())
            })
        }
        holds(self.dir.path())
    }

    fn saved(&self) -> Option<SecretRef> {
        self.service.saved_ref(&"thr_1".into(), &"req_1".into())
    }

    async fn fill(&self, thread: &str, secret_ref: &SecretRef) -> Result<LoginDelivery, Reason> {
        let result = self
            .service
            .use_secret(
                FillTarget {
                    secret_ref,
                    thread_id: &thread.into(),
                    origin: SITE,
                },
                |value| async move {
                    assert_eq!(value.expose(), CANARY);
                    Ok::<_, ()>(LoginDelivery::Complete)
                },
            )
            .await;
        result.map_err(|error| error.reason().cloned().unwrap())
    }
}

#[tokio::test]
async fn a_value_of_another_vault_is_used_once_and_never_on_disk() {
    let test = setup(Some(SITE), None);
    test.service.answer_from_other_vault(input()).await.unwrap();
    let secret_ref = test.saved().unwrap();
    assert!(!test.on_disk());
    assert_eq!(
        test.fill("thr_1", &secret_ref).await,
        Ok(LoginDelivery::Complete)
    );
    assert!(!test.on_disk() && test.saved().is_none());
    assert_eq!(
        test.fill("thr_1", &secret_ref).await,
        Err(Reason::RefUnavailable)
    );
}

#[tokio::test]
async fn an_ordinary_answer_is_on_disk_so_the_search_would_find_one() {
    let test = setup(Some(SITE), None);
    test.service.answer(input()).await.unwrap();
    assert!(test.on_disk());
}

#[tokio::test]
async fn it_is_gone_when_the_run_ends() {
    let test = setup(Some(SITE), None);
    test.service.answer_from_other_vault(input()).await.unwrap();
    let secret_ref = test.saved().unwrap();
    assert_eq!(test.service.forget_from_other_vaults(&"thr_2".into()), 0);
    assert!(test.saved().is_some());
    assert_eq!(test.service.forget_from_other_vaults(&"thr_1".into()), 1);
    assert!(test.saved().is_none());
    assert_eq!(
        test.fill("thr_1", &secret_ref).await,
        Err(Reason::RefUnavailable)
    );
}

#[tokio::test]
async fn it_works_in_the_asking_thread_only_and_not_after_a_revoke() {
    let test = setup(Some(SITE), None);
    test.service.answer_from_other_vault(input()).await.unwrap();
    let secret_ref = test.saved().unwrap();
    assert!(test.fill("thr_2", &secret_ref).await.is_err());
    test.ledger
        .other_vault_blocked
        .store(true, Ordering::SeqCst);
    assert_eq!(
        test.fill("thr_1", &secret_ref).await,
        Err(Reason::LoadFailed)
    );
    test.ledger
        .other_vault_blocked
        .store(false, Ordering::SeqCst);
    assert!(test.fill("thr_1", &secret_ref).await.is_ok());
}

#[tokio::test]
async fn it_is_refused_for_a_file_or_without_a_site() {
    for (site, delivery) in [(None, None), (None, Some(SecretDelivery::File))] {
        let test = setup(site, delivery);
        let refused = test
            .service
            .answer_from_other_vault(input())
            .await
            .unwrap_err();
        assert_eq!(refused.reason, Reason::AnswerMismatch);
        assert!(!test.on_disk() && test.saved().is_none());
        // The hold is over: an ordinary answer goes the ordinary way.
        test.service.answer(input()).await.unwrap();
        assert!(test.on_disk());
    }
}

#[tokio::test]
async fn a_refused_answer_leaves_nothing() {
    let test = setup(Some(SITE), None);
    test.ledger.active.store(false, Ordering::SeqCst);
    let refused = test
        .service
        .answer_from_other_vault(input())
        .await
        .unwrap_err();
    assert_eq!(refused.reason, Reason::AgentStopped);
    assert!(!test.on_disk() && test.saved().is_none());
}

#[tokio::test]
async fn the_store_wipes_by_itself_and_never_falls_back_to_disk() {
    let dir = tempfile::tempdir().unwrap();
    let below = Arc::new(FileSecretStore::open(dir.path().join("s")).unwrap());
    let store = HeldStore::new(below.clone());
    let thread: ThreadId = "thr_1".into();

    store.hold("secret-request-a", &thread, Duration::from_millis(40));
    store.create("secret-request-a", b"v").unwrap();
    store.answered("secret-request-a", true);
    assert!(
        store
            .create("secret-request-a", b"w")
            .unwrap_err()
            .is_already_exists()
    );
    assert_eq!(below.get("secret-request-a").unwrap(), None);
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(store.get("secret-request-a").unwrap(), None);
    assert!(
        !store
            .names()
            .unwrap()
            .contains(&"secret-request-a".to_owned())
    );
    // A fill that was under way writes its value back too late.
    assert!(store.set("secret-request-a", b"v").is_err());
    assert!(store.create("secret-request-a", b"v").is_err());
    assert_eq!(below.names().unwrap(), Vec::<String>::new());

    // The run ends between the hold and the write.
    store.hold("secret-request-b", &thread, Duration::from_secs(60));
    store.forget_thread(&thread);
    assert!(store.create("secret-request-b", b"v").is_err());
    assert!(store.set("secret-request-b", b"v").is_err());
    assert_eq!(below.get("secret-request-b").unwrap(), None);

    // The same after the value was used, and after the run ended with a stored one.
    for (name, by_run_end) in [("secret-request-d", false), ("secret-request-e", true)] {
        store.hold(name, &thread, Duration::from_secs(60));
        store.create(name, b"v").unwrap();
        store.answered(name, true);
        if by_run_end {
            assert_eq!(store.forget_thread(&thread), 1);
        } else {
            store.remove(name).unwrap();
        }
        assert!(store.set(name, b"v").is_err());
        assert_eq!(below.get(name).unwrap(), None);
    }

    // A value taken back while it is being stored does not open the way to the disk.
    store.hold("secret-request-c", &thread, Duration::from_secs(60));
    assert!(!store.remove_present("secret-request-c").unwrap());
    store.create("secret-request-c", b"v").unwrap();
    assert_eq!(below.get("secret-request-c").unwrap(), None);
}
