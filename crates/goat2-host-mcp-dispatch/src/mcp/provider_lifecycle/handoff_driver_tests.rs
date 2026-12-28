//! C4 security, canary-leak, negative validation, replay, TTL, and HTTP `Cache-Control: no-store`
//! tests for [`SignInHandoffDriver`].

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::{MachineRef, ProviderInstanceId};
use goat2_host_secrets::ZeroizingString;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::*;

const CANARY_CODE: &str = "CANARY_OAUTH_CODE_998877";
const CANARY_STATE: &str = "CANARY_OAUTH_STATE_554433";
const CANARY_TOKEN: &str = "CANARY_ACCESS_TOKEN_112233";

struct FakeClock {
    now_ms: Arc<AtomicU64>,
}

impl FakeClock {
    fn new(start_ms: u64) -> (Self, MonotonicClock) {
        let now_ms = Arc::new(AtomicU64::new(start_ms));
        let reader = Arc::clone(&now_ms);
        let clock: MonotonicClock = Arc::new(move || reader.load(Ordering::SeqCst));
        (Self { now_ms }, clock)
    }

    fn advance_ms(&self, delta_ms: u64) {
        self.now_ms.fetch_add(delta_ms, Ordering::SeqCst);
    }
}

#[derive(Clone)]
enum MockSinkBehavior {
    Accept,
    Reject,
    Timeout,
}

struct RecordedDelivery {
    flow_id: String,
    instance_id: String,
    delivered_secret: String,
    debug_text: String,
}

struct MockSink {
    behavior: Mutex<MockSinkBehavior>,
    deliveries: Mutex<Vec<RecordedDelivery>>,
    calls: AtomicUsize,
}

impl MockSink {
    fn new(behavior: MockSinkBehavior) -> Arc<Self> {
        Arc::new(Self {
            behavior: Mutex::new(behavior),
            deliveries: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
        })
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn take_deliveries(&self) -> Vec<RecordedDelivery> {
        std::mem::take(&mut *self.deliveries.lock().unwrap())
    }
}

#[async_trait]
impl ProviderAuthRespondSink for MockSink {
    async fn deliver(&self, delivery: HandoffDelivery) -> Result<(), SinkDeliveryError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let debug_text = format!("{delivery:?}");
        let delivered_secret = match &delivery.payload {
            HandoffCallbackPayload::CredentialCode { code, .. } => code.as_str().to_owned(),
            HandoffCallbackPayload::CallbackUrl { callback_url } => {
                callback_url.as_str().to_owned()
            }
        };
        self.deliveries.lock().unwrap().push(RecordedDelivery {
            flow_id: delivery.flow_id.clone(),
            instance_id: delivery.instance_id.as_str().to_owned(),
            delivered_secret,
            debug_text,
        });
        let mode = self.behavior.lock().unwrap().clone();
        match mode {
            MockSinkBehavior::Accept => Ok(()),
            MockSinkBehavior::Reject => Err(SinkDeliveryError::Rejected),
            MockSinkBehavior::Timeout => Err(SinkDeliveryError::Timeout),
        }
    }
}

fn default_spec(flow_id: &str) -> HandoffSessionSpec {
    HandoffSessionSpec {
        flow_id: flow_id.to_owned(),
        expected_state: ZeroizingString::new(CANARY_STATE),
        allow_state_suffix: false,
        expected_origin: "http://127.0.0.1:45123".to_owned(),
        expected_path: "/auth/callback".to_owned(),
        target: HandoffDeliveryTarget::CredentialCode {
            instance_id: ProviderInstanceId::new("antigravity"),
            interaction_id: "inter-1".to_owned(),
            field_name: "code".to_owned(),
            machine: None,
        },
    }
}

fn assert_no_canary(surface: &str, text: &str) {
    for needle in [CANARY_CODE, CANARY_STATE, CANARY_TOKEN] {
        assert!(
            !text.contains(needle),
            "SECURITY LEAK on {surface}: canary `{needle}` appeared in `{text}`"
        );
    }
}

