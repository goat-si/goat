import Foundation

// Native port of shipping RN GOAT Bot types; every visible string is copied from the RN source cited beside it.

// MARK: - Routines (MobileBotRoutines.tsx, scheduledTasks/*.ts, routines/operationalRoutines.ts)

public enum GoatBotRoutineSchedule: Sendable, Equatable, Hashable {
    case interval(everySeconds: Int)
    /// weekdays 0 (Sun) ... 6 (Sat); empty means daily. timeOfDay is the host's "HH:mm".
    case daily(weekdays: [Int], timeOfDay: String)
    case webhook

    /// RN scheduleLabel without the time-zone suffix (scheduleLabel.ts:7-44).
    public var label: String { localizedLabel(locale: GoatL10n.activeLocale) }

    public func localizedLabel(locale: Locale) -> String {
        switch self {
        case .webhook:
            return BotL10n.chatOnWebhook(locale)
        case .interval(let seconds):
            if seconds % 60 == 0 { return BotL10n.chatEveryMinutes(seconds / 60, locale) }
            return BotL10n.chatEverySeconds(seconds, locale)
        case .daily(let weekdays, let time):
            let days: String
            if weekdays.isEmpty {
                days = BotL10n.chatDaily(locale)
            } else if weekdays.count == 5 && weekdays.allSatisfy({ (1...5).contains($0) }) {
                days = BotL10n.chatWeekdays(locale)
            } else {
                days = weekdays.map { GoatBotHomeL10n.weekdayLabel($0, locale: locale) }
                    .filter { !$0.isEmpty }
                    .joined(separator: ", ")
            }
            return BotL10n.chatScheduleAt(days, time, locale)
        }
    }
}

public enum GoatBotRoutineLastRunSeverity: Sendable, Equatable {
    case success
    case warning
    case error
    case neutral
}

public enum GoatBotRunTone: Sendable, Equatable {
    case success
    case error
    case warning
    case info
    case outline
}

/// RN runStatusPresentation (goat2-client shared/scheduledTaskRun.ts:29-40).
public func goatBotRunStatusPresentation(
    _ status: String,
    dispatchFailed: Bool,
    locale: Locale = GoatL10n.activeLocale
) -> (label: String, tone: GoatBotRunTone) {
    switch status {
    case "dispatching": return (BotL10n.chatRunDispatching(locale), .info)
    case "queued": return (BotL10n.chatRunQueued(locale), .info)
    case "running": return (BotL10n.chatRunRunning(locale), .info)
    case "completed": return (BotL10n.chatRunCompleted(locale), .success)
    case "failed": return (dispatchFailed ? BotL10n.chatRunDispatchFailed(locale) : BotL10n.chatRunFailed(locale), .error)
    case "interrupted": return (BotL10n.chatRunInterrupted(locale), .warning)
    case "cancelled": return (BotL10n.chatRunCancelled(locale), .outline)
    case "rolled_back": return (BotL10n.chatRunRolledBack(locale), .warning)
    default: return (BotL10n.chatRunUnavailable(locale), .outline)
    }
}

/// How a run dot draws its outcome; shape and words carry it, never colour alone (routineRuns.ts:4-10).
public enum GoatBotRunShape: Sendable, Equatable {
    case filledCircle
    case bar
    case filledSquare
    case hollowDiamond
    case hollowSquare
}

public enum GoatBotRunOrigin: Sendable, Equatable, Hashable {
    case schedule
    case manual
    case event

    public var label: String { localizedLabel(locale: GoatL10n.activeLocale) }

    public func localizedLabel(locale: Locale) -> String {
        switch self {
        case .schedule: return BotL10n.chatRunOriginSchedule(locale)
        case .manual: return BotL10n.chatRunOriginManual(locale)
        case .event: return BotL10n.chatRunOriginEvent(locale)
        }
    }
}

