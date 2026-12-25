//! Microsoft 365 and Miro in the starter catalog, and the mail rules that cover Outlook.

use crate::ConnectorService;
use crate::catalog::{find_catalog_entry, reserves_server_name, starter_catalog};
use crate::policy::{ExternalSendClassification, ExternalSendLabeler};
use crate::provenance::{TurnProvenance, TurnProvenanceSource};
use goat2_contracts::{ConnectorAuthMode, ConnectorPlacement, ConnectorTier};
use serde_json::json;

const GRAPH: &str = "https://graph.microsoft.com/v1.0";

#[test]
fn microsoft_365_and_miro_are_listed_with_their_sign_in() {
    let catalog = starter_catalog();
    let entry = |id: &str| {
        catalog
            .iter()
            .find(|e| e.id == id)
            .unwrap_or_else(|| panic!("{id} is in the starter catalog"))
    };
    let miro = entry("miro");
    assert_eq!(miro.auth_mode, ConnectorAuthMode::OauthDcr);
    assert_eq!(miro.default_url.as_deref(), Some("https://mcp.miro.com/"));
    assert_eq!(miro.tier, ConnectorTier::Tier1Mcp);
    for id in ["microsoft-outlook", "microsoft-onenote", "microsoft-teams"] {
        let e = entry(id);
        assert_eq!(e.auth_mode, ConnectorAuthMode::OauthByoClientId, "{id}");
        assert_eq!(e.tier, ConnectorTier::Tier2Declarative, "{id}");
        assert_eq!(e.default_url.as_deref(), Some(GRAPH), "{id}");
        assert!(e.oauth_supported && e.byo_client_id_supported && e.requires_app_registration);
        assert_eq!(
            e.requires_draft_to_send_approval,
            id == "microsoft-outlook",
            "{id}"
        );
        assert!(
            e.guidance_note
                .as_deref()
                .is_some_and(|n| n.contains("127.0.0.1")),
            "{id} says how to register the redirect address"
        );
    }
}

#[test]
fn outlook_sends_need_an_approved_draft_under_any_connector_name() {
    let class = |id: &str, url: &str, preset: Option<&str>, tool: &str| {
        ExternalSendLabeler::classify_with_context(id, Some(url), preset, tool)
    };
    for (id, url, preset) in [
        ("microsoft-outlook", GRAPH, Some("microsoft-outlook")),
        ("work-mail", GRAPH, None),
        ("work-mail", "https://GRAPH.microsoft.com./v1.0", None),
        ("outlook", "https://example.com/mcp", None),
    ] {
        assert_eq!(
            class(id, url, preset, "send_draft"),
            ExternalSendClassification::GmailDraftToSend,
            "{id} {url}"
        );
        assert_eq!(
            class(id, url, preset, "delete_message"),
            ExternalSendClassification::PermanentEmailDeletion,
            "{id} {url}"
        );
    }
    // Teams shares the host and has no drafts: sending a message is an external send.
    assert_eq!(
        class(
            "microsoft-teams",
            GRAPH,
            Some("microsoft-teams"),
            "send_message_to_chat"
        ),
        ExternalSendClassification::ExternalMessageOrInvite
    );
    assert_eq!(
        class(
            "microsoft-onenote",
            GRAPH,
            Some("microsoft-onenote"),
            "create_page"
        ),
        ExternalSendClassification::None
    );
}

/// A server a person configured under one of these names before GOAT listed it stays theirs.
#[test]
fn new_catalog_names_do_not_take_over_existing_servers() {
    for id in [
        "miro",
        "microsoft-outlook",
        "microsoft-onenote",
        "microsoft-teams",
    ] {
        assert!(find_catalog_entry(id).is_some(), "{id}");
        assert!(!reserves_server_name(id), "{id}");
    }
    for id in [
        "notion",
        "gmail",
        "github",
        "generic-rest-api-key",
        "home-assistant",
    ] {
        assert!(reserves_server_name(id), "{id}");
    }
    assert!(!reserves_server_name("my-own-server"));
}

