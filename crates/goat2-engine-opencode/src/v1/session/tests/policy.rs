//! Runtime and interaction modes of a running session, and the folders beside its work folder: what is written
//! to the native session and its children, and when.

use serde_json::json;

use super::*;

fn in_mode(mode: RuntimeMode, interaction_mode: ProviderInteractionMode) -> Settings {
    Settings {
        interaction_mode,
        ..settings_for("test/model", mode)
    }
}

fn rule(permission: &str, action: &str) -> Value {
    json!({"permission": permission, "pattern": "*", "action": action})
}

/// What OpenCode does for permission in an update: the last matching rule wins.
fn effective(update: &Value, permission: &str) -> String {
    update["permission"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|r| (r["permission"] == permission || r["permission"] == "*") && r["pattern"] == "*")
        .and_then(|r| r["action"].as_str())
        .unwrap_or_default()
        .to_owned()
}

impl Harness {
    fn ended(&self) -> usize {
        self.sink.count(|event| matches!(event, Ev::Exited { .. }))
    }

    /// One accepted turn that ran to its end.
    async fn whole_turn(&self, settings: Settings) {
        let before = self.sink.count(is_finished);
        let started = self.session.start_turn(input("hello"), settings).await;
        assert!(
            matches!(started, TurnStartResult::Accepted { .. }),
            "{started:?}"
        );
        self.sink
            .wait(|events| events.iter().filter(|e| is_finished(e)).count() > before)
            .await;
    }
}

#[tokio::test]
async fn a_plan_turn_denies_edits_before_its_prompt_and_the_next_turn_gives_them_back() {
    use ProviderInteractionMode::{Default as Build, Plan};
    let h = start().await;
    h.whole_turn(in_mode(RuntimeMode::FullAccess, Plan)).await;
    let calls = h.fake.calls();
    let position = |method: &str| calls.iter().position(|(name, _)| name == method).unwrap();
    assert!(position("update") < position("prompt"), "{calls:?}");
    let update = &h.fake.updates_of("session-fake")[0];
    assert_eq!(effective(update, "edit"), "deny");
    assert_eq!(effective(update, "bash"), "allow");
    assert_eq!(h.fake.calls_of("prompt")[0]["agent"], "plan");

    // The same mode again writes nothing.
    h.whole_turn(in_mode(RuntimeMode::FullAccess, Plan)).await;
    assert_eq!(h.fake.count("update"), 1);

    h.whole_turn(in_mode(RuntimeMode::FullAccess, Build)).await;
    let update = &h.fake.updates_of("session-fake")[1];
    assert_eq!(effective(update, "edit"), "allow");
    assert!(
        !update["permission"]
            .as_array()
            .unwrap()
            .contains(&rule("edit", "deny"))
    );
    assert!(h.fake.calls_of("prompt")[2].get("agent").is_none());
    h.shutdown().await;
}

#[tokio::test]
async fn an_explicit_agent_stays_selected_in_plan_mode() {
    let h = start().await;
    let mut settings = in_mode(RuntimeMode::Auto, ProviderInteractionMode::Plan);
    settings.model_selection.options = Some(vec![goat2_contracts::ProviderOptionSelection {
        id: "agent".into(),
        value: goat2_contracts::ProviderOptionSelectionValue::Text("architect".into()),
    }]);
    h.whole_turn(settings).await;
    assert_eq!(h.fake.calls_of("prompt")[0]["agent"], "architect");
    let update = &h.fake.updates_of("session-fake")[0];
    assert_eq!(effective(update, "edit"), "deny");
    h.shutdown().await;
}

