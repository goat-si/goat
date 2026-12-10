//! Rule 6 of `http.rs`: the connector-level dispatch fence (Forge Track B Step 6A).
//!
//! A loopback server records every byte it receives, and a resolver holds the name lookup until
//! the test releases it, so a credential can change while a request waits for its connection.

use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use futures_util::future::BoxFuture;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Notify,
};

use super::*;
use crate::forge::{
    DispatchFence, ForgeBackendError, ForgeError, PullRequestRef, ScopedForgeBackend, State,
    credentials::{CredentialIdentity, CredentialMetadata, CredentialSnapshot},
};
use crate::secrets::SecretValue;

/// Accepts connections, records every byte, answers each request `200 {}` (keep-alive).
struct Server {
    addr: SocketAddr,
    bytes: Arc<Mutex<Vec<u8>>>,
    accepted: Arc<AtomicUsize>,
    closed: Arc<AtomicUsize>,
    /// When set, the server holds each answer until [Server::answer] is notified.
    hold: Option<Arc<Notify>>,
    /// Signalled whenever bytes arrive or a connection closes.
    events: Arc<Notify>,
}

impl Server {
    async fn start(hold: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Self {
            addr: listener.local_addr().unwrap(),
            bytes: Arc::default(),
            accepted: Arc::default(),
            closed: Arc::default(),
            events: Arc::new(Notify::new()),
            hold: hold.then(|| Arc::new(Notify::new())),
        };
        let (bytes, accepted, closed, gate, events) = (
            server.bytes.clone(),
            server.accepted.clone(),
            server.closed.clone(),
            server.hold.clone(),
            server.events.clone(),
        );
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                accepted.fetch_add(1, Ordering::SeqCst);
                let (bytes, closed, gate, events) =
                    (bytes.clone(), closed.clone(), gate.clone(), events.clone());
                tokio::spawn(async move {
                    let mut pending = Vec::new();
                    let mut buf = [0u8; 4096];
                    loop {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            closed.fetch_add(1, Ordering::SeqCst);
                            events.notify_waiters();
                            return;
                        }
                        bytes.lock().unwrap().extend_from_slice(&buf[..n]);
                        events.notify_waiters();
                        pending.extend_from_slice(&buf[..n]);
                        // One request per head; the tests send bodies small enough to arrive with it.
                        while let Some(end) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head =
                                String::from_utf8_lossy(&pending[..end]).to_ascii_lowercase();
                            let length = head
                                .lines()
                                .find_map(|line| line.strip_prefix("content-length:"))
                                .and_then(|value| value.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            if pending.len() < end + 4 + length {
                                break;
                            }
                            pending.drain(..end + 4 + length);
                            if let Some(gate) = &gate {
                                gate.notified().await;
                            }
                            let answer = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{}";
                            if socket.write_all(answer.as_bytes()).await.is_err() {
                                closed.fetch_add(1, Ordering::SeqCst);
                                events.notify_waiters();
                                return;
                            }
                        }
                    }
                });
            }
        });
        server
    }

    fn origin(&self) -> String {
        format!("http://forge.test:{}", self.addr.port())
    }

    /// Wait (bounded) until every accepted connection was closed, so no byte can still arrive.
    async fn settled(&self) {
        self.wait_until("connections never closed", || {
            self.closed.load(Ordering::SeqCst) >= self.accepted.load(Ordering::SeqCst)
        })
        .await;
    }

    /// Wait for `done`, re-checked on every server event, for at most 10 seconds.
    async fn wait_until(&self, what: &str, done: impl Fn() -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let event = self.events.notified();
            tokio::pin!(event);
            event.as_mut().enable();
            if done() {
                return;
            }
            tokio::time::timeout_at(deadline, event)
                .await
                .unwrap_or_else(|_| panic!("{what}"));
        }
    }

    fn received(&self) -> usize {
        self.bytes.lock().unwrap().len()
    }
}

/// Resolves every name to the server; when `waits`, only after [Resolver::release].
struct Resolver {
    addr: SocketAddr,
    waits: bool,
    asked: Arc<Notify>,
    release: Arc<Notify>,
}

impl Resolver {
    fn new(addr: SocketAddr, waits: bool) -> Arc<Self> {
        Arc::new(Self {
            addr,
            waits,
            asked: Arc::new(Notify::new()),
            release: Arc::new(Notify::new()),
        })
    }
}

