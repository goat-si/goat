import Foundation

/// The device's preference document, field for field with RN Preferences (mobile-preferences.ts:126-189).
///
/// Every field is optional like RN: an absent field means use the default, and the resolved accessors
/// apply RN's defaults. The store keeps fields this type does not know, so other features can add their own.
public struct SettingsPreferenceDocument: Equatable, Sendable {
    public var language: String?
    public var composerEnterBehavior: ComposerEnterBehavior?
    public var followUpBehavior: FollowUpBehavior?
    public var projectGroupingMode: ProjectGroupingMode?
    /// Legacy dual-write (project-grouping.logic.ts:23-29). False means separate when the mode key is absent.
    public var projectGroupingEnabled: Bool?
    public var useLastProjectForNewThreads: Bool?
    /// RN lastThreadProject (mobile-preferences.ts:171): the last non-scratch project a thread was opened in.
    public var lastThreadProject: SettingsThreadProjectRef?
    public var showGoatBotThreads: Bool?
    public var workingShelfEnabled: Bool?
    public var goatBotLocalAlerts: Bool?
    /// RN goatBotRef (mobile-preferences.ts:129): the GOAT Bot this device saved, on its computer.
    public var goatBotRef: SettingsGoatBotRef?
    /// RN goatBotEnvironmentId (mobile-preferences.ts:130-134): the computer picked by hand for GOAT Bot.
    public var goatBotEnvironmentId: String?
    /// What local alerts show on the lock screen (mobile-preferences.ts:143-144); unset means safe_generic.
    public var goatBotLockScreenPreview: GoatBotLockScreenPreview?
    public var onboardingChecklistDismissed: Bool?
    public var onboardingCheckpointJson: String?
    public var voiceTranscriptionEnvironmentId: String?
    public var themeMode: SettingsThemeMode?
    public var themeId: String?
    public var lightThemeId: String?
    public var darkThemeId: String?
    public var syncHostTheme: Bool?
    /// Web clientSettings.appearanceContrast, a percentage. Unset means the default contrast.
    public var appearanceContrast: Int?
    /// Web clientSettings.diffColorScheme.
    public var diffColorScheme: SettingsDiffColorScheme?
    public var baseFontSize: Int?
    /// Legacy alias read by resolveAppearancePreferences when baseFontSize is absent.
    public var markdownFontSize: Int?
    public var terminalFontSize: Double?
    public var codeFontSize: Int?
    public var codeWordBreak: Bool?
    public var pullRequestHideTestFiles: Bool?
    /// Web clientSettings.pullRequestLinksOpenInApp.
    public var pullRequestLinksOpenInApp: Bool?
    public var mathRenderingEnabled: Bool?
    public var microphones: [SettingsMicrophoneEntry]?
    public var toolCallVisibility: SettingsToolCallVisibility?

    public init() {}

