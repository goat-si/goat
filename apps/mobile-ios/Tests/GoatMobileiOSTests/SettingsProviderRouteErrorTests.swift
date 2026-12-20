import Testing
@testable import GoatMobileiOSCore

/// RN providerInstanceDisplay.ts:197-207 maps host route refusal codes to actionable messages.
@Suite("Provider Home route errors")
struct SettingsProviderRouteErrorTests {
    @Test func busyAndStaleCodesGetTheRNCopy() {
        let fallback = "Could not update OpenCodex Home settings."
        #expect(SettingsProviderErrorText.homeMessage(SettingsProviderRouteError(code: "provider_instance_busy", message: "busy"), fallback: fallback) == "Wait for this instance's active turns to finish before changing its model route.")
        #expect(SettingsProviderErrorText.homeMessage(SettingsProviderRouteError(code: "provider_instance_stale", message: "stale"), fallback: fallback) == "Settings changed on another device. Review them and try again.")
        #expect(SettingsProviderErrorText.homeMessage(SettingsProviderRouteError(code: "other", message: "Provider unavailable."), fallback: fallback) == "Provider unavailable.")
    }
}
