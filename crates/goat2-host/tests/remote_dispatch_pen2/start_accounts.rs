//! Which account new work starts on (docs/design/devlog/2026-12-23-multi-account-mcp-cli-remote.md, decisions 2 to 4):
//! the machine that runs it checks a named account and chooses an omitted one.
// discipline-allow: test-bloat-ratio the case of macOS's question covers four crates on two machines

use super::*;
use goat2_host::api::SurfaceError;

/// Another Codex account of host.
async fn add_account(host: &Host, id: &str) {
    host.command(ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: format!("add-{id}"),
        instance_id: id.into(),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled: true,
        display_name: None,
        config: Default::default(),
        environment: Vec::new(),
        create_only: false,
        machine: None,
    })
    .await
    .unwrap();
}

fn pause(host: &Host, ids: &[&str]) {
    let ids: Vec<String> = ids.iter().map(|id| (*id).to_owned()).collect();
    host.settings_store()
        .update(|s| {
            s.paused_accounts.insert("codex".into(), ids);
        })
        .unwrap();
}

fn switching(host: &Host, on: bool) {
    host.settings_store()
        .update(|s| s.automatic_account_switching = on)
        .unwrap();
}

fn launch(host: Option<&str>, model: serde_json::Value, key: Option<&str>) -> ThreadLaunchArgs {
    let mut args = serde_json::json!({
        "title": "Lane", "scratch": true, "message": "go", "notifyOnCompletion": false,
        "host": host, "clientRequestId": key,
    });
    if !model.is_null() {
        args["modelSelection"] = model;
    }
    serde_json::from_value(args).unwrap()
}

fn task(host: Option<&str>, target: serde_json::Value) -> TaskCreateArgs {
    let mut args = serde_json::json!({"task": "do it", "host": host});
    if host.is_some() {
        args["cwd"] = "/tmp".into();
    }
    if !target.is_null() {
        args["target"] = target;
    }
    serde_json::from_value(args).unwrap()
}

fn account_of(host: &Host, answer: &serde_json::Value) -> String {
    let id = answer["threadId"]
        .as_str()
        .or(answer["started"]["childThreadId"].as_str())
        .or(answer["childThreadId"].as_str())
        .unwrap_or_else(|| panic!("no thread in {answer}"));
    let card = host.store().card(&ThreadId::new(id.to_owned())).unwrap();
    assert_eq!(
        card.engine.provider_instance_id,
        card.engine.model_selection.instance_id
    );
    card.engine.provider_instance_id.to_string()
}

fn refused(res: SurfaceResult) -> SurfaceError {
    surface_error(res)
}

/// A provider error a session of host's account id reported.
fn provider_said(host: &Host, id: &str, text: &str) {
    let now = goat2_engine_api::now_ms();
    let signal =
        goat2_engine_api::AccountSignal::from_error(None, &[text], None, now).expect("a signal");
    let providers = host.provider_registry();
    providers.record_account_signal(host, id, providers.usage_epoch(id), None, &signal);
}

/// What the next check of host's account id finds.
async fn check(machine: &PeerNodeHarness, id: &str, auth: Option<&str>) {
    let found = match auth {
        Some(status) => Ok(serde_json::from_value(serde_json::json!({
            "installed": true, "status": "ready", "checkedAt": "2026-12-23T00:00:00Z",
            "auth": {"status": status, "type": "chatgpt"},
            "models": [{"slug": "gpt-6.1-terra", "name": "Terra", "isCustom": false}],
        }))
        .unwrap()),
        None => Err(goat2_engine_api::EngineError::Unavailable(
            "the check failed".into(),
        )),
    };
    machine.fake.set_probe_for(id, found);
    let providers = machine.host.provider_registry();
    providers.refresh(&machine.host, Some(id)).await.unwrap();
}

/// The receipts of every keyed launch as a crash before the answer leaves them.
fn forget_answers(host: &Host) {
    let mut guard = host.mesh_state().remote_dispatch().state.lock().unwrap();
    for receipt in guard.persisted.launch_receipts.values_mut() {
        if receipt.response.get("pending").is_none() {
            receipt.response = serde_json::json!({ "pending": true });
        }
    }
}