#[tokio::test]
async fn a_session_started_or_resumed_in_plan_mode_denies_edits_and_can_leave_it() {
    use ProviderInteractionMode::{Default as Build, Plan};
    let fake = Fake::start().await;
    let plan = StartParams {
        settings: in_mode(RuntimeMode::AutoAcceptEdits, Plan),
        native_subagent_limit: Some(0),
        ..params()
    };
    let h = start_with(&fake, plan.clone()).await;
    let created = &fake.calls_of("create")[0];
    assert_eq!(effective(created, "edit"), "deny");
    assert_eq!(effective(created, "task"), "deny");
    h.whole_turn(plan.settings.clone()).await;
    assert_eq!(fake.count("update"), 0, "the policy was already right");
    h.shutdown().await;

    let resumed = StartParams {
        resume: Some("session-fake".into()),
        settings: in_mode(RuntimeMode::AutoAcceptEdits, Build),
        ..plan
    };
    let h = start_with(&fake, resumed).await;
    let update = &fake.updates_of("session-fake")[0];
    assert_eq!(effective(update, "edit"), "allow");
    assert_eq!(effective(update, "task"), "deny");
    h.shutdown().await;
}

#[tokio::test]
async fn a_runtime_mode_switch_rewrites_the_root_and_its_tracked_children_live() {
    use ProviderInteractionMode::{Default as Build, Plan};
    let h = start().await;
    h.whole_turn(settings()).await;
    h.send(
        "session.created",
        json!({"info": {"id": "child-1", "parentID": "session-fake", "permission": [{"permission": "read", "pattern": "/private/*", "action": "deny"}]}}),
    )
    .await;
    assert_eq!(effective(&h.fake.updates_of("child-1")[0], "bash"), "allow");

    h.whole_turn(in_mode(RuntimeMode::ApprovalRequired, Build))
        .await;
    let root = h.fake.updates_of("session-fake").pop().unwrap();
    let child = h.fake.updates_of("child-1").pop().unwrap();
    for update in [&root, &child] {
        assert_eq!(effective(update, "bash"), "ask");
        assert_eq!(effective(update, "edit"), "ask");
    }
    let own = json!({"permission": "read", "pattern": "/private/*", "action": "deny"});
    assert!(child["permission"].as_array().unwrap().contains(&own));
    let calls = h.fake.calls();
    let last = |method: &str| calls.iter().rposition(|(name, _)| name == method).unwrap();
    assert!(last("update") < last("prompt"));

    // Plan reaches the children too, and leaving it gives them back what they had.
    h.whole_turn(in_mode(RuntimeMode::Auto, Plan)).await;
    let child = h.fake.updates_of("child-1").pop().unwrap();
    assert_eq!(effective(&child, "edit"), "deny");
    h.whole_turn(in_mode(RuntimeMode::Auto, Build)).await;
    let child = h.fake.updates_of("child-1").pop().unwrap();
    assert_eq!(effective(&child, "edit"), "allow");
    assert_eq!(effective(&child, "bash"), "ask");
    assert!(child["permission"].as_array().unwrap().contains(&own));
    assert_eq!(h.ended(), 0);
    h.shutdown().await;
}

impl Harness {
    /// OpenCode's task tool creates a child: it gives it the edit denies of the parent's agent, every deny and
    /// folder rule the parent's session ever got, and its own denies for a subagent.
    async fn spawn_child(&self, id: &str, agent_denies_edits: bool) {
        let mut rules: Vec<Value> = Vec::new();
        if agent_denies_edits {
            rules.push(rule("edit", "deny"));
        }
        rules.extend(
            self.fake
                .stored_rules("session-fake")
                .into_iter()
                .filter(|r| r["permission"] == "external_directory" || r["action"] == "deny"),
        );
        rules.push(rule("todowrite", "deny"));
        self.fake.set_permission(id, json!(rules));
        self.send(
            "session.created",
            json!({"info": {"id": id, "parentID": "session-fake", "permission": rules}}),
        )
        .await;
    }

    /// Give spawned work time to reach the held update.
    async fn settle_spawned(&self) {
        tokio::time::sleep(Duration::from_millis(60)).await; // discipline-allow: test-fixed-sleep only lets the turn start run into the held update; the result is asserted after its release
    }

