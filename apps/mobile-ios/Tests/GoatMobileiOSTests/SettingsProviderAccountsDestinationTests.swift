import SwiftUI
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Provider accounts destination")
struct SettingsProviderAccountsDestinationTests {
    @Test func scopedBuilderRegistersTheRequestedRoute() {
        let context = SettingsPageContext(client: PreviewGoatCoreClient(), preferences: SettingsPreferences(storage: MemoryPreferenceStorage()), identity: .preview, machines: { [] })
        let scope = SettingsProviderAccountsScope(selectedEnvironmentIDs: { nil }, menu: { AnyView(EmptyView()) })
        let builders = SettingsPageDestinations.providerAccountsBuilders(context, scope: scope)
        #expect(builders[.settingsProviderAccounts] != nil)
    }
}
