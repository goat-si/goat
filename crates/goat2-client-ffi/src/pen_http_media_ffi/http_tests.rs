//! Unit tests for `PenHttpMedia` request validation, cancellation, redaction, and fault isolation.

use super::records::{from_pool, invalid, lock};
use super::requests::{FetchFields, file_path, prepare};
use super::*;
use crate::PenChannel;
use goat2_mobile_transport::pen::identity::PenIdentity;
use goat2_mobile_transport::pen::wire::close_code;
use goat2_mobile_transport::svc::http_pool::{MAX_HTTP_TIMEOUT_MS, PoolError};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

struct Tx(Mutex<mpsc::Sender<Result<String, PenHttpFailure>>>, bool);

impl PenHttpCompletion for Tx {
    fn on_success(&self, json: String) {
        let _ = lock(&self.0).send(Ok(json));
        assert!(!self.1, "a foreign callback that throws");
    }
    fn on_failure(&self, f: PenHttpFailure) {
        let _ = lock(&self.0).send(Err(f));
        assert!(!self.1, "a foreign callback that throws");
    }
}

fn completion(
    throws: bool,
) -> (
    Arc<dyn PenHttpCompletion>,
    mpsc::Receiver<Result<String, PenHttpFailure>>,
) {
    let (tx, rx) = mpsc::channel();
    (Arc::new(Tx(Mutex::new(tx), throws)), rx)
}

fn svc() -> Arc<PenHttpMedia> {
    PenHttpMedia::new(default_pen_http_media_config(PenChannel::Release))
}

fn s_panics() -> bool {
    true
}

const SECRET_KEY: &str = "c2VjcmV0LXNlY3JldC1zZWNyZXQtc2VjcmV0LXNlY3I";

fn base() -> serde_json::Value {
    let node = PenIdentity::from_phone_noise_key([3u8; 32]).unwrap();
    serde_json::json!({
        "requestId": "r1",
        "noiseKey": SECRET_KEY,
        "nodeId": node.node_id(),
        "noisePub": node.noise_pub_b64(),
        "relays": ["https://relay.invalid"],
        "service": "goat2",
        "timeoutMs": 1000,
        "path": "/a",
        "sinkPath": "/tmp/x",
    })
}

fn refused(v: serde_json::Value) -> PenHttpFailure {
    let s = svc();
    let (c, rx) = completion(false);
    s.fetch_to_sink(v.to_string(), c);
    rx.try_recv().expect("refused synchronously").unwrap_err()
}

#[test]
fn refused_requests_answer_once_on_the_calling_thread_without_secrets() {
    let mut cases = Vec::new();
    let mut v = base();
    v["timeoutMs"] = "abc-SECRET-HEADER-VALUE".into();
    cases.push(v);
    let mut v = base();
    v["owner"] = "goat.mobile.cloud.x".into();
    cases.push(v);
    let mut v = base();
    v["ownerGen"] = 0.into();
    v["owner"] = "goat.mobile.cloud.x".into();
    cases.push(v);
    let mut v = base();
    v["relays"] = serde_json::json!([]);
    cases.push(v);
    let mut v = base();
    v["noiseKey"] = "short".into();
    cases.push(v);
    let mut v = base();
    v["timeoutMs"] = (MAX_HTTP_TIMEOUT_MS + 1).into();
    cases.push(v);
    for v in cases {
        let f = refused(v);
        assert_eq!(f.kind, PenHttpFailureKind::Invalid, "{f:?}");
        assert_eq!(f.code, "ERR_PEN_HTTP_INVALID");
        for secret in [SECRET_KEY, "SECRET-HEADER", "short"] {
            assert!(!f.message.contains(secret), "{f:?}");
        }
    }
    assert!(prepare(&serde_json::from_value::<FetchFields>(base()).unwrap().node).is_ok());
    for ok_timeout in [180_000_u64, MAX_HTTP_TIMEOUT_MS] {
        let mut ok = base();
        ok["timeoutMs"] = ok_timeout.into();
        assert!(
            prepare(&serde_json::from_value::<FetchFields>(ok).unwrap().node).is_ok(),
            "timeoutMs {ok_timeout} should be accepted up to MAX_HTTP_TIMEOUT_MS ({MAX_HTTP_TIMEOUT_MS})"
        );
    }
}

#[test]
fn file_uris_are_percent_decoded_and_bad_paths_refused() {
    assert_eq!(
        file_path("file:///var/mobile/a%20b.bin", "sinkPath").unwrap(),
        PathBuf::from("/var/mobile/a b.bin")
    );
    assert_eq!(
        file_path("/plain/path", "sinkPath").unwrap(),
        PathBuf::from("/plain/path")
    );
    assert!(file_path("", "sinkPath").is_err());
    assert!(file_path("/a\nb", "sinkPath").is_err());
}

#[test]
fn a_cancel_that_overtakes_its_start_cancels_that_start_once() {
    let s = svc();
    assert!(!s.cancel("r1".into()));
    let (c, rx) = completion(false);
    s.fetch_to_sink(base().to_string(), c);
    let f = rx.try_recv().expect("refused synchronously").unwrap_err();
    assert_eq!(f.kind, PenHttpFailureKind::Canceled);
    assert_eq!(
        lock(&s.inner.ops).early.len(),
        0,
        "the remembered cancel is used once"
    );
    for i in 0..(MAX_EARLY_CANCELS + 10) {
        s.cancel(format!("gone-{i}"));
    }
    assert_eq!(lock(&s.inner.ops).early.len(), MAX_EARLY_CANCELS);
}

