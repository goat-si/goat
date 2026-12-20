use super::*;
use std::collections::VecDeque;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::AtomicUsize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};

const NODE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";

/// One request as the peer read it.
#[derive(Debug, Clone)]
struct Seen {
    head: String,
    body: Vec<u8>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<String> {
        self.head.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case(name)
                .then(|| v.trim().to_owned())
        })
    }
}

async fn read_request(r: &mut BufReader<tokio::io::ReadHalf<DuplexStream>>) -> Option<Seen> {
    let mut head = String::new();
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        if line == "\r\n" {
            break;
        }
        head.push_str(&line);
    }
    let len = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await.ok()?;
    Some(Seen { head, body })
}

/// What the peer does with one request.
enum Reply {
    /// Answer with a status and a JSON body.
    Answer(u16, Vec<u8>),
    /// Never answer (the request hangs).
    Hang,
    /// Drop the stream.
    Drop,
}

fn answer(status: u16, body: &str) -> Reply {
    Reply::Answer(status, body.as_bytes().to_vec())
}

/// A pairing stream whose far end answers each request with the next scripted reply and records what it read.
async fn scripted(replies: Vec<Reply>) -> (ServicePair, Arc<StdMutex<Vec<Seen>>>) {
    let (near, far) = tokio::io::duplex(1 << 20);
    let seen = Arc::new(StdMutex::new(Vec::new()));
    let seen_t = Arc::clone(&seen);
    tokio::spawn(async move {
        let (rd, mut wr) = tokio::io::split(far);
        let mut rd = BufReader::new(rd);
        let mut replies: VecDeque<Reply> = replies.into();
        while let Some(req) = read_request(&mut rd).await {
            seen_t.lock().unwrap().push(req);
            match replies.pop_front() {
                Some(Reply::Answer(status, body)) => {
                    let reason = match status {
                        200 => "OK",
                        202 => "Accepted",
                        204 => "No Content",
                        409 => "Conflict",
                        _ => "Other",
                    };
                    let head = if status == 204 {
                        format!("HTTP/1.1 {status} {reason}\r\n\r\n")
                    } else {
                        format!(
                            "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\n\r\n",
                            body.len()
                        )
                    };
                    if wr.write_all(head.as_bytes()).await.is_err()
                        || wr.write_all(&body).await.is_err()
                    {
                        return;
                    }
                }
                Some(Reply::Hang) => std::future::pending::<()>().await,
                Some(Reply::Drop) | None => return,
            }
        }
    });
    let pair = ServicePair::over_io(near, NODE, [7u8; 32])
        .await
        .expect("pairing handle");
    (pair, seen)
}

const PAIRED: &str = r#"{"deviceId":"dev-1","environmentId":"env-1","label":"Studio"}"#;

#[tokio::test]
async fn requests_go_one_at_a_time_shaped_like_go() {
    let (pair, seen) = scripted(vec![answer(202, ""), answer(204, ""), answer(200, PAIRED)]).await;
    let body = PairRequestBody::new("Jun's iPhone", "iOS", "1.2.3", None);
    assert_eq!(
        pair.submit(&body).await.expect("submit"),
        PairAnswer::Accepted
    );
    assert_eq!(pair.poll().await.expect("poll"), PairAnswer::Waiting);
    assert_eq!(
        pair.poll().await.expect("poll"),
        PairAnswer::Paired {
            device_id: "dev-1".into(),
            environment_id: "env-1".into(),
            label: "Studio".into()
        }
    );
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3);
    assert!(
        seen[0].head.starts_with("POST /api/pen/pair HTTP/1.1\r\n"),
        "{}",
        seen[0].head
    );
    assert_eq!(seen[0].header("host").as_deref(), Some(NODE));
    assert_eq!(
        seen[0].header("content-type").as_deref(),
        Some("application/json")
    );
    assert_eq!(
        String::from_utf8(seen[0].body.clone()).unwrap(),
        r#"{"name":"Jun's iPhone","platform":"ios","appVersion":"1.2.3"}"#
    );
    assert!(
        seen[1]
            .head
            .starts_with("GET /api/pen/pair/result HTTP/1.1\r\n"),
        "{}",
        seen[1].head
    );
    assert_eq!(
        seen[1].header("content-length"),
        None,
        "an empty GET body is sent as none"
    );
    assert!(seen[1].body.is_empty());
    assert_eq!(pair.code(), pair_code(&pair_sas(&[7u8; 32])));
    assert_eq!(pair.sas_b64(), encode_b64url(&pair_sas(&[7u8; 32])));
}

