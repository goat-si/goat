import Foundation
import Observation

@Observable
@MainActor
public final class SettingsLanguagePageModel {
    private let preferences: SettingsPreferences
    private let rustPreferences: RustPreferencesStore
    private let onOpen: (SettingsRouteRequest) -> Void
    public let footer: String? = nil
    private static let orderedCodes = ["en", "es", "zh", "pt-BR", "fr", "de", "ja", "ko", "ru"]

    public init(
        preferences: SettingsPreferences,
        rustPreferences: RustPreferencesStore = .shared,
        onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }
    ) {
        self.preferences = preferences
        self.rustPreferences = rustPreferences
        self.onOpen = onOpen
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }

    /// RN SettingsLanguageRouteScreen.tsx: System default, then SUPPORTED_LOCALES. Unset resolves to system.
    public var choices: [SettingsMarkedChoice] {
        choices(locale: nil)
    }

    public func choices(locale: Locale? = nil) -> [SettingsMarkedChoice] {
        let effectiveLocale = locale ?? GoatL10n.activeLocale
        let selected = preferences.document.resolvedLanguage
        let systemLabel = SettingsHubModel.languageValue("system", locale: effectiveLocale)
        var rows = [SettingsMarkedChoice(id: "system", label: systemLabel, isSelected: selected == "system")]
        for code in Self.orderedCodes {
            let label = SettingsHubModel.nativeLanguageNames[code] ?? code
            rows.append(SettingsMarkedChoice(id: code, label: label, isSelected: selected == code))
        }
        return rows
    }

    public func select(_ id: String) {
        preferences.update { $0.language = id }
        if preferences === SettingsPreferences.app {
            GoatL10n.syncActiveLocaleIfNeeded(GoatL10n.resolveAppLocale(preference: id))
        }
        rustPreferences.applyPatch(["locale": id])
    }
}

@Observable
@MainActor
public final class SettingsKeyboardPageModel {
    private let preferences: SettingsPreferences
    private let onOpen: (SettingsRouteRequest) -> Void
    private let promptSuggestionsServing: (any SettingsPromptSuggestionsServing)?
    public private(set) var promptSuggestions: SettingsPromptSuggestionsState?
    public private(set) var savingPromptSuggestions = false
    public let footer = "Applies to the composer when a hardware keyboard is connected."

    public init(
        preferences: SettingsPreferences,
        promptSuggestions: SettingsPromptSuggestionsState? = nil,
        promptSuggestionsServing: (any SettingsPromptSuggestionsServing)? = nil,
        onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }
    ) {
        self.preferences = preferences
        self.promptSuggestions = promptSuggestions
        self.promptSuggestionsServing = promptSuggestionsServing
        self.onOpen = onOpen
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }
    public var showsPromptSuggestions: Bool { promptSuggestions != nil }

    public var choices: [SettingsMarkedChoice] {
        let selected = preferences.document.resolvedComposerEnterBehavior.rawValue
        return [
            SettingsMarkedChoice(
                id: "send",
                label: "Send message",
                detail: "Return sends the message. Shift-Return inserts a new line.",
                isSelected: selected == "send"
            ),
            SettingsMarkedChoice(
                id: "newline",
                label: "Insert new line",
                detail: "Return inserts a new line. Command-Return sends the message.",
                isSelected: selected == "newline"
            ),
        ]
    }

    public func select(_ id: String) {
        guard let behavior = ComposerEnterBehavior(rawValue: id) else { return }
        preferences.update { $0.composerEnterBehavior = behavior }
    }

    public func loadPromptSuggestions() async {
        guard let promptSuggestionsServing else { return }
        promptSuggestions = await promptSuggestionsServing.load()
    }

    public func setPromptSuggestions(_ enabled: Bool) async {
        guard !savingPromptSuggestions else { return }
        if let promptSuggestionsServing {
            savingPromptSuggestions = true
            defer { savingPromptSuggestions = false }
            promptSuggestions = await promptSuggestionsServing.setEnabled(enabled)
        } else {
            promptSuggestions?.enabled = enabled
        }
    }
}

@Observable
@MainActor
public final class SettingsProjectGroupingPageModel {
    private let preferences: SettingsPreferences
    private let onOpen: (SettingsRouteRequest) -> Void
    public let footer: String? = nil

    public init(preferences: SettingsPreferences, onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }) {
        self.preferences = preferences
        self.onOpen = onOpen
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }

    public var choices: [SettingsMarkedChoice] {
        let selected = preferences.document.resolvedProjectGroupingMode.rawValue
        return [
            SettingsMarkedChoice(id: "repository", label: "Group by repository", detail: "Matching repositories appear as one project.", isSelected: selected == "repository"),
            SettingsMarkedChoice(id: "repository_path", label: "Group by repository path", detail: "Keep monorepo paths separate.", isSelected: selected == "repository_path"),
            SettingsMarkedChoice(id: "separate", label: "Keep separate", detail: "Show every workspace as its own project.", isSelected: selected == "separate"),
        ]
    }

    /// RN mobileProjectGroupingModePatch also writes the legacy boolean.
    public func select(_ id: String) {
        guard let mode = ProjectGroupingMode(rawValue: id) else { return }
        preferences.update {
            $0.projectGroupingMode = mode
            $0.projectGroupingEnabled = mode != .separate
        }
    }
}

@Observable
@MainActor
public final class SettingsFollowUpsPageModel {
    private let preferences: SettingsPreferences
    private let onOpen: (SettingsRouteRequest) -> Void
    public let sectionTitle = "While the agent is running"
    public let footer = "Long-press the send button to use the other option for a single message. With a hardware keyboard, hold Command while sending."

    public init(preferences: SettingsPreferences, onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }) {
        self.preferences = preferences
        self.onOpen = onOpen
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }

    public var choices: [SettingsMarkedChoice] {
        let selected = preferences.document.resolvedFollowUpBehavior.rawValue
        return [
            SettingsMarkedChoice(id: "queue", label: "Queue", detail: "Your message waits and runs after the current turn finishes.", isSelected: selected == "queue"),
            SettingsMarkedChoice(id: "steer", label: "Steer", detail: "Your message reaches the agent right away, changing what it is working on.", isSelected: selected == "steer"),
        ]
    }

    public func select(_ id: String) {
        guard let behavior = FollowUpBehavior(rawValue: id) else { return }
        preferences.update { $0.followUpBehavior = behavior }
    }
}

