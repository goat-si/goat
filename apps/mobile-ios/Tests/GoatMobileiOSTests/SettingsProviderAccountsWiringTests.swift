import Testing
@testable import GoatMobileiOSCore

/// Settings > Provider accounts on a GOAT 2 host. RN hides the hub row there (SettingsRouteScreen.logic.ts:71-90) but
/// the route stays reachable (GoatBotScreen.tsx:256, HumanHandoffCard.tsx:258, MobileMediaStudioScreen.tsx:180,
/// SettingsEnvironmentDetailRouteScreen.tsx:571), and the screen lists the environments the one Settings filter
/// selects (SettingsProviderAccountsRouteScreen.tsx:67-75, settings-environment-filter.tsx).
@MainActor
@Suite("Settings provider accounts wiring")
struct SettingsProviderAccountsWiringTests {
    private func context(_ store: SettingsScopeStore) -> SettingsPageContext {
        SettingsPageContext(client: PreviewGoatCoreClient(), preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .dev, machines: { [] }, scope: store)
    }

    @Test func routeIsARegisteredPage() {
        #expect(SettingsRouteName.settingsProviderAccounts.owner == .page)
        #expect(SettingsPageDestinations.live(context(SettingsScopeStore())).canOpen(.settingsProviderAccounts))
    }

    /// P16M-02: a client that cannot serve the provider-account calls gets no route, so Media Studio's setup link and
    /// every other entry stay hidden instead of opening a page that can only fail.
    @Test func routeStaysUnregisteredWhenTheClientCannotServeProviderAccounts() {
        let live = SettingsPageContext(client: UnconfiguredGoatCoreClient(), preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .dev, machines: { [] }, scope: SettingsScopeStore())
        #expect(!SettingsPageDestinations.live(live).canOpen(.settingsProviderAccounts))
        #expect(!UnconfiguredGoatCoreClient().canLoadProviderAccounts)
        #expect(PreviewGoatCoreClient().canLoadProviderAccounts)
    }

    @Test func pageReadsTheSharedSettingsScope() {
        let store = SettingsScopeStore()
        let scope = SettingsProviderAccountsScope.shared(context(store))
        #expect(scope.selectedEnvironmentIDs() == nil, "every connected environment until the filter narrows")
        store.selection.toggleEnvironment("studio", connected: ["studio", "pi"], known: ["studio", "pi"])
        #expect(scope.selectedEnvironmentIDs() == ["pi"])
        store.selection.reset()
        #expect(scope.selectedEnvironmentIDs() == nil)
    }
}
