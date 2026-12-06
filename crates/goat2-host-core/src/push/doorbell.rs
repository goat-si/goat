use super::{
    config::PushRelayConfig,
    credentials::{self, CredError, PushCredentials},
    sign::{PushKind, build_notify, random_event_id},
};
use crate::core::{
    Host, Inner,
    presence::{PresenceProbe, should_ring},
};
use futures_util::future::BoxFuture;
use goat2_contracts::ThreadId;
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Notify;

pub struct DoorbellEvent {
    pub kind: PushKind,
    pub thread_id: ThreadId,
}
pub trait OutputGate: Send + Sync {
    fn allowed<'a>(&'a self, thread: &'a ThreadId) -> BoxFuture<'a, bool>;
}
pub struct HostOutputGate(pub Weak<Inner>);
impl OutputGate for HostOutputGate {
    fn allowed<'a>(&'a self, thread: &'a ThreadId) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            match self.0.upgrade() {
                Some(inner) => crate::bot::output_allowed(&Host { inner }, thread)
                    .await
                    .is_ok(),
                None => false,
            }
        })
    }
}
pub trait CredentialSource: Send + Sync {
    fn load(&self) -> Result<PushCredentials, CredError>;
}
pub struct PenCredentials {
    pub pen_home: PathBuf,
    pub account_override: Option<String>,
}
impl CredentialSource for PenCredentials {
    fn load(&self) -> Result<PushCredentials, CredError> {
        credentials::load(&self.pen_home, self.account_override.as_deref())
    }
}
#[derive(Default, Clone, Copy, Debug)]
pub struct DoorbellStats {
    pub sent: u64,
    pub skipped_gate: u64,
    pub skipped_presence: u64,
    pub skipped_creds: u64,
    pub dropped_overflow: u64,
    pub failed: u64,
}
#[derive(Clone, Copy)]
pub struct Timeouts {
    pub connect: Duration,
    pub total: Duration,
    pub backoff_base: Duration,
}
impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(5),
            total: Duration::from_secs(10),
            backoff_base: Duration::from_secs(1),
        }
    }
}
struct State {
    queue: VecDeque<DoorbellEvent>,
    stats: DoorbellStats,
}
struct Shared {
    state: Mutex<State>,
    notify: Arc<Notify>,
}
fn retry_after(headers: &reqwest::header::HeaderMap) -> Duration {
    Duration::from_secs(
        headers
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(1)
            .min(5),
    )
}
pub struct Doorbell {
    shared: Option<Arc<Shared>>,
    #[cfg(test)]
    recorded: Option<Arc<Mutex<Vec<PushKind>>>>,
}
impl Drop for Doorbell {
    fn drop(&mut self) {
        if let Some(s) = &self.shared {
            s.notify.notify_one();
        }
    }
}
impl Doorbell {
    pub fn disabled() -> Self {
        Self {
            shared: None,
            #[cfg(test)]
            recorded: None,
        }
    }
    #[cfg(test)]
    pub(crate) fn recording(recorded: Arc<Mutex<Vec<PushKind>>>) -> Self {
        Self {
            shared: None,
            recorded: Some(recorded),
        }
    }
    pub fn spawn(
        cfg: PushRelayConfig,
        creds: Arc<dyn CredentialSource>,
        gate: Arc<dyn OutputGate>,
        presence: Arc<dyn PresenceProbe>,
    ) -> Self {
        Self::spawn_with(cfg, creds, gate, presence, Timeouts::default())
    }
    pub fn spawn_with(
        cfg: PushRelayConfig,
        creds: Arc<dyn CredentialSource>,
        gate: Arc<dyn OutputGate>,
        presence: Arc<dyn PresenceProbe>,
        timeouts: Timeouts,
    ) -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(timeouts.connect)
            .timeout(timeouts.total)
            .build()
            .expect("push HTTP client");
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                queue: VecDeque::new(),
                stats: DoorbellStats::default(),
            }),
            notify: Arc::new(Notify::new()),
        });
        tokio::spawn(worker(
            Arc::downgrade(&shared),
            shared.notify.clone(),
            cfg,
            creds,
            gate,
            presence,
            client,
            timeouts,
        ));
        Self {
            shared: Some(shared),
            #[cfg(test)]
            recorded: None,
        }
    }
    pub fn ring(&self, ev: DoorbellEvent) {
        #[cfg(test)]
        if let Some(recorded) = &self.recorded {
            recorded.lock().unwrap().push(ev.kind);
            return;
        }
        let Some(shared) = &self.shared else { return };
        let mut state = shared.state.lock().unwrap();
        if state.queue.len() == 256 {
            state.stats.dropped_overflow += 1;
            if let Some(i) = state
                .queue
                .iter()
                .position(|e| e.kind == PushKind::BotReply)
            {
                state.queue.remove(i);
            } else {
                return;
            }
        }
        state.queue.push_back(ev);
        drop(state);
        shared.notify.notify_one();
    }
    pub fn stats(&self) -> DoorbellStats {
        self.shared
            .as_ref()
            .map_or_else(DoorbellStats::default, |s| s.state.lock().unwrap().stats)
    }
}
#[allow(clippy::too_many_arguments)]
async fn worker(
    shared: Weak<Shared>,
    notify: Arc<Notify>,
    cfg: PushRelayConfig,
    creds: Arc<dyn CredentialSource>,
    gate: Arc<dyn OutputGate>,
    presence: Arc<dyn PresenceProbe>,
    client: reqwest::Client,
    timeouts: Timeouts,
) {
    while let Some(s) = shared.upgrade() {
        let ev = {
            let mut state = s.state.lock().unwrap();
            match state
                .queue
                .iter()
                .position(|e| e.kind == PushKind::NeedsYou)
            {
                Some(i) => state.queue.remove(i),
                None => state.queue.pop_front(),
            }
        };
        let Some(ev) = ev else {
            drop(s);
            notify.notified().await;
            continue;
        };
        if !gate.allowed(&ev.thread_id).await {
            s.state.lock().unwrap().stats.skipped_gate += 1;
            continue;
        }
        if !should_ring(ev.kind, presence.idle_for(), cfg.suppress_window) {
            s.state.lock().unwrap().stats.skipped_presence += 1;
            continue;
        }
        let source = creds.clone();
        let credentials = match tokio::task::spawn_blocking(move || source.load()).await {
            Ok(Ok(c)) => c,
            result => {
                let mut state = s.state.lock().unwrap();
                state.stats.skipped_creds += 1;
                if state.stats.skipped_creds.is_power_of_two() {
                    tracing::warn!(kind = ?result.err().map(|_| "loader task failed").unwrap_or("credentials invalid"), count = state.stats.skipped_creds, "push credentials unavailable");
                }
                continue;
            }
        };
        let event_id = random_event_id();
        let mut success = false;
        for attempt in 1..=3 {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .min(i64::MAX as u128) as i64;
            let body = build_notify(
                &credentials.signer,
                &credentials.account_id,
                ev.kind,
                None,
                None,
                now,
                &event_id,
            );
            let result = client
                .post(format!("{}/v1/push/notify", cfg.base_url))
                .bearer_auth(&credentials.token)
                .json(&body)
                .send()
                .await;
            let delay = match result {
                Ok(response) if response.status().is_success() => {
                    success = true;
                    None
                }
                Ok(response) if response.status().as_u16() == 429 => {
                    Some(retry_after(response.headers()))
                }
                Ok(response) if response.status().is_server_error() => {
                    Some(timeouts.backoff_base * (1 << (attempt - 1)))
                }
                Ok(_) => None,
                Err(_) => Some(timeouts.backoff_base * (1 << (attempt - 1))),
            };
            if attempt == 3 || delay.is_none() {
                break;
            }
            tokio::time::sleep(delay.unwrap()).await;
        }
        let mut state = s.state.lock().unwrap();
        if success {
            state.stats.sent += 1
        } else {
            state.stats.failed += 1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        core::presence::FixedProbe,
        push::sign::{SeedSigner, notify_message},
    };
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        sync::mpsc,
    };
    #[test]
    fn retry_after_is_capped_at_five_seconds() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::RETRY_AFTER, "30".parse().unwrap());
        assert_eq!(retry_after(&headers), Duration::from_secs(5));
        headers.insert(reqwest::header::RETRY_AFTER, "2".parse().unwrap());
        assert_eq!(retry_after(&headers), Duration::from_secs(2));
    }
    struct Credentials;
    impl CredentialSource for Credentials {
        fn load(&self) -> Result<PushCredentials, CredError> {
            Ok(PushCredentials {
                signer: SeedSigner::new(&[7; 32]),
                token: "fake-token".into(),
                account_id: "account".into(),
            })
        }
    }
    struct Gate(bool);
    impl OutputGate for Gate {
        fn allowed<'a>(&'a self, _: &'a ThreadId) -> BoxFuture<'a, bool> {
            Box::pin(async move { self.0 })
        }
    }
    struct BlockingGate {
        entered: Arc<Notify>,
        release: Arc<Notify>,
        first: std::sync::atomic::AtomicBool,
    }
    impl OutputGate for BlockingGate {
        fn allowed<'a>(&'a self, _: &'a ThreadId) -> BoxFuture<'a, bool> {
            Box::pin(async move {
                if self.first.swap(false, std::sync::atomic::Ordering::SeqCst) {
                    self.entered.notify_one();
                    self.release.notified().await;
                }
                true
            })
        }
    }
    fn event(kind: PushKind) -> DoorbellEvent {
        DoorbellEvent {
            kind,
            thread_id: ThreadId::new("SECRET-CHAT-TEXT-bot-name"),
        }
    }
    fn setup(url: String, gate: Arc<dyn OutputGate>, idle: Option<Duration>) -> Doorbell {
        Doorbell::spawn_with(
            PushRelayConfig {
                base_url: url,
                account_override: None,
                suppress_window: Duration::from_secs(60),
            },
            Arc::new(Credentials),
            gate,
            Arc::new(FixedProbe(idle)),
            Timeouts {
                connect: Duration::from_millis(200),
                total: Duration::from_millis(200),
                backoff_base: Duration::from_millis(1),
            },
        )
    }
    async fn relay(
        responses: Vec<String>,
    ) -> (
        String,
        mpsc::UnboundedReceiver<(String, serde_json::Value)>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let mut n = 0;
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let header_end;
                loop {
                    let Ok(count) = stream.read(&mut tmp).await else {
                        return;
                    };
                    if count == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..count]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = pos + 4;
                        break;
                    }
                }
                let headers = String::from_utf8(buf[..header_end].to_vec()).unwrap();
                let len: usize = headers
                    .lines()
                    .find_map(|l| {
                        l.split_once(':')
                            .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                            .map(|(_, v)| v.trim().parse().unwrap())
                    })
                    .unwrap();
                while buf.len() < header_end + len {
                    let count = stream.read(&mut tmp).await.unwrap();
                    if count == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..count]);
                }
                let body = serde_json::from_slice(&buf[header_end..header_end + len]).unwrap();
                let _ = tx.send((headers, body));
                let response = responses.get(n).or_else(|| responses.last()).unwrap();
                n += 1;
                if response == "hang" {
                    tokio::spawn(async move {
                        let mut b = [0; 1];
                        let _ = stream.read(&mut b).await;
                    });
                    continue;
                }
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
        (url, rx, task)
    }
    fn response(code: &str, extra: &str) -> String {
        format!("HTTP/1.1 {code}\r\nContent-Length: 0\r\nConnection: close\r\n{extra}\r\n")
    }
    async fn receive(
        rx: &mut mpsc::UnboundedReceiver<(String, serde_json::Value)>,
    ) -> (String, serde_json::Value) {
        tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap()
    }
    async fn wait_for(d: &Doorbell, f: impl Fn(DoorbellStats) -> bool) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !f(d.stats()) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
    fn verify(body: &serde_json::Value) {
        let s = |key: &str| body[key].as_str().unwrap();
        let key = URL_SAFE_NO_PAD.decode(s("pubKey")).unwrap();
        let sig = URL_SAFE_NO_PAD.decode(s("signature")).unwrap();
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
            .verify(
                &notify_message(
                    s("accountId"),
                    s("eventId"),
                    s("kind"),
                    &[],
                    None,
                    None,
                    body["tsMs"].as_i64().unwrap(),
                ),
                &sig,
            )
            .unwrap();
    }
    #[tokio::test]
    async fn zero_knowledge_body() {
        let (url, mut rx, task) = relay(vec![response("202 Accepted", "")]).await;
        let d = setup(url, Arc::new(Gate(true)), None);
        d.ring(event(PushKind::BotReply));
        let (headers, body) = receive(&mut rx).await;
        assert!(headers.starts_with("POST /v1/push/notify HTTP/1.1\r\n"));
        assert!(
            headers
                .to_ascii_lowercase()
                .contains("authorization: bearer fake-token")
        );
        let mut keys: Vec<_> = body
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "accountId",
                "eventId",
                "kind",
                "pubKey",
                "signature",
                "tsMs"
            ]
        );
        assert!(!body.to_string().contains("SECRET-CHAT-TEXT"));
        assert!(!body.to_string().contains("bot-name"));
        verify(&body);
        task.abort();
    }
    #[tokio::test]
    async fn presence() {
        let (url, mut rx, task) = relay(vec![response("202 Accepted", "")]).await;
        let d = setup(
            url.clone(),
            Arc::new(Gate(true)),
            Some(Duration::from_secs(10)),
        );
        d.ring(event(PushKind::BotReply));
        wait_for(&d, |s| s.skipped_presence == 1).await;
        assert!(rx.try_recv().is_err());
        let d = setup(
            url.clone(),
            Arc::new(Gate(true)),
            Some(Duration::from_secs(120)),
        );
        d.ring(event(PushKind::BotReply));
        receive(&mut rx).await;
        let d = setup(url, Arc::new(Gate(true)), Some(Duration::ZERO));
        d.ring(event(PushKind::NeedsYou));
        receive(&mut rx).await;
        task.abort();
    }
    #[tokio::test]
    async fn gate_fenced() {
        let (url, mut rx, task) = relay(vec![response("202 Accepted", "")]).await;
        let d = setup(url, Arc::new(Gate(false)), None);
        d.ring(event(PushKind::NeedsYou));
        wait_for(&d, |s| s.skipped_gate == 1).await;
        assert!(rx.try_recv().is_err());
        task.abort();
    }
    #[tokio::test]
    async fn redirect_not_followed() {
        let (second, mut rx2, task2) = relay(vec![response("202 Accepted", "")]).await;
        let (url, mut rx, task) = relay(vec![response(
            "302 Found",
            &format!("Location: {second}/steal\r\n"),
        )])
        .await;
        let d = setup(url, Arc::new(Gate(true)), None);
        d.ring(event(PushKind::NeedsYou));
        receive(&mut rx).await;
        wait_for(&d, |s| s.failed == 1).await;
        assert!(rx2.try_recv().is_err());
        task.abort();
        task2.abort();
    }
    #[tokio::test]
    async fn slow_relay_never_blocks_ring() {
        let (url, mut rx, task) = relay(vec!["hang".into()]).await;
        let d = setup(url, Arc::new(Gate(true)), None);
        let start = std::time::Instant::now();
        for _ in 0..300 {
            d.ring(event(PushKind::BotReply));
        }
        assert!(start.elapsed() < Duration::from_millis(250));
        receive(&mut rx).await;
        wait_for(&d, |s| s.failed >= 1).await;
        task.abort();
    }
    #[tokio::test]
    async fn overflow_keeps_needs_you() {
        let (url, mut rx, task) = relay(vec![response("202 Accepted", "")]).await;
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let d = setup(
            url,
            Arc::new(BlockingGate {
                entered: entered.clone(),
                release: release.clone(),
                first: std::sync::atomic::AtomicBool::new(true),
            }),
            None,
        );
        d.ring(event(PushKind::BotReply));
        entered.notified().await;
        for _ in 0..256 {
            d.ring(event(PushKind::BotReply));
        }
        for _ in 0..3 {
            d.ring(event(PushKind::NeedsYou));
        }
        assert_eq!(d.stats().dropped_overflow, 3);
        release.notify_one();
        let mut needs = 0;
        for _ in 0..257 {
            let (_, body) = receive(&mut rx).await;
            if body["kind"] == "needs_you" {
                needs += 1;
            }
        }
        assert_eq!(needs, 3);
        task.abort();
    }
    #[tokio::test]
    async fn needs_you_precedes_queued_bot_replies() {
        let (url, mut rx, task) = relay(vec![response("202 Accepted", "")]).await;
        let d = setup(url, Arc::new(Gate(true)), None);
        for _ in 0..5 {
            d.ring(event(PushKind::BotReply));
        }
        d.ring(event(PushKind::NeedsYou));
        let (_, body) = receive(&mut rx).await;
        assert_eq!(body["kind"], "needs_you");
        task.abort();
    }
    #[tokio::test]
    async fn retry_429_reuses_event_id() {
        let (url, mut rx, task) = relay(vec![
            response("429 Too Many Requests", "Retry-After: 0\r\n"),
            response("202 Accepted", ""),
        ])
        .await;
        let d = setup(url, Arc::new(Gate(true)), None);
        d.ring(event(PushKind::NeedsYou));
        let (_, a) = receive(&mut rx).await;
        let (_, b) = receive(&mut rx).await;
        assert_eq!(a["eventId"], b["eventId"]);
        verify(&a);
        verify(&b);
        wait_for(&d, |s| s.sent == 1).await;
        task.abort();
    }
    #[tokio::test]
    async fn disabled() {
        let d = Doorbell::disabled();
        d.ring(event(PushKind::NeedsYou));
        assert_eq!(d.stats().sent, 0);
    }
}
