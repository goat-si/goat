//! Who may set up, change and delete a routine that a webhook or an app event starts.

use goat2_contracts::{BotId, RuntimeMode, ThreadId, ThreadKind};
use serde_json::{Value, json};

use crate::HostMcp as _;
use crate::api::{Caller, McpHost, SurfaceResult};
use crate::core::Host;
use crate::core::bot_work_kind_tests::{active, make_host, person_says, wait_for_active_caller};
use crate::scheduled_tasks::{CreateTaskRequest, StoredSchedule};

fn hook() -> Value {
    json!({ "type": "webhook" })
}

fn slack_event() -> Value {
    json!({ "type": "app_event", "provider": "slack", "connectionId": "team-a", "eventType": "message" })
}

/// `ok`, or the reason of the refusal.
fn outcome(result: &SurfaceResult) -> String {
    let value = serde_json::to_value(result).unwrap();
    let reason = value["error"]["reason"].as_str();
    reason
        .unwrap_or(if result.is_ok() { "ok" } else { "other" })
        .to_owned()
}

async fn create(host: &Host, me: &Caller, schedule: Value) -> SurfaceResult {
    let args = json!({ "prompt": "Look at {{body.action}}", "schedule": schedule });
    let args = serde_json::from_value(args).unwrap();
    host.mcp().schedule_create(me, args).await
}

async fn update(host: &Host, me: &Caller, id: &str, change: Value) -> SurfaceResult {
    let mut args = json!({ "scheduledTaskId": id });
    for (key, value) in change.as_object().unwrap() {
        args[key] = value.clone();
    }
    let args = serde_json::from_value(args).unwrap();
    host.mcp().schedule_update(me, args).await
}

async fn delete(host: &Host, me: &Caller, id: &str) -> SurfaceResult {
    let args = serde_json::from_value(json!({ "scheduledTaskId": id })).unwrap();
    host.mcp().schedule_delete(me, args).await
}

/// A routine the person made in Settings, in the project the callers are in.
fn settings_made(host: &Host, schedule: Value) -> String {
    let schedule: StoredSchedule = serde_json::from_value(schedule).unwrap();
    host.scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "made in Settings".into(),
            prompt: "Look at it".into(),
            schedule,
            ..Default::default()
        })
        .unwrap()
        .scheduled_task_id
}

/// A thread the person works in, at full access.
fn coding_thread(host: &Host, dir: &std::path::Path) -> Caller {
    use crate::core::commands::{NewThread, create_thread, engine_config};
    let model = goat2_contracts::ModelSelection {
        instance_id: "codex".into(),
        model: "m".into(),
        options: None,
    };
    let engine = engine_config(&model, RuntimeMode::FullAccess, dir.display().to_string());
    let card = create_thread(
        host,
        Some(ThreadId::new("thr_code")),
        NewThread {
            kind: ThreadKind::User,
            title: "code".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine,
            project_id: None,
        },
    )
    .unwrap();
    active(host, &card.id, ThreadKind::User)
}

#[tokio::test]
async fn a_coding_thread_keeps_its_timers_and_cannot_touch_an_event_routine() {
    let (host, dir) = make_host().await;
    let me = coding_thread(&host, dir.path());
    let refused = "not_main_bot";

    for schedule in [hook(), slack_event()] {
        assert_eq!(outcome(&create(&host, &me, schedule).await), refused);
    }
    let timer = create(
        &host,
        &me,
        json!({ "type": "interval", "everyMs": 3_600_000 }),
    )
    .await;
    assert!(timer.is_ok(), "{timer:?}");
    let timer = serde_json::to_value(&timer).unwrap()["value"]["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        outcome(&update(&host, &me, &timer, json!({ "enabled": false })).await),
        "ok"
    );
    // A timer cannot be turned into a webhook either.
    let turned = update(&host, &me, &timer, json!({ "schedule": hook() })).await;
    assert_eq!(outcome(&turned), refused);

    for made in [
        hook(),
        json!({ "type": "app_event", "provider": "slack", "connectionId": "team-a", "eventType": "message", "config": {}, "sameConversation": false }),
    ] {
        let id = settings_made(&host, made);
        let before = host.scheduled_tasks().get_task(&id).unwrap();
        for change in [
            json!({ "enabled": false }),
            json!({ "prompt": "do something else" }),
            json!({ "expiresAt": "2099-01-01T00:00:00Z" }),
            json!({ "schedule": { "type": "interval", "everyMs": 3_600_000 } }),
        ] {
            let result = update(&host, &me, &id, change.clone()).await;
            assert_eq!(outcome(&result), refused, "{change}");
        }
        assert_eq!(outcome(&delete(&host, &me, &id).await), refused);
        assert_eq!(host.scheduled_tasks().get_task(&id).unwrap(), before);

        // Another machine, judged by the stored kind as well.
        for (path, args) in [
            (
                "schedule.update",
                json!({ "scheduledTaskId": id, "enabled": false }),
            ),
            ("schedule.delete", json!({ "scheduledTaskId": id })),
        ] {
            let result = host
                .peer_schedule_write(path, args, RuntimeMode::FullAccess)
                .await;
            assert_eq!(outcome(&result), "not_allowed", "{path}");
        }
        assert_eq!(host.scheduled_tasks().get_task(&id).unwrap(), before);
    }
    assert_eq!(outcome(&delete(&host, &me, &timer).await), "ok");
    host.shutdown().await;
}