    /// What OpenCode now does for permission in session id.
    fn allowed(&self, id: &str, permission: &str) -> String {
        effective(
            &json!({"permission": self.fake.stored_rules(id)}),
            permission,
        )
    }
}

#[tokio::test]
async fn a_child_created_in_plan_mode_cannot_edit_until_plan_ends() {
    use ProviderInteractionMode::{Default as Build, Plan};
    for mode in [RuntimeMode::FullAccess, RuntimeMode::Auto] {
        let h = start().await;
        h.whole_turn(in_mode(mode.clone(), Plan)).await;
        h.spawn_child("child-1", true).await;
        assert_eq!(h.allowed("child-1", "edit"), "deny");
        h.whole_turn(in_mode(mode.clone(), Plan)).await;
        assert_eq!(h.allowed("child-1", "edit"), "deny");
        h.whole_turn(in_mode(mode.clone(), Build)).await;
        assert_eq!(h.allowed("child-1", "edit"), "allow", "{mode:?}");
        assert_eq!(h.allowed("child-1", "todowrite"), "deny");
        // The denies of the finished Plan turns are still in the parent's rules, but no longer in force.
        h.spawn_child("child-2", false).await;
        assert_eq!(h.allowed("child-2", "edit"), "allow", "{mode:?}");
        // An agent that may not edit has no child that may.
        h.spawn_child("child-3", true).await;
        assert_eq!(h.allowed("child-3", "edit"), "deny", "{mode:?}");
        h.shutdown().await;
    }
}

#[tokio::test]
async fn children_after_a_mode_switch_get_the_new_mode_and_nothing_piles_up() {
    use ProviderInteractionMode::Default as Build;
    let h = start().await;
    h.whole_turn(in_mode(RuntimeMode::ApprovalRequired, Build))
        .await;
    h.whole_turn(in_mode(RuntimeMode::FullAccess, Build)).await;
    h.spawn_child("child-1", false).await;
    for permission in ["bash", "edit", "webfetch", "external_directory"] {
        assert_eq!(h.allowed("child-1", permission), "allow", "{permission}");
    }
    h.whole_turn(in_mode(RuntimeMode::ApprovalRequired, Build))
        .await;
    assert_eq!(h.allowed("child-1", "bash"), "ask");
    assert_eq!(h.allowed("session-fake", "bash"), "ask");
    let written = h.fake.count("update");
    for _ in 0..3 {
        h.whole_turn(in_mode(RuntimeMode::ApprovalRequired, Build))
            .await;
    }
    assert_eq!(h.fake.count("update"), written);
    let sizes: Vec<usize> = h
        .fake
        .updates_of("child-1")
        .iter()
        .map(|update| update["permission"].as_array().unwrap().len())
        .collect();
    h.whole_turn(in_mode(RuntimeMode::FullAccess, Build)).await;
    h.whole_turn(in_mode(RuntimeMode::ApprovalRequired, Build))
        .await;
    let last = h.fake.updates_of("child-1").pop().unwrap();
    assert_eq!(
        last["permission"].as_array().map(Vec::len),
        sizes.last().copied()
    );
    h.shutdown().await;
}

/// The first policy of a new child is still on its way, with the old mode, when the mode changes.
#[tokio::test]
async fn a_child_whose_first_policy_is_in_flight_ends_with_the_new_mode() {
    let h = start().await;
    let gate = h.fake.hold_update("child-1");
    h.fake.push(
        "session.created",
        json!({"info": {"id": "child-1", "parentID": "session-fake"}}),
    );
    gate.reached().await;
    let session = Arc::clone(&h.session);
    let starting = tokio::spawn(async move {
        let strict = in_mode(
            RuntimeMode::ApprovalRequired,
            ProviderInteractionMode::Default,
        );
        session.start_turn(input("hello"), strict).await
    });
    h.eventually(|h| !h.fake.updates_of("session-fake").is_empty())
        .await;
    h.settle_spawned().await;
    gate.release();
    let started = tokio::time::timeout(WAIT, starting).await.unwrap().unwrap();
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    h.routed().await;
    assert_eq!(h.allowed("child-1", "bash"), "ask");
    assert_eq!(h.allowed("child-1", "edit"), "ask");
    h.shutdown().await;
}