#[test]
fn header_refusals_never_echo_a_header_name_or_value() {
    for headers in [
        serde_json::json!({ "X-Secret-Name": "v\nSECRETVALUE" }),
        serde_json::json!({ "Bad SecretName": "x" }),
        serde_json::json!({ "X-Token": 12345678 }),
        serde_json::json!({ "Cookie": "SECRETVALUE" }),
    ] {
        let s = svc();
        let mut v = base();
        v["headers"] = headers;
        let (c, rx) = completion(false);
        s.fetch_to_sink(v.to_string(), c);
        let f = rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap_err();
        assert_eq!(f.kind, PenHttpFailureKind::Invalid, "{f:?}");
        for secret in ["SECRETVALUE", "Secret", "12345678", "Cookie"] {
            assert!(!f.message.contains(secret), "{f:?}");
        }
    }
}

#[test]
fn refusal_and_over_cap_keep_the_go_codes() {
    let f = from_pool(PoolError::Dial {
        code: Some(close_code::NOT_ADMITTED),
        message: "refused".into(),
    });
    assert_eq!(f.code, "ERR_PEN_REFUSED");
    assert!(f.message.starts_with("ERR_PEN_REFUSED: "));
    let f = from_pool(PoolError::Dial {
        code: Some(close_code::OVER_CAP),
        message: "over cap".into(),
    });
    assert_eq!(f.code, "ERR_PEN_OVER_CAP");
    assert_eq!(from_pool(PoolError::Timeout).code, "ERR_PEN_HTTP_TIMEOUT");
}

#[test]
fn a_panic_is_internal_and_a_throwing_callback_is_counted() {
    let s = svc();
    let (c, rx) = completion(false);
    s.inner.run(c, |_| panic!("boom"));
    assert_eq!(
        rx.try_recv().unwrap().unwrap_err().kind,
        PenHttpFailureKind::Internal
    );
    let (c, rx) = completion(false);
    s.inner.run(c, |once| {
        s.inner.spawn(once, async {
            if s_panics() {
                panic!("task boom");
            }
            Ok(String::new())
        })
    });
    let f = rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap_err();
    assert_eq!(f.kind, PenHttpFailureKind::Internal);
    assert_eq!(s.fault_counts()[0], 2);
    let (c, rx) = completion(true);
    s.inner.run(c, |_| Err(invalid("x")));
    assert!(rx.try_recv().unwrap().is_err());
    assert_eq!(s.fault_counts()[1], 1);
}

#[test]
fn a_dropped_runtime_delivers_canceled_once() {
    let s = svc();
    let (c, rx) = completion(false);
    s.inner
        .run(c, |once| s.inner.spawn(once, std::future::pending()));
    drop(s);
    let f = rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap_err();
    assert_eq!(f.kind, PenHttpFailureKind::Canceled);
    assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
}

#[test]
fn shutdown_is_idempotent_and_refuses_new_requests() {
    let s = svc();
    s.shutdown();
    s.shutdown();
    let (c, rx) = completion(false);
    s.fetch_to_sink(base().to_string(), c);
    assert_eq!(
        rx.try_recv().unwrap().unwrap_err().kind,
        PenHttpFailureKind::Canceled
    );
    assert_eq!(s.evict(), 0);
}

#[test]
fn the_compiled_relay_list_is_the_channels() {
    assert!(!pen_http_compiled_relays(PenChannel::Release).is_empty());
}

#[test]
fn shutdown_stops_runtime_and_drop_inside_tokio_worker_does_not_panic() {
    // 1. Explicit shutdown() must tear down the Tokio runtime so OS threads do not leak while
    // the foreign module still holds an Arc<PenHttpMedia>.
    let s = svc();
    let (c, rx) = completion(false);
    s.inner
        .run(c, |once| s.inner.spawn(once, std::future::pending()));
    assert!(
        lock(&s.inner.runtime).is_some(),
        "runtime must be started before shutdown"
    );
    s.shutdown();
    assert!(
        lock(&s.inner.runtime).is_none(),
        "shutdown() must tear down the Tokio runtime instead of leaking worker threads"
    );
    let f = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("pending task canceled on shutdown")
        .unwrap_err();
    assert_eq!(f.kind, PenHttpFailureKind::Canceled);

    // 2. Dropping (or shutting down) PenHttpMedia from inside a Tokio worker thread must NEVER
    // panic with "Cannot drop a runtime in a context where blocking is not allowed".
    let outer = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("outer runtime");
    let handle = outer.spawn(async {
        let media = svc();
        let (c, _rx) = completion(false);
        media
            .inner
            .run(c, |once| media.inner.spawn(once, std::future::pending()));
        assert!(lock(&media.inner.runtime).is_some());
        drop(media);
    });
    outer
        .block_on(handle)
        .expect("dropping PenHttpMedia inside a Tokio worker must not panic");

    let handle2 = outer.spawn(async {
        let media = svc();
        let (c, _rx) = completion(false);
        media
            .inner
            .run(c, |once| media.inner.spawn(once, std::future::pending()));
        media.shutdown();
        assert!(lock(&media.inner.runtime).is_none());
    });
    outer
        .block_on(handle2)
        .expect("calling shutdown() inside a Tokio worker must not panic");
}

#[test]
fn running_ops_table_enforces_hard_cap() {
    let s = svc();
    let mut guards = Vec::new();
    for i in 0..MAX_RUNNING_OPS {
        guards.push(
            s.inner
                .begin_op(&format!("op-{i}"))
                .expect("within running ops cap"),
        );
    }
    let err = s
        .inner
        .begin_op("op-overflow")
        .err()
        .expect("must reject once MAX_RUNNING_OPS are in flight");
    assert_eq!(err.kind, PenHttpFailureKind::OwnerBusy);
    drop(guards);
    assert!(s.inner.begin_op("op-after-drain").is_ok());
}
