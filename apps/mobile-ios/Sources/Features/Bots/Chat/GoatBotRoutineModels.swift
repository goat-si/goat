import Foundation

// Native port of shipping RN GOAT Bot types; every visible string is copied from the RN source cited beside it.

// MARK: - Routines (MobileBotRoutines.tsx, scheduledTasks/*.ts, routines/operationalRoutines.ts)

public enum GoatBotRoutineSchedule: Sendable, Equatable, Hashable {
    case interval(everySeconds: Int)
    /// weekdays 0 (Sun) ... 6 (Sat); empty means daily. timeOfDay is the host's "HH:mm".
    case daily(weekdays: [Int], timeOfDay: String)
    case webhook

    /// RN scheduleLabel without the time-zone suffix (scheduleLabel.ts:7-44).
    public var label: String {
        switch self {
        case .webhook:
            return "On webhook"
        case .interval(let seconds):
            if seconds % 60 == 0 { return "Every \(seconds / 60) min" }
            return "Every \(seconds) sec"
        case .daily(let weekdays, let time):
            let names = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"]
            let days: String
            if weekdays.isEmpty {
                days = "Daily"
            } else if weekdays.count == 5 && weekdays.allSatisfy({ (1...5).contains($0) }) {
                days = "Weekdays"
            } else {
                days = weekdays.compactMap { names.indices.contains($0) ? names[$0] : nil }.joined(separator: ", ")
            }
            return "\(days) at \(time)"
        }
    }