impl Resolve for Resolver {
    fn resolve(&self, _: Name) -> Resolving {
        let (addr, waits) = (self.addr, self.waits);
        let (asked, release) = (self.asked.clone(), self.release.clone());
        Box::pin(async move {
            asked.notify_one();
            if waits {
                release.notified().await;
            }
            Ok(Box::new(std::iter::once(addr)) as Addrs)
        })
    }
}

fn client(server: &Server, resolver: Arc<Resolver>) -> ForgeHttpClient {
    let config = ForgeHttpConfig {
        system_proxy: false,
        read_retries: 0,
        ..ForgeHttpConfig::default()
    };
    ForgeHttpClient::with_resolver(&server.origin(), config, resolver).unwrap()
}

fn snapshot() -> CredentialSnapshot {
    CredentialSnapshot::external(
        CredentialMetadata {
            provider: "github".into(),
            origin: "https://github.com".into(),
            account: Some("octo".into()),
            secret_kind: None,
        },
        SecretValue::new("fence-test-token"),
    )
    .unwrap()
}

/// A fence that holds until the returned switch is set.
fn fence() -> (DispatchFence, Arc<AtomicBool>) {
    let invalidated = Arc::new(AtomicBool::new(false));
    let fence = DispatchFence {
        snapshot: snapshot(),
        state: Arc::new(Mutex::new(State::default())),
        invalidated: invalidated.clone(),
    };
    (fence, invalidated)
}

fn post(client: &ForgeHttpClient) -> ForgeRequest {
    ForgeRequest::post(client.url("/write").unwrap())
        .auth(ForgeAuth::bearer(&SecretValue::new("fence-test-token")))
        .json(&json!({"title": "x"}))
}

fn get(client: &ForgeHttpClient) -> ForgeRequest {
    ForgeRequest::get(client.url("/read").unwrap())
        .auth(ForgeAuth::bearer(&SecretValue::new("fence-test-token")))
}

/// Start `send`, revoke the fence while the name lookup waits, then let the lookup answer.
async fn revoke_while_resolving<T: Send + 'static>(
    resolver: &Resolver,
    invalidated: &AtomicBool,
    send: BoxFuture<'static, T>,
) -> T {
    let sending = tokio::spawn(send);
    tokio::time::timeout(Duration::from_secs(10), resolver.asked.notified())
        .await
        .expect("the request asked for its name");
    invalidated.store(true, Ordering::SeqCst);
    resolver.release.notify_one();
    tokio::time::timeout(Duration::from_secs(20), sending)
        .await
        .expect("send finished")
        .unwrap()
}

// RED-first: without the connector check the POST leaves once the lookup answers.
#[tokio::test]
async fn a_mutation_revoked_while_its_connection_is_opened_writes_nothing() {
    let server = Server::start(false).await;
    let resolver = Resolver::new(server.addr, true);
    let client = client(&server, resolver.clone());
    let (fence, invalidated) = fence();
    let request = post(&client).fence(fence);
    let sender = client.clone();
    let answer = revoke_while_resolving(
        &resolver,
        &invalidated,
        Box::pin(async move { sender.send(request).await.map(|_| ()) }),
    )
    .await;
    assert_eq!(answer, Err(ForgeHttpError::Fenced(ForgeError::Invalidated)));
    assert_eq!(
        ForgeError::from(ForgeHttpError::Fenced(ForgeError::Invalidated)),
        ForgeError::Invalidated
    );
    server.settled().await;
    assert_eq!(server.received(), 0, "no request byte reached the socket");
}

// The ambient fence of a dispatch ([fenced]) covers a read the same way.
#[tokio::test]
async fn a_read_under_the_ambient_fence_revoked_while_connecting_writes_nothing() {
    let server = Server::start(false).await;
    let resolver = Resolver::new(server.addr, true);
    let client = client(&server, resolver.clone());
    let (fence, invalidated) = fence();
    let request = get(&client);
    let sender = client.clone();
    let answer = revoke_while_resolving(
        &resolver,
        &invalidated,
        Box::pin(fenced(fence, async move {
            sender.send(request).await.map(|_| ())
        })),
    )
    .await;
    assert_eq!(answer, Err(ForgeHttpError::Fenced(ForgeError::Invalidated)));
    server.settled().await;
    assert_eq!(server.received(), 0, "no request byte reached the socket");
}

