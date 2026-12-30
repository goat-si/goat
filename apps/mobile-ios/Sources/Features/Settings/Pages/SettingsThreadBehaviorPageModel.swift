import Foundation
import Observation

@Observable
@MainActor
public final class SettingsThreadBehaviorPageModel {
    private let preferences: SettingsPreferences
    private let onOpen: (SettingsRouteRequest) -> Void
    private let hostSettings: (any SettingsThreadHostSettingsServing)?
    public let modelFavorites: SettingsModelFavoritesViewModel?
    public private(set) var hostSnapshot: SettingsThreadHostSnapshot?
    public var projectSelected = false
    public let goatBotSubtitle = "List bot conversations and the work bots keep under their tasks. Search finds them either way. Applies to this device."
    public let workingFooter = "Order active threads by when each last came back to you. Running work stays in Priority at the top of the list."
    public let toolCallFooter = "Hide the commands, edits, and searches agents run, so a thread reads like a conversation. Hide successful keeps calls that fail. Zen also hides the agent's in-between messages and shows only final answers. Approvals, questions, and errors always show."

    public init(
        preferences: SettingsPreferences,
        hostSettings: (any SettingsThreadHostSettingsServing)? = nil,
        modelFavorites: SettingsModelFavoritesViewModel? = nil,
        onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }
    ) {
        self.preferences = preferences
        self.hostSettings = hostSettings
        self.modelFavorites = modelFavorites
        self.onOpen = onOpen
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }

    public var useLastProject: Bool {
        get { preferences.document.resolvedUseLastProjectForNewThreads }
        set { preferences.update { $0.useLastProjectForNewThreads = newValue } }
    }
    public var showGoatBotThreads: Bool {
        get { preferences.document.resolvedShowGoatBotThreads }
        set { preferences.update { $0.showGoatBotThreads = newValue } }
    }
    public var workingSection: Bool {
        get { preferences.document.resolvedWorkingShelfEnabled }
        set { preferences.update { $0.workingShelfEnabled = newValue } }
    }

    /// The saved choice. The feed reads the same document through `ThreadToolVisibilityPreference`.
    public var toolCallVisibility: SettingsToolCallVisibility { preferences.document.resolvedToolCallVisibility }

    public var toolCallChoices: [SettingsMarkedChoice] {
        toolCallChoices(locale: nil)
    }

    public func toolCallChoices(locale: Locale? = nil) -> [SettingsMarkedChoice] {
        let effectiveLocale = locale ?? GoatL10n.activeLocale
        let selected = toolCallVisibility.rawValue
        return [
            SettingsMarkedChoice(id: "showAll", label: SettingsL10n.pair(en: "Show all", ko: "모두 표시", locale: effectiveLocale), isSelected: selected == "showAll"),
            SettingsMarkedChoice(id: "hideSuccessful", label: SettingsL10n.pair(en: "Hide successful", ko: "성공한 호출 숨기기", locale: effectiveLocale), isSelected: selected == "hideSuccessful"),
            SettingsMarkedChoice(id: "hideAll", label: SettingsL10n.pair(en: "Hide all", ko: "모두 숨기기", locale: effectiveLocale), isSelected: selected == "hideAll"),
            SettingsMarkedChoice(id: "zen", label: SettingsL10n.pair(en: "Zen", ko: "젠 모드", locale: effectiveLocale), isSelected: selected == "zen"),
        ]
    }

    public func localizedGoatBotSubtitle(locale: Locale) -> String {
        SettingsL10n.pair(
            en: "List bot conversations and the work bots keep under their tasks. Search finds them either way. Applies to this device.",
            ko: "봇 대화와 봇이 작업 아래에서 관리하는 스레드를 목록에 표시합니다. 꺼 두어도 검색에서는 찾을 수 있으며 이 기기에만 적용됩니다.",
            locale: locale
        )
    }

    public func localizedWorkingFooter(locale: Locale) -> String {
        SettingsL10n.pair(
            en: "Order active threads by when each last came back to you. Running work stays in Priority at the top of the list.",
            ko: "활성 스레드를 마지막 응답 시간순으로 정렬하며 실행 중인 작업은 상단의 우선순위 섹션에 유지됩니다.",
            locale: locale
        )
    }

    public func localizedToolCallFooter(locale: Locale) -> String {
        SettingsL10n.pair(
            en: "Hide the commands, edits, and searches agents run, so a thread reads like a conversation. Hide successful keeps calls that fail. Zen also hides the agent's in-between messages and shows only final answers. Approvals, questions, and errors always show.",
            ko: "에이전트가 실행한 명령, 편집, 검색을 숨겨 스레드를 대화처럼 읽습니다. '성공한 호출 숨기기'는 실패한 호출만 남깁니다. '젠 모드'는 중간 메시지를 숨기고 최종 답변만 표시합니다. 승인, 질문, 오류는 항상 표시됩니다.",
            locale: locale
        )
    }

    public func localizedInactiveDaysLabel(locale: Locale) -> String? {
        guard let days = inactiveDays else { return nil }
        return days == 1
            ? GoatL10n.sourceText("1 day", locale: locale)
            : GoatL10n.sourceText("\(days) days", locale: locale)
    }

    public func selectToolCall(_ id: String) {
        guard let visibility = SettingsToolCallVisibility(rawValue: id) else { return }
        preferences.update { $0.toolCallVisibility = visibility }
    }

    /// RN AutoSettleSettingsRows returns null without a reference target (SettingsThreadsRouteScreen.tsx).
    public var showsUsageLimits: Bool { hostSnapshot != nil && !projectSelected }
    public var showsAutoSettle: Bool { hostSnapshot != nil }
    /// RN writeInFlight: one host settings write at a time, and "Across environments" stays hidden while one is
    /// pending (SettingsThreadsRouteScreen.tsx:97-118,241).
    public private(set) var isWriting = false
    public var showsAcrossEnvironments: Bool { !isWriting && hostSnapshot?.mismatchLabels.isEmpty == false }
    /// P17B-10: Usage limits and Auto-settle are disabled while a write runs or without write access
    /// (RN disabled, SettingsThreadsRouteScreen.tsx:140-141).
    public var hostControlsDisabled: Bool { isWriting || hostSnapshot?.canWrite == false }
    public private(set) var hostError: SettingsThreadHostError?
    @ObservationIgnored private var hostErrorCount = 0
    /// Changes when the selected computers change, so the page re-reads them (RN re-renders on syncTargets).
    public var hostTargetKey: String { hostSettings?.targetKey ?? "" }
    public var mismatchSummary: String { hostSnapshot?.mismatchLabels.joined(separator: ", ") ?? "" }
    /// RN PLAN_MODE_ENABLED is false (packages/goat2-client/src/planMode.ts), so the note is omitted.
    public var showsPlanModeNote: Bool { false }
    public var inactiveDays: Int? { hostSnapshot?.inactiveDays }
    public var inactiveDaysLabel: String? {
        guard let days = inactiveDays else { return nil }
        return days == 1 ? "1 day" : String(days) + " days"
    }
    public var autoResumeLimitedThreads: Bool { hostSnapshot?.autoResumeLimitedThreads ?? false }
    public var snoozeLimitedThreads: Bool { hostSnapshot?.snoozeLimitedThreads ?? false }
    public var autoSettleOnMerge: Bool { hostSnapshot?.autoSettleOnMerge ?? false }

    public func loadHostSettings() async {
        async let favoritesLoad: Void = {
            if let modelFavorites {
                await modelFavorites.load()
            }
        }()
        guard let hostSettings else {
            hostSnapshot = nil
            _ = await favoritesLoad
            return
        }
        hostSnapshot = await hostSettings.load()
        _ = await favoritesLoad
    }

    public func setAutoResume(_ enabled: Bool) async { await mutate { $0.autoResumeLimitedThreads = enabled } }
    public func setSnooze(_ enabled: Bool) async { await mutate { $0.snoozeLimitedThreads = enabled } }
    public func setAutoSettleOnMerge(_ enabled: Bool) async { await mutate { $0.autoSettleOnMerge = enabled } }

    public func setInactiveThreads(_ enabled: Bool) async {
        await mutate { snapshot in
            snapshot.inactiveDays = enabled ? (snapshot.inactiveDays ?? 7) : nil
        }
    }

    public func setInactiveDays(_ days: Int) async {
        let clamped = min(90, max(1, days))
        await mutate { $0.inactiveDays = clamped }
    }

    public func applyAutoSettleDefaults() async {
        // RN disables Apply without write access (SettingsThreadsRouteScreen.tsx:248-252).
        guard let hostSettings, !isWriting, hostSnapshot?.canWrite == true else { return }
        isWriting = true
        defer { isWriting = false }
        await hostSettings.applyAutoSettleDefaults()
        reportWriteFailure(hostSettings)
        // RN's settings query re-reads after the write, so the mismatch row follows the host (P15A-02).
        hostSnapshot = await hostSettings.load()
    }

    private func mutate(_ change: (inout SettingsThreadHostSnapshot) -> Void) async {
        guard !isWriting, var snapshot = hostSnapshot, snapshot.canWrite else { return }
        change(&snapshot)
        hostSnapshot = snapshot
        isWriting = true
        defer { isWriting = false }
        await hostSettings?.update(snapshot)
        guard let hostSettings else { return }
        reportWriteFailure(hostSettings)
        // RN's settings query re-reads after a write, so the page shows what the computers saved, or nothing when
        // they no longer answer.
        hostSnapshot = await hostSettings.load()
    }

    /// RN alerts "Could not save settings" with one line per computer that refused (useSettingsWriter.ts:25-40).
    private func reportWriteFailure(_ hostSettings: any SettingsThreadHostSettingsServing) {
        if let message = hostSettings.lastWriteFailure {
            hostError = SettingsThreadHostError(
                title: SettingsL10n.pair(en: "Could not save settings", ko: "설정을 저장하지 못했습니다"),
                message: message, id: hostErrorCount
            )
            hostErrorCount += 1
        }
    }

    public func dismissHostError() { hostError = nil }
}

/// The alert after a host settings write that some computers refused.
public struct SettingsThreadHostError: Equatable, Sendable, Identifiable {
    public var title: String
    public var message: String
    /// Counts the failures, so a second one with the same words is a new alert.
    public var id: Int
    public init(title: String, message: String, id: Int = 0) {
        self.title = title
        self.message = message
        self.id = id
    }
}