/// Capturing `tracing` writer to prove zero canary bytes are emitted to logs.
#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl LogBuffer {
    fn contents(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

struct LogWriter(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuffer {
    type Writer = LogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        LogWriter(Arc::clone(&self.0))
    }
}

#[tokio::test]
async fn canary_secret_never_leaks_across_outcome_debug_display_json_logs_or_errors() {
    let logs = LogBuffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let (_fake_clock, clock) = FakeClock::new(1_000);
    let sink = MockSink::new(MockSinkBehavior::Accept);
    let driver = SignInHandoffDriver::with_clock(sink.clone(), clock);

    let spec = default_spec("flow-canary-1");
    assert_no_canary("HandoffSessionSpec Debug", &format!("{spec:?}"));
    assert_no_canary("HandoffSessionSpec PrettyDebug", &format!("{spec:#?}"));

    let summary = driver.register_session(spec).expect("register succeeds");
    assert_no_canary("HandoffSessionSummary Debug", &format!("{summary:?}"));
    assert_no_canary("Driver Debug", &format!("{driver:?}"));

    let callback_url = format!(
        "http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}&access_token={CANARY_TOKEN}"
    );
    let outcome = driver.handle_callback("flow-canary-1", &callback_url).await;
    assert_eq!(outcome, HandoffOutcome::Accepted);

    // Verify sink received the exact canary code directly, while its Debug remained redacted.
    let deliveries = sink.take_deliveries();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].flow_id, "flow-canary-1");
    assert_eq!(deliveries[0].instance_id, "antigravity");
    assert_eq!(deliveries[0].delivered_secret, CANARY_CODE);
    assert_no_canary("HandoffDelivery Debug", &deliveries[0].debug_text);

    // Verify 0 bytes of any canary in Accepted receipt, Debug, Display, JSON, and HTTP response.
    for (label, text) in [
        ("Accepted Debug", format!("{outcome:?}")),
        ("Accepted PrettyDebug", format!("{outcome:#?}")),
        ("Accepted Display", format!("{outcome}")),
        ("Accepted JSON", serde_json::to_string(&outcome).unwrap()),
        ("Accepted HTTP", render_http_callback_response(outcome)),
    ] {
        assert_no_canary(label, &text);
    }

    // Exercise rejected, expired, replay, sink-rejected, and unknown outcomes with the canary URL.
    let replay = driver.handle_callback("flow-canary-1", &callback_url).await;
    assert_eq!(
        replay,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::Replayed
        }
    );

    let reject_sink = MockSink::new(MockSinkBehavior::Reject);
    let (_fc2, clk2) = FakeClock::new(2_000);
    let reject_driver = SignInHandoffDriver::with_clock(reject_sink, clk2);
    reject_driver
        .register_session(default_spec("flow-canary-rej"))
        .unwrap();
    let rejected = reject_driver
        .handle_callback("flow-canary-rej", &callback_url)
        .await;
    assert_eq!(
        rejected,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::SinkRejected
        }
    );

    let timeout_sink = MockSink::new(MockSinkBehavior::Timeout);
    let (_fc3, clk3) = FakeClock::new(3_000);
    let timeout_driver = SignInHandoffDriver::with_clock(timeout_sink, clk3);
    timeout_driver
        .register_session(default_spec("flow-canary-timeout"))
        .unwrap();
    let unknown = timeout_driver
        .handle_callback("flow-canary-timeout", &callback_url)
        .await;
    assert_eq!(unknown, HandoffOutcome::UnknownOutcome);

    for outcome in [
        replay,
        rejected,
        unknown,
        HandoffOutcome::Expired,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::InvalidCallbackUrl,
        },
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::StateMismatch,
        },
    ] {
        assert_no_canary("Outcome Debug", &format!("{outcome:?}"));
        assert_no_canary("Outcome Display", &format!("{outcome}"));
        assert_no_canary("Outcome JSON", &serde_json::to_string(&outcome).unwrap());
        assert_no_canary("Outcome HTTP", &render_http_callback_response(outcome));
    }

    // Verify registration errors never leak canary state.
    let dup_err = driver
        .register_session(default_spec("flow-canary-1"))
        .unwrap_err();
    assert_no_canary("RegisterError Debug", &format!("{dup_err:?}"));
    assert_no_canary("RegisterError Display", &format!("{dup_err}"));

    // Verify 0 bytes of any canary appeared in tracing output.
    assert_no_canary("tracing logs", &logs.contents());
}

#[tokio::test]
async fn wrong_origin_wrong_path_and_mismatched_state_are_rejected_without_burning_session() {
    let (_fake_clock, clock) = FakeClock::new(10_000);
    let sink = MockSink::new(MockSinkBehavior::Accept);
    let driver = SignInHandoffDriver::with_clock(sink.clone(), clock);
    driver.register_session(default_spec("flow-neg-1")).unwrap();

    // 1. Wrong origin (wrong host, wrong scheme, wrong port, localhost vs 127.0.0.1).
    for bad_origin_url in [
        format!("https://evil.example/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}"),
        format!("https://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}"),
        format!("http://127.0.0.1:45124/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}"),
        format!("http://localhost:45123/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}"),
    ] {
        assert_eq!(
            driver.handle_callback("flow-neg-1", &bad_origin_url).await,
            HandoffOutcome::Rejected {
                reason: HandoffRejectReason::OriginMismatch
            },
            "must reject wrong origin: {bad_origin_url}"
        );
    }

    // 2. Wrong path (prefix, suffix, trailing slash, different route).
    for bad_path_url in [
        format!("http://127.0.0.1:45123/auth/callback/?code={CANARY_CODE}&state={CANARY_STATE}"),
        format!(
            "http://127.0.0.1:45123/auth/callback/extra?code={CANARY_CODE}&state={CANARY_STATE}"
        ),
        format!("http://127.0.0.1:45123/other?code={CANARY_CODE}&state={CANARY_STATE}"),
    ] {
        assert_eq!(
            driver.handle_callback("flow-neg-1", &bad_path_url).await,
            HandoffOutcome::Rejected {
                reason: HandoffRejectReason::PathMismatch
            },
            "must reject wrong path: {bad_path_url}"
        );
    }

    // 3. Traversal, fragment, userinfo, and control-char URL smuggling.
    for unsafe_url in [
        format!(
            "http://127.0.0.1:45123/a/../auth/callback?code={CANARY_CODE}&state={CANARY_STATE}"
        ),
        format!(
            "http://127.0.0.1:45123/auth/%2e%2e/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}"
        ),
        format!(
            "http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}#frag"
        ),
        format!(
            "http://user:pass@127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}"
        ),
        format!(
            "http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}\r\nX-Test: 1"
        ),
    ] {
        assert_eq!(
            driver.handle_callback("flow-neg-1", &unsafe_url).await,
            HandoffOutcome::Rejected {
                reason: HandoffRejectReason::InvalidCallbackUrl
            },
            "must reject unsafe callback URL"
        );
    }

    // 4. Missing, duplicated, or mismatched state.
    assert_eq!(
        driver
            .handle_callback(
                "flow-neg-1",
                &format!("http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}"),
            )
            .await,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::MissingState
        }
    );
    assert_eq!(
        driver
            .handle_callback(
                "flow-neg-1",
                &format!(
                    "http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}&state=other"
                ),
            )
            .await,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::MissingState
        }
    );
    assert_eq!(
        driver
            .handle_callback(
                "flow-neg-1",
                &format!(
                    "http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state=wrong-state"
                ),
            )
            .await,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::StateMismatch
        }
    );

    // 5. Missing/duplicated code and OAuth error parameter.
    assert_eq!(
        driver
            .handle_callback(
                "flow-neg-1",
                &format!("http://127.0.0.1:45123/auth/callback?state={CANARY_STATE}"),
            )
            .await,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::MissingCode
        }
    );
    assert_eq!(
        driver
            .handle_callback(
                "flow-neg-1",
                &format!("http://127.0.0.1:45123/auth/callback?code=a&code=b&state={CANARY_STATE}"),
            )
            .await,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::MissingCode
        }
    );
    assert_eq!(
        driver
            .handle_callback(
                "flow-neg-1",
                &format!(
                    "http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}&error=access_denied"
                ),
            )
            .await,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::OAuthError
        }
    );

    // Zero sink calls happened across all rejected probes, and the real callback still succeeds!
    assert_eq!(sink.call_count(), 0);
    assert_eq!(driver.active_session_count(), 1);
    let good = driver
        .handle_callback(
            "flow-neg-1",
            &format!(
                "http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}"
            ),
        )
        .await;
    assert_eq!(good, HandoffOutcome::Accepted);
    assert_eq!(sink.call_count(), 1);
}

