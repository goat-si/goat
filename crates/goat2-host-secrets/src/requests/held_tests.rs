use std::time::Duration;

use super::held::MAX_HELD_PER_THREAD;
use super::*;

const CANARY: &str = "canary-5c2d-other-vault";
const SITE: &str = "https://deploy.example";

/// One request of one thread, for the project scope that ordinary answers use.
struct Ledger {
    request: Mutex<SecretRequest>,
    active: std::sync::atomic::AtomicBool,
    other_vault_blocked: std::sync::atomic::AtomicBool,
    /// Stops an answer between its last look at the run and its storing.
    stop_at_scope: std::sync::atomic::AtomicBool,
    at_scope: tokio::sync::Notify,
    go_on: tokio::sync::Notify,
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
        if self.stop_at_scope.load(Ordering::SeqCst) {
            self.at_scope.notify_one();
            self.go_on.notified().await;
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
    /// How long the computer slept: only the wall clock moved.
    slept: Arc<std::sync::atomic::AtomicI64>,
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
        stop_at_scope: false.into(),
        at_scope: tokio::sync::Notify::new(),
        go_on: tokio::sync::Notify::new(),
    });
    let store = Arc::new(HeldStore::open(dir.path().join("secrets")).unwrap());
    let slept = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let (more, system) = (slept.clone(), system_clock());
    let clock: Clock = Arc::new(move || system() + more.load(Ordering::SeqCst));
    let service = SecretRequests::new(store, ledger.clone(), None, clock).unwrap();
    Test {
        dir,
        ledger,
        service,
        slept,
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

/// A request for [SITE] that was answered from another vault, and the ref of that answer.
async fn answered_from_other_vault() -> (Test, SecretRef) {
    let test = setup(Some(SITE), None);
    test.service.answer_from_other_vault(input()).await.unwrap();
    let secret_ref = test.saved().unwrap();
    (test, secret_ref)
}

impl Test {
    /// Why an answer from another vault is refused. It leaves nothing.
    async fn refusal(&self) -> Reason {
        let refused = self.service.answer_from_other_vault(input()).await;
        assert!(!self.on_disk() && self.saved().is_none());
        refused.unwrap_err().reason
    }

    fn forget(&self, thread: &str) -> usize {
        self.service.forget_from_other_vaults(&thread.into())
    }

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
        let target = FillTarget {
            secret_ref,
            thread_id: &thread.into(),
            origin: SITE,
        };
        let used = self.service.use_secret(target, |value| {
            assert_eq!(value.expose(), CANARY);
            std::future::ready(Ok::<_, ()>(LoginDelivery::Complete))
        });
        let used = used.await;
        used.map_err(|error| error.reason().cloned().unwrap())
    }
}

#[tokio::test]
async fn it_is_gone_when_the_run_ends() {
    let (test, secret_ref) = answered_from_other_vault().await;
    assert_eq!(test.forget("thr_2"), 0);
    assert!(test.saved().is_some());
    assert_eq!(test.forget("thr_1"), 1);
    assert!(test.saved().is_none());
    let late = test.fill("thr_1", &secret_ref).await;
    assert_eq!(late, Err(Reason::RefUnavailable));
    // The person's own answer is for the project and outlives the run.
    test.ledger.request.lock().unwrap().status = SecretRequestStatus::Pending;
    test.service.answer(input()).await.unwrap();
    assert_eq!(test.forget("thr_1"), 0);
    assert!(test.saved().is_some());
}

#[tokio::test]
async fn a_value_of_another_vault_works_once_in_the_asking_thread_and_not_after_a_revoke() {
    let (test, secret_ref) = answered_from_other_vault().await;
    assert!(!test.on_disk());
    assert!(test.fill("thr_2", &secret_ref).await.is_err());
    let blocked = &test.ledger.other_vault_blocked;
    blocked.store(true, Ordering::SeqCst);
    let revoked = test.fill("thr_1", &secret_ref).await;
    assert_eq!(revoked, Err(Reason::LoadFailed));
    blocked.store(false, Ordering::SeqCst);
    assert!(test.fill("thr_1", &secret_ref).await.is_ok());
    assert!(!test.on_disk() && test.saved().is_none());
    let again = test.fill("thr_1", &secret_ref).await;
    assert_eq!(again, Err(Reason::RefUnavailable));
}

#[tokio::test]
async fn it_is_refused_for_a_file_without_a_site_or_after_the_run() {
    for (site, delivery) in [(None, None), (None, Some(SecretDelivery::File))] {
        let test = setup(site, delivery);
        assert_eq!(test.refusal().await, Reason::AnswerMismatch);
        test.service.answer(input()).await.unwrap();
        assert!(!test.on_disk() && test.saved().is_some());
    }
    let test = setup(Some(SITE), None);
    test.ledger.active.store(false, Ordering::SeqCst);
    assert_eq!(test.refusal().await, Reason::AgentStopped);
}

