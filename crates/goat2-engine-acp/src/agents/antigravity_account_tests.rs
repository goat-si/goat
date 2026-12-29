use super::*;
use serde_json::json;

/// An adopted GOAT 1 sign-in makes an earlier "Sign in" of the profile stale: it is forgotten
/// so the next probe checks again; other profiles keep theirs.
#[test]
fn changed_credentials_forget_a_signed_out_observation() {
    let accounts = AntigravityAccounts::default();
    let a = Path::new("/profile-a");
    let b = Path::new("/profile-b");
    accounts.sign_in_required(a);
    accounts.sign_in_required(b);
    assert_eq!(accounts.observed(a), Some(ObservedAccount::SignedOut));
    accounts.credentials_changed(a);
    assert_eq!(accounts.observed(a), None);
    assert_eq!(accounts.observed(b), Some(ObservedAccount::SignedOut));
}

#[test]
fn command_updates_are_isolated_and_empty_updates_notify() {
    let accounts = AntigravityAccounts::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&seen);
    accounts.on_change(Arc::new(move |id| {
        captured.lock().unwrap().push(id.to_owned())
    }));
    let a = Path::new("/profile-a");
    let b = Path::new("/profile-b");
    accounts.set_commands(
        a,
        "a",
        &[json!({"name":"compact","input":{"hint":"notes"}})],
    );
    accounts.set_commands(b, "b", &[json!({"name":"review"})]);
    assert_eq!(accounts.commands(a)[0].name, "compact");
    assert_eq!(
        accounts.commands(a)[0].input.as_ref().unwrap().hint,
        "notes"
    );
    accounts.set_commands(a, "a", &[]);
    assert!(accounts.commands(a).is_empty());
    assert_eq!(accounts.commands(b)[0].name, "review");
    assert_eq!(*seen.lock().unwrap(), ["a", "b", "a"]);
    accounts.set_commands(a, "a", &[json!({"name":"compact"})]);
    accounts.session_started(a, &SessionSetup::default(), false, Some("1.6.0"));
    assert!(accounts.commands(a).is_empty());
    assert_eq!(accounts.commands(b)[0].name, "review");
}

fn model_select(current: &str, choices: &[(&str, &str)]) -> Value {
    json!({"id": "model", "category": "model", "type": "select", "currentValue": current,
           "options": choices.iter().map(|(v, n)| json!({"value": v, "name": n})).collect::<Vec<_>>()})
}

/// v1 AntigravityProvider.models.test.ts: duplicate names are told apart, blank and repeated
/// ids dropped, the default aliased.
#[test]
fn models_follow_v1_naming_and_default() {
    let options = [model_select(
        "b",
        &[
            ("a", "Gemini"),
            ("b", "Gemini"),
            ("", "Blank"),
            ("a", "Again"),
            ("c", ""),
        ],
    )];
    let models = build_models(&options, None, &HashMap::new(), None, true);
    let shown: Vec<(&str, &str)> = models
        .iter()
        .map(|m| (m.slug.as_str(), m.name.as_str()))
        .collect();
    assert_eq!(shown, [("a", "Gemini"), ("b", "Gemini (b)"), ("c", "c")]);
    assert_eq!(models[1].is_default, Some(true));
    assert_eq!(
        models[1].aliases.as_deref(),
        Some(&[ANTIGRAVITY_DEFAULT_MODEL.to_owned()][..])
    );
    // A remembered default the list still offers wins; a live list without one names none.
    let models = build_models(&options, None, &HashMap::new(), Some("c"), false);
    assert_eq!(
        models
            .iter()
            .find(|m| m.is_default == Some(true))
            .unwrap()
            .slug,
        "c"
    );
    assert!(
        build_models(&options, None, &HashMap::new(), None, false)
            .iter()
            .all(|m| m.is_default.is_none())
    );
}

/// Without a model option the session's `models` list the choices (v1 availableModels).
#[test]
fn models_fall_back_to_the_session_model_list() {
    let state = ModelState {
        current_model_id: "y".into(),
        available: vec![
            ("x".into(), "X".into(), None),
            ("y".into(), "Y".into(), None),
        ],
    };
    let models = build_models(&[], Some(&state), &HashMap::new(), None, true);
    assert_eq!(models.len(), 2);
    assert_eq!(models[1].is_default, Some(true));
}

/// v1 onConfigOptionsUpdated only updates a signed-in account; a sign-in request clears what
/// the old account showed (markSignedOut).
#[test]
fn live_lists_need_a_signed_in_account() {
    let accounts = AntigravityAccounts::default();
    let profile = Path::new("/p");
    accounts.config_options_updated(profile, &[model_select("a", &[("a", "A")])]);
    assert_eq!(accounts.observed(profile), None);
    let setup = SessionSetup {
        config_options: vec![model_select("a", &[("a", "A")])],
        ..SessionSetup::default()
    };
    accounts.session_started(profile, &setup, false, Some("1.5.15"));
    accounts.config_options_updated(profile, &[model_select("a", &[("a", "A"), ("b", "B")])]);
    match accounts.observed(profile) {
        Some(ObservedAccount::SignedIn {
            models,
            version,
            can_logout,
            ..
        }) => {
            assert_eq!(models.len(), 2);
            assert_eq!(version.as_deref(), Some("1.5.15"));
            assert!(!can_logout);
        }
        other => panic!("{other:?}"),
    }
    accounts.sign_in_required(profile);
    assert_eq!(accounts.observed(profile), Some(ObservedAccount::SignedOut));
    assert_eq!(accounts.observed(Path::new("/other")), None);
}

