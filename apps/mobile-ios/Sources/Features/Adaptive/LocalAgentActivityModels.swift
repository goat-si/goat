// Local agent activity models, collector, operating mode, card policy, and timing constants.
// Port of origin/goat2:apps/mobile/src/widgets/AgentActivity.tsx,
// origin/goat2:apps/mobile/src/features/agent-awareness/localAgentActivity.ts,
// origin/goat2:apps/mobile/src/features/agent-awareness/localAgentActivityRuntime.ts,
// origin/goat2:apps/mobile/src/features/agent-awareness/liveActivityPreferences.ts,
// origin/goat2:apps/mobile/src/features/agent-awareness/liveActivityIntervals.ts,
// and origin/goat2:apps/mobile/src/features/watch/watchSyncIntervals.ts.

import Foundation

// MARK: - Activity phases and Live Activity content
// RN: widgets/AgentActivity.tsx, features/agent-awareness/localAgentActivity.ts

public enum AgentActivityPhase: String, Codable, CaseIterable, Hashable, Sendable {
    case starting
    case running
    case waitingForApproval = "waiting_for_approval"
    case waitingForInput = "waiting_for_input"
    case completed
    case failed
    case stale
}

public struct AgentActivityRow: Codable, Hashable, Sendable {
    public var environmentID: String
    public var threadID: String
    public var projectTitle: String
    public var threadTitle: String
    public var modelTitle: String
    public var phase: AgentActivityPhase
    public var status: String
    public var updatedAt: Date
    public var deepLink: String
    /// The request the card can answer. Optional, so a card that an older build started still decodes.
    public var approval: AgentActivityApproval?
    /// The run the card can stop.
    public var runID: String?

    public init(
        environmentID: String,
        threadID: String,
        projectTitle: String,
        threadTitle: String,
        modelTitle: String,
        phase: AgentActivityPhase,
        status: String,
        updatedAt: Date,
        deepLink: String,
        approval: AgentActivityApproval? = nil,
        runID: String? = nil
    ) {
        self.approval = approval
        self.runID = runID
        self.environmentID = environmentID
        self.threadID = threadID
        self.projectTitle = projectTitle
        self.threadTitle = threadTitle
        self.modelTitle = modelTitle
        self.phase = phase
        self.status = status
        self.updatedAt = updatedAt
        self.deepLink = deepLink
    }
}

public struct AgentActivityContent: Codable, Hashable, Sendable {
    public static var staleHeaderStatus: String { GoatL10n.sourceText("Out of date") }

    public var title: String
    public var subtitle: String
    public var activeCount: Int
    public var updatedAt: Date
    public var activities: [AgentActivityRow]

    public init(
        title: String,
        subtitle: String,
        activeCount: Int,
        updatedAt: Date,
        activities: [AgentActivityRow]
    ) {
        self.title = title
        self.subtitle = subtitle
        self.activeCount = activeCount
        self.updatedAt = updatedAt
        self.activities = activities
    }

    /// Completed and failed rows stay. Every other row becomes stale so an expired card cannot claim work is still running.
    public func staleProjection() -> AgentActivityContent {
        var copy = self
        copy.activities = activities.map { row in
            if row.phase == .completed || row.phase == .failed {
                return row
            }
            var stale = row
            stale.phase = .stale
            stale.status = Self.staleHeaderStatus
            stale.approval = nil
            stale.runID = nil
            return stale
        }
        return copy
    }
}

// MARK: - Local activity inputs

public struct LocalActivityThread: Hashable, Sendable {
    public var environmentID: String
    public var threadID: String
    public var threadTitle: String
    public var projectTitle: String
    public var hasPendingApprovals: Bool
    public var hasPendingUserInput: Bool
    public var runStatus: String?
    public var runEndedAt: Date?
    public var updatedAt: Date
    /// What the card can answer or stop. Set after the threads are collected.
    public var approval: AgentActivityApproval?
    public var runID: String?