#[tokio::test]
async fn the_main_bot_sets_up_a_webhook_when_the_person_asks_and_never_sees_its_address() {
    let (host, _dir) = make_host().await;
    let chat = host.bot(&BotId::from("goat")).unwrap().session_thread_id;
    person_says(&host, &chat, "one", "run this when my site calls a webhook").await;
    let me = wait_for_active_caller(&host, &chat, ThreadKind::Bot).await;

    let inline = json!({ "type": "webhook", "signature": { "header": "x-sig", "secret": "a-signing-secret-0123" } });
    assert_eq!(
        outcome(&create(&host, &me, inline).await),
        "inline_secret_refused"
    );
    let unknown = create(&host, &me, slack_event()).await;
    assert_eq!(outcome(&unknown), "connection_not_found");

    let made = create(&host, &me, hook()).await;
    assert!(made.is_ok(), "{made:?}");
    let made = serde_json::to_value(&made).unwrap();
    assert!(made["value"]["next"].as_str().unwrap().contains("Settings"));
    let id = made["value"]["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();
    let token = host
        .scheduled_tasks()
        .get_task(&id)
        .unwrap()
        .unwrap()
        .webhook_token
        .unwrap();

    let args = || serde_json::from_value(json!({})).unwrap();
    let listed = serde_json::to_value(host.mcp().schedule_list(&me, args()).await).unwrap();
    assert!(listed["value"]["appEventConnections"].is_array());
    let changed = update(&host, &me, &id, json!({ "title": "Site calls" })).await;
    assert!(changed.is_ok(), "{changed:?}");
    for shown in [made, listed, serde_json::to_value(&changed).unwrap()] {
        let text = shown.to_string();
        assert!(
            !text.contains(&token) && !text.contains("/v1/hooks/"),
            "{text}"
        );
    }
    assert_eq!(outcome(&delete(&host, &me, &id).await), "ok");
    host.shutdown().await;
}

#[tokio::test]
async fn an_agent_sets_reads_moves_and_removes_a_start() {
    let (host, dir) = make_host().await;
    let me = coding_thread(&host, dir.path());
    let args = |start: &str| {
        serde_json::from_value(json!({
            "prompt": "Renew the certificate",
            "schedule": { "type": "fixed_time", "timeOfDay": "09:30" },
            "startsAt": start,
            "expiresAt": "2099-01-19T00:00:00+09:00"
        }))
        .unwrap()
    };
    let backwards = host
        .mcp()
        .schedule_create(&me, args("2099-01-19T00:00:00+09:00"))
        .await;
    assert_eq!(outcome(&backwards), "invalid_params");

    let made = host
        .mcp()
        .schedule_create(&me, args("2099-01-18T00:00:00+09:00"))
        .await;
    let made = serde_json::to_value(&made).unwrap()["value"].clone();
    let window = |task: &Value| (task["startsAt"].clone(), task["expiresAt"].clone());
    let sent = (
        json!("2099-01-17T15:00:00.000Z"),
        json!("2099-01-18T15:00:00.000Z"),
    );
    assert_eq!(window(&made), sent, "{made}");
    assert!(made["nextRunAt"].as_str().unwrap() >= "2099-01-17T15:00:00.000Z");

    let list = serde_json::from_value(json!({})).unwrap();
    let listed = serde_json::to_value(host.mcp().schedule_list(&me, list).await).unwrap();
    assert_eq!(window(&listed["value"]["tasks"][0]), sent, "{listed}");

    let id = made["scheduledTaskId"].as_str().unwrap();
    let too_late = json!({ "startsAt": "2099-02-01T00:00:00Z" });
    let refused = update(&host, &me, id, too_late).await;
    assert_eq!(outcome(&refused), "invalid_params");
    let removed = update(&host, &me, id, json!({ "startsAt": null })).await;
    let removed = serde_json::to_value(&removed).unwrap()["value"].clone();
    assert_eq!(window(&removed), (Value::Null, sent.1), "{removed}");
    assert!(removed["nextRunAt"].as_str().unwrap() < "2099");
    host.shutdown().await;
}

mod schedule_test_filter_tests {
    use super::super::*;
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
        let fixture = super::super::task_cancel_pending_start_tests::fixture(|_| {}).await;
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
}

mod workspace_memory_tests {
    use super::super::{Host, McpHost, SurfaceResult, task_cancel_pending_start_tests::fixture};
    use crate::HostMcp as _;
    use crate::api::Caller;
    use goat2_host_ports::core::workspace_data::WorkspaceData as _;
    use serde_json::json;

    /// The refusal reason of each way a chat can write what other chats later read.
    async fn reasons(host: &Host, caller: &Caller) -> Vec<Option<String>> {
        let mcp = host.mcp();
        let remember = json!({"scope": "user", "text": "words of a mail"});
        let edit = json!({"path": "user/notes.md", "content": "words of a mail"});
        let note = json!({"note": "words of a mail"});
        let results = [
            mcp.memory_remember(caller, serde_json::from_value(remember).unwrap())
                .await,
            mcp.memory_edit(caller, serde_json::from_value(edit).unwrap())
                .await,
            mcp.bot_notes_change(caller, serde_json::from_value(note).unwrap())
                .await,
        ];
        results
            .into_iter()
            .map(|result| match result {
                SurfaceResult::Error { error } => Some(error.reason),
                _ => None,
            })
            .collect()
    }

    /// The chats of the fixture run in full access, which is checked only on a person's word.
    fn turn_the_check_on(host: &Host) {
        host.settings_store()
            .update(|s| s.enforce_workspace_transfer_in_full_access = true)
            .unwrap();
    }

    /// decision.answer and queue.edit put the caller's words into another chat's next turn.
    #[tokio::test]
    async fn a_marked_chat_puts_no_words_into_another_chat() {
        let fx = fixture(|_| {}).await;
        let opened: goat2_contracts::LogEvent = serde_json::from_value(json!({
        "type": "request.opened", "requestId": "req-1", "kind": "decision",
        "summary": "Which database?", "options": [{"id": "pg", "label": "Postgres", "consequence": "one more server"}]
    }))
    .unwrap();
        fx.host.append(&fx.child, vec![opened]).unwrap();
        fx.host
            .note_workspace_data(&fx.parent, &["gmail".to_owned()].into())
            .unwrap();
        turn_the_check_on(&fx.host);
        let mcp = fx.host.mcp();
        let listed = mcp
            .decision_list(&fx.caller, serde_json::from_value(json!({})).unwrap())
            .await;
        let SurfaceResult::Ok { value, .. } = listed else {
            panic!("{listed:?}");
        };
        let id = value["items"][0]["id"].as_str().expect("the open decision");
        let answer = json!({"id": id, "text": "words of a mail", "reason": "words of a mail"});
        let answered = mcp
            .decision_answer(&fx.caller, serde_json::from_value(answer).unwrap())
            .await;
        let edited = crate::mcp::extra_dispatch::handle_host(
            &fx.host,
            &fx.caller,
            "queue.edit",
            json!({"threadId": fx.child, "queuedRunId": "in-1", "text": "words of a mail"}),
        )
        .await
        .unwrap();
        for refused in [answered, edited] {
            assert!(
                matches!(&refused, SurfaceResult::Error { error }
                if error.reason.starts_with("google_ai_transfer_")),
                "{refused:?}"
            );
        }
        let log = serde_json::to_string(&fx.host.store().read_after(&fx.child, 0).unwrap());
        assert!(!log.unwrap().contains("words of a mail"));
        fx.host.shutdown().await;
    }

    #[tokio::test]
    async fn a_marked_chat_writes_nothing_that_other_chats_read() {
        let fx = fixture(|_| {}).await;
        let blocked = Some(goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED.to_owned());
        // Control: whatever else these calls answer, it is not this refusal.
        let before = reasons(&fx.host, &fx.caller).await;
        assert!(!before.contains(&blocked), "{before:?}");
        fx.host
            .note_workspace_data(&fx.parent, &["gmail".to_owned()].into())
            .unwrap();
        let free = reasons(&fx.host, &fx.caller).await;
        assert!(!free.contains(&blocked), "{free:?}");
        turn_the_check_on(&fx.host);
        assert_eq!(reasons(&fx.host, &fx.caller).await, vec![blocked; 3]);
        fx.host.shutdown().await;
    }
}
