import Foundation

public enum ThreadsFilterScope: String, CaseIterable, Identifiable, Sendable {
    case all = "All"
    case active = "Running"
    case pinned = "Pinned"
    case archived = "Archived"

    public var id: String { rawValue }
}

public enum ThreadsLayoutMode: String, CaseIterable, Identifiable, Sendable {
    case grouped = "Grouped"
    case flat = "Flat"

    public var id: String { rawValue }
}

public struct ThreadsPaginationState: Sendable, Equatable {
    public var items: [ThreadSummary]
    public var nextCursor: String?
    public var hasMore: Bool
    public var isLoadingMore: Bool
    public var totalCount: Int

    public init(
        items: [ThreadSummary] = [],
        nextCursor: String? = nil,
        hasMore: Bool = false,
        isLoadingMore: Bool = false,
        totalCount: Int = 0
    ) {
        self.items = items
        self.nextCursor = nextCursor
        self.hasMore = hasMore
        self.isLoadingMore = isLoadingMore
        self.totalCount = totalCount
    }
}

public enum ThreadsPrimaryHeaderAction: Sendable, Equatable {
    case composeNewThread(defaultBot: BotRosterItem, availableBots: [BotRosterItem])
    case pairMachine
}

/// Pure presentation contract for thread row status indicators (`PHIL-02`, `PHIL-03`, `DESIGN.md` §1.2 item 1).
public struct ThreadRowStatusPresentation: Sendable, Equatable {
    public enum Tone: Sendable, Equatable {
        case neutral
        case attention
    }

    public let label: String
    public let tone: Tone

    public init(label: String, tone: Tone) {
        self.label = label
        self.tone = tone
    }

    /// `.idle` is silent (`nil`); `.running` and `.failed` stay monochrome neutral ink; only `.needsApproval` uses `.attention`.
    public static func presentation(for runState: ThreadRunState) -> ThreadRowStatusPresentation? {
        switch runState {
        case .idle:
            return nil
        case .running:
            return ThreadRowStatusPresentation(label: "Running", tone: .neutral)
        case .needsApproval:
            return ThreadRowStatusPresentation(label: "Needs you", tone: .attention)
        case .failed:
            return ThreadRowStatusPresentation(label: "Failed", tone: .neutral)
        }
    }
}
