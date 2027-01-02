// discipline-allow: test-bloat-ratio end-to-end host security regressions for goat2-host-control-runtime settings provenance and fail-closed mcpServers readback
//! control.find, control.plan, control.run, control.status and control.undo on a whole host.

use goat2_contracts::{ControlPlanReview, ControlRiskClass};

use super::*;
use crate::mcp::control_extended::handle_host;
use crate::mcp::control_plane::precheck_run;

pub(super) async fn person_run(mode: RuntimeMode) -> (Host, FakeEngine, tempfile::TempDir, Caller) {
    let (host, codex, dir) = make_host(sample_probe(None, vec![])).await;
    let cwd = dir.path().display().to_string();
    let (_, caller) = start_person_run(&host, &codex, "control-plane", mode, &cwd).await;
    (host, codex, dir, caller)
}

pub(super) async fn call(host: &Host, caller: &Caller, path: &str, args: Value) -> SurfaceResult {
    handle_host(host, caller, path, args)
        .await
        .expect("handled")
}

pub(super) fn set(id: &str, key: &str, value: Value) -> Value {
    json!({"id": id, "action": {"type": "update_setting", "key": key, "value": value}})
}

pub(super) fn plan(steps: &[Value]) -> Value {
    json!({"schema": 1, "steps": steps, "maxParallel": 4})
}

pub(super) fn run_args(steps: &[Value], key: &str) -> Value {
    json!({"plan": plan(steps), "clientRequestId": key})
}

/// Calls control.run as the router does: the checks before the key, then the handler.
pub(super) async fn run(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    match precheck_run(host, caller, &args).await {
        Ok(()) => call(host, caller, "control.run", args).await,
        Err(refused) => refused,
    }
}

/// The person's own change, as the Settings page makes it.
pub(super) async fn person_sets(host: &Host, key: &str, value: Value) {
    let patch = Map::from_iter([(key.to_owned(), value)]);
    let id = crate::util::new_id("ui");
    let frame = super::super::settings::build_human_update_frame("ui".into(), id, &patch).unwrap();
    host.command(frame).await.unwrap();
}

