// discipline-allow: test-no-duplicate-sibling-file full_access_app_tests.rs is at its line cap and shares this harness
// Included inside mod remote_launch_person_turn, whose harness it uses. Owner 2027-01-01: who starts a run or
// steers into it never decides computer use. Only the mode, a revoke, a Decline and the other guards do.

/// Keys of what the host brings into a thread: reports and completions from another machine, a pull request
/// watch, a background wait and a schedule.
const HOST_KEYS: [&str; 5] =
    ["remote-report:corr:seq:", "remote-complete:corr:", "pr-watch:", "background-wait:", "fire_"];

fn host_source(key: &str) -> InputSource {
    if key.starts_with("remote-") {
        InputSource::Child { thread_id: ThreadId::new("thr_on_another_machine") }
    } else {
        InputSource::System
    }
}

impl Harness {
    async fn steer(&self, run: &Caller, key: &str, from: InputSource, sender: Option<&ThreadId>) {
        crate::core::commands::ask(&self.host, &run.thread_id, |tx| {
            Msg::Input(
                NewInput {
                    from,
                    mode: Some(InputMode::Steer),
                    created_by: sender.map(|_| Actor::Agent),
                    sender_thread_id: sender.cloned(),
                    creation_source: sender.map(|_| CreationSource::Mcp),
                    ..NewInput::system("look at the app".into(), key.to_owned())
                },
                tx,
            )
        })
        .await
        .unwrap();
        wait_for_steer(&self.host, &run.thread_id, &run.run_id, key).await;
    }
}

/// Owner 2027-01-01: a person's steer and everything that comes in from outside leave computer use open
/// in a full-access run, whoever started it. A revoke, a Decline and a lower mode still close it.
#[tokio::test]
async fn no_steer_from_a_person_or_from_outside_takes_computer_use_away() {
    let h = Harness::open().await;
    let bot = h.full_access_bot().await;
    let stranger = h.new_thread(h.plain("stranger", RuntimeMode::FullAccess), None);
    let own = h.new_thread(h.plain("own", RuntimeMode::FullAccess), None);
    h.person_says(&own, "own-start", "open finder", "followup").await;
    let own = h.caller(&own, None).await;
    let bot_run = h
        .input(&bot.session_thread_id, "fire_bot_steer", InputSource::System, None)
        .await;
    let worker = h.task_create(&own, "steered-worker").await;
    let remote = h.remote_task("steered-remote", "thr_hub", RuntimeMode::FullAccess).await;
    let channel = |kind: &str| -> InputSource {
        serde_json::from_value(match kind {
            "slack" => serde_json::json!({
                "kind": "slack", "connectionId": "c", "teamId": "T", "channelId": "C", "userId": "U", "messageTs": "1.0",
                "replyAddress": {"channelId": "C", "threadTs": "1.0"}
            }),
            "discord" => serde_json::json!({
                "kind": "discord", "connectionId": "c", "channelId": "C", "userId": "U", "messageId": "m"
            }),
            "sidecar" => serde_json::json!({
                "kind": "sidecar", "slotId": "s", "senderId": "u", "eventKey": "e"
            }),
            _ => serde_json::json!({
                "kind": "telegram", "connectionId": "c", "chatId": "1", "userId": "u", "messageId": "m"
            }),
        })
        .unwrap()
    };
    for (name, run) in [("own", &own), ("bot", &bot_run), ("worker", &worker), ("remote", &remote)] {
        let key = format!("person-{name}");
        h.person_says(&run.thread_id, &key, "look at the other window", "steer").await;
        wait_for_steer(&h.host, &run.thread_id, &run.run_id, &key).await;
        h.assert_no_card(run, &format!("{name}: person's steer")).await;
        for (what, from, sender) in [
            ("thread.send", InputSource::System, Some(&stranger)),
            ("slack", channel("slack"), None),
            ("discord", channel("discord"), None),
            ("telegram", channel("telegram"), None),
            ("sidecar", channel("sidecar"), None),
        ] {
            h.steer(run, &format!("{what}-{name}"), from, sender).await;
            h.assert_no_card(run, &format!("{name}: {what}")).await;
        }
        for key in HOST_KEYS {
            h.steer(run, &format!("{key}{name}"), host_source(key), None).await;
            h.assert_no_card(run, &format!("{name}: {key}")).await;
        }
    }
    // The same as what starts the run.
    for key in HOST_KEYS {
        let thread = h.new_thread(h.plain(key, RuntimeMode::FullAccess), None);
        let run = h.input(&thread, &format!("{key}start"), host_source(key), None).await;
        h.assert_no_card(&run, key).await;
    }
    let thread = h.new_thread(h.plain("sent", RuntimeMode::FullAccess), None);
    h.assert_no_card(&h.sends(&own, &thread).await, "thread.send").await;

    // What the person took back stays taken back, and a lower mode asks at once.
    h.desk.revoke(&remote.thread_id, "com.apple.Mail").unwrap();
    h.steer(&remote, "after-revoke", channel("telegram"), None).await;
    assert_eq!(h.launch_app_code(&remote, "com.apple.Mail").await, ASKS);
    assert_eq!(h.launch_app_code(&remote, "com.apple.finder").await, ADMITTED);
    h.set_mode(&own.thread_id, "approval-required").await;
    h.assert_asks(&own, "lowered").await;
    assert_eq!(h.launch_app_code(&worker, "com.apple.finder").await, ASKS, "its worker");
}

