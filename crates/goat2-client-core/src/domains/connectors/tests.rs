//! Rules the shared cases do not reach: odd input, ID clashes and catalog entries today's host does not send.

use serde_json::{Value, json};

use super::*;
use ConnectAppAction as Action;
use ConnectAppState as State;
use ConnectAppStateReason as Reason;

fn project(snapshot: Value, query: Value) -> ConnectAppsProjection {
    project_connect_apps(&snapshot.to_string(), &query.to_string()).expect("projects")
}

fn entry(id: &str) -> Value {
    json!({
        "id": id, "displayName": id, "category": "official_remote_mcp", "availability": "ready",
        "authMode": "oauth_dcr", "requiresAppRegistration": false, "transport": "http", "oauthSupported": true,
    })
}

fn connector(id: &str, onboarding: &str, health: &str) -> Value {
    json!({
        "id": id, "displayName": id, "origin": "catalog", "enabled": true, "onboardingState": onboarding,
        "health": health, "surfaceHash": "hash", "catalogPresetId": id, "accounts": [],
        "spec": { "tierKind": "mcp", "transport": "http", "oauth_supported": true },
    })
}

fn with(mut value: Value, key: &str, replacement: Value) -> Value {
    value[key] = replacement;
    value
}

/// A computer whose host lets a phone install.
fn host(catalog: Vec<Value>, connectors: Vec<Value>) -> Value {
    json!({
        "machineId": "m", "phoneCanInstallCatalog": true, "catalog": catalog, "connectors": connectors,
        "channels": [],
    })
}

fn only(projection: &ConnectAppsProjection) -> &ConnectAppItem {
    assert_eq!(projection.items.len(), 1);
    &projection.items[0]
}

fn installed(record: Value) -> ConnectAppItem {
    let id = record["id"].as_str().expect("id").to_owned();
    only(&project(host(vec![entry(&id)], vec![record]), json!({}))).clone()
}

#[test]
fn only_a_true_flag_allows_a_phone_install() {
    for flag in [Value::Null, json!(false), json!("true"), json!(1)] {
        let snapshot = with(
            host(vec![entry("a")], vec![]),
            "phoneCanInstallCatalog",
            flag,
        );
        let projection = project(snapshot, json!({}));
        assert!(!projection.machine.phone_can_install_catalog);
        assert_eq!(only(&projection).allowed_actions, [Action::AddOnComputer]);
    }
}

#[test]
fn an_app_without_sign_in_offers_install_and_a_local_program_does_not() {
    let plain = with(
        with(entry("a"), "authMode", json!("none")),
        "oauthSupported",
        json!(false),
    );
    let projection = project(host(vec![plain.clone()], vec![]), json!({}));
    assert_eq!(only(&projection).allowed_actions, [Action::Install]);

    let local = with(plain, "transport", json!("stdio"));
    let projection = project(host(vec![local], vec![]), json!({}));
    assert_eq!(only(&projection).allowed_actions, [Action::AddOnComputer]);
}

#[test]
fn own_client_apps_need_setup_until_the_host_has_a_client() {
    let mut google = with(entry("gmail"), "authMode", json!("oauth_byo_client_id"));
    google["category"] = json!("google_workspace");
    google["requiresAppRegistration"] = json!(true);
    let projection = project(host(vec![google.clone()], vec![]), json!({}));
    assert_eq!(only(&projection).allowed_actions, [Action::SetUpClient]);
    assert_eq!(
        only(&projection).setup.as_ref().and_then(|s| s.provider),
        Some("google")
    );

    google["requiresAppRegistration"] = json!(false);
    let projection = project(host(vec![google.clone()], vec![]), json!({}));
    assert_eq!(
        only(&projection).allowed_actions,
        [Action::SetUpClient],
        "only managedOauthClient says GOAT has a client"
    );

    google["managedOauthClient"] = json!(true);
    let projection = project(host(vec![google], vec![]), json!({}));
    assert_eq!(only(&projection).allowed_actions, [Action::Connect]);
    assert_eq!(only(&projection).setup, None);
}

#[test]
fn setup_metadata_stays_when_the_phone_cannot_install() {
    let google = with(entry("gmail"), "requiresAppRegistration", json!(true));
    let snapshot = with(
        host(vec![google], vec![]),
        "phoneCanInstallCatalog",
        json!(false),
    );
    let projection = project(snapshot, json!({}));
    assert_eq!(only(&projection).allowed_actions, [Action::AddOnComputer]);
    assert!(
        only(&projection)
            .setup
            .as_ref()
            .is_some_and(|setup| setup.install_first)
    );
}

