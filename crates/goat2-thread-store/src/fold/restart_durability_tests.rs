use super::*;

fn fixture() -> (ThreadCard, Fold) {
    let value: serde_json::Value = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/card_file/example.json"
    ))
    .unwrap();
    (
        serde_json::from_value(value["card"].clone()).unwrap(),
        serde_json::from_value(value["fold"].clone()).unwrap(),
    )
}

fn event(card: &mut ThreadCard, fold: &mut Fold, seq: u64, event: LogEvent) {
    apply(
        card,
        fold,
        &LogLine::new(seq, "2026-12-02T00:00:00Z", event),
    );
}

#[test]
fn report_is_checkpointed_and_explicitly_clearable() {
    let (mut card, mut fold) = fixture();
    assert!(fold.report.is_none());
    let report = ThreadReport {
        run_id: RunId::new("r"),
        outcome: ThreadReportOutcome::Blocked,
        summary: "waiting".into(),
    };
    event(
        &mut card,
        &mut fold,
        2,
        LogEvent::ThreadChanged(Box::new(ThreadChanged {
            report: Some(Some(report.clone())),
            ..Default::default()
        })),
    );
    let saved = serde_json::to_string(&fold).unwrap();
    let mut fold: Fold = serde_json::from_str(&saved).unwrap();
    assert_eq!(fold.report, Some(report));
    let clear: ThreadChanged = serde_json::from_str(r#"{"report":null}"#).unwrap();
    event(
        &mut card,
        &mut fold,
        3,
        LogEvent::ThreadChanged(Box::new(clear)),
    );
    assert!(fold.report.is_none());
}

#[test]
fn new_run_clears_previous_report() {
    let (mut card, mut fold) = fixture();
    fold.report = Some(ThreadReport {
        run_id: RunId::new("old"),
        outcome: ThreadReportOutcome::Succeeded,
        summary: "done".into(),
    });
    event(
        &mut card,
        &mut fold,
        2,
        LogEvent::RunStarted(RunStarted {
            run_id: RunId::new("new"),
            input_ids: vec![],
            generation: 1,
            engine_ref: None,
        }),
    );
    assert!(fold.report.is_none());
}

#[test]
fn message_question_replaces_itself_and_is_superseded() {
    let (mut card, mut fold) = fixture();
    let old: RequestOpened = serde_json::from_str(
        r#"{"requestId":"q1","runId":"r","itemId":null,"kind":"question","summary":"Question"}"#,
    )
    .unwrap();
    assert_eq!(old.response_mode, None);
    event(
        &mut card,
        &mut fold,
        2,
        LogEvent::RequestOpened(old.clone()),
    );
    let mut resumed = old.clone();
    resumed.response_mode = Some(RequestResponseMode::Message);
    resumed.resumed_after_restart = Some(true);
    event(
        &mut card,
        &mut fold,
        3,
        LogEvent::RequestOpened(resumed.clone()),
    );
    assert_eq!(
        fold.open_requests,
        vec![RequestOpened {
            opened_at: Some("2026-12-02T00:00:00Z".into()),
            ..resumed
        }]
    );
    let mut newer = old;
    newer.request_id = RequestId::new("q2");
    event(
        &mut card,
        &mut fold,
        4,
        LogEvent::RequestResolved(RequestResolved {
            request_id: RequestId::new("q1"),
            outcome: RequestOutcome::Cancel,
            option_id: None,
            text: None,
            answers: None,
        }),
    );
    event(&mut card, &mut fold, 5, LogEvent::RequestOpened(newer));
    assert_eq!(fold.open_requests.len(), 1);
    assert_eq!(fold.open_requests[0].request_id, RequestId::new("q2"));
}

#[test]
fn uncertain_accepted_and_pending_steers_share_one_hold() {
    let (mut card, mut fold) = fixture();
    let run = RunId::new("r");
    fold.active_run_id = Some(run.clone());
    fold.active_run_reached_engine = true;
    let input = |id: &str| QueuedInput {
        input_id: InputId::new(id),
        text: id.into(),
        mode: InputMode::Steer,
        source: InputSource::User,
        attachments: vec![],
        context_records: vec![],
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        model_override: None,
        quoted_message: None,
    };
    fold.steered_inputs.push(input("accepted"));
    fold.pending_steers.push(input("pending"));
    event(
        &mut card,
        &mut fold,
        2,
        LogEvent::InputDelivered(InputDelivered {
            input_id: InputId::new("accepted"),
            run_id: run.clone(),
            delivered_as: DeliveredAs::Steer,
            outcome: DeliveryOutcome::KnownUnknown,
        }),
    );
    event(
        &mut card,
        &mut fold,
        3,
        LogEvent::RunFinished(RunFinished {
            run_id: run,
            outcome: RunOutcome::Interrupted,
            stopped_by: None,
            reason: None,
            token_usage: None,
            model_unavailable: None,
        }),
    );
    assert!(fold.queued_inputs.is_empty());
    assert!(fold.steered_inputs.is_empty());
    assert!(fold.pending_steers.is_empty());
    assert_eq!(fold.held_inputs.len(), 1);
    assert_eq!(
        fold.held_inputs[0]
            .inputs
            .iter()
            .map(|i| i.input_id.as_str())
            .collect::<Vec<_>>(),
        vec!["accepted", "pending"]
    );
    assert_eq!(
        fold.open_requests
            .iter()
            .filter(|r| r.kind == RequestKind::Resend)
            .count(),
        1
    );
}

#[test]
fn display_parent_survives_checkpoints_and_unrelated_changes_without_rewriting_lineage() {
    use serde_json::json;

    let (mut card, mut fold) = fixture();
    let launch = json!({"kind":"launch","threadId":"launcher","environmentId":null,"environmentLabel":null,"threadTitle":null});
    card.launched_by = Some(serde_json::from_value(launch.clone()).unwrap());
    let parent = card.parent.clone();
    assert!(
        serde_json::to_value(&card)
            .unwrap()
            .get("organizedParentThreadId")
            .is_none()
    );
    for (seq, patch, expected) in [
        (
            2,
            json!({"organizedParentThreadId":"new-parent"}),
            json!("new-parent"),
        ),
        (3, json!({"title":"renamed"}), json!("new-parent")),
        (4, json!({"organizedParentThreadId":null}), json!(null)),
        (5, json!({"title":"again"}), json!(null)),
    ] {
        let change: ThreadChanged = serde_json::from_value(patch).unwrap();
        event(
            &mut card,
            &mut fold,
            seq,
            LogEvent::ThreadChanged(Box::new(change)),
        );
        let saved = serde_json::to_value(&card).unwrap();
        assert_eq!(saved.get("organizedParentThreadId"), Some(&expected));
        assert_eq!(saved["launchedBy"], launch);
        card = serde_json::from_value(saved).unwrap();
        assert_eq!(card.parent, parent);
    }
}
