import Foundation
import Testing

@Suite("Provider accounts page accessibility")
struct SettingsProviderPageAccessibilityTests {
    @Test func topLevelErrorUsesAnnouncingLineAndRetainsRetry() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let page = root.appendingPathComponent("Sources/Features/Settings/ProviderAccounts/SettingsProviderAccountsPage.swift")
        let source = try String(contentsOf: page, encoding: .utf8)
        #expect(source.contains("SettingsProviderErrorLine(text: error)"))
        #expect(source.contains("Button(GoatL10n.sourceText(\"Try again\""))
    }
}