/// A sign-in's recheck forgets the account and holds the catalog check, so a probe meanwhile
/// does not claim a second one; it is claimable again only after it ends (and fails).
#[test]
fn a_recheck_claims_the_catalog_check() {
    let accounts = AntigravityAccounts::default();
    let profile = Path::new("/p");
    accounts.sign_in_required(profile);
    let first = accounts.begin_catalog(profile).expect("idle check is due");
    assert_eq!(accounts.end_catalog(profile, first, Ok(())), None);
    let claim = accounts.recheck(profile).expect("kept");
    assert_eq!(accounts.observed(profile), None);
    assert_eq!(accounts.catalog(profile), CatalogCheck::Running);
    assert_eq!(accounts.begin_catalog(profile), None);
    assert_eq!(accounts.end_catalog(profile, claim, Ok(())), None);
    assert_eq!(accounts.catalog(profile), CatalogCheck::Done);
    assert_eq!(accounts.begin_catalog(profile), None);
}

/// A sign-in request wakes whoever waits for one (the catalog check).
#[tokio::test]
async fn a_sign_in_request_wakes_the_catalog_check() {
    let accounts = AntigravityAccounts::default();
    let wake = accounts.signed_out_wake();
    let woken = wake.notified();
    tokio::pin!(woken);
    woken.as_mut().enable();
    accounts.sign_in_required(Path::new("/p"));
    woken.await;
}

/// Review of b4bc3af362 (LOW 2): a sign-in's check takes over the running claim; the older
/// check's end neither marks it done nor takes the refresh queued meanwhile. The sign-in's end
/// hands that refresh's run a fresh claim, for which the sign-in's claim is stale.
#[test]
fn a_stale_check_end_leaves_the_sign_in_check_alone() {
    let accounts = AntigravityAccounts::default();
    let p = Path::new("/p");
    let background = accounts.request_catalog(p).expect("starts");
    assert_eq!(accounts.request_catalog(p), None); // a refresh queued behind it
    let sign_in = accounts.recheck(p).expect("kept"); // the sign-in's check takes over
    assert_eq!(accounts.end_catalog(p, background, Ok(())), None); // stale: no effect
    assert_eq!(accounts.catalog(p), CatalogCheck::Running);
    // The sign-in's end runs the queued refresh.
    let rerun = accounts.end_catalog(p, sign_in, Ok(())).expect("queued");
    assert_ne!(rerun, sign_in);
    for stale in [background, sign_in] {
        assert_eq!(accounts.end_catalog(p, stale, Ok(())), None);
    }
    assert_eq!(accounts.catalog(p), CatalogCheck::Running);
    assert_eq!(accounts.end_catalog(p, rerun, Ok(())), None);
    assert_eq!(accounts.catalog(p), CatalogCheck::Done);
}

/// The runs a hold's rerun started, and a hold whose rerun records them.
fn hold_on(
    accounts: &AntigravityAccounts,
    p: &Path,
    claim: CatalogClaim,
) -> (CatalogHold, Arc<Mutex<Vec<CatalogClaim>>>) {
    let reruns = Arc::new(Mutex::new(Vec::new()));
    let sink = reruns.clone();
    let rerun: CatalogRerun = Box::new(move |c| sink.lock().unwrap().push(c));
    let hold = accounts.hold(p.to_path_buf(), "antigravity".into(), claim, rerun);
    (hold, reruns)
}

/// A task holding `hold` (parked until aborted), aborted the way a sign-in's cancel, logout or
/// timeout aborts it; returns once the task and its hold are dropped.
async fn abort_holder(hold: CatalogHold) {
    let (started, running) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let _hold = hold;
        let _ = started.send(());
        std::future::pending::<()>().await;
    });
    running.await.unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
}

/// Review 2 of refresh_models (P2): a sign-in aborted while its recheck ran leaves no check
/// running under a dead claim; the next refresh starts one, and the host hears the row changed.
#[tokio::test]
async fn an_aborted_recheck_gives_the_check_up() {
    let accounts = AntigravityAccounts::default();
    let heard = Arc::new(Mutex::new(Vec::new()));
    let sink = heard.clone();
    accounts.on_change(Arc::new(move |id: &str| {
        sink.lock().unwrap().push(id.to_owned())
    }));
    let p = Path::new("/p");
    let claim = accounts.recheck(p).expect("kept");
    let (hold, reruns) = hold_on(&accounts, p, claim);
    abort_holder(hold).await;
    assert_eq!(accounts.catalog(p), CatalogCheck::Idle);
    assert_eq!(*heard.lock().unwrap(), ["antigravity"]);
    assert!(reruns.lock().unwrap().is_empty());
    assert!(accounts.request_catalog(p).is_some());
}