#[test]
fn a_custom_server_with_a_catalog_id_is_not_the_catalog_app() {
    let mut custom = connector("notion", "connected", "healthy");
    custom["origin"] = json!("imported_url");
    custom
        .as_object_mut()
        .expect("object")
        .remove("catalogPresetId");
    let projection = project(
        host(
            vec![with(entry("notion"), "featured", json!(true))],
            vec![custom],
        ),
        json!({}),
    );
    let item = only(&projection);
    assert_eq!(item.kind, ConnectAppKind::CustomApp);
    assert_eq!(item.category, ConnectAppCategory::Other);
    assert!(!item.featured && item.capabilities.is_empty() && item.preset_id.is_none());
    assert!(!item.allowed_actions.contains(&Action::Remove));
}

#[test]
fn a_connector_and_a_channel_may_share_an_id() {
    let mut snapshot = host(vec![], vec![connector("slack", "connected", "healthy")]);
    snapshot["channels"] =
        json!([{ "platform": "slack", "displayName": "Slack", "connected": true }]);
    let projection = project(snapshot, json!({}));
    let keys: Vec<&str> = projection.items.iter().map(|i| i.key.as_str()).collect();
    assert_eq!(keys, ["app:slack", "channel:slack"]);
    assert_eq!(projection.connected_count, 2);
}

#[test]
fn a_channel_this_version_does_not_know_is_managed_on_the_computer() {
    let mut snapshot = host(vec![], vec![]);
    snapshot["channels"] = json!([{ "platform": "pager", "connected": false }]);
    let projection = project(snapshot, json!({}));
    assert_eq!(only(&projection).display_name, "pager");
    assert_eq!(only(&projection).category, ConnectAppCategory::Other);
    assert_eq!(
        only(&projection).allowed_actions,
        [Action::ManageOnComputer]
    );
}

#[test]
fn only_connected_and_healthy_counts() {
    for (onboarding, health, enabled) in [
        ("connected", "degraded", true),
        ("connected", "refused", true),
        ("connected", "unreachable", true),
        ("connected", "stopped", true),
        ("connected", "needs_auth", true),
        ("connected", "", true),
        ("connected", "healthy", false),
        ("active", "healthy", true),
        ("installing", "healthy", true),
        ("verifying", "healthy", true),
    ] {
        let record = with(
            connector("a", onboarding, health),
            "enabled",
            json!(enabled),
        );
        let projection = project(host(vec![entry("a")], vec![record]), json!({}));
        assert_eq!(
            projection.connected_count, 0,
            "{onboarding} {health} {enabled}"
        );
        assert_ne!(only(&projection).state, State::Connected);
    }
}

#[test]
fn failed_checks_keep_their_reason_and_an_app_that_is_off_is_off() {
    for (health, reason) in [
        ("degraded", Reason::CheckFailed),
        ("refused", Reason::Refused),
        ("unreachable", Reason::Unreachable),
    ] {
        let item = installed(connector("a", "connected", health));
        assert_eq!(
            (item.state, item.state_reason),
            (State::Failed, Some(reason))
        );
        let off = with(connector("a", "connected", health), "enabled", json!(false));
        let item = installed(off);
        assert_eq!(item.state_reason, Some(Reason::TurnedOff));
        assert_eq!(item.allowed_actions, [Action::Enable, Action::Remove]);
    }
}

#[test]
fn an_unfinished_first_sign_in_is_not_a_failed_check() {
    let mut record = connector("a", "needs_auth", "degraded");
    record["accounts"] = json!([{ "id": "default", "needsSignIn": true }]);
    let item = installed(record);
    assert_eq!(item.state, State::NotConnected);
    assert_eq!(item.state_reason, Some(Reason::SignInRequired));
    assert!(item.needs_reauth);
}

#[test]
fn consent_without_a_hash_cannot_be_given_on_the_phone() {
    let mut record = connector("a", "needs_reconsent", "needs_reconsent");
    record
        .as_object_mut()
        .expect("object")
        .remove("surfaceHash");
    let item = installed(record);
    assert_eq!(item.state, State::NeedsReconsent);
    assert!(!item.allowed_actions.contains(&Action::ReviewConsent));
    assert!(item.allowed_actions.contains(&Action::ManageOnComputer));
}

#[test]
fn an_approval_without_a_record_still_waits_for_a_decision() {
    let mut snapshot = host(vec![entry("a")], vec![]);
    snapshot["pendingApprovals"] = json!([
        { "kind": "draft_to_send", "approvalId": "mail", "approvalHash": "h", "connectorId": "a" },
        { "kind": "install_preview", "approvalId": "install", "approvalHash": "h", "connectorId": "a" },
    ]);
    let projection = project(snapshot, json!({}));
    assert_eq!(only(&projection).state, State::PendingApproval);
    assert_eq!(only(&projection).allowed_actions, [Action::ReviewApproval]);
    assert_eq!(
        only(&projection)
            .approval
            .as_ref()
            .map(|a| a.approval_id.as_str()),
        Some("install")
    );
}