#[tokio::test]
async fn a_fence_that_holds_sends_and_unfenced_reads_reuse_one_connection() {
    let server = Server::start(false).await;
    let client = client(&server, Resolver::new(server.addr, false));
    let (fence, _) = fence();
    let answer = client
        .send(post(&client).fence(fence.clone()))
        .await
        .unwrap();
    assert_eq!(answer.status(), 200);
    let answer = fenced(fence, client.send(get(&client))).await.unwrap();
    assert_eq!(answer.status(), 200);
    let before = server.accepted.load(Ordering::SeqCst);
    for _ in 0..3 {
        assert_eq!(client.send(get(&client)).await.unwrap().status(), 200);
    }
    // The pooled reads share at most one new connection (the fenced read's may be reused).
    assert!(server.accepted.load(Ordering::SeqCst) <= before + 1);
}

#[tokio::test]
async fn fenced_mutations_never_reuse_a_pooled_connection() {
    let server = Server::start(false).await;
    let client = client(&server, Resolver::new(server.addr, false));
    assert_eq!(client.send(get(&client)).await.unwrap().status(), 200);
    let (fence, _) = fence();
    for _ in 0..2 {
        let answer = client
            .send(post(&client).fence(fence.clone()))
            .await
            .unwrap();
        assert_eq!(answer.status(), 200);
    }
    assert_eq!(server.accepted.load(Ordering::SeqCst), 3);
}

// A read that already left (e.g. on a pooled connection) is dropped when the fence fails before
// its answer is used.
#[tokio::test]
async fn a_read_answered_after_its_fence_failed_is_dropped() {
    let server = Server::start(true).await;
    let client = client(&server, Resolver::new(server.addr, false));
    let (fence, invalidated) = fence();
    let request = get(&client).fence(fence).conditional();
    let request = request.credential(snapshot().identity());
    let sender = client.clone();
    let sending = tokio::spawn(async move { sender.send(request).await.map(|_| ()) });
    server
        .wait_until("request never arrived", || server.received() > 0)
        .await;
    invalidated.store(true, Ordering::SeqCst);
    server.hold.as_ref().unwrap().notify_one();
    let answer = tokio::time::timeout(Duration::from_secs(20), sending)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(answer, Err(ForgeHttpError::Fenced(ForgeError::Invalidated)));
    assert_eq!(client.conditional_entries(), 0, "nothing cached");
}

/// A native backend whose write sends one request through the client with no fence of its own.
struct Unfenced(ForgeHttpClient);

impl ScopedForgeBackend for Unfenced {
    fn dispatch(
        &self,
        _: &PullRequestRef,
        _: &crate::forge::ExecutionContext,
        _: &CredentialIdentity,
        _: &SecretValue,
    ) -> Result<
        BoxFuture<'static, Result<goat2_contracts::PullRequestSummary, ForgeBackendError>>,
        ForgeBackendError,
    > {
        Err(Box::new(ForgeError::Unavailable))
    }
    fn dispatch_pr_write(
        &self,
        _: &PullRequestRef,
        _: &str,
        _: &Value,
        _: &CredentialIdentity,
        _: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<Value, ForgeBackendError>>, ForgeBackendError> {
        let client = self.0.clone();
        Ok(Box::pin(async move {
            client
                .send(post(&client))
                .await
                .map(|_| json!({}))
                .map_err(|error| Box::new(ForgeError::from(error)) as ForgeBackendError)
        }))
    }
}

impl NativeForgeBackend for Unfenced {}

// The router puts the dispatch's fence around the provider's work, so a provider that sends
// without naming the fence is still covered.
#[tokio::test]
async fn the_router_fences_every_native_dispatch() {
    let server = Server::start(false).await;
    let resolver = Resolver::new(server.addr, true);
    let backend = Arc::new(Unfenced(client(&server, resolver.clone())));
    let router = Arc::new(RouterForgeBackend::with_backends(
        None,
        Ok(NativeSelection::all()),
        [(
            NativeProvider::Github,
            backend as Arc<dyn NativeForgeBackend>,
        )],
    ));
    let (fence, invalidated) = fence();
    let snapshot = snapshot();
    let pull_request = PullRequestRef {
        cwd: "/repo".into(),
        host: "github.com".into(),
        repository: "acme/repo".into(),
        number: std::num::NonZeroU32::new(7).unwrap(),
    };
    let dispatched = router
        .dispatch_pr_write(
            &pull_request,
            "pr.comment",
            &json!({}),
            snapshot.identity(),
            None,
            fence,
        )
        .unwrap_or_else(|_| panic!("dispatch accepted"));
    let answer = revoke_while_resolving(&resolver, &invalidated, dispatched).await;
    let error = answer.expect_err("refused");
    assert_eq!(
        *error.downcast::<ForgeError>().unwrap(),
        ForgeError::Invalidated
    );
    server.settled().await;
    assert_eq!(server.received(), 0, "no request byte reached the socket");
}
