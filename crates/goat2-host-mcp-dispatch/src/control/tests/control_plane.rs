//! control.find, control.plan, control.run, control.status and control.undo on a whole host.

use goat2_contracts::{ControlPlanReview, ControlRiskClass};

use super::*;
use crate::api::HandoffApproval;
use crate::mcp::control_extended::handle_host;
use crate::mcp::control_plane::precheck_run;

async fn person_run(mode: RuntimeMode) -> (Host, FakeEngine, tempfile::TempDir, Caller) {
    let (host, codex, dir) = make_host(sample_probe(None, vec![])).await;
    let cwd = dir.path().display().to_string();
    let (_, caller) = start_person_run(&host, &codex, "control-plane", mode, &cwd).await;
    (host, codex, dir, caller)
}

async fn call(host: &Host, caller: &Caller, path: &str, args: Value) -> SurfaceResult {
    handle_host(host, caller, path, args)
        .await
        .expect("handled")
}

fn set(id: &str, key: &str, value: Value) -> Value {
    json!({"id": id, "action": {"type": "update_setting", "key": key, "value": value}})
}

fn plan(steps: &[Value]) -> Value {
    json!({"schema": 1, "steps": steps, "maxParallel": 4})
}

fn run_args(steps: &[Value], key: &str) -> Value {
    json!({"plan": plan(steps), "clientRequestId": key})
}

/// Calls control.run as the router does: the checks before the key, then the handler.
async fn run(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    match precheck_run(host, caller, &args).await {
        Ok(()) => call(host, caller, "control.run", args).await,
        Err(refused) => refused,
    }
}

fn review_of(result: SurfaceResult) -> ControlPlanReview {
    let SurfaceResult::NeedsHuman { handoff, next, .. } = result else {
        panic!("expected needs_human, got {result:?}");
    };
    assert_eq!(handoff.kind, "control_plan");
    assert!(handoff.has_no_request() && next.is_none());
    assert!(
        handoff.title.starts_with("Nothing ran."),
        "{}",
        handoff.title
    );
    match handoff.approval.map(|approval| *approval) {
        Some(HandoffApproval::ControlPlan { control_plan }) => control_plan,
        other => panic!("expected a plan, got {other:?}"),
    }
}

/// The person's own change, as the Settings page makes it.
async fn person_sets(host: &Host, key: &str, value: Value) {
    let patch = Map::from_iter([(key.to_owned(), value)]);
    let id = crate::util::new_id("ui");
    let frame = super::super::settings::build_human_update_frame("ui".into(), id, &patch).unwrap();
    host.command(frame).await.unwrap();
}

#[tokio::test]
async fn find_shows_what_agents_may_see_and_hides_the_rest() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    person_sets(
        &host,
        "publicWebhookBaseUrl",
        json!("https://hooks.example.com"),
    )
    .await;
    let ids = json!({"ids": ["promptSuggestions", "finalConfirm", "publicWebhookBaseUrl", "delete_bot", "nope"]});
    let found = ok_val(call(&host, &caller, "control.find", ids).await);
    assert_eq!(found["total"], 4, "{found}");
    assert_eq!(found["unknownIds"], json!(["nope"]));
    let entry = |id: &str| {
        let controls = found["controls"].as_array().unwrap();
        controls.iter().find(|c| c["id"] == id).unwrap().clone()
    };
    assert_eq!(entry("promptSuggestions")["value"], json!(true));
    let confirm = entry("finalConfirm");
    assert_eq!(confirm["valueHidden"], json!(true));
    assert!(confirm.get("value").is_none());
    assert_eq!(
        (&confirm["risk"], &confirm["riskWhenOff"]),
        (&json!("R0Routine"), &json!("R2Sensitive"))
    );
    assert_eq!(entry("delete_bot")["risk"], json!("R3Destructive"));
    assert!(!found.to_string().contains("hooks.example.com"));

    let search = json!({"query": "computer use", "scope": "setting", "limit": 1});
    let found = ok_val(call(&host, &caller, "control.find", search).await);
    assert_eq!(found["returned"], 1);
    assert!(found["total"].as_u64().unwrap() > 1, "{found}");
    host.shutdown().await;
}