#[tokio::test(start_paused = true)]
async fn a_thread_has_a_few_values_each_for_its_time_and_a_late_write_fails() {
    let dir = tempfile::tempdir().unwrap();
    let store = HeldStore::open(dir.path().join("secrets")).unwrap();
    let (one, two): (ThreadId, ThreadId) = ("thr_1".into(), "thr_2".into());
    let minute = Duration::from_secs(60);
    let add = |name: &str, thread| store.create_held(name, b"v", thread, minute);
    for n in 0..MAX_HELD_PER_THREAD {
        add(&format!("n{n}"), &one).unwrap();
    }
    assert!(add("n0", &two).unwrap_err().is_already_exists());
    assert!(add("more", &one).is_err());
    add("other", &two).unwrap();
    store.remove("n0").unwrap();
    add("more", &one).unwrap();
    // A fill that was under way writes its value back too late.
    assert!(store.set("n0", b"v").is_err());
    store.set("n1", b"w").unwrap();
    assert_eq!(store.get("n1").unwrap().unwrap(), b"w");
    tokio::task::yield_now().await;
    tokio::time::advance(minute + Duration::from_millis(60)).await;
    tokio::task::yield_now().await;
    // Wiped by the timer, before anything asked.
    assert_eq!(store.kept(), 0);
    assert!(store.set("n1", b"v").is_err());
    assert!(store.create("n1", b"v").is_err());
}

#[tokio::test(start_paused = true)]
async fn the_security_code_leaves_the_memory_after_its_minute() {
    let test = setup(Some(SITE), None);
    test.ledger.request.lock().unwrap().kind = SecretRequestKind::Card;
    let card = serde_json::json!({"type": "save_card", "number": "4242424242424242",
        "expiryMonth": "7", "expiryYear": "2031", "cvc": "737", "name": "A Person"});
    let answer = SecretRequestAnswerInput {
        answer: serde_json::from_value(card).unwrap(),
        ..input()
    };
    test.service.answer(answer).await.unwrap();
    let name = test.saved().unwrap().store_name().unwrap();
    let code = || {
        let stored = test.service.stored(&name).unwrap().unwrap();
        stored.security_code.clone()
    };
    assert_eq!(code().as_deref(), Some("737"));
    // The wall clock of the service stands still, so only the timer can do this, also while a fill holds the card. The page
    // refused that fill, and the card comes back without its code.
    let secret_ref = test.saved().unwrap();
    let target = FillTarget {
        secret_ref: &secret_ref,
        thread_id: &"thr_1".into(),
        origin: SITE,
    };
    let refused = test.service.use_card(target, |card| async move {
        assert_eq!(card.cvc, "737");
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(61)).await;
        tokio::task::yield_now().await;
        Ok::<_, ()>(LoginDelivery::None)
    });
    assert_eq!(refused.await.unwrap(), LoginDelivery::None);
    assert_eq!(code(), None);
}

#[tokio::test]
async fn every_kind_of_answer_has_its_time() {
    let minutes = |n: i64| n * 60 * 1000;
    for (kind, from_other_vault, life) in [
        (SecretRequestKind::Secret, false, minutes(15)),
        (SecretRequestKind::Code, false, minutes(5)),
        (SecretRequestKind::Secret, true, minutes(10)),
    ] {
        let test = setup(Some(SITE), None);
        test.ledger.request.lock().unwrap().kind = kind;
        let answered = test.service.answer_as(input(), from_other_vault).await;
        answered.unwrap();
        let name = test.saved().unwrap().store_name().unwrap();
        let stored = test.service.stored(&name).unwrap().unwrap();
        assert_eq!(stored.ends_at() - stored.saved_at, life);
    }
}

#[tokio::test(start_paused = true)]
async fn the_second_copy_of_a_code_goes_with_the_answer_and_after_its_time() {
    for taken_back in [true, false] {
        let test = setup(Some(SITE), None);
        test.ledger.request.lock().unwrap().kind = SecretRequestKind::Code;
        test.service.answer(input()).await.unwrap();
        let codes = || format!("{:?}", test.service.otp_handles());
        assert!(codes().contains("active_handles: 1"));
        if taken_back {
            let (thread, request) = ("thr_1".into(), "req_1".into());
            assert_eq!(test.service.discard_answer(&thread, &request), Ok(true));
        } else {
            tokio::task::yield_now().await;
            tokio::time::advance(Duration::from_secs(5 * 60 + 1)).await;
            tokio::task::yield_now().await;
        }
        assert!(codes().contains("active_handles: 0"));
    }
}

#[tokio::test]
async fn an_answer_that_a_run_end_overtakes_is_not_kept() {
    let test = setup(Some(SITE), None);
    test.ledger.stop_at_scope.store(true, Ordering::SeqCst);
    let late = test.service.answer_from_other_vault(input());
    let end = async {
        test.ledger.at_scope.notified().await;
        test.forget("thr_1");
        test.ledger.go_on.notify_one();
    };
    let (late, ()) = tokio::join!(late, end);
    assert_eq!(late.unwrap_err().reason, Reason::AgentStopped);
    assert!(test.saved().is_none());
}