#[tokio::test]
async fn an_empty_post_says_its_length_is_zero() {
    let (pair, seen) = scripted(vec![answer(204, "")]).await;
    let r = pair
        .request(PairMethod::Post, "/x", "", Duration::from_secs(5))
        .await
        .expect("answer");
    assert_eq!(r.status, 204);
    assert_eq!(
        seen.lock().unwrap()[0].header("content-length").as_deref(),
        Some("0")
    );
}

#[tokio::test]
async fn an_answer_of_8_mib_is_read_and_one_byte_more_closes_the_stream() {
    let (pair, _seen) = scripted(vec![
        Reply::Answer(200, vec![b'a'; MAX_PAIR_MESSAGE_BYTES]),
        Reply::Answer(200, vec![b'a'; MAX_PAIR_MESSAGE_BYTES + 1]),
    ])
    .await;
    let full = pair
        .request(PairMethod::Get, "/big", "", Duration::from_secs(30))
        .await
        .expect("an 8 MiB answer is read whole");
    assert_eq!(full.body.len(), MAX_PAIR_MESSAGE_BYTES);
    let over = pair
        .request(PairMethod::Get, "/bigger", "", Duration::from_secs(30))
        .await;
    assert!(
        matches!(over, Err(PairingError::ResponseTooLarge)),
        "{over:?}"
    );
    assert!(pair.is_closed(), "an oversized answer closes the stream");
    let after = pair
        .request(PairMethod::Get, "/x", "", Duration::from_secs(5))
        .await;
    assert!(matches!(after, Err(PairingError::Closed)), "{after:?}");
}

#[tokio::test]
async fn a_deadline_closes_the_stream() {
    let (pair, _seen) = scripted(vec![Reply::Hang]).await;
    // The deadline is the outcome under test: it can only fire late, never early.
    let r = pair
        .request(PairMethod::Get, "/slow", "", Duration::from_millis(50))
        .await;
    assert!(matches!(r, Err(PairingError::Timeout)), "{r:?}");
    assert!(pair.is_closed());
    let after = pair
        .request(PairMethod::Get, "/x", "", Duration::from_secs(5))
        .await;
    assert!(matches!(after, Err(PairingError::Closed)), "{after:?}");
}

