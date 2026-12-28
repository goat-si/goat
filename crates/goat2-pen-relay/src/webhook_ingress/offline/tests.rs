//! Kept deliveries: sealed on disk, limited per route, expired on time, delivered once and in order, and gone with their
//! token.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

use bytes::Bytes;
use futures_util::future::BoxFuture;
use goat2_pen_proto::webhook::{AckReason, EdgeAck, Refusal, Registration};
use http_body_util::Full;
use hyper::{Request, StatusCode};

use super::super::edge::{HubUplink, IngressSettings, UplinkClosed, UplinkState, WebhookIngress};
use super::super::link::HubReply;
use super::super::registry::RouteTable;
use super::super::tests::{HOST, ID, caller, hub, peer, proof, read, registration, token, update};
use super::*;
use crate::clock::Clock;

const START_MS: u64 = 1_766_000_000_000;
const HOUR: u64 = 3_600_000;
const DAY_SECS: u32 = 86_400;
const BODY: &str = r#"{"secret":"PLAINTEXT_BODY_CANARY"}"#;
const HEADER: &str = "PLAINTEXT_HEADER_CANARY";
const URL_SECRET: &str = "PLAINTEXT_URL_SECRET_CANARY";

struct StepClock(AtomicU64);

impl Clock for StepClock {
    fn now(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH + std::time::Duration::from_millis(self.0.load(Ordering::SeqCst))
    }
}

/// How the Hub treats the next delivery. Without a plan it stores it, or knows it already.
#[derive(Clone, Copy)]
enum Plan {
    /// It stores the delivery and the connection ends before its answer arrives.
    StoreAndDrop,
    Answer(EdgeAck),
}

/// A Hub that runs each delivery once per id, as the real one does.
struct TestHub {
    state: Mutex<UplinkState>,
    takes_kept: AtomicBool,
    plans: Mutex<VecDeque<Plan>>,
    seen: Mutex<Vec<(Option<String>, Delivery)>>,
    known: Mutex<HashSet<String>>,
    /// The bodies it acted on.
    ran: Mutex<Vec<String>>,
    /// Kept deliveries it can not tell from ones it ran, by body.
    unsure: Mutex<HashSet<String>>,
    pause: Mutex<Option<Pause>>,
}

/// Stops a request between reading the state of its Hub and acting on it.
struct Pause {
    /// The looks before that one.
    skip: usize,
    reached: std::sync::mpsc::Sender<()>,
    go: std::sync::mpsc::Receiver<()>,
}

impl TestHub {
    fn new(state: UplinkState) -> Arc<Self> {
        Arc::new(TestHub {
            state: Mutex::new(state),
            takes_kept: AtomicBool::new(true),
            plans: Mutex::default(),
            seen: Mutex::default(),
            known: Mutex::default(),
            ran: Mutex::default(),
            unsure: Mutex::default(),
            pause: Mutex::default(),
        })
    }

    fn plan(&self, plans: impl IntoIterator<Item = Plan>) {
        lock(&self.plans).extend(plans);
    }

    fn ran(&self) -> Vec<String> {
        lock(&self.ran).clone()
    }

    fn run(&self, kept: Option<&String>, delivery: &Delivery) -> HubReply {
        use base64::Engine as _;
        let body = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(&delivery.body_b64)
            .unwrap();
        let body = String::from_utf8(body).unwrap();
        if kept.is_some() && lock(&self.unsure).contains(&body) {
            return HubReply {
                ack: EdgeAck::Rejected(503),
                reason: Some(AckReason::MayHaveRun),
            };
        }
        if kept.is_some_and(|id| !lock(&self.known).insert(id.clone())) {
            return EdgeAck::Duplicate.into();
        }
        lock(&self.ran).push(body);
        EdgeAck::Stored.into()
    }

    /// Stops the request that looks at the state after so many others did. Returns when it got there, and what lets it go on.
    fn pause_after(
        &self,
        skip: usize,
    ) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (reached, wait) = std::sync::mpsc::channel();
        let (go_on, go) = std::sync::mpsc::channel();
        *lock(&self.pause) = Some(Pause { skip, reached, go });
        (wait, go_on)
    }
}

impl HubUplink for TestHub {
    fn state(&self, _: &Route) -> UplinkState {
        let state = *lock(&self.state);
        let pause = {
            let mut pause = lock(&self.pause);
            match pause.as_mut() {
                Some(Pause { skip: 0, .. }) => pause.take(),
                Some(pause) => {
                    pause.skip -= 1;
                    None
                }
                None => None,
            }
        };
        if let Some(pause) = pause {
            pause.reached.send(()).unwrap();
            pause.go.recv().unwrap();
        }
        state
    }

    fn takes_kept(&self, _: &Route) -> bool {
        self.takes_kept.load(Ordering::SeqCst)
    }

    fn store(
        &self,
        _: Arc<Route>,
        delivery: Delivery,
        kept: Option<String>,
    ) -> BoxFuture<'static, Result<HubReply, UplinkClosed>> {
        let plan = lock(&self.plans).pop_front();
        let answer = match plan {
            Some(Plan::Answer(ack)) => Ok(ack.into()),
            Some(Plan::StoreAndDrop) => {
                self.run(kept.as_ref(), &delivery);
                *lock(&self.state) = UplinkState::Offline;
                Err(UplinkClosed)
            }
            None => Ok(self.run(kept.as_ref(), &delivery)),
        };
        lock(&self.seen).push((kept, delivery));
        Box::pin(std::future::ready(answer))
    }
}

