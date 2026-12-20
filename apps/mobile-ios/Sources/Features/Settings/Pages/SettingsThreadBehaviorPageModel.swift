import Foundation
import Observation

@Observable
@MainActor
public final class SettingsThreadBehaviorPageModel {
    private let preferences: SettingsPreferences
    private let onOpen: (SettingsRouteRequest) -> Void
    private let hostSettings: (any SettingsThreadHostSettingsServing)?
    public private(set) var hostSnapshot: SettingsThreadHostSnapshot?
    public var projectSelected = false
    public let goatBotSubtitle = "List bot conversations and the work bots keep under their tasks. Search finds them either way. Applies to this device."
    public let workingFooter = "Order active threads by when each last came back to you. Running work stays in Priority at the top of the list. While this is on, active threads cannot be moved."
    public let toolCallFooter = "Hide the commands, edits, and searches agents run, so a thread reads like a conversation. Hide successful keeps calls that fail. Zen also hides the agent's in-between messages and shows only final answers. Approvals, questions, and errors always show."

    public init(
        preferences: SettingsPreferences,
        hostSettings: (any SettingsThreadHostSettingsServing)? = nil,
        onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }
    ) {
        self.preferences = preferences
        self.hostSettings = hostSettings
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

    public var toolCallChoices: [SettingsMarkedChoice] {
        let selected = preferences.document.resolvedToolCallVisibility.rawValue
        return [
            SettingsMarkedChoice(id: "showAll", label: "Show all", isSelected: selected == "showAll"),
            SettingsMarkedChoice(id: "hideSuccessful", label: "Hide successful", isSelected: selected == "hideSuccessful"),
            SettingsMarkedChoice(id: "hideAll", label: "Hide all", isSelected: selected == "hideAll"),
            SettingsMarkedChoice(id: "zen", label: "Zen", isSelected: selected == "zen"),
        ]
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
        guard let hostSettings else {
            hostSnapshot = nil
            return
        }
        hostSnapshot = await hostSettings.load()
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
            hostError = SettingsThreadHostError(title: "Could not save settings", message: message)
        }
    }

    public func dismissHostError() { hostError = nil }
}

/// The alert after a host settings write that some computers refused.
public struct SettingsThreadHostError: Equatable, Sendable, Identifiable {
    public var title: String
    public var message: String
    public var id: String { message }
    public init(title: String, message: String) {
        self.title = title
        self.message = message
    }
}