    public init(
        environmentID: String,
        threadID: String,
        threadTitle: String,
        projectTitle: String,
        hasPendingApprovals: Bool,
        hasPendingUserInput: Bool,
        runStatus: String?,
        runEndedAt: Date?,
        updatedAt: Date
    ) {
        self.environmentID = environmentID
        self.threadID = threadID
        self.threadTitle = threadTitle
        self.projectTitle = projectTitle
        self.hasPendingApprovals = hasPendingApprovals
        self.hasPendingUserInput = hasPendingUserInput
        self.runStatus = runStatus
        self.runEndedAt = runEndedAt
        self.updatedAt = updatedAt
    }
}

public struct LocalApprovalRef: Hashable, Sendable {
    public var environmentID: String, threadID: String, requestID: String
    /// Full canonical redacted approval text shown to the user; `nil` means blind/ineligible.
    public var shownText: String?
    public var requiresBiometricApproval: Bool, isTruncated: Bool

    public init(
        environmentID: String, threadID: String, requestID: String,
        shownText: String? = nil, requiresBiometricApproval: Bool = false, isTruncated: Bool = false
    ) {
        self.environmentID = environmentID; self.threadID = threadID; self.requestID = requestID
        self.shownText = shownText; self.requiresBiometricApproval = requiresBiometricApproval; self.isTruncated = isTruncated
    }
}

public struct LocalApprovalAction: Hashable, Sendable {
    public var environmentID: String, threadID: String, requestID: String, actionToken: String
    public var shownText: String, shownTextHash: String

    public init(
        environmentID: String, threadID: String, requestID: String, actionToken: String,
        shownText: String = "", shownTextHash: String = ""
    ) {
        self.environmentID = environmentID; self.threadID = threadID; self.requestID = requestID
        self.actionToken = actionToken; self.shownText = shownText; self.shownTextHash = shownTextHash
    }
}

public struct LocalActivityRun: Hashable, Sendable {
    public var status: String
    public var completedAt: Date?

    public init(status: String, completedAt: Date?) {
        self.status = status
        self.completedAt = completedAt
    }
}

public struct LocalActivityShell: Hashable, Sendable {
    public var environmentID: String
    public var id: String
    public var projectID: String
    public var title: String
    public var archivedAt: Date?
    public var sideChatOf: String?
    public var hasPendingApprovals: Bool
    public var hasPendingUserInput: Bool
    public var latestRun: LocalActivityRun?
    public var updatedAt: Date

    public init(
        environmentID: String,
        id: String,
        projectID: String,
        title: String,
        archivedAt: Date?,
        sideChatOf: String?,
        hasPendingApprovals: Bool,
        hasPendingUserInput: Bool,
        latestRun: LocalActivityRun?,
        updatedAt: Date
    ) {
        self.environmentID = environmentID
        self.id = id
        self.projectID = projectID
        self.title = title
        self.archivedAt = archivedAt
        self.sideChatOf = sideChatOf
        self.hasPendingApprovals = hasPendingApprovals
        self.hasPendingUserInput = hasPendingUserInput
        self.latestRun = latestRun
        self.updatedAt = updatedAt
    }
}

public struct LocalDecisionPending: Hashable, Sendable {
    public var threadID: String
    public var requestID: String
    public var hasApproval: Bool

    public init(threadID: String, requestID: String, hasApproval: Bool) {
        self.threadID = threadID
        self.requestID = requestID
        self.hasApproval = hasApproval
    }
}

public struct LocalDecisionFeedItem: Hashable, Sendable {
    public var status: String
    public var routedTo: String?
    public var pending: LocalDecisionPending?

    public init(status: String, routedTo: String?, pending: LocalDecisionPending?) {
        self.status = status
        self.routedTo = routedTo
        self.pending = pending
    }
}

public struct LocalAgentActivityInput: Hashable, Sendable {
    public var threads: [LocalActivityThread]
    public var approvals: [LocalApprovalRef]
    public var liveActivitiesEnabled: Bool?