public struct GoatBotRoutineRun: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { firingID }
    public let firingID: String
    public let status: String
    public let quiet: Bool
    public let dispatchFailed: Bool
    public let origin: GoatBotRunOrigin?
    public let requestedAt: Date
    public let completedAt: Date?
    /// The bot's reply or failure for an ended run, when the host has read it.
    public let replyText: String?

    public init(
        firingID: String,
        status: String,
        quiet: Bool = false,
        dispatchFailed: Bool = false,
        origin: GoatBotRunOrigin? = nil,
        requestedAt: Date,
        completedAt: Date? = nil,
        replyText: String? = nil
    ) {
        self.firingID = firingID
        self.status = status
        self.quiet = quiet
        self.dispatchFailed = dispatchFailed
        self.origin = origin
        self.requestedAt = requestedAt
        self.completedAt = completedAt
        self.replyText = replyText
    }

    var isQuietCompletion: Bool { quiet && status == "completed" }

    /// RN SHAPE_BY_TONE + quiet bar (routineRuns.ts:31-37, 54-58).
    public var shape: GoatBotRunShape {
        if isQuietCompletion { return .bar }
        switch goatBotRunStatusPresentation(status, dispatchFailed: dispatchFailed).tone {
        case .success: return .filledCircle
        case .error, .warning: return .filledSquare
        case .info: return .hollowDiamond
        case .outline: return .hollowSquare
        }
    }

    /// RN word ("completed", "dispatch failed", "no update").
    public var word: String { localizedWord(locale: GoatL10n.activeLocale) }

    public func localizedWord(locale: Locale) -> String {
        isQuietCompletion
            ? BotL10n.chatRunNoUpdate(locale)
            : goatBotRunStatusPresentation(status, dispatchFailed: dispatchFailed, locale: locale).label.lowercased()
    }

    /// RN accessibleName "Run on {time}, {word}[, {origin}]" (routineRuns.ts:59).
    public func accessibleName(clock: GoatBotClock, locale: Locale = GoatL10n.activeLocale) -> String {
        let origin = origin.map { ", \($0.localizedLabel(locale: locale))" } ?? ""
        return BotL10n.chatRunAccessibleName(clock.runTime(requestedAt), localizedWord(locale: locale), locale) + origin
    }

    /// RN routineRunState (routineRuns.ts:72-81).
    public var state: GoatBotRunState {
        if ["dispatching", "queued", "running"].contains(status) { return .inFlight }
        if ["completed", "failed", "interrupted", "cancelled", "rolled_back"].contains(status) || completedAt != nil {
            return .ended
        }
        return .unsettled
    }
}

public enum GoatBotRunState: Sendable, Equatable {
    case inFlight
    case ended
    case unsettled
}

/// RN run panel words (MobileRoutineRunStrip.tsx:180-200).
public func goatBotRunPanelText(
    _ run: GoatBotRoutineRun,
    isNewest: Bool,
    lastRun: GoatBotRoutineLastRun?,
    botName: String,
    locale: Locale = GoatL10n.activeLocale
) -> String {
    if run.state == .inFlight { return BotL10n.chatRunStillRunning(locale) }
    if run.isQuietCompletion { return BotL10n.chatRunPanelNoUpdate(locale) }
    if run.dispatchFailed {
        // The routine's last error belongs to this run only when it is the routine's last run.
        let error = isNewest && lastRun?.firingID == run.firingID
            ? lastRun?.error?.split(separator: "\n").first.map { $0.trimmingCharacters(in: .whitespaces) }
            : nil
        if let error, !error.isEmpty { return error }
        return BotL10n.chatRunDidNotReach(botName, locale)
    }
    if run.state == .unsettled { return BotL10n.chatRunNoDetails(locale) }
    return run.replyText ?? BotL10n.chatRunNoDetails(locale)
}

public struct GoatBotRoutineLastRun: Sendable, Equatable, Hashable {
    public let at: Date?
    public let status: String
    public let dispatchFailed: Bool
    public let error: String?
    /// RN lastRun.firingId: which run the error belongs to.
    public let firingID: String?

    public init(at: Date?, status: String, dispatchFailed: Bool = false, error: String? = nil, firingID: String? = nil) {
        self.at = at
        self.status = status
        self.dispatchFailed = dispatchFailed
        self.error = error
        self.firingID = firingID
    }
}