#[test]
fn a_catalog_entry_that_is_not_ready_is_hidden() {
    let later = with(entry("a"), "availability", json!("phase2_declarative"));
    let projection = project(host(vec![later], vec![]), json!({}));
    assert_eq!(projection.status, ConnectAppsStatus::Empty);
}

#[test]
fn records_without_an_id_are_counted_and_the_rest_stay() {
    let projection = project(
        host(
            vec![
                entry("a"),
                json!({ "displayName": "No ID" }),
                json!(7),
                entry("a"),
            ],
            vec![],
        ),
        json!({}),
    );
    assert_eq!(only(&projection).id, "a");
    assert_eq!(projection.skipped_record_count, 3);
}

#[test]
fn a_recommendation_never_repeats_an_app_that_is_installed() {
    let mut snapshot = host(
        vec![entry("a"), entry("b")],
        vec![connector("a", "connected", "healthy")],
    );
    snapshot["recommendedIds"] = json!(["a"]);
    let projection = project(snapshot, json!({}));
    assert_eq!(
        projection.sections[0].kind,
        ConnectAppsSectionKind::Recommended
    );
    assert_eq!(projection.sections[0].item_keys, ["app:b"]);
}

#[test]
fn a_fallback_recommendation_prefers_featured_apps() {
    let projection = project(
        host(
            vec![entry("a"), with(entry("b"), "featured", json!(true))],
            vec![],
        ),
        json!({}),
    );
    assert_eq!(projection.sections[0].item_keys, ["app:b"]);
}

#[test]
fn errors_name_a_place_and_never_the_content() {
    let secret = "private-value";
    for (snapshot, query, code) in [
        (
            format!("{{\"machineId\": {secret}"),
            "{}".to_owned(),
            "invalid_snapshot",
        ),
        (
            format!("[\"{secret}\"]"),
            "{}".to_owned(),
            "invalid_snapshot",
        ),
        (
            json!({ "code": secret }).to_string(),
            "{}".to_owned(),
            "invalid_snapshot",
        ),
        (
            json!({ "machineId": "m", "connectors": secret }).to_string(),
            "{}".to_owned(),
            "invalid_snapshot",
        ),
        (
            String::new(),
            json!({ "category": secret }).to_string(),
            "invalid_query",
        ),
        (
            String::new(),
            json!({ secret: true }).to_string(),
            "invalid_query",
        ),
        (
            String::new(),
            json!({ "localStates": { "app:a": secret } }).to_string(),
            "invalid_query",
        ),
    ] {
        let error = project_connect_apps(&snapshot, &query).expect_err("refused");
        assert_eq!(error.code(), code);
        assert!(!error.to_string().contains(secret), "{error}");
    }
}

#[test]
fn blank_input_is_a_list_that_has_not_loaded() {
    for (snapshot, query) in [("", ""), (" ", "null"), ("null", "{}")] {
        let projection = project_connect_apps(snapshot, query).expect("projects");
        assert_eq!(projection.status, ConnectAppsStatus::NotLoaded);
    }
}

#[test]
fn every_google_workspace_app_asks_before_data_goes_to_a_model() {
    let field =
        |projection: &ConnectAppsProjection| only(projection).requires_google_ai_transfer_consent;
    for (id, host_name) in [
        ("gmail", "gmailmcp"),
        ("google-calendar", "calendarmcp"),
        ("google-drive", "drivemcp"),
        ("google-docs", "docsmcp"),
        ("google-sheets", "sheetsmcp"),
        ("google-slides", "slidesmcp"),
    ] {
        assert!(
            field(&project(host(vec![entry(id)], vec![]), json!({}))),
            "{id}"
        );
        // An older host may send the installed app without a catalog.
        let record = connector(id, "connected", "healthy");
        assert!(
            field(&project(host(vec![], vec![record]), json!({}))),
            "{id}"
        );

        let mut custom = connector("my-server", "connected", "healthy");
        custom["origin"] = json!("imported_url");
        custom["catalogPresetId"] = Value::Null;
        custom["spec"]["url"] = json!(format!("https://{host_name}.googleapis.com/mcp/v1"));
        assert!(
            field(&project(host(vec![], vec![custom]), json!({}))),
            "{host_name}"
        );
    }
}

