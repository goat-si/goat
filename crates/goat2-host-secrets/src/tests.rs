//! Ported from GOAT v1 @ 916b5ccc1b2: `apps/server/src/secrets/SecretRequests.test.ts`,
//! `SecretRequestsCard.test.ts`, `SecretRequestsAuthenticator.test.ts` and the harness in
//! `SecretRequests.testkit.ts`; plus the GOAT 2 canary test (PRD `secrets.md` done criterion 2).

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::{
    RequestId, SecretDelivery, SecretReference, SecretRequest, SecretRequestAnswer,
    SecretRequestAnswerInput, SecretRequestFailureReason as Reason, SecretRequestKind,
    SecretRequestStatus, ThreadId,
};

use super::authenticator::generate_code;
use super::requests::*;
use super::store::{FileSecretStore, SecretStore, StoreError};
use goat2_engine_api::private_fs::is_private;

const THREAD: &str = "thread-orchestrator";
const REQUEST: &str = "turn-item:secret-request:1";
mod discard;
mod fresh_refs;
mod multi_step;

const SCOPE: &str = "project-1";
const ORIGIN: &str = "https://example.com";
const START: i64 = 1_800_000_000_000;

fn thread() -> ThreadId {
    THREAD.into()
}
fn request_id() -> RequestId {
    REQUEST.into()
}

/// v1 testkit's in-memory `ServerSecretStore`.
#[derive(Default)]
struct MemoryStore {
    values: Mutex<BTreeMap<String, Vec<u8>>>,
    remove_fails: bool,
    /// The n-th and later `set` calls fail (0-based).
    fail_sets_from: Option<usize>,
    /// Like `fail_sets_from`, but the value is written before the error (a failure after publishing).
    published_sets_fail_from: Option<usize>,
    sets: AtomicUsize,
    directory: Option<PathBuf>,
    lock: Arc<Mutex<()>>,
    /// While set, every `get` fails (a read error at a chosen moment).
    gets_fail: AtomicBool,
}

impl MemoryStore {
    fn values(&self) -> Vec<String> {
        self.values
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| *name != "secret-request-salt")
            .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
            .collect()
    }
    fn len(&self) -> usize {
        self.values.lock().unwrap().len()
    }
}

impl SecretStore for MemoryStore {
    fn remove_present(&self, name: &str) -> Result<bool, StoreError> {
        if self.remove_fails {
            return Err(StoreError::Remove(std::io::Error::other("read-only")));
        }
        // One map lock: of two concurrent callers, at most one sees the value.
        Ok(self.values.lock().unwrap().remove(name).is_some())
    }
    fn consume_lock(&self) -> Arc<Mutex<()>> {
        self.lock.clone()
    }
    fn directory(&self) -> Option<&Path> {
        self.directory.as_deref()
    }
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
        if self.gets_fail.load(Ordering::SeqCst) {
            return Err(StoreError::Read(std::io::Error::other("read failed")));
        }
        Ok(self.values.lock().unwrap().get(name).cloned())
    }
    fn set(&self, name: &str, value: &[u8]) -> Result<(), StoreError> {
        let n = self.sets.fetch_add(1, Ordering::SeqCst);
        if self.fail_sets_from.is_some_and(|from| n >= from) {
            return Err(StoreError::Persist(std::io::Error::other("disk full")));
        }
        if self.published_sets_fail_from.is_some_and(|from| n >= from) {
            self.values
                .lock()
                .unwrap()
                .insert(name.into(), value.to_vec());
            return Err(StoreError::Persist(std::io::Error::other("chmod failed")));
        }
        self.values
            .lock()
            .unwrap()
            .insert(name.into(), value.to_vec());
        Ok(())
    }
    fn create(&self, name: &str, value: &[u8]) -> Result<(), StoreError> {
        let mut values = self.values.lock().unwrap();
        if values.contains_key(name) {
            return Err(StoreError::Persist(
                std::io::ErrorKind::AlreadyExists.into(),
            ));
        }
        values.insert(name.into(), value.to_vec());
        Ok(())
    }
    fn remove(&self, name: &str) -> Result<(), StoreError> {
        if self.remove_fails {
            return Err(StoreError::Remove(std::io::Error::other("read-only")));
        }
        self.values.lock().unwrap().remove(name);
        Ok(())
    }
    fn names(&self) -> Result<Vec<String>, StoreError> {
        Ok(self.values.lock().unwrap().keys().cloned().collect())
    }
}

/// v1 testkit's `ThreadManagementService` mock: one request, a run, and recorded commands.
struct FakeLedger {
    request: Mutex<SecretRequest>,
    asker_active: bool,
    recorded: Mutex<Vec<SecretRequest>>,
    failed_records: AtomicUsize,
    closed_first: bool,
}

#[async_trait]
impl SecretRequestLedger for FakeLedger {
    async fn load(
        &self,
        _thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Result<Option<LedgerRequest>, LedgerError> {
        tokio::task::yield_now().await;
        let request = self.request.lock().unwrap().clone();
        Ok(
            (request.request_id == *request_id).then_some(LedgerRequest {
                request,
                asker_active: self.asker_active,
            }),
        )
    }
    async fn scope(&self, _thread_id: &ThreadId) -> Result<String, LedgerError> {
        Ok(SCOPE.into())
    }
    async fn record(
        &self,
        _thread_id: &ThreadId,
        record: &SecretRequest,
    ) -> Result<(), LedgerError> {
        if self
            .failed_records
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(LedgerError("orchestrator unavailable".into()));
        }
        self.recorded.lock().unwrap().push(record.clone());
        let mut request = self.request.lock().unwrap();
        if self.closed_first {
            request.status = SecretRequestStatus::Cancelled;
        } else if request.status == SecretRequestStatus::Pending {
            request.status = record.status.clone();
        }
        Ok(())
    }
}

type ReadFn = dyn Fn(&SecretReference) -> futures_util::future::BoxFuture<'static, Result<SecretValue, ()>>
    + Send
    + Sync;

struct FnReader(Box<ReadFn>);

#[async_trait]
impl ReferenceReader for FnReader {
    async fn read(&self, reference: &SecretReference) -> Result<SecretValue, ()> {
        (self.0)(reference).await
    }
}

#[derive(Default)]
struct Options {
    kind: Option<SecretRequestKind>,
    site_origin: Option<&'static str>,
    delivery: Option<SecretDelivery>,
    stopped: bool,
    remove_fails: bool,
    fail_sets_from: Option<usize>,
    published_sets_fail_from: Option<usize>,
    closed_first: bool,
    failed_records: usize,
    directory: Option<PathBuf>,
    reader: Option<Arc<dyn ReferenceReader>>,
    /// Its own provider read gate instead of the process-wide one.
    own_admission: bool,
}

struct Harness {
    service: SecretRequests,
    store: Arc<MemoryStore>,
    ledger: Arc<FakeLedger>,
    clock: Arc<AtomicI64>,
}

impl Harness {
    fn new(options: Options) -> Self {
        Self::with_store(
            options,
            Arc::new(MemoryStore::default()),
            Arc::new(AtomicI64::new(START)),
        )
    }

    fn with_store(options: Options, store: Arc<MemoryStore>, clock: Arc<AtomicI64>) -> Self {
        let store = Arc::new(MemoryStore {
            values: Mutex::new(std::mem::take(&mut *store.values.lock().unwrap())),
            remove_fails: options.remove_fails,
            fail_sets_from: options.fail_sets_from,
            published_sets_fail_from: options.published_sets_fail_from,
            sets: AtomicUsize::new(0),
            directory: options.directory.clone(),
            lock: Arc::default(),
            gets_fail: AtomicBool::new(false),
        });
        let ledger = Arc::new(FakeLedger {
            request: Mutex::new(SecretRequest {
                request_id: request_id(),
                kind: options.kind.unwrap_or(SecretRequestKind::Secret),
                label: "GitHub token".into(),
                reason: "Used as GH_TOKEN.".into(),
                placeholder: None,
                delivery: options.delivery,
                status: SecretRequestStatus::Pending,
                site_origin: options.site_origin.map(Into::into),
                requested_by: thread(),
                device: None,
            }),
            asker_active: !options.stopped,
            recorded: Mutex::new(Vec::new()),
            failed_records: AtomicUsize::new(options.failed_records),
            closed_first: options.closed_first,
        });
        let now = clock.clone();
        let now_fn: Clock = Arc::new(move || now.load(Ordering::SeqCst));
        let service = if options.own_admission {
            SecretRequests::with_admission(
                store.clone(),
                ledger.clone(),
                options.reader,
                now_fn,
                Arc::new(ReadAdmission::new()),
            )
        } else {
            SecretRequests::new(store.clone(), ledger.clone(), options.reader, now_fn)
        }
        .unwrap();
        Self {
            service,
            store,
            ledger,
            clock,
        }
    }

    async fn answer(&self, answer: SecretRequestAnswer) -> Result<(), SecretRequestError> {
        self.service
            .answer(SecretRequestAnswerInput {
                thread_id: thread(),
                request_id: request_id(),
                answer,
            })
            .await
    }

    fn saved_ref(&self) -> Option<SecretRef> {
        self.service.saved_ref(&thread(), &request_id())
    }

    fn advance(&self, ms: i64) {
        self.clock.fetch_add(ms, Ordering::SeqCst);
    }

    fn recorded(&self) -> Vec<SecretRequest> {
        self.ledger.recorded.lock().unwrap().clone()
    }
}

fn save(secret: &str) -> SecretRequestAnswer {
    SecretRequestAnswer::Save {
        secret: secret.into(),
    }
}

fn login(username: &str, password: &str, key: Option<&str>) -> SecretRequestAnswer {
    SecretRequestAnswer::SaveLogin {
        username: username.into(),
        password: password.into(),
        authenticator_setup_key: key.map(Into::into),
    }
}

fn reference() -> SecretRequestAnswer {
    SecretRequestAnswer::Reference {
        reference: serde_json::from_value(
            serde_json::json!({"provider": "vault", "reference": "op://vault/item/password"}),
        )
        .unwrap(),
    }
}

fn reader(values: Vec<Result<&'static str, ()>>) -> Arc<dyn ReferenceReader> {
    let values = Arc::new(Mutex::new(VecDeque::from(values)));
    Arc::new(FnReader(Box::new(move |_| {
        let next = values.lock().unwrap().pop_front().unwrap_or(Err(()));
        Box::pin(async move { next.map(SecretValue::new) })
    })))
}

fn reason<T: std::fmt::Debug>(result: Result<T, SecretRequestError>) -> Reason {
    result.unwrap_err().reason
}

fn use_reason<T: std::fmt::Debug, E: std::fmt::Debug>(result: Result<T, UseError<E>>) -> Reason {
    result
        .unwrap_err()
        .reason()
        .cloned()
        .expect("a request failure")
}

fn target<'a>(
    secret_ref: &'a SecretRef,
    thread_id: &'a ThreadId,
    origin: &'a str,
) -> FillTarget<'a> {
    FillTarget {
        secret_ref,
        thread_id,
        origin,
    }
}

async fn done(delivery: LoginDelivery) -> Result<LoginDelivery, ()> {
    Ok(delivery)
}

fn login_options() -> Options {
    Options {
        kind: Some(SecretRequestKind::Login),
        site_origin: Some(ORIGIN),
        ..Options::default()
    }
}

#[tokio::test]
async fn a_saved_answer_becomes_a_one_use_ref_and_the_thread_only_learns_it_was_saved() {
    let h = Harness::new(Options::default());
    h.answer(save("ghp_secret")).await.unwrap();
    let recorded = h.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].status, SecretRequestStatus::Saved);
    assert!(
        !serde_json::to_string(&recorded)
            .unwrap()
            .contains("ghp_secret")
    );
    let secret_ref = h.saved_ref().unwrap();
    assert_eq!(
        h.service.consume(&secret_ref, SCOPE).unwrap().expose(),
        "ghp_secret"
    );
    assert!(!h.store.values().iter().any(|v| v.contains("ghp_secret")));
    let again = h.service.consume(&secret_ref, SCOPE).unwrap_err();
    assert!(again.to_string().contains("already used"));
}

#[tokio::test]
async fn a_provider_answer_keeps_one_use_and_origin_restrictions() {
    let h = Harness::new(Options {
        site_origin: Some("https://example.test"),
        reader: Some(reader(vec![Ok("secret-value")])),
        ..Options::default()
    });
    h.answer(reference()).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    assert_eq!(
        reason(
            h.service
                .consume_for_origin(&secret_ref, &thread(), "https://other.test")
                .await
        ),
        Reason::OriginMismatch
    );
    assert_eq!(
        h.service
            .consume_for_origin(&secret_ref, &thread(), "https://example.test")
            .await
            .unwrap()
            .expose(),
        "secret-value"
    );
    assert_eq!(
        reason(
            h.service
                .consume_for_origin(&secret_ref, &thread(), "https://example.test")
                .await
        ),
        Reason::RefUnavailable
    );
    assert!(
        !serde_json::to_string(&h.recorded())
            .unwrap()
            .contains("secret-value")
    );
}

#[tokio::test]
async fn an_unreadable_provider_answer_leaves_the_request_pending_for_retry() {
    let h = Harness::new(Options {
        reader: Some(reader(vec![Err(()), Ok("retry-secret")])),
        ..Options::default()
    });
    assert_eq!(
        reason(h.answer(reference()).await),
        Reason::ReferenceUnreadable
    );
    assert!(h.recorded().is_empty());
    h.answer(reference()).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    assert_eq!(
        h.service.consume(&secret_ref, SCOPE).unwrap().expose(),
        "retry-secret"
    );
}

