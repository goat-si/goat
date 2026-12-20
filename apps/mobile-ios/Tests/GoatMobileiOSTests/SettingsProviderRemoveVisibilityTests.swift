import Testing
@testable import GoatMobileiOSCore

/// RN SettingsProviderAccountsRouteScreen.tsx:518-528 leaves removable methods visible but disabled without permission.
@Suite("Provider method visibility")
struct SettingsProviderRemoveVisibilityTests {
    @Test func removableMethodIsVisibleButDisabledWithoutPermission() {
        #expect(SettingsProviderAuthPresentation.showsRemoveMethod(active: false, removable: true))
        #expect(SettingsProviderAuthPresentation.removeMethodDisabled(disabled: false, canRemove: false))
        #expect(!SettingsProviderAuthPresentation.showsRemoveMethod(active: true, removable: true))
        #expect(!SettingsProviderAuthPresentation.showsRemoveMethod(active: false, removable: false))
    }
}