#[test]
fn an_app_that_only_looks_like_google_does_not_ask() {
    for url in [
        "https://gmailmcp.googleapis.com.example.test/mcp",
        "https://example.test/gmailmcp.googleapis.com",
        "https://other.googleapis.com/mcp",
        "https://notgmailmcp.googleapis.com/mcp",
        "not an address",
    ] {
        let mut custom = connector("gmail", "connected", "healthy");
        custom["origin"] = json!("imported_url");
        custom["catalogPresetId"] = Value::Null;
        custom["spec"]["url"] = json!(url);
        let projection = project(host(vec![], vec![custom]), json!({}));
        assert!(
            !only(&projection).requires_google_ai_transfer_consent,
            "{url}"
        );
    }
}

fn google_policy(state: Value) -> ConnectAppItem {
    let mut snapshot = host(vec![entry("gmail")], vec![]);
    snapshot["googleAiTransfer"] = state;
    only(&project(snapshot, json!({}))).clone()
}

#[test]
fn an_unclear_google_policy_is_never_looser_than_the_personal_plan_rule() {
    let personal = GoogleAiTransferPolicy::PersonalPlanConfirm;
    for state in [
        Value::Null,
        json!("commercial_or_api_confirm"),
        json!({}),
        json!({ "policy": "none", "providerId": "p", "planTier": "t" }),
        json!({ "policy": "LOCAL_ONLY", "providerId": "p", "planTier": "t" }),
        json!({ "policy": "local_only", "planTier": "t" }),
        json!({ "policy": "commercial_or_api_confirm", "providerId": "p", "planTier": " " }),
        json!({ "policy": "commercial_or_api_confirm", "fingerprint": "fp" }),
    ] {
        let item = google_policy(state.clone());
        assert_eq!(item.google_ai_transfer_policy, personal, "{state}");
        assert!(item.requires_google_ai_transfer_consent);
    }
}

#[test]
fn a_statement_about_a_paid_key_never_lifts_the_block_by_itself() {
    let item = google_policy(json!({
        "policy": "free_gemini_blocked", "paidGeminiKeyAttested": true, "canAttestPaidGeminiKey": "true",
    }));
    assert_eq!(
        item.google_ai_transfer_policy,
        GoogleAiTransferPolicy::FreeGeminiBlocked
    );
    assert!(item.paid_gemini_key_attested);
    assert!(
        !item.can_attest_paid_gemini_key,
        "only true offers the statement"
    );
}

#[test]
fn a_reason_that_is_not_a_code_is_dropped() {
    for reason in ["Some text for people", &"a".repeat(65)] {
        let item = google_policy(json!({ "policy": "free_gemini_blocked", "reason": reason }));
        assert_eq!(item.google_ai_transfer_reason, None);
    }
}

#[test]
fn an_app_closed_for_a_reason_this_version_does_not_know_offers_nothing() {
    let closed = with(entry("a"), "unavailableReason", json!("something_new"));
    let projection = project(host(vec![closed], vec![]), json!({}));
    assert_eq!(only(&projection).state_reason, Some(Reason::Unknown));
    assert!(only(&projection).allowed_actions.is_empty());
}

#[test]
fn every_reason_the_host_sends_reaches_the_app() {
    for reason in [
        "gemini_api_key_unverified_billing",
        "antigravity_personal_telemetry_unverified",
        "unverified_provider_training_policy",
        "gemini_key_not_ruled_out",
        "unknown_provider_or_plan",
    ] {
        let item = google_policy(json!({ "policy": "free_gemini_blocked", "reason": reason }));
        assert_eq!(item.google_ai_transfer_reason.as_deref(), Some(reason));
        assert_eq!(
            item.google_ai_transfer_policy,
            GoogleAiTransferPolicy::FreeGeminiBlocked
        );
    }
}

#[test]
fn a_connected_app_can_always_sign_in_again() {
    // The host keeps an expired session in its token store, so the record can still say connected.
    let mut record = connector("a", "connected", "healthy");
    assert_eq!(
        installed(record.clone()).allowed_actions,
        [
            Action::SignOut,
            Action::SignIn,
            Action::Disable,
            Action::Remove
        ]
    );
    record["spec"]["oauth_supported"] = json!(false);
    assert_eq!(
        installed(record).allowed_actions,
        [Action::Disable, Action::Remove]
    );
}

#[test]
fn a_wrong_client_id_can_be_replaced() {
    let mut google = with(entry("gmail"), "requiresAppRegistration", json!(true));
    let record = connector("gmail", "needs_auth", "needs_auth");
    let mut snapshot = host(vec![google.clone()], vec![record.clone()]);
    snapshot["ownClientIds"] = json!(["gmail"]);
    let projection = project(snapshot.clone(), json!({}));
    assert_eq!(
        only(&projection).allowed_actions,
        [
            Action::SignIn,
            Action::ChangeClient,
            Action::Disable,
            Action::Remove
        ]
    );
    google["managedOauthClient"] = json!(true);
    snapshot["catalog"] = json!([google]);
    let projection = project(snapshot, json!({}));
    assert!(
        !only(&projection)
            .allowed_actions
            .contains(&Action::ChangeClient)
    );
}