/// The server has a child whose event GOAT did not see yet.
#[tokio::test]
async fn a_child_only_the_server_knows_follows_plan_mode_and_its_late_event_changes_nothing() {
    let h = start().await;
    h.fake.set_children("session-fake", &["child-1"]);
    h.whole_turn(in_mode(
        RuntimeMode::FullAccess,
        ProviderInteractionMode::Plan,
    ))
    .await;
    assert_eq!(h.allowed("child-1", "edit"), "deny");
    h.send(
        "session.created",
        json!({"info": {"id": "child-1", "parentID": "session-fake", "permission": []}}),
    )
    .await;
    assert_eq!(h.allowed("child-1", "edit"), "deny");
    h.shutdown().await;
}

/// The settings a switch without a turn recorded say nothing about the server's policy.
#[tokio::test]
async fn a_plan_turn_is_enforced_after_the_mode_was_already_set() {
    let h = start().await;
    let plan = in_mode(RuntimeMode::FullAccess, ProviderInteractionMode::Plan);
    h.session.set_config(plan.clone()).await.unwrap();
    h.whole_turn(plan).await;
    let update = &h.fake.updates_of("session-fake")[0];
    assert_eq!(effective(update, "edit"), "deny");
    h.shutdown().await;
}

#[tokio::test]
async fn a_refused_mode_switch_declines_the_turn_and_a_partial_one_ends_the_session() {
    let h = start().await;
    let strict = in_mode(
        RuntimeMode::ApprovalRequired,
        ProviderInteractionMode::Default,
    );
    h.fake.fail_update("session-fake", 400);
    let refused = h.session.start_turn(input("hello"), strict.clone()).await;
    assert!(
        matches!(refused, TurnStartResult::Declined { .. }),
        "{refused:?}"
    );
    assert_eq!((h.fake.count("prompt"), h.ended()), (0, 0));
    h.shutdown().await;

    let h = start().await;
    h.send(
        "session.created",
        json!({"info": {"id": "child-1", "parentID": "session-fake"}}),
    )
    .await;
    h.fake.fail_update("child-1", 400);
    let partial = h.session.start_turn(input("hello"), strict).await;
    assert!(
        matches!(partial, TurnStartResult::Declined { .. }),
        "{partial:?}"
    );
    assert_eq!((h.fake.count("prompt"), h.ended()), (0, 1));
    h.shutdown().await;
}

#[tokio::test]
async fn a_mode_switch_never_touches_a_session_that_runs_work_goat_does_not_own() {
    let h = start().await;
    h.fake.set_status("session-fake", "busy");
    let plan = in_mode(RuntimeMode::FullAccess, ProviderInteractionMode::Plan);
    assert!(matches!(
        h.session.start_turn(input("hello"), plan.clone()).await,
        TurnStartResult::RefusedUnowned { .. }
    ));
    assert_eq!((h.fake.count("update"), h.fake.count("prompt")), (0, 0));
    assert!(matches!(
        h.session.start_continuation("key", input("x"), plan).await,
        TurnStartResult::Declined { .. }
    ));
    h.shutdown().await;
}

#[tokio::test]
async fn a_model_switch_is_recorded_for_the_next_prompt_and_writes_nothing() {
    let h = start().await;
    let model_b = settings_for("test/model-b", RuntimeMode::FullAccess);
    h.session.set_config(model_b.clone()).await.unwrap();
    let bad = h
        .session
        .set_config(settings_for("no-slash", RuntimeMode::ApprovalRequired))
        .await;
    assert!(matches!(bad, Err(EngineError::Transport(_))));
    assert_eq!(h.fake.count("update"), 0);
    h.whole_turn(model_b).await;
    assert_eq!(
        h.fake.calls_of("prompt")[0]["model"],
        json!({"providerID": "test", "modelID": "model-b"})
    );
    h.shutdown().await;
}