/// A relay's webhook listener with its state on disk.
struct Relay {
    dir: tempfile::TempDir,
    clock: Arc<StepClock>,
    hub: Arc<TestHub>,
    config: OfflineConfig,
    edge: Arc<WebhookIngress>,
}

fn config() -> OfflineConfig {
    OfflineConfig {
        max_ttl_secs: MAX_OFFLINE_TTL_SECS,
        ..OfflineConfig::default()
    }
}

fn keeping(tok: &str, ttl_secs: u32) -> Registration {
    Registration {
        offline_ttl_secs: ttl_secs,
        portable: true,
        max_body_bytes: 4096,
        ..registration(tok)
    }
}

/// A body whose sender takes its time.
struct SlowBody(tokio::sync::oneshot::Receiver<Bytes>);

impl SlowBody {
    fn new() -> (tokio::sync::oneshot::Sender<Bytes>, Self) {
        let (send, rest) = tokio::sync::oneshot::channel();
        (send, SlowBody(rest))
    }
}

impl hyper::body::Body for SlowBody {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, Self::Error>>> {
        use std::future::Future as _;
        if self.0.is_terminated() {
            return std::task::Poll::Ready(None);
        }
        std::pin::Pin::new(&mut self.0)
            .poll(cx)
            .map(|bytes| bytes.ok().map(|bytes| Ok(hyper::body::Frame::data(bytes))))
    }
}

impl Relay {
    fn new(config: OfflineConfig) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(StepClock(AtomicU64::new(START_MS)));
        let hub = TestHub::new(UplinkState::Offline);
        let edge = Self::edge(dir.path(), &config, &clock, &hub);
        Relay {
            dir,
            clock,
            hub,
            config,
            edge,
        }
    }

    fn edge(
        dir: &Path,
        config: &OfflineConfig,
        clock: &Arc<StepClock>,
        hub: &Arc<TestHub>,
    ) -> Arc<WebhookIngress> {
        Arc::new(WebhookIngress::new(
            RouteTable::open(&dir.join("routes.json"), config).unwrap(),
            hub.clone(),
            clock.clone(),
            IngressSettings::default(),
        ))
    }

    /// The relay process ends and starts again on the same files.
    fn restart(&mut self) {
        self.edge = Self::edge(self.dir.path(), &self.config, &self.clock, &self.hub);
    }

    fn table(&self) -> &RouteTable {
        self.edge.table()
    }

    fn register(&self, registration: &Registration) {
        self.table().register(&hub(), registration, HOST).unwrap();
    }

    fn waiting(&self, tok: &str) -> usize {
        let hash = super::super::registry::token_hash(tok);
        self.table().offline().waiting(&hash).items
    }

    fn records(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> =
            std::fs::read_dir(self.dir.path().join("routes.json.offline"))
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|file| file.extension().is_some_and(|e| e == "hook"))
                .collect();
        files.sort();
        files
    }

    /// Records that were set aside.
    fn damaged(&self) -> usize {
        std::fs::read_dir(self.dir.path().join("routes.json.offline"))
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|e| e == "damaged")
            })
            .count()
    }

    /// Records whose fate the Hub could not tell.
    fn set_aside(&self) -> usize {
        std::fs::read_dir(self.dir.path().join("routes.json.offline"))
            .unwrap()
            .filter(|e| {
                let file = e.as_ref().unwrap().path();
                file.extension().is_some_and(|e| e == "may-have-run")
            })
            .count()
    }

    async fn post(&self, tok: &str, body: &str) -> (StatusCode, Option<String>, String) {
        let request = Request::post(format!("/v1/hooks/{tok}/{URL_SECRET}"))
            .header("host", HOST)
            .header("x-canary", HEADER)
            .body(Full::new(Bytes::from(body.to_owned())))
            .unwrap();
        read(self.edge.handle(request, peer()).await).await
    }

    fn pass(&self, ms: u64) {
        self.clock.0.fetch_add(ms, Ordering::SeqCst);
    }

    /// The Hub is back.
    fn online(&self) {
        *lock(&self.hub.state) = UplinkState::Online;
        self.table().offline().hub_ready();
    }

    fn drain(&self) -> tokio::task::JoinHandle<()> {
        tokio::spawn(run(Arc::downgrade(&self.edge)))
    }
}

/// Waits on the paused clock, which moves on by itself whenever every task waits.
async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..200_000 {
        if done() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep pause of a bounded poll on the paused clock
    }
    panic!("timed out waiting for {what}");
}

const OK: StatusCode = StatusCode::OK;