#[test]
fn answers_that_an_older_version_stored_as_files_are_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let id = "a".repeat(32);
    let earlier = [
        format!("secret-request-{id}.bin"),
        format!("secret-request-{id}.bin.0b1c.tmp"),
    ];
    let others = ["secret-request-salt.bin", "managed-secret-x.bin"];
    for name in earlier.iter().map(String::as_str).chain(others) {
        std::fs::write(dir.path().join(name), CANARY).unwrap();
    }
    let store = HeldStore::open(dir.path()).unwrap();
    assert!(earlier.iter().all(|name| !dir.path().join(name).exists()));
    std::fs::write(dir.path().join(&earlier[0]), CANARY).unwrap();
    store.remove_stale_temporaries(0);
    assert!(!dir.path().join(&earlier[0]).exists());
    assert!(others.iter().all(|name| dir.path().join(name).exists()));
}

#[tokio::test(start_paused = true)]
async fn a_secret_of_a_message_works_once_in_its_own_thread() {
    let test = setup(None, None);
    let (service, thread): (_, ThreadId) = (&test.service, "thr_1".into());
    let hold = async |id: &str, value: &str, site: Option<&str>| {
        let held = service.hold_for_message(&thread, id, value, site).await;
        held.map(|held| (held.secret_ref, held.expires_at))
    };
    let app = hold("c1", CANARY, None).await.unwrap();
    // A retry after a lost reply gets the same ref. The id stands for one value and one site.
    assert_eq!(hold("c1", CANARY, None).await.unwrap(), app);
    assert_eq!(hold("c1", "other", None).await, Err(HoldError::Conflict));
    assert_eq!(
        hold("c1", CANARY, Some(SITE)).await,
        Err(HoldError::Conflict)
    );
    let page = hold("c2", CANARY, Some("https://deploy.example/login")).await;
    let page = page.unwrap().0;
    for (value, site, error) in [
        ("  ", None, HoldError::Value),
        ("abc", Some(SITE), HoldError::TooShort),
        (CANARY, Some("null"), HoldError::Site),
    ] {
        assert_eq!(hold("c3", value, site).await, Err(error));
    }
    let in_app = async |secret_ref: &SecretRef, thread: &str, delivered| {
        let thread = thread.into();
        let fill = service.use_app_secret(secret_ref, &thread, Some("com.example"), |value| {
            assert_eq!(value.expose(), CANARY);
            std::future::ready(Ok::<_, ()>(delivered))
        });
        fill.await.map_err(|error| match error {
            UseError::Secret(error) => error.reason,
            UseError::Fill(()) => unreachable!(),
        })
    };
    use LoginDelivery::{Complete, None as Nothing};
    let gone = Err(Reason::RefUnavailable);
    // The whole project can use a plain answer, but only this thread its message, and only to fill something. A sign-in to a
    // provider and a webhook would store the value or send it on.
    assert_eq!(in_app(&app.0, "thr_2", Complete).await, gone);
    assert!(service.consume(&app.0, "project:p").is_err());
    for secret_ref in [&app.0, &page] {
        let keep = |value: &str| Ok::<_, ()>(value.to_owned());
        let stored = service.consume_provider_auth_secret_if(secret_ref, &thread, false, keep);
        let refused = stored.await.unwrap_err();
        assert_eq!(refused.reason(), Some(&Reason::RefUnavailable));
    }
    let elsewhere = in_app(&page, "thr_1", Complete).await;
    assert_eq!(elsewhere, Err(Reason::OriginBound));
    assert_eq!(in_app(&app.0, "thr_1", Nothing).await, Ok(Nothing));
    assert_eq!(in_app(&app.0, "thr_1", Complete).await, Ok(Complete));
    assert_eq!(in_app(&app.0, "thr_1", Complete).await, gone);
    let used = service.consume_for_origin(&page, &thread, SITE).await;
    assert_eq!(used.unwrap().expose(), CANARY);

    // Messages and answers do not take each other's places.
    for n in 0..MAX_HELD_PER_THREAD {
        hold(&format!("n{n}"), CANARY, None).await.unwrap();
    }
    assert_eq!(hold("more", CANARY, None).await, Err(HoldError::TooMany));
    // Asleep, the timers stood still.
    test.slept.store(16 * 60 * 1000, Ordering::SeqCst);
    hold("more", CANARY, None).await.unwrap();
    assert_eq!(service.store.names().unwrap().len(), 1);
    service.answer(input()).await.unwrap();
    assert!(test.saved().is_some() && !test.on_disk());
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(15 * 60 + 1)).await;
    tokio::task::yield_now().await;
    assert!(service.store.names().unwrap().is_empty());
}
