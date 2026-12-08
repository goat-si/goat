//! `quota.spend` on the private wire (RL-C1): the frame carries only the admitted credential, a
//! newer helper's report decodes, an older helper's `bad_request` (unknown method) is an error the
//! host shows as spend unavailable, and a stopped helper is never started for it.

use super::credential_writer_tests::generation;
use super::*;
use crate::forge::credentials::CredentialMetadata;
use futures_util::poll;

fn backend() -> Arc<HelperBackend> {
    Arc::new(HelperBackend::new(HelperConfig {
        program: "unused".into(),
        args: vec![],
        initialize: json!({}),
        timeout: Duration::from_secs(5),
        initialization_timeout: None,
        run_as_node: false,
    }))
}

fn snapshot() -> CredentialSnapshot {
    CredentialSnapshot::external(
        CredentialMetadata {
            provider: "github".into(),
            origin: "https://github.com".into(),
            account: Some("fixture".into()),
            secret_kind: None,
        },
        SecretValue::new("CANARY-spend-wire"),
    )
    .unwrap()
}

fn fence(snapshot: &CredentialSnapshot) -> DispatchFence {
    DispatchFence {
        snapshot: snapshot.clone(),
        state: Arc::new(Mutex::new(super::super::State::default())),
        invalidated: Arc::new(AtomicBool::new(false)),
    }
}

async fn answer(reply: Value) -> Result<Value, ForgeBackendError> {
    let (generation, mut receiver) = generation();
    let backend = backend();
    *backend.inner.machine.lock().unwrap() = Machine::Ready(generation.clone());
    let snapshot = snapshot();
    let mut call = backend
        .dispatch_quota_spend(snapshot.identity(), snapshot.value(), fence(&snapshot))
        .unwrap();
    assert!(poll!(call.as_mut()).is_pending());
    let frame = receiver.recv().await.unwrap();
    let request: Value = serde_json::from_slice(&frame.bytes).unwrap();
    assert_eq!(request["method"], "quota.spend");
    let params = request["params"].as_object().unwrap();
    assert_eq!(params.keys().collect::<Vec<_>>(), vec!["credential"]);
    assert_eq!(params["credential"]["account"], "fixture");
    assert!(!format!("{frame:?}").contains("CANARY-spend-wire"));
    generation
        .pending
        .lock()
        .unwrap()
        .calls
        .get_mut(&frame.id)
        .unwrap()
        .dispatched = true;
    let mut reply = reply;
    reply["id"] = json!(frame.id);
    assert!(receive_frame(
        &generation,
        serde_json::to_vec(&reply).unwrap().as_slice()
    ));
    call.await
}

#[tokio::test]
async fn a_newer_helper_answers_spend_and_an_older_one_refuses_the_unknown_method() {
    let report = json!({"windows": [{"startMs": 1_796_734_800_000_u64, "operations": [{"operation": "watchFingerprintBatch", "calls": 2, "graphqlCalls": 2, "graphqlPoints": 6, "estimatedCalls": 0, "estimatedPoints": 0, "restCalls": 0, "notModified": 0, "refused": 0, "held": 0, "unanswered": 0, "routes": []}]}]});
    let value = answer(json!({"result": report})).await.unwrap();
    let parsed = parse_spend(value).unwrap();
    assert_eq!(parsed.windows[0].graphql_points(), 6);
    let error = answer(json!({"error": {"code": "bad_request", "message": "bad request"}}))
        .await
        .unwrap_err();
    assert!(matches!(
        error.downcast_ref::<ForgeError>(),
        Some(ForgeError::Transport)
    ));
}

#[test]
fn a_stopped_helper_is_never_started_for_spend() {
    let backend = backend();
    let snapshot = snapshot();
    let error = backend
        .dispatch_quota_spend(snapshot.identity(), snapshot.value(), fence(&snapshot))
        .err()
        .unwrap();
    assert!(matches!(
        error.downcast_ref::<ForgeError>(),
        Some(ForgeError::Unavailable)
    ));
    assert!(matches!(
        *backend.inner.machine.lock().unwrap(),
        Machine::Stopped
    ));
}

/// The spend request belongs to the helper generation it checked: a helper that stopped or was
/// replaced before the request is sent makes it unavailable, the replacement never sees it, and
/// no helper is started for it.
#[tokio::test]
async fn spend_is_bound_to_the_ready_helper_it_checked() {
    let snapshot = snapshot();
    let unavailable = |error: ForgeBackendError| {
        assert!(
            matches!(
                error.downcast_ref::<ForgeError>(),
                Some(ForgeError::Unavailable)
            ),
            "{error:?}"
        );
    };
    // Replaced: another generation became ready between the check and the send.
    let (checked, _checked_receiver) = generation();
    let (replacement, mut replacement_receiver) = generation();
    let replaced = backend();
    *replaced.inner.machine.lock().unwrap() = Machine::Ready(checked);
    let call = replaced
        .dispatch_quota_spend(snapshot.identity(), snapshot.value(), fence(&snapshot))
        .unwrap();
    *replaced.inner.machine.lock().unwrap() = Machine::Ready(replacement);
    unavailable(call.await.unwrap_err());
    assert!(
        replacement_receiver.try_recv().is_err(),
        "the replacement helper never receives the request"
    );
    // Stopped: the helper exited between the check and the send; nothing starts a new one.
    let (checked, _checked_receiver) = generation();
    let stopped = backend();
    *stopped.inner.machine.lock().unwrap() = Machine::Ready(checked);
    let call = stopped
        .dispatch_quota_spend(snapshot.identity(), snapshot.value(), fence(&snapshot))
        .unwrap();
    *stopped.inner.machine.lock().unwrap() = Machine::Stopped;
    unavailable(call.await.unwrap_err());
    assert!(matches!(
        *stopped.inner.machine.lock().unwrap(),
        Machine::Stopped
    ));
}