#[tokio::test]
async fn strict_two_minute_ttl_enforces_exact_boundary_and_rejects_expired() {
    let (fake_clock, clock) = FakeClock::new(50_000);
    let sink = MockSink::new(MockSinkBehavior::Accept);
    let driver = SignInHandoffDriver::with_clock(sink.clone(), clock);

    driver
        .register_session(default_spec("flow-ttl-ok"))
        .unwrap();
    // 119_999 ms elapsed -> still strictly inside 2-minute TTL.
    fake_clock.advance_ms(HANDOFF_SESSION_TTL_MS - 1);
    let ok = driver
        .handle_callback(
            "flow-ttl-ok",
            &format!(
                "http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}"
            ),
        )
        .await;
    assert_eq!(ok, HandoffOutcome::Accepted);
    assert_eq!(sink.call_count(), 1);

    // Arm a second flow and advance exactly 120_000 ms -> Expired!
    let mut spec2 = default_spec("flow-ttl-exp");
    spec2.expected_state = ZeroizingString::new("state-exp-2");
    driver.register_session(spec2).unwrap();
    fake_clock.advance_ms(HANDOFF_SESSION_TTL_MS);

    let expired = driver
        .handle_callback(
            "flow-ttl-exp",
            &format!("http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state=state-exp-2"),
        )
        .await;
    assert_eq!(expired, HandoffOutcome::Expired);
    assert_eq!(sink.call_count(), 1, "expired callback must never hit sink");
    assert_eq!(driver.active_session_count(), 0);
}

#[tokio::test]
async fn replay_of_same_flow_id_or_state_is_rejected_and_never_forwarded_twice() {
    let (_fake_clock, clock) = FakeClock::new(100_000);
    let sink = MockSink::new(MockSinkBehavior::Accept);
    let driver = SignInHandoffDriver::with_clock(sink.clone(), clock);
    driver
        .register_session(default_spec("flow-replay"))
        .unwrap();

    let url =
        format!("http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}");
    assert_eq!(
        driver.handle_callback("flow-replay", &url).await,
        HandoffOutcome::Accepted
    );
    assert_eq!(sink.call_count(), 1);

    // Replay of the exact same callback against the same flow_id is rejected as Replayed.
    assert_eq!(
        driver.handle_callback("flow-replay", &url).await,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::Replayed
        }
    );
    assert_eq!(sink.call_count(), 1);

    // Re-registering the same flow_id within the TTL window is refused as DuplicateFlow.
    assert_eq!(
        driver.register_session(default_spec("flow-replay")),
        Err(HandoffRegisterError::DuplicateFlow)
    );
    // Re-registering a DIFFERENT flow_id with the already-consumed state is refused as ReplayedState.
    assert_eq!(
        driver.register_session(default_spec("flow-replay-other-id")),
        Err(HandoffRegisterError::ReplayedState)
    );

    // Even when the sink times out (UnknownOutcome), the single-use code is NEVER replayed.
    let timeout_sink = MockSink::new(MockSinkBehavior::Timeout);
    let (_fc2, clk2) = FakeClock::new(200_000);
    let driver2 = SignInHandoffDriver::with_clock(timeout_sink.clone(), clk2);
    driver2
        .register_session(default_spec("flow-timeout-no-replay"))
        .unwrap();
    assert_eq!(
        driver2
            .handle_callback("flow-timeout-no-replay", &url)
            .await,
        HandoffOutcome::UnknownOutcome
    );
    assert_eq!(
        driver2
            .handle_callback("flow-timeout-no-replay", &url)
            .await,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::Replayed
        }
    );
    assert_eq!(timeout_sink.call_count(), 1);
}

#[tokio::test]
async fn remote_boundary_rejects_static_api_key_smuggling_in_code() {
    let (_fake_clock, clock) = FakeClock::new(300_000);
    let sink = MockSink::new(MockSinkBehavior::Accept);
    let driver = SignInHandoffDriver::with_clock(sink.clone(), clock);

    let mut spec = default_spec("flow-remote-guard");
    spec.target = HandoffDeliveryTarget::CallbackUrl {
        instance_id: ProviderInstanceId::new("codex"),
        machine: Some(MachineRef {
            node_id: "remote-1".to_owned(),
            name: "Remote 1".to_owned(),
        }),
    };
    driver.register_session(spec).unwrap();

    let smuggled = format!(
        "http://127.0.0.1:45123/auth/callback?code=sk-proj-secret123456&state={CANARY_STATE}"
    );
    assert_eq!(
        driver.handle_callback("flow-remote-guard", &smuggled).await,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::DisallowedRemoteCredential
        }
    );
    assert_eq!(sink.call_count(), 0);
}