    public func localizedLabel(locale: Locale) -> String {
        guard GoatBotHomeL10n.isKorean(locale) else { return label }
        switch self {
        case .webhook:
            return "웹훅 수신 시"
        case .interval(let seconds):
            if seconds % 60 == 0 { return "\(seconds / 60)분마다" }
            return "\(seconds)초마다"
        case .daily(let weekdays, let time):
            let days: String
            if weekdays.isEmpty {
                days = "매일"
            } else if weekdays.count == 5 && weekdays.allSatisfy({ (1...5).contains($0) }) {
                days = "평일"
            } else {
                days = weekdays.map { GoatBotHomeL10n.weekdayLabel($0, locale: locale) }
                    .filter { !$0.isEmpty }
                    .joined(separator: ", ")
            }
            return "\(days) \(time)"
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
public func goatBotRunStatusPresentation(_ status: String, dispatchFailed: Bool) -> (label: String, tone: GoatBotRunTone) {
    switch status {
    case "dispatching": return ("Dispatching", .info)
    case "queued": return ("Queued", .info)
    case "running": return ("Running", .info)
    case "completed": return ("Completed", .success)
    case "failed": return (dispatchFailed ? "Dispatch failed" : "Failed", .error)
    case "interrupted": return ("Interrupted", .warning)
    case "cancelled": return ("Cancelled", .outline)
    case "rolled_back": return ("Rolled back", .warning)
    default: return ("Outcome unavailable", .outline)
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

    public var label: String {
        switch self {
        case .schedule: return "Schedule"
        case .manual: return "Run now"
        case .event: return "Event"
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
    public var word: String {
        isQuietCompletion ? "no update" : goatBotRunStatusPresentation(status, dispatchFailed: dispatchFailed).label.lowercased()
    }

    /// RN accessibleName "Run on {time}, {word}[, {origin}]" (routineRuns.ts:59).
    public func accessibleName(clock: GoatBotClock) -> String {
        let origin = origin.map { ", \($0.label)" } ?? ""
        return "Run on \(clock.runTime(requestedAt)), \(word)\(origin)"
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
    botName: String
) -> String {
    if run.state == .inFlight { return "Still running." }
    if run.isQuietCompletion { return "No update" }
    if run.dispatchFailed {
        // The routine's last error belongs to this run only when it is the routine's last run.
        let error = isNewest && lastRun?.firingID == run.firingID
            ? lastRun?.error?.split(separator: "\n").first.map { $0.trimmingCharacters(in: .whitespaces) }
            : nil
        if let error, !error.isEmpty { return error }
        return "This run didn't reach \(botName)."
    }
    if run.state == .unsettled { return "Details for this run aren't available." }
    return run.replyText ?? "Details for this run aren't available."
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
        if !enabled { return "Paused" }
        if isWebhook { return "Listening" }
        guard let nextRunAt else { return "Not scheduled" }
        let diff = nextRunAt.timeIntervalSince(now)
        return diff > 60 ? "Next run \(goatBotTimeUntil(diff))" : "Due now"
    }

    /// Localized next-run text replacing ambiguous "Next run due" with clear EN/KO copy.
    public func localizedNextRunText(now: Date, locale: Locale) -> String {
        let ko = GoatBotHomeL10n.isKorean(locale)
        if !enabled { return ko ? "일시중지됨" : "Paused" }
        if isWebhook { return ko ? "대기 중" : "Listening" }
        guard let nextRunAt else { return ko ? "예약 없음" : "Not scheduled" }
        let diff = nextRunAt.timeIntervalSince(now)
        if diff <= 60 { return ko ? "곧 실행 예정" : "Due now" }
        return ko ? "다음 실행 \(goatBotLocalizedTimeUntil(diff, locale: locale))" : "Next run \(goatBotTimeUntil(diff))"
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
        let ko = GoatBotHomeL10n.isKorean(locale)
        guard let lastRun else { return ko ? "아직 실행 없음" : "Not run yet" }
        let when = lastRun.at.map { " \(goatBotLocalizedTimeAgo($0, now: now, locale: locale))" } ?? ""
        let rawError = lastRun.error?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let formattedError = GoatBotRoutineErrorFormatter.localizedSummary(rawError, locale: locale)
        let presentation = goatBotRunStatusPresentation(lastRun.status, dispatchFailed: lastRun.dispatchFailed)
        let statusWord: String
        if !rawError.isEmpty && presentation.tone == .success {
            statusWord = GoatBotRoutineErrorFormatter.isUnconfirmedError(rawError)
                ? (ko ? "확인되지 않음" : "unconfirmed")
                : (ko ? "확인 필요" : "needs attention")
        } else if ko {
            switch lastRun.status {
            case "dispatching": statusWord = "전달 중"
            case "queued": statusWord = "대기 중"
            case "running": statusWord = "실행 중"
            case "completed": statusWord = "완료"
            case "failed": statusWord = lastRun.dispatchFailed ? "전달 실패" : "실패"
            case "interrupted": statusWord = "중단됨"
            case "cancelled": statusWord = "취소됨"
            case "rolled_back": statusWord = "되돌려짐"
            default: statusWord = "결과 없음"
            }
        } else {
            statusWord = presentation.label.lowercased()
        }
        let prefix = ko ? "마지막 실행\(when)" : "Last run\(when)"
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
        let first = enabled
            ? (workTrigger
                ? "Signed deliveries to the webhook URL start work in its project."
                : "Deliveries to the webhook URL start this routine.")
            : "Resume this trigger to run it on incoming deliveries."
        guard workTrigger else { return first }
        let second = rotateFromEdit ? GoatBotRoutineCrudCopy.rotateFromEdit : "Manage the URL and signing secret on web or desktop."
        return "\(first) \(second)"
    }

    /// RN switch accessibility label (MobileBotRoutines.tsx:269-273).
    public var switchAccessibilityLabel: String { enabled ? "Pause \(title)" : "Resume \(title)" }
}

/// RN formatTimeUntil (scheduleLabel.ts:56-63).
public func goatBotTimeUntil(_ seconds: TimeInterval) -> String {
    let minutes = Int((seconds / 60).rounded(.up))
    if minutes < 2 { return "in under a minute" }
    if minutes < 60 { return "in \(minutes)m" }
    let hours = Int((Double(minutes) / 60).rounded())
    if hours < 24 { return "in \(hours)h" }
    return "in \(Int((Double(hours) / 24).rounded()))d"
}

/// RN timeAgo (botRoutines.ts:92-99).
public func goatBotTimeAgo(_ date: Date, now: Date) -> String {
    let minutes = Int(max(0, now.timeIntervalSince(date)) / 60)
    if minutes < 1 { return "just now" }
    if minutes < 60 { return "\(minutes)m ago" }
    let hours = minutes / 60
    if hours < 24 { return "\(hours)h ago" }
    return "\(hours / 24)d ago"
}

public func goatBotLocalizedTimeUntil(_ seconds: TimeInterval, locale: Locale) -> String {
    guard GoatBotHomeL10n.isKorean(locale) else { return goatBotTimeUntil(seconds) }
    let minutes = Int((seconds / 60).rounded(.up))
    if minutes < 2 { return "1분 이내" }
    if minutes < 60 { return "\(minutes)분 후" }
    let hours = Int((Double(minutes) / 60).rounded())
    if hours < 24 { return "\(hours)시간 후" }
    return "\(Int((Double(hours) / 24).rounded()))일 후"
}

public func goatBotLocalizedTimeAgo(_ date: Date, now: Date, locale: Locale) -> String {
    guard GoatBotHomeL10n.isKorean(locale) else { return goatBotTimeAgo(date, now: now) }
    let minutes = Int(max(0, now.timeIntervalSince(date)) / 60)
    if minutes < 1 { return "방금 전" }
    if minutes < 60 { return "\(minutes)분 전" }
    let hours = minutes / 60
    if hours < 24 { return "\(hours)시간 전" }
    return "\(hours / 24)일 전"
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
        title = "Run routine on \(machineLabel)?"
        message = "Start “\(routineTitle)” now on \(machineLabel)?"
        confirmText = "Run on \(machineLabel)"
        cancelText = "Cancel"
    }
}

public enum GoatBotRoutineCopy {
    public static let sectionTitle = "Routines"
    public static let newRoutine = "New routine"
    /// The draft New routine puts in the chat composer (mobileBotRoutineEntry.ts:7).
    public static let newRoutineDraft = "Set up a routine: "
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
    public static func pauseFailed(_ error: String) -> String { "Couldn't pause this routine: \(error)" }
    public static func resumeFailed(_ error: String) -> String { "Couldn't resume this routine: \(error)" }
    public static func runFailed(_ error: String) -> String { "Couldn't run this routine: \(error)" }
    public static func recentRuns(_ title: String) -> String { "Recent runs of \(title)" }
}

/// RN MobileNeedsYouStrip copy (MobileNeedsYouStrip.tsx:94-122).
public enum GoatBotNeedsYouCopy {
    public static func title(count: Int) -> String { count > 0 ? "Needs you · \(count)" : "Needs you" }
    public static func offline(computer: String) -> String { "Needs you · unavailable while \(computer) is offline" }
}
