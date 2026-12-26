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
        choices(locale: nil)
    }

    public func choices(locale: Locale? = nil) -> [SettingsMarkedChoice] {
        let effectiveLocale = locale ?? GoatL10n.activeLocale
        let selected = preferences.document.resolvedComposerEnterBehavior.rawValue
        return [
            SettingsMarkedChoice(
                id: "send",
                label: SettingsL10n.pair(en: "Send message", ko: "메시지 보내기", locale: effectiveLocale),
                detail: SettingsL10n.pair(en: "Return sends the message. Shift-Return inserts a new line.", ko: "Return 키로 메시지를 보냅니다. Shift-Return으로 줄을 바꿉니다.", locale: effectiveLocale),
                isSelected: selected == "send"
            ),
            SettingsMarkedChoice(
                id: "newline",
                label: SettingsL10n.pair(en: "Insert new line", ko: "줄 바꿈 입력", locale: effectiveLocale),
                detail: SettingsL10n.pair(en: "Return inserts a new line. Command-Return sends the message.", ko: "Return 키로 줄을 바꿉니다. Command-Return으로 메시지를 보냅니다.", locale: effectiveLocale),
                isSelected: selected == "newline"
            ),
        ]
    }

    public func localizedFooter(locale: Locale) -> String {
        SettingsL10n.pair(en: "Applies to the composer when a hardware keyboard is connected.", ko: "하드웨어 키보드가 연결되어 있을 때 입력창에 적용됩니다.", locale: locale)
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
        choices(locale: nil)
    }

    public func choices(locale: Locale? = nil) -> [SettingsMarkedChoice] {
        let effectiveLocale = locale ?? GoatL10n.activeLocale
        let selected = preferences.document.resolvedProjectGroupingMode.rawValue
        return [
            SettingsMarkedChoice(
                id: "repository",
                label: SettingsL10n.pair(en: "Group by repository", ko: "저장소별로 묶기", locale: effectiveLocale),
                detail: SettingsL10n.pair(en: "Matching repositories appear as one project.", ko: "같은 저장소를 하나의 프로젝트로 표시합니다.", locale: effectiveLocale),
                isSelected: selected == "repository"
            ),
            SettingsMarkedChoice(
                id: "repository_path",
                label: SettingsL10n.pair(en: "Group by repository path", ko: "저장소 경로별로 묶기", locale: effectiveLocale),
                detail: SettingsL10n.pair(en: "Keep monorepo paths separate.", ko: "모노레포 하위 경로를 각각 분리합니다.", locale: effectiveLocale),
                isSelected: selected == "repository_path"
            ),
            SettingsMarkedChoice(
                id: "separate",
                label: SettingsL10n.pair(en: "Keep separate", ko: "각각 따로 표시", locale: effectiveLocale),
                detail: SettingsL10n.pair(en: "Show every workspace as its own project.", ko: "모든 작업 공간을 별도의 프로젝트로 표시합니다.", locale: effectiveLocale),
                isSelected: selected == "separate"
            ),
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
        choices(locale: nil)
    }

    public func choices(locale: Locale? = nil) -> [SettingsMarkedChoice] {
        let effectiveLocale = locale ?? GoatL10n.activeLocale
        let selected = preferences.document.resolvedFollowUpBehavior.rawValue
        return [
            SettingsMarkedChoice(
                id: "queue",
                label: SettingsL10n.pair(en: "Queue", ko: "대기열에 추가", locale: effectiveLocale),
                detail: SettingsL10n.pair(en: "Your message waits and runs after the current turn finishes.", ko: "현재 턴이 끝난 뒤 메시지가 순서대로 실행됩니다.", locale: effectiveLocale),
                isSelected: selected == "queue"
            ),
            SettingsMarkedChoice(
                id: "steer",
                label: SettingsL10n.pair(en: "Steer", ko: "즉시 방향 전환", locale: effectiveLocale),
                detail: SettingsL10n.pair(en: "Your message reaches the agent right away, changing what it is working on.", ko: "메시지가 에이전트에 즉시 전달되어 현재 작업 방향을 바꿉니다.", locale: effectiveLocale),
                isSelected: selected == "steer"
            ),
        ]
    }

    public func localizedSectionTitle(locale: Locale) -> String {
        SettingsL10n.pair(en: "While the agent is running", ko: "에이전트 실행 중", locale: locale)
    }

    public func localizedFooter(locale: Locale) -> String {
        SettingsL10n.pair(en: "Long-press the send button to use the other option for a single message. With a hardware keyboard, hold Command while sending.", ko: "전송 버튼을 길게 누르면 해당 메시지에만 다른 옵션을 사용할 수 있습니다. 하드웨어 키보드에서는 Command 키를 누른 채 전송하세요.", locale: locale)
    }

    public func select(_ id: String) {
        guard let behavior = FollowUpBehavior(rawValue: id) else { return }
        preferences.update { $0.followUpBehavior = behavior }
    }
}