#[test]
fn an_unreadable_google_rule_is_as_strict_as_the_strictest_one_known() {
    let blocked = json!({ "policy": "free_gemini_blocked" });
    let local = json!({ "policy": "local_only", "providerId": "p", "planTier": "t" });
    for (machine, per_bot, expected) in [
        (
            &local,
            json!(["not a map"]),
            GoogleAiTransferPolicy::PersonalPlanConfirm,
        ),
        (
            &blocked,
            json!("not a map"),
            GoogleAiTransferPolicy::FreeGeminiBlocked,
        ),
        (
            &local,
            json!({ "bot": 7 }),
            GoogleAiTransferPolicy::PersonalPlanConfirm,
        ),
        (
            &blocked,
            json!({ "bot": 7 }),
            GoogleAiTransferPolicy::FreeGeminiBlocked,
        ),
        (
            &blocked,
            json!({ "bot": { "policy": "local_only", "canAttestPaidGeminiKey": true } }),
            GoogleAiTransferPolicy::FreeGeminiBlocked,
        ),
        (&local, Value::Null, GoogleAiTransferPolicy::LocalOnly),
        (
            &local,
            json!({ "other": 7 }),
            GoogleAiTransferPolicy::LocalOnly,
        ),
    ] {
        let mut snapshot = host(vec![entry("gmail")], vec![]);
        snapshot["googleAiTransfer"] = machine.clone();
        snapshot["googleAiTransferPerBot"] = per_bot.clone();
        let projection = project(snapshot, json!({ "botId": "bot" }));
        let item = only(&projection);
        assert_eq!(
            item.google_ai_transfer_policy, expected,
            "{machine} {per_bot}"
        );
        assert!(!item.can_attest_paid_gemini_key);
    }
}

#[test]
fn a_closed_app_stays_closed_whatever_the_app_reports() {
    for reason in [
        json!("not_released"),
        json!(true),
        json!({ "code": "later" }),
    ] {
        let closed = with(entry("a"), "unavailableReason", reason);
        let projection = project(
            host(vec![closed], vec![]),
            json!({ "localStates": { "app:a": "connecting" } }),
        );
        assert_eq!(only(&projection).state, State::NotConnected);
        assert!(only(&projection).allowed_actions.is_empty());
        assert!(
            projection
                .sections
                .iter()
                .all(|s| s.kind != ConnectAppsSectionKind::Recommended)
        );
    }
}

fn as_json(projection: &ConnectAppsProjection) -> Value {
    serde_json::to_value(projection).expect("serializes")
}

#[test]
fn unreadable_provider_rules_do_not_follow_a_looser_computer() {
    let local = json!({ "policy": "local_only", "providerId": "p", "planTier": "t" });
    for (map, expected) in [
        (json!([]), "personal_plan_confirm"),
        (json!("text"), "personal_plan_confirm"),
        (json!({}), "local_only"),
        (Value::Null, "local_only"),
    ] {
        let mut snapshot = host(vec![], vec![]);
        snapshot["googleAiTransfer"] = local.clone();
        snapshot["googleAiTransferPerProvider"] = map.clone();
        let projected = as_json(&project(snapshot, json!({})));
        assert_eq!(
            projected["googleAiTransferUnlistedProvider"]["policy"], expected,
            "{map}"
        );
    }
}

#[test]
fn a_declined_install_starts_again_from_the_catalog_entry() {
    let google = with(entry("gmail"), "requiresAppRegistration", json!(true));
    let mut record = with(
        connector("gmail", "disabled", "stopped"),
        "enabled",
        json!(false),
    );
    record["spec"]["oauth_supported"] = json!(false);
    let mut snapshot = host(vec![google], vec![record]);
    let projection = project(snapshot.clone(), json!({}));
    assert_eq!(only(&projection).allowed_actions, [Action::SetUpClient]);

    snapshot["ownClientIds"] = json!(["gmail"]);
    let projected = as_json(&project(snapshot, json!({})));
    assert_eq!(
        projected["items"][0]["allowedActions"],
        json!(["connect", "change_client"])
    );
    assert_eq!(projected["items"][0]["setup"], Value::Null);
    assert_eq!(projected["items"][0]["clientChange"]["installFirst"], true);
}