#[tokio::test]
async fn plan_shows_the_difference_and_changes_nothing() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let before = host.settings_store().get();
    let steps = [
        set("a", "promptSuggestions", json!(false)),
        set("b", "finalConfirm", json!(false)),
        set("c", "storageCleanup", json!({"worktreeAfterDays": 7})),
    ];
    let out = ok_val(
        call(
            &host,
            &caller,
            "control.plan",
            json!({"plan": plan(&steps)}),
        )
        .await,
    );
    let review: ControlPlanReview = serde_json::from_value(out).unwrap();
    assert!(review.needs_human);
    assert_eq!(review.highest_risk, ControlRiskClass::R2Sensitive);
    assert_eq!(review.batches, [vec!["a"], vec!["b"], vec!["c"]]);
    assert_eq!(review.plan_hash, review.plan.plan_hash_hex());
    let [a, b, c] = &review.steps[..] else {
        panic!("{review:?}");
    };
    assert_eq!(
        (&a.diff.before, a.diff.changes),
        (&Some(json!(true)), Some(true))
    );
    assert!(b.diff.before_hidden && b.expands_access && b.available);
    assert_eq!((&b.diff.before, b.diff.changes), (&None, None));
    assert_eq!(c.diff.before, Some(json!({"worktreeAfterDays": 7})));
    assert_eq!(c.diff.changes, Some(false));
    assert_eq!(host.settings_store().get(), before);
    host.shutdown().await;
}

#[tokio::test]
async fn a_routine_plan_runs_is_recorded_and_can_be_taken_back() {
    let (host, codex, dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let titles = host.settings_store().get().thread_title_instructions;
    let steps = [
        set(
            "titles",
            "threadTitleInstructions",
            json!("Keep titles short."),
        ),
        set("same", "promptSuggestions", json!(true)),
        set(
            "cleanup",
            "storageCleanup",
            json!({"worktreeAfterDays": 30}),
        ),
    ];
    let out = ok_val(run(&host, &caller, run_args(&steps, "r1")).await);
    assert_eq!(out["state"], "applied", "{out}");
    let states: Vec<&str> = (out["steps"].as_array().unwrap().iter())
        .map(|step| step["state"].as_str().unwrap())
        .collect();
    assert_eq!(states, ["applied", "unchanged", "applied"]);
    let now = host.settings_store().get();
    assert_eq!(now.thread_title_instructions, "Keep titles short.");
    assert_eq!(now.storage_cleanup.worktree_after_days, Some(30));

    let run_id = out["runId"].as_str().unwrap().to_owned();
    let status = ok_val(call(&host, &caller, "control.status", json!({"runId": run_id})).await);
    assert_eq!(
        status["runs"][0]["steps"][0]["holds"],
        json!(true),
        "{status}"
    );
    assert_eq!(status["machines"][0]["local"], json!(true));
    assert_eq!(
        status["machines"][0]["steps"],
        json!({"applied": 2, "unchanged": 1})
    );

    // Someone changes one of them again: the undo leaves that one alone.
    person_sets(&host, "threadTitleInstructions", json!("Mine now.")).await;
    let undo = ok_val(call(&host, &caller, "control.undo", json!({"runId": run_id})).await);
    let review: ControlPlanReview = serde_json::from_value(undo.clone()).unwrap();
    assert!(!review.needs_human);
    assert_eq!(undo["next"]["path"], "control.run");
    let left_out: Vec<(&str, &str)> = (review.skipped.iter())
        .map(|step| (step.id.as_str(), step.reason.as_str()))
        .collect();
    assert_eq!(
        left_out,
        [("same", "not_applied"), ("titles", "changed_since")]
    );
    assert_eq!(
        host.settings_store()
            .get()
            .storage_cleanup
            .worktree_after_days,
        Some(30)
    );
    let back = json!({"plan": undo["plan"], "planHash": undo["planHash"], "clientRequestId": "r2"});
    let out = ok_val(run(&host, &caller, back).await);
    assert_eq!(out["state"], "applied", "{out}");
    let now = host.settings_store().get();
    assert_eq!(now.storage_cleanup.worktree_after_days, Some(7));
    assert_eq!(now.thread_title_instructions, "Mine now.");
    assert_ne!(now.thread_title_instructions, titles);

    // A receipt belongs to the thread that made it.
    let cwd = dir.path().display().to_string();
    let (_, other) = start_person_run(&host, &codex, "other", RuntimeMode::FullAccess, &cwd).await;
    let runs = ok_val(call(&host, &other, "control.status", json!({})).await);
    assert_eq!(runs["runs"], json!([]));
    let (code, ..) = err_parts(call(&host, &other, "control.undo", json!({"runId": run_id})).await);
    assert_eq!(code, ErrorCode::NotFound);
    host.shutdown().await;
}

/// Every setting an agent may write goes there and back again.
#[tokio::test]
async fn every_routine_setting_can_be_taken_back() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let custom = json!({"mode": "custom", "rules": {"worktreeAfterDays": 9}});
    let changes = [
        ("computerUseEnabled", json!(false)),
        ("newWorktreesStartFromOrigin", json!(false)),
        (
            "textGenerationModelSelection",
            json!({"instanceId": "codex", "model": "gpt-6-luna"}),
        ),
        ("sourceControlWritingStyle", json!("conventional_commits")),
        ("sourceControlCustomInstructions", json!("Short.")),
        ("disabledGlobalSkills", json!(["goat:a"])),
        ("agentToolListing", json!("full")),
        ("mcpEagerServers", json!(["docs"])),
        ("worktreeCleanup", custom),
        ("snoozePresets", json!([{"kind": "after", "minutes": 5}])),
        ("automaticGitFetchInterval", json!(60000)),
    ];
    let before = host.settings_store().get();
    let steps: Vec<Value> = (changes.iter())
        .map(|(key, value)| set(key, key, value.clone()))
        .collect();
    let out = ok_val(run(&host, &caller, run_args(&steps, "all")).await);
    assert_eq!(out["state"], "applied", "{out}");
    assert_ne!(host.settings_store().get(), before);
    let again = ok_val(run(&host, &caller, run_args(&steps, "again")).await);
    let states = again["steps"].as_array().unwrap().iter();
    for step in states.filter(|step| step["control"] == "worktreeCleanup") {
        assert_eq!(step["state"], "unchanged", "{again}");
    }
    let undo = call(
        &host,
        &caller,
        "control.undo",
        json!({"runId": out["runId"]}),
    )
    .await;
    // Computer use back on widens access, so a person decides about the whole reverse.
    let review = review_of(undo);
    assert_eq!(review.skipped, []);
    assert_eq!(review.steps.len(), steps.len());
    let widening: Vec<&str> = (review.steps.iter())
        .filter(|step| step.expands_access)
        .map(|step| step.id.as_str())
        .collect();
    assert_eq!(widening, ["computerUseEnabled"]);
    let routine: Vec<Value> = (review.plan.steps().iter())
        .filter(|step| step.id != "computerUseEnabled")
        .map(|step| json!(step))
        .collect();
    let out = ok_val(run(&host, &caller, run_args(&routine, "back")).await);
    assert_eq!(out["state"], "applied", "{out}");
    person_sets(&host, "computerUseEnabled", json!(true)).await;
    assert_eq!(host.settings_store().get(), before);
    host.shutdown().await;
}