    /// Defaults to `"system"` when unset or blank so devices (including Korean `"ko"`) inherit the system locale.
    public var resolvedLanguage: String {
        guard let language else { return "system" }
        let trimmed = language.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? "system" : trimmed
    }
    /// RN DEFAULT_COMPOSER_ENTER_BEHAVIOR (composerEnterBehavior.ts:3).
    public var resolvedComposerEnterBehavior: ComposerEnterBehavior { composerEnterBehavior ?? .send }
    /// RN DEFAULT_FOLLOW_UP_BEHAVIOR (followUpBehavior.ts:5).
    public var resolvedFollowUpBehavior: FollowUpBehavior { followUpBehavior ?? .steer }
    /// RN resolveMobileProjectGroupingSettings (project-grouping.logic.ts:15-17).
    public var resolvedProjectGroupingMode: ProjectGroupingMode {
        if let projectGroupingMode { return projectGroupingMode }
        if projectGroupingEnabled == false { return .separate }
        return .repository
    }
    /// RN reads useLastProjectForNewThreads !== false (SettingsThreadsRouteScreen.tsx).
    public var resolvedUseLastProjectForNewThreads: Bool { useLastProjectForNewThreads ?? true }
    /// RN reads showGoatBotThreads === true.
    public var resolvedShowGoatBotThreads: Bool { showGoatBotThreads ?? false }
    /// RN reads workingShelfEnabled !== false.
    public var resolvedWorkingShelfEnabled: Bool { workingShelfEnabled ?? true }
    /// RN reads goatBotLocalAlerts !== false.
    public var resolvedGoatBotLocalAlerts: Bool { goatBotLocalAlerts ?? true }
    /// Alerts say what the agent said unless the person chose otherwise. A stored value this build does not know hides it.
    public var resolvedGoatBotLockScreenPreview: GoatBotLockScreenPreview { goatBotLockScreenPreview ?? .full }
    /// RN reads onboardingChecklistDismissed === true.
    public var resolvedOnboardingChecklistDismissed: Bool { onboardingChecklistDismissed ?? false }
    /// RN normalizeMobileThemeMode falls back to system.
    public var resolvedThemeMode: SettingsThemeMode { themeMode ?? .system }
    /// RN resolveMobileThemeIds: a missing per-appearance id uses themeId, then goat-code.
    public var resolvedLightThemeID: GoatThemePaletteID {
        SettingsThemeID.palette(lightThemeId) ?? SettingsThemeID.palette(themeId) ?? .stock
    }
    public var resolvedDarkThemeID: GoatThemePaletteID {
        SettingsThemeID.palette(darkThemeId) ?? SettingsThemeID.palette(themeId) ?? .stock
    }
    /// RN syncHostTheme defaults to true.
    public var resolvedSyncHostTheme: Bool { syncHostTheme ?? true }
    /// RN normalizeBaseFontSize. markdownFontSize is the legacy alias (appearancePreferences.ts).
    public var resolvedBaseFontSize: Int {
        SettingsAppearanceMath.clampBase(Double(baseFontSize ?? markdownFontSize ?? SettingsAppearanceMath.defaultBase))
    }
    public var isTerminalFontSizeCustom: Bool { terminalFontSize != nil }
    public var resolvedTerminalFontSize: Double {
        if let terminalFontSize { return SettingsAppearanceMath.clampTerminal(terminalFontSize) }
        return SettingsAppearanceMath.deriveTerminal(base: resolvedBaseFontSize)
    }
    public var isCodeFontSizeCustom: Bool { codeFontSize != nil }
    public var resolvedCodeFontSize: Int {
        if let codeFontSize { return SettingsAppearanceMath.clampCode(Double(codeFontSize)) }
        return SettingsAppearanceMath.deriveCode(base: resolvedBaseFontSize)
    }
    /// RN code word break is on only when stored true.
    public var resolvedCodeWordBreak: Bool { codeWordBreak == true }
    /// RN Hide test files preference (`usePullRequestFileFilter.ts:11-12`).
    public var resolvedPullRequestHideTestFiles: Bool { pullRequestHideTestFiles == true }
    /// Pull request and issue links open in the app unless this is off, as on Web.
    public var resolvedPullRequestLinksOpenInApp: Bool { pullRequestLinksOpenInApp ?? true }
    /// RN mathRenderingEnabled !== false.
    public var resolvedMathRenderingEnabled: Bool { mathRenderingEnabled != false }
    /// RN tool call visibility defaults to showAll (ToolCallVisibilitySection.tsx).
    public var resolvedToolCallVisibility: SettingsToolCallVisibility { toolCallVisibility ?? .showAll }
    /// RN microphoneOrder fills in the four kind rows (microphonePriority.ts).
    public var resolvedMicrophones: [SettingsMicrophoneEntry] {
        SettingsMicrophoneOrder.resolved(microphones ?? [])
    }
}