#[tokio::test]
async fn find_shows_every_value_and_what_an_action_takes() {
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
    assert_eq!(confirm["value"], json!(false));
    assert_eq!(
        (&confirm["risk"], &confirm["riskWhenOff"]),
        (&json!("R0Routine"), &json!("R2Sensitive"))
    );
    assert_eq!(entry("delete_bot")["risk"], json!("R3Destructive"));
    assert_eq!(entry("delete_bot")["args"], json!("botId"));
    let url = &entry("publicWebhookBaseUrl")["value"];
    assert_eq!(url, &json!("https://hooks.example.com"));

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
    assert!(!review.needs_human);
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
    assert!(!b.diff.before_hidden && b.expands_access && b.available);
    assert_eq!(b.diff.before, Some(json!(false)));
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
    let review: ControlPlanReview = serde_json::from_value(ok_val(undo)).unwrap();
    assert_eq!(review.skipped, []);
    let args =
        json!({"plan": review.plan, "planHash": review.plan_hash, "clientRequestId": "back"});
    let out = ok_val(run(&host, &caller, args).await);
    assert_eq!(out["state"], "applied", "{out}");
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
async fn asking_before_outside_actions_goes_on_alone() {
    let (host, _codex, dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let on = [set("confirm", "finalConfirm", json!(true))];
    let out = ok_val(run(&host, &caller, run_args(&on, "on")).await);
    assert_eq!(out["steps"][0]["state"], "applied");
    assert!(host.settings_store().get().final_confirm);
    let saved = std::fs::read_to_string(dir.path().join("control-runs.json")).unwrap();
    assert!(saved.contains("\"before\":false"), "{saved}");
    let again = ok_val(run(&host, &caller, run_args(&on, "again")).await);
    assert_eq!(again["steps"][0]["state"], "unchanged");
    let status = json!({"runId": out["runId"]});
    let status = ok_val(call(&host, &caller, "control.status", status).await);
    assert_eq!(status["runs"][0]["steps"][0]["holds"], json!(true));

    let undo = call(
        &host,
        &caller,
        "control.undo",
        json!({"runId": out["runId"]}),
    )
    .await;
    let review: ControlPlanReview = serde_json::from_value(ok_val(undo)).unwrap();
    assert_eq!(review.highest_risk, ControlRiskClass::R2Sensitive);
    assert!(review.steps[0].expands_access);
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

/// An unattended full-access run (scheduled/system trigger without verified person provenance) must
/// still ask a person for R1/R2/R3 settings and actions, while a person-backed full-access run runs
/// them directly (except `ALWAYS_ASK`).
#[tokio::test]
async fn unattended_full_access_requires_approval_for_sensitive_settings_and_actions() {
    use super::control_approval::{answered, asks, click, frame, idle_thread};

    let (host, _codex, _dir, person) = person_run(RuntimeMode::FullAccess).await;
    let unattended = unattended_run(&host, &person.thread_id).await;
    assert_eq!(
        host.store()
            .card(&unattended.thread_id)
            .unwrap()
            .engine
            .runtime_mode,
        RuntimeMode::FullAccess
    );
    let before = host.settings_store().get();

    for (idx, patch) in [
        json!({"goatBotAlerts": "off"}),
        json!({"finalConfirm": false}),
        json!({"memoryEpisodicRetention": "30d"}),
    ]
    .into_iter()
    .enumerate()
    {
        let args = json!({"patch": patch, "clientRequestId": format!("unatt-{idx}")});
        let prechecked = super::super::settings::precheck_update(&host, &unattended, &args).await;
        assert_eq!(
            err_parts(prechecked.unwrap_err()).1,
            "setting_not_allowed",
            "precheck must refuse unattended full-access update: {args}"
        );
        let parsed = serde_json::from_value(args.clone()).unwrap();
        let updated = super::super::settings::update(&host, &unattended, parsed).await;
        assert_eq!(
            err_parts(updated).1,
            "setting_not_allowed",
            "update must refuse unattended full-access update: {args}"
        );
    }
    assert_eq!(host.settings_store().get(), before);

    let other = idle_thread(&host, &person.thread_id);
    let steps = [
        set("r1", "goatBotAlerts", json!("off")),
        set("r2", "finalConfirm", json!(false)),
        set("r3", "memoryEpisodicRetention", json!("30d")),
        frame("del", json!({"type": "delete_thread", "threadId": other})),
    ];
    let preview = ok_val(
        call(
            &host,
            &unattended,
            "control.plan",
            json!({"plan": plan(&steps)}),
        )
        .await,
    );
    assert_eq!(preview["needsHuman"], json!(true), "{preview}");

    let (task, id) = asks(&host, &unattended, run_args(&steps, "unatt-run"), 1).await;
    assert_eq!(host.settings_store().get(), before);
    assert!(host.store().card(&other).is_some());
    click(&host, &unattended, &id, RequestOutcome::Decline).await;
    assert!(answered(task).await.is_error());
    assert_eq!(host.settings_store().get(), before);
    assert!(host.store().card(&other).is_some());

    let person_patch = json!({
        "patch": {
            "goatBotAlerts": "off",
            "finalConfirm": false,
            "memoryEpisodicRetention": "30d"
        },
        "clientRequestId": "person-direct"
    });
    assert!(
        super::super::settings::precheck_update(&host, &person, &person_patch)
            .await
            .is_ok(),
        "person-backed full-access must pass precheck"
    );
    let parsed = serde_json::from_value(person_patch).unwrap();
    ok_val(super::super::settings::update(&host, &person, parsed).await);
    let out = ok_val(run(&host, &person, run_args(&steps, "person-run")).await);
    assert_eq!(out["state"], "applied", "{out}");
    assert!(host.store().card(&other).is_none());
    assert!(opened_grant_requests(&host, &person.thread_id).is_empty());

    let always_ask = [set("fence", "vaultFenceEnabled", json!(true))];
    let (task, id) = asks(&host, &person, run_args(&always_ask, "person-fence"), 1).await;
    click(&host, &person, &id, RequestOutcome::Decline).await;
    assert!(answered(task).await.is_error());
    host.shutdown().await;
}

/// Fail-closed MCP server readback: every Stdio argument (including flag-shaped credential values
/// and combined short flags), every HTTP bearer URL path/query/fragment/userinfo, and malformed
/// URLs must never leak raw values via `environment.settings_read`, `control.find`, `control.plan`,
/// or `control.run` (`upsert_mcp_server` answers and receipts).
#[tokio::test]
async fn mcp_servers_readback_never_leaks_unrecognized_flags_or_query_params() {
    use super::control_approval::frame;

    let (host, _codex, dir, caller) = person_run(RuntimeMode::FullAccess).await;
    host.settings_store()
        .update(|s| {
            s.mcp_servers.insert(
                "custom-stdio".into(),
                goat2_contracts::McpServerConfig::Stdio {
                    enabled: true,
                    command: "custom-mcp".into(),
                    args: vec![
                        "--token".into(),
                        "-secret-starting-with-dash".into(),
                        "--custom".into(),
                        "--secret-token".into(),
                        "-pMYSECRET".into(),
                        "-uuser:pass".into(),
                        "-H".into(),
                        "X-Custom: raw-secret".into(),
                        "--custom=inline-secret".into(),
                        "bare-secret".into(),
                    ],
                    env: std::collections::BTreeMap::new(),
                },
            );
            s.mcp_servers.insert(
                "slack-http".into(),
                goat2_contracts::McpServerConfig::Http {
                    enabled: true,
                    url: "https://hooks.slack.com/services/T99999999/B00/SECRET_TOKEN".into(),
                    headers: std::collections::BTreeMap::new(),
                },
            );
            s.mcp_servers.insert(
                "bot-http".into(),
                goat2_contracts::McpServerConfig::Http {
                    enabled: true,
                    url: "https://mcp.example.com/bot123:SECRET/mcp".into(),
                    headers: std::collections::BTreeMap::new(),
                },
            );
            s.mcp_servers.insert(
                "custom-http".into(),
                goat2_contracts::McpServerConfig::Http {
                    enabled: true,
                    url: "https://mcp.example/v1?x=raw-query-secret&pat=raw-pat-secret#frag-secret"
                        .into(),
                    headers: std::collections::BTreeMap::new(),
                },
            );
            s.mcp_servers.insert(
                "malformed-http".into(),
                goat2_contracts::McpServerConfig::Http {
                    enabled: true,
                    url: "https://bad.example:notaport/MALFORMED_SECRET".into(),
                    headers: std::collections::BTreeMap::new(),
                },
            );
        })
        .unwrap();

    let read_args = serde_json::from_value(json!({"keys": ["mcpServers"]})).unwrap();
    let read_out = ok_val(super::super::settings::read(&host, &caller, read_args).await);
    let find_out = ok_val(
        call(
            &host,
            &caller,
            "control.find",
            json!({"ids": ["mcpServers"]}),
        )
        .await,
    );
    let plan_out = ok_val(
        call(
            &host,
            &caller,
            "control.plan",
            json!({"plan": plan(&[set("clear", "mcpServers", json!({}))])}),
        )
        .await,
    );
    let upsert_step = frame(
        "upsert",
        json!({
            "type": "upsert_mcp_server",
            "name": "upsert-slack",
            "server": {
                "transport": "http",
                "url": "https://hooks.slack.com/services/T99999999/B00/SECRET_TOKEN"
            }
        }),
    );
    let upsert_plan_out = ok_val(
        call(
            &host,
            &caller,
            "control.plan",
            json!({"plan": plan(std::slice::from_ref(&upsert_step))}),
        )
        .await,
    );
    let upsert_run_out =
        ok_val(run(&host, &caller, run_args(&[upsert_step], "upsert-slack")).await);
    let saved_receipts = std::fs::read_to_string(dir.path().join("control-runs.json")).unwrap();

    let secrets = [
        "--token",
        "-secret-starting-with-dash",
        "--custom",
        "--secret-token",
        "-pMYSECRET",
        "MYSECRET",
        "-uuser:pass",
        "user:pass",
        "raw-secret",
        "inline-secret",
        "bare-secret",
        "services",
        "T99999999",
        "B00",
        "SECRET_TOKEN",
        "bot123",
        "SECRET",
        "SECRET/mcp",
        "/v1",
        "raw-query-secret",
        "raw-pat-secret",
        "frag-secret",
        "notaport",
        "MALFORMED_SECRET",
        "bad.example",
    ];
    for (label, payload) in [
        ("environment.settings_read", &read_out),
        ("control.find", &find_out),
        ("control.plan", &plan_out),
    ] {
        let text = payload.to_string();
        for secret in secrets {
            assert!(
                !text.contains(secret),
                "raw secret '{secret}' leaked via {label}: {text}"
            );
        }
        assert!(
            text.contains("custom-mcp")
                && text.contains("https://hooks.slack.com/[hidden:")
                && text.contains("https://mcp.example.com/[hidden:")
                && text.contains("https://mcp.example/[hidden:")
                && text.contains("[hidden:"),
            "expected safe origin and [hidden:] markers in {label}: {text}"
        );
    }
    for (label, text) in [
        (
            "upsert_mcp_server control.plan",
            upsert_plan_out.to_string(),
        ),
        ("upsert_mcp_server control.run", upsert_run_out.to_string()),
        ("upsert_mcp_server receipt", saved_receipts),
    ] {
        for secret in ["services", "T99999999", "B00", "SECRET_TOKEN"] {
            assert!(
                !text.contains(secret),
                "raw bearer path segment '{secret}' leaked via {label}: {text}"
            );
        }
        assert!(
            text.contains("https://hooks.slack.com/[hidden:"),
            "expected masked origin in {label}: {text}"
        );
    }
    host.shutdown().await;
}

/// MCP `SecretReference` (`op://...`) entries in `env` and `headers` must never leak into
/// `control.plan` previews, `control.run` answers or persisted `control-runs.json` receipts, or
/// `environment.settings_read` / `control.find` readbacks, while structural metadata (`kind`,
/// `provider`, `source`, `referenceProvider`) stays intact.
#[tokio::test]
async fn mcp_secret_references_never_leak_in_plans_receipts_or_readback() {
    use super::control_approval::frame;

    let (host, _codex, dir, caller) = person_run(RuntimeMode::FullAccess).await;

    let stdio_server = json!({
        "transport": "stdio",
        "command": "stripe-mcp",
        "env": {
            "OP_SECRET": {
                "kind": "reference",
                "reference": {
                    "provider": "1password",
                    "reference": "op://Private/Stripe/api_key"
                }
            }
        }
    });
    let http_server = json!({
        "transport": "http",
        "url": "https://mcp.example.com",
        "headers": {
            "X-Auth": {
                "kind": "reference",
                "reference": {
                    "provider": "1password",
                    "reference": "op://Corp/MCP/bearer"
                }
            }
        }
    });

    let update_step = set(
        "mcp-set",
        "mcpServers",
        json!({"stripe": stdio_server.clone(), "corp": http_server.clone()}),
    );
    let update_plan = ok_val(
        call(
            &host,
            &caller,
            "control.plan",
            json!({"plan": plan(std::slice::from_ref(&update_step))}),
        )
        .await,
    );
    let update_run = ok_val(run(&host, &caller, run_args(&[update_step], "mcp-ref-set")).await);
    assert_eq!(update_run["state"], "applied", "{update_run}");

    let upsert_stdio = frame(
        "upsert-stdio",
        json!({"type": "upsert_mcp_server", "name": "stripe-upsert", "server": stdio_server}),
    );
    let upsert_http = frame(
        "upsert-http",
        json!({"type": "upsert_mcp_server", "name": "corp-upsert", "server": http_server}),
    );
    let upsert_plan_stdio = ok_val(
        call(
            &host,
            &caller,
            "control.plan",
            json!({"plan": plan(std::slice::from_ref(&upsert_stdio))}),
        )
        .await,
    );
    let upsert_plan_http = ok_val(
        call(
            &host,
            &caller,
            "control.plan",
            json!({"plan": plan(std::slice::from_ref(&upsert_http))}),
        )
        .await,
    );
    let upsert_run_stdio =
        ok_val(run(&host, &caller, run_args(&[upsert_stdio], "mcp-ref-stdio")).await);
    assert_eq!(upsert_run_stdio["state"], "applied", "{upsert_run_stdio}");
    let upsert_run_http =
        ok_val(run(&host, &caller, run_args(&[upsert_http], "mcp-ref-http")).await);
    assert_eq!(upsert_run_http["state"], "applied", "{upsert_run_http}");

    // Seed a corrupted referenceProvider directly in HostSettings to verify fail-closed readback.
    host.settings_store()
        .update(|s| {
            s.mcp_servers.insert(
                "corrupt-slot".into(),
                goat2_contracts::McpServerConfig::Http {
                    enabled: true,
                    url: "https://mcp.example.com".into(),
                    headers: std::collections::BTreeMap::from([(
                        "X-Auth".into(),
                        goat2_contracts::McpSecretSlot {
                            has_value: true,
                            source: goat2_contracts::McpSecretSource::Reference,
                            reference_provider: Some("op://Corp/Corrupt/bearer".into()),
                        },
                    )]),
                },
            );
        })
        .unwrap();

    let read_args = serde_json::from_value(json!({"keys": ["mcpServers"]})).unwrap();
    let read_out = ok_val(super::super::settings::read(&host, &caller, read_args).await);
    let find_out = ok_val(
        call(
            &host,
            &caller,
            "control.find",
            json!({"ids": ["mcpServers"]}),
        )
        .await,
    );
    let saved_receipts = std::fs::read_to_string(dir.path().join("control-runs.json")).unwrap();

    let leaked = [
        "op://Private/Stripe/api_key",
        "Private/Stripe",
        "op://Corp/MCP/bearer",
        "Corp/MCP",
        "op://Corp/Corrupt/bearer",
        "Corp/Corrupt",
    ];
    for (label, text) in [
        ("update_setting control.plan", update_plan.to_string()),
        ("update_setting control.run", update_run.to_string()),
        (
            "upsert_mcp_server stdio control.plan",
            upsert_plan_stdio.to_string(),
        ),
        (
            "upsert_mcp_server http control.plan",
            upsert_plan_http.to_string(),
        ),
        (
            "upsert_mcp_server stdio control.run",
            upsert_run_stdio.to_string(),
        ),
        (
            "upsert_mcp_server http control.run",
            upsert_run_http.to_string(),
        ),
        ("control-runs.json receipts", saved_receipts),
        ("environment.settings_read", read_out.to_string()),
        ("control.find", find_out.to_string()),
    ] {
        for secret in leaked {
            assert!(
                !text.contains(secret),
                "secret reference '{secret}' leaked via {label}: {text}"
            );
        }
    }

    for (label, plan_payload) in [
        ("update_setting control.plan", &update_plan),
        ("upsert_mcp_server stdio control.plan", &upsert_plan_stdio),
        ("upsert_mcp_server http control.plan", &upsert_plan_http),
    ] {
        let text = plan_payload.to_string();
        assert!(
            text.contains("[hidden:")
                && text.contains("\"kind\":\"reference\"")
                && text.contains("\"provider\":\"1password\""),
            "expected masked reference and preserved metadata in {label}: {text}"
        );
    }

    for (label, payload) in [
        ("environment.settings_read", &read_out),
        ("control.find", &find_out),
    ] {
        let text = payload.to_string();
        assert!(
            text.contains("\"source\":\"reference\"")
                && text.contains("\"referenceProvider\":\"1password\"")
                && text.contains("[hidden:"),
            "expected clean persisted McpSecretSlot metadata and masked corrupt slot in {label}: {text}"
        );
    }

    // In-flight Unknown (held on command_lock) and Failed control.run receipts must never persist raw secrets.
    let held = host.command_lock().lock("test").await;
    let unknown_step = set(
        "mcp-unknown",
        "mcpServers",
        json!({"inflight": {
            "transport": "http",
            "url": "https://inflight.example/token/INFLIGHT_SECRET_42",
            "headers": {"Authorization": {"kind": "value", "value": "Bearer INFLIGHT_BEARER_99"}}
        }}),
    );
    let pending = tokio::spawn({
        let (host, caller) = (host.clone(), caller.clone());
        async move { run(&host, &caller, run_args(&[unknown_step], "unknown-mcp")).await }
    });
    let receipts_file = dir.path().join("control-runs.json");
    let wait_unknown = async {
        while !std::fs::read_to_string(&receipts_file)
            .is_ok_and(|text| text.contains("\"state\":\"unknown\""))
        {
            // discipline-allow: test-fixed-sleep bounded poll (20 s below) until the in-flight unknown receipt is persisted
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), wait_unknown)
        .await
        .unwrap();
    let saved_unknown = std::fs::read_to_string(&receipts_file).unwrap();
    assert!(
        saved_unknown.contains("\"state\":\"unknown\"")
            && !saved_unknown.contains("INFLIGHT_SECRET_42")
            && !saved_unknown.contains("INFLIGHT_BEARER_99"),
        "{saved_unknown}"
    );
    drop(held);
    ok_val(
        tokio::time::timeout(Duration::from_secs(20), pending)
            .await
            .unwrap()
            .unwrap(),
    );

    let seed = frame(
        "seed",
        json!({"type": "create_secret", "name": "dup-check", "scope": "global", "value": "seed-secret-1"}),
    );
    ok_val(run(&host, &caller, run_args(&[seed], "seed-secret")).await);
    let dup = frame(
        "dup",
        json!({"type": "create_secret", "name": "dup-check", "scope": "global", "value": "FAILED_SECRET_42"}),
    );
    assert_eq!(
        err_parts(run(&host, &caller, run_args(&[dup], "dup-fail")).await).1,
        "already_exists"
    );
    let saved_failed = std::fs::read_to_string(&receipts_file).unwrap();
    assert!(
        saved_failed.contains("\"state\":\"failed\"") && !saved_failed.contains("FAILED_SECRET_42"),
        "{saved_failed}"
    );
    host.shutdown().await;
}
