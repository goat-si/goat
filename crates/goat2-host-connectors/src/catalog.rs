//! Starter connector catalog: official MCP servers, Microsoft 365 through GOAT's own definitions, local MCP, unified
//! channels, and templates for a person's own service.
//!
//! Every catalog ID conforms to `McpServerName` (`^[a-z0-9][a-z0-9-]{0,39}$`) and declares an
//! honest `ConnectorAuthMode` without false zero-config claims.

use goat2_contracts::{
    ConnectorAuthMode, ConnectorCatalogCategory, ConnectorChannelSummary, ConnectorManifestRecord,
    ConnectorOnboardingState, ConnectorTier, ConnectorTopic, ConnectorUnavailableReason,
    DeclarativeRecipeKind, StarterCatalogAvailability, StarterCatalogEntry,
};

use crate::declarative::builtin::{HOME_ASSISTANT, ONENOTE, OUTLOOK, REST, TEAMS, WEBHOOK};
use crate::declarative::validate::MICROSOFT_GRAPH_URL;

/// Entries users can install or open from the starter catalog.
pub fn starter_catalog() -> Vec<StarterCatalogEntry> {
    vec![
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
            topic: Some(ConnectorTopic::Productivity),
            featured: true,
            unavailable_reason: None,
            managed_oauth_client: false,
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
            topic: Some(ConnectorTopic::Developer),
            featured: false,
            unavailable_reason: None,
            managed_oauth_client: false,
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
            topic: Some(ConnectorTopic::Design),
            featured: false,
            unavailable_reason: Some(ConnectorUnavailableReason::NeedsProviderApproval),
            managed_oauth_client: false,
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
            topic: Some(ConnectorTopic::Developer),
            featured: false,
            unavailable_reason: None,
            managed_oauth_client: false,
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
            topic: Some(ConnectorTopic::Developer),
            featured: false,
            unavailable_reason: None,
            managed_oauth_client: false,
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
            topic: Some(ConnectorTopic::Developer),
            featured: false,
            unavailable_reason: None,
            managed_oauth_client: false,
        },
        StarterCatalogEntry {
            id: "miro".to_owned(),
            display_name: "Miro".to_owned(),
            category: ConnectorCatalogCategory::OfficialRemoteMcp,
            tier: ConnectorTier::Tier1Mcp,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::OauthDcr,
            requires_app_registration: false,
            description: "Read and create content on Miro boards.".to_owned(),
            default_url: Some("https://mcp.miro.com/".to_owned()),
            transport: "http".to_owned(),
            oauth_supported: true,
            byo_client_id_supported: true,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: None,
            channel_platform: None,
            phase2_recipe_kind: None,
            topic: Some(ConnectorTopic::Design),
            featured: false,
            unavailable_reason: None,
            managed_oauth_client: false,
        },
        // --- Microsoft 365 through Microsoft Graph (definitions/microsoft-*.json) ---
        microsoft_365(
            OUTLOOK,
            "Outlook",
            ConnectorTopic::Communication,
            "Read and search mail, also in shared mailboxes, and write drafts. Each mail needs a person's approval before it is sent. Permanent delete is blocked.",
        ),
        microsoft_365(
            ONENOTE,
            "OneNote",
            ConnectorTopic::Productivity,
            "Read notebooks, sections and pages, and add pages.",
        ),
        microsoft_365(
            TEAMS,
            "Microsoft Teams",
            ConnectorTopic::Communication,
            "Read teams, channels and chats, and send messages. Sending needs your approval unless you change that. Work or school accounts only.",
        ),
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
            topic: Some(ConnectorTopic::Communication),
            featured: true,
            unavailable_reason: None,
            managed_oauth_client: false,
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
            topic: Some(ConnectorTopic::Productivity),
            featured: true,
            unavailable_reason: None,
            managed_oauth_client: false,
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
            topic: Some(ConnectorTopic::Productivity),
            featured: true,
            unavailable_reason: None,
            managed_oauth_client: false,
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
            topic: Some(ConnectorTopic::Productivity),
            featured: false,
            unavailable_reason: None,
            managed_oauth_client: false,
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
            topic: Some(ConnectorTopic::Productivity),
            featured: false,
            unavailable_reason: None,
            managed_oauth_client: false,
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
            topic: Some(ConnectorTopic::Productivity),
            featured: false,
            unavailable_reason: None,
            managed_oauth_client: false,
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
            topic: Some(ConnectorTopic::Device),
            featured: false,
            unavailable_reason: Some(ConnectorUnavailableReason::NotReleased),
            managed_oauth_client: false,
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
            topic: Some(ConnectorTopic::Communication),
            featured: false,
            unavailable_reason: None,
            managed_oauth_client: false,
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
            topic: Some(ConnectorTopic::Communication),
            featured: false,
            unavailable_reason: None,
            managed_oauth_client: false,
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
            topic: Some(ConnectorTopic::Communication),
            featured: false,
            unavailable_reason: None,
            managed_oauth_client: false,
        },
    ]
}