#[tokio::test]
async fn a_settings_change_moves_the_idle_session_and_its_children_to_the_new_mode() {
    let h = start().await;
    h.spawn_child("child-1", false).await;
    let strict = settings_for("test/model-b", RuntimeMode::ApprovalRequired);
    h.session.set_config(strict.clone()).await.unwrap();
    for id in ["session-fake", "child-1"] {
        assert_eq!(h.allowed(id, "bash"), "ask", "{id}");
        assert_eq!(h.allowed(id, "edit"), "ask", "{id}");
    }
    h.spawn_child("child-2", false).await;
    assert_eq!(h.allowed("child-2", "bash"), "ask");
    // The next turn finds everything as it wants it.
    let written = h.fake.count("update");
    h.whole_turn(strict).await;
    h.session
        .set_config(settings_for("test/model-b", RuntimeMode::ApprovalRequired))
        .await
        .unwrap();
    assert_eq!(h.fake.count("update"), written);
    // OpenCode adds what GOAT writes to the rules it has, so the way back is written as well.
    h.session.set_config(settings()).await.unwrap();
    for id in ["session-fake", "child-1", "child-2"] {
        assert_eq!(h.allowed(id, "bash"), "allow", "{id}");
    }
    assert_eq!(h.ended(), 0);
    h.shutdown().await;
}

#[tokio::test]
async fn a_settings_change_reaches_the_turn_that_runs() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.busy().await;
    h.session
        .set_config(settings_for("test/model", RuntimeMode::ApprovalRequired))
        .await
        .unwrap();
    assert_eq!(h.allowed("session-fake", "bash"), "ask");
    assert_eq!((h.ended(), h.sink.count(is_finished)), (0, 0));
    h.session.interrupt(&turn).await.unwrap();
    h.shutdown().await;
}

#[tokio::test]
async fn a_settings_change_that_opencode_refuses_changes_nothing_and_a_partial_one_ends_the_session()
 {
    let strict = settings_for("test/model", RuntimeMode::ApprovalRequired);
    let h = start().await;
    h.fake.fail_update("session-fake", 400);
    let refused = h.session.set_config(strict.clone()).await;
    assert!(
        matches!(refused, Err(EngineError::Transport(_))),
        "{refused:?}"
    );
    assert_eq!(h.ended(), 0);
    // What the session has is still what it is said to have.
    h.whole_turn(settings()).await;
    h.shutdown().await;

    let h = start().await;
    h.spawn_child("child-1", false).await;
    h.fake.fail_update("child-1", 400);
    assert!(h.session.set_config(strict.clone()).await.is_err());
    assert_eq!(h.ended(), 1);
    assert!(h.session.set_config(strict).await.is_err(), "it is closed");
    h.shutdown().await;
}

#[tokio::test]
async fn a_settings_change_never_touches_work_goat_does_not_own() {
    let h = start().await;
    h.fake.set_status("session-fake", "busy");
    let strict = settings_for("test/model", RuntimeMode::ApprovalRequired);
    assert!(h.session.set_config(strict).await.is_err());
    assert_eq!((h.fake.count("update"), h.ended()), (0, 0));
    h.shutdown().await;
}

#[tokio::test]
async fn nothing_is_written_when_nobody_knows_what_runs() {
    let h = start().await;
    h.fake.break_status();
    let strict = settings_for("test/model", RuntimeMode::ApprovalRequired);
    assert!(h.session.set_config(strict).await.is_err());
    assert_eq!((h.fake.count("update"), h.ended()), (0, 0));
    h.shutdown().await;
}

/// A subagent is this session's own work, and a person can take access away from one that runs.
#[tokio::test]
async fn a_settings_change_reaches_a_subagent_that_runs() {
    let h = start().await;
    h.spawn_child("child-1", false).await;
    h.fake.set_status("child-1", "busy");
    let strict = settings_for("test/model", RuntimeMode::ApprovalRequired);
    h.session.set_config(strict).await.unwrap();
    assert_eq!(h.allowed("child-1", "bash"), "ask");
    h.shutdown().await;
}