extension SettingsPreferenceDocument {
    /// Reads the known fields from a decoded JSON object. Values of the wrong type count as absent.
    init(jsonObject object: [String: Any]) {
        self.init()
        language = object["language"] as? String
        composerEnterBehavior = (object["composerEnterBehavior"] as? String).flatMap(ComposerEnterBehavior.init(rawValue:))
        followUpBehavior = (object["followUpBehavior"] as? String).flatMap(FollowUpBehavior.init(rawValue:))
        projectGroupingMode = (object["projectGroupingMode"] as? String).flatMap(ProjectGroupingMode.init(rawValue:))
        projectGroupingEnabled = object["projectGroupingEnabled"] as? Bool
        useLastProjectForNewThreads = object["useLastProjectForNewThreads"] as? Bool
        if let last = object["lastThreadProject"] as? [String: Any],
           let environmentId = last["environmentId"] as? String, let projectId = last["projectId"] as? String {
            lastThreadProject = SettingsThreadProjectRef(environmentId: environmentId, projectId: projectId)
        }
        showGoatBotThreads = object["showGoatBotThreads"] as? Bool
        workingShelfEnabled = object["workingShelfEnabled"] as? Bool
        goatBotLocalAlerts = object["goatBotLocalAlerts"] as? Bool
        goatBotRef = SettingsGoatBotRef(jsonObject: object["goatBotRef"])
        if let picked = object["goatBotEnvironmentId"] as? String, !picked.isEmpty { goatBotEnvironmentId = picked }
        goatBotLockScreenPreview = (object["goatBotLockScreenPreview"] as? String).map { GoatBotLockScreenPreview(rawValue: $0) ?? .safeGeneric }
        onboardingChecklistDismissed = object["onboardingChecklistDismissed"] as? Bool
        onboardingCheckpointJson = object["onboardingCheckpointJson"] as? String
        if let voiceEnv = object["voiceTranscriptionEnvironmentId"] as? String, !voiceEnv.isEmpty {
            voiceTranscriptionEnvironmentId = voiceEnv
        }
        themeMode = (object["themeMode"] as? String).flatMap(SettingsThemeMode.init(rawValue:))
        themeId = SettingsThemeID.canonical(object["themeId"] as? String)
        lightThemeId = SettingsThemeID.canonical(object["lightThemeId"] as? String)
        darkThemeId = SettingsThemeID.canonical(object["darkThemeId"] as? String)
        syncHostTheme = object["syncHostTheme"] as? Bool
        appearanceContrast = Self.wholeNumber(object["appearanceContrast"])
        diffColorScheme = (object["diffColorScheme"] as? String).flatMap(SettingsDiffColorScheme.init(rawValue:))
        baseFontSize = Self.wholeNumber(object["baseFontSize"])
        markdownFontSize = Self.wholeNumber(object["markdownFontSize"])
        terminalFontSize = Self.finiteNumber(object["terminalFontSize"])
        codeFontSize = Self.wholeNumber(object["codeFontSize"])
        codeWordBreak = object["codeWordBreak"] as? Bool
        pullRequestHideTestFiles = object["pullRequestHideTestFiles"] as? Bool
        pullRequestLinksOpenInApp = object["pullRequestLinksOpenInApp"] as? Bool
        mathRenderingEnabled = object["mathRenderingEnabled"] as? Bool
        microphones = Self.microphoneEntries(object["microphones"])
        toolCallVisibility = (object["toolCallVisibility"] as? String).flatMap(SettingsToolCallVisibility.init(rawValue:))
    }

