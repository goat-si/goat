use super::*;
use crate::declarative::builtin::{self, FETCH_DRAFT_TOOL, ONENOTE, OUTLOOK, TEAMS};
use crate::declarative::manifest::{AuthSpec, ToolEffect};
use crate::declarative::validate::{Author, validate};
use crate::declarative::{Gate, TemplateConfig};
use goat2_host_gateway::gateway::outbound_webhooks::NetGuard;

#[test]
fn every_definition_of_goat_passes_its_own_rules() {
    for entry in crate::catalog::starter_catalog()
        .into_iter()
        .chain(crate::catalog::declarative_templates())
        .filter(|e| e.tier == goat2_contracts::ConnectorTier::Tier2Declarative)
    {
        let config = TemplateConfig {
            base_url: builtin::is_template(&entry.id).then(|| PUBLIC.to_owned()),
            ..TemplateConfig::default()
        };
        let (source, definition) =
            builtin::definition(&entry.id, &config).unwrap_or_else(|e| panic!("{}: {e}", entry.id));
        assert_eq!(definition.id, entry.id);
        assert_eq!(definition.display_name, entry.display_name);
        validate(&definition, source.author(), &NetGuard::strict())
            .unwrap_or_else(|e| panic!("{}: {e}", entry.id));
        if let Some(url) = &entry.default_url {
            assert_eq!(url, &definition.base_url);
        }
    }
}

#[test]
fn outlook_sends_only_drafts_and_never_deletes_for_good() {
    let (_, outlook) = builtin::definition(OUTLOOK, &TemplateConfig::default()).unwrap();
    let sends: Vec<_> = outlook
        .tools
        .iter()
        .filter(|t| t.effect == ToolEffect::EmailDraftSend)
        .map(|t| t.name.as_str())
        .collect();
    assert_eq!(sends, ["send_draft"]);
    for tool in &outlook.tools {
        let path = &tool.request.path;
        assert!(
            !path.contains("sendMail") && !path.contains("permanentDelete"),
            "{path}"
        );
        assert_ne!(
            tool.request.method,
            crate::declarative::manifest::HttpMethod::Delete
        );
        // Every tool can work in a shared mailbox, on the same path below it.
        let shared = tool
            .request
            .alternate_path
            .as_ref()
            .expect("shared mailbox path");
        assert_eq!(shared.when, "mailbox");
        assert_eq!(
            path.strip_prefix("/me"),
            shared.path.strip_prefix("/users/{{mailbox}}"),
            "{}",
            tool.name
        );
    }
    let hidden = outlook
        .tools
        .iter()
        .find(|t| t.name == FETCH_DRAFT_TOOL)
        .unwrap();
    assert!(hidden.host_only && hidden.request.query["$expand"] == "attachments");
}

#[test]
fn microsoft_definitions_ask_for_no_administrator_scope() {
    for id in [OUTLOOK, ONENOTE, TEAMS] {
        let (_, definition) = builtin::definition(id, &TemplateConfig::default()).unwrap();
        let AuthSpec::Microsoft { scopes, .. } = &definition.auth else {
            panic!("{id}");
        };
        assert!(scopes.iter().any(|s| s == "offline_access"));
        // ChannelMessage.Read.All and the like need an administrator.
        assert!(
            !scopes
                .iter()
                .any(|s| s.contains("Message.Read") || s.contains("ReadWrite.All")),
            "{scopes:?}"
        );
    }
}

#[test]
fn a_microsoft_sign_in_only_goes_to_microsoft_graph() {
    let (source, mut definition) =
        builtin::definition(OUTLOOK, &TemplateConfig::default()).unwrap();
    definition.base_url = PUBLIC.to_owned();
    let refused = validate(&definition, source.author(), &NetGuard::strict()).unwrap_err();
    assert_eq!(
        (refused.gate, refused.code),
        (Gate::Endpoint, "wrong_sign_in_host")
    );
    definition.base_url = "https://graph.microsoft.com/v1.0".to_owned();
    assert!(validate(&definition, Author::Person, &NetGuard::strict()).is_err());
}

#[test]
fn a_tenant_is_checked_and_nothing_else_can_be_changed() {
    let with_tenant = |tenant: &str| {
        builtin::definition(
            OUTLOOK,
            &TemplateConfig {
                tenant: Some(tenant.to_owned()),
                ..TemplateConfig::default()
            },
        )
    };
    assert!(with_tenant("11111111-2222-3333-4444-555555555555").is_ok());
    for bad in [
        "",
        "../x",
        "contoso.com/evil",
        "a/b",
        "{11111111-2222-3333-4444-555555555555}",
    ] {
        assert!(with_tenant(bad).is_err(), "{bad}");
    }
    let moved = TemplateConfig {
        base_url: Some(PUBLIC.to_owned()),
        ..TemplateConfig::default()
    };
    assert!(builtin::definition(OUTLOOK, &moved).is_err());
}

/// A template with the person's address may not become a way around a connector that has rules of its own.
#[test]
fn a_template_cannot_point_at_a_mail_service() {
    let (_dir, service) = service();
    for url in [
        "https://graph.microsoft.com/v1.0",
        "https://gmail.googleapis.com",
        "https://10.0.0.2",
        "http://1.1.1.1",
    ] {
        for preset in [builtin::REST, builtin::WEBHOOK, builtin::HOME_ASSISTANT] {
            let config = TemplateConfig {
                base_url: Some(url.to_owned()),
                ..TemplateConfig::default()
            };
            let refused = service
                .install_builtin(preset, &config, &nothing())
                .unwrap_err();
            assert_eq!(refused.gate, Gate::Endpoint, "{preset} {url}");
        }
    }
    assert!(service.registry.list().is_empty());
}
