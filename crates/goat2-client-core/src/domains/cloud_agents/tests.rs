//! The expected values are written by hand. The shared file `tests/fixtures/cloud-agents.json` is replayed in `tests/cloud_agents_golden.rs`.

use goat2_contracts::CloudAgentRequest;
use serde_json::{Value, json};

use super::*;

fn session(lifecycle: &str) -> Value {
    json!({ "id": "s-1", "providerId": "devinCloud", "providerInstanceId": "devin-2", "sessionId": "p-1",
        "lifecycle": lifecycle, "createdAt": "2026-12-24T00:00:00Z", "updatedAt": "2026-12-24T00:05:00Z" })
}

fn overview(available: bool, can: bool) -> String {
    let capabilities = json!({ "operatingSystems": ["linux"], "vmPresets": [], "models": [], "githubAccess": "provider_app",
        "steer": can, "sleep": can, "keepAwake": can, "spendingLimit": can, "resourceSamples": can });
    json!({ "kind": "overview", "providers": [{ "providerId": "devinCloud", "available": available,
        "capabilities": capabilities, "accounts": [{ "providerInstanceId": "devin-2", "displayName": "Work", "state": "ready" }] }] })
    .to_string()
}

fn view(state: Value, overview: &str) -> CloudSessionView {
    let answer = json!({ "kind": "session", "session": state }).to_string();
    let mut shown = project_cloud_agents(&answer, overview).expect("projects");
    assert_eq!(shown.sessions.len(), 1);
    shown.sessions.remove(0)
}

fn offered(view: &CloudSessionView) -> Vec<CloudSessionAction> {
    (view.actions.iter())
        .filter(|action| action.available)
        .map(|action| action.action)
        .collect()
}

fn reason(view: &CloudSessionView, action: CloudSessionAction) -> Option<CloudActionReason> {
    let found = view.actions.iter().find(|shown| shown.action == action);
    found.expect("every action is listed").reason
}

#[test]
fn every_lifecycle_has_its_badge_and_its_actions() {
    use CloudBadgeTone as T;
    use CloudSessionAction as A;
    let resting: &[A] = &[A::Sleep, A::KeepAwake, A::Stop];
    let table: [(&str, &str, T, &[A]); 11] = [
        ("submitting", "submitting", T::Working, &[A::Stop]),
        ("booting", "booting", T::Working, &[A::Stop]),
        ("running", "running", T::Working, resting),
        ("waiting_input", "waiting_input", T::NeedsYou, resting),
        (
            "budget_paused",
            "budget_paused",
            T::NeedsYou,
            &[A::RaiseBudget, A::Sleep, A::KeepAwake, A::Stop],
        ),
        ("pr_ready", "pr_ready", T::Done, resting),
        ("sleeping", "sleeping", T::Quiet, &[A::Wake, A::Stop]),
        ("expired", "expired", T::Quiet, &[]),
        ("failed", "failed", T::Failed, &[]),
        ("unknown", "unconfirmed", T::NeedsYou, &[A::Stop]),
        ("hibernating", "unrecognized", T::Quiet, &[A::Stop]),
    ];
    for (lifecycle, key, tone, actions) in table {
        let shown = view(session(lifecycle), &overview(true, true));
        assert_eq!(
            (shown.badge.key, shown.badge.tone),
            (key, tone),
            "{lifecycle}"
        );
        assert_eq!(offered(&shown), actions, "{lifecycle}");
        assert_eq!(shown.actions.len(), CloudSessionAction::ALL.len());
        for action in &shown.actions {
            assert_eq!(action.available, action.reason.is_none(), "{lifecycle}");
        }
    }
}

#[test]
fn nothing_is_offered_without_an_id_or_an_available_provider() {
    let mut unsent = session("unknown");
    unsent.as_object_mut().unwrap().remove("sessionId");
    let shown = view(unsent, &overview(true, true));
    assert!(offered(&shown).is_empty());
    assert_eq!(
        reason(&shown, CloudSessionAction::Stop),
        Some(CloudActionReason::NotConfirmed)
    );
    assert_eq!(shown.notice, Some(CloudSessionNotice::CheckProvider));
    for missing in [String::new(), overview(false, true)] {
        let shown = view(session("running"), &missing);
        assert!(offered(&shown).is_empty());
        assert_eq!(shown.notice, Some(CloudSessionNotice::ProviderUnavailable));
    }
}