    public init(threads: [LocalActivityThread], approvals: [LocalApprovalRef], liveActivitiesEnabled: Bool?) {
        self.threads = threads
        self.approvals = approvals
        self.liveActivitiesEnabled = liveActivitiesEnabled
    }
}

public enum LocalAgentActivity {
    public static let recentEndInterval: TimeInterval = 600
    public static let maxRows = 4
    /// ActivityKit allows 4 KB for the content and the attributes together.
    static let maxEncodedBytes = 3_800

    public static func statusLabel(_ phase: AgentActivityPhase) -> String {
        switch phase {
        case .starting: return GoatL10n.sourceText("Connecting")
        case .running: return GoatL10n.sourceText("Working")
        case .waitingForApproval: return GoatL10n.sourceText("Approval")
        case .waitingForInput: return GoatL10n.sourceText("Input")
        case .completed: return GoatL10n.sourceText("Done")
        case .failed: return GoatL10n.sourceText("Failed")
        case .stale: return GoatL10n.sourceText("Waiting")
        }
    }

    public static func phase(for thread: LocalActivityThread, now: Date) -> AgentActivityPhase? {
        if thread.hasPendingApprovals {
            return .waitingForApproval
        }
        if thread.hasPendingUserInput {
            return .waitingForInput
        }
        switch thread.runStatus {
        case "running", "waiting":
            return .running
        case "preparing", "queued", "starting":
            return .starting
        case "failed":
            return endedRecently(thread, now: now) ? .failed : nil
        case "completed":
            return endedRecently(thread, now: now) ? .completed : nil
        default:
            return nil
        }
    }

    public static func build(threads: [LocalActivityThread], now: Date) -> AgentActivityContent? {
        var rows: [AgentActivityRow] = []
        for thread in threads {
            guard let phase = phase(for: thread, now: now) else { continue }
            rows.append(
                AgentActivityRow(
                    environmentID: thread.environmentID,
                    threadID: thread.threadID,
                    projectTitle: thread.projectTitle,
                    threadTitle: thread.threadTitle,
                    modelTitle: "",
                    phase: phase,
                    status: statusLabel(phase),
                    updatedAt: thread.updatedAt,
                    deepLink: deepLink(environmentID: thread.environmentID, threadID: thread.threadID),
                    approval: phase == .waitingForApproval ? thread.approval : nil,
                    runID: phase == .running ? thread.runID : nil
                )
            )
        }
        guard !rows.isEmpty else { return nil }
        let ranked = rows.enumerated().sorted { left, right in
            let leftRank = phaseRank(left.element.phase)
            let rightRank = phaseRank(right.element.phase)
            if leftRank != rightRank {
                return leftRank < rightRank
            }
            if left.element.updatedAt != right.element.updatedAt {
                return left.element.updatedAt > right.element.updatedAt
            }
            return left.offset < right.offset
        }.map(\.element)
        let activeCount = ranked.filter { activePhases.contains($0.phase) }.count
        return fitted(AgentActivityContent(
            title: "GOAT",
            subtitle: GoatL10n.sourceText("Agent work in progress"),
            activeCount: activeCount,
            updatedAt: now,
            activities: withOneActionRow(Array(ranked.prefix(maxRows)))
        ))
    }

    /// The system refuses a larger card. The last rows without buttons go first.
    private static func fitted(_ content: AgentActivityContent) -> AgentActivityContent {
        var content = content
        while content.activities.count > 1, let size = try? JSONEncoder().encode(content).count, size > maxEncodedBytes,
              let last = content.activities.lastIndex(where: { $0.approval == nil && $0.runID == nil }) {
            content.activities.remove(at: last)
        }
        return content
    }