/// The wire leaves two cleanup limits out while they have their defaults, and null turns them off. A plan must see 24 and
/// 50 there, or an undo would switch the cleanup off.
#[tokio::test]
async fn cleanup_limits_left_out_at_their_defaults_are_read_and_restored() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let before = host.settings_store().get().storage_cleanup;
    let limits = || {
        let now = host.settings_store().get().storage_cleanup;
        (
            now.worktree_build_output_hours,
            now.worktree_build_output_budget_gib,
        )
    };
    assert_eq!(limits(), (Some(24), Some(50)));
    for (key, hours, budget) in [("set", Some(48), Some(7)), ("off", None, None)] {
        let patch =
            json!({"worktreeBuildOutputHours": hours, "worktreeBuildOutputBudgetGib": budget});
        let steps = [set("limits", "storageCleanup", patch)];
        let preview = call(
            &host,
            &caller,
            "control.plan",
            json!({"plan": plan(&steps)}),
        )
        .await;
        let preview: ControlPlanReview = serde_json::from_value(ok_val(preview)).unwrap();
        let defaults = json!({"worktreeBuildOutputHours": 24, "worktreeBuildOutputBudgetGib": 50});
        assert_eq!(preview.steps[0].diff.before, Some(defaults.clone()));
        assert_eq!(preview.steps[0].diff.changes, Some(true));
        let out = ok_val(run(&host, &caller, run_args(&steps, key)).await);
        assert_eq!(out["steps"][0]["state"], "applied", "{out}");
        assert_eq!(limits(), (hours, budget));
        let undo = ok_val(
            call(
                &host,
                &caller,
                "control.undo",
                json!({"runId": out["runId"]}),
            )
            .await,
        );
        assert_eq!(undo["plan"]["steps"][0]["action"]["value"], defaults);
        let back = json!({"plan": undo["plan"], "clientRequestId": format!("{key}-back")});
        ok_val(run(&host, &caller, back).await);
        assert_eq!(host.settings_store().get().storage_cleanup, before);
    }
    host.shutdown().await;
}

