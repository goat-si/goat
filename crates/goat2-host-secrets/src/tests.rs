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

const KEY: &str = "JBSWY3DP";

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
    fn create_held(
        &self,
        name: &str,
        value: &[u8],
        _: &ThreadId,
        _: std::time::Duration,
    ) -> Result<(), StoreError> {
        self.create(name, value)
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

impl FakeLedger {
    /// A pending request whose asker is still running.
    fn new(kind: SecretRequestKind, site_origin: Option<&str>) -> Self {
        Self {
            request: Mutex::new(SecretRequest {
                request_id: request_id(),
                kind,
                label: "GitHub token".into(),
                reason: "Used as GH_TOKEN.".into(),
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
        }
    }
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
}

struct Harness {
    service: Arc<SecretRequests>,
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
            directory: options.directory,
            ..MemoryStore::default()
        });
        let kind = options.kind.unwrap_or(SecretRequestKind::Secret);
        let ledger = Arc::new(FakeLedger {
            asker_active: !options.stopped,
            failed_records: AtomicUsize::new(options.failed_records),
            closed_first: options.closed_first,
            ..FakeLedger::new(kind, options.site_origin)
        });
        ledger.request.lock().unwrap().delivery = options.delivery;
        let now = clock.clone();
        let now: Clock = Arc::new(move || now.load(Ordering::SeqCst));
        let service =
            SecretRequests::new(store.clone(), ledger.clone(), options.reader, now).unwrap();
        Self {
            service: Arc::new(service),
            store,
            ledger,
            clock,
        }
    }

    /// A harness whose request got this answer, and the ref the answer was saved under.
    async fn answered(options: Options, answer: SecretRequestAnswer) -> (Self, SecretRef) {
        let h = Self::new(options);
        h.answer(answer).await.unwrap();
        let secret_ref = h.saved_ref().unwrap();
        (h, secret_ref)
    }

    async fn answer(&self, answer: SecretRequestAnswer) -> Result<(), SecretRequestError> {
        self.service.answer(answer_input(answer)).await
    }

    /// The reason an answer was refused for, or [None] when it was taken.
    async fn refusal(&self, answer: SecretRequestAnswer) -> Option<Reason> {
        self.answer(answer).await.err().map(|error| error.reason)
    }

    fn saved_ref(&self) -> Option<SecretRef> {
        self.service.saved_ref(&thread(), &request_id())
    }

    /// Uses a plain ref in its scope.
    fn consume(&self, secret_ref: &SecretRef) -> Result<String, Reason> {
        exposed(self.service.consume(secret_ref, SCOPE))
    }

    /// Uses a sign-in ref on the page of this origin.
    async fn consume_at(&self, secret_ref: &SecretRef, origin: &str) -> Result<String, Reason> {
        let me = thread();
        exposed(
            self.service
                .consume_for_origin(secret_ref, &me, origin)
                .await,
        )
    }

    /// A fill in the asking thread, on [ORIGIN] when it is for a site.
    async fn fill(
        &self,
        how: Fill,
        secret_ref: &SecretRef,
        delivery: LoginDelivery,
    ) -> Result<LoginDelivery, Reason> {
        self.fill_as(how, target(secret_ref, &thread(), ORIGIN), delivery)
            .await
    }

    async fn fill_as(
        &self,
        how: Fill,
        target: FillTarget<'_>,
        delivery: LoginDelivery,
    ) -> Result<LoginDelivery, Reason> {
        how.run(&self.service, target, done(delivery)).await
    }

    async fn save_to_file(&self) -> Result<PathBuf, Reason> {
        let saved = self.service.save_to_file(&thread(), &request_id()).await;
        saved.map_err(|error| error.reason)
    }

    fn advance(&self, ms: i64) {
        self.clock.fetch_add(ms, Ordering::SeqCst);
    }

    fn recorded(&self) -> Vec<SecretRequest> {
        self.ledger.recorded.lock().unwrap().clone()
    }
}