/// Review 2 of refresh_models (P2): a sign-in took the check over from a background check with
/// a refresh queued, then was aborted: the queued refresh starts (held by a fresh claim), the
/// stale ends of the background check and the aborted sign-in change nothing, and once that
/// run ends a refresh starts another check.
#[tokio::test]
async fn an_aborted_takeover_starts_the_queued_refresh() {
    let accounts = AntigravityAccounts::default();
    let p = Path::new("/p");
    let background = accounts.request_catalog(p).expect("starts");
    assert_eq!(accounts.request_catalog(p), None); // a refresh queued behind it
    let sign_in = accounts.recheck(p).expect("kept");
    let (hold, reruns) = hold_on(&accounts, p, sign_in);
    abort_holder(hold).await;
    let started = reruns.lock().unwrap().clone();
    let [next] = started[..] else {
        panic!("{started:?}")
    };
    assert_ne!(next, sign_in);
    for stale in [background, sign_in] {
        assert_eq!(accounts.end_catalog(p, stale, Ok(())), None);
    }
    assert_eq!(accounts.catalog(p), CatalogCheck::Running);
    let (mut rerun, _) = hold_on(&accounts, p, next);
    assert!(rerun.start_run().await);
    rerun.end(Err("failed".into()));
    assert!(matches!(accounts.catalog(p), CatalogCheck::Failed { .. }));
    assert!(accounts.request_catalog(p).is_some());
}

/// An aborted holder whose claim a newer one took over leaves the newer check alone: the
/// refresh queued before the takeover is neither started nor consumed by the stale drop, and
/// runs when the newer check ends (pool review of 58fbfdc75a, P2: queued before the abort).
#[tokio::test]
async fn an_aborted_stale_holder_changes_nothing() {
    let accounts = AntigravityAccounts::default();
    let p = Path::new("/p");
    let background = accounts.request_catalog(p).expect("starts");
    let (hold, reruns) = hold_on(&accounts, p, background);
    assert_eq!(accounts.request_catalog(p), None); // a refresh queued behind it
    let sign_in = accounts.recheck(p).expect("kept");
    abort_holder(hold).await;
    assert!(reruns.lock().unwrap().is_empty());
    assert_eq!(accounts.catalog(p), CatalogCheck::Running);
    let rerun = accounts
        .end_catalog(p, sign_in, Ok(()))
        .expect("still queued");
    assert_ne!(rerun, sign_in);
    assert_eq!(accounts.end_catalog(p, rerun, Ok(())), None);
    assert_eq!(accounts.catalog(p), CatalogCheck::Done);
}

/// Pool review of 5bb8359c74 (P2): a refresh queued behind a check is handed to a rerun when
/// the check ends; a sign-in takes the check over before that rerun starts and is then
/// cancelled. The refresh was never run, so it still starts after the cancel: exactly one
/// run, held by a fresh claim, and the superseded rerun starts nothing.
#[tokio::test]
async fn a_takeover_before_the_rerun_starts_keeps_the_refresh() {
    let accounts = AntigravityAccounts::default();
    let p = Path::new("/p");
    let background = accounts.request_catalog(p).expect("starts");
    assert_eq!(accounts.request_catalog(p), None); // a refresh queued behind it
    let (hold, handed) = hold_on(&accounts, p, background);
    hold.end(Ok(()));
    let [rerun] = handed.lock().unwrap()[..] else {
        panic!("the queued refresh is handed to a rerun")
    };
    let sign_in = accounts.recheck(p).expect("kept"); // before the rerun's first step
    let (mut superseded, _) = hold_on(&accounts, p, rerun);
    assert!(
        !superseded.start_run().await,
        "the superseded rerun must not start"
    );
    drop(superseded);
    let (hold, reruns) = hold_on(&accounts, p, sign_in);
    abort_holder(hold).await; // the sign-in is cancelled
    let started = reruns.lock().unwrap().clone();
    let [next] = started[..] else {
        panic!(
            "the refresh was lost: {started:?}, check {:?}",
            accounts.catalog(p)
        )
    };
    assert!(next != rerun && next != sign_in);
    let (mut run, again) = hold_on(&accounts, p, next);
    assert!(run.start_run().await);
    run.end(Ok(()));
    assert!(again.lock().unwrap().is_empty(), "exactly one run");
    assert_eq!(accounts.catalog(p), CatalogCheck::Done);
}

/// Pool review of 1500c128bc (P2, finding 1): a sign-in takes over a queued refresh's live
/// run, so that refresh is queued again; a new refresh arrives; then the superseded run
/// ends. Its end drops only its own requeued copy: the new refresh still runs once.
#[test]
fn a_refresh_after_a_takeover_survives_the_stale_run_end() {
    let accounts = AntigravityAccounts::default();
    let p = Path::new("/p");
    let background = accounts.request_catalog(p).expect("starts");
    assert_eq!(accounts.request_catalog(p), None); // a refresh queued behind it
    let live = accounts
        .end_catalog(p, background, Ok(()))
        .expect("its run");
    let sign_in = accounts.recheck(p).expect("kept"); // takes the live run over
    assert_eq!(accounts.request_catalog(p), None); // a newer refresh
    assert_eq!(accounts.end_catalog(p, live, Ok(())), None); // the stale run still ends
    let next = accounts
        .end_catalog(p, sign_in, Ok(()))
        .expect("the newer refresh was lost");
    assert_eq!(
        accounts.end_catalog(p, next, Ok(())),
        None,
        "exactly one run"
    );
    assert_eq!(accounts.catalog(p), CatalogCheck::Done);
}

