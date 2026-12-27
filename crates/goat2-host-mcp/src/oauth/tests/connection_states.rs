//! What a person sees after a sign-in: declined, expired, renewed and named.

use goat2_contracts::ConnectorPlacement;
use goat2_contracts::{ConnectorHealthStatus, ConnectorOnboardingState};
use goat2_host_ports::connectors::ConnectorService;

use super::*;
use crate::oauth::McpOAuthChallenge;

/// An installed connector for the fake server.
fn connector(e: &Env) -> Arc<ConnectorService> {
    let svc = ConnectorService::open(e.dir.path()).unwrap();
    let mut rec = svc
        .install_from_catalog_human("notion", ConnectorPlacement::RemoteUrl)
        .unwrap();
    rec.id = "fake".to_owned();
    rec.catalog_preset_id = None;
    svc.registry.upsert(rec).unwrap();
    e.broker.set_connectors_service(svc.clone());
    svc
}

fn allow(svc: &ConnectorService) {
    let hash = svc.registry.get("fake").unwrap().surface_hash;
    svc.registry.record_human_reconsent("fake", &hash).unwrap();
    svc.mark_cached_tools_consented("fake", &hash);
}

#[tokio::test]
async fn a_declined_sign_in_is_told_apart_from_never_signed_in_until_the_next_try() {
    let e = env().await;
    let error = || e.broker.status().connections[0].error;
    assert_eq!(error(), None);
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let mut declined = browser(&started.authorization_url).await;
    declined.code = None;
    declined.error = Some("access_denied".into());
    e.broker.complete_login(declined).await.unwrap_err();
    assert_eq!(state_of(&e), McpOAuthState::SignedOut);
    assert_eq!(error(), Some(McpOAuthErrorCode::AccessDenied));

    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    assert_eq!(state_of(&e), McpOAuthState::Pending);
    assert_eq!(error(), None);
    let cb = browser(&started.authorization_url).await;
    e.broker.complete_login(cb).await.unwrap();
    assert_eq!(state_of(&e), McpOAuthState::Connected);
    assert_eq!(error(), None);
}

#[tokio::test]
async fn an_expired_session_reaches_the_connector_and_a_new_sign_in_clears_it() {
    let e = env().await;
    let svc = connector(&e);
    signed_in(&e).await;
    let rec = svc.registry.get("fake").unwrap();
    assert_eq!(
        rec.onboarding_state,
        ConnectorOnboardingState::NeedsReconsent
    );
    assert!(
        svc.review_tools()["fake"]
            .iter()
            .any(|t| t.tool_name == "list_messages")
    );
    assert!(svc.connector_tools().is_empty());
    // The phone apps read plain names. The kind of each tool is beside them.
    let snapshot = svc.snapshot("m".into(), true, None);
    let details = &snapshot.review_tool_details["fake"];
    let names: Vec<_> = details.iter().map(|t| t.tool_name.clone()).collect();
    assert_eq!(snapshot.review_tools["fake"], names);
    allow(&svc);
    assert!(svc.review_tools().is_empty());

    e.fake.refresh_refused.store(true, Ordering::SeqCst);
    let token = e.fake.valid_access.lock().unwrap().clone();
    e.broker.refresh("fake", &token).await.unwrap_err();
    let rec = svc.registry.get("fake").unwrap();
    assert_eq!(rec.onboarding_state, ConnectorOnboardingState::Expired);
    assert_eq!(rec.health, ConnectorHealthStatus::NeedsAuth);
    assert!(rec.accounts.iter().all(|a| a.needs_sign_in));
    assert_eq!(svc.health.status("fake"), ConnectorHealthStatus::NeedsAuth);

    // The person already allowed this tool list, so signing in again is all it takes.
    e.fake.refresh_refused.store(false, Ordering::SeqCst);
    signed_in(&e).await;
    let rec = svc.registry.get("fake").unwrap();
    assert_eq!(rec.onboarding_state, ConnectorOnboardingState::Connected);
    assert_eq!(rec.health, ConnectorHealthStatus::Healthy);
    assert!(rec.accounts.iter().all(|a| !a.needs_sign_in));
    assert_eq!(svc.health.status("fake"), ConnectorHealthStatus::Healthy);
}

#[tokio::test]
async fn the_connector_account_is_named_after_who_signed_in() {
    let e = env().await;
    let svc = connector(&e);
    signed_in(&e).await;
    assert_eq!(
        svc.registry.get("fake").unwrap().accounts[0].label,
        "default"
    );
    *e.fake.workspace.lock().unwrap() = Some("Acme".into());
    signed_in(&e).await;
    assert_eq!(svc.registry.get("fake").unwrap().accounts[0].label, "Acme");
    let conn = e.broker.status().connections[0].clone();
    assert_eq!(conn.account_label.as_deref(), Some("Acme"));

    // Another account in the same slot is named for what it is.
    *e.fake.workspace.lock().unwrap() = Some("Other".into());
    signed_in(&e).await;
    assert_eq!(svc.registry.get("fake").unwrap().accounts[0].label, "Other");
}