#[tokio::test]
async fn http_callback_response_always_sets_cache_control_no_store_and_security_headers() {
    for outcome in [
        HandoffOutcome::Accepted,
        HandoffOutcome::Expired,
        HandoffOutcome::UnknownOutcome,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::Replayed,
        },
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::StateMismatch,
        },
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::OAuthError,
        },
    ] {
        let resp = render_http_callback_response(outcome);
        assert!(
            resp.contains("Cache-Control: no-store\r\n"),
            "missing Cache-Control: no-store for {outcome:?}"
        );
        assert!(resp.contains("Pragma: no-cache\r\n"));
        assert!(resp.contains("X-Content-Type-Options: nosniff\r\n"));
        assert!(resp.contains("X-Frame-Options: DENY\r\n"));
        assert!(resp.contains("Referrer-Policy: no-referrer\r\n"));
        assert!(resp.contains("Content-Security-Policy: default-src 'none'"));
        assert!(!resp.contains("<script"));
    }
}

#[tokio::test]
async fn loopback_http_receiver_accepts_valid_callback_sets_no_store_and_rejects_bad_requests() {
    let (_fake_clock, clock) = FakeClock::new(400_000);
    let sink = MockSink::new(MockSinkBehavior::Accept);
    let driver = Arc::new(SignInHandoffDriver::with_clock(sink.clone(), clock));

    let (port, receiver) =
        register_and_bind_loopback(&driver, "flow-http-1", "127.0.0.1", CANARY_STATE);

    // Non-loopback bind must be refused fail-closed.
    assert_eq!(
        driver
            .bind_loopback_receiver(
                "flow-http-1",
                SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port)),
            )
            .err(),
        Some(HandoffRegisterError::InvalidOrigin)
    );

    let addr = receiver.local_addr();
    let server = tokio::spawn(async move { receiver.run_until_terminal().await });

    // 1. POST rejected with 405 + Cache-Control: no-store (session stays armed).
    let post_resp = send_raw_http(
        addr,
        &format!(
            "POST /auth/callback?code={CANARY_CODE}&state={CANARY_STATE} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
        ),
    )
    .await;
    assert!(post_resp.starts_with("HTTP/1.1 405 Method Not Allowed"));
    assert!(post_resp.contains("Cache-Control: no-store\r\n"));
    assert!(post_resp.contains("Allow: GET\r\n"));
    assert_no_canary("POST HTTP response", &post_resp);

    // 2. Wrong Host header rejected with 400 + Cache-Control: no-store (session stays armed).
    let bad_host_resp = send_raw_http(
        addr,
        &format!(
            "GET /auth/callback?code={CANARY_CODE}&state={CANARY_STATE} HTTP/1.1\r\nHost: evil.example:{port}\r\n\r\n"
        ),
    )
    .await;
    assert!(bad_host_resp.starts_with("HTTP/1.1 400 Bad Request"));
    assert!(bad_host_resp.contains("Cache-Control: no-store\r\n"));
    assert_no_canary("Bad-Host HTTP response", &bad_host_resp);

    // 3. Valid GET succeeds with 200 OK + Cache-Control: no-store and delivers canary directly to sink.
    let ok_resp = send_raw_http(
        addr,
        &format!(
            "GET /auth/callback?code={CANARY_CODE}&state={CANARY_STATE} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
        ),
    )
    .await;
    assert!(ok_resp.starts_with("HTTP/1.1 200 OK"));
    assert!(ok_resp.contains("Cache-Control: no-store\r\n"));
    assert_no_canary("OK HTTP response", &ok_resp);

    let final_outcome = server.await.unwrap();
    assert_eq!(final_outcome, HandoffOutcome::Accepted);
    let deliveries = sink.take_deliveries();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].delivered_secret, CANARY_CODE);
}

#[tokio::test]
async fn capacity_limit_and_unknown_flow_fail_closed() {
    let (_fake_clock, clock) = FakeClock::new(500_000);
    let sink = MockSink::new(MockSinkBehavior::Accept);
    let driver = SignInHandoffDriver::with_clock(sink, clock);

    assert_eq!(
        driver
            .handle_callback(
                "never-registered",
                &format!(
                    "http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}"
                ),
            )
            .await,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::UnknownFlow
        }
    );

    for i in 0..MAX_ACTIVE_SESSIONS {
        let mut spec = default_spec(&format!("flow-cap-{i}"));
        spec.expected_state = ZeroizingString::new(format!("state-cap-{i}"));
        driver.register_session(spec).expect("within cap");
    }
    let mut overflow = default_spec("flow-cap-overflow");
    overflow.expected_state = ZeroizingString::new("state-cap-overflow");
    assert_eq!(
        driver.register_session(overflow),
        Err(HandoffRegisterError::CapacityExceeded)
    );
}