#[test]
fn the_approval_that_expires_last_is_offered() {
    let mut snapshot = host(vec![entry("a")], vec![]);
    let preview = |id: &str, expires: i64| {
        json!({
            "kind": "install_preview", "approvalId": id, "approvalHash": "h", "connectorId": "a",
            "expiresAtMs": expires,
        })
    };
    for order in [
        [preview("z", 1), preview("b", 3), preview("y", 2)],
        [preview("b", 3), preview("z", 1), preview("y", 2)],
    ] {
        snapshot["pendingApprovals"] = json!(order);
        let projected = as_json(&project(snapshot.clone(), json!({})));
        let approval = &projected["items"][0]["approval"];
        assert_eq!(approval["approvalId"], "b");
        assert_eq!(approval["expiresAtMs"], 3);
    }
}

#[test]
fn an_installed_app_that_is_closed_never_offers_a_way_in() {
    let account = |id: &str, out: bool| json!({ "id": id, "needsSignIn": out });
    for (onboarding, health, accounts, state, actions) in [
        (
            "needs_auth",
            "degraded",
            json!([account("default", false)]),
            State::Failed,
            vec![Action::ManageOnComputer, Action::SignOut],
        ),
        (
            "expired",
            "needs_auth",
            json!([]),
            State::NotConnected,
            vec![Action::ManageOnComputer],
        ),
        (
            "needs_auth",
            "needs_auth",
            json!([]),
            State::NotConnected,
            vec![Action::ManageOnComputer],
        ),
        (
            "connected",
            "healthy",
            json!([account("default", false), account("side", true)]),
            State::Connected,
            vec![Action::SignOut],
        ),
    ] {
        let closed = with(
            entry("a"),
            "unavailableReason",
            json!("needs_provider_approval"),
        );
        let record = with(connector("a", onboarding, health), "accounts", accounts);
        for local in [json!({}), json!({ "app:a": "connecting" })] {
            let projection = project(
                host(vec![closed.clone()], vec![record.clone()]),
                json!({ "localStates": local }),
            );
            let item = only(&projection);
            let mut expected = actions.clone();
            expected.extend([Action::Disable, Action::Remove]);
            assert_eq!(item.state, state, "{onboarding} {health}");
            assert_eq!(item.allowed_actions, expected, "{onboarding} {health}");
            assert!(!projection.show_reauth_dot, "nobody could clear the dot");
        }
    }
}

#[test]
fn a_block_this_version_does_not_know_stays_a_block() {
    let blocked = GoogleAiTransferPolicy::FreeGeminiBlocked;
    let unknown = json!({
        "policy": "enterprise_policy_blocked", "providerId": "p", "planTier": "t", "canAttestPaidGeminiKey": true,
    });
    let item = google_policy(unknown.clone());
    assert_eq!(item.google_ai_transfer_policy, blocked);
    assert!(item.requires_google_ai_transfer_consent);
    assert!(
        !item.can_attest_paid_gemini_key,
        "a paid Gemini key lifts only the block it is about"
    );

    // Bots, providers and entries that cannot be read follow the same rule.
    let local = json!({ "policy": "local_only", "providerId": "p", "planTier": "t" });
    let mut snapshot = host(vec![entry("gmail")], vec![]);
    snapshot["googleAiTransfer"] = local;
    snapshot["googleAiTransferPerBot"] = json!({ "bot": unknown.clone() });
    snapshot["googleAiTransferPerProvider"] = json!({ "live-voice:x": unknown.clone() });
    let projection = project(snapshot.clone(), json!({ "botId": "bot" }));
    assert_eq!(only(&projection).google_ai_transfer_policy, blocked);
    assert_eq!(
        projection.google_ai_transfer_per_provider["live-voice:x"].policy,
        blocked
    );

    snapshot["googleAiTransfer"] = unknown;
    snapshot["googleAiTransferPerBot"] = json!({ "bot": 7 });
    let projection = project(snapshot, json!({ "botId": "bot" }));
    assert_eq!(only(&projection).google_ai_transfer_policy, blocked);
}