#[tokio::test]
async fn a_slot_the_person_named_keeps_its_name() {
    let e = env().await;
    let svc = connector(&e);
    svc.mark_oauth_account_authenticated("fake", Some("work"), Some("Work"), Some("a@acme.dev"))
        .unwrap();
    svc.mark_oauth_account_authenticated("fake", Some("work"), None, Some("b@acme.dev"))
        .unwrap();
    svc.mark_oauth_account_authenticated("fake", Some("extra"), None, Some("a@acme.dev"))
        .unwrap();
    svc.mark_oauth_account_authenticated("fake", Some("extra"), None, Some("b@acme.dev"))
        .unwrap();
    let labels: Vec<String> = svc
        .registry
        .get("fake")
        .unwrap()
        .accounts
        .into_iter()
        .map(|a| a.label)
        .collect();
    assert_eq!(labels, ["Work", "b@acme.dev"]);
}

#[tokio::test]
async fn an_expired_app_can_be_disconnected_and_a_silent_one_is_not_sent_to_sign_in_again() {
    let e = env().await;
    let svc = connector(&e);
    signed_in(&e).await;
    allow(&svc);
    svc.mark_oauth_session_expired("fake", None).unwrap();
    svc.mark_oauth_signed_out("fake", None).unwrap();
    let rec = svc.registry.get("fake").unwrap();
    assert_eq!(rec.onboarding_state, ConnectorOnboardingState::NeedsAuth);

    signed_in(&e).await;
    svc.mark_oauth_session_expired("fake", None).unwrap();
    svc.mark_oauth_account_authenticated("fake", None, None, None)
        .unwrap();
    svc.mark_verification_degraded("fake", "no answer").unwrap();
    let rec = svc.registry.get("fake").unwrap();
    assert_eq!(rec.onboarding_state, ConnectorOnboardingState::NeedsAuth);
    assert_eq!(rec.health, ConnectorHealthStatus::Degraded);
}

#[tokio::test]
async fn a_saved_client_is_reported_without_its_value() {
    let e = env().await;
    let slot = "connector-vault-gmail-oauth_client_id";
    assert!(!e.broker.has_sealed_connector_secret(slot));
    e.broker
        .save_sealed_connector_secret(slot, b"client-1")
        .unwrap();
    assert!(e.broker.has_sealed_connector_secret(slot));
    assert!(
        !e.broker
            .has_sealed_connector_secret("connector-vault-gmail2-oauth_client_id")
    );
}

#[tokio::test]
async fn a_pinned_app_asks_for_its_own_scopes_and_never_for_everything_advertised() {
    let e = env().await;
    let svc = connector(&e);
    let scopes_asked = |url: &str| -> Vec<String> {
        url::Url::parse(url)
            .unwrap()
            .query_pairs()
            .find(|(key, _)| key == "scope")
            .map(|(_, value)| value.split(' ').map(str::to_owned).collect())
            .unwrap_or_default()
    };
    // An app without a pinned choice asks for what the server advertises.
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    assert_eq!(scopes_asked(&started.authorization_url), ["mcp:read"]);

    let mut rec = svc.registry.get("fake").unwrap();
    rec.catalog_preset_id = Some("google-calendar".into());
    svc.registry.upsert(rec).unwrap();
    // Neither an earlier wider grant nor a demand in the middle of a tool call widens it.
    signed_in(&e).await;
    e.broker.record_challenge(
        "fake",
        None,
        &format!("{}/mcp", base(&e.fake)),
        McpOAuthChallenge {
            error: Some("insufficient_scope".into()),
            error_description: None,
            resource_metadata: None,
            scopes: vec!["https://www.googleapis.com/auth/calendar".into()],
            realm: None,
            rejected_resource_metadata: false,
        },
    );
    assert!(e.broker.pending_challenge("fake", None).is_some());
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    assert_eq!(
        scopes_asked(&started.authorization_url),
        [
            "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
            "https://www.googleapis.com/auth/calendar.events.freebusy",
            "https://www.googleapis.com/auth/calendar.events.readonly",
            "https://www.googleapis.com/auth/calendar.events",
        ]
    );

    // Nor does a caller that names scopes itself. It can only ask for less.
    let events = "https://www.googleapis.com/auth/calendar.events";
    let mut narrow = login("fake");
    narrow.scopes = Some(vec![
        events.into(),
        "https://www.googleapis.com/auth/calendar".into(),
    ]);
    let started = e.broker.begin_login(narrow, REDIRECT).await.unwrap();
    assert_eq!(scopes_asked(&started.authorization_url), [events]);
    let mut foreign = login("fake");
    foreign.scopes = Some(vec!["https://www.googleapis.com/auth/drive".into()]);
    assert_eq!(
        e.broker.begin_login(foreign, REDIRECT).await.unwrap_err(),
        McpOAuthErrorCode::InvalidRequest
    );
}