#[tokio::test]
async fn host_provider_auth_sink_delivers_directly_to_provider_auth_respond_and_complete() {
    use super::super::approval_scope_tests::make_test_host;
    use goat2_contracts::{ProviderAuthMethod, ProviderAuthPhase, ProviderAuthState};

    let (host, codex, _dir) = make_test_host().await;
    let method: ProviderAuthMethod = serde_json::from_value(serde_json::json!({
        "id": "oauth-browser",
        "name": "Sign in",
        "description": null,
        "type": "agent"
    }))
    .unwrap();
    let waiting_state = |flow_id: &str| ProviderAuthState {
        instance_id: ProviderInstanceId::new("codex"),
        phase: ProviderAuthPhase::Waiting,
        flow_id: Some(flow_id.to_owned()),
        authorization_url: None,
        expires_at: None,
        message: None,
        methods: Some(vec![method.clone()]),
        interaction: None,
        credential_owner: None,
        loopback_relay: None,
        failure: None,
    };
    codex.set_provider_setup(
        Some((vec![method.clone()], waiting_state("flow-host-1"))),
        None,
    );

    // 1. CredentialCode path -> ClientFrame::ProviderAuthRespond.
    let started = WsHost::command(
        &host,
        ClientFrame::ProviderAuthStart {
            req_id: "start-1".to_owned(),
            client_request_id: "start-1".to_owned(),
            instance_id: ProviderInstanceId::new("codex"),
            method_id: None,
            machine: None,
        },
    )
    .await
    .expect("auth_start succeeds");
    let flow_id = started
        .auth_state
        .expect("auth_state")
        .flow_id
        .expect("flow_id");
    codex.set_auth_respond_answer(Some(&flow_id), ProviderAuthPhase::Succeeded);

    let (_fc, clock) = FakeClock::new(600_000);
    let sink = Arc::new(HostProviderAuthSink::new(&host));
    let driver = SignInHandoffDriver::with_clock(sink, clock);

    driver
        .register_session(HandoffSessionSpec {
            flow_id: flow_id.clone(),
            expected_state: ZeroizingString::new(CANARY_STATE),
            allow_state_suffix: false,
            expected_origin: "http://127.0.0.1:45123".to_owned(),
            expected_path: "/auth/callback".to_owned(),
            target: HandoffDeliveryTarget::CredentialCode {
                instance_id: ProviderInstanceId::new("codex"),
                interaction_id: "inter-code-1".to_owned(),
                field_name: "code".to_owned(),
                machine: None,
            },
        })
        .expect("register succeeds");

    let url =
        format!("http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}");
    let outcome = driver.handle_callback(&flow_id, &url).await;
    assert_eq!(outcome, HandoffOutcome::Accepted);
    assert_no_canary("HostSink Accepted Debug", &format!("{outcome:?}"));
    assert_no_canary(
        "HostSink Accepted JSON",
        &serde_json::to_string(&outcome).unwrap(),
    );

    let responses = codex.auth_responses();
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0].0, flow_id);
    assert_eq!(responses[0].1, "inter-code-1");
    assert_eq!(responses[0].2, vec!["code".to_owned()]);

    // Replaying the same callback is rejected before touching the host again.
    assert_eq!(
        driver.handle_callback(&flow_id, &url).await,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::Replayed
        }
    );
    assert_eq!(codex.auth_responses().len(), 1);

    // 2. CallbackUrl path -> ClientFrame::ProviderAuthComplete.
    codex.set_provider_setup(
        Some((vec![method.clone()], waiting_state("flow-host-2"))),
        None,
    );
    let started2 = WsHost::command(
        &host,
        ClientFrame::ProviderAuthStart {
            req_id: "start-2".to_owned(),
            client_request_id: "start-2".to_owned(),
            instance_id: ProviderInstanceId::new("codex"),
            method_id: None,
            machine: None,
        },
    )
    .await
    .expect("auth_start 2 succeeds");
    let flow_id_2 = started2
        .auth_state
        .expect("auth_state 2")
        .flow_id
        .expect("flow_id 2");
    let state2 = "CANARY_STATE_COMPLETE_2";
    driver
        .register_session(HandoffSessionSpec {
            flow_id: flow_id_2.clone(),
            expected_state: ZeroizingString::new(state2),
            allow_state_suffix: false,
            expected_origin: "http://127.0.0.1:45123".to_owned(),
            expected_path: "/auth/callback".to_owned(),
            target: HandoffDeliveryTarget::CallbackUrl {
                instance_id: ProviderInstanceId::new("codex"),
                machine: None,
            },
        })
        .expect("register 2 succeeds");

    let url2 = format!("http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state={state2}");
    let outcome2 = driver.handle_callback(&flow_id_2, &url2).await;
    assert_eq!(outcome2, HandoffOutcome::Accepted);
    assert_no_canary("HostSink Complete Debug", &format!("{outcome2:?}"));
    assert_eq!(codex.auth_completions(), vec![flow_id_2]);

    host.shutdown().await;
}

