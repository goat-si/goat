//! Wave 1 Starter Connector Catalog (100% 1st-party OAuth 2.1 / local MCP + unified channels +
//! non-Turing Phase 2 declarative recipe metadata).
//!
//! Every catalog ID conforms to `McpServerName` (`^[a-z0-9][a-z0-9-]{0,39}$`) and declares an
//! honest `ConnectorAuthMode` without false zero-config claims.

use goat2_contracts::{
    ConnectorAuthMode, ConnectorCatalogCategory, ConnectorChannelSummary, ConnectorTier,
    DeclarativeRecipeKind, StarterCatalogAvailability, StarterCatalogEntry,
};

/// Entries users can install or open from the starter catalog.
pub fn starter_catalog() -> Vec<StarterCatalogEntry> {
    vec![
        // --- Built-In 1st-Party Integrations ---
        StarterCatalogEntry {
            id: "github".to_owned(),
            display_name: "GitHub".to_owned(),
            category: ConnectorCatalogCategory::FirstPartyChannel,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::FirstPartyChannel,
            requires_app_registration: false,
            description: "Built-in GitHub App and Source Control integration for repositories, pull requests, and reviews."
                .to_owned(),
            default_url: None,
            transport: "builtin".to_owned(),
            oauth_supported: false,
            byo_client_id_supported: false,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: Some(
                "Manage GitHub sign-in in Settings > Source Control. Add external GitHub MCP servers via Custom MCP if needed."
                    .to_owned(),
            ),
            channel_platform: Some("github".to_owned()),
            phase2_recipe_kind: None,
        },
        // --- Official Remote MCP ---
        StarterCatalogEntry {
            id: "notion".to_owned(),
            display_name: "Notion".to_owned(),
            category: ConnectorCatalogCategory::OfficialRemoteMcp,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::OauthDcr,
            requires_app_registration: false,
            description: "Search, read, and update pages and databases in Notion.".to_owned(),
            default_url: Some("https://mcp.notion.com/mcp".to_owned()),
            transport: "http".to_owned(),
            oauth_supported: true,
            byo_client_id_supported: true,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: None,
            channel_platform: None,
            phase2_recipe_kind: None,
        },
        StarterCatalogEntry {
            id: "linear".to_owned(),
            display_name: "Linear".to_owned(),
            category: ConnectorCatalogCategory::OfficialRemoteMcp,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::OauthDcr,
            requires_app_registration: false,
            description: "Manage Linear issues, projects, cycles, and team comments.".to_owned(),
            default_url: Some("https://mcp.linear.app/mcp".to_owned()),
            transport: "http".to_owned(),
            oauth_supported: true,
            byo_client_id_supported: true,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: None,
            channel_platform: None,
            phase2_recipe_kind: None,
        },
        StarterCatalogEntry {
            id: "figma".to_owned(),
            display_name: "Figma".to_owned(),
            category: ConnectorCatalogCategory::OfficialRemoteMcp,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::OauthDcr,
            requires_app_registration: false,
            description: "Inspect Figma frames, design tokens, variables, and comments.".to_owned(),
            default_url: Some("https://mcp.figma.com/mcp".to_owned()),
            transport: "http".to_owned(),
            oauth_supported: true,
            byo_client_id_supported: true,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: None,
            channel_platform: None,
            phase2_recipe_kind: None,
        },
        StarterCatalogEntry {
            id: "sentry".to_owned(),
            display_name: "Sentry".to_owned(),
            category: ConnectorCatalogCategory::OfficialRemoteMcp,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::OauthDcr,
            requires_app_registration: false,
            description: "Query Sentry issues, stack traces, and release health.".to_owned(),
            default_url: Some("https://mcp.sentry.dev/mcp".to_owned()),
            transport: "http".to_owned(),
            oauth_supported: true,
            byo_client_id_supported: true,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: None,
            channel_platform: None,
            phase2_recipe_kind: None,
        },
        StarterCatalogEntry {
            id: "supabase".to_owned(),
            display_name: "Supabase".to_owned(),
            category: ConnectorCatalogCategory::OfficialRemoteMcp,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::OauthDcr,
            requires_app_registration: false,
            description: "Inspect Supabase schemas, logs, migrations, and projects.".to_owned(),
            default_url: Some("https://mcp.supabase.com/mcp".to_owned()),
            transport: "http".to_owned(),
            oauth_supported: true,
            byo_client_id_supported: true,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: None,
            channel_platform: None,
            phase2_recipe_kind: None,
        },
        StarterCatalogEntry {
            id: "cloudflare".to_owned(),
            display_name: "Cloudflare".to_owned(),
            category: ConnectorCatalogCategory::OfficialRemoteMcp,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::OauthDcr,
            requires_app_registration: false,
            description: "Manage Cloudflare Workers, KV, DNS, and observability.".to_owned(),
            default_url: Some("https://bindings.mcp.cloudflare.com/mcp".to_owned()),
            transport: "http".to_owned(),
            oauth_supported: true,
            byo_client_id_supported: true,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: None,
            channel_platform: None,
            phase2_recipe_kind: None,
        },
        // --- Google Workspace Official Remote MCP (6) ---
        StarterCatalogEntry {
            id: "gmail".to_owned(),
            display_name: "Gmail".to_owned(),
            category: ConnectorCatalogCategory::GoogleWorkspace,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::OauthByoClientId,
            requires_app_registration: true,
            description: "Read threads and draft emails via official Gmail MCP. Sending always requires Draft->Send approval even at Full Access; permanent delete is blocked."
                .to_owned(),
            default_url: Some("https://gmailmcp.googleapis.com/mcp/v1".to_owned()),
            transport: "http".to_owned(),
            oauth_supported: true,
            byo_client_id_supported: true,
            requires_draft_to_send_approval: true,
            macos_only: false,
            guidance_note: Some(
                "Use your own Google OAuth Client ID (Test-User or stateless relay) while public app verification is pending, or connect via the built-in IMAP/SMTP email connector."
                    .to_owned(),
            ),
            channel_platform: None,
            phase2_recipe_kind: None,
        },
        StarterCatalogEntry {
            id: "google-calendar".to_owned(),
            display_name: "Google Calendar".to_owned(),
            category: ConnectorCatalogCategory::GoogleWorkspace,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::OauthByoClientId,
            requires_app_registration: true,
            description: "Read availability and schedule events via official Google Calendar MCP."
                .to_owned(),
            default_url: Some("https://calendarmcp.googleapis.com/mcp/v1".to_owned()),
            transport: "http".to_owned(),
            oauth_supported: true,
            byo_client_id_supported: true,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: Some(
                "Requires a Google OAuth Client ID (Test-User or verified app). External attendee invites require explicit approval."
                    .to_owned(),
            ),
            channel_platform: None,
            phase2_recipe_kind: None,
        },
        StarterCatalogEntry {
            id: "google-drive".to_owned(),
            display_name: "Google Drive".to_owned(),
            category: ConnectorCatalogCategory::GoogleWorkspace,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::OauthByoClientId,
            requires_app_registration: true,
            description: "Search and read files in Google Drive via official Google Drive MCP."
                .to_owned(),
            default_url: Some("https://drivemcp.googleapis.com/mcp/v1".to_owned()),
            transport: "http".to_owned(),
            oauth_supported: true,
            byo_client_id_supported: true,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: Some(
                "Requires a Google OAuth Client ID. External file sharing requires explicit approval."
                    .to_owned(),
            ),
            channel_platform: None,
            phase2_recipe_kind: None,
        },
        StarterCatalogEntry {
            id: "google-docs".to_owned(),
            display_name: "Google Docs".to_owned(),
            category: ConnectorCatalogCategory::GoogleWorkspace,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::OauthByoClientId,
            requires_app_registration: true,
            description: "Read and edit Google Docs via official Google Docs MCP.".to_owned(),
            default_url: Some("https://docsmcp.googleapis.com/mcp/v1".to_owned()),
            transport: "http".to_owned(),
            oauth_supported: true,
            byo_client_id_supported: true,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: Some("Requires a Google OAuth Client ID.".to_owned()),
            channel_platform: None,
            phase2_recipe_kind: None,
        },
        StarterCatalogEntry {
            id: "google-sheets".to_owned(),
            display_name: "Google Sheets".to_owned(),
            category: ConnectorCatalogCategory::GoogleWorkspace,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::OauthByoClientId,
            requires_app_registration: true,
            description: "Read ranges and update spreadsheets via official Google Sheets MCP."
                .to_owned(),
            default_url: Some("https://sheetsmcp.googleapis.com/mcp/v1".to_owned()),
            transport: "http".to_owned(),
            oauth_supported: true,
            byo_client_id_supported: true,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: Some("Requires a Google OAuth Client ID.".to_owned()),
            channel_platform: None,
            phase2_recipe_kind: None,
        },
        StarterCatalogEntry {
            id: "google-slides".to_owned(),
            display_name: "Google Slides".to_owned(),
            category: ConnectorCatalogCategory::GoogleWorkspace,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::OauthByoClientId,
            requires_app_registration: true,
            description: "Inspect and edit decks via official Google Slides MCP.".to_owned(),
            default_url: Some("https://slidesmcp.googleapis.com/mcp/v1".to_owned()),
            transport: "http".to_owned(),
            oauth_supported: true,
            byo_client_id_supported: true,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: Some("Requires a Google OAuth Client ID.".to_owned()),
            channel_platform: None,
            phase2_recipe_kind: None,
        },
        // --- macOS Apple Apps Local MCP (desktop_mcp + Pen 2 machineId proxy) ---
        StarterCatalogEntry {
            id: "apple-apps".to_owned(),
            display_name: "Apple Apps (macOS)".to_owned(),
            category: ConnectorCatalogCategory::LocalDesktopMcp,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::LocalStdio,
            requires_app_registration: false,
            description: "Notes, Reminders, Calendar, Mail, and Contacts via local macOS MCP. Callable remotely from other paired machines via Pen 2 with zero raw token sync."
                .to_owned(),
            default_url: None,
            transport: "stdio".to_owned(),
            oauth_supported: false,
            byo_client_id_supported: false,
            requires_draft_to_send_approval: false,
            macos_only: true,
            guidance_note: Some(
                "macOS only. Grant Automation permissions in System Settings > Privacy & Security > Automation. All write actions require explicit approval."
                    .to_owned(),
            ),
            channel_platform: None,
            phase2_recipe_kind: None,
        },
        // --- Unified 1st-Party Channels ---
        StarterCatalogEntry {
            id: "slack".to_owned(),
            display_name: "Slack".to_owned(),
            category: ConnectorCatalogCategory::FirstPartyChannel,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::FirstPartyChannel,
            requires_app_registration: false,
            description: "Built-in Slack bot channel and workspace integration.".to_owned(),
            default_url: None,
            transport: "channel".to_owned(),
            oauth_supported: false,
            byo_client_id_supported: false,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: None,
            channel_platform: Some("slack".to_owned()),
            phase2_recipe_kind: None,
        },
        StarterCatalogEntry {
            id: "discord".to_owned(),
            display_name: "Discord".to_owned(),
            category: ConnectorCatalogCategory::FirstPartyChannel,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::FirstPartyChannel,
            requires_app_registration: false,
            description: "Built-in Discord bot channel and server integration.".to_owned(),
            default_url: None,
            transport: "channel".to_owned(),
            oauth_supported: false,
            byo_client_id_supported: false,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: None,
            channel_platform: Some("discord".to_owned()),
            phase2_recipe_kind: None,
        },
        StarterCatalogEntry {
            id: "telegram".to_owned(),
            display_name: "Telegram".to_owned(),
            category: ConnectorCatalogCategory::FirstPartyChannel,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::FirstPartyChannel,
            requires_app_registration: false,
            description: "Built-in Telegram bot channel integration.".to_owned(),
            default_url: None,
            transport: "channel".to_owned(),
            oauth_supported: false,
            byo_client_id_supported: false,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: None,
            channel_platform: Some("telegram".to_owned()),
            phase2_recipe_kind: None,
        },
    ]
}

