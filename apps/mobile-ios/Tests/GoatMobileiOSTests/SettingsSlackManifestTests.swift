import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Slack manifest")
struct SettingsSlackManifestTests {
    @Test func minimalManifestIncludesOnlySelectedToolScopes() {
        let options = SettingsSlackToolOptIns(members: true, history: false, search: true, historyChannelIDs: [])
        let manifest = SettingsSlackManifest(preset: .minimal, options: options)
        #expect(manifest.botScopes.contains("users:read"))
        #expect(!manifest.botScopes.contains("channels:history"))
        #expect(manifest.userScopes == ["search:read"])
        #expect(manifest.yaml.contains("agent_view:"))
        #expect(manifest.createURL.host == "api.slack.com")
    }
    @Test func slackHistoryChannelIDsFollowSlackFormat() {
        #expect(SettingsSlackManifest.isValidChannelID("C12345678"))
        #expect(SettingsSlackManifest.isValidChannelID("G12345678"))
        #expect(!SettingsSlackManifest.isValidChannelID("C123"))
        #expect(!SettingsSlackManifest.isValidChannelID("U12345678"))
    }
}