#[tokio::test]
async fn c4_audit_p1_and_p2_regressions_are_sealed() {
    // 1. P1-2: Consumed state from flow-1 sent to active flow-2 returns StateMismatch (not
    //    Replayed) and NEVER aborts flow-2 or leaks a cross-flow probing oracle.
    let (fake_clock, clock) = FakeClock::new(700_000);
    let sink = MockSink::new(MockSinkBehavior::Accept);
    let driver = Arc::new(SignInHandoffDriver::with_clock(sink.clone(), clock));

    driver.register_session(default_spec("flow-a")).unwrap();
    let mut spec_b = default_spec("flow-b");
    spec_b.expected_state = ZeroizingString::new("STATE_B_UNIQUE");
    driver.register_session(spec_b).unwrap();

    // Duplicate expected_state across simultaneously armed flows is refused (P2-2).
    let mut dup_state_spec = default_spec("flow-c");
    dup_state_spec.expected_state = ZeroizingString::new("STATE_B_UNIQUE");
    assert_eq!(
        driver.register_session(dup_state_spec),
        Err(HandoffRegisterError::ReplayedState)
    );

    // Consume flow-a at t = 119_999ms (1ms before session TTL).
    fake_clock.advance_ms(HANDOFF_SESSION_TTL_MS - 1);
    assert_eq!(
        driver
            .handle_callback(
                "flow-a",
                &format!(
                    "http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}"
                ),
            )
            .await,
        HandoffOutcome::Accepted
    );

    // P1-6: Advance 2ms (past original session expiry) -> tombstone STILL rejects replay for a
    // full TTL window from consumption time!
    fake_clock.advance_ms(2);
    assert_eq!(
        driver
            .handle_callback(
                "flow-a",
                &format!(
                    "http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}"
                ),
            )
            .await,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::Replayed
        }
    );

    // Cross-flow oracle check: unknown flow with flow-a's consumed state returns UnknownFlow.
    assert_eq!(
        driver
            .handle_callback(
                "nonexistent-flow",
                &format!("http://evil.example/x?code=x&state={CANARY_STATE}"),
            )
            .await,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::UnknownFlow
        }
    );

    // Active flow-d receiving flow-a's consumed state gets StateMismatch (session stays armed!).
    let mut spec_d = default_spec("flow-d");
    spec_d.expected_state = ZeroizingString::new("STATE_D_UNIQUE");
    driver.register_session(spec_d).unwrap();
    assert_eq!(
        driver
            .handle_callback(
                "flow-d",
                &format!(
                    "http://127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state={CANARY_STATE}"
                ),
            )
            .await,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::StateMismatch
        }
    );
    assert_eq!(driver.active_session_count(), 1);

    // 2. P1-4 & P2-3: Port 0, bare `@`, `%00`, and mismatched bind port/IP fail closed.
    let mut bad_port0 = default_spec("flow-port0");
    bad_port0.expected_origin = "http://127.0.0.1:0".to_owned();
    assert_eq!(
        driver.register_session(bad_port0),
        Err(HandoffRegisterError::InvalidOrigin)
    );
    let mut bare_at = default_spec("flow-at");
    bare_at.expected_origin = "http://@127.0.0.1:45123".to_owned();
    assert_eq!(
        driver.register_session(bare_at),
        Err(HandoffRegisterError::InvalidOrigin)
    );
    assert_eq!(
        driver
            .handle_callback(
                "flow-d",
                &format!(
                    "http://@127.0.0.1:45123/auth/callback?code={CANARY_CODE}&state=STATE_D_UNIQUE"
                ),
            )
            .await,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::InvalidCallbackUrl
        }
    );
    assert_eq!(
        driver
            .handle_callback(
                "flow-d",
                &format!(
                    "http://127.0.0.1:45123/auth/%00callback?code={CANARY_CODE}&state=STATE_D_UNIQUE"
                ),
            )
            .await,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::InvalidCallbackUrl
        }
    );
    // bind_loopback_receiver refuses port 0 when expected_origin has a concrete port (P1-4).
    assert_eq!(
        driver
            .bind_loopback_receiver(
                "flow-d",
                SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)),
            )
            .err(),
        Some(HandoffRegisterError::InvalidOrigin)
    );

    // 3. P1-5: Default port 80 accepts both `Host: 127.0.0.1` and `Host: 127.0.0.1:80`.
    assert!(super::http::host_matches_expected(
        "127.0.0.1",
        "127.0.0.1",
        80
    ));
    assert!(super::http::host_matches_expected(
        "127.0.0.1:80",
        "127.0.0.1",
        80
    ));
    assert!(!super::http::host_matches_expected(
        "127.0.0.1",
        "127.0.0.1",
        45123
    ));

    // 4. P1-1 & P2-1 & P2-5: Concurrent loopback connections (slow idle preconnect + real GET)
    //    succeed immediately without head-of-line blocking, smuggling headers are rejected, and
    //    cancel_session wakes a bound receiver immediately.
    let (port, receiver) =
        register_and_bind_loopback(&driver, "flow-conc", "127.0.0.1", "STATE_CONC_1");
    let addr = receiver.local_addr();
    let server = tokio::spawn(async move { receiver.run_until_terminal().await });

    // Hold an idle speculative preconnect socket open while sending real requests concurrently.
    let _idle_preconnect = TcpStream::connect(addr).await.unwrap();

    // Smuggled Transfer-Encoding & trailing bytes rejected with 400 + Cache-Control: no-store.
    let smuggle = send_raw_http(
        addr,
        &format!(
            "GET /auth/callback?code={CANARY_CODE}&state=STATE_CONC_1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nTransfer-Encoding: chunked\r\n\r\n"
        ),
    )
    .await;
    assert!(smuggle.starts_with("HTTP/1.1 400 Bad Request"));
    assert!(smuggle.contains("Cache-Control: no-store\r\n"));

    // Valid callback completes immediately despite the open idle preconnect socket!
    let ok = send_raw_http(
        addr,
        &format!(
            "GET /auth/callback?code={CANARY_CODE}&state=STATE_CONC_1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
        ),
    )
    .await;
    assert!(ok.starts_with("HTTP/1.1 200 OK"));
    assert_eq!(server.await.unwrap(), HandoffOutcome::Accepted);

    // P2-5: cancel_session wakes bound receiver immediately.
    let (_port2, recv2) =
        register_and_bind_loopback(&driver, "flow-cancel-wake", "127.0.0.1", "STATE_CANCEL_1");
    let srv2 = tokio::spawn(async move { recv2.run_until_terminal().await });
    tokio::task::yield_now().await;
    assert!(driver.cancel_session("flow-cancel-wake"));
    let cancelled_outcome = tokio::time::timeout(Duration::from_secs(2), srv2)
        .await
        .expect("receiver woke on cancel")
        .unwrap();
    assert_eq!(
        cancelled_outcome,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::UnknownFlow
        }
    );
}

struct BlockingSink {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    calls: AtomicUsize,
    result: Mutex<Result<(), SinkDeliveryError>>,
}

impl BlockingSink {
    fn new(result: Result<(), SinkDeliveryError>) -> Arc<Self> {
        Arc::new(Self {
            entered: Arc::new(tokio::sync::Notify::new()),
            release: Arc::new(tokio::sync::Notify::new()),
            calls: AtomicUsize::new(0),
            result: Mutex::new(result),
        })
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl ProviderAuthRespondSink for BlockingSink {
    async fn deliver(&self, _delivery: HandoffDelivery) -> Result<(), SinkDeliveryError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.entered.notify_waiters();
        self.release.notified().await;
        *self.result.lock().unwrap()
    }
}

fn free_loopback_port() -> u16 {
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    probe.local_addr().unwrap().port()
}

/// Register and bind a loopback receiver with retry against ephemeral port collisions from
/// parallel tests running in the same `cargo test` binary.
fn register_and_bind_loopback(
    driver: &Arc<SignInHandoffDriver>,
    flow_id: &str,
    host: &str,
    state: &str,
) -> (u16, LoopbackCallbackReceiver) {
    for _ in 0..16 {
        let port = free_loopback_port();
        let mut spec = default_spec(flow_id);
        spec.expected_origin = format!("http://{host}:{port}");
        spec.expected_state = ZeroizingString::new(state);
        driver.register_session(spec).unwrap();
        match driver.bind_loopback_receiver(
            flow_id,
            SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)),
        ) {
            Ok(receiver) => return (port, receiver),
            Err(HandoffRegisterError::InvalidOrigin) => {
                driver.cancel_session(flow_id);
            }
            Err(other) => panic!("unexpected bind error for {flow_id}: {other:?}"),
        }
    }
    panic!("could not bind ephemeral loopback port for {flow_id} after 16 attempts");
}

