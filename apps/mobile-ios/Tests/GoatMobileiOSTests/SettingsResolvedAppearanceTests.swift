import SwiftUI
import Testing
@testable import GoatMobileiOSCore

/// What the app root applies from the preference document (RN AppearancePreferencesProvider).
@MainActor
@Suite("Settings resolved appearance")
struct SettingsResolvedAppearanceTests {
    @Test func systemModeFollowsTheDeviceAndDefaultThemesAreStock() {
        let appearance = SettingsPreferenceDocument().appearance
        #expect(appearance.colorScheme == nil)
        #expect(appearance.theme(for: .light) == .stock)
        #expect(appearance.theme(for: .dark) == .stock)
    }

    @Test func savedModeAndPerAppearanceThemesReachTheRoot() {
        let storage = MemoryPreferenceStorage()
        let preferences = SettingsPreferences(storage: storage)
        preferences.update { $0.themeMode = .dark; $0.lightThemeId = "grove"; $0.darkThemeId = "ocean" }
        let appearance = SettingsPreferences(storage: storage).document.appearance
        #expect(appearance.colorScheme == .dark)
        #expect(appearance.theme(for: .light) == .grove)
        #expect(appearance.theme(for: .dark) == .ocean)
    }

    @Test func textSizeMapsToTheNearestDynamicTypeStepOnlyWhenChosen() {
        #expect(SettingsPreferenceDocument().appearance.dynamicTypeSize == nil)
        func size(_ base: Int) -> DynamicTypeSize? {
            var document = SettingsPreferenceDocument()
            document.baseFontSize = base
            return document.appearance.dynamicTypeSize
        }
        #expect(size(16) == .large)
        #expect(size(11) == .xSmall)
        #expect(size(15) == .medium)
        #expect(size(19) == .xxLarge)
        #expect(size(22) == .xxxLarge)
    }
}