/// The ways a ref is filled. The two for apps carry the app's bundle id.
#[derive(Clone, Copy, Debug)]
enum Fill {
    Login,
    Card,
    Code,
    Secret,
    Device,
    AppSecret(&'static str),
    AppLogin(&'static str),
}

impl Fill {
    /// Runs one fill, which ends as `filled` does.
    async fn run(
        self,
        service: &SecretRequests,
        target: FillTarget<'_>,
        filled: impl Future<Output = Result<LoginDelivery, ()>>,
    ) -> Result<LoginDelivery, Reason> {
        let (secret_ref, me) = (target.secret_ref, target.thread_id);
        let used = match self {
            Self::Login => service.use_login(target, |_| filled).await,
            Self::Card => service.use_card(target, |_| filled).await,
            Self::Code => service.use_one_time_code(target, |_| filled).await,
            Self::Secret => service.use_secret(target, |_| filled).await,
            Self::Device => service.use_device_secret(secret_ref, me, |_| filled).await,
            Self::AppSecret(app) => {
                service
                    .use_app_secret(secret_ref, me, Some(app), |_| filled)
                    .await
            }
            Self::AppLogin(app) => {
                service
                    .use_app_login(secret_ref, me, Some(app), |_| filled)
                    .await
            }
        };
        match used {
            Ok(delivery) => Ok(delivery),
            failed => Err(use_reason(failed)),
        }
    }
}

/// A fill that has reserved its ref and reports its delivery only after [HeldFill::finish].
struct HeldFill {
    release: tokio::sync::oneshot::Sender<()>,
    fill: tokio::task::JoinHandle<Result<LoginDelivery, Reason>>,
}

impl HeldFill {
    async fn start(
        h: &Harness,
        how: Fill,
        secret_ref: &SecretRef,
        delivery: LoginDelivery,
    ) -> Self {
        let (service, secret_ref) = (h.service.clone(), secret_ref.clone());
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release, release_rx) = tokio::sync::oneshot::channel();
        let fill = tokio::spawn(async move {
            let me = thread();
            let held = async move {
                entered_tx.send(()).unwrap();
                release_rx.await.unwrap();
                Ok(delivery)
            };
            how.run(&service, target(&secret_ref, &me, ORIGIN), held)
                .await
        });
        entered_rx.await.unwrap();
        Self { release, fill }
    }

    async fn finish(self) -> Result<LoginDelivery, Reason> {
        self.release.send(()).unwrap();
        self.fill.await.unwrap()
    }
}

fn answer_input(answer: SecretRequestAnswer) -> SecretRequestAnswerInput {
    SecretRequestAnswerInput {
        thread_id: thread(),
        request_id: request_id(),
        answer,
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

fn test_login() -> SecretRequestAnswer {
    login("test-user", "test-password", None)
}

fn login_with_key() -> SecretRequestAnswer {
    login("user", "password", Some(KEY))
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

fn exposed(used: Result<SecretValue, SecretRequestError>) -> Result<String, Reason> {
    used.map(|value| value.expose().to_owned())
        .map_err(|error| error.reason)
}

fn use_reason<T: std::fmt::Debug, E: std::fmt::Debug>(result: Result<T, UseError<E>>) -> Reason {
    result
        .unwrap_err()
        .reason()
        .cloned()
        .expect("a request failure")
}

/// The name a ref's value is stored under.
fn store_name(secret_ref: &SecretRef) -> String {
    let id = secret_ref.as_str().strip_prefix("secret-ref:").unwrap();
    format!("secret-request-{id}")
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
        ..site_options()
    }
}

fn site_options() -> Options {
    Options {
        site_origin: Some(ORIGIN),
        ..Options::default()
    }
}

fn file_options(directory: &tempfile::TempDir) -> Options {
    Options {
        delivery: Some(SecretDelivery::File),
        directory: Some(directory.path().to_owned()),
        ..Options::default()
    }
}

fn service_on(
    store: Arc<MemoryStore>,
    ledger: Arc<dyn SecretRequestLedger>,
) -> Arc<SecretRequests> {
    Arc::new(SecretRequests::new(store, ledger, None, Arc::new(|| START)).unwrap())
}

#[tokio::test]
async fn a_saved_answer_becomes_a_one_use_ref_and_the_thread_only_learns_it_was_saved() {
    let (h, secret_ref) = Harness::answered(Options::default(), save("ghp_secret")).await;
    let recorded = h.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].status, SecretRequestStatus::Saved);
    assert!(
        !serde_json::to_string(&recorded)
            .unwrap()
            .contains("ghp_secret")
    );
    assert_eq!(h.consume(&secret_ref), Ok("ghp_secret".into()));
    assert!(!h.store.values().iter().any(|v| v.contains("ghp_secret")));
    let again = h.service.consume(&secret_ref, SCOPE).unwrap_err();
    assert!(again.to_string().contains("already used"));
}

#[tokio::test]
async fn a_site_bound_answer_is_used_once_and_only_on_its_site() {
    let other = "https://other.example.com";
    for (case, answer, value, wrong_site) in [
        ("typed", save("pass"), "pass", None),
        ("typed, wrong site first", save("pass"), "pass", Some(other)),
        (
            "from a provider, wrong site first",
            reference(),
            "secret-value",
            Some(other),
        ),
    ] {
        let options = Options {
            reader: Some(reader(vec![Ok("secret-value")])),
            ..site_options()
        };
        let (h, secret_ref) = Harness::answered(options, answer).await;
        let recorded = h.recorded();
        assert_eq!(recorded[0].site_origin.as_deref(), Some(ORIGIN), "{case}");
        assert_eq!(recorded[0].status, SecretRequestStatus::Saved, "{case}");
        let recorded = serde_json::to_string(&recorded).unwrap();
        assert!(!recorded.contains(value), "{case}");
        if let Some(wrong_site) = wrong_site {
            let refused = h.consume_at(&secret_ref, wrong_site).await;
            assert_eq!(refused, Err(Reason::OriginMismatch), "{case}");
        }
        let used = h.consume_at(&secret_ref, ORIGIN).await;
        assert_eq!(used, Ok(value.into()), "{case}");
        assert!(h.store.values().is_empty(), "{case}");
        let again = h.consume_at(&secret_ref, ORIGIN).await;
        assert_eq!(again, Err(Reason::RefUnavailable), "{case}");
    }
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
    assert_eq!(h.consume(&secret_ref), Ok("retry-secret".into()));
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

#[tokio::test]
async fn provider_answers_queue_after_eight_concurrent_reads() {
    for (case, services, answers) in [("one service", 1, 9), ("two services on one gate", 2, 10)] {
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
        let open = |_| {
            SecretRequests::with_admission(
                Arc::new(MemoryStore::default()),
                Arc::new(FakeLedger::new(SecretRequestKind::Secret, None)),
                Some(reader.clone()),
                Arc::new(|| START),
                gate.clone(),
            )
        };
        let services: Vec<_> = (0..services).map(|n| Arc::new(open(n).unwrap())).collect();
        let tasks: Vec<_> = (0..answers)
            .map(|n| {
                let service = services[n % services.len()].clone();
                tokio::spawn(async move { service.answer(answer_input(reference())).await })
            })
            .collect();
        while started.load(Ordering::SeqCst) < 8 {
            tokio::task::yield_now().await;
        }
        // One thread runs every task, so the answers that wait have had their turn after this.
        for _ in 0..1_000 {
            tokio::task::yield_now().await;
        }
        assert_eq!(started.load(Ordering::SeqCst), 8, "{case}: eight at a time");
        release.add_permits(answers);
        for task in tasks {
            let _ = task.await.unwrap();
        }
        assert_eq!(started.load(Ordering::SeqCst), answers, "{case}");
    }
}

/// Uses one plain ref on both services at the same moment. Returns how many got the value.
fn consume_together(services: [Arc<SecretRequests>; 2], secret_ref: &SecretRef) -> usize {
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let uses = services.map(|service| {
        let (secret_ref, barrier) = (secret_ref.clone(), barrier.clone());
        std::thread::spawn(move || {
            barrier.wait();
            service.consume(&secret_ref, SCOPE).is_ok()
        })
    });
    let handed_out = uses.map(|used| used.join().unwrap());
    handed_out.into_iter().filter(|ok| *ok).count()
}

/// Fills one login on both services at the same moment. Returns how many fills ran and how many
/// succeeded.
async fn fill_together(
    services: [Arc<SecretRequests>; 2],
    secret_ref: &SecretRef,
) -> (usize, usize) {
    let (fills, ended) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let tasks = services.map(|service| {
        let (secret_ref, fills, barrier) = (secret_ref.clone(), fills.clone(), barrier.clone());
        let ended = ended.clone();
        tokio::spawn(async move {
            barrier.wait().await;
            let me = thread();
            let filled = async {
                fills.fetch_add(1, Ordering::SeqCst);
                // Held until the other use was refused, or fills too.
                while ended.load(Ordering::SeqCst) == 0 && fills.load(Ordering::SeqCst) < 2 {
                    tokio::task::yield_now().await;
                }
                Ok(LoginDelivery::Complete)
            };
            let used = Fill::Login
                .run(&service, target(&secret_ref, &me, ORIGIN), filled)
                .await;
            ended.fetch_add(1, Ordering::SeqCst);
            used.is_ok()
        })
    });
    let mut succeeded = 0;
    for task in tasks {
        let used = tokio::time::timeout(std::time::Duration::from_secs(5), task).await;
        succeeded += usize::from(used.expect("neither use waits for the other").unwrap());
    }
    (fills.load(Ordering::SeqCst), succeeded)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_concurrent_uses_of_one_ref_hand_the_value_out_once() {
    let (h, secret_ref) = Harness::answered(Options::default(), save("ghp_secret")).await;
    let services = [h.service.clone(), h.service.clone()];
    assert_eq!(consume_together(services, &secret_ref), 1);
}

#[tokio::test]
async fn a_plain_sign_in_fill_holds_its_ref_and_puts_it_back_only_when_nothing_was_delivered() {
    let (h, secret_ref) = Harness::answered(site_options(), save("test-password")).await;
    let me = thread();
    // A wrong destination leaves the ref on its own site.
    let elsewhere = target(&secret_ref, &me, "https://other.example");
    assert_eq!(
        h.fill_as(Fill::Secret, elsewhere, LoginDelivery::Complete)
            .await,
        Err(Reason::OriginMismatch)
    );
    // While a fill holds the ref, no other use can take it; a fill that delivered nothing
    // (refused before typing) puts it back.
    let (h_ref, held, me_ref) = (&h, &secret_ref, &me);
    let delivered = h
        .service
        .use_secret(target(&secret_ref, &me, ORIGIN), |value| async move {
            assert_eq!(value.expose(), "test-password");
            assert_eq!(
                h_ref.consume_at(held, ORIGIN).await,
                Err(Reason::RefUnavailable)
            );
            let on_device = h_ref
                .service
                .consume_for_device_if(held, me_ref, device_value)
                .await;
            assert_eq!(use_reason(on_device), Reason::RefUnavailable);
            assert_eq!(
                h_ref
                    .fill(Fill::Secret, held, LoginDelivery::Complete)
                    .await,
                Err(Reason::RefUnavailable)
            );
            Ok::<_, ()>(LoginDelivery::None)
        })
        .await
        .unwrap();
    assert_eq!(delivered, LoginDelivery::None);
    // Delivered (or possibly delivered): spent, once.
    assert_eq!(
        h.fill(Fill::Secret, &secret_ref, LoginDelivery::Partial)
            .await,
        Ok(LoginDelivery::Partial)
    );
    assert_eq!(
        h.fill(Fill::Secret, &secret_ref, LoginDelivery::Complete)
            .await,
        Err(Reason::RefUnavailable)
    );
    assert!(h.store.values().is_empty());
}

#[tokio::test]
async fn a_plain_sign_in_fill_that_fails_spends_its_ref() {
    let (h, secret_ref) = Harness::answered(site_options(), save("test-password")).await;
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
}

#[tokio::test]
async fn a_fill_of_the_wrong_kind_is_refused_and_keeps_the_ref() {
    let secret = || save("test-password");
    let app_login = Fill::AppLogin("com.example.mail");
    for (case, how, options, answer, refusal) in [
        (
            "unbound secret in a sign-in fill",
            Fill::Secret,
            Options::default(),
            secret(),
            Reason::OriginRequired,
        ),
        (
            "login in a sign-in fill",
            Fill::Secret,
            login_options(),
            test_login(),
            Reason::LoginRef,
        ),
        (
            "website secret in a device fill",
            Fill::Device,
            site_options(),
            secret(),
            Reason::OriginBound,
        ),
        (
            "login in a device fill",
            Fill::Device,
            login_options(),
            test_login(),
            Reason::LoginRef,
        ),
        (
            "website login in an app fill",
            app_login,
            login_options(),
            test_login(),
            Reason::OriginBound,
        ),
    ] {
        let (h, secret_ref) = Harness::answered(options, answer).await;
        let refused = h.fill(how, &secret_ref, LoginDelivery::Complete).await;
        assert_eq!(refused, Err(refusal), "{case}");
        assert_eq!(h.store.values().len(), 1, "{case}");
    }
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
    assert_eq!(h.consume(&secret_ref), Ok("ghp_secret".into()));
}

#[tokio::test]
async fn a_ref_only_works_in_the_scope_it_was_entered_for() {
    let (h, secret_ref) = Harness::answered(Options::default(), save("ghp_secret")).await;
    let elsewhere = h.service.consume(&secret_ref, "project-other").unwrap_err();
    assert!(elsewhere.to_string().contains("does not exist"));
    assert_eq!(h.consume(&secret_ref), Ok("ghp_secret".into()));
}

fn device_value(raw: &str) -> Result<String, ()> {
    (!raw.is_empty()).then(|| raw.to_owned()).ok_or(())
}

#[tokio::test]
async fn a_device_fill_takes_a_plain_ref_once_and_a_failed_check_keeps_it() {
    let (h, secret_ref) = Harness::answered(Options::default(), save("482910")).await;
    assert!(secret_ref.is_well_formed());
    let me = thread();
    let refused = h
        .service
        .consume_for_device_if(&secret_ref, &me, |_| Err::<(), _>("too long"))
        .await;
    assert!(matches!(refused, Err(UseError::Fill("too long"))));
    let consume = || {
        h.service
            .consume_for_device_if(&secret_ref, &me, device_value)
    };
    assert_eq!(consume().await.unwrap(), "482910");
    assert_eq!(use_reason(consume().await), Reason::RefUnavailable);
}

#[tokio::test]
async fn a_device_fill_refuses_website_bound_and_login_refs_and_keeps_them() {
    let me = thread();
    let (site, site_ref) = Harness::answered(site_options(), save("site-secret")).await;
    let refused = site
        .service
        .consume_for_device_if(&site_ref, &me, device_value)
        .await;
    assert_eq!(use_reason(refused), Reason::OriginBound);
    assert_eq!(
        site.consume_at(&site_ref, ORIGIN).await,
        Ok("site-secret".into()),
        "a refused device fill must leave the website ref usable on its site"
    );

    let (login, login_ref) = Harness::answered(login_options(), test_login()).await;
    let refused = login
        .service
        .consume_for_device_if(&login_ref, &me, device_value)
        .await;
    assert_eq!(use_reason(refused), Reason::LoginRef);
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
            ..answer_input(save("ghp_secret"))
        })
        .await
        .unwrap();
    assert!(h.store.names().unwrap().iter().all(|name| name.len() < 100));
    let secret_ref = h.service.saved_ref(&delegated, &request_id()).unwrap();
    assert_eq!(h.consume(&secret_ref), Ok("ghp_secret".into()));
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
    let options = Options {
        remove_fails: true,
        ..Options::default()
    };
    let (h, secret_ref) = Harness::answered(options, save("ghp_secret")).await;
    let failed = h.service.consume(&secret_ref, SCOPE).unwrap_err();
    assert!(failed.to_string().contains("Could not use"));
}

#[tokio::test]
async fn a_ref_is_usable_until_exactly_the_end_of_its_time() {
    for (case, after, used) in [
        ("at the end", SECRET_REF_TTL_MS, Ok("ghp_secret".into())),
        ("1 ms later", 15 * 60 * 1000 + 1, Err(Reason::RefExpired)),
    ] {
        let (h, secret_ref) = Harness::answered(Options::default(), save("ghp_secret")).await;
        h.advance(after);
        assert_eq!(h.consume(&secret_ref), used, "{case}");
        assert!(h.store.values().is_empty(), "{case}");
    }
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
        let refused = h.consume(&SecretRef::new(bad));
        assert_eq!(refused, Err(Reason::InvalidRef), "{bad}");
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
    // The salt survives every sweep: delivered files are named with it.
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

/// When the file was last written, in milliseconds since the Unix epoch.
fn modified_ms(path: &Path) -> i64 {
    std::fs::metadata(path)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

#[tokio::test]
async fn a_file_request_moves_its_value_to_an_owner_only_file_once() {
    let directory = temp_dir();
    let options = || file_options(&directory);
    let (h, _) = Harness::answered(options(), save("cf_token'$(id)")).await;
    assert_eq!(h.recorded()[0].delivery, Some(SecretDelivery::File));
    let file = h.save_to_file().await.unwrap();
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
    assert_eq!(h.save_to_file().await.as_ref(), Ok(&file));
    let name = file.file_name().unwrap().to_str().unwrap();
    let reused = SecretRef::new(format!("secret-ref:{name}"));
    assert_eq!(h.consume(&reused), Err(Reason::RefUnavailable));

    let mtime = modified_ms(&file);
    let clock = Arc::new(AtomicI64::new(mtime + SECRET_FILE_TTL_MS));
    Harness::with_store(options(), Arc::new(MemoryStore::default()), clock.clone());
    assert!(file.exists());
    clock.store(mtime + SECRET_FILE_TTL_MS + 1, Ordering::SeqCst);
    Harness::with_store(options(), Arc::new(MemoryStore::default()), clock);
    assert!(!file.exists());
}

#[tokio::test]
async fn a_failed_file_delivery_keeps_the_value_and_no_partial_copy_so_the_request_can_retry() {
    // What a non-empty directory in the way makes fail. In the second case the partial file is
    // fully written before that.
    for (case, blocked) in [("write", ".partial"), ("rename", "")] {
        let directory = temp_dir();
        let (h, _) = Harness::answered(file_options(&directory), save("cf_token")).await;
        let name = h.request_key();
        let folder = directory
            .path()
            .join("secret-files")
            .join(thread().as_str());
        let blocker = folder.join(format!("{name}{blocked}"));
        std::fs::create_dir_all(blocker.join("block")).unwrap();
        let failed = h.save_to_file().await;
        assert_eq!(failed, Err(Reason::StoreFailed), "{case}");
        let kept = h.store.values().iter().any(|v| v.contains("cf_token"));
        assert!(kept, "{case}");
        std::fs::remove_dir_all(&blocker).unwrap();
        let partial = folder.join(format!("{name}.partial"));
        assert!(!partial.exists(), "{case}: the partial copy was removed");
        let file = h.save_to_file().await.unwrap();
        let delivered = std::fs::read_to_string(file).unwrap();
        assert_eq!(delivered, "cf_token", "{case}");
    }
}

#[tokio::test]
async fn a_file_is_not_delivered_while_its_stored_copy_cannot_be_removed() {
    let directory = temp_dir();
    let options = Options {
        remove_fails: true,
        ..file_options(&directory)
    };
    let (h, _) = Harness::answered(options, save("cf_token")).await;
    assert_eq!(h.save_to_file().await, Err(Reason::ConsumeFailed));
    // A retry finds the file but still will not hand it out until the removal works.
    assert_eq!(h.save_to_file().await, Err(Reason::ConsumeFailed));
}

#[tokio::test]
async fn a_secret_the_card_promised_to_keep_from_the_agent_is_never_written_to_a_file() {
    let (h, _) = Harness::answered(Options::default(), save("ghp_secret")).await;
    assert_eq!(h.save_to_file().await, Err(Reason::NotAFileRequest));
    assert!(h.store.values().iter().any(|v| v.contains("ghp_secret")));
}

#[tokio::test]
async fn browser_consumption_requires_an_origin_bound_ref_and_preserves_an_unbound_value() {
    let (h, secret_ref) = Harness::answered(Options::default(), save("pass")).await;
    assert_eq!(
        h.consume_at(&secret_ref, ORIGIN).await,
        Err(Reason::OriginRequired)
    );
    assert_eq!(h.consume(&secret_ref), Ok("pass".into()));
}

#[tokio::test]
async fn generic_consumption_and_file_delivery_refuse_a_bound_ref_without_consuming_it() {
    let directory = temp_dir();
    let options = Options {
        site_origin: Some(ORIGIN),
        ..file_options(&directory)
    };
    let (h, secret_ref) = Harness::answered(options, save("pass")).await;
    assert_eq!(h.consume(&secret_ref), Err(Reason::OriginBound));
    assert_eq!(h.save_to_file().await, Err(Reason::OriginBound));
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    assert_eq!(h.consume_at(&secret_ref, ORIGIN).await, Ok("pass".into()));
}

#[tokio::test]
async fn an_answer_the_request_cannot_take_is_refused_and_neither_stored_nor_recorded() {
    use SecretRequestKind::{Card, Code, Login, Secret, Unknown};
    let site = Some(ORIGIN);
    let with_key = |key| login("user", "password", Some(key));
    let mismatch = Reason::AnswerMismatch;
    let bad_key = Reason::InvalidAuthenticatorSetupKey;
    let mut cases = vec![
        (
            "secret for a login",
            Login,
            site,
            save("test-password"),
            mismatch.clone(),
        ),
        (
            "card for a login",
            Login,
            site,
            card_answer("003"),
            mismatch.clone(),
        ),
        (
            "login for a secret",
            Secret,
            site,
            test_login(),
            mismatch.clone(),
        ),
        (
            "card for a secret",
            Secret,
            site,
            card_answer("003"),
            mismatch.clone(),
        ),
        (
            "three characters",
            Secret,
            site,
            save("abc"),
            Reason::TooShortForSignIn,
        ),
        (
            "bad security code",
            Card,
            site,
            card_answer("x"),
            Reason::InvalidCard,
        ),
        (
            "card without a site",
            Card,
            None,
            card_answer("003"),
            Reason::OriginRequired,
        ),
        ("bad setup key", Login, site, with_key("invalid1"), bad_key),
        (
            "setup key without a site",
            Login,
            None,
            with_key(KEY),
            Reason::OriginRequired,
        ),
    ];
    for (case, kind) in [
        ("saved card for a login", Login),
        ("saved card for a card", Card),
        ("saved card for a code", Code),
        ("saved card for a secret", Secret),
        ("saved card for a newer kind", Unknown("passkey".into())),
    ] {
        let (vault_item_id, cvc) = ("sec_1".into(), "003".into());
        let answer = SecretRequestAnswer::UseSavedCard { vault_item_id, cvc };
        cases.push((case, kind, site, answer, mismatch.clone()));
    }
    for (case, kind, site_origin, answer, refusal) in cases {
        let h = Harness::new(Options {
            kind: Some(kind),
            site_origin,
            ..Options::default()
        });
        assert_eq!(h.refusal(answer).await, Some(refusal), "{case}");
        assert!(h.store.values().is_empty(), "{case}");
        assert_eq!(h.store.len(), 1, "{case}: only the salt is stored");
        assert!(h.recorded().is_empty(), "{case}");
        assert!(h.saved_ref().is_none(), "{case}");
    }
}

#[tokio::test]
async fn a_code_request_takes_a_one_line_value_bound_to_its_origin() {
    let h = Harness::new(Options {
        kind: Some(SecretRequestKind::Code),
        ..site_options()
    });
    assert_eq!(
        reason(h.answer(login("u", "123456", None)).await),
        Reason::AnswerMismatch
    );
    h.answer(save("123456")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    assert_eq!(h.consume_at(&secret_ref, ORIGIN).await, Ok("123456".into()));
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
    let (h, secret_ref) = Harness::answered(login_options(), test_login()).await;
    assert_eq!(
        h.consume_at(&secret_ref, ORIGIN).await,
        Err(Reason::LoginRef)
    );
    assert_eq!(h.store.values().len(), 1);
    let recorded = serde_json::to_string(&h.recorded()).unwrap();
    assert!(!recorded.contains("test-user") && !recorded.contains("test-password"));
}

#[tokio::test]
async fn a_login_item_is_bound_to_its_requesting_thread_and_origin() {
    let (h, secret_ref) = Harness::answered(login_options(), test_login()).await;
    let (me, other): (_, ThreadId) = (thread(), "other-thread".into());
    for (case, thread_id, origin, refusal) in [
        ("other thread", &other, ORIGIN, Reason::RefUnavailable),
        (
            "other site",
            &me,
            "https://other.example",
            Reason::OriginMismatch,
        ),
    ] {
        let elsewhere = target(&secret_ref, thread_id, origin);
        let refused = h
            .fill_as(Fill::Login, elsewhere, LoginDelivery::Complete)
            .await;
        assert_eq!(refused, Err(refusal), "{case}");
    }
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
    let (h, secret_ref) = Harness::answered(login_options(), test_login()).await;
    assert_eq!(
        h.fill(Fill::Login, &secret_ref, LoginDelivery::None).await,
        Ok(LoginDelivery::None)
    );
    let services = [h.service.clone(), h.service.clone()];
    assert_eq!(fill_together(services, &secret_ref).await, (1, 1));
}

#[tokio::test]
async fn a_delivered_login_cannot_be_reused_even_if_deleting_its_stored_item_fails() {
    use LoginDelivery::{Complete, Partial, Uncertain};
    for delivery in [Partial, Complete, Uncertain] {
        for remove_fails in [false, true] {
            let case = format!("{delivery:?}, remove_fails: {remove_fails}");
            let options = Options {
                remove_fails,
                ..login_options()
            };
            let (h, secret_ref) = Harness::answered(options, test_login()).await;
            let filled = h.fill(Fill::Login, &secret_ref, delivery).await;
            if remove_fails {
                assert_eq!(filled, Err(Reason::ConsumeFailed), "{case}");
            } else {
                assert_eq!(filled, Ok(delivery), "{case}");
                assert!(h.saved_ref().is_none(), "{case}");
            }
            let again = h.fill(Fill::Login, &secret_ref, Complete).await;
            assert_eq!(again, Err(Reason::RefUnavailable), "{case}");
        }
    }
}

#[tokio::test]
async fn a_failed_login_fill_removes_the_item() {
    for remove_fails in [false, true] {
        let case = format!("remove_fails: {remove_fails}");
        let options = Options {
            remove_fails,
            ..login_options()
        };
        let (h, secret_ref) = Harness::answered(options, test_login()).await;
        let me = thread();
        let failed = h
            .service
            .use_login(target(&secret_ref, &me, ORIGIN), |_| async {
                Err::<LoginDelivery, _>("unknown delivery")
            })
            .await;
        assert!(
            matches!(failed, Err(UseError::Fill("unknown delivery"))),
            "{case}"
        );
        if !remove_fails {
            assert!(h.saved_ref().is_none(), "{case}");
        }
        let again = h
            .fill(Fill::Login, &secret_ref, LoginDelivery::Complete)
            .await;
        assert_eq!(again, Err(Reason::RefUnavailable), "{case}");
    }
}

#[tokio::test]
async fn a_login_fill_dropped_part_way_removes_the_item() {
    let (h, secret_ref) = Harness::answered(login_options(), test_login()).await;
    let me = thread();
    let at = target(&secret_ref, &me, ORIGIN);
    let fill = Fill::Login.run(&h.service, at, std::future::pending());
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(20), fill)
            .await
            .is_err()
    );
    assert!(h.saved_ref().is_none());
}

#[tokio::test]
async fn a_held_login_fill_does_not_block_an_unrelated_secret_and_reserves_its_own_ref() {
    let (h, secret_ref) = Harness::answered(login_options(), test_login()).await;
    let other_ref = SecretRef::new(format!("secret-ref:{}", "a".repeat(32)));
    h.store
        .set(
            &format!("secret-request-{}", "a".repeat(32)),
            serde_json::json!({"scope": SCOPE, "value": "other-secret", "savedAt": START, "requestKey": "another", "origin": ORIGIN})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    let first = HeldFill::start(&h, Fill::Login, &secret_ref, LoginDelivery::Complete).await;
    assert_eq!(
        h.consume_at(&other_ref, ORIGIN).await,
        Ok("other-secret".into())
    );
    assert_eq!(
        h.fill(Fill::Login, &secret_ref, LoginDelivery::Complete)
            .await,
        Err(Reason::RefUnavailable)
    );
    assert_eq!(first.finish().await, Ok(LoginDelivery::Complete));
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
        ..site_options()
    }
}

#[tokio::test]
async fn card_items_are_private_bound_to_thread_and_origin_and_refuse_other_consumers() {
    let h = Harness::new(card_options());
    for (case, answer) in [
        ("a secret", save("password")),
        ("a login", login("name", "password", None)),
    ] {
        let refused = h.refusal(answer).await;
        assert_eq!(refused, Some(Reason::AnswerMismatch), "{case}");
    }
    h.answer(card_answer("003")).await.unwrap();
    let secret_ref = h.saved_ref().unwrap();
    let (me, other): (_, ThreadId) = (thread(), "other".into());
    assert_eq!(
        h.consume_at(&secret_ref, ORIGIN).await,
        Err(Reason::CardRef)
    );
    assert_eq!(h.consume(&secret_ref), Err(Reason::CardRef));
    for (case, how, thread_id, origin, refusal) in [
        (
            "login fill",
            Fill::Login,
            &me,
            ORIGIN,
            Reason::RefUnavailable,
        ),
        (
            "other thread",
            Fill::Card,
            &other,
            ORIGIN,
            Reason::RefUnavailable,
        ),
        (
            "other site",
            Fill::Card,
            &me,
            "https://other.example",
            Reason::OriginMismatch,
        ),
    ] {
        let elsewhere = target(&secret_ref, thread_id, origin);
        let refused = h.fill_as(how, elsewhere, LoginDelivery::Complete).await;
        assert_eq!(refused, Err(refusal), "{case}");
    }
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
        h.fill(Fill::Card, &secret_ref, LoginDelivery::Complete)
            .await,
        Ok(LoginDelivery::Complete)
    );
    assert!(h.saved_ref().is_none());
}

#[tokio::test]
async fn a_card_loses_its_security_code_after_a_minute_and_ends_after_five() {
    let (h, secret_ref) = Harness::answered(card_options(), card_answer("737")).await;
    let me = thread();
    let fill = |code: &'static str| {
        h.service
            .use_card(target(&secret_ref, &me, ORIGIN), move |card| {
                assert_eq!(card.cvc, code);
                done(LoginDelivery::None)
            })
    };
    // The random request key beside the card may hold the same digits.
    let holds_code = || {
        let stored: serde_json::Value = serde_json::from_str(&h.store.values()[0]).unwrap();
        let card = stored["value"].as_str().unwrap().contains("737");
        (card, stored["securityCode"] == "737")
    };
    h.advance(59_999);
    fill("737").await.unwrap();
    assert_eq!(holds_code(), (false, true));
    h.advance(1);
    // Put back after the fill, the card has no code any more.
    fill("").await.unwrap();
    assert_eq!(holds_code(), (false, false));
    h.advance(4 * 60 * 1000 + 1);
    assert_eq!(use_reason(fill("").await), Reason::RefExpired);
    assert!(h.store.values().is_empty());
}

