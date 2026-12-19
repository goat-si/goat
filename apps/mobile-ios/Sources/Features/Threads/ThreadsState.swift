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
