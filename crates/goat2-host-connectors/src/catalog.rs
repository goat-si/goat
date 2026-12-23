//! Wave 1 Starter Connector Catalog (100% 1st-party OAuth 2.1 / local MCP + unified channels +
//! non-Turing Phase 2 declarative recipe metadata).
//!
//! Every catalog ID conforms to `McpServerName` (`^[a-z0-9][a-z0-9-]{0,39}$`) and declares an
//! honest `ConnectorAuthMode` without false zero-config claims.

use goat2_contracts::{
    ConnectorAuthMode, ConnectorCatalogCategory, ConnectorChannelSummary, ConnectorManifestRecord,
    ConnectorOnboardingState, ConnectorTier, ConnectorTopic, ConnectorUnavailableReason,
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
            topic: Some(ConnectorTopic::Developer),
            featured: true,
            unavailable_reason: None,
            managed_oauth_client: false,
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
            topic: None,
            featured: false,
            unavailable_reason: None,
            managed_oauth_client: false,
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
            topic: None,
            featured: false,
            unavailable_reason: None,
            managed_oauth_client: false,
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
            topic: None,
            featured: false,
            unavailable_reason: None,
            managed_oauth_client: false,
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

/// Which entries go well with each connected one, best first. Keys and values are catalog ids.
const PAIRS: &[(&str, &[&str])] = &[
    ("github", &["linear", "sentry", "cloudflare", "supabase"]),
    ("linear", &["github", "figma", "sentry"]),
    ("sentry", &["github", "linear"]),
    ("supabase", &["github", "cloudflare"]),
    ("cloudflare", &["github", "supabase"]),
    ("figma", &["linear", "notion"]),
    ("notion", &["google-drive", "google-calendar", "slack"]),
    ("slack", &["notion", "linear", "google-calendar"]),
    ("discord", &["github", "notion"]),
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

        // GitHub and Slack both go with Linear, so it leads. Neither connected one is suggested.
        let mut channels = default_channel_summaries(true, false, false);
        channels.push(builtin_github_summary(true));
        let ids = recommended_ids(&[], &channels);
        assert_eq!(ids.first().map(String::as_str), Some("linear"));
        assert!(ids.len() <= RECOMMENDED_MAX);
        assert!(!ids.iter().any(|id| id == "github" || id == "slack"));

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
        let mut channels = default_channel_summaries(true, true, true);
        channels.push(builtin_github_summary(true));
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