public struct GoatBotRoutine: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let title: String
    public let prompt: String
    public let schedule: GoatBotRoutineSchedule
    public var enabled: Bool
    public let nextRunAt: Date?
    public let lastRun: GoatBotRoutineLastRun?
    /// RN routineMode "work": a work trigger whose settings need their own permission.
    public let workTrigger: Bool
    /// Newest first, as the host lists them.
    public let recentRuns: [GoatBotRoutineRun]
    /// RN recentRunsIncomplete: the host could not read every recent run.
    public let recentRunsIncomplete: Bool
    public let canOperate: Bool
    public let canRunNow: Bool
    public let canManageTrigger: Bool

    public init(
        id: String,
        title: String,
        prompt: String,
        schedule: GoatBotRoutineSchedule,
        enabled: Bool,
        nextRunAt: Date? = nil,
        lastRun: GoatBotRoutineLastRun? = nil,
        workTrigger: Bool = false,
        recentRuns: [GoatBotRoutineRun] = [],
        recentRunsIncomplete: Bool = false,
        canOperate: Bool = true,
        canRunNow: Bool = true,
        canManageTrigger: Bool = true
    ) {
        self.id = id
        self.title = title
        self.prompt = prompt
        self.schedule = schedule
        self.enabled = enabled
        self.nextRunAt = nextRunAt
        self.lastRun = lastRun
        self.workTrigger = workTrigger
        self.recentRuns = recentRuns
        self.recentRunsIncomplete = recentRunsIncomplete
        self.canOperate = canOperate
        self.canRunNow = canRunNow
        self.canManageTrigger = canManageTrigger
    }

    public var isWebhook: Bool { schedule == .webhook }

    /// RN MobileRoutineRunStrip renders nothing with no runs unless some could not be read (:46).
    public var showsRunStrip: Bool { !recentRuns.isEmpty || recentRunsIncomplete }

    /// RN showRun (MobileBotRoutines.tsx:174): never for webhooks.
    public var showsRunNow: Bool { !isWebhook && canRunNow }

    /// RN switch disable rule (MobileBotRoutines.tsx:274), without the busy flag.
    public var switchAllowed: Bool { canOperate && (!workTrigger || canManageTrigger) }

    /// RN nextRunText (botRoutines.ts:70-77).
    public func nextRunText(now: Date) -> String {
        localizedNextRunText(now: now, locale: GoatL10n.activeLocale)
    }

    /// Next-run text replacing the ambiguous "Next run due" with clear copy.
    public func localizedNextRunText(now: Date, locale: Locale) -> String {
        if !enabled { return BotL10n.chatRoutinePaused(locale) }
        if isWebhook { return BotL10n.chatRoutineListening(locale) }
        guard let nextRunAt else { return BotL10n.chatRoutineNotScheduled(locale) }
        let diff = nextRunAt.timeIntervalSince(now)
        if diff <= 60 { return BotL10n.chatRoutineDueNow(locale) }
        return BotL10n.chatRoutineNextRun(goatBotLocalizedTimeUntil(diff, locale: locale), locale)
    }

    /// Honest severity for a routine's latest run: any non-empty error or unconfirmed/interrupted state
    /// NEVER maps to `.success` (prevents green checkmark + "completed" on unconfirmed runs).
    public var lastRunSeverity: GoatBotRoutineLastRunSeverity {
        guard let lastRun else { return .neutral }
        let presentation = goatBotRunStatusPresentation(lastRun.status, dispatchFailed: lastRun.dispatchFailed)
        if presentation.tone == .error || lastRun.dispatchFailed { return .error }
        let trimmedError = lastRun.error?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !trimmedError.isEmpty || presentation.tone == .warning { return .warning }
        if presentation.tone == .success { return .success }
        return .neutral
    }

    /// RN lastRunText (botRoutines.ts:79-90), fixed so a run carrying an error/unconfirmed notice
    /// NEVER displays a contradictory "completed" label.
    public func lastRunText(now: Date) -> String {
        localizedLastRunText(now: now, locale: Locale(identifier: "en"))
    }

    public func localizedLastRunText(now: Date, locale: Locale) -> String {
        guard let lastRun else { return BotL10n.chatRoutineNotRunYet(locale) }
        let when = lastRun.at.map { " \(goatBotLocalizedTimeAgo($0, now: now, locale: locale))" } ?? ""
        let rawError = lastRun.error?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let formattedError = GoatBotRoutineErrorFormatter.localizedSummary(rawError, locale: locale)
        let presentation = goatBotRunStatusPresentation(lastRun.status, dispatchFailed: lastRun.dispatchFailed, locale: locale)
        let statusWord: String
        if !rawError.isEmpty && presentation.tone == .success {
            statusWord = GoatBotRoutineErrorFormatter.isUnconfirmedError(rawError)
                ? BotL10n.chatRoutineUnconfirmed(locale)
                : BotL10n.chatRoutineNeedsAttention(locale)
        } else {
            statusWord = presentation.label.lowercased()
        }
        let prefix = BotL10n.chatRoutineLastRun(when, locale)
        return "\(prefix) · \(statusWord)\(formattedError.isEmpty ? "" : ": \(formattedError)")"
    }

    /// RN lastFailed = tone error (botRoutines.ts:56).
    public var lastFailed: Bool {
        lastRunSeverity == .error
    }

    /// RN webhook note on a host without routine create, edit and delete (MobileBotRoutines.tsx:350-362).
    public var webhookNote: String? { webhookNote(rotateFromEdit: false) }

    /// RN webhook note (MobileBotRoutines.tsx:350-362): a work trigger's signing secret rotates from Edit when this phone
    /// can manage routines there, and is managed on web or desktop otherwise.
    public func webhookNote(rotateFromEdit: Bool) -> String? {
        guard isWebhook else { return nil }
        let locale = GoatL10n.activeLocale
        let first = enabled
            ? (workTrigger ? BotL10n.chatWebhookWork(locale) : BotL10n.chatWebhookRoutine(locale))
            : BotL10n.chatWebhookResume(locale)
        guard workTrigger else { return first }
        let second = rotateFromEdit ? GoatBotRoutineCrudCopy.rotateFromEdit : BotL10n.chatWebhookManage(locale)
        return "\(first) \(second)"
    }

    /// RN switch accessibility label (MobileBotRoutines.tsx:269-273).
    public var switchAccessibilityLabel: String {
        enabled ? BotL10n.chatPauseRoutine(title, GoatL10n.activeLocale) : BotL10n.chatResumeRoutine(title, GoatL10n.activeLocale)
    }
}