#[tokio::test]
async fn close_fails_a_request_in_flight() {
    let (pair, seen) = scripted(vec![Reply::Hang]).await;
    let pair = Arc::new(pair);
    let p = Arc::clone(&pair);
    let task = tokio::spawn(async move {
        p.request(PairMethod::Get, "/held", "", Duration::from_secs(60))
            .await
    });
    // The request reached the peer before the close.
    for _ in 0..10_000 {
        if !seen.lock().unwrap().is_empty() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(seen.lock().unwrap().len(), 1);
    pair.close();
    let r = task.await.expect("join");
    assert!(matches!(r, Err(PairingError::Closed)), "{r:?}");
}

#[tokio::test]
async fn a_stream_that_breaks_fails_the_request() {
    let (pair, _seen) = scripted(vec![Reply::Drop]).await;
    let r = pair
        .request(PairMethod::Get, "/x", "", Duration::from_secs(5))
        .await;
    assert!(matches!(r, Err(PairingError::Http(_))), "{r:?}");
    assert!(pair.is_closed());
}

#[tokio::test]
async fn methods_paths_and_timeouts_follow_go() {
    assert_eq!(PairMethod::parse("GET").unwrap(), PairMethod::Get);
    assert_eq!(PairMethod::parse("POST").unwrap(), PairMethod::Post);
    assert!(matches!(
        PairMethod::parse("PUT"),
        Err(PairingError::InvalidMethod)
    ));
    assert!(matches!(
        PairMethod::parse("get"),
        Err(PairingError::InvalidMethod)
    ));
    let (pair, seen) = scripted(vec![]).await;
    for path in ["", "x", "//evil", "http://host/x"] {
        let r = pair
            .request(PairMethod::Get, path, "", Duration::from_secs(1))
            .await;
        assert!(matches!(r, Err(PairingError::InvalidPath)), "{path}: {r:?}");
    }
    let r = pair
        .request(PairMethod::Get, "/x", "", Duration::ZERO)
        .await;
    assert!(matches!(r, Err(PairingError::InvalidTimeout)), "{r:?}");
    assert!(
        seen.lock().unwrap().is_empty(),
        "nothing invalid reached the stream"
    );
    assert!(!pair.is_closed());
}

fn resp(status: u16, body: &str) -> PairHttpResponse {
    PairHttpResponse {
        status,
        body: Zeroizing::new(body.as_bytes().to_vec()),
    }
}

#[test]
fn answers_are_classified_like_pen_pairing_ts() {
    assert_eq!(
        classify_pair_response(&resp(202, "")).unwrap(),
        PairAnswer::Accepted
    );
    assert_eq!(
        classify_pair_response(&resp(204, "")).unwrap(),
        PairAnswer::Waiting
    );
    for known in KNOWN_REFUSALS {
        assert_eq!(
            classify_pair_response(&resp(409, &format!(r#"{{"reason":"{known}"}}"#))).unwrap(),
            PairAnswer::Refused {
                reason: known.into()
            }
        );
    }
    assert_eq!(
        classify_pair_response(&resp(409, r#"{"reason":"<script>anything the host says"}"#))
            .unwrap(),
        PairAnswer::Refused {
            reason: REFUSED_PAIRING.into()
        }
    );
    for bad in ["", "null", "[]", r#"{"reason":1}"#, r#"{}"#] {
        assert!(
            matches!(
                classify_pair_response(&resp(409, bad)),
                Err(PairingError::InvalidRefusal)
            ),
            "{bad}"
        );
    }
    assert!(matches!(
        classify_pair_response(&resp(200, PAIRED)),
        Ok(PairAnswer::Paired { .. })
    ));
    for bad in [
        "",
        "[]",
        r#"{"deviceId":"","environmentId":"e","label":"l"}"#,
        r#"{"deviceId":"d","environmentId":"","label":"l"}"#,
        r#"{"deviceId":"d","environmentId":"e","label":"  "}"#,
        r#"{"deviceId":"d","environmentId":"e"}"#,
        r#"{"deviceId":1,"environmentId":"e","label":"l"}"#,
    ] {
        assert!(
            matches!(
                classify_pair_response(&resp(200, bad)),
                Err(PairingError::InvalidResponse)
            ),
            "{bad}"
        );
    }
    assert!(matches!(
        classify_pair_response(&resp(500, "")),
        Err(PairingError::UnexpectedStatus(500))
    ));
}

#[test]
fn the_device_name_and_platform_are_what_the_host_accepts() {
    let b = PairRequestBody::new("  a\u{7}b\u{2028}c  ", "Android", "1", Some("old".into()));
    assert_eq!(b.name, "a b c");
    assert_eq!(b.platform, "android");
    assert_eq!(
        serde_json::to_string(&b).unwrap(),
        r#"{"name":"a b c","platform":"android","appVersion":"1","replacesDeviceId":"old"}"#
    );
    assert_eq!(PairRequestBody::new("   ", "ios", "1", None).name, "Phone");
    let long: String = "é".repeat(70);
    assert_eq!(
        PairRequestBody::new(&long, "ios", "1", None)
            .name
            .chars()
            .count(),
        64
    );
    for bad in ["", "Bad Platform", "-ios", "ios!", &"a".repeat(33)] {
        assert_eq!(
            PairRequestBody::new("p", bad, "1", None).platform,
            "unknown",
            "{bad}"
        );
    }
    assert_eq!(
        PairRequestBody::new("p", "a.b_c-9", "1", None).platform,
        "a.b_c-9"
    );
}

#[derive(Default)]
struct Hooks {
    mark: Option<bool>,
    owner: VecDeque<bool>,
    marked: usize,
    owner_checks: usize,
    code: Option<String>,
    cancel_after_marks: Option<usize>,
    cancel_now: bool,
}

impl PairHooks for Hooks {
    async fn mark_post_202(&mut self) -> bool {
        self.marked += 1;
        self.mark.unwrap_or(true)
    }
    fn show_code(&mut self, code: &str) {
        self.code = Some(code.to_owned());
    }
    async fn still_owner(&mut self) -> bool {
        self.owner_checks += 1;
        if self
            .cancel_after_marks
            .is_some_and(|n| self.owner_checks >= n)
        {
            self.cancel_now = true;
        }
        self.owner.pop_front().unwrap_or(true)
    }
    fn canceled(&self) -> bool {
        self.cancel_now
    }
}

fn body() -> PairRequestBody {
    PairRequestBody::new("Phone", "ios", "1", None)
}

#[tokio::test]
async fn a_202_then_long_polls_until_the_200() {
    let (pair, seen) = scripted(vec![
        answer(202, ""),
        answer(204, ""),
        answer(204, ""),
        answer(200, PAIRED),
    ])
    .await;
    let mut hooks = Hooks::default();
    let out = run_pair_exchange(&pair, &body(), &mut hooks).await;
    assert_eq!(
        out,
        PairExchange::Paired {
            device_id: "dev-1".into(),
            environment_id: "env-1".into(),
            label: "Studio".into()
        }
    );
    assert_eq!(hooks.marked, 1);
    assert_eq!(hooks.owner_checks, 2);
    assert_eq!(hooks.code.as_deref(), Some(pair.code()));
    assert_eq!(seen.lock().unwrap().len(), 4);
    assert!(pair.is_closed(), "the exchange closes its stream");
}

#[tokio::test]
async fn a_refusal_before_or_after_the_202_is_a_refusal() {
    let (pair, _) = scripted(vec![answer(409, r#"{"reason":"declined"}"#)]).await;
    let mut hooks = Hooks::default();
    assert_eq!(
        run_pair_exchange(&pair, &body(), &mut hooks).await,
        PairExchange::Refused {
            reason: "declined".into()
        }
    );
    assert_eq!(hooks.marked, 0, "no marker before a 202");
    let (pair, _) = scripted(vec![
        answer(202, ""),
        answer(409, r#"{"reason":"mismatch"}"#),
    ])
    .await;
    assert_eq!(
        run_pair_exchange(&pair, &body(), &mut Hooks::default()).await,
        PairExchange::Refused {
            reason: "mismatch".into()
        }
    );
}

#[tokio::test]
async fn anything_but_a_202_first_is_not_paired() {
    let (pair, _) = scripted(vec![answer(204, "")]).await;
    assert_eq!(
        run_pair_exchange(&pair, &body(), &mut Hooks::default()).await,
        PairExchange::NotPaired {
            reason: "unexpected answer 204".into()
        }
    );
    let (pair, _) = scripted(vec![Reply::Drop]).await;
    assert_eq!(
        run_pair_exchange(&pair, &body(), &mut Hooks::default()).await,
        PairExchange::NotPaired {
            reason: "the pairing stream closed before the server answered".into()
        }
    );
}

#[tokio::test]
async fn a_stream_lost_after_the_202_needs_checking() {
    let (pair, _) = scripted(vec![answer(202, ""), answer(204, ""), Reply::Drop]).await;
    let mut hooks = Hooks::default();
    assert_eq!(
        run_pair_exchange(&pair, &body(), &mut hooks).await,
        PairExchange::NeedsChecking
    );
    assert_eq!(hooks.marked, 1);
    let (pair, _) = scripted(vec![answer(202, ""), answer(200, r#"{"deviceId":""}"#)]).await;
    assert_eq!(
        run_pair_exchange(&pair, &body(), &mut Hooks::default()).await,
        PairExchange::NeedsChecking,
        "an unusable 200 after the marker is not an outcome"
    );
}

#[tokio::test]
async fn a_discard_or_a_newer_attempt_supersedes() {
    let (pair, _) = scripted(vec![answer(202, "")]).await;
    let mut hooks = Hooks {
        mark: Some(false),
        ..Default::default()
    };
    assert_eq!(
        run_pair_exchange(&pair, &body(), &mut hooks).await,
        PairExchange::Superseded
    );
    assert!(hooks.code.is_none(), "no code without the marker");
    let (pair, _) = scripted(vec![answer(202, ""), answer(204, "")]).await;
    let mut hooks = Hooks {
        owner: VecDeque::from([false]),
        ..Default::default()
    };
    assert_eq!(
        run_pair_exchange(&pair, &body(), &mut hooks).await,
        PairExchange::Superseded
    );
}

#[tokio::test]
async fn a_cancel_wins_over_a_200_that_arrives_after_it() {
    let (pair, _) = scripted(vec![answer(202, ""), answer(204, ""), answer(200, PAIRED)]).await;
    // The cancel lands while the 204 is being handled; the 200 that follows is not accepted.
    let mut hooks = Hooks {
        cancel_after_marks: Some(1),
        ..Default::default()
    };
    assert_eq!(
        run_pair_exchange(&pair, &body(), &mut hooks).await,
        PairExchange::Canceled
    );
}

// ---- Checking ----

/// A clock moved only by the test.
struct TestClock {
    now: StdMutex<Duration>,
    moved: Notify,
}

impl TestClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            now: StdMutex::new(Duration::ZERO),
            moved: Notify::new(),
        })
    }
    fn set(&self, at: Duration) {
        *self.now.lock().unwrap() = at;
        self.moved.notify_waiters();
    }
}

impl FailbackClock for Arc<TestClock> {
    fn now(&self) -> Duration {
        *self.now.lock().unwrap()
    }
    fn sleep_until(&self, at: Duration) -> crate::pen::failback::BoxFuture<()> {
        let me = Arc::clone(self);
        Box::pin(async move {
            loop {
                let moved = me.moved.notified();
                tokio::pin!(moved);
                moved.as_mut().enable();
                if *me.now.lock().unwrap() >= at {
                    return;
                }
                moved.await;
            }
        })
    }
    fn jitter(&self, _max: Duration) -> Duration {
        Duration::ZERO
    }
}

/// Answers each probe with the next scripted result (NotIssued when none is left; `None` hangs) and records the
/// clock at each start.
struct ScriptedProbe {
    clock: Arc<TestClock>,
    results: StdMutex<VecDeque<Option<ProbeResult>>>,
    starts: StdMutex<Vec<Duration>>,
    calls: AtomicUsize,
}

impl PairProbe for ScriptedProbe {
    fn probe(&self) -> Pin<Box<dyn Future<Output = ProbeResult> + Send + '_>> {
        Box::pin(async move {
            self.starts.lock().unwrap().push(self.clock.now());
            self.calls.fetch_add(1, Ordering::SeqCst);
            let next = self.results.lock().unwrap().pop_front();
            match next {
                Some(Some(r)) => r,
                Some(None) => std::future::pending().await,
                None => ProbeResult::NotIssued,
            }
        })
    }
}

fn probe(clock: &Arc<TestClock>, results: Vec<Option<ProbeResult>>) -> Arc<ScriptedProbe> {
    Arc::new(ScriptedProbe {
        clock: Arc::clone(clock),
        results: StdMutex::new(results.into()),
        starts: StdMutex::new(Vec::new()),
        calls: AtomicUsize::new(0),
    })
}

async fn until_calls(p: &ScriptedProbe, n: usize) {
    for _ in 0..100_000 {
        if p.calls.load(Ordering::SeqCst) >= n {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("probe {n} never started");
}

async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

fn spawn_checking(
    p: &Arc<ScriptedProbe>,
    clock: &Arc<TestClock>,
    cancel: &Arc<Notify>,
    flag: &Arc<AtomicBool>,
) -> tokio::task::JoinHandle<CheckingOutcome> {
    let (p, clock, cancel, flag) = (
        Arc::clone(p),
        Arc::clone(clock),
        Arc::clone(cancel),
        Arc::clone(flag),
    );
    tokio::spawn(async move { confirm_by_probe(&*p, &clock, &cancel, &flag).await })
}

#[tokio::test]
async fn checking_probes_every_30_seconds_until_a_probe_is_issued() {
    let clock = TestClock::new();
    let p = probe(
        &clock,
        vec![
            Some(ProbeResult::NotIssued),
            Some(ProbeResult::NotIssued),
            Some(ProbeResult::Issued { device_id: None }),
        ],
    );
    let (cancel, flag) = (Arc::new(Notify::new()), Arc::new(AtomicBool::new(false)));
    let task = spawn_checking(&p, &clock, &cancel, &flag);
    until_calls(&p, 1).await;
    settle().await;
    clock.set(Duration::from_secs(29));
    settle().await;
    assert_eq!(
        p.calls.load(Ordering::SeqCst),
        1,
        "no second probe before 30 s"
    );
    clock.set(Duration::from_secs(30));
    until_calls(&p, 2).await;
    clock.set(Duration::from_secs(60));
    until_calls(&p, 3).await;
    assert_eq!(
        task.await.unwrap(),
        CheckingOutcome::Issued { device_id: None }
    );
    assert_eq!(
        *p.starts.lock().unwrap(),
        vec![
            Duration::ZERO,
            Duration::from_secs(30),
            Duration::from_secs(60)
        ]
    );
}

#[tokio::test]
async fn checking_ends_unconfirmed_after_ten_minutes_with_no_probe_after_the_deadline() {
    let clock = TestClock::new();
    let p = probe(&clock, vec![]);
    let (cancel, flag) = (Arc::new(Notify::new()), Arc::new(AtomicBool::new(false)));
    let task = spawn_checking(&p, &clock, &cancel, &flag);
    for k in 1..=20u64 {
        until_calls(&p, k as usize).await;
        settle().await;
        clock.set(Duration::from_secs(30 * k));
    }
    assert_eq!(task.await.unwrap(), CheckingOutcome::NotConfirmed);
    let starts = p.starts.lock().unwrap().clone();
    assert_eq!(starts.len(), 20, "{starts:?}");
    assert!(starts.iter().all(|s| *s < CHECKING_WINDOW));
}

#[tokio::test]
async fn a_probe_still_unanswered_at_the_deadline_is_ignored() {
    let clock = TestClock::new();
    let mut script: Vec<Option<ProbeResult>> = vec![Some(ProbeResult::NotIssued); 19];
    script.push(None);
    let p = probe(&clock, script);
    let (cancel, flag) = (Arc::new(Notify::new()), Arc::new(AtomicBool::new(false)));
    let task = spawn_checking(&p, &clock, &cancel, &flag);
    for k in 1..=19u64 {
        until_calls(&p, k as usize).await;
        settle().await;
        clock.set(Duration::from_secs(30 * k));
    }
    until_calls(&p, 20).await;
    clock.set(CHECKING_WINDOW);
    assert_eq!(task.await.unwrap(), CheckingOutcome::NotConfirmed);
}

#[tokio::test]
async fn a_cancel_ends_checking_even_during_a_probe() {
    let clock = TestClock::new();
    let p = probe(&clock, vec![None]);
    let (cancel, flag) = (Arc::new(Notify::new()), Arc::new(AtomicBool::new(false)));
    let task = spawn_checking(&p, &clock, &cancel, &flag);
    until_calls(&p, 1).await;
    flag.store(true, Ordering::Release);
    cancel.notify_waiters();
    assert_eq!(task.await.unwrap(), CheckingOutcome::Canceled);
}

#[tokio::test]
async fn an_issued_probe_after_a_cancel_is_not_accepted() {
    let clock = TestClock::new();
    let p = probe(&clock, vec![Some(ProbeResult::Issued { device_id: None })]);
    let cancel = Notify::new();
    let flag = AtomicBool::new(true);
    assert_eq!(
        confirm_by_probe(&*p, &clock, &cancel, &flag).await,
        CheckingOutcome::Canceled
    );
    assert_eq!(p.calls.load(Ordering::SeqCst), 0);
}

/// A stream that closes `pair` from inside the read that delivers the answer: the close and the answer are ready
/// in the same poll.
struct CloseOnAnswer {
    inner: DuplexStream,
    pair: Arc<StdMutex<Option<Arc<ServicePair>>>>,
    armed: Arc<AtomicBool>,
}

impl tokio::io::AsyncRead for CloseOnAnswer {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        if buf.filled().len() > before
            && self.armed.swap(false, Ordering::AcqRel)
            && let Some(p) = self.pair.lock().unwrap().as_ref()
        {
            p.close();
        }
        r
    }
}

impl tokio::io::AsyncWrite for CloseOnAnswer {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        b: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, b)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[tokio::test]
async fn a_close_that_lands_with_the_answer_wins() {
    let (near, far) = tokio::io::duplex(1 << 16);
    tokio::spawn(async move {
        let (rd, mut wr) = tokio::io::split(far);
        let mut rd = BufReader::new(rd);
        if read_request(&mut rd).await.is_some() {
            let answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{PAIRED}",
                PAIRED.len()
            );
            let _ = wr.write_all(answer.as_bytes()).await;
        }
        std::future::pending::<()>().await;
    });
    let slot = Arc::new(StdMutex::new(None));
    let armed = Arc::new(AtomicBool::new(true));
    let io = CloseOnAnswer {
        inner: near,
        pair: Arc::clone(&slot),
        armed: Arc::clone(&armed),
    };
    let pair = Arc::new(ServicePair::over_io(io, NODE, [1u8; 32]).await.unwrap());
    *slot.lock().unwrap() = Some(Arc::clone(&pair));
    let r = pair
        .request(
            PairMethod::Get,
            PAIR_RESULT_PATH,
            "",
            Duration::from_secs(5),
        )
        .await;
    assert!(
        !armed.load(Ordering::Acquire),
        "the close fired while the answer was read"
    );
    assert!(matches!(r, Err(PairingError::Closed)), "{r:?}");
    *slot.lock().unwrap() = None;
}

#[test]
fn refusals_and_identities_must_be_json_objects() {
    assert!(matches!(
        classify_pair_response(&resp(409, r#"["declined"]"#)),
        Err(PairingError::InvalidRefusal)
    ));
    assert!(matches!(
        classify_pair_response(&resp(200, r#"["d","e","l"]"#)),
        Err(PairingError::InvalidResponse)
    ));
}

#[tokio::test]
async fn a_positional_refusal_after_the_202_needs_checking() {
    let (pair, _) = scripted(vec![answer(202, ""), answer(409, r#"["declined"]"#)]).await;
    assert_eq!(
        run_pair_exchange(&pair, &body(), &mut Hooks::default()).await,
        PairExchange::NeedsChecking
    );
}

#[tokio::test]
async fn run_pair_exchange_sends_cancel_before_close_when_superseded_and_bounds_poll_hold() {
    let (pair, seen) = scripted(vec![answer(202, ""), answer(204, ""), answer(204, "")]).await;
    let mut hooks = Hooks::default();
    hooks.owner.push_back(false);
    assert_eq!(
        run_pair_exchange(&pair, &body(), &mut hooks).await,
        PairExchange::Superseded
    );
    assert!(pair.is_closed());
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3, "expected pair, poll, and cancel requests");
    assert!(seen[0].head.starts_with("POST /api/pen/pair HTTP/1.1\r\n"));
    assert!(
        seen[1]
            .head
            .starts_with("GET /api/pen/pair/result HTTP/1.1\r\n")
    );
    assert_eq!(
        seen[1].header(PAIR_HOLD_MS_HEADER).as_deref(),
        Some("2000"),
        "poll must request bounded hold so cancel is not blocked for 25 s"
    );
    assert!(
        seen[2]
            .head
            .starts_with("POST /api/pen/pair/cancel HTTP/1.1\r\n"),
        "superseded exchange must send POST /api/pen/pair/cancel before close"
    );
}

#[tokio::test]
async fn request_timeout_bounds_waiting_for_busy_connection_lock() {
    let (pair, _seen) = scripted(vec![Reply::Hang]).await;
    let pair = Arc::new(pair);
    let poll_pair = Arc::clone(&pair);
    let poll_task = tokio::spawn(async move {
        let _ = poll_pair
            .request(
                PairMethod::Get,
                PAIR_RESULT_PATH,
                "",
                Duration::from_secs(5),
            )
            .await;
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    let started = tokio::time::Instant::now();
    let cancel_res = pair
        .request(
            PairMethod::Post,
            PAIR_CANCEL_PATH,
            "",
            Duration::from_millis(60),
        )
        .await;
    assert!(
        matches!(cancel_res, Err(PairingError::Timeout)),
        "expected timeout while poll holds conn lock, got {cancel_res:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "cancel must not stall for the full poll duration"
    );
    pair.close();
    let _ = poll_task.await;
}
