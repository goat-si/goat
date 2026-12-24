import Foundation

// RN: mobileBotChannels.ts:156-237.
enum SettingsChannelPresentation {
    static func subtitle(_ platform: SettingsBotChannelPlatform) -> String {
        switch platform {
        case .slack: "Connect one or more Slack workspaces with 1-Click OAuth."
        case .discord: "Add GOAT to a Discord server with 1-Click OAuth2."
        case .telegram: "Open @trygoat_ai_bot in Telegram to pair a DM or group chat."
        }
    }
    /// MobileBotChannelsParts.tsx:386-390.
    static func linkedAccounts(_ count: Int) -> String { count == 1 ? "1 linked account" : "\(count) linked accounts" }
    /// MobileBotChannelsParts.tsx:361-363 (the accessibility label stays "Copy the link command").
    static func copyLinkLabel(command: String) -> String { "Copy \"\(command)\"" }
    /// MobileBotChannelsParts.tsx:369.
    static let openTelegramLabel = "Open in Telegram"
    /// MobileBotChannelsByobParts.tsx:436-442.
    static func customBotSaveLabel(editing: Bool, saving: Bool) -> String {
        saving ? "Saving..." : editing ? "Update bot token" : "Add custom bot"
    }
    static func connectLabel(_ platform: SettingsBotChannelPlatform, count: Int) -> String {
        switch platform {
        case .slack: count > 0 ? "Add Slack Workspace" : "Connect Slack Workspace"
        case .discord: count > 0 ? "Add Discord Server" : "Connect Discord"
        case .telegram: count > 0 ? "Link Another Telegram Chat" : "Connect Telegram"
        }
    }
    static func linkCommand(code: String, platform: SettingsBotChannelPlatform, mode: String) -> String {
        let trimmed = code.trimmingCharacters(in: .whitespacesAndNewlines)
        if platform == .telegram { return "/start " + trimmed }
        if platform == .discord && mode == "oauthManaged" { return "/link " + trimmed }
        return "link " + trimmed
    }
    static func redact(_ text: String) -> String {
        var value = text
        let patterns = [
            "(?i)\\b(?:xapp|xox[a-z])-[A-Za-z0-9-]*", "(?i)\\b[0-9a-f]{32}\\b",
            "\\b[A-Za-z0-9_-]{20,}\\.[A-Za-z0-9_-]{4,}\\.[A-Za-z0-9_-]{20,}\\b",
            "\\b[0-9]{6,12}:[A-Za-z0-9_-]{25,}\\b",
            "(?i)(handoff_?code|handoff|bot_?token|app_?token|signing_?secret|public_?key)=[^\\s&\"']+",
        ]
        for pattern in patterns { value = value.replacingOccurrences(of: pattern, with: "[redacted]", options: .regularExpression) }
        return value
    }
    static func access(authMode: String, runtimeMode: String?) -> String {
        guard authMode == "workspace" else { return "Linked accounts only" }
        let mode: String
        switch runtimeMode {
        case "full-access": mode = "Full Access"
        case "auto": mode = "Auto"
        case "auto-accept-edits": mode = "Auto-accept edits"
        case "approval-required": mode = "Approval required"
        default: mode = "Custom"
        }
        return "Everyone in the workspace: \(mode)"
    }
    /// Why the list could not be read: what the computer said, without tokens or transport details.
    static func loadFailure(_ error: any Error) -> String {
        let general = "The action could not be completed. Try again."
        guard error is GoatCoreError else { return general }
        return redact(GoatCoreError.userFacingMessage(for: error, fallback: general))
    }
    static func slackError(_ error: String) -> String {
        switch error.trimmingCharacters(in: .whitespacesAndNewlines) {
        case "token_revoked": "Slack revoked the token. Paste a new one."
        case "app_uninstalled": "The Slack app was uninstalled from the workspace."
        case "invalid_token": "Slack rejected the token."
        case "missing_token": "A token is missing."
        case "owner_missing": "The computer has no owner account for Slack."
        case "workspace_mismatch": "The tokens belong to different workspaces."
        case "lease_conflict": "Another computer holds the Slack connection."
        default: redact(error)
        }
    }
    static func errorDescription(_ error: String) -> String {
        switch error.trimmingCharacters(in: .whitespacesAndNewlines) {
        case "token_revoked": "Credentials were revoked. Reconnect or update tokens on desktop."
        case "app_uninstalled": "The bot app was removed from the workspace or server."
        case "invalid_token": "The platform rejected the credentials."
        case "missing_token": "Credentials are missing for this connection."
        case "owner_missing": "This computer has no owner account linked for channel OAuth."
        case "workspace_mismatch": "Tokens belong to different workspaces."
        case "lease_conflict": "Another computer currently holds this channel connection."
        default: redact(error)
        }
    }
    static func attachmentDescription(_ connection: SettingsBotChannelConnection) -> String? {
        if let note = connection.attachmentNote, !note.isEmpty { return redact(note) }
        guard let inbound = connection.inboundDirect, let outbound = connection.outboundDirect else { return nil }
        if inbound && outbound { return "Direct inbound and outbound file transfers enabled (0 B bridge egress)." }
        if inbound || outbound { return "Partial direct file transfers enabled; check desktop settings for details." }
        if connection.mode == "oauthManaged" { return "1-Click OAuth keeps 0 B bridge egress: direct file transfers require desktop BYOB mode." }
        return "Direct file transfers are off for this connection."
    }
}
