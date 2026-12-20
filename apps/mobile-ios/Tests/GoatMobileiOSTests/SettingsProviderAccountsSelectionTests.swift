import Testing
@testable import GoatMobileiOSCore

/// Handoff selection: provider-accounts-selection.ts:26-55 on origin/goat2.
@Suite("Provider account handoff selection")
struct SettingsProviderAccountsSelectionTests {
    @Test func requestedInstanceTakesPrecedenceAndIsIncluded() {
        let providers = [
            SettingsProviderSelectionCandidate(instanceID: "a", driver: "codex", authenticated: false, included: true),
            SettingsProviderSelectionCandidate(instanceID: "b", driver: "claudeAgent", authenticated: true, included: false),
        ]
        let selected = SettingsProviderAccountsSelection.select(providers, driver: "codex", instanceID: "b")
        #expect(selected.highlighted?.instanceID == "b")
        #expect(selected.accounts.map(\.instanceID) == ["b", "a"])
    }

    @Test func unknownInstanceFallsBackToFirstUnauthenticatedDriver() {
        let providers = [
            SettingsProviderSelectionCandidate(instanceID: "a", driver: "codex", authenticated: true, included: true),
            SettingsProviderSelectionCandidate(instanceID: "b", driver: "codex", authenticated: false, included: true),
        ]
        let selected = SettingsProviderAccountsSelection.select(providers, driver: "codex", instanceID: "missing")
        #expect(selected.highlighted?.instanceID == "b")
        #expect(selected.accounts.map(\.instanceID) == ["b", "a"])
    }

    @Test func noRequestDoesNotHighlightAndExcludesUnsupportedProviders() {
        let providers = [SettingsProviderSelectionCandidate(instanceID: "a", driver: "codex", authenticated: false, included: false)]
        let selected = SettingsProviderAccountsSelection.select(providers, driver: nil, instanceID: nil)
        #expect(selected.highlighted == nil)
        #expect(selected.accounts.isEmpty)
    }
    @Test func requestedEnvironmentMovesFirstWithoutRemovingOthers() {
        #expect(SettingsProviderAccountsSelection.orderEnvironments(["a", "b", "c"], requested: "c") == ["c", "a", "b"])
        #expect(SettingsProviderAccountsSelection.orderEnvironments(["a", "b"], requested: "missing") == ["a", "b"])
    }

    @Test func providerAccountsIsReachableAsAPage() {
        #expect(SettingsRouteName.settingsProviderAccounts.owner == .page)
    }

    @Test func fallsBackToFirstAuthenticatedAccountWhenNoneNeedsSignIn() {
        let providers = [
            SettingsProviderSelectionCandidate(instanceID: "a", driver: "codex", authenticated: true, included: true),
            SettingsProviderSelectionCandidate(instanceID: "b", driver: "codex", authenticated: true, included: true),
        ]
        let selected = SettingsProviderAccountsSelection.select(providers, driver: "codex", instanceID: nil)
        #expect(selected.highlighted?.instanceID == "a")
        #expect(selected.accounts.map(\.instanceID) == ["a", "b"])
    }

    @Test func missingAccountPromptExplainsWhereToAddIt() {
        #expect(SettingsProviderAccountsSelection.prompt(foundLabel: "Claude", requestedLabel: "Claude") == "Set up Claude.")
        #expect(SettingsProviderAccountsSelection.prompt(foundLabel: nil, requestedLabel: "Claude") == "Claude isn't on this environment yet. Add it in web or desktop Settings, then sign in here.")
        #expect(SettingsProviderAccountsSelection.prompt(foundLabel: nil, requestedLabel: nil) == "The agent asked you to set up a provider on this environment.")
    }

}