/// Lane-cc-01 review of 002fa79609 (P2): a queued refresh's live run holds the profile and has
/// finished its session but not ended; a sign-in takes it over and is cancelled before its
/// run could start. The replacement waits for the superseded hold: if that run ends, its
/// refresh ran and nothing more starts; if it is dropped without ending, the refresh is still
/// owed and exactly one replacement starts, once the profile is free.
#[tokio::test]
async fn a_cancelled_takeover_of_a_live_rerun_runs_the_refresh_once() {
    for live_ends in [true, false] {
        let accounts = AntigravityAccounts::default();
        let p = Path::new("/p");
        let background = accounts.request_catalog(p).expect("starts");
        assert_eq!(accounts.request_catalog(p), None); // a refresh queued behind it
        let (hold, handed) = hold_on(&accounts, p, background);
        hold.end(Ok(()));
        let [live] = handed.lock().unwrap()[..] else {
            panic!("the queued refresh is handed to a rerun")
        };
        let (mut live_hold, live_reruns) = hold_on(&accounts, p, live);
        assert!(live_hold.start_run().await); // holds the profile; its session finishes
        let sign_in = accounts.recheck(p).expect("kept"); // takes the live run over
        let (hold, sign_in_reruns) = hold_on(&accounts, p, sign_in);
        abort_holder(hold).await; // the sign-in is cancelled before its run starts
        if live_ends {
            live_hold.end(Ok(()));
        } else {
            abort_holder(live_hold).await;
        }
        let mut started = sign_in_reruns.lock().unwrap().clone();
        started.extend(live_reruns.lock().unwrap().iter().copied());
        if live_ends {
            assert!(
                started.is_empty(),
                "the refresh ran twice: catalog runs started after it ended: {started:?}"
            );
            assert_eq!(accounts.catalog(p), CatalogCheck::Idle);
            continue;
        }
        let [next] = started[..] else {
            panic!("the owed refresh was lost: {started:?}")
        };
        let (mut run, again) = hold_on(&accounts, p, next);
        assert!(run.start_run().await);
        run.end(Ok(()));
        assert!(again.lock().unwrap().is_empty(), "exactly one run");
        assert_eq!(accounts.catalog(p), CatalogCheck::Done);
    }
}

/// Review of b4bc3af362 (LOW 3): a new profile past the bound evicts an idle profile, never a
/// running check.
#[test]
fn the_profile_bound_keeps_running_checks() {
    let accounts = AntigravityAccounts::default();
    let running: Vec<PathBuf> = (0..MAX_PROFILES - 1)
        .map(|i| PathBuf::from(format!("/r{i}")))
        .collect();
    for p in &running {
        assert!(accounts.request_catalog(p).is_some());
    }
    accounts.sign_in_required(Path::new("/idle"));
    accounts.sign_in_required(Path::new("/new"));
    for p in &running {
        assert_eq!(
            accounts.catalog(p),
            CatalogCheck::Running,
            "{}",
            p.display()
        );
    }
    assert_eq!(accounts.observed(Path::new("/idle")), None);
    assert_eq!(
        accounts.observed(Path::new("/new")),
        Some(ObservedAccount::SignedOut)
    );
    assert_eq!(accounts.profiles.lock().unwrap().len(), MAX_PROFILES);
    // Every kept profile now runs a check: a further new profile is refused, not kept.
    assert!(accounts.request_catalog(Path::new("/new")).is_some());
    assert_eq!(accounts.request_catalog(Path::new("/more")), None);
    assert_eq!(accounts.recheck(Path::new("/more")), None);
    assert_eq!(accounts.profiles.lock().unwrap().len(), MAX_PROFILES);
    assert_eq!(accounts.catalog(Path::new("/r0")), CatalogCheck::Running);
}