/// RN formatTimeUntil (scheduleLabel.ts:56-63).
public func goatBotTimeUntil(_ seconds: TimeInterval) -> String {
    goatBotLocalizedTimeUntil(seconds, locale: GoatL10n.activeLocale)
}

/// RN timeAgo (botRoutines.ts:92-99).
public func goatBotTimeAgo(_ date: Date, now: Date) -> String {
    goatBotLocalizedTimeAgo(date, now: now, locale: GoatL10n.activeLocale)
}

public func goatBotLocalizedTimeUntil(_ seconds: TimeInterval, locale: Locale) -> String {
    let minutes = Int((seconds / 60).rounded(.up))
    if minutes < 2 { return BotL10n.chatUntilUnderMinute(locale) }
    if minutes < 60 { return BotL10n.chatUntilMinutes(minutes, locale) }
    let hours = Int((Double(minutes) / 60).rounded())
    if hours < 24 { return BotL10n.chatUntilHours(hours, locale) }
    return BotL10n.chatUntilDays(Int((Double(hours) / 24).rounded()), locale)
}

public func goatBotLocalizedTimeAgo(_ date: Date, now: Date, locale: Locale) -> String {
    let minutes = Int(max(0, now.timeIntervalSince(date)) / 60)
    if minutes < 1 { return BotL10n.chatAgoJustNow(locale) }
    if minutes < 60 { return BotL10n.chatAgoMinutes(minutes, locale) }
    let hours = minutes / 60
    if hours < 24 { return BotL10n.chatAgoHours(hours, locale) }
    return BotL10n.chatAgoDays(hours / 24, locale)
}

