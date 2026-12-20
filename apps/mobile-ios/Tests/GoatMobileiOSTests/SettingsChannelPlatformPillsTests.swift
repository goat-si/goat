import Foundation
import Testing
@testable import GoatMobileiOSCore

/// P19K-01: RN's Channels platform filter is a wrapping row of pill tabs, All first
/// (SettingsChannelsRouteScreen.tsx:148-180).
@Suite("Settings Channels platform pills")
struct SettingsChannelPlatformPillsTests {
    @Test func optionsAreAllThenEachPlatformInOrder() {
        let options = SettingsChannelPlatformPills.options(SettingsBotChannelPlatform.allCases)
        #expect(options.map(\.label) == ["All", "Slack", "Discord", "Telegram"])
        #expect(options.map(\.platform) == [nil, .slack, .discord, .telegram])
    }
}