#[tokio::test(start_paused = true)]
async fn a_kept_delivery_is_sealed_on_disk_and_arrives_after_a_restart() {
    let mut relay = Relay::new(config());
    relay.register(&keeping(&token('A'), DAY_SECS));
    let (status, _, body) = relay.post(&token('A'), BODY).await;
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    let expected = serde_json::json!({"stored": true, "buffered": true});
    assert_eq!((status, body), (OK, expected));
    assert!(lock(&relay.hub.seen).is_empty());

    let files = relay.records();
    assert_eq!(files.len(), 1);
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(BODY);
    for file in std::fs::read_dir(relay.dir.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_file())
        .chain(files.clone())
    {
        let raw = std::fs::read(&file).unwrap();
        for plain in [BODY, "CANARY", "x-canary", &encoded, &token('A')] {
            let found = raw.windows(plain.len()).any(|w| w == plain.as_bytes());
            assert!(!found, "{plain:?} is readable in {}", file.display());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&file), 0o600, "{}", file.display());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = files[0].parent().unwrap();
        let mode = std::fs::metadata(dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    relay.restart();
    assert_eq!(relay.waiting(&token('A')), 1);
    relay.pass(3 * HOUR);
    relay.online();
    let _drain = relay.drain();
    until("the delivery", || relay.waiting(&token('A')) == 0).await;
    assert_eq!(relay.hub.ran(), [BODY]);
    let (id, delivery) = lock(&relay.hub.seen)[0].clone();
    assert!(id.unwrap().starts_with("whbuf-"));
    assert_eq!(
        delivery.received_at_ms, START_MS,
        "when it reached the relay"
    );
    assert_eq!(delivery.headers["x-canary"], HEADER);
    assert_eq!(delivery.url_secret.as_deref(), Some(URL_SECRET));
    assert!(relay.records().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_delivery_is_deleted_at_its_time_and_72_hours_at_the_latest() {
    let relay = Relay::new(config());
    relay.register(&keeping(&token('A'), MAX_OFFLINE_TTL_SECS));
    let mut short = keeping(&token('B'), 3600);
    short.webhook_id = "short".into();
    relay.register(&short);
    assert_eq!(relay.post(&token('A'), "long").await.0, OK);
    assert_eq!(relay.post(&token('B'), "short").await.0, OK);

    relay.pass(HOUR - 1);
    relay.table().sweep(relay.edge.now_ms());
    assert_eq!(relay.records().len(), 2);
    relay.pass(1);
    relay.table().sweep(relay.edge.now_ms());
    assert_eq!((relay.waiting(&token('B')), relay.records().len()), (0, 1));

    relay.pass(71 * HOUR - 1);
    relay.table().sweep(relay.edge.now_ms());
    assert_eq!(relay.records().len(), 1, "72 hours are not over");
    // Not swept yet: the drain itself has to notice.
    relay.pass(1);
    let next = relay.table().offline().next(
        &super::super::registry::token_hash(&token('A')),
        relay.edge.now_ms(),
    );
    assert!(next.is_none());
    assert!(relay.records().is_empty());

    // Nobody can ask for more, neither the operator nor a Hub.
    let mut longer = config();
    longer.max_ttl_secs += 1;
    assert!(longer.validate().is_err());
    let mut asks = keeping(&token('C'), MAX_OFFLINE_TTL_SECS + 1);
    asks.webhook_id = "asks".into();
    assert_eq!(
        relay.table().register(&hub(), &asks, HOST),
        Err(Refusal::Invalid)
    );
}

#[tokio::test]
async fn requests_with_unknown_tokens_never_use_a_quota() {
    let relay = Relay::new(OfflineConfig {
        route_items: 2,
        total_items: 2,
        ..config()
    });
    relay.register(&keeping(&token('A'), DAY_SECS));
    for n in 0..100 {
        let spam = format!("whpub_{n:0>43}");
        let (status, ..) = relay.post(&spam, BODY).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    assert!(relay.records().is_empty());
    for _ in 0..2 {
        assert_eq!(relay.post(&token('A'), BODY).await.0, OK);
    }
}

#[tokio::test]
async fn a_full_route_is_429_and_leaves_the_others_their_room() {
    let relay = Relay::new(OfflineConfig {
        route_items: 2,
        total_items: 3,
        ..config()
    });
    for (tok, account) in [('A', "acct-1"), ('B', "acct-2"), ('C', "acct-3")] {
        let mut registration = keeping(&token(tok), DAY_SECS);
        registration.account_id = account.into();
        relay
            .table()
            .register(&caller("node-a", account, 1), &registration, HOST)
            .unwrap();
    }
    for _ in 0..2 {
        assert_eq!(relay.post(&token('A'), "a").await.0, OK);
    }
    let (status, retry, body) = relay.post(&token('A'), "a").await;
    assert_eq!(
        (status, retry.as_deref()),
        (StatusCode::TOO_MANY_REQUESTS, Some("60"))
    );
    assert!(body.contains("offline_buffer_full"), "{body}");
    assert_eq!(relay.post(&token('B'), "b").await.0, OK);
    let (status, retry, body) = relay.post(&token('C'), "c").await;
    assert_eq!(
        (status, retry.as_deref()),
        (StatusCode::SERVICE_UNAVAILABLE, Some("5"))
    );
    assert!(body.contains("relay_offline_buffer_full"), "{body}");
    assert_eq!(relay.records().len(), 3);
}

#[tokio::test]
async fn bytes_are_limited_per_route_and_one_account_can_not_fill_the_relay() {
    let relay = Relay::new(OfflineConfig {
        route_items: 100,
        route_bytes: 6 << 10,
        total_items: 100,
        total_bytes: 24 << 10,
        ..config()
    });
    let mut other = keeping(&token('B'), DAY_SECS);
    other.webhook_id = "second".into();
    relay.register(&keeping(&token('A'), DAY_SECS));
    relay.register(&other);
    let big = "x".repeat(3000);
    assert_eq!(relay.post(&token('A'), &big).await.0, OK);
    let full = relay.post(&token('A'), &big).await.0;
    assert_eq!(full, StatusCode::TOO_MANY_REQUESTS);
    // The account's second route finds the account's share used, another account does not.
    let share = relay.post(&token('B'), &big).await.0;
    assert_eq!(share, StatusCode::SERVICE_UNAVAILABLE);
    let mut foreign = keeping(&token('C'), DAY_SECS);
    foreign.account_id = "acct-2".into();
    relay
        .table()
        .register(&caller("node-a", "acct-2", 1), &foreign, HOST)
        .unwrap();
    assert_eq!(relay.post(&token('C'), &big).await.0, OK);
}

#[tokio::test(start_paused = true)]
async fn a_drain_cut_off_in_the_middle_goes_on_in_order_without_a_loss_or_a_repeat() {
    let relay = Relay::new(config());
    relay.register(&keeping(&token('A'), DAY_SECS));
    let bodies: Vec<String> = (0..50).map(|n| format!("delivery-{n}")).collect();
    for body in &bodies {
        assert_eq!(relay.post(&token('A'), body).await.0, OK);
    }
    // Some arrive. Then one is stored, and the connection ends before the answer.
    let _drain = relay.drain();
    let hub = Arc::clone(&relay.hub);
    relay.online();
    until("ten deliveries", || hub.ran().len() >= 10).await;
    relay.hub.plan([Plan::StoreAndDrop]);
    until("the cut", || *lock(&hub.state) == UplinkState::Offline).await;
    let after_cut = hub.ran().len();
    assert_eq!(
        relay.waiting(&token('A')),
        50 - after_cut + 1,
        "the last one is not settled"
    );
    assert_eq!(relay.records().len(), 50 - after_cut + 1);
    tokio::time::sleep(std::time::Duration::from_secs(120)).await; // discipline-allow: test-fixed-sleep proves on the paused clock that nothing is sent to an offline Hub
    assert_eq!(hub.ran().len(), after_cut);

    relay.online();
    until("the rest", || relay.waiting(&token('A')) == 0).await;
    assert_eq!(hub.ran(), bodies, "each once, oldest first");
    assert!(relay.records().is_empty());
    let seen = lock(&hub.seen);
    assert_eq!(seen.len(), 51, "one was sent twice");
    assert_eq!(seen[after_cut - 1].0, seen[after_cut].0, "with the same id");
}

#[tokio::test(start_paused = true)]
async fn only_an_answer_about_the_delivery_itself_ends_it() {
    let relay = Relay::new(config());
    relay.register(&keeping(&token('A'), DAY_SECS));
    for body in ["refused", "good"] {
        assert_eq!(relay.post(&token('A'), body).await.0, OK);
    }
    let not_now = [
        EdgeAck::Rejected(503),
        EdgeAck::Rejected(429),
        EdgeAck::HubOffline,
        EdgeAck::HubStoreTimeout,
        EdgeAck::Rejected(500),
    ];
    relay.hub.plan(not_now.map(Plan::Answer));
    relay.hub.plan([Plan::Answer(EdgeAck::Rejected(401))]);
    relay.online();
    let _drain = relay.drain();
    until("both", || relay.waiting(&token('A')) == 0).await;
    assert_eq!(relay.hub.ran(), ["good"]);
    let ids: Vec<_> = lock(&relay.hub.seen).iter().map(|s| s.0.clone()).collect();
    assert_eq!(ids.len(), 7);
    assert!(ids[..6].iter().all(|id| *id == ids[0]) && ids[6] != ids[0]);
}

#[tokio::test(start_paused = true)]
async fn a_new_delivery_does_not_overtake_the_ones_that_wait() {
    let relay = Relay::new(config());
    relay.register(&keeping(&token('A'), DAY_SECS));
    assert_eq!(relay.post(&token('A'), "first").await.0, OK);
    // Back, and its backlog has not gone out yet.
    relay.online();
    let (_, _, body) = relay.post(&token('A'), "second").await;
    assert!(body.contains("buffered"), "{body}");
    let _drain = relay.drain();
    until("both", || relay.waiting(&token('A')) == 0).await;
    assert_eq!(relay.hub.ran(), ["first", "second"]);
    // Nothing waits: straight to the Hub, as ever.
    let (_, _, body) = relay.post(&token('A'), "third").await;
    assert_eq!(body, r#"{"stored":true}"#);
}

/// Off means nothing new is kept. What is kept still goes first, also after a restart.
#[tokio::test(start_paused = true)]
async fn a_backlog_keeps_its_place_when_keeping_is_turned_off() {
    let mut relay = Relay::new(config());
    relay.register(&keeping(&token('A'), DAY_SECS));
    assert_eq!(relay.post(&token('A'), "first").await.0, OK);
    relay.register(&keeping(&token('A'), 0));
    relay.config = OfflineConfig::default();
    relay.restart();
    relay.online();
    let (status, retry_after, body) = relay.post(&token('A'), "second").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(retry_after.is_some());
    assert!(body.contains("offline_backlog"), "{body}");
    assert!(relay.hub.ran().is_empty());
    let _drain = relay.drain();
    until("the backlog", || relay.waiting(&token('A')) == 0).await;
    assert_eq!(relay.post(&token('A'), "second").await.0, OK);
    assert_eq!(relay.hub.ran(), ["first", "second"]);
}

/// Where a delivery goes is decided once its body is there, not when it starts.
#[tokio::test(start_paused = true)]
async fn a_slow_request_does_not_overtake_what_was_kept_meanwhile() {
    let relay = Relay::new(config());
    relay.register(&keeping(&token('A'), DAY_SECS));
    relay.online();
    let (send, body) = SlowBody::new();
    let request = Request::post(format!("/v1/hooks/{}/{URL_SECRET}", token('A')))
        .header("host", HOST)
        .body(body)
        .unwrap();
    let edge = Arc::clone(&relay.edge);
    let slow = tokio::spawn(async move { read(edge.handle(request, peer()).await).await });
    tokio::time::sleep(std::time::Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep lets the request start on the paused clock
    *lock(&relay.hub.state) = UplinkState::Offline;
    assert_eq!(relay.post(&token('A'), "first").await.0, OK);
    relay.online();
    send.send(Bytes::from("second")).unwrap();
    let (_, _, body) = slow.await.unwrap();
    assert!(body.contains("buffered"), "{body}");
    let _drain = relay.drain();
    until("both", || relay.waiting(&token('A')) == 0).await;
    assert_eq!(relay.hub.ran(), ["first", "second"]);
}

/// A record that was set aside is still its sender's data: it goes with its address and with its time.
#[tokio::test]
async fn damaged_records_are_deleted_with_their_address_and_at_their_time() {
    let mut relay = Relay::new(config());
    let other = Registration {
        webhook_id: "hook-2".into(),
        ..keeping(&token('B'), 3600)
    };
    relay.register(&keeping(&token('A'), 3600));
    relay.register(&other);
    for tok in ['A', 'B'] {
        assert_eq!(relay.post(&token(tok), BODY).await.0, OK);
    }
    for file in relay.records() {
        let mut record = std::fs::read(&file).unwrap();
        *record.last_mut().unwrap() ^= 1;
        std::fs::write(&file, record).unwrap();
    }
    for tok in ['A', 'B'] {
        let hash = super::super::registry::token_hash(&token(tok));
        assert!(relay.table().offline().next(&hash, START_MS).is_none());
        assert_eq!(relay.waiting(&token(tok)), 0);
    }
    relay.restart();
    assert_eq!((relay.records().len(), relay.damaged()), (0, 2));
    // Nothing in this one can be read any more.
    let hash = super::super::registry::token_hash(&token('B'));
    for entry in std::fs::read_dir(relay.dir.path().join("routes.json.offline")).unwrap() {
        let file = entry.unwrap().path();
        if file.to_str().unwrap().contains(&hash) {
            std::fs::write(file, b"garbage").unwrap();
        }
    }
    relay.restart();
    let epoch = other.hub_epoch;
    relay.table().revoke(&hub(), "hook-2", epoch).unwrap();
    assert_eq!(relay.damaged(), 1);
    relay.table().sweep(START_MS + HOUR);
    assert_eq!(relay.damaged(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_hub_that_does_not_know_kept_deliveries_gets_none() {
    let relay = Relay::new(config());
    relay.register(&keeping(&token('A'), DAY_SECS));
    assert_eq!(relay.post(&token('A'), "kept").await.0, OK);
    relay.hub.takes_kept.store(false, Ordering::SeqCst);
    relay.online();
    let _drain = relay.drain();
    tokio::time::sleep(std::time::Duration::from_secs(300)).await; // discipline-allow: test-fixed-sleep proves on the paused clock that nothing is sent
    assert!(lock(&relay.hub.seen).is_empty());
    // It still gets live ones.
    assert_eq!(
        relay.post(&token('A'), "live").await.2,
        r#"{"stored":true}"#
    );
    relay.hub.takes_kept.store(true, Ordering::SeqCst);
    relay.online();
    until("the kept one", || relay.waiting(&token('A')) == 0).await;
}

#[tokio::test]
async fn nothing_is_kept_unless_the_relay_and_the_route_both_want_it() {
    // The relay keeps nothing.
    let relay = Relay::new(OfflineConfig::default());
    relay.register(&keeping(&token('A'), DAY_SECS));
    let (status, _, body) = relay.post(&token('A'), BODY).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(body.contains("hub_offline"));
    assert!(!relay.dir.path().join("routes.json.offline").exists());
    // The route wants nothing.
    let relay = Relay::new(config());
    relay.register(&keeping(&token('A'), 0));
    let status = relay.post(&token('A'), BODY).await.0;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    // The Hub is there, and its account may not host webhooks any more.
    relay.register(&keeping(&token('A'), DAY_SECS));
    *lock(&relay.hub.state) = UplinkState::Refused;
    let status = relay.post(&token('A'), BODY).await.0;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(relay.records().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_revoked_address_is_404_at_once_and_nothing_sent_to_it_arrives() {
    let mut relay = Relay::new(config());
    relay.register(&keeping(&token('A'), DAY_SECS));
    for _ in 0..3 {
        assert_eq!(relay.post(&token('A'), "leaked").await.0, OK);
    }
    relay.table().revoke(&hub(), ID, 7).unwrap();
    assert_eq!(relay.post(&token('A'), BODY).await.0, StatusCode::NOT_FOUND);
    assert!(relay.records().is_empty());
    relay.online();
    let _drain = relay.drain();
    tokio::time::sleep(std::time::Duration::from_secs(120)).await; // discipline-allow: test-fixed-sleep proves on the paused clock that nothing is sent
    assert!(lock(&relay.hub.seen).is_empty());
    relay.restart();
    assert_eq!(relay.post(&token('A'), BODY).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test(start_paused = true)]
async fn rotation_replaces_the_token_in_one_step() {
    let relay = Relay::new(config());
    relay.register(&keeping(&token('A'), DAY_SECS));
    assert_eq!(relay.post(&token('A'), "leaked").await.0, OK);
    let mut next = keeping(&token('B'), DAY_SECS);
    let rotate = |next: &Registration, grace| {
        relay
            .table()
            .rotate(&hub(), next, HOST, grace, relay.edge.now_ms())
    };
    assert_eq!(rotate(&next, 0), Err(Refusal::StaleEpoch));
    next.hub_epoch = 8;
    assert_eq!(
        rotate(&keeping(&token('A'), DAY_SECS), 86_401),
        Err(Refusal::Invalid)
    );
    rotate(&next, 0).unwrap();
    // The answer was lost and the Hub asks again.
    rotate(&next, 0).unwrap();
    assert_eq!(relay.post(&token('A'), BODY).await.0, StatusCode::NOT_FOUND);
    assert_eq!((relay.waiting(&token('A')), relay.records().len()), (0, 0));
    assert_eq!(relay.post(&token('B'), "new").await.0, OK);

    // A planned one: both work for an hour, and what the old one took still arrives.
    let mut planned = keeping(&token('C'), DAY_SECS);
    planned.hub_epoch = 9;
    rotate(&planned, 3600).unwrap();
    relay.register(&planned);
    assert_eq!(relay.post(&token('B'), "in time").await.0, OK);
    relay.pass(HOUR);
    assert_eq!(relay.post(&token('B'), BODY).await.0, StatusCode::NOT_FOUND);
    relay.table().sweep(relay.edge.now_ms());
    assert_eq!(relay.waiting(&token('B')), 2);
    relay.online();
    let _drain = relay.drain();
    until("the old token's", || relay.waiting(&token('B')) == 0).await;
    assert_eq!(relay.hub.ran(), ["new", "in time"]);
    relay.table().sweep(relay.edge.now_ms());
    let old = super::super::registry::token_hash(&token('B'));
    assert!(relay.table().lookup_kept(&old).is_none(), "forgotten");
    // A leak during a grace ends both old tokens.
    let mut leaked = keeping(&token('D'), DAY_SECS);
    leaked.hub_epoch = 10;
    rotate(&leaked, 3600).unwrap();
    relay.table().revoke(&hub(), ID, 10).unwrap();
    for tok in ['C', 'D'] {
        assert_eq!(relay.post(&token(tok), BODY).await.0, StatusCode::NOT_FOUND);
    }
    // Another account can not rotate it, and a route that is not there can not be rotated.
    assert_eq!(rotate(&leaked, 0), Err(Refusal::WrongNode));
}

#[tokio::test]
async fn a_crash_between_a_revocation_and_its_deletions_is_made_up_for() {
    let mut relay = Relay::new(config());
    relay.register(&keeping(&token('A'), DAY_SECS));
    assert_eq!(relay.post(&token('A'), BODY).await.0, OK);
    let file = relay.records().remove(0);
    let record = std::fs::read(&file).unwrap();
    relay.table().revoke(&hub(), ID, 7).unwrap();
    std::fs::write(&file, record).unwrap();
    // And a write that never finished.
    std::fs::write(file.with_extension("hook.new"), b"half").unwrap();
    relay.restart();
    assert!(relay.records().is_empty());
}

/// A sender that got past the lookup before a revocation adds nothing after its deletions.
#[tokio::test]
async fn a_delivery_that_raced_a_revocation_is_not_kept() {
    let relay = Relay::new(config());
    relay.register(&keeping(&token('A'), DAY_SECS));
    let route = relay.table().lookup(&token('A'), START_MS).unwrap();
    let hash = super::super::registry::token_hash(&token('A'));
    let delivery = Delivery {
        webhook_id: ID.into(),
        hub_epoch: 7,
        url_secret: None,
        headers: Default::default(),
        path: String::new(),
        query: String::new(),
        body_b64: String::new(),
        peer_ip: String::new(),
        received_at_ms: START_MS,
    };
    relay.table().revoke(&hub(), ID, 7).unwrap();
    let live = || relay.table().lookup_hash(&hash, START_MS).is_some();
    let kept = relay
        .table()
        .offline()
        .keep(&hash, &route, &delivery, START_MS, live);
    assert_eq!(kept, Err(NotKept::Gone));
    assert!(relay.records().is_empty());
}

#[tokio::test]
async fn a_record_opens_only_unchanged_and_only_with_its_key() {
    let mut relay = Relay::new(config());
    relay.register(&keeping(&token('A'), 3600));
    for body in ["one", "two", "three"] {
        assert_eq!(relay.post(&token('A'), body).await.0, OK);
    }
    let files = relay.records();
    let hash = super::super::registry::token_hash(&token('A'));
    let next = |relay: &Relay| relay.table().offline().next(&hash, START_MS);
    assert!(next(&relay).is_some());

    // One flipped bit of the payload, and one record that claims more time than it was given.
    let mut record = std::fs::read(&files[0]).unwrap();
    *record.last_mut().unwrap() ^= 1;
    std::fs::write(&files[0], record).unwrap();
    let record = std::fs::read(&files[1]).unwrap();
    let from = (START_MS + HOUR).to_string();
    let at = record
        .windows(from.len())
        .position(|w| w == from.as_bytes())
        .unwrap();
    let mut longer = record.clone();
    longer[at..at + from.len()].copy_from_slice((START_MS + 2 * HOUR).to_string().as_bytes());
    std::fs::write(&files[1], longer).unwrap();
    relay.restart();
    let left = next(&relay).unwrap();
    use base64::Engine as _;
    let body = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("three");
    assert_eq!(left.delivery.body_b64, body);
    assert_eq!(relay.records().len(), 1);
    // Their senders have a success, so they are not thrown away.
    assert_eq!(relay.damaged(), 2);

    // Another key, or none, stops the relay and deletes nothing.
    let state = relay.dir.path().join("routes.json");
    let key = relay.dir.path().join("routes.json.offline-key");
    let good = std::fs::read(&key).unwrap();
    std::fs::write(&key, [7; 32]).unwrap();
    assert!(RouteTable::open(&state, &relay.config).is_err());
    std::fs::remove_file(&key).unwrap();
    assert!(RouteTable::open(&state, &relay.config).is_err());
    assert_eq!(relay.records().len(), 1);
    durable::replace(&key, &good).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(RouteTable::open(&state, &relay.config).is_err());
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    // Turning the buffer off keeps nothing new and still delivers what senders were promised.
    relay.config = OfflineConfig::default();
    relay.restart();
    assert_eq!(relay.waiting(&token('A')), 1);
}

#[tokio::test(start_paused = true)]
async fn kept_deliveries_follow_a_move_to_the_new_hub_and_its_epoch() {
    let relay = Relay::new(config());
    relay.register(&keeping(&token('A'), DAY_SECS));
    assert_eq!(relay.post(&token('A'), BODY).await.0, OK);
    let table = relay.table();
    table
        .hold(&hub(), ID, "node-b", &proof(1, "node-a", 7))
        .unwrap();
    relay.online();
    let _drain = relay.drain();
    tokio::time::sleep(std::time::Duration::from_secs(30)).await; // discipline-allow: test-fixed-sleep proves on the paused clock that nothing is sent during a move
    assert!(lock(&relay.hub.seen).is_empty());
    let target = caller("node-b", "acct-1", 2);
    table
        .publish_bind_update(&target, &update(2, "node-b", 8))
        .unwrap();
    until("the delivery", || relay.waiting(&token('A')) == 0).await;
    assert_eq!(lock(&relay.hub.seen)[0].1.hub_epoch, 8);
    assert_eq!(
        relay
            .table()
            .lookup(&token('A'), 0)
            .unwrap()
            .offline_ttl_secs,
        DAY_SECS
    );
}

#[tokio::test]
async fn how_long_deliveries_are_kept_changes_without_a_new_epoch() {
    let relay = Relay::new(OfflineConfig {
        accepted_status: 202,
        ..config()
    });
    relay.register(&keeping(&token('A'), 0));
    relay.register(&keeping(&token('A'), 60));
    assert_eq!(relay.post(&token('A'), BODY).await.0, StatusCode::ACCEPTED);
    let (ttl, waiting) = relay.table().waiting(&hub(), ID).unwrap();
    assert_eq!((ttl, waiting.items), (60, 1));
    assert_eq!(waiting.oldest_received_at_ms, Some(START_MS));
    assert_eq!(
        waiting.bytes,
        std::fs::metadata(&relay.records()[0]).unwrap().len()
    );
    let foreign = caller("node-a", "acct-2", 1);
    assert_eq!(relay.table().waiting(&foreign, ID), None);
}

/// The first request finds the Hub offline. Before it is counted, the Hub comes back and the second one arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_does_not_overtake_one_that_was_about_to_be_kept() {
    let relay = Arc::new(Relay::new(config()));
    relay.register(&keeping(&token('A'), DAY_SECS));
    let post = |body: &'static str| {
        let relay = Arc::clone(&relay);
        tokio::spawn(async move { relay.post(&token('A'), body).await })
    };
    // Its second look decides, once its body is there.
    let (reached, go_on) = relay.hub.pause_after(1);
    let first = post("first");
    tokio::task::spawn_blocking(move || reached.recv().unwrap())
        .await
        .unwrap();
    relay.online();
    let second = post("second");
    // Time enough for the second one to go ahead, if it can.
    for _ in 0..50 {
        if second.is_finished() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep a longer pause only makes the race wider, no assertion depends on it
    }
    go_on.send(()).unwrap();
    assert_eq!(first.await.unwrap().0, OK);
    assert_eq!(second.await.unwrap().0, OK);
    let _drain = relay.drain();
    until("both", || relay.waiting(&token('A')) == 0).await;
    assert_eq!(relay.hub.ran(), ["first", "second"]);
    // Nothing is left of either: the next one goes straight to the Hub.
    let (_, _, body) = relay.post(&token('A'), "third").await;
    assert_eq!(body, r#"{"stored":true}"#);
}

/// A large request takes longer to seal than a small one behind it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requests_are_written_in_the_order_they_were_taken() {
    for round in 0..10 {
        let relay = Arc::new(Relay::new(config()));
        relay.register(&Registration {
            max_body_bytes: 640 << 10,
            ..keeping(&token('A'), DAY_SECS)
        });
        let large = "x".repeat(600 << 10);
        let first = {
            let (relay, large) = (Arc::clone(&relay), large.clone());
            tokio::spawn(async move { relay.post(&token('A'), &large).await })
        };
        let hash = super::super::registry::token_hash(&token('A'));
        while !relay.table().offline().has_earlier(&hash) {
            tokio::task::yield_now().await;
        }
        for small in ["second", "third"] {
            assert_eq!(relay.post(&token('A'), small).await.0, OK);
        }
        assert_eq!(first.await.unwrap().0, OK);
        relay.online();
        let _drain = relay.drain();
        until("all three", || relay.waiting(&token('A')) == 0).await;
        let ran = relay.hub.ran();
        let ran: Vec<_> = ran.iter().map(|body| body.len()).collect();
        assert_eq!(ran, [large.len(), 6, 5], "round {round}");
    }
}

/// A sender that hangs up while its request waits for its turn does not let the next one pass those before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sender_that_hangs_up_leaves_the_order_as_it_is() {
    let relay = Arc::new(Relay::new(config()));
    relay.register(&keeping(&token('A'), DAY_SECS));
    let hash = super::super::registry::token_hash(&token('A'));
    let offline = Arc::clone(relay.table().offline());
    // The disk is busy until the end of this channel is dropped.
    let (disk, freed) = std::sync::mpsc::channel::<()>();
    let (taken, busy) = std::sync::mpsc::channel();
    let holder = Arc::clone(&offline);
    std::thread::spawn(move || {
        let _files = lock(&holder.files);
        taken.send(()).unwrap();
        let _ = freed.recv();
    });
    busy.recv().unwrap();
    let mut posts = Vec::new();
    for (n, body) in ["first", "second", "third"].into_iter().enumerate() {
        let sender = Arc::clone(&relay);
        posts.push(tokio::spawn(
            async move { sender.post(&token('A'), body).await },
        ));
        until("its place", || {
            let lines = lock(&offline.lines);
            lines.get(&hash).is_some_and(|line| line.len == n + 1)
        })
        .await;
    }
    posts[1].abort();
    until("the hang-up", || posts[1].is_finished()).await;
    drop(disk);
    until("all three", || relay.waiting(&token('A')) == 3).await;
    assert!(lock(&offline.lines).is_empty() || posts.iter().any(|post| !post.is_finished()));
    relay.online();
    let _drain = relay.drain();
    until("the drain", || relay.waiting(&token('A')) == 0).await;
    assert_eq!(relay.hub.ran(), ["first", "second", "third"]);
}

/// The Hub can not tell whether it ran one of them. That one is not deleted, and it does not stop the others.
#[tokio::test(start_paused = true)]
async fn a_delivery_that_may_have_run_is_set_aside_and_the_others_go_on() {
    let mut relay = Relay::new(OfflineConfig {
        route_items: 3,
        ..config()
    });
    relay.register(&keeping(&token('A'), DAY_SECS));
    for body in ["before", "unsure", "after"] {
        assert_eq!(relay.post(&token('A'), body).await.0, OK);
    }
    lock(&relay.hub.unsure).insert("unsure".into());
    relay.online();
    let drain = relay.drain();
    until("the others", || relay.hub.ran().len() == 2).await;
    until("an empty queue", || relay.waiting(&token('A')) == 0).await;
    drain.abort();
    assert_eq!(relay.hub.ran(), ["before", "after"]);
    assert_eq!((relay.records().len(), relay.set_aside()), (0, 1));
    let (_, _, body) = relay.post(&token('A'), "live").await;
    assert_eq!(body, r#"{"stored":true}"#);

    // It is asked for once and takes room until its time, also after a restart.
    let asked = |relay: &Relay| lock(&relay.hub.seen).len();
    relay.restart();
    let before = asked(&relay);
    let drain = relay.drain();
    tokio::time::sleep(std::time::Duration::from_secs(300)).await; // discipline-allow: test-fixed-sleep proves on the paused clock that nothing is sent
    drain.abort();
    assert_eq!((asked(&relay), relay.set_aside()), (before, 1));
    *lock(&relay.hub.state) = UplinkState::Offline;
    for body in ["one", "two"] {
        assert_eq!(relay.post(&token('A'), body).await.0, OK);
    }
    let full = relay.post(&token('A'), "three").await.0;
    assert_eq!(full, StatusCode::TOO_MANY_REQUESTS);
    relay.pass(24 * HOUR - 1);
    relay.table().sweep(relay.edge.now_ms());
    assert_eq!(relay.set_aside(), 1);
    relay.pass(1);
    relay.table().sweep(relay.edge.now_ms());
    assert_eq!((relay.records().len(), relay.set_aside()), (0, 0));
    assert_eq!(relay.post(&token('A'), "room again").await.0, OK);
}

/// The end of a rotation's grace is not the end of what the old address still has, a revocation is.
#[tokio::test(start_paused = true)]
async fn what_was_set_aside_goes_with_a_revoked_address_and_not_with_a_grace() {
    let relay = Relay::new(config());
    relay.register(&keeping(&token('A'), DAY_SECS));
    assert_eq!(relay.post(&token('A'), "unsure").await.0, OK);
    lock(&relay.hub.unsure).insert("unsure".into());
    relay.online();
    let _drain = relay.drain();
    until("the answer", || relay.set_aside() == 1).await;
    let mut next = keeping(&token('B'), DAY_SECS);
    next.hub_epoch += 1;
    relay
        .table()
        .rotate(&hub(), &next, HOST, 60, relay.edge.now_ms())
        .unwrap();
    relay.pass(HOUR);
    relay.table().sweep(relay.edge.now_ms());
    assert_eq!(relay.set_aside(), 1);
    relay.table().revoke(&hub(), ID, next.hub_epoch).unwrap();
    assert_eq!(relay.set_aside(), 0);
}
