import Foundation

/// One rendered row or section header in `ThreadsTabView` (RN `ThreadListV2ListItem`,
/// `threadListV2ListItems.ts:20-108`).
enum ThreadsListDisplayItem: Identifiable, Equatable, Sendable {
    case priorityHeader(count: Int)
    case threadsDivider
    case unsentHeader
    case pending(NewTaskPendingDraft, showTrailingDivider: Bool)
    case row(ThreadListRowModel)
    case shelfHeader(ThreadListShelf, count: Int, expanded: Bool)

    var id: String {
        switch self {
        case .priorityHeader: return "priority-header"
        case .threadsDivider: return "threads-divider"
        case .unsentHeader: return "unsent-header"
        case .pending(let draft, _): return "pending:\(draft.id)"
        case .row(let row): return "row:\(row.id)"
        case .shelfHeader(let shelf, _, _): return "shelf:\(shelf.rawValue)"
        }
    }
}

/// Combines partitioned thread items and visible Unsent rows into the flat list `ThreadsTabView` renders.
enum ThreadsListDisplayItems {
    static func build(items: [ThreadListItem], pending: [NewTaskPendingDraft]) -> [ThreadsListDisplayItem] {
        let split = ThreadsTabView.pendingInsertion(in: items, hasPending: !pending.isEmpty)
        var result: [ThreadsListDisplayItem] = items[..<split.index].map(mapItem)
        if split.addsThreadsLabel {
            result.append(.threadsDivider)
        }
        if !pending.isEmpty {
            result.append(.unsentHeader)
            let nextItem = split.index < items.count ? items[split.index] : nil
            for (index, draft) in pending.enumerated() {
                result.append(.pending(
                    draft,
                    showTrailingDivider: ThreadsTabView.pendingTrailingDivider(
                        at: index, count: pending.count, nextItem: nextItem
                    )
                ))
            }
        }
        result += items[split.index...].map(mapItem)
        return result
    }

    private static func mapItem(_ item: ThreadListItem) -> ThreadsListDisplayItem {
        switch item {
        case .priorityHeader(let count): return .priorityHeader(count: count)
        case .threadsDivider: return .threadsDivider
        case .row(let row): return .row(row)
        case .shelfHeader(let shelf, let count, let expanded):
            return .shelfHeader(shelf, count: count, expanded: expanded)
        }
    }
}