#[test]
fn every_bot_rule_is_returned_whatever_bot_the_query_names() {
    let mut snapshot = host(vec![entry("gmail")], vec![]);
    snapshot["googleAiTransfer"] =
        json!({ "policy": "local_only", "providerId": "p", "planTier": "t" });
    snapshot["googleAiTransferPerBot"] = json!({
        "a": { "policy": "free_gemini_blocked", "reason": "gemini_key_not_ruled_out" },
        "b": { "policy": "commercial_or_api_confirm", "providerId": "p", "planTier": "t" },
        "c": 7,
    });
    let policies = |projected: &Value| {
        let of = |id: &str| projected["googleAiTransferPerBot"][id]["policy"].clone();
        [of("a"), of("b"), of("c")]
    };
    for (query, own) in [
        (json!({}), "local_only"),
        (json!({ "botId": "a" }), "free_gemini_blocked"),
        (json!({ "botId": "b" }), "commercial_or_api_confirm"),
        (json!({ "botId": "z" }), "local_only"),
    ] {
        let projected = as_json(&project(snapshot.clone(), query.clone()));
        assert_eq!(projected["googleAiTransfer"]["policy"], own, "{query}");
        assert_eq!(
            policies(&projected),
            [
                "free_gemini_blocked",
                "commercial_or_api_confirm",
                "personal_plan_confirm"
            ],
            "{query}"
        );
        assert_eq!(
            projected["googleAiTransferUnlistedBot"]["policy"], "local_only",
            "{query}"
        );
    }

    // Bot rules that cannot be read hold for every bot, so a client must not read the empty map as the computer's rule.
    snapshot["googleAiTransferPerBot"] = json!(["not a map"]);
    let projected = as_json(&project(snapshot, json!({})));
    assert_eq!(projected["googleAiTransferPerBot"], json!({}));
    assert_eq!(projected["googleAiTransfer"]["policy"], "local_only");
    assert_eq!(
        projected["googleAiTransferUnlistedBot"]["policy"],
        "personal_plan_confirm"
    );
}

#[test]
fn an_account_keeps_the_email_the_host_sends() {
    let mut record = connector("a", "connected", "healthy");
    record["accounts"] = json!([
        { "id": "default", "label": "default", "displayEmail": " minji@example.com ", "email": "raw@example.com" },
        { "id": "b", "label": "Work", "email": "b@example.com" },
        { "id": "c", "displayEmail": " ", "email": "c@example.com" },
        { "id": "d", "displayEmail": null, "email": 7 },
        { "id": "e" },
    ]);
    let projected = as_json(&project(host(vec![entry("a")], vec![record]), json!({})));
    let emails: Vec<&Value> = projected["items"][0]["accounts"]
        .as_array()
        .expect("accounts")
        .iter()
        .map(|account| {
            account
                .get("displayEmail")
                .expect("the key is always there")
        })
        .collect();
    assert_eq!(
        emails,
        [
            &json!("minji@example.com"),
            &json!("b@example.com"),
            &json!("c@example.com"),
            &Value::Null,
            &Value::Null,
        ]
    );
}

/// The rule in "signedOutAccountRule" of the shared fixture, for an app a person can sign in to.
#[test]
fn one_signed_out_account_asks_for_a_sign_in_and_does_not_end_the_connection() {
    let account = |id: &str, default: bool, out: bool| json!({ "id": id, "isDefault": default, "needsSignIn": out });
    for (accounts, state, reason, needs_reauth, connected) in [
        (
            json!([account("a", true, false)]),
            State::Connected,
            None,
            false,
            1,
        ),
        (
            json!([account("a", true, false), account("b", false, true)]),
            State::Connected,
            None,
            true,
            1,
        ),
        (
            json!([account("a", true, true), account("b", false, false)]),
            State::Connected,
            None,
            true,
            1,
        ),
        (
            json!([account("a", true, true), account("b", false, true)]),
            State::NeedsReauth,
            Some(Reason::SignedOut),
            true,
            0,
        ),
    ] {
        let mut record = with(
            connector("a", "connected", "healthy"),
            "accounts",
            accounts.clone(),
        );
        record["consentedSurfaceHash"] = json!("hash");
        let projection = project(host(vec![entry("a")], vec![record.clone()]), json!({}));
        let item = only(&projection);
        assert_eq!(
            (item.state, item.state_reason),
            (state, reason),
            "{accounts}"
        );
        assert_eq!(item.needs_reauth, needs_reauth, "{accounts}");
        assert_eq!(projection.connected_count, connected, "{accounts}");
        assert_eq!(projection.needs_reauth_count, usize::from(needs_reauth));
        assert_eq!(projection.show_reauth_dot, needs_reauth);
        assert_eq!(
            item.allowed_actions.first(),
            Some(if needs_reauth {
                &Action::SignIn
            } else {
                &Action::SignOut
            }),
            "{accounts}"
        );

        // Without a sign-in nobody could clear the dot.
        record["spec"]["oauth_supported"] = json!(false);
        let projection = project(host(vec![entry("a")], vec![record]), json!({}));
        assert_eq!(only(&projection).state, State::Connected, "{accounts}");
        assert!(!projection.show_reauth_dot, "{accounts}");
    }
}