// Older clients may still submit these IDs. Keep the metadata for the registry's
// NotInstallable response without advertising unavailable recipes in discovery.
fn reserved_recipes() -> Vec<StarterCatalogEntry> {
    vec![
        StarterCatalogEntry {
            id: "generic-rest-api-key".to_owned(),
            display_name: "Generic REST + API Key".to_owned(),
            category: ConnectorCatalogCategory::DeclarativeTemplate,
            tier: ConnectorTier::Tier2Declarative,
            availability: StarterCatalogAvailability::Phase2Declarative,
            auth_mode: ConnectorAuthMode::Phase2Declarative,
            requires_app_registration: false,
            description: "Non-Turing JSON-Path + template REST connector recipe (Phase 2)."
                .to_owned(),
            default_url: None,
            transport: "declarative".to_owned(),
            oauth_supported: false,
            byo_client_id_supported: false,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: None,
            channel_platform: None,
            phase2_recipe_kind: Some(DeclarativeRecipeKind::GenericRestApiKey),
        },
        StarterCatalogEntry {
            id: "inbound-outbound-webhook".to_owned(),
            display_name: "Inbound / Outbound Webhook".to_owned(),
            category: ConnectorCatalogCategory::DeclarativeTemplate,
            tier: ConnectorTier::Tier2Declarative,
            availability: StarterCatalogAvailability::Phase2Declarative,
            auth_mode: ConnectorAuthMode::Phase2Declarative,
            requires_app_registration: false,
            description:
                "Non-Turing HMAC webhook ingress + templated outbound POST recipe (Phase 2)."
                    .to_owned(),
            default_url: None,
            transport: "declarative".to_owned(),
            oauth_supported: false,
            byo_client_id_supported: false,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: None,
            channel_platform: None,
            phase2_recipe_kind: Some(DeclarativeRecipeKind::InboundOutboundWebhook),
        },
        StarterCatalogEntry {
            id: "home-assistant".to_owned(),
            display_name: "Home Assistant".to_owned(),
            category: ConnectorCatalogCategory::DeclarativeTemplate,
            tier: ConnectorTier::Tier2Declarative,
            availability: StarterCatalogAvailability::Phase2Declarative,
            auth_mode: ConnectorAuthMode::Phase2Declarative,
            requires_app_registration: false,
            description: "Non-Turing Home Assistant REST + webhook declarative recipe (Phase 2)."
                .to_owned(),
            default_url: None,
            transport: "declarative".to_owned(),
            oauth_supported: false,
            byo_client_id_supported: false,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: None,
            channel_platform: None,
            phase2_recipe_kind: Some(DeclarativeRecipeKind::SmartHomeRest),
        },
    ]
}

