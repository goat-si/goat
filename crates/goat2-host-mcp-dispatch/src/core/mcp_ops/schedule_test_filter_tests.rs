use super::*;
use crate::HostMcp as _;
use goat2_host_ports::scheduled_tasks::semantic_filter::{
    ClassificationRequest, ClassificationVerdict, ClassifierError, EventClassifier,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

struct MatchingClassifier {
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl EventClassifier for MatchingClassifier {
    async fn classify(
        &self,
        _: &ClassificationRequest,
    ) -> Result<ClassificationVerdict, ClassifierError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(ClassificationVerdict {
            matches: true,
            confidence: 0.95,
            reason: "The sample is a failed CI run".into(),
        })
    }
}

#[tokio::test]
async fn schedule_test_filter_uses_the_installed_classifier() {
    let fixture = super::task_cancel_pending_start_tests::fixture(|_| {}).await;
    let classifier = Arc::new(MatchingClassifier {
        calls: AtomicUsize::new(0),
    });
    fixture
        .host
        .bot_state()
        .scheduled_tasks()
        .set_event_classifier(classifier.clone());
    let args = serde_json::from_value(json!({
        "prompt": "CI {{body.conclusion}}",
        "filters": [{"path": "body.action", "op": "equals", "value": "completed"}],
        "semanticFilter": {"instruction": "A failed CI run", "minConfidence": 0.8},
        "deliveryMode": "post",
        "sample": {"body": {"action": "completed", "conclusion": "failure"}}
    }))
    .unwrap();
    let args: crate::mcp::schedule::ScheduleTestFilterArgs = args;

    let result = fixture
        .host
        .mcp()
        .schedule_test_filter(&fixture.caller, args.clone())
        .await;
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("dry run failed: {result:?}");
    };
    assert_eq!(classifier.calls.load(Ordering::SeqCst), 1);
    assert_eq!(value["dryRun"], true);
    assert_eq!(value["filtersPassed"], true);
    assert_eq!(value["semanticFilter"]["evaluated"], true);
    assert_eq!(value["wouldFire"], true);
    assert_eq!(value["deliveryMode"], "post");
    assert_eq!(value["target"]["kind"], "bound_thread");
    assert_eq!(value["target"]["threadId"], fixture.parent.as_str());
    assert_eq!(value["rendered"]["text"], "CI failure");

    // The sample of a chat with Google Workspace data does not reach the background model.
    fixture
        .host
        .note_workspace_data(&fixture.parent, &["gmail".to_owned()].into())
        .unwrap();
    let set_mode = |mode| {
        let changed = goat2_contracts::ThreadChanged {
            runtime_mode: Some(mode),
            ..Default::default()
        };
        let line = goat2_contracts::LogEvent::ThreadChanged(Box::new(changed));
        (fixture.host.append(&fixture.parent, vec![line])).unwrap();
    };
    set_mode(goat2_contracts::RuntimeMode::ApprovalRequired);
    let refused = fixture
        .host
        .mcp()
        .schedule_test_filter(&fixture.caller, args.clone())
        .await;
    assert!(matches!(refused, SurfaceResult::Error { error }
        if error.reason == goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED));
    assert_eq!(classifier.calls.load(Ordering::SeqCst), 1);

    // Full access does not stop it, also where no background model is set up.
    set_mode(goat2_contracts::RuntimeMode::FullAccess);
    let run = (fixture.host.mcp())
        .schedule_test_filter(&fixture.caller, args)
        .await;
    assert!(matches!(run, SurfaceResult::Ok { .. }), "{run:?}");
    assert_eq!(classifier.calls.load(Ordering::SeqCst), 2);
}
