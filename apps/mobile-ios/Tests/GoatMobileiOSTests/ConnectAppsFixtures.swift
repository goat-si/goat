import Foundation
@testable import GoatMobileiOSCore

/// Connector values shaped like the ones crates/goat2-host-connectors sends.
enum ConnectAppsFixtures {
    static func connector(
        _ id: String, name: String? = nil, state: String = "connected", health: String = "healthy", enabled: Bool = true,
        oauth: Bool = true, surfaceHash: String? = "hash", accounts: [SettingsConnectorAccount] = [], preset: String? = nil, detail: String? = nil
    ) -> SettingsBotConnector {
        SettingsBotConnector(
            id: id, displayName: name ?? id.capitalized, enabled: enabled, onboardingState: state, health: health, healthDetail: detail,
            oauthSupported: oauth, surfaceHash: surfaceHash, catalogPresetID: preset ?? id, accounts: accounts
        )
    }

    static func account(needsSignIn: Bool = false, label: String = "default", email: String? = nil) -> SettingsConnectorAccount {
        SettingsConnectorAccount(id: "default", label: label, authKind: "oauth", isDefault: true, needsSignIn: needsSignIn, email: email)
    }

    static func entry(
        _ id: String, _ name: String, auth: String = "oauth_dcr", oauth: Bool = true, mac: Bool = false, channel: String? = nil,
        topic: String? = nil, featured: Bool = false, unavailable: String? = nil, managed: Bool = false
    ) -> SettingsConnectorCatalogEntry {
        SettingsConnectorCatalogEntry(
            id: id, displayName: name, summary: "Via official \(name) MCP.", authMode: auth, macOSOnly: mac, oauthSupported: oauth,
            channelPlatform: channel, topic: topic, featured: featured, unavailableReason: unavailable, managedOAuthClient: managed
        )
    }

    /// The 16 entries of the host catalog (crates/goat2-host-connectors/src/catalog.rs) with the agreed reasons, and
    /// without topics or picks.
    static let entries: [SettingsConnectorCatalogEntry] = [
        entry("notion", "Notion"), entry("linear", "Linear"), entry("figma", "Figma", unavailable: "needs_provider_approval"), entry("sentry", "Sentry"),
        entry("supabase", "Supabase"), entry("cloudflare", "Cloudflare"),
        entry("gmail", "Gmail", auth: "oauth_byo_client_id"), entry("google-calendar", "Google Calendar", auth: "oauth_byo_client_id"),
        entry("google-drive", "Google Drive", auth: "oauth_byo_client_id"), entry("google-docs", "Google Docs", auth: "oauth_byo_client_id"),
        entry("google-sheets", "Google Sheets", auth: "oauth_byo_client_id"), entry("google-slides", "Google Slides", auth: "oauth_byo_client_id"),
        entry("apple-apps", "Apple Apps (macOS)", auth: "local_stdio", oauth: false, mac: true, unavailable: "not_released"),
        entry("slack", "Slack", auth: "first_party_channel", oauth: false, channel: "slack"),
        entry("discord", "Discord", auth: "first_party_channel", oauth: false, channel: "discord"),
        entry("telegram", "Telegram", auth: "first_party_channel", oauth: false, channel: "telegram"),
    ]

    /// The AI a computer names once it can record and enforce the answer about Google data.
    static let ai = SettingsGoogleAITransfer(policy: .personalPlan, providerID: "codex", fingerprint: "fp-fixture")

    /// A computer that may offer Google apps to an app that can ask before a sign-out deletes. ConnectAppsGoogleGateTests covers the others.
    static func catalog(
        _ entries: [SettingsConnectorCatalogEntry] = entries, phoneCanInstall: Bool = false, ownClientIDs: Set<String> = []
    ) -> SettingsConnectorCatalog {
        SettingsConnectorCatalog(entries: entries, phoneCanInstall: phoneCanInstall, ownClientIDs: ownClientIDs, aiTransfer: ai, googleDisconnectPurgeSupported: true, googleDisconnectPurgeConfirmationUIImplemented: true)
    }

    static func builtIns(connected: Set<String> = []) -> [SettingsConnectorBuiltIn] {
        ["slack": "Slack", "discord": "Discord", "telegram": "Telegram"].sorted { $0.key < $1.key }
            .map { SettingsConnectorBuiltIn(platform: $0.key, displayName: $0.value, connected: connected.contains($0.key)) }
    }

    /// The answer of a computer that still lists GitHub as an app to connect, read the way the app reads it.
    static func olderComputer(_ connectors: [SettingsBotConnector] = []) -> SettingsBotConnectorsSnapshot {
        let github = entry("github", "GitHub", auth: "first_party_channel", oauth: false, channel: "github")
        let catalog = ([github] + entries).map { entry -> [String: Any] in
            var raw: [String: Any] = [
                "id": entry.id, "displayName": entry.displayName, "authMode": entry.authMode, "availability": "ready",
                "oauthSupported": entry.oauthSupported, "macosOnly": entry.macOSOnly,
            ]
            raw["channelPlatform"] = entry.channelPlatform
            raw["unavailableReason"] = entry.unavailableReason
            return raw
        }
        let channels: [[String: Any]] = [("github", "GitHub", true), ("slack", "Slack", true), ("discord", "Discord", false), ("telegram", "Telegram", false)]
            .map { ["platform": $0.0, "displayName": $0.1, "connected": $0.2] }
        return .detailed(
            connectors: connectors, bots: [], grants: [], approvals: [], builtIns: LiveGoatCoreClient.parseConnectorBuiltIns(channels),
            catalog: LiveGoatCoreClient.parseConnectorCatalog(["machineId": "m", "catalog": catalog])
        )
    }

    static func installApproval(_ connectorID: String) -> SettingsConnectorApproval {
        SettingsConnectorApproval(id: "ap", hash: "h", connectorID: connectorID, origin: nil, details: .install(
            displayName: connectorID, serverURL: nil, command: nil, arguments: [], allowedDomains: [], scopes: [], readTools: [], writeTools: [],
            externalSendTools: []
        ))
    }

    static func snapshot(
        _ connectors: [SettingsBotConnector], channels: Set<String> = [], phoneCanInstall: Bool = false, approvals: [SettingsConnectorApproval] = [],
        transfer: SettingsGoogleAITransfer? = nil, perBot: [String: SettingsGoogleAITransfer] = [:], bots: [SettingsConnectorBot] = [],
        reviewTools: [String: [String]] = [:], botsAreKnown: Bool = true, purges: Bool = true
    ) -> SettingsBotConnectorsSnapshot {
        .detailed(
            connectors: connectors, bots: bots, grants: [], approvals: approvals, builtIns: builtIns(connected: channels),
            catalog: SettingsConnectorCatalog(entries: entries, phoneCanInstall: phoneCanInstall, reviewTools: reviewTools, aiTransfer: transfer, aiTransferPerBot: perBot, botsAreKnown: botsAreKnown, googleDisconnectPurgeSupported: purges, googleDisconnectPurgeConfirmationUIImplemented: true)
        )
    }
}