/// Every field a cleanup patch can name is there when the setting is read.
#[test]
fn every_cleanup_field_a_patch_names_can_be_read() {
    use goat2_contracts::codegen::schema_value;
    use goat2_contracts::{StorageCleanupSettings, StorageCleanupSettingsPatch};
    use goat2_contracts::{WorktreeCleanupRules, WorktreeCleanupRulesPatch};

    let settings = StorageCleanupSettings::default();
    let rules = json!(WorktreeCleanupRules::from(&settings));
    for (patch, now) in [
        (
            schema_value::<StorageCleanupSettingsPatch>(),
            settings.shown(),
        ),
        (schema_value::<WorktreeCleanupRulesPatch>(), rules),
    ] {
        let fields = patch["properties"].as_object().unwrap();
        assert!(!fields.is_empty());
        for field in fields.keys() {
            assert!(now.get(field).is_some(), "{field}");
        }
    }
}

/// The router tells " key" from "key", so their runs are two runs.
#[tokio::test]
async fn a_run_belongs_to_the_exact_request_id() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let on = [set("a", "promptSuggestions", json!(true))];
    let off = [set("a", "promptSuggestions", json!(false))];
    let first = ok_val(run(&host, &caller, run_args(&off, "key")).await);
    let second = ok_val(run(&host, &caller, run_args(&on, " key")).await);
    assert_ne!(first["runId"], second["runId"]);
    assert_eq!(second["state"], "applied");
    assert!(host.settings_store().get().prompt_suggestions);
    host.shutdown().await;
}

#[tokio::test]
async fn a_plan_with_one_step_for_a_person_runs_nothing_and_opens_no_card() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let before = host.settings_store().get();
    let account = json!({"type": "set_default_account", "driver": "codex", "instanceId": "codex"});
    let delete = json!({"type": "invoke_control_frame", "frame": {"type": "delete_thread", "threadId": "t"}});
    for (step, risk) in [
        (
            set("b", "goatBotAlerts", json!("off")),
            ControlRiskClass::R1Person,
        ),
        (
            json!({"id": "b", "action": account}),
            ControlRiskClass::R1Person,
        ),
        (
            set("b", "vaultFenceEnabled", json!(false)),
            ControlRiskClass::R2Sensitive,
        ),
        (
            set("b", "computerUseEnabled", json!(true)),
            ControlRiskClass::R2Sensitive,
        ),
        (
            json!({"id": "b", "action": delete}),
            ControlRiskClass::R3Destructive,
        ),
    ] {
        let steps = [set("a", "promptSuggestions", json!(false)), step];
        let review = review_of(run(&host, &caller, run_args(&steps, "mixed")).await);
        assert_eq!(review.highest_risk, risk);
        assert_eq!(review.steps.len(), 2);
        assert_eq!(review.plan_hash.len(), 64);
        // The handler alone answers the same.
        review_of(call(&host, &caller, "control.run", run_args(&steps, "mixed")).await);
    }
    assert_eq!(host.settings_store().get(), before);
    assert!(opened_grant_requests(&host, &caller.thread_id).is_empty());
    let runs = ok_val(call(&host, &caller, "control.status", json!({})).await);
    assert_eq!(runs["runs"], json!([]));
    host.shutdown().await;
}

