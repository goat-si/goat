import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings channel presentation")
struct SettingsChannelPresentationTests {
    @Test func linkCommandsMatchPlatformAndMode() {
        #expect(SettingsChannelPresentation.linkCommand(code: " XYZ ", platform: .telegram, mode: "byob") == "/start XYZ")
        #expect(SettingsChannelPresentation.linkCommand(code: "XYZ", platform: .discord, mode: "oauthManaged") == "/link XYZ")
        #expect(SettingsChannelPresentation.linkCommand(code: "XYZ", platform: .slack, mode: "byob") == "link XYZ")
    }
    @Test func addingConnectionsChangesPlatformCallToAction() {
        #expect(SettingsChannelPresentation.connectLabel(.slack, count: 0) == "Connect Slack Workspace")
        #expect(SettingsChannelPresentation.connectLabel(.slack, count: 1) == "Add Slack Workspace")
    }
}

extension SettingsChannelPresentationTests {
    @Test func channelHostErrorsRedactCredentialShapes() {
        let raw = "bot_token=fixture-value and " + "xoxb-" + "fixture-token"
        let safe = SettingsChannelPresentation.redact(raw)
        #expect(!safe.contains("fixture-value"))
        #expect(!safe.contains("fixture-token"))
        #expect(safe.contains("[redacted]"))
    }
}

extension SettingsChannelPresentationTests {
    @Test func channelErrorsRedactDiscordAndTelegramCredentials() {
        let discord = String(repeating: "a", count: 20) + ".abcd." + String(repeating: "b", count: 20)
        let telegram = "123456:" + String(repeating: "c", count: 25)
        let safe = SettingsChannelPresentation.redact(discord + " " + telegram)
        #expect(!safe.contains(discord))
        #expect(!safe.contains(telegram))
    }
}

extension SettingsChannelPresentationTests {
    @Test func knownSlackCredentialErrorsHaveRecoveryCopy() {
        #expect(SettingsChannelPresentation.slackError("token_revoked") == "Slack revoked the token. Paste a new one.")
        #expect(SettingsChannelPresentation.slackError("invalid_token") == "Slack rejected the token.")
    }
}

extension SettingsChannelPresentationTests {
    @Test func workspaceAccessUsesHumanReadableRuntimeMode() {
        #expect(SettingsChannelPresentation.access(authMode: "workspace", runtimeMode: "auto-accept-edits") == "Everyone in the workspace: Auto-accept edits")
        #expect(SettingsChannelPresentation.access(authMode: "linked", runtimeMode: "full-access") == "Linked accounts only")
    }
}