// SecretRequestsAuthenticator.test.ts

#[tokio::test]
async fn code_survives_login_enforces_its_bindings_and_counts_only_delivered_fills() {
    use LoginDelivery::{Complete, None as Nothing};
    let (h, secret_ref) = Harness::answered(login_options(), login_with_key()).await;
    assert!(!serde_json::to_string(&h.recorded()).unwrap().contains(KEY));
    let (me, other): (_, ThreadId) = (thread(), "other".into());
    let used = h.fill(Fill::Login, &secret_ref, Complete).await;
    assert_eq!(used, Ok(Complete));
    for (case, thread_id, origin, delivery, expected) in [
        (
            "other thread",
            &other,
            ORIGIN,
            Complete,
            Err(Reason::RefUnavailable),
        ),
        (
            "other site",
            &me,
            "https://elsewhere.example",
            Complete,
            Err(Reason::OriginMismatch),
        ),
        ("nothing delivered", &me, ORIGIN, Nothing, Ok(Nothing)),
        ("first code", &me, ORIGIN, Complete, Ok(Complete)),
        ("second code", &me, ORIGIN, Complete, Ok(Complete)),
        ("third code", &me, ORIGIN, Complete, Ok(Complete)),
        (
            "fourth code",
            &me,
            ORIGIN,
            Complete,
            Err(Reason::RefUnavailable),
        ),
    ] {
        let used = h
            .service
            .use_one_time_code(target(&secret_ref, thread_id, origin), |setup| {
                assert!(generate_code(&setup, 59_000).is_some(), "{case}");
                done(delivery)
            })
            .await;
        assert_eq!(
            used.map_err(|error| use_reason(Err::<(), _>(error))),
            expected,
            "{case}"
        );
    }
}