/// The host gives up waiting after a while. The rules must not stay half written then, and no turn may start between.
#[tokio::test]
async fn a_settings_change_ends_even_when_nobody_waits_for_it() {
    let h = start().await;
    h.spawn_child("child-1", false).await;
    let gate = h.fake.hold_update("session-fake");
    let strict = settings_for("test/model", RuntimeMode::ApprovalRequired);
    let changing = tokio::spawn({
        let (session, strict) = (Arc::clone(&h.session), strict.clone());
        async move { session.set_config(strict).await }
    });
    gate.reached().await;
    changing.abort();
    assert!(changing.await.unwrap_err().is_cancelled());
    let early = h.start_turn("hello").await;
    assert!(
        matches!(early, TurnStartResult::Declined { .. }),
        "{early:?}"
    );
    gate.release();
    h.eventually(|h| h.allowed("child-1", "bash") == "ask")
        .await;
    h.eventually(|h| !h.session.inner.lock().s.starting).await;
    h.whole_turn(strict).await;
    assert_eq!(h.allowed("session-fake", "bash"), "ask");
    h.shutdown().await;
}

/// Full access was asked for and is on its way when the person takes it back. The last word counts.
#[tokio::test]
async fn of_several_settings_changes_the_last_one_counts() {
    let strict = settings_for("test/model", RuntimeMode::ApprovalRequired);
    for is_first_dropped in [false, true] {
        let fake = Fake::start().await;
        let start = StartParams {
            settings: strict.clone(),
            ..params()
        };
        let h = start_with(&fake, start).await;
        let gate = h.fake.hold_status(false);
        let change = |settings: &Settings| {
            let (session, settings) = (Arc::clone(&h.session), settings.clone());
            tokio::spawn(async move { session.set_config(settings).await })
        };
        let first = change(&settings());
        gate.reached().await;
        if is_first_dropped {
            first.abort();
        }
        let second = change(&settings_for("test/model", RuntimeMode::Auto));
        h.settle_spawned().await;
        let last = change(&strict);
        h.settle_spawned().await;
        gate.release();
        last.await.unwrap().unwrap();
        second.await.unwrap().unwrap();
        assert_eq!(first.await.is_err(), is_first_dropped);
        for permission in ["bash", "edit"] {
            assert_eq!(h.allowed("session-fake", permission), "ask", "{permission}");
        }
        let mode = h.session.inner.lock().s.config.runtime_mode.clone();
        assert_eq!(mode, RuntimeMode::ApprovalRequired);
        h.shutdown().await;
    }
}

/// Folders beside the work folder that the person gave the thread. Only on Unix are these full paths.
#[cfg(unix)]
mod folders {
    use super::*;
    use goat2_contracts::EngineConfig;
    use goat2_engine_api::{EngineFactory, ProviderTarget, SessionSpec};

    fn with_folders(folders: &[&str], mode: RuntimeMode) -> StartParams {
        StartParams {
            settings: settings_for("test/model", mode),
            additional_workspace_roots: folders.iter().map(Into::into).collect(),
            ..params()
        }
    }

    impl Harness {
        /// What OpenCode does before it touches something in `folder`: the last matching rule wins.
        fn opens(&self, id: &str, folder: &str) -> String {
            let asked = format!("{folder}/*");
            let is_match = |pattern: &str| {
                pattern == "*"
                    || (pattern.strip_suffix("**")).is_some_and(|start| asked.starts_with(start))
            };
            let rules = self.fake.stored_rules(id);
            let last = rules.iter().rfind(|rule| {
                ["external_directory", "*"].contains(&rule["permission"].as_str().unwrap())
                    && is_match(rule["pattern"].as_str().unwrap())
            });
            last.unwrap()["action"].as_str().unwrap().to_owned()
        }
    }

