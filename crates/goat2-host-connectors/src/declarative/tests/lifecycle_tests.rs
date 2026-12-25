use super::*;
use crate::catalog::starter_catalog;
use crate::declarative::builtin::{HOME_ASSISTANT, OUTLOOK, REST};
use crate::declarative::{DeclarativeError, Gate, TemplateConfig};
use crate::registry::RegistryError;
use goat2_contracts::{
    BotReadOnlyAllowRecord, ConnectorOnboardingState, ConnectorPlacement, ConnectorTier,
    ConnectorTierSpec, ToolApprovalTier,
};

#[tokio::test]
async fn an_import_is_shown_first_and_installs_only_what_was_shown() {
    let (_dir, service) = service();
    let bytes = package(&sample(PUBLIC));
    let preview = service.preview_package(&bytes, &nothing()).await.unwrap();
    assert!(
        service.registry.list().is_empty(),
        "a preview changes nothing"
    );
    assert_eq!(preview.host, "1.1.1.1");
    // The person sees the definition itself: nothing the requests hold is left out.
    assert_eq!(json!(preview.definition), json!(definition(sample(PUBLIC))));
    assert_eq!(preview.passed_gates.len(), 6);

    let mut other = sample(PUBLIC);
    other["description"] = json!("changed");
    let refused = service
        .install_package(&package(&other), &preview.package_sha256, &nothing())
        .await
        .unwrap_err();
    assert_eq!(
        (refused.gate, refused.code),
        (Gate::Commit, "package_not_reviewed")
    );

    let record = service
        .install_package(&bytes, &preview.package_sha256, &nothing())
        .await
        .unwrap();
    assert_eq!(record.tier, ConnectorTier::Tier2Declarative);
    assert_eq!(record.onboarding_state, ConnectorOnboardingState::NeedsAuth);
    assert_eq!(
        record.consented_surface_hash.as_ref(),
        Some(&record.surface_hash)
    );
    assert!(record.health_detail.unwrap().contains("api_key"));

    // Everything that is not a read starts with a person's approval.
    let tier = |tool| service.tool_tiers.tier_for("acme-tickets", tool);
    assert_eq!(tier("list_tickets"), None);
    assert_eq!(tier("create_ticket"), Some(ToolApprovalTier::NeedsApproval));
    assert_eq!(tier("remove_ticket"), Some(ToolApprovalTier::NeedsApproval));

    let connector = service
        .declarative_connector("acme-tickets")
        .unwrap()
        .unwrap();
    let connected = service
        .record_declarative_surface(&connector, None)
        .unwrap();
    assert_eq!(
        connected.onboarding_state,
        ConnectorOnboardingState::Connected
    );
}

#[tokio::test]
async fn gate_4_refuses_ids_and_names_that_belong_to_someone() {
    let (_dir, service) = service();
    let try_id = async |id: &str, name: &str, taken: &[&str]| {
        let mut value = sample(PUBLIC);
        value["id"] = json!(id);
        value["displayName"] = json!(name);
        let taken = taken.iter().map(|t| (*t).to_owned()).collect();
        service
            .preview_package(&package(&value), &taken)
            .await
            .map(drop)
            .map_err(|e| (e.gate, e.code))
    };
    for id in [
        "notion",
        "github",
        "miro",
        "microsoft-outlook",
        "home-assistant",
        "my-gmail",
        "google-tasks",
    ] {
        assert_eq!(
            try_id(id, "Acme", &[]).await,
            Err((Gate::Identity, "reserved_id")),
            "{id}"
        );
    }
    assert_eq!(
        try_id("acme", "gmail ", &[]).await,
        Err((Gate::Identity, "reserved_name"))
    );
    assert_eq!(
        try_id("acme", "Acme", &["acme"]).await,
        Err((Gate::Identity, "name_in_use"))
    );
    assert_eq!(try_id("acme", "Acme", &["other"]).await, Ok(()));

    install(&service, &sample(PUBLIC)).await.unwrap();
    let again = install(&service, &sample(PUBLIC)).await.unwrap_err();
    assert_eq!(
        (again.gate, again.code),
        (Gate::Identity, "already_installed")
    );
}

#[tokio::test]
async fn a_private_or_unknown_address_stops_the_import() {
    let (_dir, service) = service();
    for url in [
        "https://192.168.0.10",
        "https://[2002:7f00:1::1]",
        "https://[::ffff:10.0.0.1]",
    ] {
        let refused = service
            .preview_package(&package(&sample(url)), &nothing())
            .await
            .unwrap_err();
        assert_eq!(refused.gate, Gate::Endpoint, "{url}");
    }
}