/// The second half of that rule: an app that does not work keeps its own state.
#[test]
fn a_signed_out_account_does_not_replace_another_state() {
    let accounts = json!([{ "id": "a", "needsSignIn": false }, { "id": "b", "needsSignIn": true }]);
    for (onboarding, health, enabled, state, reason, needs_reauth, first) in [
        (
            "connected",
            "healthy",
            false,
            State::NotConnected,
            Some(Reason::TurnedOff),
            true,
            Action::Enable,
        ),
        (
            "connected",
            "degraded",
            true,
            State::Failed,
            Some(Reason::CheckFailed),
            true,
            Action::SignIn,
        ),
        (
            "needs_reconsent",
            "needs_reconsent",
            true,
            State::NeedsReconsent,
            None,
            true,
            Action::ReviewConsent,
        ),
        (
            "expired",
            "needs_auth",
            true,
            State::NeedsReauth,
            Some(Reason::SessionExpired),
            true,
            Action::SignIn,
        ),
        (
            "verifying",
            "healthy",
            true,
            State::Connecting,
            Some(Reason::Verifying),
            false,
            Action::Disable,
        ),
        (
            "pending_approval",
            "stopped",
            false,
            State::PendingApproval,
            None,
            false,
            Action::ManageOnComputer,
        ),
        (
            "failed",
            "refused",
            false,
            State::Failed,
            Some(Reason::InstallFailed),
            false,
            Action::Connect,
        ),
        (
            "disabled",
            "stopped",
            false,
            State::NotConnected,
            Some(Reason::InstallDeclined),
            false,
            Action::Connect,
        ),
    ] {
        let mut record = with(
            connector("a", onboarding, health),
            "accounts",
            accounts.clone(),
        );
        record["enabled"] = json!(enabled);
        let projection = project(host(vec![entry("a")], vec![record]), json!({}));
        let item = only(&projection);
        let name = format!("{onboarding} {health} {enabled}");
        assert_eq!((item.state, item.state_reason), (state, reason), "{name}");
        assert_eq!(item.needs_reauth, needs_reauth, "{name}");
        assert_eq!(item.allowed_actions.first(), Some(&first), "{name}");
        assert_eq!(projection.connected_count, 0, "{name}");
    }
}

#[test]
fn an_app_with_every_account_signed_out_asks_for_a_sign_in_first() {
    let accounts = json!([{ "id": "a", "needsSignIn": true }, { "id": "b", "needsSignIn": true }]);
    for (onboarding, health, enabled, first) in [
        ("connected", "healthy", false, Action::Enable),
        ("connected", "degraded", true, Action::SignIn),
        ("needs_reconsent", "needs_reconsent", true, Action::SignIn),
    ] {
        for (worked_before, state, reason) in [
            (true, State::NeedsReauth, Reason::SignedOut),
            (false, State::NotConnected, Reason::SignInRequired),
        ] {
            let mut record = with(
                connector("a", onboarding, health),
                "accounts",
                accounts.clone(),
            );
            record["enabled"] = json!(enabled);
            if worked_before {
                record["consentedSurfaceHash"] = json!("hash");
            }
            let snapshot = host(vec![entry("a")], vec![record]);
            let projection = project(snapshot.clone(), json!({}));
            let item = only(&projection);
            let name = format!("{onboarding} {health} {enabled} {worked_before}");
            assert_eq!(
                (item.state, item.state_reason),
                (state, Some(reason)),
                "{name}"
            );
            assert!(item.needs_reauth, "{name}");
            assert_eq!(item.allowed_actions.first(), Some(&first), "{name}");

            // The account stays signed out until the host says otherwise, so the dot stays on while a person signs in.
            let signing_in = project(
                snapshot,
                json!({ "localStates": { "app:a": "connecting" } }),
            );
            assert_eq!(only(&signing_in).state, State::Connecting, "{name}");
            assert!(only(&signing_in).needs_reauth, "{name}");
        }
    }
}

#[test]
fn a_failed_app_nobody_can_sign_in_to_does_not_ask_for_a_sign_in() {
    let accounts = json!([{ "id": "a", "needsSignIn": false }, { "id": "b", "needsSignIn": true }]);
    for (health, enabled) in [("degraded", true), ("healthy", false)] {
        let mut record = with(
            connector("a", "connected", health),
            "accounts",
            accounts.clone(),
        );
        record["enabled"] = json!(enabled);
        let closed = with(entry("a"), "unavailableReason", json!("not_released"));
        let projection = project(host(vec![closed], vec![record.clone()]), json!({}));
        assert!(!only(&projection).needs_reauth, "closed {health} {enabled}");
        record["spec"]["oauth_supported"] = json!(false);
        let projection = project(host(vec![entry("a")], vec![record]), json!({}));
        assert!(
            !only(&projection).needs_reauth,
            "no sign-in {health} {enabled}"
        );
    }
}