#[tokio::test]
async fn work_on_this_machine_starts_on_an_account_that_can_run_or_the_one_it_names() {
    let a = make_peer("peer-a", &["peer-a"], manual_script()).await;
    add_account(&a.host, "work").await;
    let (_, me) = a.active_thread("me", "Me", RuntimeMode::FullAccess).await;
    let mcp = a.host.mcp();
    let none = serde_json::Value::Null;

    // Open: the default, for a launch and a task.
    let value = unwrap_ok(
        mcp.thread_launch(&me, launch(None, none.clone(), None))
            .await,
    );
    assert_eq!(account_of(&a.host, &value), "codex");

    // A named account is used and nothing about the machine changes.
    let before = serde_json::to_value(a.host.settings_store().get()).unwrap();
    let named = serde_json::json!({"instanceId": "work", "model": "gpt-6.1-terra"});
    let value = unwrap_ok(
        mcp.thread_launch(&me, launch(None, named.clone(), None))
            .await,
    );
    assert_eq!(account_of(&a.host, &value), "work");
    let target = serde_json::json!({"providerInstanceId": "work"});
    let value = unwrap_ok(mcp.task_create(&me, task(None, target)).await);
    assert_eq!(account_of(&a.host, &value), "work");
    let after = serde_json::to_value(a.host.settings_store().get()).unwrap();
    assert_eq!(after, before, "a named start writes no setting");

    // The caller's own account is paused: new work goes to the other one.
    pause(&a.host, &["codex"]);
    let value = unwrap_ok(
        mcp.thread_launch(&me, launch(None, none.clone(), None))
            .await,
    );
    assert_eq!(account_of(&a.host, &value), "work");
    assert_eq!(value["modelSelection"]["instanceId"], "work");
    let by_driver = serde_json::json!({"driver": "codex"});
    let value = unwrap_ok(mcp.thread_launch(&me, launch(None, by_driver, None)).await);
    assert_eq!(account_of(&a.host, &value), "work");
    let value = unwrap_ok(mcp.task_create(&me, task(None, none.clone())).await);
    assert_eq!(account_of(&a.host, &value), "work");

    // A paused account is refused by name, and with none left nothing starts.
    let threads = a.host.store().cards().len();
    let paused = serde_json::json!({"instanceId": "codex", "model": "gpt-6.1-terra"});
    let error = refused(mcp.thread_launch(&me, launch(None, paused, None)).await);
    assert_eq!(error.reason, "account_paused");
    let target = serde_json::json!({"providerInstanceId": "codex"});
    let error = refused(mcp.task_create(&me, task(None, target)).await);
    assert_eq!(error.reason, "account_paused");
    pause(&a.host, &["codex", "work"]);
    let error = refused(
        mcp.thread_launch(&me, launch(None, none.clone(), None))
            .await,
    );
    assert_eq!(error.reason, "no_open_account");
    let error = refused(mcp.task_create(&me, task(None, none)).await);
    assert_eq!(error.reason, "no_open_account");
    assert_eq!(a.host.store().cards().len(), threads, "nothing was made");
    a.host.shutdown().await;
}

#[tokio::test]
async fn work_on_another_machine_starts_on_an_account_that_machine_chooses() {
    let (a, b, _dialer) = two_peers().await;
    add_account(&b.host, "work").await;
    pause(&b.host, &["codex"]);
    let (_, me) = a.active_thread("me", "Me", RuntimeMode::FullAccess).await;
    let mcp = a.host.mcp();
    let none = serde_json::Value::Null;
    let to_b = Some("peer-b");

    let value = unwrap_ok(
        mcp.thread_launch(&me, launch(to_b, none.clone(), None))
            .await,
    );
    assert_eq!(account_of(&b.host, &value), "work");
    assert_eq!(value["modelSelection"]["instanceId"], "work");
    assert!(value.get("accountNote").is_none(), "{value}");
    let by_model = serde_json::json!({"model": "gpt-6.1-terra"});
    let value = unwrap_ok(mcp.thread_launch(&me, launch(to_b, by_model, None)).await);
    assert_eq!(account_of(&b.host, &value), "work");
    let value = unwrap_ok(mcp.task_create(&me, task(to_b, none)).await);
    assert_eq!(account_of(&b.host, &value), "work");

    // Named: that machine's pause counts, this machine's does not.
    let named = serde_json::json!({"instanceId": "codex", "model": "gpt-6.1-terra"});
    let error = refused(mcp.thread_launch(&me, launch(to_b, named, None)).await);
    assert_eq!(error.reason, "account_paused");
    let target = serde_json::json!({"providerInstanceId": "codex"});
    let error = refused(mcp.task_create(&me, task(to_b, target)).await);
    assert_eq!(error.reason, "account_paused");
    a.host.shutdown().await;
    b.host.shutdown().await;
}