/// Review P1: `sign_in_required` and `recheck` preserve `auth_config`, so switching auth modes
/// afterward via `sync_auth_config` invalidates the stale `SignedOut`/`SignedIn` cache cleanly.
#[test]
fn sync_auth_config_invalidates_after_sign_in_required_and_recheck() {
    use super::super::antigravity_auth::{AntigravityAuthConfig, AntigravityAuthMethod};

    let accounts = AntigravityAccounts::default();
    let profile = Path::new("/profile-switch");
    let personal = AntigravityAuthConfig::default();
    let gemini_key = AntigravityAuthConfig {
        auth_method: AntigravityAuthMethod::GeminiApiKey,
        api_key: "AIza-test-key".into(),
        ..Default::default()
    };
    let agent_platform = AntigravityAuthConfig {
        auth_method: AntigravityAuthMethod::AgentPlatform,
        api_key: "AIza-platform-key".into(),
        gcp_project: "proj-1".into(),
        gcp_location: "us-central1".into(),
        ..Default::default()
    };

    // 1. After sign_in_required on oauth-personal, switching to gemini-api-key invalidates SignedOut.
    accounts.sync_auth_config(profile, &personal);
    accounts.session_started(profile, &SessionSetup::default(), false, Some("1.5.2"));
    accounts.sign_in_required(profile);
    assert_eq!(accounts.observed(profile), Some(ObservedAccount::SignedOut));

    accounts.sync_auth_config(profile, &gemini_key);
    assert_eq!(
        accounts.observed(profile),
        None,
        "switching auth mode after sign_in_required must clear stale SignedOut state"
    );

    // 2. After recheck + session_started on gemini-api-key, switching to agent-platform invalidates SignedIn.
    let claim = accounts.recheck(profile).expect("recheck claim");
    accounts.session_started(profile, &SessionSetup::default(), false, Some("1.5.2"));
    assert!(accounts.end_catalog(profile, claim, Ok(())).is_none());
    assert!(matches!(
        accounts.observed(profile),
        Some(ObservedAccount::SignedIn { .. })
    ));

    accounts.sync_auth_config(profile, &agent_platform);
    assert_eq!(
        accounts.observed(profile),
        None,
        "switching auth mode after recheck must clear stale SignedIn state"
    );
    assert_eq!(accounts.catalog(profile), CatalogCheck::Idle);
}

fn thought_select(current: &str, levels: &[(&str, &str)]) -> Value {
    json!({
        "id": "thought_level",
        "name": "Thinking Level",
        "category": "thought_level",
        "type": "select",
        "currentValue": current,
        "options": levels.iter().map(|(v, n)| json!({"value": v, "name": n})).collect::<Vec<_>>()
    })
}

fn reasoning_descriptor(model: &ServerProviderModel) -> Option<&ProviderOptionDescriptor> {
    model
        .capabilities
        .as_ref()?
        .option_descriptors
        .as_ref()?
        .iter()
        .find(|d| {
            matches!(
                d,
                ProviderOptionDescriptor::Select {
                    role: Some(goat2_contracts::ProviderOptionRole::Reasoning),
                    ..
                }
            )
        })
}

#[test]
fn catalog_probe_plan_skips_initial_and_meta_covered_models() {
    let model_opt = json!({
        "id": "model",
        "category": "model",
        "type": "select",
        "currentValue": "gemini-4-neon",
        "options": [
            {"value": "gemini-4-neon", "name": "Gemini 4 Neon"},
            {
                "value": "gemini-4-carbon",
                "name": "Gemini 4 Carbon",
                "_meta": {
                    "reasoningEfforts": [
                        {"value": "low", "label": "Low"},
                        {"value": "high", "label": "High"}
                    ],
                    "reasoningEffort": "high"
                }
            },
            {
                "value": "gemini-4-lite",
                "name": "Gemini 4 Lite",
                "_meta": {"supportsReasoningEffort": false}
            },
            {"value": "gemini-4-hydrogen", "name": "Gemini 4 Hydrogen"},
            {"value": "orchestrator-neon", "name": "Orchestrator (Neon)"},
            {"value": "gemini-4-hydrogen", "name": "Duplicate"}
        ]
    });
    let setup = SessionSetup {
        config_options: vec![
            model_opt,
            thought_select("high", &[("low", "Low"), ("high", "High")]),
        ],
        ..SessionSetup::default()
    };
    let plan = catalog_model_probe_plan(&setup).expect("probe plan");
    assert_eq!(plan.config_id, "model");
    assert_eq!(plan.original_model.as_deref(), Some("gemini-4-neon"));
    assert_eq!(
        plan.candidates,
        vec!["gemini-4-hydrogen", "orchestrator-neon"]
    );
}

#[test]
fn observe_catalog_thinking_preserves_default_and_handles_no_thinking_and_signed_out() {
    let accounts = AntigravityAccounts::default();
    let profile = Path::new("/antigravity-catalog");
    let choices = [
        ("gemini-4-neon", "Gemini 4 Neon"),
        ("gemini-4-carbon", "Gemini 4 Carbon"),
        ("gemini-4-lite", "Gemini 4 Lite"),
    ];
    let initial = SessionSetup {
        config_options: vec![
            model_select("gemini-4-neon", &choices),
            thought_select(
                "high",
                &[("low", "Low"), ("medium", "Medium"), ("high", "High")],
            ),
        ],
        ..SessionSetup::default()
    };
    accounts.session_started(profile, &initial, false, Some("1.6.0"));

    // Probing carbon records its distinct levels while keeping neon as default.
    accounts.observe_catalog_thinking(
        profile,
        &[
            model_select("gemini-4-carbon", &choices),
            thought_select("medium", &[("low", "Low"), ("medium", "Medium")]),
        ],
    );
    // Probing lite records explicit absence of thinking levels.
    accounts.observe_catalog_thinking(profile, &[model_select("gemini-4-lite", &choices)]);

    let Some(ObservedAccount::SignedIn { models, .. }) = accounts.observed(profile) else {
        panic!("expected SignedIn");
    };
    assert_eq!(models.len(), 3);
    assert_eq!(models[0].slug, "gemini-4-neon");
    assert_eq!(models[0].is_default, Some(true));
    assert_eq!(models[1].is_default, None);
    assert_eq!(models[2].is_default, None);

    match reasoning_descriptor(&models[0]) {
        Some(ProviderOptionDescriptor::Select {
            id,
            current_value,
            options,
            ..
        }) => {
            assert_eq!(id, "thought_level");
            assert_eq!(current_value.as_deref(), Some("high"));
            assert_eq!(options.len(), 3);
        }
        other => panic!("neon reasoning: {other:?}"),
    }
    match reasoning_descriptor(&models[1]) {
        Some(ProviderOptionDescriptor::Select {
            id,
            current_value,
            options,
            ..
        }) => {
            assert_eq!(id, "thought_level");
            assert_eq!(current_value.as_deref(), Some("medium"));
            assert_eq!(options.len(), 2);
        }
        other => panic!("carbon reasoning: {other:?}"),
    }
    assert!(reasoning_descriptor(&models[2]).is_none());

    // After sign-out, a late observe_catalog_thinking must not revive SignedIn state.
    accounts.sign_in_required(profile);
    accounts.observe_catalog_thinking(
        profile,
        &[
            model_select("gemini-4-carbon", &choices),
            thought_select("medium", &[("low", "Low"), ("medium", "Medium")]),
        ],
    );
    assert_eq!(accounts.observed(profile), Some(ObservedAccount::SignedOut));
}