#[tokio::test]
async fn in_flight_delivery_is_never_aborted_by_second_get_ttl_expiry_or_accept_cap() {
    // (a) Second GET / refresh / favicon arriving mid-delivery never aborts the in-flight sink.
    {
        let (_fc, clock) = FakeClock::new(800_000);
        let sink = BlockingSink::new(Ok(()));
        let driver = Arc::new(SignInHandoffDriver::with_clock(sink.clone(), clock));

        let (port, receiver) = register_and_bind_loopback(
            &driver,
            "flow-inflight-second-get",
            "127.0.0.1",
            "STATE_INFLIGHT_A",
        );
        let addr = receiver.local_addr();
        let server = tokio::spawn(async move { receiver.run_until_terminal().await });

        // Open a second socket BEFORE claim so it is already accepted, plus trigger the real GET.
        let mut second_sock = TcpStream::connect(addr).await.unwrap();
        let req_a = format!(
            "GET /auth/callback?code={CANARY_CODE}&state=STATE_INFLIGHT_A HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
        );
        let first_req = tokio::spawn(async move { send_raw_http(addr, &req_a).await });

        // Wait deterministically until the real delivery is in-flight inside the sink.
        tokio::time::timeout(Duration::from_secs(2), sink.entered.notified())
            .await
            .expect("sink entered");

        // Send a second GET on the already-accepted socket and attempt a new connection while
        // the sink is still blocked: neither may abort the delivery!
        let _ = second_sock
            .write_all(
                format!("GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes(),
            )
            .await;
        let _ = TcpStream::connect(addr).await;
        tokio::task::yield_now().await;

        // Release the sink and verify the real outcome is returned cleanly.
        sink.release.notify_waiters();
        let first_resp = first_req.await.unwrap();
        assert!(first_resp.starts_with("HTTP/1.1 200 OK"), "{first_resp}");
        assert!(first_resp.contains("Cache-Control: no-store\r\n"));
        assert_eq!(server.await.unwrap(), HandoffOutcome::Accepted);
        assert_eq!(sink.call_count(), 1);
    }

    // (b) TTL expiring mid-delivery (claimed at 119_999ms, clock advances past 120_000ms while
    //     sink is blocked) must still complete with the sink's real outcome.
    {
        let (fake_clock, clock) = FakeClock::new(900_000);
        let sink = BlockingSink::new(Err(SinkDeliveryError::Rejected));
        let driver = Arc::new(SignInHandoffDriver::with_clock(sink.clone(), clock));

        let (port, receiver) = register_and_bind_loopback(
            &driver,
            "flow-inflight-ttl",
            "127.0.0.1",
            "STATE_INFLIGHT_B",
        );
        let addr = receiver.local_addr();
        let server = tokio::spawn(async move { receiver.run_until_terminal().await });

        // Claim 1ms before TTL expires.
        fake_clock.advance_ms(HANDOFF_SESSION_TTL_MS - 1);
        let req_b = format!(
            "GET /auth/callback?code={CANARY_CODE}&state=STATE_INFLIGHT_B HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
        );
        let first_req = tokio::spawn(async move { send_raw_http(addr, &req_b).await });

        tokio::time::timeout(Duration::from_secs(2), sink.entered.notified())
            .await
            .expect("sink entered");

        // Advance clock well past the 2-minute session TTL while sink is still blocked.
        fake_clock.advance_ms(60_000);
        tokio::task::yield_now().await;

        sink.release.notify_waiters();
        let resp = first_req.await.unwrap();
        assert!(resp.starts_with("HTTP/1.1 400 Bad Request"), "{resp}");
        assert!(resp.contains("Cache-Control: no-store\r\n"));
        assert_eq!(
            server.await.unwrap(),
            HandoffOutcome::Rejected {
                reason: HandoffRejectReason::SinkRejected
            }
        );
        assert_eq!(sink.call_count(), 1);
    }

    // (c) Accept cap reached right as the winning callback arrives + mid-delivery connection
    //     attempts must still invoke the sink once and return its real outcome.
    {
        let (_fc, clock) = FakeClock::new(1_000_000);
        let sink = BlockingSink::new(Ok(()));
        let driver = Arc::new(SignInHandoffDriver::with_clock(sink.clone(), clock));

        let (port, receiver) = register_and_bind_loopback(
            &driver,
            "flow-inflight-cap",
            "127.0.0.1",
            "STATE_INFLIGHT_C",
        );
        let addr = receiver.local_addr();
        let server = tokio::spawn(async move { receiver.run_until_terminal().await });

        // Saturate 255 connects (MAX_HTTP_TOTAL_ACCEPTS - 1) before the 256th winning callback.
        for _ in 0..(super::http::MAX_HTTP_TOTAL_ACCEPTS - 1) {
            if let Ok(sock) = TcpStream::connect(addr).await {
                drop(sock);
            }
        }
        // Connection #256 IS the valid callback.
        let req_c = format!(
            "GET /auth/callback?code={CANARY_CODE}&state=STATE_INFLIGHT_C HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
        );
        let winning_req = tokio::spawn(async move { send_raw_http(addr, &req_c).await });

        tokio::time::timeout(Duration::from_secs(2), sink.entered.notified())
            .await
            .expect("sink entered on 256th accept");

        // Attempt extra connects while sink is blocked mid-delivery.
        for _ in 0..8 {
            let _ = TcpStream::connect(addr).await;
        }
        sink.release.notify_waiters();

        let resp = winning_req.await.unwrap();
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "{resp}");
        assert!(resp.contains("Cache-Control: no-store\r\n"));
        assert_eq!(server.await.unwrap(), HandoffOutcome::Accepted);
        assert_eq!(sink.call_count(), 1);
    }
}