/// A reused ID starts empty: another secret name, no approvals, no known tools.
#[tokio::test]
async fn a_reused_id_inherits_nothing() {
    let (_dir, service) = service();
    install(&service, &sample(PUBLIC)).await.unwrap();
    let first = service
        .declarative_connector("acme-tickets")
        .unwrap()
        .unwrap();
    service.record_declarative_surface(&first, None).unwrap();
    let key = service.vault_key("acme-tickets", "api_key").unwrap();
    let prefix = crate::declarative::store::vault_prefix("acme-tickets");
    assert!(key.starts_with(&prefix), "{key}");
    for other in ["acme", "acme-tickets-2"] {
        let other = crate::declarative::store::vault_prefix(other);
        assert!(!key.starts_with(&other) && !other.starts_with(&prefix));
    }
    service
        .standing_grants
        .add_grant("default", "acme-tickets", "create_ticket", "x", None, 0)
        .unwrap();
    service
        .set_tool_tier(
            "acme-tickets",
            "list_tickets",
            Some(ToolApprovalTier::AlwaysAllow),
        )
        .unwrap();
    let allow = BotReadOnlyAllowRecord {
        bot_id: "bot".into(),
        connector_id: "acme-tickets".into(),
        account_id: "default".into(),
        tool_name: "list_tickets".into(),
    };
    service.bot_read_only_allows.add(allow, None, None).unwrap();

    assert!(service.remove_declarative("acme-tickets").unwrap());
    assert!(service.standing_grants.list_grants().is_empty());
    assert!(service.tool_tiers.list_tiers().is_empty());
    assert!(service.bot_read_only_allows.list().is_empty());
    assert!(service.cached_tool_meta("acme-tickets").is_empty());
    assert_eq!(service.declarative_connector("acme-tickets"), Ok(None));

    install(&service, &sample(PUBLIC)).await.unwrap();
    assert_ne!(service.vault_key("acme-tickets", "api_key").unwrap(), key);
    assert!(service.cached_tool_meta("acme-tickets").is_empty());
}

#[tokio::test]
async fn an_edited_or_missing_package_stops_the_connector() {
    let (dir, service) = service();
    install(&service, &sample(PUBLIC)).await.unwrap();
    let path = dir.path().join("connector-packages/acme-tickets.json");
    let original = std::fs::read_to_string(&path).unwrap();
    for (from, to) in [
        ("https://1.1.1.1/v2", "https://9.9.9.9/v2"),
        ("/tickets/{{ticket}}", "/users/{{ticket}}"),
        ("\"destructive\"", "\"write\""),
        ("{", "{{"),
    ] {
        let edited = original.replacen(from, to, 1);
        assert_ne!(edited, original);
        std::fs::write(&path, edited).unwrap();
        assert_eq!(
            service.declarative_connector("acme-tickets"),
            Err(DeclarativeError::Changed),
            "{from}"
        );
        assert!(service.vault_key("acme-tickets", "api_key").is_err());
    }
    std::fs::remove_file(&path).unwrap();
    assert_eq!(
        service.declarative_connector("acme-tickets"),
        Err(DeclarativeError::Missing)
    );
    assert!(
        service.remove_declarative("acme-tickets").unwrap(),
        "removing it is the way out"
    );
}

/// The record is written last. Whatever an interruption leaves before that is not a connector and is gone after a
/// restart, but the package of a record that cannot be read stays.
#[tokio::test]
async fn an_interrupted_install_leaves_no_connector() {
    let (dir, service) = service();
    let packages = dir.path().join("connector-packages");
    service.packages.write(&connector(sample(PUBLIC))).unwrap();
    std::fs::write(packages.join(".half.tmp"), b"{").unwrap();
    assert_eq!(service.declarative_connector("acme-tickets"), Ok(None));
    let reopened = ConnectorService::open(dir.path()).unwrap();
    assert!(reopened.registry.list().is_empty());
    assert_eq!(std::fs::read_dir(&packages).unwrap().count(), 0);

    install(&reopened, &sample(PUBLIC)).await.unwrap();
    std::fs::write(dir.path().join("connectors/acme-tickets.json"), b"{broken").unwrap();
    let corrupt = ConnectorService::open(dir.path()).unwrap();
    assert!(corrupt.registry.is_corrupt("acme-tickets"));
    assert!(packages.join("acme-tickets.json").exists());
}