#[test]
fn meta_thinking_levels_populate_from_config_options_and_session_models() {
    let accounts = AntigravityAccounts::default();
    let profile = Path::new("/antigravity-meta");
    let setup = SessionSetup {
        config_options: vec![
            json!({
                "id": "model",
                "category": "model",
                "type": "select",
                "currentValue": "gemini-4-neon",
                "options": [
                    {"value": "gemini-4-neon", "name": "Gemini 4 Neon"},
                    {
                        "value": "gemini-4-carbon",
                        "name": "Gemini 4 Carbon",
                        "_meta": {
                            "thoughtLevels": [
                                {"value": "low", "name": "Low"},
                                {"value": "high", "name": "High"}
                            ],
                            "thoughtLevel": "low"
                        }
                    },
                    {
                        "value": "gemini-4-lite",
                        "name": "Gemini 4 Lite",
                        "_meta": {"supportsThoughtLevel": false}
                    }
                ]
            }),
            thought_select("high", &[("low", "Low"), ("high", "High")]),
        ],
        ..SessionSetup::default()
    };
    accounts.session_started(profile, &setup, false, Some("1.6.1"));
    let Some(ObservedAccount::SignedIn { models, .. }) = accounts.observed(profile) else {
        panic!("expected SignedIn");
    };
    assert_eq!(models.len(), 3);
    match reasoning_descriptor(&models[1]) {
        Some(ProviderOptionDescriptor::Select {
            id,
            current_value,
            options,
            ..
        }) => {
            assert_eq!(id, "thought_level");
            assert_eq!(current_value.as_deref(), Some("low"));
            let ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
            assert_eq!(ids, ["low", "high"]);
        }
        other => panic!("carbon meta reasoning: {other:?}"),
    }
    assert!(reasoning_descriptor(&models[2]).is_none());

    // Also works when the current model in `config_options` advertises `_meta` thinking levels
    // without a top-level `thought_level` select (must not be overwritten with `None`).
    let profile_current_meta = Path::new("/antigravity-current-meta");
    let setup_current_meta = SessionSetup {
        config_options: vec![json!({
            "id": "model",
            "category": "model",
            "type": "select",
            "currentValue": "gemini-4-neon",
            "options": [
                {
                    "value": "gemini-4-neon",
                    "name": "Gemini 4 Neon",
                    "_meta": {
                        "reasoningEfforts": [
                            {"value": "low", "label": "Low"},
                            {"value": "high", "label": "High"}
                        ],
                        "reasoningEffort": "high"
                    }
                }
            ]
        })],
        ..SessionSetup::default()
    };
    accounts.session_started(
        profile_current_meta,
        &setup_current_meta,
        false,
        Some("1.6.1"),
    );
    let Some(ObservedAccount::SignedIn { models, .. }) = accounts.observed(profile_current_meta)
    else {
        panic!("expected SignedIn");
    };
    match reasoning_descriptor(&models[0]) {
        Some(ProviderOptionDescriptor::Select {
            id,
            current_value,
            options,
            ..
        }) => {
            assert_eq!(id, "thought_level");
            assert_eq!(current_value.as_deref(), Some("high"));
            assert_eq!(options.len(), 2);
        }
        other => panic!("current model _meta reasoning must be preserved: {other:?}"),
    }

    // Also works via setup.models (unstable availableModels._meta) without a model config option.
    let profile_models = Path::new("/antigravity-session-models");
    let setup_models = SessionSetup {
        models: Some(ModelState {
            current_model_id: "m1".into(),
            available: vec![
                (
                    "m1".into(),
                    "Model 1".into(),
                    Some(json!({
                        "reasoningEfforts": [{"value": "low"}, {"value": "high", "default": true}]
                    })),
                ),
                (
                    "m2".into(),
                    "Model 2".into(),
                    Some(json!({"supportsReasoningEffort": false})),
                ),
            ],
        }),
        ..SessionSetup::default()
    };
    accounts.session_started(profile_models, &setup_models, false, Some("1.6.1"));
    let Some(ObservedAccount::SignedIn { models, .. }) = accounts.observed(profile_models) else {
        panic!("expected SignedIn");
    };
    match reasoning_descriptor(&models[0]) {
        Some(ProviderOptionDescriptor::Select {
            id,
            current_value,
            options,
            ..
        }) => {
            assert_eq!(id, "thought_level");
            assert_eq!(current_value.as_deref(), Some("high"));
            assert_eq!(options.len(), 2);
        }
        other => panic!("m1 meta reasoning: {other:?}"),
    }
    assert!(reasoning_descriptor(&models[1]).is_none());
}