#[test]
fn a_provider_without_a_step_does_not_offer_it() {
    let shown = view(session("sleeping"), &overview(true, false));
    assert_eq!(offered(&shown), [CloudSessionAction::Stop]);
    let wake = reason(&shown, CloudSessionAction::Wake);
    assert_eq!(wake, Some(CloudActionReason::NotSupported));
}

#[test]
fn keep_awake_offers_its_reverse() {
    let mut state = session("running");
    state["keepAwake"] = json!(true);
    let shown = view(state, &overview(true, true));
    let expected = [
        CloudSessionAction::Sleep,
        CloudSessionAction::CancelKeepAwake,
        CloudSessionAction::Stop,
    ];
    assert_eq!(offered(&shown), expected);
}

#[test]
fn steps_that_cost_money_or_end_a_session_ask_first() {
    let shown = view(session("running"), &overview(true, true));
    for action in &shown.actions {
        let expected = match action.action {
            CloudSessionAction::Wake
            | CloudSessionAction::RaiseBudget
            | CloudSessionAction::KeepAwake => Some(CloudActionConfirm::CostsMoney),
            CloudSessionAction::Stop => Some(CloudActionConfirm::EndsSession),
            CloudSessionAction::Sleep | CloudSessionAction::CancelKeepAwake => None,
        };
        assert_eq!(action.confirm, expected, "{:?}", action.action);
    }
}

#[test]
fn only_plain_https_pages_can_be_opened() {
    for (url, opens) in [
        ("https://app.devin.ai/sessions/p-1", true),
        ("http://app.devin.ai/sessions/p-1", false),
        ("https://user:pass@app.devin.ai/", false),
        ("javascript:alert(1)", false),
        ("goat2://thread/1", false),
    ] {
        let mut state = session("running");
        state["url"] = json!(url);
        state["pullRequestUrl"] = json!(url);
        let shown = view(state, "");
        assert_eq!(shown.url.is_some(), opens, "{url}");
        assert_eq!(shown.pull_request_url.is_some(), opens, "{url}");
    }
}

fn request(step: Value) -> Result<Value, CloudAgentsError> {
    cloud_agent_request(&step.to_string()).map(|json| serde_json::from_str(&json).unwrap())
}

#[test]
fn a_step_that_wakes_is_refused_until_a_person_agreed() {
    let act = |action: &str| json!({ "kind": "act", "id": "s-1", "action": action });
    let mut raise = act("raise_budget");
    raise["maxCostCents"] = json!(900);
    for step in [act("wake"), raise] {
        assert_eq!(request(step.clone()), Err(CloudAgentsError::WouldWake));
        let mut refused = step.clone();
        refused["allowWake"] = json!(false);
        assert_eq!(request(refused), Err(CloudAgentsError::WouldWake));
        let mut agreed = step;
        agreed["allowWake"] = json!(true);
        assert_eq!(request(agreed).unwrap()["kind"], "control");
    }
}

#[test]
fn a_read_is_never_a_write() {
    let repos = json!([{ "remoteUrl": "https://github.com/acme/app.git" }]);
    for step in [
        json!({ "kind": "overview" }),
        json!({ "kind": "list" }),
        json!({ "kind": "list", "cursor": "next" }),
        json!({ "kind": "open", "id": "s-1", "refresh": true }),
        json!({ "kind": "preflight", "input": { "providerId": "devinCloud", "repos": repos } }),
    ] {
        let built: CloudAgentRequest = serde_json::from_value(request(step).unwrap()).unwrap();
        assert!(!built.needs_operate(), "{built:?}");
    }
}

#[test]
fn a_step_with_a_wrong_value_is_refused_without_repeating_it() {
    for step in [
        json!({ "kind": "list", "allowWake": true }),
        json!({ "kind": "open", "id": " " }),
        json!({ "kind": "open", "id": "planted".repeat(40) }),
        json!({ "kind": "act", "id": "s-1", "action": "planted" }),
        json!({ "kind": "act", "id": "s-1", "action": "stop", "maxCostCents": 5 }),
        json!({ "kind": "act", "id": "s-1", "action": "raise_budget", "allowWake": true }),
        json!({ "kind": "act", "id": "s-1", "action": "raise_budget", "allowWake": true, "maxCostCents": 0 }),
        json!({ "kind": "preflight", "input": { "providerId": "devinCloud", "repos": [] } }),
    ] {
        let error = request(step.clone()).unwrap_err();
        assert_eq!(error.code(), "invalid_request", "{step}");
        assert!(!error.to_string().contains("planted"), "{error}");
    }
}