#[tokio::test]
async fn code_expires_five_minutes_after_login_completion() {
    use LoginDelivery::Complete;
    let (h, secret_ref) = Harness::answered(login_options(), login_with_key()).await;
    h.advance(9 * 60 * 1000);
    let used = h.fill(Fill::Login, &secret_ref, Complete).await;
    assert_eq!(used, Ok(Complete));
    h.advance(299_000);
    let in_time = h.fill(Fill::Code, &secret_ref, Complete).await;
    assert_eq!(in_time, Ok(Complete));
    h.advance(1_000);
    let late = h.fill(Fill::Code, &secret_ref, Complete).await;
    assert_eq!(late, Err(Reason::RefExpired));
}

#[tokio::test]
async fn a_code_never_outlives_its_login() {
    use LoginDelivery::Complete;
    for used_login in [false, true] {
        let (h, secret_ref) = Harness::answered(login_options(), login_with_key()).await;
        h.advance(14 * 60 * 1000);
        if used_login {
            let used = h.fill(Fill::Login, &secret_ref, Complete).await;
            assert_eq!(used, Ok(Complete));
        }
        h.advance(60 * 1000);
        let late = h.fill(Fill::Code, &secret_ref, Complete).await;
        assert_eq!(late, Err(Reason::RefExpired), "used_login: {used_login}");
    }
}