fn microsoft_365(
    id: &str,
    name: &str,
    topic: ConnectorTopic,
    description: &str,
) -> StarterCatalogEntry {
    StarterCatalogEntry {
        id: id.to_owned(),
        display_name: name.to_owned(),
        category: ConnectorCatalogCategory::OfficialRemoteMcp,
        tier: ConnectorTier::Tier2Declarative,
        availability: StarterCatalogAvailability::Ready,
        auth_mode: ConnectorAuthMode::OauthByoClientId,
        requires_app_registration: true,
        description: description.to_owned(),
        default_url: Some(MICROSOFT_GRAPH_URL.to_owned()),
        transport: "http".to_owned(),
        oauth_supported: true,
        byo_client_id_supported: true,
        requires_draft_to_send_approval: id == OUTLOOK,
        macos_only: false,
        guidance_note: Some(
            "Needs the client ID of your own app registration in Microsoft Entra. Add http://127.0.0.1/api/mcp/oauth/callback to publicClient.redirectUris in its manifest, because the redirect address field of the portal refuses it."
                .to_owned(),
        ),
        channel_platform: None,
        phase2_recipe_kind: None,
        topic: Some(topic),
        featured: false,
        unavailable_reason: None,
        managed_oauth_client: false,
    }
}

// IDs that are never listed but stay known. Older clients may still submit them and get the
// registry's NotInstallable response, and the MCP gateway keeps treating a server of that name as
// managed. GitHub is here because people sign in to it under Settings > Source Control.
fn reserved_entries() -> Vec<StarterCatalogEntry> {
    vec![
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
            topic: None,
            featured: false,
            unavailable_reason: None,
            managed_oauth_client: false,
        },
    ]
}

/// Connectors a person sets up with their own address. The clients cannot ask for one yet, so these are not in
/// [starter_catalog].
pub fn declarative_templates() -> Vec<StarterCatalogEntry> {
    let template =
        |id: &str, name: &str, kind, description: &str, guidance: &str| StarterCatalogEntry {
            id: id.to_owned(),
            display_name: name.to_owned(),
            category: ConnectorCatalogCategory::DeclarativeTemplate,
            tier: ConnectorTier::Tier2Declarative,
            availability: StarterCatalogAvailability::Ready,
            auth_mode: ConnectorAuthMode::Phase2Declarative,
            requires_app_registration: false,
            description: description.to_owned(),
            default_url: None,
            transport: "http".to_owned(),
            oauth_supported: false,
            byo_client_id_supported: false,
            requires_draft_to_send_approval: false,
            macos_only: false,
            guidance_note: Some(guidance.to_owned()),
            channel_platform: None,
            phase2_recipe_kind: Some(kind),
            topic: None,
            featured: false,
            unavailable_reason: None,
            managed_oauth_client: false,
        };
    vec![
        template(
            REST,
            "REST API",
            DeclarativeRecipeKind::GenericRestApiKey,
            "Read JSON from a REST service with an API key.",
            "Needs a public https address. To change data, import a connector.json that names each request.",
        ),
        template(
            WEBHOOK,
            "Outgoing webhook",
            DeclarativeRecipeKind::InboundOutboundWebhook,
            "Post signed JSON events to one address. Sending needs your approval unless you change that.",
            "Needs a public https address without a secret in it. To receive events, use a routine with a webhook trigger.",
        ),
        template(
            HOME_ASSISTANT,
            "Home Assistant",
            DeclarativeRecipeKind::SmartHomeRest,
            "Read devices and run services in Home Assistant.",
            "Needs a public https address, such as Home Assistant Cloud. Addresses in the home network are refused.",
        ),
    ]
}

/// Looks up both current entries and reserved IDs for installation requests.
pub fn find_catalog_entry(id: &str) -> Option<StarterCatalogEntry> {
    starter_catalog()
        .into_iter()
        .find(|e| e.id == id)
        .or_else(|| declarative_templates().into_iter().find(|e| e.id == id))
        .or_else(|| reserved_entries().into_iter().find(|e| e.id == id))
}