#[tokio::test]
async fn asking_before_outside_actions_goes_on_alone_and_off_only_with_a_person() {
    let (host, _codex, dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let on = [set("confirm", "finalConfirm", json!(true))];
    let out = ok_val(run(&host, &caller, run_args(&on, "on")).await);
    assert_eq!(out["steps"][0]["state"], "applied");
    assert!(host.settings_store().get().final_confirm);
    // What it was before is not kept anywhere an agent could read it.
    let saved = std::fs::read_to_string(dir.path().join("control-runs.json")).unwrap();
    assert!(
        !saved.contains("before") && !saved.contains("result"),
        "{saved}"
    );
    let again = ok_val(run(&host, &caller, run_args(&on, "again")).await);
    assert_eq!(
        again["steps"][0]["state"], "applied",
        "it does not say it was on"
    );
    let status = ok_val(call(&host, &caller, "control.status", json!({})).await);
    assert!(status["runs"][0]["steps"][0].get("holds").is_none());

    let undo = call(
        &host,
        &caller,
        "control.undo",
        json!({"runId": out["runId"]}),
    )
    .await;
    let review = review_of(undo);
    assert_eq!(review.highest_risk, ControlRiskClass::R2Sensitive);
    assert!(review.steps[0].expands_access && review.steps[0].diff.before_hidden);
    let args = json!({"plan": review.plan, "clientRequestId": "off"});
    review_of(run(&host, &caller, args).await);
    assert!(host.settings_store().get().final_confirm);
    host.shutdown().await;
}

#[tokio::test]
async fn outside_full_access_a_routine_plan_waits_for_the_usual_card() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::ApprovalRequired).await;
    let args = run_args(&[set("a", "promptSuggestions", json!(false))], "card");
    let id = needs_human_id(run(&host, &caller, args.clone()).await, "control.run");
    assert!(host.settings_store().get().prompt_suggestions);
    // The handler never keeps a needs_human for the key it runs under.
    let (code, reason, _) = err_parts(call(&host, &caller, "control.run", args.clone()).await);
    assert_eq!(
        (code, reason.as_str()),
        (ErrorCode::Conflict, "approval_ended")
    );
    resolve_request(&host, &caller.thread_id, &id, RequestOutcome::Accept).await;
    let out = ok_val(run(&host, &caller, args).await);
    assert_eq!(out["state"], "applied");
    assert!(!host.settings_store().get().prompt_suggestions);
    host.shutdown().await;
}

#[tokio::test]
async fn a_run_nobody_started_is_held_to_the_same_rules() {
    let (host, _codex, _dir, person) = person_run(RuntimeMode::FullAccess).await;
    let caller = unattended_run(&host, &person.thread_id).await;
    let steps = [set("a", "finalConfirm", json!(false))];
    let review = review_of(run(&host, &caller, run_args(&steps, "x")).await);
    assert_eq!(review.highest_risk, ControlRiskClass::R2Sensitive);
    host.shutdown().await;
}

#[tokio::test]
async fn values_agents_are_refused_elsewhere_are_refused_here() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let before = host.settings_store().get();
    let many: Vec<String> = (0..257).map(|n| format!("s{n}")).collect();
    for (key, value) in [
        ("mcpEagerServers", json!([" "])),
        ("mcpLazyStartServers", json!(many)),
        (
            "textGenerationModelSelection",
            json!({"instanceId": "1 bad", "model": "m"}),
        ),
        (
            "textGenerationModelSelection",
            json!({"instanceId": "codex", "model": " "}),
        ),
        ("automaticGitFetchInterval", json!(90_000_000)),
    ] {
        let patch = Map::from_iter([(key.to_owned(), value.clone())]);
        assert!(
            super::super::settings::validate_patch(&patch).is_err(),
            "{key}"
        );
        let steps = [set("a", key, value)];
        for path in ["control.plan", "control.run"] {
            let mut args = run_args(&steps, "bad");
            if path == "control.plan" {
                args.as_object_mut().unwrap().remove("clientRequestId");
            }
            assert!(
                call(&host, &caller, path, args).await.is_error(),
                "{path} {key}"
            );
        }
    }
    assert_eq!(host.settings_store().get(), before);
    host.shutdown().await;
}

#[tokio::test]
async fn another_plan_than_the_hashed_one_is_refused() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let mut args = run_args(&[set("a", "promptSuggestions", json!(false))], "hash");
    args["planHash"] = json!("0".repeat(64));
    let (code, ..) = err_parts(run(&host, &caller, args).await);
    assert_eq!(code, ErrorCode::InvalidRequest);
    assert!(host.settings_store().get().prompt_suggestions);
    host.shutdown().await;
}

#[tokio::test]
async fn a_damaged_record_stops_a_run_before_it_changes_anything() {
    let (host, _codex, dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let path = dir.path().join("control-runs.json");
    std::fs::write(&path, b"{ broken").unwrap();
    let args = run_args(&[set("a", "promptSuggestions", json!(false))], "damaged");
    let (_, reason, _) = err_parts(run(&host, &caller, args).await);
    assert_eq!(reason, "receipt_store_unavailable");
    assert!(host.settings_store().get().prompt_suggestions);
    assert_eq!(std::fs::read(&path).unwrap(), b"{ broken");
    host.shutdown().await;
}