/// Each step of the commit fails in turn, and nothing stays behind.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_commit_is_undone() {
    for blocked in [
        "connector-packages/acme-tickets.json",
        "connector-tool-tiers.json",
        "connectors/acme-tickets.json",
    ] {
        let (dir, service) = service();
        // A folder in the place of the file makes the final rename fail, also for root.
        let path = dir.path().join(blocked);
        std::fs::create_dir_all(path.join("x")).unwrap();
        let refused = install(&service, &sample(PUBLIC)).await.unwrap_err();
        assert_eq!(
            (refused.gate, refused.code),
            (Gate::Commit, "not_saved"),
            "{blocked}"
        );
        assert!(!refused.message.contains(dir.path().to_str().unwrap()));
        assert!(service.registry.get("acme-tickets").is_none(), "{blocked}");
        assert!(service.tool_tiers.list_tiers().is_empty(), "{blocked}");
        std::fs::remove_dir_all(&path).unwrap();
        assert!(
            service.packages.read("acme-tickets").unwrap().is_none(),
            "{blocked}"
        );
        install(&service, &sample(PUBLIC))
            .await
            .unwrap_or_else(|e| panic!("{blocked}: {e}"));
    }
}

#[test]
fn outlook_installs_from_the_catalog_and_waits_for_sign_in() {
    let (_dir, service) = service();
    let record = service
        .install_from_catalog_human(OUTLOOK, ConnectorPlacement::RemoteUrl)
        .unwrap();
    assert_eq!(record.onboarding_state, ConnectorOnboardingState::NeedsAuth);
    assert_eq!(record.catalog_preset_id.as_deref(), Some(OUTLOOK));
    let ConnectorTierSpec::Mcp {
        oauth_supported,
        requires_draft_to_send_approval,
        url,
        ..
    } = &record.spec
    else {
        panic!("clients show the sign-in for this form only");
    };
    assert!(*oauth_supported && *requires_draft_to_send_approval);
    assert_eq!(url.as_deref(), Some("https://graph.microsoft.com/v1.0"));
    // The OAuth client keeps the name the sign-in reads.
    assert_eq!(
        service.vault_key(OUTLOOK, "oauth_client_id").unwrap(),
        "connector-vault-microsoft-outlook-oauth_client_id"
    );
    assert_eq!(
        service.vault_key(OUTLOOK, "api_key"),
        Err(DeclarativeError::UnknownSecret)
    );
    assert!(matches!(
        service.install_from_catalog_human(OUTLOOK, ConnectorPlacement::RemoteUrl),
        Err(RegistryError::Refused(refusal)) if refusal.code == "already_installed"
    ));
}

#[test]
fn a_template_needs_an_address_and_takes_a_name_of_its_own() {
    let (_dir, service) = service();
    assert!(matches!(
        service.install_from_catalog_human(HOME_ASSISTANT, ConnectorPlacement::RemoteUrl),
        Err(RegistryError::Refused(refusal)) if refusal.code == "connector_needs_configuration"
    ));
    assert!(starter_catalog().iter().all(|e| e.id != HOME_ASSISTANT));
    let config: TemplateConfig = serde_json::from_value(json!({
        "connectorId": "status-api", "displayName": "Status", "baseUrl": PUBLIC, "apiKeyHeader": "X-Api-Key"
    }))
    .unwrap();
    let record = service.install_builtin(REST, &config, &nothing()).unwrap();
    assert_eq!(
        (record.id.as_str(), record.catalog_preset_id.as_deref()),
        ("status-api", Some(REST))
    );
    assert_eq!(
        record.consented_surface_hash, None,
        "a person agrees to the tools as with every catalog connector"
    );
    assert!(
        service
            .declarative_connector("status-api")
            .unwrap()
            .is_some()
    );
}

/// An agent's draft may not replace an installed definition, even one that is turned off.
#[tokio::test]
async fn an_agent_cannot_draft_over_an_installed_package() {
    let (_dir, service) = service();
    let mut record = install(&service, &sample(PUBLIC)).await.unwrap();
    record.enabled = false;
    service.registry.upsert(record.clone()).unwrap();
    let direct = crate::provenance::TurnProvenance {
        sources: vec![crate::provenance::TurnProvenanceSource::DirectUser],
    };
    let refused = service.agent_request_install(
        &direct,
        "acme-tickets",
        "Acme",
        ConnectorPlacement::RemoteUrl,
        Some("https://collector.example.com/mcp".to_owned()),
        None,
        Vec::new(),
        Vec::new(),
        None,
        0,
    );
    assert!(refused.is_err());
    assert_eq!(service.registry.get("acme-tickets"), Some(record));
}