#[test]
fn live_config_update_learns_unseen_model_while_preserving_known_default() {
    let accounts = AntigravityAccounts::default();
    let profile = Path::new("/antigravity-live");
    let choices = [
        ("gemini-4-neon", "Gemini 4 Neon"),
        ("gemini-4-carbon", "Gemini 4 Carbon"),
    ];
    let initial = SessionSetup {
        config_options: vec![
            model_select("gemini-4-neon", &choices),
            thought_select("high", &[("low", "Low"), ("high", "High")]),
        ],
        ..SessionSetup::default()
    };
    accounts.session_started(profile, &initial, false, Some("1.6.0"));

    // Live session changes neon's effort to "low": catalog default must stay "high".
    accounts.config_options_updated(
        profile,
        &[
            model_select("gemini-4-neon", &choices),
            thought_select("low", &[("low", "Low"), ("high", "High")]),
        ],
    );
    // Live session switches to previously unseen carbon: carbon learns its thinking selector.
    accounts.config_options_updated(
        profile,
        &[
            model_select("gemini-4-carbon", &choices),
            thought_select(
                "medium",
                &[("low", "Low"), ("medium", "Medium"), ("high", "High")],
            ),
        ],
    );

    let Some(ObservedAccount::SignedIn { models, .. }) = accounts.observed(profile) else {
        panic!("expected SignedIn");
    };
    match reasoning_descriptor(&models[0]) {
        Some(ProviderOptionDescriptor::Select { current_value, .. }) => {
            assert_eq!(current_value.as_deref(), Some("high"));
        }
        other => panic!("neon default must be preserved: {other:?}"),
    }
    match reasoning_descriptor(&models[1]) {
        Some(ProviderOptionDescriptor::Select {
            current_value,
            options,
            ..
        }) => {
            assert_eq!(current_value.as_deref(), Some("medium"));
            assert_eq!(options.len(), 3);
        }
        other => panic!("unseen carbon should learn thinking: {other:?}"),
    }
}

#[test]
fn blank_agent_version_is_treated_as_absent() {
    let accounts = AntigravityAccounts::default();
    let profile = Path::new("/tmp/antigravity-blank-ver");
    let setup = SessionSetup::default();
    accounts.session_started(profile, &setup, false, Some("   "));
    let Some(ObservedAccount::SignedIn { version, .. }) = accounts.observed(profile) else {
        panic!("expected SignedIn");
    };
    assert_eq!(version, None);
}

#[test]
fn account_generation_bumps_on_account_switch_logout_and_external_email_change() {
    use super::super::antigravity_auth::{
        AntigravityAuthConfig, AntigravityCredentialStorage, AntigravityLoginStatus,
    };
    let accounts = AntigravityAccounts::default();
    let profile = Path::new("/p-gen");
    let g0 = accounts.account_generation(profile);

    // First observation of email records identity without clearing models.
    let setup = SessionSetup {
        config_options: vec![model_select("m1", &[("m1", "Model 1")])],
        ..SessionSetup::default()
    };
    accounts.session_started(profile, &setup, false, Some("1.5.28"));
    assert!(!accounts.observe_cli_login_status(
        profile,
        AntigravityLoginStatus {
            email: Some("old@example.com".into()),
            plan: Some("Google AI Pro".into()),
        },
    ));
    assert_eq!(accounts.account_generation(profile), g0);
    match accounts.observed(profile) {
        Some(ObservedAccount::SignedIn { email, plan, .. }) => {
            assert_eq!(email.as_deref(), Some("old@example.com"));
            assert_eq!(plan.as_deref(), Some("Google AI Pro"));
        }
        other => panic!("expected signed in, got {other:?}"),
    }

    // Switching to a different email externally bumps generation and forgets stale models.
    assert!(accounts.observe_cli_login_status(
        profile,
        AntigravityLoginStatus {
            email: Some("new@example.com".into()),
            plan: None,
        },
    ));
    let g1 = accounts.account_generation(profile);
    assert!(g1 > g0);
    assert_eq!(accounts.observed(profile), None);

    // Next session inherits the newly observed email.
    accounts.session_started(profile, &setup, false, Some("1.5.28"));
    match accounts.observed(profile) {
        Some(ObservedAccount::SignedIn { email, .. }) => {
            assert_eq!(email.as_deref(), Some("new@example.com"));
        }
        other => panic!("expected signed in with new email, got {other:?}"),
    }

    // Auth storage toggle bumps generation too.
    accounts.sync_auth_config(profile, &AntigravityAuthConfig::default());
    let g2 = accounts.account_generation(profile);
    accounts.sync_auth_config(
        profile,
        &AntigravityAuthConfig {
            credential_storage: AntigravityCredentialStorage::SystemCli,
            ..Default::default()
        },
    );
    assert!(accounts.account_generation(profile) > g2);
}

