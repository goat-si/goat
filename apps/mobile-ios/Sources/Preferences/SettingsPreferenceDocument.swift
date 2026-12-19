import Foundation

/// Return key behaviour in the composer (RN lib/composerEnterBehavior.ts).
public enum ComposerEnterBehavior: String, CaseIterable, Sendable, Equatable {
    case send
    case newline
}

/// What a message sent while the agent runs does (RN lib/followUpBehavior.ts).
public enum FollowUpBehavior: String, CaseIterable, Sendable, Equatable {
    case queue
    case steer
}

/// Sidebar project grouping (RN SidebarProjectGroupingMode).
public enum ProjectGroupingMode: String, CaseIterable, Sendable, Equatable {
    case repository
    case repositoryPath = "repository_path"
    case separate
}

/// The device's preference document, field for field with RN's `Preferences` (mobile-preferences.ts:126-189).
///
/// Every field is optional like RN's: an absent field means "use the default", and the `resolved…` accessors
/// apply RN's defaults. The store keeps fields this type does not know, so other features can add their own.
public struct SettingsPreferenceDocument: Equatable, Sendable {
    public var language: String?
    public var composerEnterBehavior: ComposerEnterBehavior?
    public var followUpBehavior: FollowUpBehavior?
    public var projectGroupingMode: ProjectGroupingMode?
    public var useLastProjectForNewThreads: Bool?
    public var showGoatBotThreads: Bool?
    public var workingShelfEnabled: Bool?
    public var goatBotLocalAlerts: Bool?
    public var onboardingChecklistDismissed: Bool?

    public init() {}

    /// RN DEFAULT_LOCALE "en" (I18nProvider.tsx:92).
    public var resolvedLanguage: String { language ?? "en" }
    /// RN DEFAULT_COMPOSER_ENTER_BEHAVIOR (composerEnterBehavior.ts:3).
    public var resolvedComposerEnterBehavior: ComposerEnterBehavior { composerEnterBehavior ?? .send }
    /// RN DEFAULT_FOLLOW_UP_BEHAVIOR (followUpBehavior.ts:5).
    public var resolvedFollowUpBehavior: FollowUpBehavior { followUpBehavior ?? .steer }
    /// RN resolveMobileProjectGroupingSettings (project-grouping.logic.ts:15-17).
    public var resolvedProjectGroupingMode: ProjectGroupingMode { projectGroupingMode ?? .repository }
    /// RN reads `useLastProjectForNewThreads !== false` (SettingsThreadsRouteScreen.tsx).
    public var resolvedUseLastProjectForNewThreads: Bool { useLastProjectForNewThreads ?? true }
    /// RN reads `showGoatBotThreads === true`.
    public var resolvedShowGoatBotThreads: Bool { showGoatBotThreads ?? false }
    /// RN reads `workingShelfEnabled !== false`.
    public var resolvedWorkingShelfEnabled: Bool { workingShelfEnabled ?? true }
    /// RN reads `goatBotLocalAlerts !== false`.
    public var resolvedGoatBotLocalAlerts: Bool { goatBotLocalAlerts ?? true }
    /// RN reads `onboardingChecklistDismissed === true`.
    public var resolvedOnboardingChecklistDismissed: Bool { onboardingChecklistDismissed ?? false }
}

extension SettingsPreferenceDocument {
    /// Reads the known fields from a decoded JSON object. Values of the wrong type count as absent.
    init(jsonObject object: [String: Any]) {
        self.init()
        language = object["language"] as? String
        composerEnterBehavior = (object["composerEnterBehavior"] as? String).flatMap(ComposerEnterBehavior.init(rawValue:))
        followUpBehavior = (object["followUpBehavior"] as? String).flatMap(FollowUpBehavior.init(rawValue:))
        projectGroupingMode = (object["projectGroupingMode"] as? String).flatMap(ProjectGroupingMode.init(rawValue:))
        useLastProjectForNewThreads = object["useLastProjectForNewThreads"] as? Bool
        showGoatBotThreads = object["showGoatBotThreads"] as? Bool
        workingShelfEnabled = object["workingShelfEnabled"] as? Bool
        goatBotLocalAlerts = object["goatBotLocalAlerts"] as? Bool
        onboardingChecklistDismissed = object["onboardingChecklistDismissed"] as? Bool
    }

    /// Writes the known fields over `object`, removing a key whose field is nil and keeping every other key.
    func merged(into object: [String: Any]) -> [String: Any] {
        var result = object
        func put(_ key: String, _ value: Any?) {
            if let value { result[key] = value } else { result.removeValue(forKey: key) }
        }
        put("language", language)
        put("composerEnterBehavior", composerEnterBehavior?.rawValue)
        put("followUpBehavior", followUpBehavior?.rawValue)
        put("projectGroupingMode", projectGroupingMode?.rawValue)
        put("useLastProjectForNewThreads", useLastProjectForNewThreads)
        put("showGoatBotThreads", showGoatBotThreads)
        put("workingShelfEnabled", workingShelfEnabled)
        put("goatBotLocalAlerts", goatBotLocalAlerts)
        put("onboardingChecklistDismissed", onboardingChecklistDismissed)
        return result
    }
}