/// RN compareRoutines (botRoutines.ts:62-68): enabled first, then the next run, then the title.
public func goatBotSortedRoutines(_ routines: [GoatBotRoutine]) -> [GoatBotRoutine] {
    routines.sorted { lhs, rhs in
        if lhs.enabled != rhs.enabled { return lhs.enabled }
        let lhsNext = lhs.nextRunAt ?? .distantFuture
        let rhsNext = rhs.nextRunAt ?? .distantFuture
        if lhsNext != rhsNext { return lhsNext < rhsNext }
        return lhs.title.localizedCompare(rhs.title) == .orderedAscending
    }
}

/// RN buildRoutineRunConfirmationCopy (routines/operationalRoutines.ts:43-58).
public struct GoatBotRunConfirmation: Identifiable, Sendable, Equatable {
    public var id: String { routineID }
    public let routineID: String
    public let routineTitle: String
    public let machineLabel: String
    public let title: String
    public let message: String
    public let confirmText: String
    public let cancelText: String

    public init(routineID: String, routineTitle: String, machineLabel: String) {
        self.routineID = routineID
        self.routineTitle = routineTitle
        self.machineLabel = machineLabel
        let locale = GoatL10n.activeLocale
        title = BotL10n.chatRunConfirmTitle(machineLabel, locale)
        message = BotL10n.chatRunConfirmMessage(routineTitle, machineLabel, locale)
        confirmText = BotL10n.chatRunConfirmAction(machineLabel, locale)
        cancelText = GoatL10n.string(.actionCancel, locale: locale)
    }
}

public enum GoatBotRoutineCopy {
    public static let sectionTitle = "Routines"
    public static var newRoutine: String { GoatBotHomeL10n.newRoutine(locale: GoatL10n.activeLocale) }
    /// The draft New routine puts in the chat composer (mobileBotRoutineEntry.ts:7).
    public static var newRoutineDraft: String { BotL10n.draftRoutine(GoatL10n.activeLocale) }
    public static let emptyTitle = "No routines yet"
    public static let loading = "Loading routines…"
    public static let loadFailed = "Couldn't load routines. Try again"
    public static let footnote = "Edit or delete routines on desktop."
    public static let runNow = "Run now"
    public static let showMore = "Show more"
    public static let showLess = "Show less"
    public static let collapsedCount = 5
    /// RN RUNS_SHOWN (MobileRoutineRunStrip.tsx:16).
    public static let runsShown = 7
    /// RN MobileRoutineRunStrip.tsx:51.
    public static let couldNotReadRuns = "Couldn't read runs"
    /// RN MobileRunReply clamp and its control (MobileRoutineRunStrip.tsx:136-168).
    public static let replyLines = 6
    public static let showFullReply = "Show the full reply"
    public static let showLessReply = "Show less of the reply"

    public static func emptyNext(botName: String, canDraft: Bool) -> String {
        canDraft
            ? "Ask \(botName) in chat to set up a routine, or start with New routine."
            : "Ask \(botName) in chat to set up a routine."
    }

    public static func offline(botName: String) -> String { "Routines are unavailable while \(botName) is offline." }
    public static func pauseFailed(_ error: String) -> String { BotL10n.chatPauseRoutineFailed(error, GoatL10n.activeLocale) }
    public static func resumeFailed(_ error: String) -> String { BotL10n.chatResumeRoutineFailed(error, GoatL10n.activeLocale) }
    public static func runFailed(_ error: String) -> String { BotL10n.chatRunRoutineFailed(error, GoatL10n.activeLocale) }
    public static func recentRuns(_ title: String) -> String { BotL10n.chatRecentRunsOf(title, GoatL10n.activeLocale) }
}

/// RN MobileNeedsYouStrip copy (MobileNeedsYouStrip.tsx:94-122).
public enum GoatBotNeedsYouCopy {
    public static func title(count: Int) -> String { count > 0 ? "Needs you · \(count)" : "Needs you" }
    public static func offline(computer: String) -> String { "Needs you · unavailable while \(computer) is offline" }
}