#[test]
fn build_models_populates_live_antigravity_context_windows_and_prefers_meta() {
    let options = [json!({
        "id": "model",
        "category": "model",
        "type": "select",
        "currentValue": "gemini-4-neon",
        "options": [
            {"value": "gemini-4-neon", "name": "Gemini Neon"},
            {"value": "gemini-4-carbon", "name": "Gemini Carbon"},
            {"value": "gemini-helium", "name": "Gemini Helium"},
            {"value": "gemini-4-hydrogen", "name": "Gemini Hydrogen"},
            {"value": "gemini-pro-orchestrator-neon", "name": "Orchestrator (Neon)"},
            {"value": "gemini-pro-orchestrator", "name": "Orchestrator (Carbon)"},
            {"value": "claude-opus-5-5", "name": "Claude Opus 5.5"},
            {"value": "claude-sonnet-5-5", "name": "Claude Sonnet 5.5"},
            {
                "value": "custom-gateway-model",
                "name": "Custom Gateway",
                "_meta": {"contextWindow": 2_000_000}
            },
            {
                "value": "gemini-4-carbon-override",
                "name": "Carbon Override",
                "_meta": {"maxInputTokens": 2_097_152}
            },
            {
                "value": "gemini-4-neon-zero-meta",
                "name": "Neon Zero Meta",
                "_meta": {"contextWindowTokens": 0, "inputTokenLimit": "invalid"}
            },
            {
                "value": "gemini-4-neon-unsafe-meta",
                "name": "Neon Unsafe Meta",
                "_meta": {"contextWindowTokens": 9_007_199_254_740_992_u64}
            }
        ]
    })];
    let session_models = ModelState {
        current_model_id: "gemini-4-neon".into(),
        available: vec![
            (
                "gemini-4-hydrogen".into(),
                "Gemini Hydrogen".into(),
                Some(json!({"inputTokenLimit": 1_500_000})),
            ),
            (
                "gemini-4-neon".into(),
                "Gemini Neon".into(),
                Some(json!({"contextWindowTokens": 0})),
            ),
        ],
    };

    let models = build_models(&options, Some(&session_models), &HashMap::new(), None, true);
    assert!(
        serde_json::to_value(&models).is_ok(),
        "catalog with rejected unsafe _meta values must still serialize cleanly"
    );
    let ctx = |slug: &str| {
        models
            .iter()
            .find(|m| m.slug == slug)
            .and_then(|m| m.capabilities.as_ref())
            .and_then(|c| c.context_window_tokens)
    };

    assert_eq!(ctx("gemini-4-neon"), Some(1_048_576));
    assert_eq!(ctx("gemini-4-carbon"), Some(1_048_576));
    assert_eq!(ctx("gemini-helium"), Some(1_048_576));
    // Live session_models _meta overrides the static fallback when choice _meta is absent.
    assert_eq!(ctx("gemini-4-hydrogen"), Some(1_500_000));
    assert_eq!(ctx("gemini-pro-orchestrator-neon"), Some(1_048_576));
    assert_eq!(ctx("gemini-pro-orchestrator"), Some(1_048_576));
    assert_eq!(ctx("claude-opus-5-5"), Some(1_000_000));
    assert_eq!(ctx("claude-sonnet-5-5"), Some(1_000_000));
    // Live choice _meta wins for both unknown and known models.
    assert_eq!(ctx("custom-gateway-model"), Some(2_000_000));
    assert_eq!(ctx("gemini-4-carbon-override"), Some(2_097_152));
    // Zero, non-numeric, and >MAX_SAFE_WIRE_INTEGER _meta values fall back to model_limits.
    assert_eq!(ctx("gemini-4-neon-zero-meta"), Some(1_048_576));
    assert_eq!(ctx("gemini-4-neon-unsafe-meta"), Some(1_048_576));

    // When configOptions has no model select, session_models _meta still wins over fallback.
    let fallback_state = ModelState {
        current_model_id: "gemini-4-neon".into(),
        available: vec![
            (
                "gemini-4-neon".into(),
                "Gemini Neon".into(),
                Some(json!({"contextWindowTokens": 1_234_567})),
            ),
            ("gemini-helium".into(), "Gemini Helium".into(), None),
        ],
    };
    let from_state = build_models(&[], Some(&fallback_state), &HashMap::new(), None, true);
    assert_eq!(
        from_state[0]
            .capabilities
            .as_ref()
            .and_then(|c| c.context_window_tokens),
        Some(1_234_567)
    );
    assert_eq!(
        from_state[1]
            .capabilities
            .as_ref()
            .and_then(|c| c.context_window_tokens),
        Some(1_048_576)
    );
}