#[tokio::test]
async fn a_failed_final_deletion_keeps_the_code_unavailable() {
    use LoginDelivery::Complete;
    let options = Options {
        remove_fails: true,
        ..login_options()
    };
    let (h, secret_ref) = Harness::answered(options, login_with_key()).await;
    let used = h.fill(Fill::Login, &secret_ref, Complete).await;
    assert_eq!(used, Ok(Complete));
    let code = || h.fill(Fill::Code, &secret_ref, Complete);
    assert_eq!(code().await, Ok(Complete));
    assert_eq!(code().await, Ok(Complete));
    assert_eq!(code().await, Err(Reason::ConsumeFailed));
    assert_eq!(code().await, Err(Reason::RefUnavailable));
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

// Review r1 regressions (1d5b0c6).

#[tokio::test]
async fn a_login_whose_store_write_fails_around_a_fill_is_removed() {
    // Set 0 confirms the answer, set 1 marks the login in flight and set 2 updates or restores it
    // after the fill. A published set is written before the store reports its error.
    let fails_at_2 = || Options {
        fail_sets_from: Some(2),
        ..login_options()
    };
    let published_at_1 = Options {
        published_sets_fail_from: Some(1),
        ..login_options()
    };
    let with_key = login("test-user", "test-password", Some(KEY));
    for (case, options, answer, delivery, fills) in [
        (
            "update of a used login",
            fails_at_2(),
            with_key,
            LoginDelivery::Complete,
            true,
        ),
        (
            "restore after no delivery",
            fails_at_2(),
            test_login(),
            LoginDelivery::None,
            true,
        ),
        (
            "uncertain reservation",
            published_at_1,
            test_login(),
            LoginDelivery::Complete,
            false,
        ),
    ] {
        let (h, secret_ref) = Harness::answered(options, answer).await;
        let me = thread();
        let mut filled = false;
        let fill = async {
            filled = true;
            Ok(delivery)
        };
        let failed = Fill::Login
            .run(&h.service, target(&secret_ref, &me, ORIGIN), fill)
            .await;
        assert_eq!(failed, Err(Reason::StoreFailed), "{case}");
        assert_eq!(filled, fills, "{case}: whether anything was filled");
        // Never left stuck in flight: gone, so a new request is asked for.
        assert!(h.saved_ref().is_none(), "{case}");
        let left = h.store.values().iter().any(|v| v.contains("test-password"));
        assert!(!left, "{case}");
    }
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

#[tokio::test]
async fn a_value_already_taken_by_another_caller_is_unavailable_not_handed_out() {
    let (h, secret_ref) = Harness::answered(Options::default(), save("ghp_secret")).await;
    // Another service on the same store took it between this one's read and removal: simulated by
    // removing the file under the reader's feet through the store.
    let name = store_name(&secret_ref);
    assert!(h.store.remove_present(&name).unwrap());
    assert!(!h.store.remove_present(&name).unwrap());
    assert_eq!(h.consume(&secret_ref), Err(Reason::RefUnavailable));
}

#[tokio::test]
async fn a_fill_error_carrying_the_value_is_redacted_in_debug() {
    let (h, secret_ref) = Harness::answered(login_options(), test_login()).await;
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

/// Two services on one store without a directory, and the ref of an answer the first one took.
async fn two_services(
    kind: SecretRequestKind,
    site_origin: Option<&str>,
    answer: SecretRequestAnswer,
) -> ([Arc<SecretRequests>; 2], SecretRef) {
    let store = Arc::new(MemoryStore::default());
    let ledger = Arc::new(FakeLedger::new(kind, site_origin));
    let services = [(); 2].map(|()| service_on(store.clone(), ledger.clone()));
    services[0].answer(answer_input(answer)).await.unwrap();
    let secret_ref = services[0].saved_ref(&thread(), &request_id()).unwrap();
    (services, secret_ref)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_services_on_one_store_without_a_directory_hand_a_ref_out_once() {
    for _ in 0..30 {
        let (services, secret_ref) =
            two_services(SecretRequestKind::Secret, None, save("ghp_secret")).await;
        assert_eq!(consume_together(services, &secret_ref), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_services_on_one_store_without_a_directory_reserve_a_login_once() {
    for _ in 0..30 {
        let (services, secret_ref) =
            two_services(SecretRequestKind::Login, Some(ORIGIN), test_login()).await;
        let filled = fill_together(services, &secret_ref).await;
        assert_eq!(filled, (1, 1), "the login was filled once");
    }
}

#[tokio::test]
async fn the_sweep_removes_temporary_copies_an_interrupted_write_left() {
    let directory = temp_dir();
    let root = directory.path().join("secrets");
    let store = Arc::new(HeldStore::open(&root).unwrap());
    // What a crash between the temp write and its link or rename (or a failed unlink) leaves.
    let temp = root.join(format!("another-service.bin.{}.tmp", uuid::Uuid::new_v4()));
    std::fs::write(&temp, b"CANARY-left-in-temp").unwrap();
    let files = root.join("files");
    std::fs::create_dir_all(&files).unwrap();
    let partial = files.join(format!("{}.partial", "b".repeat(32)));
    std::fs::write(&partial, b"CANARY-left-in-partial").unwrap();
    let mtime = modified_ms(&temp);
    let clock = Arc::new(AtomicI64::new(mtime + 30_000));
    let now = clock.clone();
    let service = SecretRequests::new(
        store,
        Arc::new(FakeLedger::new(SecretRequestKind::Secret, None)),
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
    let (h, secret_ref) = Harness::answered(login_options(), test_login()).await;
    // No delivery: settlement would write the envelope read before the fill back.
    let fill = HeldFill::start(&h, Fill::Login, &secret_ref, LoginDelivery::None).await;
    h.advance(SECRET_REF_TTL_MS + 1);
    assert_eq!(
        h.service.sweep().0,
        1,
        "the expired in-flight ref was swept"
    );
    assert_eq!(fill.finish().await, Ok(LoginDelivery::None));
    assert!(h.saved_ref().is_none(), "not brought back");
    assert!(!h.store.values().iter().any(|v| v.contains("test-password")));
}

#[test]
fn services_share_one_process_wide_provider_gate() {
    let open = || {
        let ledger = Arc::new(FakeLedger::new(SecretRequestKind::Secret, None));
        service_on(Arc::new(MemoryStore::default()), ledger)
    };
    let (first, second) = (open(), open());
    assert!(Arc::ptr_eq(first.admission_gate(), second.admission_gate()));
}

// Final review 4 regressions (c14e81e).

#[tokio::test]
async fn a_read_failure_at_settlement_removes_the_used_value_and_reports_it() {
    let (h, secret_ref) = Harness::answered(login_options(), test_login()).await;
    let me = thread();
    let filled = async {
        // The store becomes unreadable after the fill used the value.
        h.store.gets_fail.store(true, Ordering::SeqCst);
        Ok(LoginDelivery::Complete)
    };
    let failed = Fill::Login
        .run(&h.service, target(&secret_ref, &me, ORIGIN), filled)
        .await;
    h.store.gets_fail.store(false, Ordering::SeqCst);
    assert_eq!(failed, Err(Reason::ReadFailed));
    assert!(h.saved_ref().is_none());
    assert!(!h.store.values().iter().any(|v| v.contains("test-password")));
}

// Final review 5 regressions (17e3c98).

/// A ledger that holds the first two loads until both arrived (or 300 ms passed), so two answers
/// read the request as pending together unless something serializes them; its first record can
/// be made to fail after a pause.
struct GatedLedger {
    inner: FakeLedger,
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
    fn new() -> Self {
        Self {
            inner: FakeLedger::new(SecretRequestKind::Secret, None),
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

    fn status(&self) -> SecretRequestStatus {
        self.inner.request.lock().unwrap().status.clone()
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

#[tokio::test]
async fn a_late_answer_cannot_bring_back_a_ref_that_was_already_used() {
    let ledger = Arc::new(GatedLedger::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let held = release.clone();
    let reader: Arc<dyn ReferenceReader> = Arc::new(FnReader(Box::new(move |_| {
        let held = held.clone();
        Box::pin(async move {
            held.notified().await;
            Ok(SecretValue::new("CANARY-late-reference"))
        })
    })));
    let store = Arc::new(MemoryStore::default());
    let service = SecretRequests::with_admission(
        store.clone(),
        ledger.clone(),
        Some(reader),
        Arc::new(|| START),
        Arc::new(ReadAdmission::new()),
    );
    let gated = Gated {
        ledger,
        store,
        service: Arc::new(service.unwrap()),
    };
    let first = gated.start(save("first-value"));
    while gated.ledger.loads.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    // Reads the request as pending with the first answer, then pauses in its provider read.
    let late = gated.start(reference());
    first.await.unwrap().unwrap();
    let secret_ref = gated.saved_ref().unwrap();
    let consume = || exposed(gated.service.consume(&secret_ref, SCOPE));
    assert_eq!(consume(), Ok("first-value".into()));
    release.notify_one();
    assert_eq!(reason(late.await.unwrap()), Reason::AlreadyAnswered);
    assert!(gated.saved_ref().is_none());
    assert_eq!(consume(), Err(Reason::RefUnavailable));
}

#[tokio::test]
async fn a_failed_recording_never_deletes_the_value_a_concurrent_answer_saved() {
    let gated = Gated::on(GatedLedger::new(), MemoryStore::default());
    let ledger = &gated.ledger;
    ledger.fail_first_record.store(true, Ordering::SeqCst);
    let answers = ["CANARY-a", "CANARY-b"].map(|value| gated.start(save(value)));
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
    let secret_ref = gated
        .saved_ref()
        .expect("the saved request still has its value");
    let value = exposed(gated.service.consume(&secret_ref, SCOPE)).unwrap();
    assert!(value.starts_with("CANARY-"));
}

// Final review 6 regressions (03ec380).

/// A service on a [GatedLedger].
struct Gated {
    ledger: Arc<GatedLedger>,
    store: Arc<MemoryStore>,
    service: Arc<SecretRequests>,
}

impl Gated {
    fn on(ledger: GatedLedger, store: MemoryStore) -> Self {
        let (ledger, store) = (Arc::new(ledger), Arc::new(store));
        let service = service_on(store.clone(), ledger.clone());
        Self {
            ledger,
            store,
            service,
        }
    }

    /// Without the two-load gate.
    fn open(store: MemoryStore) -> Self {
        let ledger = GatedLedger::new();
        ledger.loads.store(2, Ordering::SeqCst);
        Self::on(ledger, store)
    }

    async fn answer(&self, answer: SecretRequestAnswer) -> Result<(), SecretRequestError> {
        self.service.answer(answer_input(answer)).await
    }

    /// Answers in a task of its own.
    fn start(
        &self,
        answer: SecretRequestAnswer,
    ) -> tokio::task::JoinHandle<Result<(), SecretRequestError>> {
        let service = self.service.clone();
        tokio::spawn(async move { service.answer(answer_input(answer)).await })
    }

    /// Stores an answer and drops it while it is being recorded.
    async fn abandon(&self, value: &str) {
        self.ledger.hold_records.store(true, Ordering::SeqCst);
        let abandoned = self.start(save(value));
        until(|| store_has_value(&self.store)).await;
        abandoned.abort();
        assert!(abandoned.await.unwrap_err().is_cancelled());
        self.ledger.hold_records.store(false, Ordering::SeqCst);
    }

    fn saved_ref(&self) -> Option<SecretRef> {
        self.service.saved_ref(&thread(), &request_id())
    }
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
    let gated = Gated::open(MemoryStore::default());
    gated.abandon("CANARY-abandoned").await;
    assert!(
        gated.saved_ref().is_none(),
        "the unrecorded value went with the dropped answer"
    );
    gated.answer(save("retry-value")).await.unwrap();
    let secret_ref = gated.saved_ref().unwrap();
    assert_eq!(
        exposed(gated.service.consume(&secret_ref, SCOPE)),
        Ok("retry-value".into())
    );
}

#[tokio::test]
async fn a_decline_after_a_dropped_answer_leaves_nothing_to_use() {
    let gated = Gated::open(MemoryStore::default());
    gated.abandon("CANARY-abandoned").await;
    gated.answer(SecretRequestAnswer::Decline).await.unwrap();
    assert_eq!(gated.ledger.status(), SecretRequestStatus::Declined);
    assert!(gated.saved_ref().is_none());
}

#[tokio::test]
async fn an_answer_whose_asker_or_request_goes_while_it_is_recorded_leaves_no_value() {
    for (case, stops, vanishes, refusal) in [
        ("the asker stopped", true, false, Reason::AgentStopped),
        ("the request is gone", false, true, Reason::RecordFailed),
    ] {
        let gated = Gated::open(MemoryStore::default());
        let ledger = &gated.ledger;
        ledger.stop_asker_on_record.store(stops, Ordering::SeqCst);
        ledger.vanish_on_record.store(vanishes, Ordering::SeqCst);
        let answered = gated.answer(save("CANARY-gone")).await;
        assert_eq!(answered, Err(refusal.into()), "{case}");
        assert!(gated.saved_ref().is_none(), "{case}");
    }
}

// Final review 7 regressions (7385f0b).

#[tokio::test]
async fn an_answer_being_recorded_has_no_ref_and_cannot_be_used_or_filed() {
    let gated = Gated::open(MemoryStore::default());
    let (ledger, store) = (&gated.ledger, &gated.store);
    ledger.hold_after_record.store(true, Ordering::SeqCst);
    let answering = gated.start(save("CANARY-in-recording"));
    // Recorded saved, not yet read back and confirmed.
    until(|| ledger.status() == SecretRequestStatus::Saved).await;
    assert!(store_has_value(store));
    assert!(gated.saved_ref().is_none());
    let name = store
        .names()
        .unwrap()
        .into_iter()
        .find(|name| name != "secret-request-salt" && name.starts_with("secret-request-"));
    let id = name.unwrap().replace("secret-request-", "");
    let secret_ref = SecretRef::new(format!("secret-ref:{id}"));
    assert_eq!(
        reason(gated.service.consume(&secret_ref, SCOPE)),
        Reason::RefUnavailable
    );
    answering.abort();
    let _ = answering.await;
    assert!(
        !store_has_value(store),
        "the unconfirmed value went with the answer"
    );
}

/// A dropped answer whose value stays behind as a real leftover, because removals fail.
async fn with_a_leftover() -> Gated {
    let gated = Gated::open(MemoryStore {
        remove_fails: true,
        ..MemoryStore::default()
    });
    gated.abandon("CANARY-leftover").await;
    assert!(
        store_has_value(&gated.store),
        "the removal failed, so the value is still there"
    );
    gated
}

#[tokio::test]
async fn a_retry_replaces_a_leftover_value_with_its_own() {
    let gated = with_a_leftover().await;
    gated.answer(save("retry-value")).await.unwrap();
    let values = gated.store.values();
    assert!(values.iter().any(|v| v.contains("retry-value")));
    assert!(!values.iter().any(|v| v.contains("CANARY-leftover")));
    assert!(gated.saved_ref().is_some());
}

#[tokio::test]
async fn a_decline_that_cannot_remove_a_leftover_is_not_recorded() {
    let gated = with_a_leftover().await;
    let declined = gated.answer(SecretRequestAnswer::Decline).await;
    assert_eq!(reason(declined), Reason::StoreFailed);
    assert_eq!(gated.ledger.status(), SecretRequestStatus::Pending);
    assert!(gated.saved_ref().is_none());
}

// Stage 1 fix-forward (P2s from final reviews 6 and 8, and v1 cases not ported before).

#[tokio::test]
async fn an_answer_being_recorded_becomes_usable_and_can_be_filed_once_confirmed() {
    let directory = temp_dir();
    let gated = Gated::open(MemoryStore {
        directory: Some(directory.path().to_owned()),
        ..MemoryStore::default()
    });
    let (ledger, service) = (&gated.ledger, &gated.service);
    ledger.inner.request.lock().unwrap().delivery = Some(SecretDelivery::File);
    ledger.hold_after_record.store(true, Ordering::SeqCst);
    let answering = gated.start(save("file-value-1"));
    until(|| ledger.status() == SecretRequestStatus::Saved).await;
    assert_eq!(
        reason(service.save_to_file(&thread(), &request_id()).await),
        Reason::RefUnavailable,
        "not filed before it is confirmed"
    );
    ledger.release_after_record.notify_one();
    answering.await.unwrap().unwrap();
    assert!(gated.saved_ref().is_some());
    let file = service
        .save_to_file(&thread(), &request_id())
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(file).unwrap(), "file-value-1");
}

#[tokio::test]
async fn a_decline_never_removes_a_confirmed_value() {
    let gated = Gated::open(MemoryStore::default());
    gated.answer(save("confirmed")).await.unwrap();
    // An inconsistent ledger view that shows the request open again.
    gated.ledger.inner.request.lock().unwrap().status = SecretRequestStatus::Pending;
    let declined = gated.answer(SecretRequestAnswer::Decline).await;
    assert_eq!(reason(declined), Reason::AlreadyAnswered);
    assert!(gated.saved_ref().is_some());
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
    let (h, secret_ref) = Harness::answered(login_options(), test_login()).await;
    let in_flight = |h: &Harness| {
        h.store
            .values()
            .iter()
            .any(|v| v.contains("\"loginInFlight\":true"))
    };
    // A live fill: the sweep leaves its reservation alone.
    let fill = HeldFill::start(&h, Fill::Login, &secret_ref, LoginDelivery::None).await;
    assert!(in_flight(&h));
    let _ = h.service.sweep();
    assert!(in_flight(&h), "a live reservation survives the sweep");
    assert_eq!(fill.finish().await, Ok(LoginDelivery::None));
    assert!(h.saved_ref().is_some(), "no delivery: the login stays");
    // What a process that ended mid-fill leaves: an in-flight envelope no fill holds.
    let name = store_name(&secret_ref);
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

/// v1 SecretRequestsCard.test.ts:253 "a reserved card cannot be used concurrently" and
/// SecretRequestsAuthenticator.test.ts:137 "reserves code while a fill is in flight and releases it
/// after no delivery".
#[tokio::test]
async fn a_held_fill_reserves_a_card_or_a_code_and_releases_it_after_no_delivery() {
    use LoginDelivery::{Complete, None as Nothing};
    let card = || (card_options(), card_answer("003"));
    let code = (login_options(), login_with_key());
    for (case, how, (options, answer), delivery) in [
        ("card, delivered", Fill::Card, card(), Complete),
        ("card, nothing delivered", Fill::Card, card(), Nothing),
        ("code, nothing delivered", Fill::Code, code, Nothing),
    ] {
        let (h, secret_ref) = Harness::answered(options, answer).await;
        let first = HeldFill::start(&h, how, &secret_ref, delivery).await;
        let second = h.fill(how, &secret_ref, Complete).await;
        assert_eq!(second, Err(Reason::RefUnavailable), "{case}");
        assert_eq!(first.finish().await, Ok(delivery), "{case}");
        if delivery == Nothing {
            let released = h.fill(how, &secret_ref, Complete).await;
            assert_eq!(released, Ok(Complete), "{case}");
        }
    }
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
async fn a_device_fill_holds_a_plain_ref_and_puts_it_back_when_nothing_was_delivered() {
    let (h, secret_ref) = Harness::answered(Options::default(), save("test-password")).await;
    let me = thread();
    let (service, held, me_ref) = (&h.service, &secret_ref, &me);
    let delivered = service
        .use_device_secret(&secret_ref, &me, |value| async move {
            assert_eq!(value.expose(), "test-password");
            let other = service
                .consume_for_device_if(held, me_ref, device_value)
                .await;
            assert_eq!(use_reason(other), Reason::RefUnavailable);
            Ok::<_, ()>(LoginDelivery::None)
        })
        .await
        .unwrap();
    assert_eq!(delivered, LoginDelivery::None);
    assert_eq!(
        h.fill(Fill::Device, &secret_ref, LoginDelivery::Uncertain)
            .await,
        Ok(LoginDelivery::Uncertain)
    );
    assert!(h.store.values().is_empty());
}

#[test]
fn app_login_debug_never_shows_a_value() {
    let zs = ZeroizingString::new("CANARY-ZEROIZE-9876");
    assert!(!format!("{zs:?}").contains("CANARY-ZEROIZE-9876"));
    let login_pair = AppLoginSecret {
        username: ZeroizingString::new("alice@example.test"),
        password: ZeroizingString::new("CANARY-PASS-1234"),
    };
    assert!(!format!("{login_pair:?}").contains("CANARY-PASS-1234"));
    assert!(!format!("{login_pair:?}").contains("alice@example.test"));
}

#[tokio::test]
async fn app_secret_and_app_login_enforce_scope_and_refund() {
    let me = thread();

    // Unbound plain secret: refund on None, spend on Complete.
    let (plain, plain_ref) = Harness::answered(Options::default(), save("CANARY-APP-SECRET")).await;
    for (delivery, left) in [(LoginDelivery::None, 1), (LoginDelivery::Complete, 0)] {
        let used = plain
            .service
            .use_app_secret(&plain_ref, &me, Some("com.example.notes"), |v| async move {
                assert_eq!(v.expose(), "CANARY-APP-SECRET");
                Ok::<_, ()>(delivery)
            })
            .await
            .unwrap();
        assert_eq!(used, delivery);
        assert_eq!(plain.store.values().len(), left, "{delivery:?}");
    }

    // App-scoped plain secret: refuses mismatched bundleId, succeeds on matching bundleId.
    let options = Options {
        site_origin: Some("app:com.example.mail"),
        ..Options::default()
    };
    let (scoped, scoped_ref) = Harness::answered(options, save("CANARY-SCOPED-APP")).await;
    let other_app = Fill::AppSecret("com.other.app");
    assert_eq!(
        scoped
            .fill(other_app, &scoped_ref, LoginDelivery::Complete)
            .await,
        Err(Reason::OriginMismatch)
    );
    assert_eq!(scoped.store.values().len(), 1);
    let used = scoped
        .service
        .use_app_secret(&scoped_ref, &me, Some("COM.EXAMPLE.MAIL"), |v| async move {
            assert_eq!(v.expose(), "CANARY-SCOPED-APP");
            Ok::<_, ()>(LoginDelivery::Complete)
        })
        .await
        .unwrap();
    assert_eq!(used, LoginDelivery::Complete);

    // Unbound native login: refunds on None, spends on Partial.
    let options = Options {
        kind: Some(SecretRequestKind::Login),
        ..Options::default()
    };
    let answer = login("native-user", "CANARY-NATIVE-PASS", None);
    let (native, native_ref) = Harness::answered(options, answer).await;
    // Plain use_app_secret rejects login ref with LoginRef without spending it.
    let as_secret = Fill::AppSecret("com.example.mail");
    assert_eq!(
        native
            .fill(as_secret, &native_ref, LoginDelivery::Complete)
            .await,
        Err(Reason::LoginRef)
    );
    assert_eq!(native.store.values().len(), 1);
    let refunded = native
        .service
        .use_app_login(&native_ref, &me, Some("com.example.mail"), |l| async move {
            assert_eq!(l.username.as_str(), "native-user");
            assert_eq!(l.password.as_str(), "CANARY-NATIVE-PASS");
            Ok::<_, ()>(LoginDelivery::None)
        })
        .await
        .unwrap();
    assert_eq!(refunded, LoginDelivery::None);
    assert_eq!(native.store.values().len(), 1);
    let as_login = Fill::AppLogin("com.example.mail");
    assert_eq!(
        native
            .fill(as_login, &native_ref, LoginDelivery::Partial)
            .await,
        Ok(LoginDelivery::Partial)
    );
    assert!(native.store.values().is_empty());
}

#[tokio::test]
async fn consume_provider_auth_secret_enforces_code_kind_and_restores_on_validation_error() {
    let me = thread();
    let accept = |v: &str| Ok::<_, &str>(v.to_owned());

    // Generic Secret request (e.g. API key): allowed when require_code_kind=false,
    // refused when require_code_kind=true (remote Pen 2 boundary).
    let api_key = "sk-live-secret-api-key-1234";
    let (secret_h, secret_ref) = Harness::answered(Options::default(), save(api_key)).await;
    let refused = secret_h
        .service
        .consume_provider_auth_secret_if(&secret_ref, &me, true, accept)
        .await;
    assert_eq!(use_reason(refused), Reason::AnswerMismatch);
    // Ref must remain intact after kind rejection so local callers can still use it.
    assert_eq!(secret_h.store.values().len(), 1);
    let local_val = secret_h
        .service
        .consume_provider_auth_secret_if(&secret_ref, &me, false, accept)
        .await
        .unwrap();
    assert_eq!(local_val, api_key);
    assert!(secret_h.store.values().is_empty());

    // Code request: accepted when require_code_kind=true; if validate fails, ref is restored.
    let options = Options {
        kind: Some(SecretRequestKind::Code),
        ..Options::default()
    };
    let (code_h, code_ref) = Harness::answered(options, save("4/0A-oauth-code-value")).await;
    let err = code_h
        .service
        .consume_provider_auth_secret_if(&code_ref, &me, true, |_| Err::<String, &str>("bad_code"))
        .await
        .unwrap_err();
    assert!(matches!(err, UseError::Fill("bad_code")));
    assert_eq!(code_h.store.values().len(), 1);
    let ok_val = code_h
        .service
        .consume_provider_auth_secret_if(&code_ref, &me, true, accept)
        .await
        .unwrap();
    assert_eq!(ok_val, "4/0A-oauth-code-value");
    assert!(code_h.store.values().is_empty());

    // Login / origin-bound refs are always refused for provider auth.
    let (login_h, login_ref) = Harness::answered(login_options(), test_login()).await;
    let refused = login_h
        .service
        .consume_provider_auth_secret_if(&login_ref, &me, false, accept)
        .await;
    assert_eq!(use_reason(refused), Reason::LoginRef);
    assert_eq!(login_h.store.values().len(), 1);
}
