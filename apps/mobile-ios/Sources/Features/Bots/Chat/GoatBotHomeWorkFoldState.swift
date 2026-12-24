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
        self.summary = summary ?? InlineMarkScanner.strip(thread.previewText)
        self.isSnoozed = isSnoozed
        self.childThreads = childThreads
        self.activityEntries = activityEntries
    }

    public var isRunning: Bool {
        thread.status == .working || thread.runState == .running
    }

    /// Waits on the person: an approval, an answer or a request. A run that failed or hit a usage limit asks nothing,
    /// so it is finished work (RN `groupBotWork` puts `failed` and `cancelled` in `done`).
    public var isWaiting: Bool {
        !isRunning && (
            thread.status == .approval
                || thread.status == .input
                || thread.status == .request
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
    /// Running and waiting rows shown before Show more. RN lists them all; a fleet runs dozens at once.
    public static let collapsedActiveLimit = 6
    /// Waiting rows a long running list never pushes behind Show more.
    public static let reservedWaitingRows = 3
    /// Rows each Show more adds, so a history of thousands never mounts at once.
    public static let revealStep = 20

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

    /// The rows on screen, in RN's order: running, waiting, finished.
    public struct VisibleRows: Sendable, Equatable {
        public let items: [GoatBotHomeWorkItem]
        /// Rows behind Show more.
        public let hiddenCount: Int
    }

    /// Collapsed: at most `collapsedActiveLimit` running and waiting rows plus two finished ones. Expanded: the first
    /// `revealLimit` rows.
    public func visibleRows(expanded: Bool, revealLimit: Int = Self.revealStep) -> VisibleRows {
        let activeLimit = expanded ? max(revealLimit, Self.collapsedActiveLimit) : Self.collapsedActiveLimit
        let waitingCount = min(waiting.count, max(activeLimit - running.count, Self.reservedWaitingRows))
        let runningCount = min(running.count, activeLimit - waitingCount)
        let finishedLimit = expanded
            ? max(activeLimit - runningCount - waitingCount, Self.collapsedFinishedLimit)
            : Self.collapsedFinishedLimit
        let items = Array(running.prefix(runningCount)) + Array(waiting.prefix(waitingCount))
            + Array(finished.prefix(finishedLimit))
        return VisibleRows(items: items, hiddenCount: running.count + waiting.count + finished.count - items.count)
    }

    /// RN `isMobileWorkRowCollapsed` (`MobileBotTaskList.tsx:30-39`), with the running and waiting cap.
    public func isWorkRowCollapsed(_ workID: String, showAllFinished: Bool) -> Bool {
        guard !showAllFinished, !visibleRows(expanded: false).items.contains(where: { $0.id == workID }) else { return false }
        return (running + waiting + finished).contains { $0.id == workID }
    }
}