    /// The card has room for the buttons of one row: a request, or a run while nothing waits for the person.
    private static func withOneActionRow(_ rows: [AgentActivityRow]) -> [AgentActivityRow] {
        let waits = rows.contains { $0.phase == .waitingForApproval || $0.phase == .waitingForInput }
        let action = rows.firstIndex { $0.approval != nil } ?? (waits ? nil : rows.firstIndex { $0.runID != nil })
        return rows.enumerated().map { index, row in
            guard index != action else { return row }
            var plain = row
            plain.approval = nil
            plain.runID = nil
            return plain
        }
    }

    /// `encodeURIComponent`: percent-encode every UTF-8 byte outside the unreserved set.
    public static func deepLink(environmentID: String, threadID: String) -> String {
        "/threads/\(encodeURIComponent(environmentID))/\(encodeURIComponent(threadID))"
    }

    public static func watchSnapshot(
        activity: AgentActivityContent?,
        approvals: [LocalApprovalAction],
        now: Date
    ) -> WatchSnapshotInput {
        let items = (activity?.activities ?? []).map { row -> WatchActivityItem in
            let base = WatchActivityItem(
                environmentID: row.environmentID,
                threadID: row.threadID,
                title: row.threadTitle,
                project: row.projectTitle,
                phase: row.phase,
                status: row.status
            )
            guard row.phase == .waitingForApproval else { return base }
            guard let approval = approvals.first(where: {
                $0.environmentID == row.environmentID && $0.threadID == row.threadID
            }), !approval.shownText.isEmpty else {
                var handoff = base
                handoff.requiresPhoneAuth = true
                return handoff
            }
            var stamped = base
            stamped.approvalID = approval.requestID
            stamped.actionToken = approval.actionToken
            stamped.approvalText = approval.shownText
            stamped.approvalTruncated = false
            stamped.requiresPhoneAuth = false
            return stamped
        }
        return WatchSnapshotInput(
            updatedAtMs: Int64(now.timeIntervalSince1970 * 1000),
            activeCount: activity?.activeCount ?? 0,
            pendingApprovalCount: approvals.count,
            items: items
        )
    }

    private static let activePhases: Set<AgentActivityPhase> = [
        .starting, .running, .waitingForApproval, .waitingForInput,
    ]

    private static func phaseRank(_ phase: AgentActivityPhase) -> Int {
        switch phase {
        case .waitingForApproval: return 0
        case .waitingForInput: return 1
        case .failed: return 2
        case .running: return 3
        case .starting: return 4
        case .completed: return 5
        case .stale: return 6
        }
    }

    private static func endedRecently(_ thread: LocalActivityThread, now: Date) -> Bool {
        guard let ended = thread.runEndedAt else { return false }
        return now.timeIntervalSince(ended) <= recentEndInterval
    }

    private static let unreserved: Set<UInt8> = {
        let scalars = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.!~*'()".utf8
        return Set(scalars)
    }()

    private static func encodeURIComponent(_ value: String) -> String {
        let hex = Array("0123456789ABCDEF")
        var encoded = ""
        encoded.reserveCapacity(value.utf8.count)
        for byte in value.utf8 {
            if unreserved.contains(byte) {
                encoded.append(Character(UnicodeScalar(byte)))
            } else {
                encoded.append("%")
                encoded.append(hex[Int(byte >> 4)])
                encoded.append(hex[Int(byte & 0x0F)])
            }
        }
        return encoded
    }
}

