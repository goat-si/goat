import Testing
@testable import GoatMobileiOSCore

/// A saved secret reference cleared by the server needs a notice (CodexHomeRouteStatus.tsx:95-111,234-250).
@Suite("Provider Home secret reference changes")
struct SettingsProviderHomeSecretTests {
    @Test func reportsSecretReferenceClearedFromConfig() {
        let before: SettingsProviderJSONValue = .object(["config": .object(["token": .object(["provider": .string("vault"), "reference": .string("item")])])])
        let after: SettingsProviderJSONValue = .object(["config": .object([:])])
        #expect(SettingsProviderHomeRoutePlan.referenceCleared(before: before, after: after))
        #expect(!SettingsProviderHomeRoutePlan.referenceCleared(before: before, after: before))
    }
    @Test func missingServerInstanceDoesNotClaimASecretWasCleared() {
        #expect(!SettingsProviderHomeRoutePlan.referenceCleared(before: .object([:]), after: nil))
    }
}