#[tokio::test]
async fn without_a_provider_a_reference_answer_is_unreadable() {
    let h = Harness::new(Options::default());
    assert_eq!(
        reason(h.answer(reference()).await),
        Reason::ReferenceUnreadable
    );
    assert!(h.saved_ref().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn provider_answers_queue_after_eight_concurrent_reads() {
    let started = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let reader: Arc<dyn ReferenceReader> = {
        let started = started.clone();
        let release = release.clone();
        Arc::new(FnReader(Box::new(move |_| {
            started.fetch_add(1, Ordering::SeqCst);
            let release = release.clone();
            Box::pin(async move {
                release.acquire().await.unwrap().forget();
                Ok(SecretValue::new("fixture-value"))
            })
        })))
    };
    let h = Arc::new(Harness::new(Options {
        reader: Some(reader),
        own_admission: true,
        ..Options::default()
    }));
    let tasks: Vec<_> = (0..9)
        .map(|_| {
            let h = h.clone();
            tokio::spawn(async move { h.answer(reference()).await })
        })
        .collect();
    while started.load(Ordering::SeqCst) < 8 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(started.load(Ordering::SeqCst), 8);
    release.add_permits(9);
    for task in tasks {
        let _ = task.await.unwrap();
    }
    assert_eq!(started.load(Ordering::SeqCst), 9);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_concurrent_uses_of_one_ref_hand_the_value_out_once() {
    let h = Arc::new(Harness::new(Options::default()));
    h.answer(save("ghp_secret")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let uses: Vec<_> = (0..2)
        .map(|_| {
            let (h, secret_ref) = (h.clone(), secret_ref.clone());
            std::thread::spawn(move || h.service.consume(&secret_ref, SCOPE).is_ok())
        })
        .collect();
    let mut results: Vec<bool> = uses.into_iter().map(|t| t.join().unwrap()).collect();
    results.sort();
    assert_eq!(results, [false, true]);
}

#[tokio::test]
async fn a_plain_sign_in_fill_holds_its_ref_and_puts_it_back_only_when_nothing_was_delivered() {
    let h = Harness::new(Options {
        site_origin: Some(ORIGIN),
        ..Options::default()
    });
    h.answer(save("test-password")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    // A wrong destination leaves the ref on its own site.
    assert_eq!(
        use_reason(
            h.service
                .use_secret(target(&secret_ref, &me, "https://other.example"), |_| done(
                    LoginDelivery::Complete
                ))
                .await
        ),
        Reason::OriginMismatch
    );
    // While a fill holds the ref, no other use can take it; a fill that delivered nothing
    // (refused before typing) puts it back.
    let (service, held, me_ref) = (&h.service, &secret_ref, &me);
    let delivered = h
        .service
        .use_secret(target(&secret_ref, &me, ORIGIN), |value| async move {
            assert_eq!(value.expose(), "test-password");
            assert_eq!(
                reason(service.consume_for_origin(held, me_ref, ORIGIN).await),
                Reason::RefUnavailable
            );
            assert_eq!(
                use_reason(
                    service
                        .consume_for_device_if(held, me_ref, |v| Ok::<_, ()>(v.to_owned()))
                        .await
                ),
                Reason::RefUnavailable
            );
            assert_eq!(
                use_reason(
                    service
                        .use_secret(target(held, me_ref, ORIGIN), |_| done(
                            LoginDelivery::Complete
                        ))
                        .await
                ),
                Reason::RefUnavailable
            );
            Ok::<_, ()>(LoginDelivery::None)
        })
        .await
        .unwrap();
    assert_eq!(delivered, LoginDelivery::None);
    // Delivered (or possibly delivered): spent, once.
    assert_eq!(
        h.service
            .use_secret(target(&secret_ref, &me, ORIGIN), |_| done(
                LoginDelivery::Partial
            ))
            .await
            .unwrap(),
        LoginDelivery::Partial
    );
    assert_eq!(
        use_reason(
            h.service
                .use_secret(target(&secret_ref, &me, ORIGIN), |_| done(
                    LoginDelivery::Complete
                ))
                .await
        ),
        Reason::RefUnavailable
    );
    assert!(h.store.values().is_empty());
}

#[tokio::test]
async fn a_plain_sign_in_fill_that_fails_spends_its_ref_and_refuses_login_card_and_unbound_refs() {
    let h = Harness::new(Options {
        site_origin: Some(ORIGIN),
        ..Options::default()
    });
    h.answer(save("test-password")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    // A fill that failed may have typed: fail closed.
    assert!(matches!(
        h.service
            .use_secret(target(&secret_ref, &me, ORIGIN), |_| async {
                Err::<LoginDelivery, _>("lost")
            })
            .await,
        Err(UseError::Fill("lost"))
    ));
    assert!(h.store.values().is_empty());

    let unbound = Harness::new(Options::default());
    unbound.answer(save("test-password")).await.unwrap();
    let unbound_ref = unbound.saved_ref().unwrap();
    assert_eq!(
        use_reason(
            unbound
                .service
                .use_secret(target(&unbound_ref, &me, ORIGIN), |_| done(
                    LoginDelivery::Complete
                ))
                .await
        ),
        Reason::OriginRequired
    );
    assert_eq!(unbound.store.values().len(), 1);

    let login_h = Harness::new(login_options());
    login_h
        .answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let login_ref = login_h.saved_ref().unwrap();
    assert_eq!(
        use_reason(
            login_h
                .service
                .use_secret(target(&login_ref, &me, ORIGIN), |_| done(
                    LoginDelivery::Complete
                ))
                .await
        ),
        Reason::LoginRef
    );
    assert_eq!(login_h.store.values().len(), 1);
}

#[tokio::test]
async fn a_save_that_loses_to_the_card_closing_deletes_the_value_and_says_so() {
    let h = Harness::new(Options {
        closed_first: true,
        ..Options::default()
    });
    assert_eq!(
        reason(h.answer(save("ghp_secret")).await),
        Reason::AgentStopped
    );
    assert!(!h.store.values().iter().any(|v| v.contains("ghp_secret")));
}

#[tokio::test]
async fn a_save_whose_record_failed_can_be_saved_again() {
    let h = Harness::new(Options {
        failed_records: 1,
        ..Options::default()
    });
    assert_eq!(
        reason(h.answer(save("ghp_secret")).await),
        Reason::RecordFailed
    );
    assert!(h.store.values().is_empty());
    h.answer(save("ghp_secret")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    assert_eq!(
        h.service.consume(&secret_ref, SCOPE).unwrap().expose(),
        "ghp_secret"
    );
}

#[tokio::test]
async fn a_ref_only_works_in_the_scope_it_was_entered_for() {
    let h = Harness::new(Options::default());
    h.answer(save("ghp_secret")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let elsewhere = h.service.consume(&secret_ref, "project-other").unwrap_err();
    assert!(elsewhere.to_string().contains("does not exist"));
    assert_eq!(
        h.service.consume(&secret_ref, SCOPE).unwrap().expose(),
        "ghp_secret"
    );
}

fn device_value(raw: &str) -> Result<String, ()> {
    (!raw.is_empty()).then(|| raw.to_owned()).ok_or(())
}

#[tokio::test]
async fn a_device_fill_takes_a_plain_ref_once_and_a_failed_check_keeps_it() {
    let h = Harness::new(Options::default());
    h.answer(save("482910")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    assert!(secret_ref.is_well_formed());
    let refused = h
        .service
        .consume_for_device_if(&secret_ref, &thread(), |_| Err::<(), _>("too long"))
        .await;
    assert!(matches!(refused, Err(UseError::Fill("too long"))));
    let value = h
        .service
        .consume_for_device_if(&secret_ref, &thread(), device_value)
        .await
        .unwrap();
    assert_eq!(value, "482910");
    assert_eq!(
        use_reason(
            h.service
                .consume_for_device_if(&secret_ref, &thread(), device_value)
                .await
        ),
        Reason::RefUnavailable
    );
}

#[tokio::test]
async fn a_device_fill_refuses_website_bound_and_login_refs_and_keeps_them() {
    let site = Harness::new(Options {
        site_origin: Some("https://example.test"),
        ..Options::default()
    });
    site.answer(save("site-secret")).await.unwrap();
    let site_ref = site.saved_ref().unwrap();
    assert_eq!(
        use_reason(
            site.service
                .consume_for_device_if(&site_ref, &thread(), device_value)
                .await
        ),
        Reason::OriginBound
    );
    assert_eq!(
        site.service
            .consume_for_origin(&site_ref, &thread(), "https://example.test")
            .await
            .unwrap()
            .expose(),
        "site-secret",
        "a refused device fill must leave the website ref usable on its site"
    );

    let login = Harness::new(login_options());
    login
        .answer(self::login("alice", "pw-123456", None))
        .await
        .unwrap();
    let login_ref = login.saved_ref().unwrap();
    assert_eq!(
        use_reason(
            login
                .service
                .consume_for_device_if(&login_ref, &thread(), device_value)
                .await
        ),
        Reason::LoginRef
    );
    assert!(!SecretRef::new("secret-ref:XYZ").is_well_formed());
    assert!(SecretRef::has_ref_prefix("secret-ref:XYZ"));
    assert!(!SecretRef::has_ref_prefix("iphone.passcode"));
}

#[tokio::test]
async fn declining_stores_nothing_and_a_request_is_answered_once() {
    let h = Harness::new(Options::default());
    h.answer(SecretRequestAnswer::Decline).await.unwrap();
    assert!(h.store.values().is_empty());
    assert!(h.saved_ref().is_none());
    let late = h.answer(save("ghp_secret")).await.unwrap_err();
    assert!(late.to_string().contains("already answered"));
    assert_eq!(h.recorded().len(), 1);
    assert_eq!(h.recorded()[0].status, SecretRequestStatus::Declined);
    assert!(h.store.values().is_empty());
}

#[tokio::test]
async fn works_in_threads_with_long_ids_such_as_a_delegated_subagents() {
    let h = Harness::new(Options::default());
    let delegated: ThreadId = format!(
        "thread:delegated-task:command%3Amcp%3A{}%3Adelegate-task%3Arelease-notes-v0.2.0-{}",
        "a".repeat(36),
        "b".repeat(40)
    )
    .into();
    h.service
        .answer(SecretRequestAnswerInput {
            thread_id: delegated.clone(),
            request_id: request_id(),
            answer: save("ghp_secret"),
        })
        .await
        .unwrap();
    assert!(h.store.names().unwrap().iter().all(|name| name.len() < 100));
    let secret_ref = h.service.saved_ref(&delegated, &request_id()).unwrap();
    assert_eq!(
        h.service.consume(&secret_ref, SCOPE).unwrap().expose(),
        "ghp_secret"
    );
}

#[tokio::test]
async fn refuses_an_answer_once_the_agent_that_asked_has_stopped() {
    let h = Harness::new(Options {
        stopped: true,
        ..Options::default()
    });
    let late = h.answer(save("ghp_secret")).await.unwrap_err();
    assert!(late.to_string().contains("has stopped"));
    assert!(h.store.values().is_empty());
    assert!(h.recorded().is_empty());
}

#[tokio::test]
async fn a_used_value_that_cannot_be_deleted_is_not_handed_out() {
    let h = Harness::new(Options {
        remove_fails: true,
        ..Options::default()
    });
    h.answer(save("ghp_secret")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let failed = h.service.consume(&secret_ref, SCOPE).unwrap_err();
    assert!(failed.to_string().contains("Could not use"));
}

#[tokio::test]
async fn a_ref_expires_after_24_hours() {
    let h = Harness::new(Options::default());
    h.answer(save("ghp_secret")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    h.advance(SECRET_REF_TTL_MS + 1);
    assert_eq!(
        reason(h.service.consume(&secret_ref, SCOPE)),
        Reason::RefExpired
    );
    assert!(h.store.values().is_empty());
}

#[tokio::test]
async fn a_ref_is_still_usable_at_exactly_24_hours() {
    let h = Harness::new(Options::default());
    h.answer(save("ghp_secret")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    h.advance(SECRET_REF_TTL_MS);
    assert!(h.service.consume(&secret_ref, SCOPE).is_ok());
}

#[tokio::test]
async fn a_malformed_ref_is_invalid() {
    let h = Harness::new(Options::default());
    for bad in [
        "secret-ref:abc",
        "secret-ref:../../etc/passwd",
        "ghp_x",
        &format!("secret-ref:{}", "A".repeat(32)),
    ] {
        assert_eq!(
            reason(h.service.consume(&SecretRef::new(bad), SCOPE)),
            Reason::InvalidRef
        );
    }
}

#[tokio::test]
async fn startup_and_hourly_sweeps_remove_expired_values() {
    let store = Arc::new(MemoryStore::default());
    let clock = Arc::new(AtomicI64::new(START));
    let h = Harness::with_store(Options::default(), store, clock.clone());
    h.answer(save("ghp_secret")).await.unwrap();
    assert_eq!(h.service.sweep(), (0, 0));
    h.advance(SECRET_REF_TTL_MS);
    assert_eq!(h.service.sweep(), (0, 0));
    h.advance(1);
    assert_eq!(h.service.sweep(), (1, 0));
    assert!(h.store.values().is_empty());
    // The salt survives every sweep: refs stay stable across restarts.
    assert_eq!(h.store.len(), 1);
}

fn temp_dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn a_file_request_moves_its_value_to_an_owner_only_file_once() {
    let directory = temp_dir();
    let options = || Options {
        delivery: Some(SecretDelivery::File),
        directory: Some(directory.path().to_owned()),
        ..Options::default()
    };
    let h = Harness::new(options());
    h.answer(save("cf_token'$(id)")).await.unwrap();
    assert_eq!(h.recorded()[0].delivery, Some(SecretDelivery::File));
    let file = h
        .service
        .save_to_file(&thread(), &request_id())
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "cf_token'$(id)");
    assert!(h.store.values().is_empty());
    #[cfg(unix)]
    {
        assert_eq!(mode(&file), 0o600);
        assert_eq!(mode(file.parent().unwrap()), 0o700);
    }
    // Every platform (R-FP-5): on Windows a mode is no ACL, so this checks the DACL.
    assert!(is_private(&file).unwrap());
    assert!(is_private(file.parent().unwrap()).unwrap());
    // A retried request gets the same file; the value is never a ref again.
    assert_eq!(
        h.service
            .save_to_file(&thread(), &request_id())
            .await
            .unwrap(),
        file
    );
    let name = file.file_name().unwrap().to_str().unwrap();
    let reused = SecretRef::new(format!("secret-ref:{name}"));
    assert_eq!(
        reason(h.service.consume(&reused, SCOPE)),
        Reason::RefUnavailable
    );

    let mtime = std::fs::metadata(&file)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let clock = Arc::new(AtomicI64::new(mtime + SECRET_FILE_TTL_MS));
    Harness::with_store(options(), Arc::new(MemoryStore::default()), clock.clone());
    assert!(file.exists());
    clock.store(mtime + SECRET_FILE_TTL_MS + 1, Ordering::SeqCst);
    Harness::with_store(options(), Arc::new(MemoryStore::default()), clock);
    assert!(!file.exists());
}

#[tokio::test]
async fn a_failed_file_write_keeps_the_value_so_the_request_can_retry() {
    let directory = temp_dir();
    let h = Harness::new(Options {
        delivery: Some(SecretDelivery::File),
        directory: Some(directory.path().to_owned()),
        ..Options::default()
    });
    h.answer(save("cf_token")).await.unwrap();
    let name = h.request_key();
    // A non-empty directory where the partial file goes makes the write fail.
    let partial = directory
        .path()
        .join("secret-files")
        .join(thread().as_str())
        .join(format!("{name}.partial"));
    std::fs::create_dir_all(partial.join("block")).unwrap();
    assert_eq!(
        reason(h.service.save_to_file(&thread(), &request_id()).await),
        Reason::StoreFailed
    );
    std::fs::remove_dir_all(&partial).unwrap();
    let file = h
        .service
        .save_to_file(&thread(), &request_id())
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(file).unwrap(), "cf_token");
}

#[tokio::test]
async fn a_file_is_not_delivered_while_its_stored_copy_cannot_be_removed() {
    let directory = temp_dir();
    let h = Harness::new(Options {
        delivery: Some(SecretDelivery::File),
        directory: Some(directory.path().to_owned()),
        remove_fails: true,
        ..Options::default()
    });
    h.answer(save("cf_token")).await.unwrap();
    assert_eq!(
        reason(h.service.save_to_file(&thread(), &request_id()).await),
        Reason::ConsumeFailed
    );
    // A retry finds the file but still will not hand it out until the removal works.
    assert_eq!(
        reason(h.service.save_to_file(&thread(), &request_id()).await),
        Reason::ConsumeFailed
    );
}

#[tokio::test]
async fn a_secret_the_card_promised_to_keep_from_the_agent_is_never_written_to_a_file() {
    let h = Harness::new(Options::default());
    h.answer(save("ghp_secret")).await.unwrap();
    assert_eq!(
        reason(h.service.save_to_file(&thread(), &request_id()).await),
        Reason::NotAFileRequest
    );
    assert!(h.store.values().iter().any(|v| v.contains("ghp_secret")));
}

#[tokio::test]
async fn a_site_bound_answer_is_recorded_with_its_origin_and_consumed_only_once_there() {
    let h = Harness::new(Options {
        site_origin: Some(ORIGIN),
        ..Options::default()
    });
    h.answer(save("pass")).await.unwrap();
    assert_eq!(h.recorded()[0].site_origin.as_deref(), Some(ORIGIN));
    assert_eq!(h.recorded()[0].status, SecretRequestStatus::Saved);
    let secret_ref = h.saved_ref().unwrap();
    assert_eq!(
        h.service
            .consume_for_origin(&secret_ref, &thread(), ORIGIN)
            .await
            .unwrap()
            .expose(),
        "pass"
    );
    assert!(h.store.values().is_empty());
    assert_eq!(
        reason(
            h.service
                .consume_for_origin(&secret_ref, &thread(), ORIGIN)
                .await
        ),
        Reason::RefUnavailable
    );
}

#[tokio::test]
async fn a_mismatched_origin_refuses_a_ref_without_consuming_its_value() {
    let h = Harness::new(Options {
        site_origin: Some(ORIGIN),
        ..Options::default()
    });
    h.answer(save("pass")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    assert_eq!(
        reason(
            h.service
                .consume_for_origin(&secret_ref, &thread(), "https://other.example.com")
                .await
        ),
        Reason::OriginMismatch
    );
    assert_eq!(
        h.service
            .consume_for_origin(&secret_ref, &thread(), ORIGIN)
            .await
            .unwrap()
            .expose(),
        "pass"
    );
}

#[tokio::test]
async fn browser_consumption_requires_an_origin_bound_ref_and_preserves_an_unbound_value() {
    let h = Harness::new(Options::default());
    h.answer(save("pass")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    assert_eq!(
        reason(
            h.service
                .consume_for_origin(&secret_ref, &thread(), ORIGIN)
                .await
        ),
        Reason::OriginRequired
    );
    assert_eq!(
        h.service.consume(&secret_ref, SCOPE).unwrap().expose(),
        "pass"
    );
}

#[tokio::test]
async fn generic_consumption_and_file_delivery_refuse_a_bound_ref_without_consuming_it() {
    let directory = temp_dir();
    let h = Harness::new(Options {
        site_origin: Some(ORIGIN),
        delivery: Some(SecretDelivery::File),
        directory: Some(directory.path().to_owned()),
        ..Options::default()
    });
    h.answer(save("pass")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    assert_eq!(
        reason(h.service.consume(&secret_ref, SCOPE)),
        Reason::OriginBound
    );
    assert_eq!(
        reason(h.service.save_to_file(&thread(), &request_id()).await),
        Reason::OriginBound
    );
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    assert_eq!(
        h.service
            .consume_for_origin(&secret_ref, &thread(), ORIGIN)
            .await
            .unwrap()
            .expose(),
        "pass"
    );
}

#[tokio::test]
async fn a_bound_request_refuses_fewer_than_four_characters_without_storing_or_recording() {
    let h = Harness::new(Options {
        site_origin: Some(ORIGIN),
        ..Options::default()
    });
    assert_eq!(
        reason(h.answer(save("abc")).await),
        Reason::TooShortForSignIn
    );
    assert!(h.store.values().is_empty());
    assert!(h.recorded().is_empty());
    assert!(h.saved_ref().is_none());
}

#[tokio::test]
async fn rejects_a_single_secret_answer_to_a_login_request_without_storing_it() {
    let h = Harness::new(login_options());
    assert_eq!(
        reason(h.answer(save("test-password")).await),
        Reason::AnswerMismatch
    );
    assert!(h.store.values().is_empty());
}

#[tokio::test]
async fn rejects_a_login_answer_to_a_single_secret_request_without_storing_it() {
    let h = Harness::new(Options::default());
    assert_eq!(
        reason(h.answer(login("test-user", "test-password", None)).await),
        Reason::AnswerMismatch
    );
    assert!(h.store.values().is_empty());
}

#[tokio::test]
async fn a_code_request_takes_a_one_line_value_bound_to_its_origin() {
    let h = Harness::new(Options {
        kind: Some(SecretRequestKind::Code),
        site_origin: Some(ORIGIN),
        ..Options::default()
    });
    assert_eq!(
        reason(h.answer(login("u", "123456", None)).await),
        Reason::AnswerMismatch
    );
    h.answer(save("123456")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    assert_eq!(
        h.service
            .consume_for_origin(&secret_ref, &thread(), ORIGIN)
            .await
            .unwrap()
            .expose(),
        "123456"
    );
}

#[tokio::test]
async fn a_kind_from_a_newer_build_accepts_only_a_decline() {
    let h = Harness::new(Options {
        kind: Some(SecretRequestKind::Unknown("passkey".into())),
        ..Options::default()
    });
    assert_eq!(
        reason(h.answer(save("value")).await),
        Reason::AnswerMismatch
    );
    h.answer(SecretRequestAnswer::Decline).await.unwrap();
}

#[tokio::test]
async fn stores_a_login_answer_privately_and_refuses_the_single_secret_consumer() {
    let h = Harness::new(login_options());
    h.answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    assert_eq!(
        reason(
            h.service
                .consume_for_origin(&secret_ref, &thread(), ORIGIN)
                .await
        ),
        Reason::LoginRef
    );
    assert_eq!(h.store.values().len(), 1);
    let recorded = serde_json::to_string(&h.recorded()).unwrap();
    assert!(!recorded.contains("test-user") && !recorded.contains("test-password"));
}

#[tokio::test]
async fn a_login_item_is_bound_to_its_requesting_thread_and_origin() {
    let h = Harness::new(login_options());
    h.answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let other: ThreadId = "other-thread".into();
    assert_eq!(
        use_reason(
            h.service
                .use_login(target(&secret_ref, &other, ORIGIN), |_| done(
                    LoginDelivery::Complete
                ))
                .await
        ),
        Reason::RefUnavailable
    );
    let me = thread();
    assert_eq!(
        use_reason(
            h.service
                .use_login(target(&secret_ref, &me, "https://other.example"), |_| {
                    done(LoginDelivery::Complete)
                })
                .await
        ),
        Reason::OriginMismatch
    );
    let delivered = h
        .service
        .use_login(target(&secret_ref, &me, ORIGIN), |item| {
            assert_eq!(item.username, "test-user");
            assert_eq!(item.password, "test-password");
            done(LoginDelivery::Complete)
        })
        .await
        .unwrap();
    assert_eq!(delivered, LoginDelivery::Complete);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_login_with_no_delivery_stays_available_and_concurrent_complete_fills_use_it_once() {
    let h = Arc::new(Harness::new(login_options()));
    h.answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    assert_eq!(
        h.service
            .use_login(target(&secret_ref, &me, ORIGIN), |_| done(
                LoginDelivery::None
            ))
            .await
            .unwrap(),
        LoginDelivery::None
    );
    let tasks: Vec<_> = (0..2)
        .map(|_| {
            let (h, secret_ref) = (h.clone(), secret_ref.clone());
            tokio::spawn(async move {
                let me = thread();
                h.service
                    .use_login(target(&secret_ref, &me, ORIGIN), |_| async {
                        tokio::task::yield_now().await;
                        Ok::<_, ()>(LoginDelivery::Complete)
                    })
                    .await
                    .is_ok()
            })
        })
        .collect();
    let mut results = Vec::new();
    for task in tasks {
        results.push(task.await.unwrap());
    }
    results.sort();
    assert_eq!(results, [false, true]);
}

#[tokio::test]
async fn keeps_a_delivered_login_unavailable_if_deleting_its_stored_item_fails() {
    for delivery in [
        LoginDelivery::Partial,
        LoginDelivery::Complete,
        LoginDelivery::Uncertain,
    ] {
        let h = Harness::new(Options {
            remove_fails: true,
            ..login_options()
        });
        h.answer(login("test-user", "test-password", None))
            .await
            .unwrap();
        let secret_ref = h.saved_ref().unwrap();
        let me = thread();
        assert_eq!(
            use_reason(
                h.service
                    .use_login(target(&secret_ref, &me, ORIGIN), |_| done(delivery))
                    .await
            ),
            Reason::ConsumeFailed
        );
        assert_eq!(
            use_reason(
                h.service
                    .use_login(target(&secret_ref, &me, ORIGIN), |_| done(
                        LoginDelivery::Complete
                    ))
                    .await
            ),
            Reason::RefUnavailable
        );
    }
}

#[tokio::test]
async fn a_failed_login_fill_removes_the_item() {
    for remove_fails in [false, true] {
        let h = Harness::new(Options {
            remove_fails,
            ..login_options()
        });
        h.answer(login("test-user", "test-password", None))
            .await
            .unwrap();
        let secret_ref = h.saved_ref().unwrap();
        let me = thread();
        let failed = h
            .service
            .use_login(target(&secret_ref, &me, ORIGIN), |_| async {
                Err::<LoginDelivery, _>("unknown delivery")
            })
            .await;
        assert!(matches!(failed, Err(UseError::Fill("unknown delivery"))));
        if !remove_fails {
            assert!(h.saved_ref().is_none());
        }
        assert_eq!(
            use_reason(
                h.service
                    .use_login(target(&secret_ref, &me, ORIGIN), |_| done(
                        LoginDelivery::Complete
                    ))
                    .await
            ),
            Reason::RefUnavailable
        );
    }
}

#[tokio::test]
async fn a_login_fill_dropped_part_way_removes_the_item() {
    let h = Harness::new(login_options());
    h.answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    let fill = h
        .service
        .use_login(target(&secret_ref, &me, ORIGIN), |_| async {
            std::future::pending::<()>().await;
            Ok::<_, ()>(LoginDelivery::Complete)
        });
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(20), fill)
            .await
            .is_err()
    );
    assert!(h.saved_ref().is_none());
}

#[tokio::test]
async fn a_held_login_fill_does_not_block_an_unrelated_secret_and_reserves_its_own_ref() {
    let h = Arc::new(Harness::new(login_options()));
    h.answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let other_ref = SecretRef::new(format!("secret-ref:{}", "a".repeat(32)));
    h.store
        .set(
            &format!("secret-request-{}", "a".repeat(32)),
            serde_json::json!({"scope": SCOPE, "value": "other-secret", "savedAt": START, "origin": ORIGIN})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let first = {
        let (h, secret_ref) = (h.clone(), secret_ref.clone());
        tokio::spawn(async move {
            let me = thread();
            h.service
                .use_login(target(&secret_ref, &me, ORIGIN), |_| async move {
                    entered_tx.send(()).unwrap();
                    release_rx.await.unwrap();
                    Ok::<_, ()>(LoginDelivery::Complete)
                })
                .await
                .unwrap()
        })
    };
    entered_rx.await.unwrap();
    assert_eq!(
        h.service
            .consume_for_origin(&other_ref, &thread(), ORIGIN)
            .await
            .unwrap()
            .expose(),
        "other-secret"
    );
    let me = thread();
    assert_eq!(
        use_reason(
            h.service
                .use_login(target(&secret_ref, &me, ORIGIN), |_| done(
                    LoginDelivery::Complete
                ))
                .await
        ),
        Reason::RefUnavailable
    );
    release_tx.send(()).unwrap();
    assert_eq!(first.await.unwrap(), LoginDelivery::Complete);
}

#[tokio::test]
async fn a_partially_or_uncertainly_delivered_login_is_consumed_and_cannot_be_reused() {
    for delivery in [LoginDelivery::Partial, LoginDelivery::Uncertain] {
        let h = Harness::new(login_options());
        h.answer(login("test-user", "test-password", None))
            .await
            .unwrap();
        let secret_ref = h.saved_ref().unwrap();
        let me = thread();
        assert_eq!(
            h.service
                .use_login(target(&secret_ref, &me, ORIGIN), |_| done(delivery))
                .await
                .unwrap(),
            delivery
        );
        assert!(h.saved_ref().is_none());
        assert_eq!(
            use_reason(
                h.service
                    .use_login(target(&secret_ref, &me, ORIGIN), |_| done(
                        LoginDelivery::Complete
                    ))
                    .await
            ),
            Reason::RefUnavailable
        );
    }
}

// SecretRequestsCard.test.ts

fn card_answer(cvc: &str) -> SecretRequestAnswer {
    SecretRequestAnswer::SaveCard {
        number: "1234 5678-9012".into(),
        expiry_month: "01".into(),
        expiry_year: "29".into(),
        cvc: cvc.into(),
        name: "  Test Name  ".into(),
    }
}

fn card_options() -> Options {
    Options {
        kind: Some(SecretRequestKind::Card),
        site_origin: Some(ORIGIN),
        ..Options::default()
    }
}

#[tokio::test]
async fn card_answers_require_the_matching_request_kind() {
    let h = Harness::new(Options::default());
    assert_eq!(
        reason(h.answer(card_answer("003")).await),
        Reason::AnswerMismatch
    );
    let h = Harness::new(login_options());
    assert_eq!(
        reason(h.answer(card_answer("003")).await),
        Reason::AnswerMismatch
    );
}

#[tokio::test]
async fn a_card_request_rejects_invalid_details_without_saving() {
    let h = Harness::new(card_options());
    assert_eq!(
        reason(h.answer(card_answer("x")).await),
        Reason::InvalidCard
    );
    assert!(h.saved_ref().is_none());
}

#[tokio::test]
async fn a_card_request_without_an_origin_is_refused() {
    let h = Harness::new(Options {
        kind: Some(SecretRequestKind::Card),
        ..Options::default()
    });
    assert_eq!(
        reason(h.answer(card_answer("003")).await),
        Reason::OriginRequired
    );
}

#[tokio::test]
async fn card_items_are_private_bound_to_thread_and_origin_and_refuse_other_consumers() {
    let h = Harness::new(card_options());
    for answer in [save("password"), login("name", "password", None)] {
        assert_eq!(reason(h.answer(answer).await), Reason::AnswerMismatch);
    }
    h.answer(card_answer("003")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    let other: ThreadId = "other".into();
    assert_eq!(
        reason(h.service.consume_for_origin(&secret_ref, &me, ORIGIN).await),
        Reason::CardRef
    );
    assert_eq!(
        reason(h.service.consume(&secret_ref, SCOPE)),
        Reason::CardRef
    );
    assert_eq!(
        use_reason(
            h.service
                .use_login(target(&secret_ref, &me, ORIGIN), |_| done(
                    LoginDelivery::Complete
                ))
                .await
        ),
        Reason::RefUnavailable
    );
    assert_eq!(
        use_reason(
            h.service
                .use_card(target(&secret_ref, &other, ORIGIN), |_| done(
                    LoginDelivery::Complete
                ))
                .await
        ),
        Reason::RefUnavailable
    );
    assert_eq!(
        use_reason(
            h.service
                .use_card(target(&secret_ref, &me, "https://other.example"), |_| {
                    done(LoginDelivery::Complete)
                })
                .await
        ),
        Reason::OriginMismatch
    );
    assert_eq!(
        h.service
            .use_card(target(&secret_ref, &me, ORIGIN), |card| {
                assert_eq!(card.number, "123456789012");
                assert_eq!(card.expiry_month, "01");
                assert_eq!(card.expiry_year, "2029");
                assert_eq!(card.cvc, "003");
                assert_eq!(card.name, "  Test Name  ");
                done(LoginDelivery::None)
            })
            .await
            .unwrap(),
        LoginDelivery::None
    );
    assert_eq!(
        h.service
            .use_card(target(&secret_ref, &me, ORIGIN), |_| done(
                LoginDelivery::Complete
            ))
            .await
            .unwrap(),
        LoginDelivery::Complete
    );
    assert!(h.saved_ref().is_none());
}

// SecretRequestsAuthenticator.test.ts

const KEY: &str = "JBSWY3DP";

#[tokio::test]
async fn rejects_an_invalid_setup_key_without_storing_or_recording_it() {
    let h = Harness::new(login_options());
    assert_eq!(
        reason(h.answer(login("user", "password", Some("invalid1"))).await),
        Reason::InvalidAuthenticatorSetupKey
    );
    assert_eq!(h.store.len(), 1);
    assert!(h.recorded().is_empty());
}

#[tokio::test]
async fn code_survives_login_enforces_its_bindings_and_counts_only_delivered_fills() {
    let h = Harness::new(login_options());
    h.answer(login("user", "password", Some(KEY)))
        .await
        .unwrap();
    assert!(!serde_json::to_string(&h.recorded()).unwrap().contains(KEY));
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    let other: ThreadId = "other".into();
    h.service
        .use_login(target(&secret_ref, &me, ORIGIN), |_| {
            done(LoginDelivery::Complete)
        })
        .await
        .unwrap();
    let code = |thread_id: &ThreadId, origin: &str, result: LoginDelivery| {
        let (secret_ref, thread_id, origin) =
            (secret_ref.clone(), thread_id.clone(), origin.to_owned());
        let service = &h.service;
        async move {
            service
                .use_one_time_code(target(&secret_ref, &thread_id, &origin), |setup| {
                    assert!(generate_code(&setup, 59_000).is_some());
                    done(result)
                })
                .await
        }
    };
    assert_eq!(
        use_reason(code(&other, ORIGIN, LoginDelivery::Complete).await),
        Reason::RefUnavailable
    );
    assert_eq!(
        use_reason(code(&me, "https://elsewhere.example", LoginDelivery::Complete).await),
        Reason::OriginMismatch
    );
    assert_eq!(
        code(&me, ORIGIN, LoginDelivery::None).await.unwrap(),
        LoginDelivery::None
    );
    for _ in 0..3 {
        assert_eq!(
            code(&me, ORIGIN, LoginDelivery::Complete).await.unwrap(),
            LoginDelivery::Complete
        );
    }
    assert_eq!(
        use_reason(code(&me, ORIGIN, LoginDelivery::Complete).await),
        Reason::RefUnavailable
    );
}

#[tokio::test]
async fn code_expires_ten_minutes_after_login_completion() {
    let h = Harness::new(login_options());
    h.answer(login("user", "password", Some(KEY)))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    h.advance(60 * 60 * 1000);
    h.service
        .use_login(target(&secret_ref, &me, ORIGIN), |_| {
            done(LoginDelivery::Complete)
        })
        .await
        .unwrap();
    h.advance(599_000);
    assert_eq!(
        h.service
            .use_one_time_code(target(&secret_ref, &me, ORIGIN), |_| done(
                LoginDelivery::Complete
            ))
            .await
            .unwrap(),
        LoginDelivery::Complete
    );
    h.advance(1_000);
    assert_eq!(
        use_reason(
            h.service
                .use_one_time_code(target(&secret_ref, &me, ORIGIN), |_| {
                    done(LoginDelivery::Complete)
                })
                .await
        ),
        Reason::RefExpired
    );
}

#[tokio::test]
async fn an_unused_code_expires_after_24_hours() {
    let h = Harness::new(login_options());
    h.answer(login("user", "password", Some(KEY)))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    h.advance(SECRET_REF_TTL_MS);
    assert_eq!(
        use_reason(
            h.service
                .use_one_time_code(target(&secret_ref, &me, ORIGIN), |_| {
                    done(LoginDelivery::Complete)
                })
                .await
        ),
        Reason::RefExpired
    );
}

#[tokio::test]
async fn a_code_without_an_origin_is_refused() {
    let h = Harness::new(Options {
        kind: Some(SecretRequestKind::Login),
        ..Options::default()
    });
    assert_eq!(
        reason(h.answer(login("user", "password", Some(KEY))).await),
        Reason::OriginRequired
    );
}

#[tokio::test]
async fn a_failed_final_deletion_keeps_the_code_unavailable() {
    let h = Harness::new(Options {
        remove_fails: true,
        ..login_options()
    });
    h.answer(login("user", "password", Some(KEY)))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    h.service
        .use_login(target(&secret_ref, &me, ORIGIN), |_| {
            done(LoginDelivery::Complete)
        })
        .await
        .unwrap();
    let code = || {
        h.service
            .use_one_time_code(target(&secret_ref, &me, ORIGIN), |_| {
                done(LoginDelivery::Complete)
            })
    };
    code().await.unwrap();
    code().await.unwrap();
    assert_eq!(use_reason(code().await), Reason::ConsumeFailed);
    assert_eq!(use_reason(code().await), Reason::RefUnavailable);
}

// Origins (v1 normalizeSecretOrigin).

#[test]
fn origins_are_http_or_https_origins_only() {
    assert_eq!(
        normalize_secret_origin(" https://Example.com:443/login?x=1 ").as_deref(),
        Some("https://example.com")
    );
    assert_eq!(
        normalize_secret_origin("http://localhost:8080/").as_deref(),
        Some("http://localhost:8080")
    );
    assert_eq!(
        normalize_secret_origin("https://bücher.example/").as_deref(),
        Some("https://xn--bcher-kva.example")
    );
    for bad in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "not a url",
        "otpauth://totp/x",
    ] {
        assert!(normalize_secret_origin(bad).is_none(), "{bad}");
    }
}

// The file store (v1 ServerSecretStore).

#[test]
fn the_file_store_is_owner_only_and_create_never_replaces() {
    let directory = temp_dir();
    let root = directory.path().join("secrets");
    let store = FileSecretStore::open(&root).unwrap();
    store.create("a", b"one").unwrap();
    let error = store.create("a", b"two").unwrap_err();
    assert!(error.is_already_exists());
    assert_eq!(store.get("a").unwrap().as_deref(), Some(&b"one"[..]));
    store.set("a", b"three").unwrap();
    assert_eq!(store.get("a").unwrap().as_deref(), Some(&b"three"[..]));
    #[cfg(unix)]
    {
        assert_eq!(mode(&root), 0o700);
        assert_eq!(mode(&root.join("a.bin")), 0o600);
    }
    // Every platform (R-FP-5): on Windows this reads the DACL (owner-only), not a mode.
    assert!(is_private(&root).unwrap());
    assert!(is_private(&root.join("a.bin")).unwrap());
    for bad in ["../x", "a/b", "a\\b", "a\0b", ""] {
        assert!(matches!(store.get(bad), Err(StoreError::Name)), "{bad:?}");
    }
    store.remove("a").unwrap();
    store.remove("a").unwrap();
    assert_eq!(store.get("a").unwrap(), None);
    // No temporary files are left behind.
    assert!(store.names().unwrap().is_empty());
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    let salt = store.get_or_create_random("salt", 32).unwrap();
    assert_eq!(salt.len(), 32);
    assert_eq!(store.get_or_create_random("salt", 32).unwrap(), salt);
    store.set("salt", b"").unwrap();
    assert_ne!(
        store.get_or_create_random("salt", 32).unwrap(),
        Vec::<u8>::new()
    );
}

#[tokio::test]
async fn refs_are_stable_across_restarts_on_the_same_store() {
    let directory = temp_dir();
    let open = || -> (SecretRequests, Arc<FakeLedgerHandle>) {
        let store = Arc::new(FileSecretStore::open(directory.path().join("secrets")).unwrap());
        let ledger = Arc::new(FakeLedgerHandle::new());
        let service = SecretRequests::new(store, ledger.clone(), None, Arc::new(|| START)).unwrap();
        (service, ledger)
    };
    let (first, _) = open();
    first
        .answer(SecretRequestAnswerInput {
            thread_id: thread(),
            request_id: request_id(),
            answer: save("ghp_secret"),
        })
        .await
        .unwrap();
    let secret_ref = first.saved_ref(&thread(), &request_id()).unwrap();
    drop(first);
    let (second, _) = open();
    assert_eq!(
        second.saved_ref(&thread(), &request_id()),
        Some(secret_ref.clone())
    );
    assert_eq!(
        second.consume(&secret_ref, SCOPE).unwrap().expose(),
        "ghp_secret"
    );
}

/// A [FakeLedger] with default options, for tests that build the service themselves.
struct FakeLedgerHandle(FakeLedger);

impl FakeLedgerHandle {
    fn new() -> Self {
        Self(FakeLedger {
            request: Mutex::new(SecretRequest {
                request_id: request_id(),
                kind: SecretRequestKind::Secret,
                label: "Token".into(),
                reason: "Used as TOKEN.".into(),
                placeholder: None,
                delivery: None,
                status: SecretRequestStatus::Pending,
                site_origin: None,
                requested_by: thread(),
                device: None,
            }),
            asker_active: true,
            recorded: Mutex::new(Vec::new()),
            failed_records: AtomicUsize::new(0),
            closed_first: false,
        })
    }
}

#[async_trait]
impl SecretRequestLedger for FakeLedgerHandle {
    async fn load(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Result<Option<LedgerRequest>, LedgerError> {
        self.0.load(thread_id, request_id).await
    }
    async fn scope(&self, thread_id: &ThreadId) -> Result<String, LedgerError> {
        self.0.scope(thread_id).await
    }
    async fn record(
        &self,
        thread_id: &ThreadId,
        record: &SecretRequest,
    ) -> Result<(), LedgerError> {
        self.0.record(thread_id, record).await
    }
}

// Review r1 regressions (1d5b0c6).

#[tokio::test]
async fn a_failed_file_rename_leaves_no_partial_copy_and_the_request_can_retry() {
    let directory = temp_dir();
    let h = Harness::new(Options {
        delivery: Some(SecretDelivery::File),
        directory: Some(directory.path().to_owned()),
        ..Options::default()
    });
    h.answer(save("cf_token")).await.unwrap();
    let name = h.request_key();
    // A non-empty directory where the file goes: the partial is fully written, then the rename
    // fails.
    let target = directory
        .path()
        .join("secret-files")
        .join(thread().as_str())
        .join(&name);
    std::fs::create_dir_all(target.join("block")).unwrap();
    assert_eq!(
        reason(h.service.save_to_file(&thread(), &request_id()).await),
        Reason::StoreFailed
    );
    let partial = directory
        .path()
        .join("secret-files")
        .join(thread().as_str())
        .join(format!("{name}.partial"));
    assert!(!partial.exists(), "the partial copy was removed");
    assert!(h.store.values().iter().any(|v| v.contains("cf_token")));
    std::fs::remove_dir_all(&target).unwrap();
    let file = h
        .service
        .save_to_file(&thread(), &request_id())
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(file).unwrap(), "cf_token");
}

#[tokio::test]
async fn a_failed_update_after_a_fill_removes_the_used_login() {
    // Set 0 confirms the answer, set 1 marks the login in flight; set 2 is the update after the
    // fill.
    let h = Harness::new(Options {
        fail_sets_from: Some(2),
        ..login_options()
    });
    h.answer(login("test-user", "test-password", Some(KEY)))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    let failed = h
        .service
        .use_login(target(&secret_ref, &me, ORIGIN), |_| {
            done(LoginDelivery::Complete)
        })
        .await;
    assert_eq!(use_reason(failed), Reason::StoreFailed);
    assert!(!h.store.values().iter().any(|v| v.contains("test-password")));
    assert!(h.saved_ref().is_none());
}

#[tokio::test]
async fn a_failed_restore_after_no_delivery_removes_the_login() {
    // Set 0 confirms the answer, set 1 marks the login in flight; set 2 restores it.
    let h = Harness::new(Options {
        fail_sets_from: Some(2),
        ..login_options()
    });
    h.answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    let failed = h
        .service
        .use_login(target(&secret_ref, &me, ORIGIN), |_| {
            done(LoginDelivery::None)
        })
        .await;
    assert_eq!(use_reason(failed), Reason::StoreFailed);
    // Never left stuck in flight: gone, so a new request is asked for.
    assert!(h.saved_ref().is_none());
}

#[test]
fn concurrent_repairs_of_an_empty_salt_agree_on_the_value_on_disk() {
    for _ in 0..20 {
        let directory = temp_dir();
        let store = Arc::new(FileSecretStore::open(directory.path().join("secrets")).unwrap());
        store.set("salt", b"").unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let (store, barrier) = (store.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    store.get_or_create_random("salt", 32).unwrap()
                })
            })
            .collect();
        let values: Vec<Vec<u8>> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let on_disk = store.get("salt").unwrap().unwrap();
        assert_eq!(on_disk.len(), 32);
        assert!(
            values.iter().all(|v| *v == on_disk),
            "every caller holds the salt on disk"
        );
    }
}

#[test]
fn a_read_beside_a_removal_finds_the_value_or_nothing() {
    let directory = temp_dir();
    let store = FileSecretStore::open(directory.path().join("secrets")).unwrap();
    let done = std::sync::atomic::AtomicBool::new(false);
    let refused = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while !done.load(Ordering::SeqCst) {
                    match store.get("item") {
                        Ok(None) => {}
                        Ok(Some(value)) => assert_eq!(value, b"value"),
                        Err(error) => refused.lock().unwrap().push(format!("{error:?}")),
                    }
                }
            });
        }
        let changes: Result<(), _> = (0..500).try_for_each(|_| {
            store.create("item", b"value")?;
            store.remove("item")
        });
        done.store(true, Ordering::SeqCst);
        changes.unwrap();
    });
    let refused = refused.into_inner().unwrap();
    assert!(
        refused.is_empty(),
        "{} reads failed, first: {}",
        refused.len(),
        refused[0]
    );
}

/// The Windows reader tries a denied read again; a denial that stays is still an error.
#[cfg(windows)]
#[test]
fn a_read_that_stays_denied_is_an_error() {
    let directory = temp_dir();
    let store = FileSecretStore::open(directory.path().join("secrets")).unwrap();
    // Windows denies opening a folder as a file.
    std::fs::create_dir(directory.path().join("secrets").join("item.bin")).unwrap();
    assert!(matches!(
        store.get("item"),
        Err(StoreError::Read(e)) if e.kind() == std::io::ErrorKind::PermissionDenied
    ));
}

// Final review regressions (7d1dc6e).

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_services_on_one_store_hand_a_ref_out_once() {
    for _ in 0..30 {
        let directory = temp_dir();
        let open = || {
            let store = Arc::new(FileSecretStore::open(directory.path().join("secrets")).unwrap());
            Arc::new(
                SecretRequests::new(
                    store,
                    Arc::new(FakeLedgerHandle::new()),
                    None,
                    Arc::new(|| START),
                )
                .unwrap(),
            )
        };
        let (first, second) = (open(), open());
        first
            .answer(SecretRequestAnswerInput {
                thread_id: thread(),
                request_id: request_id(),
                answer: save("ghp_secret"),
            })
            .await
            .unwrap();
        let secret_ref = first.saved_ref(&thread(), &request_id()).unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let uses: Vec<_> = [first, second]
            .into_iter()
            .map(|service| {
                let (secret_ref, barrier) = (secret_ref.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    service.consume(&secret_ref, SCOPE).is_ok()
                })
            })
            .collect();
        let handed_out = uses
            .into_iter()
            .map(|t| t.join().unwrap())
            .filter(|ok| *ok)
            .count();
        assert_eq!(handed_out, 1);
    }
}

#[tokio::test]
async fn a_value_already_taken_by_another_caller_is_unavailable_not_handed_out() {
    let h = Harness::new(Options::default());
    h.answer(save("ghp_secret")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    // Another service on the same store took it between this one's read and removal: simulated by
    // removing the file under the reader's feet through the store.
    let name = format!(
        "secret-request-{}",
        secret_ref.as_str().strip_prefix("secret-ref:").unwrap()
    );
    assert!(h.store.remove_present(&name).unwrap());
    assert!(!h.store.remove_present(&name).unwrap());
    assert_eq!(
        reason(h.service.consume(&secret_ref, SCOPE)),
        Reason::RefUnavailable
    );
}

#[tokio::test]
async fn a_reservation_published_with_an_error_is_removed_not_left_in_flight() {
    // Set 0 confirms the answer; set 1 marks the login in flight: the value is written, then the
    // store reports an error.
    let h = Harness::new(Options {
        published_sets_fail_from: Some(1),
        ..login_options()
    });
    h.answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    let mut filled = false;
    let failed = h
        .service
        .use_login(target(&secret_ref, &me, ORIGIN), |_| {
            filled = true;
            done(LoginDelivery::Complete)
        })
        .await;
    assert_eq!(use_reason(failed), Reason::StoreFailed);
    assert!(!filled, "nothing is filled from an uncertain reservation");
    assert!(h.saved_ref().is_none());
    assert!(!h.store.values().iter().any(|v| v.contains("test-password")));
}

#[tokio::test]
async fn a_fill_error_carrying_the_value_is_redacted_in_debug() {
    let h = Harness::new(login_options());
    h.answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    let failed = h
        .service
        .use_login(target(&secret_ref, &me, ORIGIN), |item| async move {
            Err::<LoginDelivery, _>(item.password.clone())
        })
        .await
        .unwrap_err();
    let text = format!("{failed:?} {failed:#?}");
    assert!(!text.contains("test-password"), "{text}");
    assert!(matches!(failed, UseError::Fill(ref p) if p == "test-password"));
}

// Final review 2 regressions (cd17202).

fn ledger_for(kind: SecretRequestKind, site_origin: Option<&str>) -> Arc<FakeLedger> {
    Arc::new(FakeLedger {
        request: Mutex::new(SecretRequest {
            request_id: request_id(),
            kind,
            label: "Sign in".into(),
            reason: "Needed to sign in.".into(),
            placeholder: None,
            delivery: None,
            status: SecretRequestStatus::Pending,
            site_origin: site_origin.map(Into::into),
            requested_by: thread(),
            device: None,
        }),
        asker_active: true,
        recorded: Mutex::new(Vec::new()),
        failed_records: AtomicUsize::new(0),
        closed_first: false,
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_services_on_one_store_without_a_directory_hand_a_ref_out_once() {
    for _ in 0..30 {
        let store = Arc::new(MemoryStore::default());
        let ledger = ledger_for(SecretRequestKind::Secret, None);
        let open = || {
            Arc::new(
                SecretRequests::new(store.clone(), ledger.clone(), None, Arc::new(|| START))
                    .unwrap(),
            )
        };
        let (first, second) = (open(), open());
        first
            .answer(SecretRequestAnswerInput {
                thread_id: thread(),
                request_id: request_id(),
                answer: save("ghp_secret"),
            })
            .await
            .unwrap();
        let secret_ref = first.saved_ref(&thread(), &request_id()).unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let uses: Vec<_> = [first, second]
            .into_iter()
            .map(|service| {
                let (secret_ref, barrier) = (secret_ref.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    service.consume(&secret_ref, SCOPE).is_ok()
                })
            })
            .collect();
        let handed_out = uses
            .into_iter()
            .map(|t| t.join().unwrap())
            .filter(|ok| *ok)
            .count();
        assert_eq!(handed_out, 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_services_on_one_store_without_a_directory_reserve_a_login_once() {
    for _ in 0..30 {
        let store = Arc::new(MemoryStore::default());
        let ledger = ledger_for(SecretRequestKind::Login, Some(ORIGIN));
        let open = || {
            Arc::new(
                SecretRequests::new(store.clone(), ledger.clone(), None, Arc::new(|| START))
                    .unwrap(),
            )
        };
        let (first, second) = (open(), open());
        first
            .answer(SecretRequestAnswerInput {
                thread_id: thread(),
                request_id: request_id(),
                answer: login("test-user", "test-password", None),
            })
            .await
            .unwrap();
        let secret_ref = first.saved_ref(&thread(), &request_id()).unwrap();
        let fills = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let tasks: Vec<_> = [first, second]
            .into_iter()
            .map(|service| {
                let (secret_ref, fills, barrier) =
                    (secret_ref.clone(), fills.clone(), barrier.clone());
                tokio::spawn(async move {
                    barrier.wait().await;
                    let me = thread();
                    let _ = service
                        .use_login(target(&secret_ref, &me, ORIGIN), |_| async {
                            fills.fetch_add(1, Ordering::SeqCst);
                            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                            Ok::<_, ()>(LoginDelivery::Complete)
                        })
                        .await;
                })
            })
            .collect();
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(fills.load(Ordering::SeqCst), 1, "the login was filled once");
    }
}

#[tokio::test]
async fn the_sweep_removes_temporary_copies_an_interrupted_write_left() {
    let directory = temp_dir();
    let root = directory.path().join("secrets");
    let store = Arc::new(FileSecretStore::open(&root).unwrap());
    // What a crash between the temp write and its link or rename (or a failed unlink) leaves.
    let temp = root.join(format!(
        "secret-request-{}.bin.{}.tmp",
        "a".repeat(32),
        uuid::Uuid::new_v4()
    ));
    std::fs::write(&temp, b"CANARY-left-in-temp").unwrap();
    let files = root.join("files");
    std::fs::create_dir_all(&files).unwrap();
    let partial = files.join(format!("{}.partial", "b".repeat(32)));
    std::fs::write(&partial, b"CANARY-left-in-partial").unwrap();
    let mtime = std::fs::metadata(&temp)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let clock = Arc::new(AtomicI64::new(mtime + 30_000));
    let now = clock.clone();
    let service = SecretRequests::new(
        store,
        Arc::new(FakeLedgerHandle::new()),
        None,
        Arc::new(move || now.load(Ordering::SeqCst)),
    )
    .unwrap();
    // A write still in progress (half a minute old) is left alone.
    assert!(temp.exists() && partial.exists());
    clock.store(mtime + 61_000, Ordering::SeqCst);
    let (values, file_entries) = service.sweep();
    assert_eq!((values, file_entries), (1, 1));
    assert!(!temp.exists() && !partial.exists());
}

// Final review 3 regressions (1379c77).

#[tokio::test]
async fn a_sweep_during_a_held_fill_never_restores_the_used_value() {
    let h = Arc::new(Harness::new(login_options()));
    h.answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let fill = {
        let (h, secret_ref) = (h.clone(), secret_ref.clone());
        tokio::spawn(async move {
            let me = thread();
            h.service
                .use_login(target(&secret_ref, &me, ORIGIN), |_| async move {
                    entered_tx.send(()).unwrap();
                    release_rx.await.unwrap();
                    // No delivery: settlement would write the envelope read before the fill back.
                    Ok::<_, ()>(LoginDelivery::None)
                })
                .await
        })
    };
    entered_rx.await.unwrap();
    h.advance(SECRET_REF_TTL_MS + 1);
    assert_eq!(
        h.service.sweep().0,
        1,
        "the expired in-flight ref was swept"
    );
    release_tx.send(()).unwrap();
    assert_eq!(fill.await.unwrap().unwrap(), LoginDelivery::None);
    assert!(h.saved_ref().is_none(), "not brought back");
    assert!(!h.store.values().iter().any(|v| v.contains("test-password")));
}

#[test]
fn services_share_one_process_wide_provider_gate() {
    let open = || {
        SecretRequests::new(
            Arc::new(MemoryStore::default()),
            Arc::new(FakeLedgerHandle::new()),
            None,
            Arc::new(|| START),
        )
        .unwrap()
    };
    let (first, second) = (open(), open());
    assert!(Arc::ptr_eq(first.admission_gate(), second.admission_gate()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_services_together_start_at_most_eight_provider_reads() {
    let started = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let reader: Arc<dyn ReferenceReader> = {
        let (started, release) = (started.clone(), release.clone());
        Arc::new(FnReader(Box::new(move |_| {
            started.fetch_add(1, Ordering::SeqCst);
            let release = release.clone();
            Box::pin(async move {
                release.acquire().await.unwrap().forget();
                Ok(SecretValue::new("fixture-value"))
            })
        })))
    };
    let gate = Arc::new(ReadAdmission::new());
    let open = || {
        Arc::new(
            SecretRequests::with_admission(
                Arc::new(MemoryStore::default()),
                Arc::new(FakeLedgerHandle::new()),
                Some(reader.clone()),
                Arc::new(|| START),
                gate.clone(),
            )
            .unwrap(),
        )
    };
    let services = [open(), open()];
    let tasks: Vec<_> = (0..10)
        .map(|n| {
            let service = services[n % 2].clone();
            tokio::spawn(async move {
                service
                    .answer(SecretRequestAnswerInput {
                        thread_id: thread(),
                        request_id: request_id(),
                        answer: reference(),
                    })
                    .await
            })
        })
        .collect();
    while started.load(Ordering::SeqCst) < 8 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(
        started.load(Ordering::SeqCst),
        8,
        "eight at a time across both services"
    );
    release.add_permits(10);
    for task in tasks {
        let _ = task.await.unwrap();
    }
    assert_eq!(started.load(Ordering::SeqCst), 10);
}

// Final review 4 regressions (c14e81e).

#[tokio::test]
async fn a_read_failure_at_settlement_removes_the_used_value_and_reports_it() {
    let h = Harness::new(login_options());
    h.answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    let store = h.store.clone();
    let failed = h
        .service
        .use_login(target(&secret_ref, &me, ORIGIN), |_| async move {
            // The store becomes unreadable after the fill used the value.
            store.gets_fail.store(true, Ordering::SeqCst);
            Ok::<_, ()>(LoginDelivery::Complete)
        })
        .await;
    h.store.gets_fail.store(false, Ordering::SeqCst);
    assert_eq!(use_reason(failed), Reason::ReadFailed);
    assert!(h.saved_ref().is_none());
    assert!(!h.store.values().iter().any(|v| v.contains("test-password")));
}

#[tokio::test]
async fn consuming_a_value_also_removes_a_temporary_link_a_crash_left() {
    let directory = temp_dir();
    let root = directory.path().join("secrets");
    let store = Arc::new(FileSecretStore::open(&root).unwrap());
    let service = SecretRequests::new(
        store,
        Arc::new(FakeLedgerHandle::new()),
        None,
        Arc::new(|| START),
    )
    .unwrap();
    service
        .answer(SecretRequestAnswerInput {
            thread_id: thread(),
            request_id: request_id(),
            answer: save("CANARY-temp-link-value"),
        })
        .await
        .unwrap();
    let secret_ref = service.saved_ref(&thread(), &request_id()).unwrap();
    let hex = secret_ref.as_str().strip_prefix("secret-ref:").unwrap();
    let published = root.join(format!("secret-request-{hex}.bin"));
    // What create leaves when it crashes (or fails to unlink) after linking: a second name for
    // the same value, fresh enough to survive the startup sweep.
    let leftover = root.join(format!(
        "secret-request-{hex}.bin.{}.tmp",
        uuid::Uuid::new_v4()
    ));
    std::fs::hard_link(&published, &leftover).unwrap();
    assert_eq!(
        service.consume(&secret_ref, SCOPE).unwrap().expose(),
        "CANARY-temp-link-value"
    );
    assert!(!leftover.exists() && !published.exists());
    for entry in std::fs::read_dir(&root).unwrap().flatten() {
        if entry.path().is_file() {
            let bytes = std::fs::read(entry.path()).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains("CANARY-temp-link-value"));
        }
    }
}

// Final review 5 regressions (17e3c98).

/// A ledger that holds the first two loads until both arrived (or 300 ms passed), so two answers
/// read the request as pending together unless something serializes them; its first record can
/// be made to fail after a pause.
struct GatedLedger {
    inner: FakeLedgerHandle,
    loads: AtomicUsize,
    gate: tokio::sync::Barrier,
    fail_first_record: AtomicBool,
    /// Records wait forever (until the answer is dropped).
    hold_records: AtomicBool,
    /// Records commit, then wait for release_after_record before returning.
    hold_after_record: AtomicBool,
    release_after_record: tokio::sync::Notify,
    /// A successful record also stops the asker / removes the request.
    stop_asker_on_record: AtomicBool,
    vanish_on_record: AtomicBool,
    asker_stopped: AtomicBool,
    vanished: AtomicBool,
}

impl GatedLedger {
    fn new(kind: SecretRequestKind) -> Self {
        let inner = FakeLedgerHandle::new();
        inner.0.request.lock().unwrap().kind = kind;
        Self {
            inner,
            loads: AtomicUsize::new(0),
            gate: tokio::sync::Barrier::new(2),
            fail_first_record: AtomicBool::new(false),
            hold_records: AtomicBool::new(false),
            hold_after_record: AtomicBool::new(false),
            release_after_record: tokio::sync::Notify::new(),
            stop_asker_on_record: AtomicBool::new(false),
            vanish_on_record: AtomicBool::new(false),
            asker_stopped: AtomicBool::new(false),
            vanished: AtomicBool::new(false),
        }
    }

    /// Without the two-load gate.
    fn ungated(kind: SecretRequestKind) -> Self {
        let ledger = Self::new(kind);
        ledger.loads.store(2, Ordering::SeqCst);
        ledger
    }

    fn status(&self) -> SecretRequestStatus {
        self.inner.0.request.lock().unwrap().status.clone()
    }
}

#[async_trait]
impl SecretRequestLedger for GatedLedger {
    async fn load(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Result<Option<LedgerRequest>, LedgerError> {
        // Read first, then wait: both answers hold a pending snapshot before either moves on.
        let loaded = self.inner.load(thread_id, request_id).await;
        if self.loads.fetch_add(1, Ordering::SeqCst) < 2 {
            let _ =
                tokio::time::timeout(std::time::Duration::from_millis(300), self.gate.wait()).await;
        }
        if self.vanished.load(Ordering::SeqCst) {
            return Ok(None);
        }
        loaded.map(|entry| {
            entry.map(|mut entry| {
                entry.asker_active &= !self.asker_stopped.load(Ordering::SeqCst);
                entry
            })
        })
    }
    async fn scope(&self, thread_id: &ThreadId) -> Result<String, LedgerError> {
        self.inner.scope(thread_id).await
    }
    async fn record(
        &self,
        thread_id: &ThreadId,
        record: &SecretRequest,
    ) -> Result<(), LedgerError> {
        if self.fail_first_record.swap(false, Ordering::SeqCst) {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            return Err(LedgerError("orchestrator unavailable".into()));
        }
        if self.hold_records.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        self.inner.record(thread_id, record).await?;
        if self.stop_asker_on_record.load(Ordering::SeqCst) {
            self.asker_stopped.store(true, Ordering::SeqCst);
        }
        if self.vanish_on_record.load(Ordering::SeqCst) {
            self.vanished.store(true, Ordering::SeqCst);
        }
        if self.hold_after_record.load(Ordering::SeqCst) {
            self.release_after_record.notified().await;
        }
        Ok(())
    }
}

fn answer_input(answer: SecretRequestAnswer) -> SecretRequestAnswerInput {
    SecretRequestAnswerInput {
        thread_id: thread(),
        request_id: request_id(),
        answer,
    }
}

#[tokio::test]
async fn a_late_answer_cannot_bring_back_a_ref_that_was_already_used() {
    let ledger = Arc::new(GatedLedger::new(SecretRequestKind::Secret));
    let release = Arc::new(tokio::sync::Notify::new());
    let held = release.clone();
    let reader: Arc<dyn ReferenceReader> = Arc::new(FnReader(Box::new(move |_| {
        let held = held.clone();
        Box::pin(async move {
            held.notified().await;
            Ok(SecretValue::new("CANARY-late-reference"))
        })
    })));
    let service = Arc::new(
        SecretRequests::with_admission(
            Arc::new(MemoryStore::default()),
            ledger.clone(),
            Some(reader),
            Arc::new(|| START),
            Arc::new(ReadAdmission::new()),
        )
        .unwrap(),
    );
    let first = tokio::spawn({
        let service = service.clone();
        async move { service.answer(answer_input(save("first-value"))).await }
    });
    while ledger.loads.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    // Reads the request as pending with the first answer, then pauses in its provider read.
    let late = tokio::spawn({
        let service = service.clone();
        async move { service.answer(answer_input(reference())).await }
    });
    first.await.unwrap().unwrap();
    let secret_ref = service.saved_ref(&thread(), &request_id()).unwrap();
    assert_eq!(
        service.consume(&secret_ref, SCOPE).unwrap().expose(),
        "first-value"
    );
    release.notify_one();
    assert_eq!(reason(late.await.unwrap()), Reason::AlreadyAnswered);
    assert!(service.saved_ref(&thread(), &request_id()).is_none());
    assert_eq!(
        reason(service.consume(&secret_ref, SCOPE)),
        Reason::RefUnavailable
    );
}

#[tokio::test]
async fn a_failed_recording_never_deletes_the_value_a_concurrent_answer_saved() {
    let ledger = Arc::new(GatedLedger::new(SecretRequestKind::Secret));
    ledger.fail_first_record.store(true, Ordering::SeqCst);
    let service = Arc::new(
        SecretRequests::new(
            Arc::new(MemoryStore::default()),
            ledger.clone(),
            None,
            Arc::new(|| START),
        )
        .unwrap(),
    );
    let answers: Vec<_> = ["CANARY-a", "CANARY-b"]
        .into_iter()
        .map(|value| {
            let service = service.clone();
            tokio::spawn(async move { service.answer(answer_input(save(value))).await })
        })
        .collect();
    let mut results = Vec::new();
    for answer in answers {
        results.push(answer.await.unwrap());
    }
    assert_eq!(
        results.iter().filter(|r| r.is_ok()).count(),
        1,
        "{results:?}"
    );
    assert!(
        results
            .iter()
            .any(|r| matches!(r, Err(e) if e.reason == Reason::RecordFailed))
    );
    assert_eq!(ledger.status(), SecretRequestStatus::Saved);
    let secret_ref = service
        .saved_ref(&thread(), &request_id())
        .expect("the saved request still has its value");
    assert!(
        service
            .consume(&secret_ref, SCOPE)
            .unwrap()
            .expose()
            .starts_with("CANARY-")
    );
}

#[tokio::test]
async fn replacing_a_used_login_password_also_removes_a_temporary_link_holding_it() {
    let directory = temp_dir();
    let root = directory.path().join("secrets");
    let store = Arc::new(FileSecretStore::open(&root).unwrap());
    let ledger = FakeLedgerHandle::new();
    {
        let mut request = ledger.0.request.lock().unwrap();
        request.kind = SecretRequestKind::Login;
        request.site_origin = Some(ORIGIN.into());
    }
    let service = SecretRequests::new(store, Arc::new(ledger), None, Arc::new(|| START)).unwrap();
    service
        .answer(answer_input(login(
            "user",
            "CANARY-used-password",
            Some(KEY),
        )))
        .await
        .unwrap();
    let secret_ref = service.saved_ref(&thread(), &request_id()).unwrap();
    let hex = secret_ref.as_str().strip_prefix("secret-ref:").unwrap();
    let published = root.join(format!("secret-request-{hex}.bin"));
    // What create leaves when its unlink fails: a second name for the same envelope.
    let leftover = root.join(format!(
        "secret-request-{hex}.bin.{}.tmp",
        uuid::Uuid::new_v4()
    ));
    std::fs::hard_link(&published, &leftover).unwrap();
    let me = thread();
    service
        .use_login(target(&secret_ref, &me, ORIGIN), |_| {
            done(LoginDelivery::Complete)
        })
        .await
        .unwrap();
    // The ref stays for the one-time code, without the password, and no copy keeps it.
    assert!(published.exists());
    assert!(!leftover.exists());
    for entry in std::fs::read_dir(&root).unwrap().flatten() {
        if entry.path().is_file() {
            let bytes = std::fs::read(entry.path()).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains("CANARY-used-password"));
        }
    }
}

// Final review 6 regressions (03ec380).

fn gated_service_on(ledger: Arc<GatedLedger>, store: Arc<MemoryStore>) -> Arc<SecretRequests> {
    Arc::new(SecretRequests::new(store, ledger, None, Arc::new(|| START)).unwrap())
}

/// Whether the store holds a secret-request value (the salt does not count).
fn store_has_value(store: &MemoryStore) -> bool {
    store.values.lock().unwrap().keys().any(|name| {
        name.strip_prefix("secret-request-")
            .is_some_and(|hex| hex.len() == 32)
    })
}

/// Waits (bounded) until `done` holds.
async fn until(done: impl Fn() -> bool) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !done() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the awaited state was reached within 5 s");
}

#[tokio::test]
async fn an_answer_dropped_while_recording_leaves_no_value_and_a_retry_saves_its_own() {
    let ledger = Arc::new(GatedLedger::ungated(SecretRequestKind::Secret));
    ledger.hold_records.store(true, Ordering::SeqCst);
    let store = Arc::new(MemoryStore::default());
    let service = gated_service_on(ledger.clone(), store.clone());
    let abandoned = tokio::spawn({
        let service = service.clone();
        async move { service.answer(answer_input(save("CANARY-abandoned"))).await }
    });
    until(|| store_has_value(&store)).await;
    abandoned.abort();
    assert!(abandoned.await.unwrap_err().is_cancelled());
    assert!(
        service.saved_ref(&thread(), &request_id()).is_none(),
        "the unrecorded value went with the dropped answer"
    );
    ledger.hold_records.store(false, Ordering::SeqCst);
    service
        .answer(answer_input(save("retry-value")))
        .await
        .unwrap();
    let secret_ref = service.saved_ref(&thread(), &request_id()).unwrap();
    assert_eq!(
        service.consume(&secret_ref, SCOPE).unwrap().expose(),
        "retry-value"
    );
}

#[tokio::test]
async fn a_decline_after_a_dropped_answer_leaves_nothing_to_use() {
    let ledger = Arc::new(GatedLedger::ungated(SecretRequestKind::Secret));
    ledger.hold_records.store(true, Ordering::SeqCst);
    let store = Arc::new(MemoryStore::default());
    let service = gated_service_on(ledger.clone(), store.clone());
    let abandoned = tokio::spawn({
        let service = service.clone();
        async move { service.answer(answer_input(save("CANARY-abandoned"))).await }
    });
    until(|| store_has_value(&store)).await;
    abandoned.abort();
    let _ = abandoned.await;
    ledger.hold_records.store(false, Ordering::SeqCst);
    service
        .answer(answer_input(SecretRequestAnswer::Decline))
        .await
        .unwrap();
    assert_eq!(ledger.status(), SecretRequestStatus::Declined);
    assert!(service.saved_ref(&thread(), &request_id()).is_none());
}

#[tokio::test]
async fn an_asker_that_stops_while_the_answer_is_recorded_gets_no_value() {
    let ledger = Arc::new(GatedLedger::ungated(SecretRequestKind::Secret));
    ledger.stop_asker_on_record.store(true, Ordering::SeqCst);
    let service = gated_service_on(ledger.clone(), Arc::new(MemoryStore::default()));
    assert_eq!(
        reason(service.answer(answer_input(save("CANARY-stopped"))).await),
        Reason::AgentStopped
    );
    assert!(service.saved_ref(&thread(), &request_id()).is_none());
}

#[tokio::test]
async fn a_request_gone_after_recording_counts_as_not_recorded() {
    let ledger = Arc::new(GatedLedger::ungated(SecretRequestKind::Secret));
    ledger.vanish_on_record.store(true, Ordering::SeqCst);
    let service = gated_service_on(ledger.clone(), Arc::new(MemoryStore::default()));
    assert_eq!(
        reason(service.answer(answer_input(save("CANARY-gone"))).await),
        Reason::RecordFailed
    );
    assert!(service.saved_ref(&thread(), &request_id()).is_none());
}

// Final review 7 regressions (7385f0b).

#[tokio::test]
async fn an_answer_being_recorded_has_no_ref_and_cannot_be_used_or_filed() {
    let ledger = Arc::new(GatedLedger::ungated(SecretRequestKind::Secret));
    ledger.hold_after_record.store(true, Ordering::SeqCst);
    let store = Arc::new(MemoryStore::default());
    let service = gated_service_on(ledger.clone(), store.clone());
    let answering = tokio::spawn({
        let service = service.clone();
        async move {
            service
                .answer(answer_input(save("CANARY-in-recording")))
                .await
        }
    });
    // Recorded saved, not yet read back and confirmed.
    until(|| ledger.status() == SecretRequestStatus::Saved).await;
    assert!(store_has_value(&store));
    assert!(service.saved_ref(&thread(), &request_id()).is_none());
    let name = store
        .names()
        .unwrap()
        .into_iter()
        .find(|name| name != "secret-request-salt" && name.starts_with("secret-request-"));
    let id = name.unwrap().replace("secret-request-", "");
    let secret_ref = SecretRef::new(format!("secret-ref:{id}"));
    assert_eq!(
        reason(service.consume(&secret_ref, SCOPE)),
        Reason::RefUnavailable
    );
    answering.abort();
    let _ = answering.await;
    assert!(
        !store_has_value(&store),
        "the unconfirmed value went with the answer"
    );
}

/// A store whose removals fail, so a dropped answer's value stays behind as a real leftover.
fn sticky_store() -> Arc<MemoryStore> {
    Arc::new(MemoryStore {
        remove_fails: true,
        ..MemoryStore::default()
    })
}

async fn leave_a_leftover(
    service: &Arc<SecretRequests>,
    ledger: &GatedLedger,
    store: &MemoryStore,
) {
    ledger.hold_records.store(true, Ordering::SeqCst);
    let abandoned = tokio::spawn({
        let service = service.clone();
        async move { service.answer(answer_input(save("CANARY-leftover"))).await }
    });
    until(|| store_has_value(store)).await;
    abandoned.abort();
    let _ = abandoned.await;
    ledger.hold_records.store(false, Ordering::SeqCst);
    assert!(
        store_has_value(store),
        "the removal failed, so the value is still there"
    );
}

#[tokio::test]
async fn a_retry_replaces_a_leftover_value_with_its_own() {
    let ledger = Arc::new(GatedLedger::ungated(SecretRequestKind::Secret));
    let store = sticky_store();
    let service = gated_service_on(ledger.clone(), store.clone());
    leave_a_leftover(&service, &ledger, &store).await;
    service
        .answer(answer_input(save("retry-value")))
        .await
        .unwrap();
    let values = store.values();
    assert!(values.iter().any(|v| v.contains("retry-value")));
    assert!(!values.iter().any(|v| v.contains("CANARY-leftover")));
    assert!(service.saved_ref(&thread(), &request_id()).is_some());
}

#[tokio::test]
async fn a_decline_that_cannot_remove_a_leftover_is_not_recorded() {
    let ledger = Arc::new(GatedLedger::ungated(SecretRequestKind::Secret));
    let store = sticky_store();
    let service = gated_service_on(ledger.clone(), store.clone());
    leave_a_leftover(&service, &ledger, &store).await;
    assert_eq!(
        reason(
            service
                .answer(answer_input(SecretRequestAnswer::Decline))
                .await
        ),
        Reason::StoreFailed
    );
    assert_eq!(ledger.status(), SecretRequestStatus::Pending);
    assert!(service.saved_ref(&thread(), &request_id()).is_none());
}

// Stage 1 fix-forward (P2s from final reviews 6 and 8, and v1 cases not ported before).

#[tokio::test]
async fn an_answer_being_recorded_becomes_usable_and_can_be_filed_once_confirmed() {
    let ledger = Arc::new(GatedLedger::ungated(SecretRequestKind::Secret));
    ledger.inner.0.request.lock().unwrap().delivery = Some(SecretDelivery::File);
    ledger.hold_after_record.store(true, Ordering::SeqCst);
    let directory = temp_dir();
    let store = Arc::new(MemoryStore {
        directory: Some(directory.path().to_owned()),
        ..MemoryStore::default()
    });
    let service = gated_service_on(ledger.clone(), store.clone());
    let answering = tokio::spawn({
        let service = service.clone();
        async move { service.answer(answer_input(save("file-value-1"))).await }
    });
    until(|| ledger.status() == SecretRequestStatus::Saved).await;
    assert_eq!(
        reason(service.save_to_file(&thread(), &request_id()).await),
        Reason::RefUnavailable,
        "not filed before it is confirmed"
    );
    ledger.release_after_record.notify_one();
    answering.await.unwrap().unwrap();
    assert!(service.saved_ref(&thread(), &request_id()).is_some());
    let file = service
        .save_to_file(&thread(), &request_id())
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(file).unwrap(), "file-value-1");
}

#[tokio::test]
async fn a_decline_never_removes_a_confirmed_value() {
    let ledger = Arc::new(GatedLedger::ungated(SecretRequestKind::Secret));
    let service = gated_service_on(ledger.clone(), Arc::new(MemoryStore::default()));
    service
        .answer(answer_input(save("confirmed")))
        .await
        .unwrap();
    // An inconsistent ledger view that shows the request open again.
    ledger.inner.0.request.lock().unwrap().status = SecretRequestStatus::Pending;
    assert_eq!(
        reason(
            service
                .answer(answer_input(SecretRequestAnswer::Decline))
                .await
        ),
        Reason::AlreadyAnswered
    );
    assert!(service.saved_ref(&thread(), &request_id()).is_some());
}

#[tokio::test]
async fn a_sweep_keeps_a_value_it_cannot_read() {
    let h = Harness::new(Options::default());
    h.answer(save("kept-value")).await.unwrap();
    h.store.gets_fail.store(true, Ordering::SeqCst);
    let _ = h.service.sweep();
    h.store.gets_fail.store(false, Ordering::SeqCst);
    assert!(h.saved_ref().is_some(), "a failed read is not an expiry");
}

#[tokio::test]
async fn a_sweep_removes_a_reservation_an_ended_process_left_but_never_a_live_one() {
    let h = Arc::new(Harness::new(login_options()));
    h.answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let in_flight = |h: &Harness| {
        h.store
            .values()
            .iter()
            .any(|v| v.contains("\"loginInFlight\":true"))
    };
    // A live fill: the sweep leaves its reservation alone.
    let release = Arc::new(tokio::sync::Notify::new());
    let fill = tokio::spawn({
        let (h, secret_ref, release) = (h.clone(), secret_ref.clone(), release.clone());
        async move {
            let me = thread();
            h.service
                .use_login(target(&secret_ref, &me, ORIGIN), |_| async move {
                    release.notified().await;
                    Ok::<_, ()>(LoginDelivery::None)
                })
                .await
                .is_ok()
        }
    });
    until(|| in_flight(&h)).await;
    let _ = h.service.sweep();
    assert!(in_flight(&h), "a live reservation survives the sweep");
    release.notify_one();
    assert!(fill.await.unwrap());
    assert!(h.saved_ref().is_some(), "no delivery: the login stays");
    // What a process that ended mid-fill leaves: an in-flight envelope no fill holds.
    let name = format!(
        "secret-request-{}",
        secret_ref.as_str().strip_prefix("secret-ref:").unwrap()
    );
    let bytes = h.store.values.lock().unwrap().get(&name).cloned().unwrap();
    let mut envelope: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    envelope["loginInFlight"] = serde_json::Value::Bool(true);
    h.store
        .values
        .lock()
        .unwrap()
        .insert(name, serde_json::to_vec(&envelope).unwrap());
    let _ = h.service.sweep();
    assert!(h.saved_ref().is_none(), "the abandoned reservation went");
}

#[tokio::test]
async fn a_temporary_copy_that_cannot_be_removed_keeps_the_value_from_being_handed_out() {
    let directory = temp_dir();
    let root = directory.path().join("secrets");
    let store = Arc::new(FileSecretStore::open(&root).unwrap());
    let service = SecretRequests::new(
        store,
        Arc::new(FakeLedgerHandle::new()),
        None,
        Arc::new(|| START),
    )
    .unwrap();
    service
        .answer(answer_input(save("CANARY-stuck-copy")))
        .await
        .unwrap();
    let secret_ref = service.saved_ref(&thread(), &request_id()).unwrap();
    let hex = secret_ref.as_str().strip_prefix("secret-ref:").unwrap();
    // A temporary name the store cannot unlink (a directory stands in for a failing unlink).
    let stuck = root.join(format!(
        "secret-request-{hex}.bin.{}.tmp",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir(&stuck).unwrap();
    assert_eq!(
        reason(service.consume(&secret_ref, SCOPE)),
        Reason::ConsumeFailed
    );
    assert!(root.join(format!("secret-request-{hex}.bin")).exists());
    std::fs::remove_dir(&stuck).unwrap();
    assert_eq!(
        service.consume(&secret_ref, SCOPE).unwrap().expose(),
        "CANARY-stuck-copy"
    );
}

/// v1 SecretRequestsCard.test.ts:253 "a reserved card cannot be used concurrently".
#[tokio::test]
async fn a_reserved_card_cannot_be_used_concurrently() {
    let h = Arc::new(Harness::new(card_options()));
    h.answer(card_answer("003")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let first = tokio::spawn({
        let (h, secret_ref, entered, release) = (
            h.clone(),
            secret_ref.clone(),
            entered.clone(),
            release.clone(),
        );
        async move {
            let me = thread();
            h.service
                .use_card(target(&secret_ref, &me, ORIGIN), |_| async move {
                    entered.notify_one();
                    release.notified().await;
                    Ok::<_, ()>(LoginDelivery::Complete)
                })
                .await
                .ok()
        }
    });
    entered.notified().await;
    let me = thread();
    assert_eq!(
        use_reason(
            h.service
                .use_card(target(&secret_ref, &me, ORIGIN), |_| done(
                    LoginDelivery::Complete
                ))
                .await
        ),
        Reason::RefUnavailable
    );
    release.notify_one();
    assert_eq!(first.await.unwrap(), Some(LoginDelivery::Complete));
}

/// v1 SecretRequestsAuthenticator.test.ts:137 "reserves code while a fill is in flight and
/// releases it after no delivery".
#[tokio::test]
async fn reserves_code_while_a_fill_is_in_flight_and_releases_it_after_no_delivery() {
    let h = Arc::new(Harness::new(login_options()));
    h.answer(login("user", "password", Some(KEY)))
        .await
        .unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let first = tokio::spawn({
        let (h, secret_ref, entered, release) = (
            h.clone(),
            secret_ref.clone(),
            entered.clone(),
            release.clone(),
        );
        async move {
            let me = thread();
            h.service
                .use_one_time_code(target(&secret_ref, &me, ORIGIN), |_| async move {
                    entered.notify_one();
                    release.notified().await;
                    Ok::<_, ()>(LoginDelivery::None)
                })
                .await
                .ok()
        }
    });
    entered.notified().await;
    let me = thread();
    assert_eq!(
        use_reason(
            h.service
                .use_one_time_code(target(&secret_ref, &me, ORIGIN), |_| done(
                    LoginDelivery::Complete
                ))
                .await
        ),
        Reason::RefUnavailable
    );
    release.notify_one();
    assert_eq!(first.await.unwrap(), Some(LoginDelivery::None));
    assert_eq!(
        h.service
            .use_one_time_code(target(&secret_ref, &me, ORIGIN), |_| done(
                LoginDelivery::Complete
            ))
            .await
            .ok(),
        Some(LoginDelivery::Complete)
    );
}

/// Opens a stored value the way a scanner or indexer does on Windows: reading, without delete
/// sharing, so a rename over the name is refused while the handle is open.
#[cfg(windows)]
fn hold_without_delete_sharing(path: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(path)
        .unwrap()
}

/// v1 `ServerSecretStore.ts` lockedRenameRetry (:19-22): a second store on the same directory
/// replaces a value another handle briefly holds open without delete sharing.
#[cfg(windows)]
#[test]
fn set_waits_for_a_handle_without_delete_sharing_to_close() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("secrets");
    let first = FileSecretStore::open(&root).unwrap();
    let second = FileSecretStore::open(&root).unwrap();
    first.create("value", b"CANARY-old").unwrap();
    let holder = hold_without_delete_sharing(&root.join("value.bin"));
    let released = Arc::new(AtomicBool::new(false));
    let releaser = std::thread::spawn({
        let released = released.clone();
        move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            released.store(true, Ordering::SeqCst);
            drop(holder);
        }
    });
    second.set("value", b"CANARY-new").unwrap();
    assert!(released.load(Ordering::SeqCst));
    releaser.join().unwrap();
    assert_eq!(
        first.get("value").unwrap().as_deref(),
        Some(&b"CANARY-new"[..])
    );
    assert_eq!(first.names().unwrap(), ["value"]);
}

/// A handle that never closes still fails the write after about two seconds, with the old value
/// in place and no temporary copy left behind.
#[cfg(windows)]
#[test]
fn set_gives_up_on_a_handle_that_stays_open_and_keeps_the_old_value() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("secrets");
    let store = FileSecretStore::open(&root).unwrap();
    store.create("value", b"CANARY-old").unwrap();
    let holder = hold_without_delete_sharing(&root.join("value.bin"));
    let started = std::time::Instant::now();
    let error = store.set("value", b"CANARY-new").unwrap_err();
    assert!(started.elapsed() >= std::time::Duration::from_millis(1500));
    assert!(matches!(&error, StoreError::Persist(e) if e.raw_os_error() == Some(5)));
    drop(holder);
    assert_eq!(
        store.get("value").unwrap().as_deref(),
        Some(&b"CANARY-old"[..])
    );
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
}

/// R-FP-5: a store folder (and the values in it) written before owner-only ACLs, with an entry
/// letting Everyone read, is made this user's alone when the store opens.
#[cfg(windows)]
#[test]
fn opening_the_file_store_makes_existing_values_private_on_windows() {
    let directory = temp_dir();
    let root = directory.path().join("secrets");
    std::fs::create_dir(&root).unwrap();
    let value = root.join("old.bin");
    std::fs::write(&value, b"CANARY-old").unwrap();
    for path in [&root, &value] {
        let out = std::process::Command::new("icacls")
            .arg(path)
            .args(["/grant", "*S-1-1-0:R"])
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(!is_private(path).unwrap());
    }
    let store = FileSecretStore::open(&root).unwrap();
    assert!(is_private(&root).unwrap());
    assert!(is_private(&value).unwrap());
    assert_eq!(
        store.get("old").unwrap().as_deref(),
        Some(&b"CANARY-old"[..])
    );
}

/// R-FP-5: `set_mode` (still called by the phone store) sets the owner-only ACL on Windows for an
/// owner-only mode and refuses any other mode, where it used to do nothing.
#[cfg(windows)]
#[test]
fn set_mode_maps_owner_only_modes_to_the_acl_on_windows() {
    use super::store::set_mode;
    let directory = temp_dir();
    let dir = directory.path().join("phones");
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("phones.json");
    std::fs::write(&file, b"{}").unwrap();
    for path in [&dir, &file] {
        let out = std::process::Command::new("icacls")
            .arg(path)
            .args(["/grant", "*S-1-1-0:R"])
            .output()
            .unwrap();
        assert!(out.status.success());
    }
    set_mode(&dir, 0o700).unwrap();
    set_mode(&file, 0o600).unwrap();
    assert!(is_private(&dir).unwrap());
    assert!(is_private(&file).unwrap());
    assert!(set_mode(&file, 0o644).is_err());
}

#[tokio::test]
async fn a_device_fill_holds_a_plain_ref_and_refuses_site_and_login_refs_without_spending_them() {
    let h = Harness::new(Options::default());
    h.answer(save("test-password")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let me = thread();
    let (service, held, me_ref) = (&h.service, &secret_ref, &me);
    let delivered = h
        .service
        .use_device_secret(&secret_ref, &me, |value| async move {
            assert_eq!(value.expose(), "test-password");
            assert_eq!(
                use_reason(
                    service
                        .consume_for_device_if(held, me_ref, |v| Ok::<_, ()>(v.to_owned()))
                        .await
                ),
                Reason::RefUnavailable
            );
            Ok::<_, ()>(LoginDelivery::None)
        })
        .await
        .unwrap();
    assert_eq!(delivered, LoginDelivery::None);
    assert_eq!(
        h.service
            .use_device_secret(&secret_ref, &me, |_| done(LoginDelivery::Uncertain))
            .await
            .unwrap(),
        LoginDelivery::Uncertain
    );
    assert!(h.store.values().is_empty());

    let site = Harness::new(Options {
        site_origin: Some(ORIGIN),
        ..Options::default()
    });
    site.answer(save("test-password")).await.unwrap();
    let site_ref = site.saved_ref().unwrap();
    assert_eq!(
        use_reason(
            site.service
                .use_device_secret(&site_ref, &me, |_| done(LoginDelivery::Complete))
                .await
        ),
        Reason::OriginBound
    );
    assert_eq!(site.store.values().len(), 1);

    let login_h = Harness::new(login_options());
    login_h
        .answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let login_ref = login_h.saved_ref().unwrap();
    assert_eq!(
        use_reason(
            login_h
                .service
                .use_device_secret(&login_ref, &me, |_| done(LoginDelivery::Complete))
                .await
        ),
        Reason::LoginRef
    );
    assert_eq!(login_h.store.values().len(), 1);
}

#[tokio::test]
async fn app_secret_and_app_login_enforce_scope_refund_and_redacted_debug() {
    let me = thread();

    // ZeroizingString / AppLoginSecret Debug never leaks plaintext.
    let zs = ZeroizingString::new("CANARY-ZEROIZE-9876");
    assert!(!format!("{zs:?}").contains("CANARY-ZEROIZE-9876"));
    let login_pair = AppLoginSecret {
        username: ZeroizingString::new("alice@example.test"),
        password: ZeroizingString::new("CANARY-PASS-1234"),
    };
    assert!(!format!("{login_pair:?}").contains("CANARY-PASS-1234"));
    assert!(!format!("{login_pair:?}").contains("alice@example.test"));

    // Unbound plain secret: refund on None, spend on Complete.
    let plain_h = Harness::new(Options::default());
    plain_h.answer(save("CANARY-APP-SECRET")).await.unwrap();
    let plain_ref = plain_h.saved_ref().unwrap();
    let refunded = plain_h
        .service
        .use_app_secret(&plain_ref, &me, Some("com.example.notes"), |v| async move {
            assert_eq!(v.expose(), "CANARY-APP-SECRET");
            Ok::<_, ()>(LoginDelivery::None)
        })
        .await
        .unwrap();
    assert_eq!(refunded, LoginDelivery::None);
    assert_eq!(plain_h.store.values().len(), 1);
    let spent = plain_h
        .service
        .use_app_secret(&plain_ref, &me, Some("com.example.notes"), |v| async move {
            assert_eq!(v.expose(), "CANARY-APP-SECRET");
            Ok::<_, ()>(LoginDelivery::Complete)
        })
        .await
        .unwrap();
    assert_eq!(spent, LoginDelivery::Complete);
    assert!(plain_h.store.values().is_empty());

    // App-scoped plain secret: refuses mismatched bundleId, succeeds on matching bundleId.
    let app_scoped = Harness::new(Options {
        site_origin: Some("app:com.example.mail"),
        ..Options::default()
    });
    app_scoped.answer(save("CANARY-SCOPED-APP")).await.unwrap();
    let app_scoped_ref = app_scoped.saved_ref().unwrap();
    assert_eq!(
        use_reason(
            app_scoped
                .service
                .use_app_secret(&app_scoped_ref, &me, Some("com.other.app"), |_| done(
                    LoginDelivery::Complete
                ))
                .await
        ),
        Reason::OriginMismatch
    );
    assert_eq!(app_scoped.store.values().len(), 1);
    assert_eq!(
        app_scoped
            .service
            .use_app_secret(
                &app_scoped_ref,
                &me,
                Some("COM.EXAMPLE.MAIL"),
                |v| async move {
                    assert_eq!(v.expose(), "CANARY-SCOPED-APP");
                    Ok::<_, ()>(LoginDelivery::Complete)
                }
            )
            .await
            .unwrap(),
        LoginDelivery::Complete
    );

    // Website-bound secret/login is refused on native apps with OriginBound and stays intact.
    let web_login_h = Harness::new(login_options());
    web_login_h
        .answer(login("web-user", "CANARY-WEB-PASS", None))
        .await
        .unwrap();
    let web_login_ref = web_login_h.saved_ref().unwrap();
    assert_eq!(
        use_reason(
            web_login_h
                .service
                .use_app_login(&web_login_ref, &me, Some("com.example.mail"), |_| done(
                    LoginDelivery::Complete
                ))
                .await
        ),
        Reason::OriginBound
    );
    assert_eq!(web_login_h.store.values().len(), 1);

    // Unbound native login: refunds on None, spends on Partial.
    let native_login_h = Harness::new(Options {
        kind: Some(SecretRequestKind::Login),
        site_origin: None,
        ..Options::default()
    });
    native_login_h
        .answer(login("native-user", "CANARY-NATIVE-PASS", None))
        .await
        .unwrap();
    let native_login_ref = native_login_h.saved_ref().unwrap();
    // Plain use_app_secret rejects login ref with LoginRef without spending it.
    assert_eq!(
        use_reason(
            native_login_h
                .service
                .use_app_secret(&native_login_ref, &me, Some("com.example.mail"), |_| done(
                    LoginDelivery::Complete
                ))
                .await
        ),
        Reason::LoginRef
    );
    assert_eq!(native_login_h.store.values().len(), 1);
    assert_eq!(
        native_login_h
            .service
            .use_app_login(
                &native_login_ref,
                &me,
                Some("com.example.mail"),
                |l| async move {
                    assert_eq!(l.username.as_str(), "native-user");
                    assert_eq!(l.password.as_str(), "CANARY-NATIVE-PASS");
                    Ok::<_, ()>(LoginDelivery::None)
                }
            )
            .await
            .unwrap(),
        LoginDelivery::None
    );
    assert_eq!(native_login_h.store.values().len(), 1);
    assert_eq!(
        native_login_h
            .service
            .use_app_login(&native_login_ref, &me, Some("com.example.mail"), |_| done(
                LoginDelivery::Partial
            ))
            .await
            .unwrap(),
        LoginDelivery::Partial
    );
    assert!(native_login_h.store.values().is_empty());
}

#[tokio::test]
async fn consume_provider_auth_secret_enforces_code_kind_and_restores_on_validation_error() {
    let me = thread();

    // Generic Secret request (e.g. API key): allowed when require_code_kind=false,
    // refused when require_code_kind=true (remote Pen 2 boundary).
    let secret_h = Harness::new(Options {
        kind: Some(SecretRequestKind::Secret),
        ..Options::default()
    });
    secret_h
        .answer(save("sk-live-secret-api-key-1234"))
        .await
        .unwrap();
    let secret_ref = secret_h.saved_ref().unwrap();
    assert_eq!(
        use_reason(
            secret_h
                .service
                .consume_provider_auth_secret_if(&secret_ref, &me, true, |v| Ok::<_, &str>(
                    v.to_owned()
                ))
                .await
        ),
        Reason::AnswerMismatch
    );
    // Ref must remain intact after kind rejection so local callers can still use it.
    assert_eq!(secret_h.store.values().len(), 1);
    let local_val = secret_h
        .service
        .consume_provider_auth_secret_if(&secret_ref, &me, false, |v| Ok::<_, &str>(v.to_owned()))
        .await
        .unwrap();
    assert_eq!(local_val, "sk-live-secret-api-key-1234");
    assert!(secret_h.store.values().is_empty());

    // Code request: accepted when require_code_kind=true; if validate fails, ref is restored.
    let code_h = Harness::new(Options {
        kind: Some(SecretRequestKind::Code),
        ..Options::default()
    });
    code_h.answer(save("4/0A-oauth-code-value")).await.unwrap();
    let code_ref = code_h.saved_ref().unwrap();
    let err = code_h
        .service
        .consume_provider_auth_secret_if(&code_ref, &me, true, |_| Err::<String, &str>("bad_code"))
        .await
        .unwrap_err();
    assert!(matches!(err, UseError::Fill("bad_code")));
    assert_eq!(code_h.store.values().len(), 1);
    let ok_val = code_h
        .service
        .consume_provider_auth_secret_if(&code_ref, &me, true, |v| Ok::<_, &str>(v.to_owned()))
        .await
        .unwrap();
    assert_eq!(ok_val, "4/0A-oauth-code-value");
    assert!(code_h.store.values().is_empty());

    // Login / origin-bound refs are always refused for provider auth.
    let login_h = Harness::new(login_options());
    login_h
        .answer(login("test-user", "test-password", None))
        .await
        .unwrap();
    let login_ref = login_h.saved_ref().unwrap();
    assert_eq!(
        use_reason(
            login_h
                .service
                .consume_provider_auth_secret_if(&login_ref, &me, false, |v| Ok::<_, &str>(
                    v.to_owned()
                ))
                .await
        ),
        Reason::LoginRef
    );
    assert_eq!(login_h.store.values().len(), 1);
}