/// Owner 2027-01-01: what the person chose Always allow for stays allowed in a lower mode, whoever starts
/// the next run. Another app still asks, and so does this one after a revoke.
#[tokio::test]
async fn always_allow_holds_in_a_lower_mode_whoever_started_the_run() {
    let h = Harness::open().await;
    let root = h.new_thread(h.plain("always", RuntimeMode::ApprovalRequired), None);
    h.person_says(&root, "always-start", "open notes", "followup").await;
    let first = h.caller(&root, None).await;
    assert_eq!(h.launch_app_code(&first, "com.apple.Notes").await, ASKS);
    h.host
        .command(desk_command(serde_json::json!({
            "type": "resolve_request", "reqId": "always-notes", "clientRequestId": "always-notes",
            "threadId": root,
            "requestId": request_id(&root, &first.run_id, "com.apple.Notes"),
            "outcome": "acceptForSession"
        })))
        .await
        .unwrap();
    h.finish(&root, &first).await;

    let report = InputSource::Child { thread_id: ThreadId::new("thr_on_another_machine") };
    let run = h.input(&root, "remote-report:corr:seq:1", report, None).await;
    assert_eq!(h.launch_app_code(&run, "com.apple.Notes").await, ADMITTED);
    assert!(is_granted(&h.mcp_cua_apps(&run, "com.apple.Notes").await));
    assert!(is_updated(&h.mcp_cua_update(&run, "com.apple.Notes").await));
    assert_eq!(h.launch_app_code(&run, "com.apple.finder").await, ASKS);
    h.desk.revoke(&root, "com.apple.Notes").unwrap();
    assert_eq!(h.launch_app_code(&run, "com.apple.Notes").await, ASKS);
    assert!(matches!(
        h.mcp_cua_apps(&run, "com.apple.Notes").await,
        SurfaceResult::NeedsHuman { .. }
    ));
}

/// A goal that goes on starts a run without an input. Full access holds there too.
#[tokio::test]
async fn a_goal_that_goes_on_needs_no_card() {
    let h = Harness::open().await;
    let root = h.new_thread(h.plain("goal", RuntimeMode::FullAccess), None);
    let first = h.input(&root, "goal-first", InputSource::System, None).await;
    h.finish(&root, &first).await;
    let goal = Caller { run_id: RunId::new("run_goal"), ..first };
    let lines = serde_json::json!([{"type": "run.started", "runId": "run_goal", "inputIds": [], "generation": 1}]);
    h.host.append(&root, serde_json::from_value(lines).unwrap()).unwrap();
    assert!(h.desk.full_access_app_run(&root, &goal.run_id, "com.apple.finder").await);
    assert!(h.desk.full_access_foreground_run(&root, &goal.run_id).await);
}
