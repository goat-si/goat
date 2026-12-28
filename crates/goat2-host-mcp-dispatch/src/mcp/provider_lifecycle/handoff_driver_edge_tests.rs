//! Narrow windows of [SignInHandoffDriver]: a claim that wins while the receiver leaves, a machine without IPv6, and the
//! suffix some pages add to the state.

use std::io::{Error, ErrorKind};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use super::http::bind_loopback_listeners;
use super::*;

const PATIENCE: Duration = Duration::from_secs(10);

/// Counts what it is given and accepts it.
#[derive(Default)]
struct Counting(AtomicUsize);

#[async_trait]
impl ProviderAuthRespondSink for Counting {
    async fn deliver(&self, _delivery: HandoffDelivery) -> Result<(), SinkDeliveryError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn spec(origin: String, state: &str, allow_state_suffix: bool) -> HandoffSessionSpec {
    HandoffSessionSpec {
        flow_id: "f".to_owned(),
        expected_state: ZeroizingString::new(state),
        allow_state_suffix,
        expected_origin: origin,
        expected_path: "/cb".to_owned(),
        target: HandoffDeliveryTarget::CallbackUrl {
            instance_id: ProviderInstanceId::new("codex"),
            machine: None,
        },
    }
}

/// Where the claim of the connection stands while the receiver leaves its loop.
#[derive(PartialEq)]
enum Step {
    /// Time is read as usual.
    Free,
    /// The next read is the claim's. It keeps the time it got and stops there.
    HoldNext,
    Held,
    /// The receiver saw the end of the session, so the claim goes on.
    Left,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_claim_that_wins_while_the_receiver_leaves_is_still_delivered() {
    let now = Arc::new(AtomicU64::new(1_000));
    let reads = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new((Mutex::new(Step::Free), Condvar::new()));
    let clock: MonotonicClock = {
        let (now, reads, gate) = (Arc::clone(&now), Arc::clone(&reads), Arc::clone(&gate));
        Arc::new(move || {
            let (step, changed) = &*gate;
            let mut step = step.lock().unwrap();
            let read = now.load(Ordering::SeqCst);
            reads.fetch_add(1, Ordering::SeqCst);
            if *step == Step::HoldNext {
                *step = Step::Held;
                changed.notify_all();
                // The runtime moves its other work to another thread meanwhile.
                let waited = tokio::task::block_in_place(|| {
                    changed.wait_timeout_while(step, PATIENCE, |s| *s != Step::Left)
                });
                assert!(!waited.unwrap().1.timed_out(), "the receiver never left");
            } else if *step == Step::Held && read > HANDOFF_SESSION_TTL_MS {
                *step = Step::Left;
                changed.notify_all();
            }
            read
        })
    };
    let sink = Arc::new(Counting::default());
    let driver = Arc::new(SignInHandoffDriver::with_clock(sink.clone(), clock));
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    driver
        .register_session(spec(format!("http://127.0.0.1:{port}"), "STATE", false))
        .unwrap();
    let at = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let receiver = driver.bind_loopback_receiver("f", at).unwrap();
    let served = tokio::spawn(receiver.run_until_terminal());

    let mut browser = TcpStream::connect(at).await.unwrap();
    // The time is read to register, to bind, before the first connection and after it. The claim is the next to read it.
    let took_it = async {
        while reads.load(Ordering::SeqCst) < 4 {
            tokio::time::sleep(Duration::from_millis(5)).await; // discipline-allow: test-fixed-sleep polling step of a bounded wait
        }
    };
    let took_it = tokio::time::timeout(PATIENCE, took_it).await;
    assert!(took_it.is_ok(), "the receiver never took the connection");
    *gate.0.lock().unwrap() = Step::HoldNext;
    let get = format!("GET /cb?code=c&state=STATE HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
    browser.write_all(get.as_bytes()).await.unwrap();
    let held = {
        let gate = Arc::clone(&gate);
        tokio::task::spawn_blocking(move || {
            let step = gate.0.lock().unwrap();
            let waited = gate
                .1
                .wait_timeout_while(step, PATIENCE, |s| *s != Step::Held);
            !waited.unwrap().1.timed_out()
        })
    };
    assert!(held.await.unwrap(), "the claim never read the time");
    // The session ends for the receiver, which another connection wakes.
    now.store(1_000 + HANDOFF_SESSION_TTL_MS, Ordering::SeqCst);
    let _wakes = TcpStream::connect(at).await.unwrap();

    let outcome = tokio::time::timeout(PATIENCE, served)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(outcome, HandoffOutcome::Accepted);
    assert_eq!(sink.0.load(Ordering::SeqCst), 1);
    let mut page = String::new();
    browser.read_to_string(&mut page).await.unwrap();
    assert!(page.starts_with("HTTP/1.1 200 OK"), "{page}");
}

#[test]
fn localhost_needs_no_ipv6_but_never_shares_its_port() {
    #[cfg(unix)]
    let no_family = libc::EAFNOSUPPORT;
    #[cfg(not(unix))]
    let no_family = 10047;
    let at = SocketAddr::from((Ipv4Addr::LOCALHOST, 45_123));
    let bound = |v6: fn(i32) -> Error| {
        bind_loopback_listeners(true, at, |addr| match addr {
            SocketAddr::V4(_) => Ok(addr),
            SocketAddr::V6(_) => Err(v6(no_family)),
        })
    };
    assert_eq!(bound(Error::from_raw_os_error), Ok(vec![at]));
    assert_eq!(bound(|_| ErrorKind::AddrNotAvailable.into()), Ok(vec![at]));
    for taken in [ErrorKind::AddrInUse, ErrorKind::PermissionDenied] {
        let refused = bind_loopback_listeners(true, at, |addr| match addr {
            SocketAddr::V4(_) => Ok(addr),
            SocketAddr::V6(_) => Err(taken.into()),
        });
        assert_eq!(refused, Err(HandoffRegisterError::InvalidOrigin));
    }
}

#[tokio::test]
async fn a_state_suffix_is_taken_only_where_the_page_may_add_one() {
    let long = format!("STATE_{}", "a".repeat(64));
    for (allowed, state, accepted) in [
        (true, "STATE", true),
        (true, "STATE_ls", true),
        (true, "STATE/x", false),
        (true, "STATE%C3%A9", false),
        (true, long.as_str(), false),
        (true, "STAT", false),
        (true, "OTHER_ls", false),
        (false, "STATE_ls", false),
    ] {
        let sink = Arc::new(Counting::default());
        let driver = SignInHandoffDriver::new(sink.clone());
        let origin = "http://localhost:45123".to_owned();
        driver
            .register_session(spec(origin, "STATE", allowed))
            .unwrap();
        let url = format!("http://localhost:45123/cb?code=c&state={state}");
        let outcome = driver.handle_callback("f", &url).await;
        assert_eq!(
            outcome == HandoffOutcome::Accepted,
            accepted,
            "{allowed} {state}"
        );
        assert_eq!(sink.0.load(Ordering::SeqCst), usize::from(accepted));
    }
}