/// Looks up both current entries and reserved IDs for installation requests.
pub fn find_catalog_entry(id: &str) -> Option<StarterCatalogEntry> {
    starter_catalog()
        .into_iter()
        .find(|e| e.id == id)
        .or_else(|| reserved_recipes().into_iter().find(|e| e.id == id))
}

/// Built-in GitHub App / Source Control summary surfaced in the unified Connectors Hub.
pub fn builtin_github_summary(connected: bool) -> ConnectorChannelSummary {
    ConnectorChannelSummary {
        platform: "github".to_owned(),
        display_name: "GitHub".to_owned(),
        connected,
        settings_path: "/settings/source-control".to_owned(),
    }
}

/// Default channel summaries surfaced in the unified Connectors Hub.
pub fn default_channel_summaries(
    slack_connected: bool,
    discord_connected: bool,
    telegram_connected: bool,
) -> Vec<ConnectorChannelSummary> {
    vec![
        ConnectorChannelSummary {
            platform: "slack".to_owned(),
            display_name: "Slack".to_owned(),
            connected: slack_connected,
            settings_path: "/settings/bots-channels?channel=slack".to_owned(),
        },
        ConnectorChannelSummary {
            platform: "discord".to_owned(),
            display_name: "Discord".to_owned(),
            connected: discord_connected,
            settings_path: "/settings/bots-channels?channel=discord".to_owned(),
        },
        ConnectorChannelSummary {
            platform: "telegram".to_owned(),
            display_name: "Telegram".to_owned(),
            connected: telegram_connected,
            settings_path: "/settings/bots-channels?channel=telegram".to_owned(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ConnectorService, RegistryError};
    use goat2_contracts::ConnectorPlacement;

    #[test]
    fn starter_catalog_only_advertises_ready_entries() {
        let catalog = starter_catalog();
        assert!(
            catalog
                .iter()
                .any(|entry| entry.category == ConnectorCatalogCategory::FirstPartyChannel)
        );
        assert!(
            catalog
                .iter()
                .any(|entry| entry.category != ConnectorCatalogCategory::FirstPartyChannel)
        );
        assert!(
            catalog
                .iter()
                .all(|entry| entry.availability == StarterCatalogAvailability::Ready)
        );

        let dir = tempfile::tempdir().unwrap();
        let service = ConnectorService::open(dir.path()).unwrap();
        let recipes = reserved_recipes();
        assert_eq!(recipes.len(), 3);
        for recipe in recipes {
            let id = recipe.id;
            assert!(!catalog.iter().any(|entry| entry.id == id));
            assert!(matches!(
                service.install_from_catalog_human(&id, ConnectorPlacement::RemoteUrl),
                Err(RegistryError::NotInstallable(rejected)) if rejected == id
            ));
        }
    }
}