/// Which entries go well with each connected one, best first. Keys and values are catalog ids.
const PAIRS: &[(&str, &[&str])] = &[
    ("linear", &["figma", "sentry"]),
    ("sentry", &["linear"]),
    ("supabase", &["cloudflare"]),
    ("cloudflare", &["supabase"]),
    ("figma", &["linear", "notion"]),
    ("notion", &["google-drive", "google-calendar", "slack"]),
    ("slack", &["notion", "linear", "google-calendar"]),
    ("discord", &["notion"]),
    ("telegram", &["google-calendar", "notion"]),
    ("gmail", &["google-calendar", "google-drive"]),
    ("google-calendar", &["gmail", "google-drive"]),
    ("google-drive", &["google-docs", "google-sheets", "gmail"]),
    ("google-docs", &["google-drive", "google-sheets"]),
    ("google-sheets", &["google-drive", "google-docs"]),
    ("google-slides", &["google-drive", "google-docs"]),
    ("apple-apps", &["google-calendar", "notion"]),
];

/// The access GOAT asks for when it signs in to a catalog app that offers more than GOAT needs.
/// None asks for what the app advertises. Google advertises every permission it has, permanent
/// deletion of mail included, so its entries name the least that covers what they describe, out of
/// what Google documents for each app. A sign-in to one of these never asks for more by itself.
pub fn sign_in_scopes(preset_id: &str) -> Option<&'static [&'static str]> {
    match preset_id {
        "gmail" => Some(&[
            "https://www.googleapis.com/auth/gmail.readonly",
            "https://www.googleapis.com/auth/gmail.compose",
            "https://www.googleapis.com/auth/gmail.modify",
        ]),
        "google-calendar" => Some(&[
            "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
            "https://www.googleapis.com/auth/calendar.events.freebusy",
            "https://www.googleapis.com/auth/calendar.events.readonly",
            "https://www.googleapis.com/auth/calendar.events",
        ]),
        "google-drive" => Some(&[
            "https://www.googleapis.com/auth/drive.readonly",
            "https://www.googleapis.com/auth/drive.file",
        ]),
        "google-docs" => Some(&[
            "https://www.googleapis.com/auth/drive.readonly",
            "https://www.googleapis.com/auth/drive.file",
            "https://www.googleapis.com/auth/documents.readonly",
            "https://www.googleapis.com/auth/documents",
        ]),
        "google-sheets" => Some(&[
            "https://www.googleapis.com/auth/drive.readonly",
            "https://www.googleapis.com/auth/drive.file",
            "https://www.googleapis.com/auth/spreadsheets.readonly",
            "https://www.googleapis.com/auth/spreadsheets",
        ]),
        "google-slides" => Some(&[
            "https://www.googleapis.com/auth/drive.readonly",
            "https://www.googleapis.com/auth/drive.file",
            "https://www.googleapis.com/auth/presentations.readonly",
            "https://www.googleapis.com/auth/presentations",
        ]),
        _ => None,
    }
}

/// The catalog app a server's address belongs to, however the person named it.
pub fn preset_for_url(url: &str) -> Option<String> {
    let host = |raw: &str| url::Url::parse(raw).ok()?.host_str().map(str::to_owned);
    let wanted = host(url)?;
    starter_catalog()
        .into_iter()
        .find(|entry| {
            entry.default_url.as_deref().and_then(host).as_deref() == Some(wanted.as_str())
        })
        .map(|entry| entry.id)
}

/// Most suggestions a snapshot carries.
pub const RECOMMENDED_MAX: usize = 4;

/// Suggestions from what is connected: an entry scores one point per connected app it goes with,
/// and ties keep catalog order. Installed and connected entries are never suggested.
pub fn recommended_ids(
    connectors: &[ConnectorManifestRecord],
    channels: &[ConnectorChannelSummary],
) -> Vec<String> {
    let preset =
        |c: &ConnectorManifestRecord| c.catalog_preset_id.clone().unwrap_or_else(|| c.id.clone());
    let present: std::collections::BTreeSet<String> = connectors
        .iter()
        .map(preset)
        .chain(
            channels
                .iter()
                .filter(|c| c.connected)
                .map(|c| c.platform.clone()),
        )
        .collect();
    let connected: std::collections::BTreeSet<String> = connectors
        .iter()
        .filter(|c| c.enabled && c.onboarding_state == ConnectorOnboardingState::Connected)
        .map(preset)
        .chain(
            channels
                .iter()
                .filter(|c| c.connected)
                .map(|c| c.platform.clone()),
        )
        .collect();
    let mut scored: Vec<(usize, String)> = starter_catalog()
        .into_iter()
        .filter(|entry| entry.unavailable_reason.is_none() && !present.contains(&entry.id))
        .map(|entry| {
            let score = PAIRS
                .iter()
                .filter(|(from, to)| connected.contains(*from) && to.contains(&entry.id.as_str()))
                .count();
            (score, entry.id)
        })
        .filter(|(score, _)| *score > 0)
        .collect();
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    scored.truncate(RECOMMENDED_MAX);
    scored.into_iter().map(|(_, id)| id).collect()
}

