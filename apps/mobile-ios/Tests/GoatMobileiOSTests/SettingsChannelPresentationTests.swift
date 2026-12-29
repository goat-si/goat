import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings channel presentation")
struct SettingsChannelPresentationTests {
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
