//! Canary for the `secrets` host module (PRD `secrets.md` done criterion 2, lane P3-V).
//!
//! Its own test binary: tracing caches per-callsite interest process-wide, so a log capture shares
//! no process with tests that run without a subscriber.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::{
    RequestId, SecretDelivery, SecretReference, SecretRequest, SecretRequestAnswer,
    SecretRequestAnswerInput, SecretRequestKind, SecretRequestStatus, ThreadId,
};
use goat2_host::secrets::{
    FileSecretStore, FillTarget, LedgerError, LedgerRequest, LoginDelivery, ReferenceReader,
    SecretRef, SecretRequestLedger, SecretRequests, SecretValue,
};

const SCOPE: &str = "project-1";
const ORIGIN: &str = "https://example.com";
const START: i64 = 1_800_000_000_000;

fn thread() -> ThreadId {
    "thread-orchestrator".into()
}
fn request_id() -> RequestId {
    "turn-item:secret-request:1".into()
}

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
            return Err(LedgerError("unavailable".into()));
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

struct QueueReader(Mutex<VecDeque<Result<&'static str, ()>>>);

#[async_trait]
impl ReferenceReader for QueueReader {
    async fn read(&self, _reference: &SecretReference) -> Result<SecretValue, ()> {
        let next = self.0.lock().unwrap().pop_front().unwrap_or(Err(()));
        next.map(SecretValue::new)
    }
}

fn reader(values: Vec<Result<&'static str, ()>>) -> Arc<dyn ReferenceReader> {
    Arc::new(QueueReader(Mutex::new(VecDeque::from(values))))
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

fn temp_dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

// Canary (PRD secrets.md done criterion 2): run every path with marker values and look for them
// everywhere a value could leak from this module: what the thread records (goat.jsonl and the
// model's view of the request), log and span output at every level, error texts and Debug, the
// refs and deliveries a tool hands the model, and the files left on disk.

/// Captures everything the tracing subscriber writes.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Captured;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

const MARKERS: [&str; 9] = [
    "CANARY-secret-7f3a",
    "CANARY-user-19c2",
    "CANARY-pass-b44e",
    "4000056655665556",
    "CANARY-holder-0d1e",
    "CANARYTOTPSEEDAAAA",
    "CANARY-ref-value-5e5e",
    "CANARY-file-value-aa01",
    "CANARY-code-9911",
];

/// The card's security code. Only four digits, so it is matched as a token of its own: no letter
/// or digit on either side. A plain substring check failed about once in a few hundred runs on a
/// secret ref, whose 32 random hex characters contain any given 4-digit run with p ~ 0.0005 (lane G
/// report 2026-12-01, "secret-ref:611102dc..."); refs, timestamps, uuids and temp names are always
/// joined to other letters or digits, while a leaked code stands alone (cvc: "9862", 9862).
const CVC: &str = "9862";

fn cvc_token() -> regex::Regex {
    regex::Regex::new(&format!("(^|[^0-9A-Za-z]){CVC}([^0-9A-Za-z]|$)")).unwrap()
}

/// Up to 40 characters on each side of the match, so a failure names its place without printing
/// a whole channel.
fn excerpt(text: &str, at: std::ops::Range<usize>) -> String {
    let floor = |mut i: usize| {
        while !text.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let start = floor(at.start.saturating_sub(40));
    let end = floor((at.end + 40).min(text.len()));
    format!("...{}...", &text[start..end])
}

fn assert_no_cvc(what: &str, text: &str) {
    if let Some(found) = cvc_token().find(text) {
        panic!(
            "{what} leaked the card security code near: {}",
            excerpt(text, found.range())
        );
    }
}

// The check itself: a ref whose hex happens to contain the digits is not a leak; the code
// standing alone, as a Debug field or in prose, is.
#[test]
fn the_security_code_check_ignores_random_ids_and_catches_the_code() {
    let token = cvc_token();
    for not_a_leak in [
        "secret-ref:611102dc9862ab31f0e7d4c5b6a79812",
        "id 29862 and 98621",
        "2026-12-01T09:86:20.9862114Z",
        "/tmp/.tmpA9862z/file",
    ] {
        assert!(!token.is_match(not_a_leak), "{not_a_leak}");
    }
    for leak in ["cvc: \"9862\"", "code 9862 used", "9862", "[9862]"] {
        assert!(token.is_match(leak), "{leak}");
    }
}

fn assert_clean(what: &str, text: &str) {
    for marker in MARKERS {
        assert!(!text.contains(marker), "{what} leaked {marker}: {text}");
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn canary_values_never_reach_the_thread_logs_errors_or_disk() {
    let captured = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(captured.clone())
        .with_max_level(tracing::Level::TRACE)
        .with_span_events(tracing_subscriber::fmt::format::FmtSpan::FULL)
        .with_ansi(false)
        .finish();
    tracing::subscriber::set_global_default(subscriber)
        .expect("the only subscriber in this binary");

    let directory = temp_dir();
    let data = directory.path().join("secrets");
    let mut seen: Vec<String> = Vec::new();
    let mut recorded: Vec<SecretRequest> = Vec::new();
    let me = thread();

    // One harness per request kind, each on a real file store.
    let run = |kind: SecretRequestKind,
               site: Option<&'static str>,
               delivery: Option<SecretDelivery>,
               reader: Option<Arc<dyn ReferenceReader>>| {
        let store = Arc::new(FileSecretStore::open(&data).unwrap());
        let ledger = Arc::new(FakeLedger {
            request: Mutex::new(SecretRequest {
                request_id: request_id(),
                kind,
                label: "Sign in".into(),
                reason: "Needed to sign in.".into(),
                placeholder: None,
                delivery,
                status: SecretRequestStatus::Pending,
                site_origin: site.map(Into::into),
                requested_by: thread(),
                device: None,
            }),
            asker_active: true,
            recorded: Mutex::new(Vec::new()),
            failed_records: AtomicUsize::new(0),
            closed_first: false,
        });
        let service =
            SecretRequests::new(store, ledger.clone(), reader, Arc::new(|| START)).unwrap();
        (service, ledger)
    };
    let input = |answer: SecretRequestAnswer| SecretRequestAnswerInput {
        thread_id: thread(),
        request_id: request_id(),
        answer,
    };

    // A one-line secret: refused answers, a save, wrong and right consumers.
    let (service, ledger) = run(SecretRequestKind::Secret, Some(ORIGIN), None, None);
    seen.push(format!("{:?}", input(save(MARKERS[0]))));
    for answer in [login(MARKERS[1], MARKERS[2], None), save("ab"), reference()] {
        let error = service.answer(input(answer)).await.unwrap_err();
        seen.push(format!("{error} {error:?}"));
    }
    service.answer(input(save(MARKERS[0]))).await.unwrap();
    let secret_ref = service.saved_ref(&me, &request_id()).unwrap();
    seen.push(secret_ref.to_string());
    for error in [
        service.consume(&secret_ref, SCOPE).unwrap_err(),
        service
            .consume_for_origin(&secret_ref, &me, "https://evil.example")
            .await
            .unwrap_err(),
    ] {
        seen.push(format!("{error} {error:?}"));
    }
    let value = service
        .consume_for_origin(&secret_ref, &me, ORIGIN)
        .await
        .unwrap();
    assert_eq!(value.expose(), MARKERS[0]);
    seen.push(format!("{value:?}"));
    let error = service
        .consume_for_origin(&secret_ref, &me, ORIGIN)
        .await
        .unwrap_err();
    seen.push(format!("{error} {error:?}"));
    recorded.extend(ledger.recorded.lock().unwrap().clone());
    drop(service);

    // A login with an authenticator key, filled and then its codes.
    let (service, ledger) = run(SecretRequestKind::Login, Some(ORIGIN), None, None);
    service
        .answer(input(login(MARKERS[1], MARKERS[2], Some(MARKERS[5]))))
        .await
        .unwrap();
    let secret_ref = service.saved_ref(&me, &request_id()).unwrap();
    let error = service
        .consume_for_origin(&secret_ref, &me, ORIGIN)
        .await
        .unwrap_err();
    seen.push(format!("{error} {error:?}"));
    let delivered = service
        .use_login(target(&secret_ref, &me, ORIGIN), |item| {
            seen.push(format!("{item:?}"));
            assert_eq!(
                (item.username.as_str(), item.password.as_str()),
                (MARKERS[1], MARKERS[2])
            );
            done(LoginDelivery::Complete)
        })
        .await
        .unwrap();
    seen.push(format!("{delivered:?}"));
    for _ in 0..4 {
        match service
            .use_one_time_code(target(&secret_ref, &me, ORIGIN), |setup| {
                seen.push(format!("{setup:?}"));
                done(LoginDelivery::Complete)
            })
            .await
        {
            Ok(delivery) => seen.push(format!("{delivery:?}")),
            Err(error) => seen.push(format!("{error:?}")),
        }
    }
    recorded.extend(ledger.recorded.lock().unwrap().clone());
    drop(service);

    // A fill that fails with the value itself as its error (review finding): reached before the
    // item is spent, and its Debug must not show it.
    let (service, ledger) = run(SecretRequestKind::Login, Some(ORIGIN), None, None);
    service
        .answer(input(login(MARKERS[1], MARKERS[2], None)))
        .await
        .unwrap();
    let secret_ref = service.saved_ref(&me, &request_id()).unwrap();
    let mut reached = false;
    let failed = service
        .use_login(target(&secret_ref, &me, ORIGIN), |item| {
            reached = true;
            async move { Err::<LoginDelivery, _>(format!("{}{}", item.username, item.password)) }
        })
        .await
        .unwrap_err();
    assert!(reached, "the failing fill ran");
    seen.push(format!("{failed:?} {failed:#?}"));
    recorded.extend(ledger.recorded.lock().unwrap().clone());
    drop(service);

    // A card.
    let (service, ledger) = run(SecretRequestKind::Card, Some(ORIGIN), None, None);
    let card = SecretRequestAnswer::SaveCard {
        number: MARKERS[3].into(),
        expiry_month: "12".into(),
        expiry_year: "2031".into(),
        cvc: CVC.into(),
        name: MARKERS[4].into(),
    };
    seen.push(format!("{card:?}"));
    service.answer(input(card)).await.unwrap();
    let secret_ref = service.saved_ref(&me, &request_id()).unwrap();
    for error in [
        service.consume(&secret_ref, SCOPE).unwrap_err(),
        service
            .consume_for_origin(&secret_ref, &me, ORIGIN)
            .await
            .unwrap_err(),
    ] {
        seen.push(format!("{error} {error:?}"));
    }
    service
        .use_card(target(&secret_ref, &me, ORIGIN), |card| {
            seen.push(format!("{card:?}"));
            done(LoginDelivery::Complete)
        })
        .await
        .unwrap();
    recorded.extend(ledger.recorded.lock().unwrap().clone());
    drop(service);

    // A password-manager reference and a one-time code.
    let (service, ledger) = run(
        SecretRequestKind::Code,
        Some(ORIGIN),
        None,
        Some(reader(vec![Ok(MARKERS[6])])),
    );
    service.answer(input(reference())).await.unwrap();
    let secret_ref = service.saved_ref(&me, &request_id()).unwrap();
    let value = service
        .consume_for_origin(&secret_ref, &me, ORIGIN)
        .await
        .unwrap();
    assert_eq!(value.expose(), MARKERS[6]);
    recorded.extend(ledger.recorded.lock().unwrap().clone());
    drop(service);
    let (service, ledger) = run(SecretRequestKind::Code, Some(ORIGIN), None, None);
    service.answer(input(save(MARKERS[8]))).await.unwrap();
    let secret_ref = service.saved_ref(&me, &request_id()).unwrap();
    service
        .consume_for_origin(&secret_ref, &me, ORIGIN)
        .await
        .unwrap();
    recorded.extend(ledger.recorded.lock().unwrap().clone());
    drop(service);

    // A shell file request: the value is meant to reach this file and nowhere else.
    let (service, ledger) = run(
        SecretRequestKind::Secret,
        None,
        Some(SecretDelivery::File),
        None,
    );
    service.answer(input(save(MARKERS[7]))).await.unwrap();
    let file = service.save_to_file(&me, &request_id()).await.unwrap();
    seen.push(file.display().to_string());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), MARKERS[7]);
    std::fs::remove_file(&file).unwrap();
    recorded.extend(ledger.recorded.lock().unwrap().clone());
    seen.push(format!("{service:?}"));
    drop(service);

    assert!(recorded.len() >= 6, "every save was recorded: {recorded:?}");
    assert_clean("thread records", &serde_json::to_string(&recorded).unwrap());
    assert_clean("thread records (Debug)", &format!("{recorded:?}"));
    assert_no_cvc("thread records", &serde_json::to_string(&recorded).unwrap());
    let logs = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    assert!(
        logs.contains("SecretRequests.answer"),
        "spans were captured: {logs}"
    );
    assert_clean("logs", &logs);
    assert!(
        !logs.to_lowercase().contains("cvc"),
        "logs named the card security code: {logs}"
    );
    // The value itself, as a token of its own (timestamps carry longer digit runs).
    assert_no_cvc("logs", &logs);
    for text in &seen {
        assert_clean("model-facing or Debug text", text);
    }
    for text in &seen {
        assert_no_cvc("model-facing or Debug text", text);
    }
    // Every value was used once, so nothing readable is left at rest.
    let mut files = Vec::new();
    walk(directory.path(), &mut files);
    for path in files {
        let bytes = std::fs::read(&path).unwrap();
        assert_clean(
            &path.display().to_string(),
            &String::from_utf8_lossy(&bytes),
        );
        assert_no_cvc(
            &path.display().to_string(),
            &String::from_utf8_lossy(&bytes),
        );
    }
}