/// Whether a configured MCP server called `name` is a connector even without a registry record. IDs added after servers
/// of that name could exist are not in here: such a server stays the person's own until they install the connector.
pub fn reserves_server_name(name: &str) -> bool {
    !ADDED_LATER.contains(&name) && find_catalog_entry(name).is_some()
}

const ADDED_LATER: [&str; 4] = ["miro", OUTLOOK, ONENOTE, TEAMS];

/// IDs an agent may not ask to install: GOAT's own definitions and the integrations that are no connectors.
pub fn is_person_only_id(id: &str) -> bool {
    find_catalog_entry(id).is_some_and(|entry| entry.tier == ConnectorTier::Tier2Declarative)
        || reserved_entries().iter().any(|entry| entry.id == id)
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
        let reserved = reserved_entries();
        assert_eq!(reserved.len(), 1);
        for entry in reserved {
            let id = entry.id;
            assert!(!catalog.iter().any(|entry| entry.id == id));
            assert!(matches!(
                service.install_from_catalog_human(&id, ConnectorPlacement::RemoteUrl),
                Err(RegistryError::NotInstallable(rejected)) if rejected == id
            ));
        }
    }

    #[test]
    fn every_entry_has_a_topic_and_pairs_name_real_entries() {
        let catalog = starter_catalog();
        assert!(catalog.iter().all(|entry| entry.topic.is_some()));
        assert!(catalog.iter().any(|entry| entry.featured));
        let known = |id: &str| catalog.iter().any(|entry| entry.id == id);
        for (from, to) in PAIRS {
            assert!(known(from), "{from}");
            assert!(to.iter().all(|id| known(id) && id != from), "{from}");
        }
    }

    #[test]
    fn recommendations_follow_what_is_connected() {
        let channels = default_channel_summaries(false, false, false);
        assert!(recommended_ids(&[], &channels).is_empty());

        // Slack and Telegram both go with Notion, so it leads. Neither connected one is suggested.
        let channels = default_channel_summaries(true, false, true);
        let ids = recommended_ids(&[], &channels);
        assert_eq!(ids.first().map(String::as_str), Some("notion"));
        assert!(ids.len() <= RECOMMENDED_MAX);
        assert!(!ids.iter().any(|id| id == "slack" || id == "telegram"));

        // An installed app that is not signed in yet is not suggested and suggests nothing.
        let dir = tempfile::tempdir().unwrap();
        let service = ConnectorService::open(dir.path()).unwrap();
        let linear = service
            .install_from_catalog_human("linear", ConnectorPlacement::RemoteUrl)
            .unwrap();
        assert_ne!(linear.onboarding_state, ConnectorOnboardingState::Connected);
        let ids = recommended_ids(std::slice::from_ref(&linear), &channels);
        assert!(!ids.iter().any(|id| id == "linear"));
        assert!(recommended_ids(&[linear], &[]).is_empty());
    }

    #[test]
    fn unavailable_entries_are_never_introduced_or_suggested() {
        let catalog = starter_catalog();
        let blocked: Vec<_> = catalog
            .iter()
            .filter(|entry| entry.unavailable_reason.is_some())
            .collect();
        assert_eq!(
            blocked.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            ["figma", "apple-apps"]
        );
        assert!(blocked.iter().all(|entry| !entry.featured));
        let channels = default_channel_summaries(true, true, true);
        let ids = recommended_ids(&[], &channels);
        assert!(blocked.iter().all(|entry| !ids.contains(&entry.id)));
    }

    #[test]
    fn a_server_is_known_by_its_address_under_any_name() {
        assert_eq!(
            preset_for_url("https://GmailMCP.googleapis.com/mcp/v1?x=1").as_deref(),
            Some("gmail")
        );
        assert_eq!(
            preset_for_url("https://gmailmcp.googleapis.com.evil.dev/mcp"),
            None
        );
        assert_eq!(preset_for_url("not a url"), None);
    }

    #[test]
    fn google_sign_in_never_asks_for_permanent_deletion_or_sending() {
        for entry in starter_catalog() {
            let Some(scopes) = sign_in_scopes(&entry.id) else {
                assert_ne!(entry.category, ConnectorCatalogCategory::GoogleWorkspace);
                continue;
            };
            assert!(!scopes.is_empty());
            assert!(!scopes.contains(&"https://www.googleapis.com/auth/calendar"));
            assert!(!scopes.contains(&"https://www.googleapis.com/auth/drive"));
            assert!(scopes.iter().all(|scope| {
                *scope != "https://mail.google.com/"
                    && !scope.contains("delete")
                    && !scope.contains("gmail.send")
                    && !scope.contains("settings")
                    && !scope.contains("acls")
            }));
        }
    }
}