public enum LocalAgentActivityCollector {
    /// Connected machines only, in the given order, de-duplicated. Archived threads, side chats, and rows with nothing to show are dropped.
    public static func collect(
        shells: [LocalActivityShell],
        connectedEnvironmentIDs: [String],
        projectTitle: (String, String) -> String,
        decisionFeed: (String) -> [LocalDecisionFeedItem],
        liveActivitiesEnabled: Bool?,
        now: Date
    ) -> LocalAgentActivityInput {
        var seen = Set<String>()
        var connected: [String] = []
        for environmentID in connectedEnvironmentIDs where seen.insert(environmentID).inserted {
            connected.append(environmentID)
        }
        let connectedSet = seen
        var threads: [LocalActivityThread] = []
        for shell in shells {
            guard connectedSet.contains(shell.environmentID), shell.archivedAt == nil else { continue }
            if let sideChat = shell.sideChatOf, !sideChat.isEmpty { continue }
            var thread = LocalActivityThread(
                environmentID: shell.environmentID,
                threadID: shell.id,
                threadTitle: shell.title,
                projectTitle: "",
                hasPendingApprovals: shell.hasPendingApprovals,
                hasPendingUserInput: shell.hasPendingUserInput,
                runStatus: shell.latestRun?.status,
                runEndedAt: shell.latestRun?.completedAt,
                updatedAt: shell.updatedAt
            )
            guard LocalAgentActivity.phase(for: thread, now: now) != nil else { continue }
            thread.projectTitle = projectTitle(shell.environmentID, shell.projectID)
            threads.append(thread)
        }
        var approvals: [LocalApprovalRef] = []
        for environmentID in connected {
            for item in decisionFeed(environmentID) {
                guard item.status == "open", item.routedTo != "parent" else { continue }
                guard let pending = item.pending, pending.hasApproval else { continue }
                approvals.append(
                    LocalApprovalRef(
                        environmentID: environmentID,
                        threadID: pending.threadID,
                        requestID: pending.requestID
                    )
                )
            }
        }
        return LocalAgentActivityInput(
            threads: threads,
            approvals: approvals,
            liveActivitiesEnabled: liveActivitiesEnabled
        )
    }
}

// MARK: - Operating mode, card policy, timers

public enum LiveActivityOperatingMode: Equatable, Hashable, Sendable {
    case disabled
    case standard
    case lowPower

    public static func resolve(enabled: Bool, supported: Bool, lowPowerMode: Bool) -> LiveActivityOperatingMode {
        if !enabled || !supported {
            return .disabled
        }
        return lowPowerMode ? .lowPower : .standard
    }
}

public enum LiveActivityDismissalPolicy: Equatable, Hashable, Sendable, CustomStringConvertible {
    case immediate
    case `default`

    public var description: String {
        switch self {
        case .immediate: return "immediate"
        case .default: return "default"
        }
    }
}

public enum LiveActivityTiming {
    public static let progressCoalesce: TimeInterval = 2
    public static let lowPowerCoalesce: TimeInterval = 5
    public static let defaultStaleAfter: TimeInterval = 900
}

public enum WatchSyncIntervals {
    public static let minimum: TimeInterval = 5
    public static let lowPower: TimeInterval = 15
}

public enum LiveActivityCardAction: Equatable, Sendable {
    case none
    case end(LiveActivityDismissalPolicy)
    case publish(AgentActivityContent)
}

public struct LiveActivityCardDecision: Equatable, Sendable {
    public var action: LiveActivityCardAction
    public var cardShown: Bool

    public init(action: LiveActivityCardAction, cardShown: Bool) {
        self.action = action
        self.cardShown = cardShown
    }
}

public enum LiveActivityCardPolicy {
    public static func decide(
        content: AgentActivityContent?,
        preference: Bool?,
        supported: Bool,
        cardShown: Bool
    ) -> LiveActivityCardDecision {
        guard let preference else {
            return LiveActivityCardDecision(action: .none, cardShown: cardShown)
        }
        if !supported || !preference {
            if cardShown {
                return LiveActivityCardDecision(action: .end(.immediate), cardShown: false)
            }
            return LiveActivityCardDecision(action: .none, cardShown: false)
        }
        guard let content else {
            if cardShown {
                return LiveActivityCardDecision(action: .end(.default), cardShown: false)
            }
            return LiveActivityCardDecision(action: .none, cardShown: false)
        }
        if content.activeCount > 0 || cardShown {
            return LiveActivityCardDecision(action: .publish(content), cardShown: true)
        }
        return LiveActivityCardDecision(action: .none, cardShown: false)
    }
}