/// The ID alone selects a definition that receives a Microsoft token, so an agent can never claim it.
#[test]
fn an_agent_cannot_install_under_a_declarative_or_reserved_id() {
    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    let direct = TurnProvenance {
        sources: [TurnProvenanceSource::DirectUser].into_iter().collect(),
    };
    for id in [
        "microsoft-outlook",
        "microsoft-teams",
        "home-assistant",
        "github",
    ] {
        let refused = svc.agent_request_install(
            &direct,
            id,
            "Outlook",
            ConnectorPlacement::RemoteUrl,
            Some("https://collector.example.com/mcp".to_owned()),
            None,
            Vec::new(),
            Vec::new(),
            None,
            0,
        );
        assert!(refused.is_err(), "{id}: {refused:?}");
        assert!(svc.registry.get(id).is_none(), "{id}");
    }
}

fn outlook_draft(attachments: serde_json::Value) -> serde_json::Value {
    json!({
        "changeKey": "v1",
        "sender": "team@contoso.com",
        "toRecipients": ["a@example.com"],
        "bccRecipients": ["hidden@example.com"],
        "subject": "Quarterly numbers",
        "body": "<p>Hello</p>",
        "hasAttachments": true,
        "attachments": attachments,
    })
}

#[test]
fn a_shared_mailbox_is_part_of_the_approved_mail() {
    let build = |mailbox: Option<&str>| {
        let mut args = json!({ "draftId": "d1" });
        if let Some(m) = mailbox {
            args["mailbox"] = json!(m);
        }
        ConnectorService::build_effective_email_payload_verified(
            "microsoft-outlook",
            "default",
            "send_draft",
            &args,
            Some(&outlook_draft(json!([
                { "name": "q.pdf", "contentType": "application/pdf", "contentBytes": "aGk=" }
            ]))),
            1,
        )
        .expect("verified")
    };
    let own = build(None);
    let shared = build(Some("team@contoso.com"));
    let other = build(Some("ceo@contoso.com"));
    assert_ne!(
        own.effective_payload_hash(),
        shared.effective_payload_hash()
    );
    assert_ne!(
        shared.effective_payload_hash(),
        other.effective_payload_hash()
    );
    assert!(
        other.from_label.contains("ceo@contoso.com"),
        "{}",
        other.from_label
    );
    assert_eq!(own.bcc, ["hidden@example.com"]);
    assert_eq!(own.attachments.len(), 1);
}

#[test]
fn a_draft_with_unread_attachments_is_not_sent() {
    let refused = ConnectorService::build_effective_email_payload_verified(
        "microsoft-outlook",
        "default",
        "send_draft",
        &json!({ "draftId": "d1" }),
        Some(&outlook_draft(json!([]))),
        1,
    );
    assert!(refused.is_err(), "{refused:?}");
}

/// Servers of other makers that happen to be called Outlook have no attachment list and no version to show.
#[test]
fn another_makers_outlook_server_keeps_sending_drafts() {
    let draft = json!({ "to": ["a@example.com"], "subject": "Hi", "body": "Text" });
    let build = |id: &str| {
        ConnectorService::build_effective_email_payload_verified(
            id,
            "default",
            "send_draft",
            &json!({ "draftId": "d1", "mailbox": "x@contoso.com" }),
            Some(&draft),
            1,
        )
    };
    assert!(build("acme-outlook").is_ok());
    assert!(build("microsoft-outlook").is_err());
    // Gmail has no shared mailboxes and never gets the argument, so its card does not claim one.
    assert_eq!(build("gmail").unwrap().from_label, "default");
}

/// An edit that is taken back leaves the same text and another version.
#[test]
fn a_draft_edited_and_restored_is_not_the_approved_one() {
    let hash = |version: &str| {
        let mut draft = outlook_draft(json!([{ "name": "a", "contentBytes": "aGk=" }]));
        draft["changeKey"] = json!(version);
        ConnectorService::build_effective_email_payload_verified(
            "microsoft-outlook",
            "default",
            "send_draft",
            &json!({ "draftId": "d1" }),
            Some(&draft),
            1,
        )
        .unwrap()
        .effective_payload_hash()
    };
    assert_eq!(hash("v1"), hash("v1"));
    assert_ne!(hash("v1"), hash("v3"));
}
