import Foundation

/// Pure folding rules for Bot Task Card long summaries (`GoatBotTaskRow.tsx:21-24,158-159`).
public enum GoatBotTaskSummaryFold {
    public static let maxCollapsedLines = 4
    public static let maxCollapsedChars = 160

    public static func isLong(_ summary: String) -> Bool {
        let lineCount = summary.split(separator: "\n", omittingEmptySubsequences: false).count
        return summary.count > maxCollapsedChars || lineCount > maxCollapsedLines
    }
}

/// One Bot Home work entry with optional child threads, summary, snooze flag, and activity entries
/// (RN `MobileBotWork.tsx`, `MobileBotTaskList.tsx`, `mobileBotWorkDetails.tsx` parity).
public struct GoatBotHomeWorkItem: Identifiable, Sendable, Equatable {
    public let id: String
    public let thread: ThreadSummary
    public let summary: String
    public let isSnoozed: Bool
    public let childThreads: [ThreadSummary]
    public let activityEntries: [ActivityEntry]

    public struct ActivityEntry: Identifiable, Sendable, Equatable {
        public let id: String
        public let text: String
        public let actorLabel: String
        public let at: Date?

        public init(id: String, text: String, actorLabel: String, at: Date? = nil) {
            self.id = id
            self.text = text
            self.actorLabel = actorLabel
            self.at = at
        }
    }

    public init(
        thread: ThreadSummary,
        summary: String? = nil,
        isSnoozed: Bool = false,
        childThreads: [ThreadSummary] = [],
        activityEntries: [ActivityEntry] = []
    ) {
        self.id = thread.id
        self.thread = thread
        self.summary = summary ?? thread.previewText
        self.isSnoozed = isSnoozed
        self.childThreads = childThreads
        self.activityEntries = activityEntries
    }

    public var isRunning: Bool {
        thread.status == .working || thread.runState == .running
    }

    public var isWaiting: Bool {
        !isRunning && (
            thread.status == .approval
                || thread.status == .input
                || thread.status == .request
                || thread.status == .failed
                || thread.status == .limited
        )
    }

    public var isFinished: Bool {
        !isRunning && !isWaiting && !isSnoozed
    }

    public var hasExpandableDetails: Bool {
        !childThreads.isEmpty
            || !summary.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !activityEntries.isEmpty
    }
}

/// Partitioning and compact finished-row cutoff matching RN `MobileBotTaskList.tsx:27-39`
/// (`MOBILE_COLLAPSED_FINISHED = 2`, `isMobileWorkRowCollapsed`, `withoutSnoozedBotTasks`).
public struct GoatBotHomeWorkPartition: Sendable, Equatable {
    public static let collapsedFinishedLimit = 2
    public static let maxExpandedWorkTasks = 20

    public let running: [GoatBotHomeWorkItem]
    public let waiting: [GoatBotHomeWorkItem]
    public let finished: [GoatBotHomeWorkItem]
    public let snoozed: [GoatBotHomeWorkItem]

    public init(items: [GoatBotHomeWorkItem]) {
        var running: [GoatBotHomeWorkItem] = []
        var waiting: [GoatBotHomeWorkItem] = []
        var finished: [GoatBotHomeWorkItem] = []
        var snoozed: [GoatBotHomeWorkItem] = []
        for item in items {
            if item.isSnoozed {
                snoozed.append(item)
            } else if item.isRunning {
                running.append(item)
            } else if item.isWaiting {
                waiting.append(item)
            } else {
                finished.append(item)
            }
        }
        self.running = running
        self.waiting = waiting
        self.finished = finished
        self.snoozed = snoozed
    }

    public var isEmpty: Bool {
        running.isEmpty && waiting.isEmpty && finished.isEmpty && snoozed.isEmpty
    }

    public var hasCollapsedFinished: Bool {
        finished.count > Self.collapsedFinishedLimit
    }

    public var hiddenFinishedCount: Int {
        max(0, finished.count - Self.collapsedFinishedLimit)
    }

    public func visibleFinished(showAllFinished: Bool) -> [GoatBotHomeWorkItem] {
        showAllFinished ? finished : Array(finished.prefix(Self.collapsedFinishedLimit))
    }

    /// RN `isMobileWorkRowCollapsed` (`MobileBotTaskList.tsx:30-39`).
    public func isWorkRowCollapsed(_ workID: String, showAllFinished: Bool) -> Bool {
        guard !showAllFinished else { return false }
        return finished.dropFirst(Self.collapsedFinishedLimit).contains { $0.id == workID }
    }
}
