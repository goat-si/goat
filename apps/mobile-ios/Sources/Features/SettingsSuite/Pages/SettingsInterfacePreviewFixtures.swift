import Foundation

#if DEBUG
@MainActor
enum SettingsInterfacePreviewFixtures {
    private static func preferences(_ change: (inout SettingsPreferenceDocument) -> Void = { _ in }) -> SettingsPreferences {
        let preferences = SettingsPreferences(storage: MemoryPreferenceStorage())
        preferences.update(change)
        return preferences
    }

    static func appearancePopulated() -> SettingsAppearancePageModel {
        let preferences = preferences {
            $0.themeMode = .dark
            $0.baseFontSize = 18
            $0.terminalFontSize = 12
            $0.codeFontSize = 14
            $0.codeWordBreak = true
            $0.mathRenderingEnabled = true
            $0.syncHostTheme = true
            $0.lightThemeId = "grove"
            $0.darkThemeId = "grove"
            $0.themeId = "grove"
        }
        return SettingsAppearancePageModel(
            preferences: preferences,
            hostAppearance: SettingsHostAppearance(themeID: "grove", environmentThemeID: "grove", hasLayout: true)
        )
    }

    static func appearanceDefaults() -> SettingsAppearancePageModel {
        SettingsAppearancePageModel(preferences: preferences())
    }

    static func language() -> SettingsLanguagePageModel {
        SettingsLanguagePageModel(preferences: preferences { $0.language = "ko" })
    }

    static func keyboard() -> SettingsKeyboardPageModel {
        SettingsKeyboardPageModel(preferences: preferences())
    }

    static func microphoneGranted() -> SettingsMicrophonePageModel {
        let preferences = preferences {
            $0.microphones = [SettingsMicrophoneEntry(kind: .bluetooth, uid: "air", name: "AirPods Pro")]
        }
        return SettingsMicrophonePageModel(preferences: preferences, permission: .granted)
    }

    static func microphoneDenied() -> SettingsMicrophonePageModel {
        SettingsMicrophonePageModel(preferences: preferences(), permission: .denied)
    }

    static func projectGrouping() -> SettingsProjectGroupingPageModel {
        SettingsProjectGroupingPageModel(preferences: preferences { $0.projectGroupingMode = .repositoryPath })
    }

    static func threadBehavior() -> SettingsThreadBehaviorPageModel {
        let preferences = preferences {
            $0.showGoatBotThreads = true
            $0.toolCallVisibility = .hideSuccessful
        }
        return SettingsThreadBehaviorPageModel(preferences: preferences)
    }

    static func followUps() -> SettingsFollowUpsPageModel {
        SettingsFollowUpsPageModel(preferences: preferences { $0.followUpBehavior = .queue })
    }
}
#endif