#[tokio::test]
async fn a_callers_account_the_other_machine_does_not_have_is_no_obstacle() {
    let (a, b, _dialer) = two_peers().await;
    add_account(&a.host, "only_here").await;
    pause(&a.host, &["codex"]);
    let (_, first) = a.active_thread("me", "Me", RuntimeMode::FullAccess).await;
    let none = serde_json::Value::Null;
    // A thread of the account only this machine has launches onto the other one.
    let value = unwrap_ok(
        (a.host.mcp())
            .thread_launch(&first, launch(None, none.clone(), None))
            .await,
    );
    assert_eq!(account_of(&a.host, &value), "only_here");
    let id = ThreadId::new(value["threadId"].as_str().unwrap().to_owned());
    let me = a.active_caller(&id).await;
    let value = unwrap_ok(
        (a.host.mcp())
            .thread_launch(&me, launch(Some("peer-b"), none, None))
            .await,
    );
    assert_eq!(account_of(&b.host, &value), "codex");
    a.host.shutdown().await;
    b.host.shutdown().await;
}

#[tokio::test]
async fn a_used_up_default_stops_unnamed_work_also_when_its_check_fails_or_is_pending() {
    let (a, b, _dialer) = two_peers().await;
    let (_, me) = a.active_thread("me", "Me", RuntimeMode::FullAccess).await;
    let mcp = a.host.mcp();
    let none = serde_json::Value::Null;
    for (to, machine) in [(None, &a), (Some("peer-b"), &b)] {
        add_account(&machine.host, "work").await;
        check(machine, "work", Some("authenticated")).await;
        check(machine, "codex", Some("authenticated")).await;
        provider_said(&machine.host, "codex", "usageLimitExceeded");
        switching(&machine.host, false);
        let threads = machine.host.store().cards().len();
        for then in ["", "its check fails", "its code mode changes"] {
            // Held to the end of the round: the account's row says nothing about it meanwhile.
            let _held = match then {
                "its check fails" => {
                    check(machine, "codex", None).await;
                    None
                }
                "its code mode changes" => {
                    check(machine, "codex", Some("authenticated")).await;
                    let held = machine.fake.hold_probes();
                    let off = Some(goat2_contracts::ProviderCodeMode::Off);
                    let providers = machine.host.provider_registry();
                    providers
                        .patch_existing_instance(&machine.host, "codex", None, off)
                        .unwrap();
                    Some(held)
                }
                _ => None,
            };
            let by_launch = refused(mcp.thread_launch(&me, launch(to, none.clone(), None)).await);
            let by_task = refused(mcp.task_create(&me, task(to, none.clone())).await);
            for (tool, error) in [("launch", by_launch), ("task", by_task)] {
                let start = format!("{tool} to {to:?}, then {then}");
                assert_eq!(error.reason, "no_open_account", "{start}");
                assert!(error.retryable, "{start}");
                assert!(
                    error.message.contains("opens again at"),
                    "{start}: {error:?}"
                );
                // Another machine's answer names the time in its message only.
                let details = error.details.unwrap_or_default();
                assert_eq!(details["retryAt"].is_string(), to.is_none(), "{start}");
            }
        }
        assert_eq!(machine.host.store().cards().len(), threads);
        switching(&machine.host, true);
        let value = unwrap_ok(mcp.thread_launch(&me, launch(to, none.clone(), None)).await);
        assert_eq!(account_of(&machine.host, &value), "work");
    }
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// The built-in account signed in anew, so nobody knows yet whether it bills per use.
#[tokio::test]
async fn unnamed_work_waits_for_a_default_that_is_being_checked() {
    let (a, b, _dialer) = two_peers().await;
    let (_, me) = a.active_thread("me", "Me", RuntimeMode::FullAccess).await;
    let mcp = a.host.mcp();
    let none = serde_json::Value::Null;
    for (to, machine) in [(None, &a), (Some("peer-b"), &b)] {
        add_account(&machine.host, "work").await;
        check(machine, "work", Some("authenticated")).await;
        check(machine, "codex", Some("authenticated")).await;
        let _held = machine.fake.hold_probes();
        machine
            .host
            .command(ClientFrame::SetProviderInstance {
                req_id: "r".into(),
                client_request_id: "another-home".into(),
                instance_id: "codex".into(),
                driver: "codex".into(),
                acp_agent_id: None,
                enabled: true,
                display_name: None,
                config: serde_json::from_value(serde_json::json!({"homePath": "/tmp/another"}))
                    .unwrap(),
                environment: Vec::new(),
                create_only: false,
                machine: None,
            })
            .await
            .unwrap();
        for (on, paused) in [(false, &[][..]), (true, &["work"])] {
            switching(&machine.host, on);
            pause(&machine.host, paused);
            let by_launch = refused(mcp.thread_launch(&me, launch(to, none.clone(), None)).await);
            let by_task = refused(mcp.task_create(&me, task(to, none.clone())).await);
            for error in [by_launch, by_task] {
                assert_eq!(error.reason, "no_open_account", "{to:?} {on}");
                assert!(error.retryable, "{to:?} {on}: {error:?}");
                assert!(
                    error.message.contains("codex is being checked"),
                    "{error:?}"
                );
            }
        }
        pause(&machine.host, &[]);
        let value = unwrap_ok(mcp.thread_launch(&me, launch(to, none.clone(), None)).await);
        assert_eq!(account_of(&machine.host, &value), "work", "switching is on");
    }
    a.host.shutdown().await;
    b.host.shutdown().await;
}

#[tokio::test]
async fn named_work_is_refused_on_a_closed_or_signed_out_account() {
    let (a, b, _dialer) = two_peers().await;
    let (_, me) = a.active_thread("me", "Me", RuntimeMode::FullAccess).await;
    let mcp = a.host.mcp();
    let named = |id: &str| serde_json::json!({"instanceId": id, "model": "gpt-6.1-terra"});
    let target = |id: &str| serde_json::json!({"providerInstanceId": id});
    for (to, machine) in [(None, &a), (Some("peer-b"), &b)] {
        for id in ["revoked", "out"] {
            add_account(&machine.host, id).await;
        }
        check(machine, "revoked", Some("authenticated")).await;
        provider_said(&machine.host, "revoked", "refresh_token_invalidated");
        check(machine, "out", Some("unauthenticated")).await;
        let threads = machine.host.store().cards().len();
        for (id, reason) in [
            ("revoked", "account_closed"),
            ("out", "provider_unavailable"),
        ] {
            let by_launch = refused(mcp.thread_launch(&me, launch(to, named(id), None)).await);
            assert_eq!(by_launch.reason, reason, "{to:?} launch on {id}");
            let by_task = refused(mcp.task_create(&me, task(to, target(id))).await);
            assert_eq!(by_task.reason, reason, "{to:?} task on {id}");
        }
        assert_eq!(machine.host.store().cards().len(), threads);
        // A thread without a first message runs nothing yet: the person can sign in before it does.
        let mut empty = launch(to, named("out"), None);
        empty.message = None;
        let value = unwrap_ok(mcp.thread_launch(&me, empty).await);
        assert_eq!(account_of(&machine.host, &value), "out");
    }
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// Nobody may be at the screen of that machine, where a check or a run would wait for an answer.
#[tokio::test]
async fn only_a_person_starts_a_program_that_macos_asks_about() {
    use goat2_contracts::ServerProviderState;
    use goat2_engine_api::macos_asks;

    let (a, b, _dialer) = two_peers().await;
    let (_, me) = a.active_thread("me", "Me", RuntimeMode::FullAccess).await;
    let mcp = a.host.mcp();
    let none = serde_json::Value::Null;
    let named = serde_json::json!({"instanceId": "codex", "model": "gpt-6.1-terra"});
    let sign_in = serde_json::json!([
        [{"id": "chatgpt", "name": "ChatGPT", "description": null, "type": "agent"}],
        {"instanceId": "codex", "phase": "waiting", "flowId": "flow-1", "authorizationUrl": null,
            "expiresAt": null, "message": null},
    ]);
    for (to, machine) in [(None, &a), (Some("peer-b"), &b)] {
        let row = || {
            let list = machine.host.provider_registry().current().unwrap();
            let row = list.iter().find(|row| row.instance_id.as_str() == "codex");
            row.unwrap().clone()
        };
        let program = machine.host.options().data_dir.join("codex");
        machine.fake.set_checked_program(&program);
        let sign_in = serde_json::from_value(sign_in.clone()).unwrap();
        machine.fake.set_provider_setup(Some(sign_in), None);
        let asks = macos_asks::test_support::ask_about(&program);

        // No check has seen it yet, as in the first moments of a host.
        let threads = machine.host.store().cards().len();
        for error in [
            refused(mcp.thread_launch(&me, launch(to, none.clone(), None)).await),
            refused(
                mcp.thread_launch(&me, launch(to, named.clone(), None))
                    .await,
            ),
            refused(mcp.task_create(&me, task(to, none.clone())).await),
        ] {
            assert_eq!(error.reason, "provider_unavailable", "{to:?}");
            assert!(error.message.contains("macOS asks"), "{to:?}: {error:?}");
        }
        assert_eq!(machine.host.store().cards().len(), threads);

        let probes = machine.fake.probes();
        check(machine, "codex", Some("authenticated")).await;
        assert!(macos_asks::is_held(&row().probe));
        let status = row().probe.status;
        assert_eq!(
            status,
            ServerProviderState::Warning,
            "a person may start it"
        );
        assert_eq!(machine.fake.probes(), probes);
        assert!(
            row().auth_flow.is_none(),
            "asking for the ways to sign in starts it"
        );
        // Without a first message nothing starts yet.
        let mut empty = launch(to, none.clone(), None);
        empty.message = None;
        unwrap_ok(mcp.thread_launch(&me, empty).await);

        drop(asks);
        check(machine, "codex", Some("authenticated")).await;
        assert!(row().auth_flow.is_some());
        unwrap_ok(mcp.thread_launch(&me, launch(to, none.clone(), None)).await);
    }
    a.host.shutdown().await;
    b.host.shutdown().await;
}

#[tokio::test]
async fn a_retry_after_a_crash_keeps_the_account_its_thread_has() {
    let (a, b, _dialer) = two_peers().await;
    add_account(&a.host, "work").await;
    add_account(&b.host, "work").await;
    let (_, me) = a.active_thread("me", "Me", RuntimeMode::FullAccess).await;
    let mcp = a.host.mcp();
    let named = serde_json::json!({"instanceId": "codex", "model": "gpt-6.1-terra"});
    let starts = [(None, serde_json::Value::Null), (None, named.clone())]
        .into_iter()
        .chain([
            (Some("peer-b"), serde_json::Value::Null),
            (Some("peer-b"), named),
        ]);
    for (n, (to, model)) in starts.enumerate() {
        let runs_on = if to.is_some() { &b.host } else { &a.host };
        pause(runs_on, &[]);
        let key = format!("crash-{n}");
        let args = launch(to, model, Some(&key));
        let first = unwrap_ok(mcp.thread_launch(&me, args.clone()).await);
        assert_eq!(account_of(runs_on, &first), "codex");
        forget_answers(&a.host);
        forget_answers(&b.host);
        pause(runs_on, &["codex"]);
        let threads = runs_on.store().cards().len();
        let again = unwrap_ok(mcp.thread_launch(&me, args).await);
        assert_eq!(again["threadId"], first["threadId"], "start {n}");
        assert_eq!(again["modelSelection"]["instanceId"], "codex", "start {n}");
        assert_eq!(runs_on.store().cards().len(), threads);
    }
    a.host.shutdown().await;
    b.host.shutdown().await;
}