#[test]
fn classify_error_code_covers_every_variant_and_preserves_unknown_outcome() {
    use crate::api::ErrorCode;

    let cases = [
        (ErrorCode::Timeout, SinkDeliveryError::Timeout),
        (ErrorCode::UnknownOutcome, SinkDeliveryError::Unknown),
        (ErrorCode::Unavailable, SinkDeliveryError::Unknown),
        (ErrorCode::Internal, SinkDeliveryError::Unknown),
        (ErrorCode::ResourceExhausted, SinkDeliveryError::Unknown),
        (ErrorCode::InvalidRequest, SinkDeliveryError::Rejected),
        (ErrorCode::Unauthenticated, SinkDeliveryError::Rejected),
        (ErrorCode::PermissionDenied, SinkDeliveryError::Rejected),
        (ErrorCode::NotFound, SinkDeliveryError::Rejected),
        (ErrorCode::Conflict, SinkDeliveryError::Rejected),
        (ErrorCode::Expired, SinkDeliveryError::Rejected),
        (ErrorCode::Cancelled, SinkDeliveryError::Rejected),
        (ErrorCode::FailedPrecondition, SinkDeliveryError::Rejected),
    ];

    for (code, expected) in cases {
        assert_eq!(
            classify_error_code(code),
            expected,
            "unexpected SinkDeliveryError mapping for {code:?}"
        );
    }
}

#[tokio::test]
async fn localhost_dual_stack_bind_and_pre_run_cancel_race_are_sealed() {
    // 1. Pre-run cancel race (P2-2): cancel_session AFTER bind_loopback_receiver and BEFORE
    //    run_until_terminal is polled must exit immediately without hanging.
    let (_fc, clock) = FakeClock::new(1_100_000);
    let sink = MockSink::new(MockSinkBehavior::Accept);
    let driver = Arc::new(SignInHandoffDriver::with_clock(sink.clone(), clock));

    let (_port, receiver) =
        register_and_bind_loopback(&driver, "flow-pre-cancel", "127.0.0.1", "STATE_PRE_CANCEL");
    // Cancel BEFORE run_until_terminal is ever called!
    assert!(driver.cancel_session("flow-pre-cancel"));

    let outcome = tokio::time::timeout(Duration::from_secs(2), receiver.run_until_terminal())
        .await
        .expect("pre-cancelled receiver must return immediately");
    assert_eq!(
        outcome,
        HandoffOutcome::Rejected {
            reason: HandoffRejectReason::UnknownFlow
        }
    );

    // 2. Dual-stack localhost bind (P2-1): if [::1]:port is occupied, localhost bind fails closed
    //    and releases 127.0.0.1:port; when both are free, localhost binds dual-stack.
    let mut verified_v6_squatter = false;
    for attempt in 0..4 {
        let Ok(v6_squatter) = std::net::TcpListener::bind("[::1]:0") else {
            break;
        };
        let busy_port = v6_squatter.local_addr().unwrap().port();
        // Only run the squatter check if IPv4 on that same port is free.
        let Ok(v4_check) = std::net::TcpListener::bind(SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::LOCALHOST,
            busy_port,
        ))) else {
            drop(v6_squatter);
            continue;
        };
        drop(v4_check);
        let flow_id = format!("flow-localhost-v6-busy-{attempt}");
        let mut spec_busy = default_spec(&flow_id);
        spec_busy.expected_origin = format!("http://localhost:{busy_port}");
        spec_busy.expected_state = ZeroizingString::new(format!("STATE_LOCALHOST_BUSY_{attempt}"));
        driver.register_session(spec_busy).unwrap();

        assert_eq!(
            driver
                .bind_loopback_receiver(
                    &flow_id,
                    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, busy_port)),
                )
                .err(),
            Some(HandoffRegisterError::InvalidOrigin)
        );
        driver.cancel_session(&flow_id);
        // IPv4 port must have been released cleanly when IPv6 bind failed (retry across fresh
        // ports only if another parallel test grabbed the same ephemeral port).
        if std::net::TcpListener::bind(SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::LOCALHOST,
            busy_port,
        )))
        .is_ok()
        {
            verified_v6_squatter = true;
            drop(v6_squatter);
            break;
        }
        drop(v6_squatter);
    }
    if std::net::TcpListener::bind("[::1]:0").is_ok() {
        assert!(
            verified_v6_squatter,
            "dual-stack localhost bind must fail closed and release IPv4 when [::1] is busy"
        );

        // When both 127.0.0.1 and [::1] are free, localhost binds dual-stack and accepts on [::1].
        let (ds_port, ds_receiver) = register_and_bind_loopback(
            &driver,
            "flow-localhost-ds",
            "localhost",
            "STATE_LOCALHOST_DS",
        );
        assert_eq!(ds_receiver.listener_count(), 2);
        let v6_addr = SocketAddr::V6(std::net::SocketAddrV6::new(
            std::net::Ipv6Addr::LOCALHOST,
            ds_port,
            0,
            0,
        ));
        let srv = tokio::spawn(async move { ds_receiver.run_until_terminal().await });
        let resp = send_raw_http(
            v6_addr,
            &format!(
                "GET /auth/callback?code={CANARY_CODE}&state=STATE_LOCALHOST_DS HTTP/1.1\r\nHost: localhost:{ds_port}\r\n\r\n"
            ),
        )
        .await;
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "{resp}");
        assert_eq!(srv.await.unwrap(), HandoffOutcome::Accepted);
    }
}

async fn send_raw_http(addr: SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    let _ = stream.read_to_end(&mut out).await;
    String::from_utf8_lossy(&out).into_owned()
}