    #[tokio::test]
    async fn they_are_open_in_every_mode_also_for_children_and_nothing_else_is() {
        use ProviderInteractionMode::Default as Build;
        let fake = Fake::start().await;
        let start = with_folders(&["/work/extra"], RuntimeMode::ApprovalRequired);
        let h = start_with(&fake, start).await;
        h.spawn_child("child-1", false).await;
        for mode in [
            RuntimeMode::ApprovalRequired,
            RuntimeMode::FullAccess,
            RuntimeMode::Auto,
        ] {
            h.whole_turn(in_mode(mode.clone(), Build)).await;
            for id in ["session-fake", "child-1"] {
                assert_eq!(h.opens(id, "/work/extra"), "allow", "{id} {mode:?}");
                assert_eq!(h.opens(id, "/work/extra/deep"), "allow", "{id} {mode:?}");
                let other = h.opens(id, "/work/other");
                assert_eq!(other == "allow", mode == RuntimeMode::FullAccess, "{id}");
            }
        }
        // A folder that is open does not open anything else in it.
        assert_eq!(h.allowed("session-fake", "bash"), "ask");
        h.session
            .set_config(in_mode(RuntimeMode::ApprovalRequired, Build))
            .await
            .unwrap();
        assert_eq!(h.opens("session-fake", "/work/extra"), "allow");
        assert_eq!(h.opens("child-1", "/work/extra"), "allow");
        let written = h.fake.count("update");
        h.whole_turn(in_mode(RuntimeMode::ApprovalRequired, Build))
            .await;
        assert_eq!(h.fake.count("update"), written, "nothing piles up");
        h.shutdown().await;
    }

    #[tokio::test]
    async fn a_resumed_session_and_its_children_have_the_folders_of_now() {
        let fake = Fake::start().await;
        let start = with_folders(&["/work/old", "/work/kept"], RuntimeMode::ApprovalRequired);
        let h = start_with(&fake, start).await;
        h.spawn_child("child-1", false).await;
        h.shutdown().await;
        fake.set_children("session-fake", &["child-1"]);
        let resumed = StartParams {
            resume: Some("session-fake".into()),
            ..with_folders(&["/work/kept", "/work/new"], RuntimeMode::ApprovalRequired)
        };
        let h = start_with(&fake, resumed.clone()).await;
        for id in ["session-fake", "child-1"] {
            assert_eq!(h.opens(id, "/work/old"), "ask", "{id}");
            assert_eq!(h.opens(id, "/work/kept"), "allow", "{id}");
            assert_eq!(h.opens(id, "/work/new"), "allow", "{id}");
        }
        h.shutdown().await;
        let written = fake.count("update");
        let h = start_with(&fake, resumed).await;
        assert_eq!(fake.count("update"), written, "the rules were right");
        h.shutdown().await;
    }

    /// From what the host gives the factory to what the server is told.
    #[tokio::test]
    async fn the_folders_of_a_thread_reach_the_server() {
        let fake = Fake::start().await;
        let mut spec = SessionSpec::new(
            ThreadId::new("folders"),
            EngineConfig {
                additional_workspace_roots: Some(vec!["/work/extra".into()]),
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("opencode"),
                model_selection: settings().model_selection,
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: "/tmp".into(),
            },
            McpEndpoint {
                url: String::new(),
                bearer_token: String::new(),
            },
        );
        spec.instance = Some(ProviderTarget {
            instance_id: ProviderInstanceId::new("opencode"),
            launch: None,
            home: None,
            shared_home: None,
            server_url: Some(fake.url.clone()),
            server_password: None,
        });
        let handle = crate::OpencodeFactory::new().start(spec).await.unwrap();
        let created = &fake.calls_of("create")[0];
        for pattern in ["/work/extra", "/work/extra/**"] {
            let rule =
                json!({"permission": "external_directory", "pattern": pattern, "action": "allow"});
            assert!(
                created["permission"].as_array().unwrap().contains(&rule),
                "{created}"
            );
        }
        handle.session.shutdown().await;
    }
}