#[test]
fn an_answer_that_cannot_be_read_is_an_error() {
    let long = " ".repeat(MAX_INPUT_BYTES + 1);
    let other = json!({ "kind": "preflightInvalidated", "accounts": 1 }).to_string();
    for answer in ["", "{", "[]", other.as_str(), long.as_str()] {
        assert_eq!(
            project_cloud_agents(answer, "").unwrap_err().code(),
            "invalid_result"
        );
        assert_eq!(
            project_cloud_preflight(answer).unwrap_err().code(),
            "invalid_result"
        );
    }
    let sessions = json!({ "kind": "sessions", "sessions": [] }).to_string();
    assert_eq!(
        project_cloud_agents(&sessions, &other).unwrap_err().code(),
        "invalid_result"
    );
}

fn preflight(access: &[&str], alternatives: Value) -> CloudPreflightView {
    let repos: Vec<_> = (access.iter())
        .map(|access| json!({ "repository": "github.com/acme/app", "access": access, "visibility": "private" }))
        .collect();
    let answer = json!({ "kind": "preflight", "preflight": { "providerId": "devinCloud", "providerInstanceId": "devin-2",
        "repoVisibility": "private", "repoResults": repos, "suggestedAlternatives": alternatives,
        "checkedAt": "2026-12-24T00:00:00Z", "cached": false } });
    project_cloud_preflight(&answer.to_string()).expect("projects")
}

#[test]
fn a_preflight_is_ready_only_when_every_repository_is_reachable() {
    use CloudPreflightState as S;
    for (access, state, reachable) in [
        (&["accessible", "accessible"][..], S::Ready, 2),
        (&["accessible", "reauth_or_install_needed"], S::Blocked, 1),
        (&["accessible", "sso_authorization_required"], S::Blocked, 1),
        (&["org_mismatch_or_restricted"], S::Blocked, 0),
        (&["no_github_remote"], S::Blocked, 0),
        (&["branch_not_on_remote"], S::Blocked, 0),
        (&["scratch_only"], S::Blocked, 0),
        (&["accessible", "unknown_unverified"], S::Unverified, 1),
        (&["a_newer_answer"], S::Unverified, 0),
        (&["unknown_unverified", "no_github_remote"], S::Blocked, 0),
        (&[], S::Unverified, 0),
    ] {
        let shown = preflight(access, json!([]));
        assert_eq!(
            (shown.state, shown.reachable),
            (state, reachable),
            "{access:?}"
        );
    }
    assert_eq!(
        preflight(&["a_newer_answer"], json!([])).repos[0].access,
        "unrecognized"
    );
}

#[test]
fn another_account_is_named_only_when_it_helps() {
    let other = |covers: bool, provider: &str| {
        json!([{ "providerId": provider, "providerInstanceId": "devin-3",
        "coversAll": covers, "missingRepos": [] }])
    };
    let blocked = &["reauth_or_install_needed"];
    let named = preflight(blocked, other(true, "devinCloud")).use_instead;
    assert_eq!(named.as_deref(), Some("devin-3"));
    assert_eq!(
        preflight(blocked, other(false, "devinCloud")).use_instead,
        None
    );
    assert_eq!(
        preflight(blocked, other(true, "codexCloud")).use_instead,
        None
    );
    assert_eq!(
        preflight(&["accessible"], other(true, "devinCloud")).use_instead,
        None
    );
}

#[test]
fn only_a_true_flag_means_the_machine_runs_cloud_agents() {
    for (status, runs) in [
        (r#"{"type":"host_status","cloudAgents":true}"#, true),
        (r#"{"cloudAgents":false}"#, false),
        (r#"{"cloudAgents":"true"}"#, false),
        (r#"{"cloudAgents":1}"#, false),
        ("{}", false),
        ("{", false),
    ] {
        assert_eq!(cloud_agents_available(status), runs, "{status}");
    }
}
