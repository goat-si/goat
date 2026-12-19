import Testing
@testable import GoatMobileiOSCore

@Suite("Provider error sanitization")
struct SettingsProviderErrorSanitizationTests {
    @Test func hidesTransportDumpsButKeepsCleanHostMessages() {
        let fallback = "Could not update provider sign-in."
        #expect(SettingsProviderErrorText.message(GoatCoreError.rpcFailure(message: "TypeError: internal dump"), fallback: fallback) == fallback)
        #expect(SettingsProviderErrorText.message(GoatCoreError.rpcFailure(message: "Settings changed on another device."), fallback: fallback) == "Settings changed on another device.")
        #expect(SettingsProviderErrorText.message(GoatCoreError.rpcFailure(message: "Try again.\n    at f (file.js:1:2)"), fallback: fallback) == "Try again.")
    }
}