    /// Writes the known fields over object, removing a key whose field is nil and keeping every other key.
    func merged(into object: [String: Any]) -> [String: Any] {
        var result = object
        func put(_ key: String, _ value: Any?) {
            if let value { result[key] = value } else { result.removeValue(forKey: key) }
        }
        put("language", language)
        put("composerEnterBehavior", composerEnterBehavior?.rawValue)
        put("followUpBehavior", followUpBehavior?.rawValue)
        put("projectGroupingMode", projectGroupingMode?.rawValue)
        put("projectGroupingEnabled", projectGroupingEnabled)
        put("useLastProjectForNewThreads", useLastProjectForNewThreads)
        put("lastThreadProject", lastThreadProject.map { ["environmentId": $0.environmentId, "projectId": $0.projectId] })
        put("showGoatBotThreads", showGoatBotThreads)
        put("workingShelfEnabled", workingShelfEnabled)
        put("goatBotLocalAlerts", goatBotLocalAlerts)
        put("goatBotRef", goatBotRef?.jsonObject)
        put("goatBotEnvironmentId", goatBotEnvironmentId)
        put("goatBotLockScreenPreview", goatBotLockScreenPreview?.rawValue)
        put("onboardingChecklistDismissed", onboardingChecklistDismissed)
        put("onboardingCheckpointJson", onboardingCheckpointJson)
        put("voiceTranscriptionEnvironmentId", voiceTranscriptionEnvironmentId)
        put("themeMode", themeMode?.rawValue)
        put("themeId", themeId)
        put("lightThemeId", lightThemeId)
        put("darkThemeId", darkThemeId)
        put("syncHostTheme", syncHostTheme)
        put("appearanceContrast", appearanceContrast)
        put("diffColorScheme", diffColorScheme?.rawValue)
        put("baseFontSize", baseFontSize)
        put("markdownFontSize", markdownFontSize)
        put("terminalFontSize", terminalFontSize)
        put("codeFontSize", codeFontSize)
        put("codeWordBreak", codeWordBreak)
        put("pullRequestHideTestFiles", pullRequestHideTestFiles)
        put("pullRequestLinksOpenInApp", pullRequestLinksOpenInApp)
        put("mathRenderingEnabled", mathRenderingEnabled)
        put("toolCallVisibility", toolCallVisibility?.rawValue)
        if let microphones {
            result["microphones"] = microphones.map { $0.jsonObject() }
        } else {
            result.removeValue(forKey: "microphones")
        }
        return result
    }

    private static func wholeNumber(_ value: Any?) -> Int? {
        guard let number = value as? NSNumber else { return nil }
        let double = number.doubleValue
        guard double.isFinite else { return nil }
        // Int(exactly:) returns nil out of range, where Int(_:) would trap (a migrated RN value such as 1e20).
        return Int(exactly: double.rounded())
    }

    private static func finiteNumber(_ value: Any?) -> Double? {
        guard let number = value as? NSNumber else { return nil }
        let double = number.doubleValue
        guard double.isFinite else { return nil }
        return double
    }

    private static func microphoneEntries(_ value: Any?) -> [SettingsMicrophoneEntry]? {
        guard let items = value as? [Any] else { return nil }
        return items.compactMap { item in
            guard let object = item as? [String: Any],
                  let raw = object["kind"] as? String,
                  let kind = SettingsMicrophoneKind(rawValue: raw) else { return nil }
            if object.keys.contains("uid") {
                guard let uid = object["uid"] as? String, let name = object["name"] as? String else { return nil }
                return SettingsMicrophoneEntry(kind: kind, uid: uid, name: name)
            }
            return SettingsMicrophoneEntry(kind: kind)
        }
    }
}


/// RN ThreadProject (mobile-preferences.ts): a project on one machine.
public struct SettingsThreadProjectRef: Equatable, Sendable {
    public var environmentId: String
    public var projectId: String

    public init(environmentId: String, projectId: String) {
        self.environmentId = environmentId
        self.projectId = projectId
    }
}

/// RN goatBotLockScreenPreview (mobile-preferences.ts:143-144): what this device's local alerts show on the lock screen.
public enum GoatBotLockScreenPreview: String, Equatable, Sendable {
    /// "GOAT" and the kind of update only.
    case safeGeneric = "safe_generic"
    /// Thread names and message previews.
    case full
}
