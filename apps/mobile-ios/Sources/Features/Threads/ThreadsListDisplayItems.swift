import Foundation

/// One rendered row or section header in `ThreadsTabView` (RN `ThreadListV2ListItem`,
/// `threadListV2ListItems.ts:20-108`).
enum ThreadsListDisplayItem: Identifiable, Equatable, Sendable {
    case priorityHeader(count: Int)
    case threadsDivider
    case unsentHeader
    case pending(NewTaskPendingDraft, showTrailingDivider: Bool)
    case pendingLoadError(String)
    case row(ThreadListRowModel)
    case shelfHeader(ThreadListShelf, count: Int, expanded: Bool)

    var id: String {
        switch self {
        case .priorityHeader: return "priority-header"
        case .threadsDivider: return "threads-divider"
        case .unsentHeader: return "unsent-header"
        case .pending(let draft, _): return "pending:\(draft.id)"
        case .pendingLoadError: return "pending-load-error"
        case .row(let row): return "row:\(row.id)"
        case .shelfHeader(let shelf, _, _): return "shelf:\(shelf.rawValue)"
        }
    }
}

/// Combines partitioned thread items and visible Unsent rows into the flat list `ThreadsTabView` renders,
/// guaranteeing no empty Priority, Threads, Unsent, or shelf header is ever drawn.
enum ThreadsListDisplayItems {
    private enum Section { case none, priority, active, shelf }

    /// `pendingError` is a failed pending-creations listing, shown under Unsent with a retry.
    static func build(items: [ThreadListItem], pending: [NewTaskPendingDraft], pendingError: String? = nil) -> [ThreadsListDisplayItem] {
        var section: Section = .none
        var priorityRows: [ThreadListRowModel] = []
        var activeRows: [ThreadListRowModel] = []
        var shelves: [(shelf: ThreadListShelf, count: Int, expanded: Bool, rows: [ThreadListRowModel])] = []

        for item in items {
            switch item {
            case .priorityHeader:
                section = .priority
            case .threadsDivider:
                section = .active
            case .shelfHeader(let shelf, let count, let expanded):
                section = .shelf
                shelves.append((shelf: shelf, count: count, expanded: expanded, rows: []))
            case .row(let row):
                switch section {
                case .priority:
                    priorityRows.append(row)
                case .none, .active:
                    activeRows.append(row)
                case .shelf:
                    if !shelves.isEmpty {
                        shelves[shelves.count - 1].rows.append(row)
                    } else {
                        activeRows.append(row)
                    }
                }
            }
        }

        var result: [ThreadsListDisplayItem] = []
        if !priorityRows.isEmpty {
            result.append(.priorityHeader(count: priorityRows.count))
            result += priorityRows.map { .row($0) }
        }

        // RN threadListV2ListItems.ts:351-364: under Priority, "Threads" heads the Unsent rows and the active rows,
        // drawn when either follows; the Unsent rows come before the active rows.
        let hasUnsent = !pending.isEmpty || pendingError != nil
        if !priorityRows.isEmpty && (hasUnsent || !activeRows.isEmpty) {
            result.append(.threadsDivider)
        }
        if hasUnsent {
            result.append(.unsentHeader)
            for (index, draft) in pending.enumerated() {
                let nextIsPending = index + 1 < pending.count || pendingError != nil
                // A hairline before the next Unsent row or the first active row (:396-401).
                result.append(.pending(draft, showTrailingDivider: nextIsPending || !activeRows.isEmpty))
            }
            if let pendingError {
                result.append(.pendingLoadError(pendingError))
            }
        }
        result += activeRows.map { .row($0) }

        for entry in shelves where entry.count > 0 || !entry.rows.isEmpty {
            result.append(.shelfHeader(entry.shelf, count: max(entry.count, entry.rows.count), expanded: entry.expanded))
            result += entry.rows.map { .row($0) }
        }
        return result
    }
}
