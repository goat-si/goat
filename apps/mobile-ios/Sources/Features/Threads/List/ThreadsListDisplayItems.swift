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
    case launchGroup(ThreadListLaunchGroupModel)
    case launchMore(parentID: String, machineID: String, depth: Int, hidden: Int, loadedCount: Int)
    case launchStatus(parentID: String, machineID: String, depth: Int, state: ThreadListLaunchStatusState)
    case shelfHeader(ThreadListShelf, count: Int, expanded: Bool)

    var id: String {
        switch self {
        case .priorityHeader: return "priority-header"
        case .threadsDivider: return "threads-divider"
        case .unsentHeader: return "unsent-header"
        case .pending(let draft, _): return "pending:\(draft.id)"
        case .pendingLoadError: return "pending-load-error"
        case .row(let row): return "row:\(row.id)"
        case .launchGroup(let group): return "launch-group:\(group.parentID)"
        case .launchMore(let parentID, _, _, _, _): return "launch-more:\(parentID)"
        case .launchStatus(let parentID, _, _, _): return "launch-status:\(parentID)"
        case .shelfHeader(let shelf, _, _): return "shelf:\(shelf.rawValue)"
        }
    }
}

/// Combines partitioned thread items and visible Unsent rows into the flat list `ThreadsTabView` renders,
/// guaranteeing no empty Priority, Threads, Unsent, or shelf header is ever drawn.
enum ThreadsListDisplayItems {
    /// The rows with a hairline under them: only those another thread row follows (RN `showTrailingDivider`,
    /// `threadListV2ListItems.ts:396-404`). A row over its own launch fold, a header or the end has none.
    static func dividedRowIDs(_ items: [ThreadsListDisplayItem]) -> Set<String> {
        Set(zip(items, items.dropFirst()).compactMap { item, next in
            if case .row(let row) = item, case .row = next { row.id } else { nil }
        })
    }

    private enum Section { case none, priority, active, shelf }

    /// `pendingError` is a failed pending-creations listing, shown under Unsent with a retry.
    static func build(items: [ThreadListItem], pending: [NewTaskPendingDraft], pendingError: String? = nil) -> [ThreadsListDisplayItem] {
        var section: Section = .none
        var priorityCount = 0
        var priorityEntries: [ThreadsListDisplayItem] = []
        var activeEntries: [ThreadsListDisplayItem] = []
        var shelves: [(shelf: ThreadListShelf, count: Int, expanded: Bool, entries: [ThreadsListDisplayItem])] = []

        func appendEntry(_ entry: ThreadsListDisplayItem) {
            switch section {
            case .priority:
                priorityEntries.append(entry)
            case .none, .active:
                activeEntries.append(entry)
            case .shelf:
                if !shelves.isEmpty {
                    shelves[shelves.count - 1].entries.append(entry)
                } else {
                    activeEntries.append(entry)
                }
            }
        }

        var groupMetaByParentID: [String: (machineID: String, loadedCount: Int)] = [:]
        for item in items {
            switch item {
            case .priorityHeader(let count):
                section = .priority
                priorityCount = count
            case .threadsDivider:
                section = .active
            case .shelfHeader(let shelf, let count, let expanded):
                section = .shelf
                shelves.append((shelf: shelf, count: count, expanded: expanded, entries: []))
            case .row(let row):
                appendEntry(.row(row))
            case .launchGroup(let group):
                groupMetaByParentID[group.parentID] = (group.machineID, group.loadedCount)
                appendEntry(.launchGroup(group))
            case .launchMore(let parentID, let depth, let hidden):
                let meta = groupMetaByParentID[parentID]
                appendEntry(.launchMore(
                    parentID: parentID,
                    machineID: meta?.machineID ?? "",
                    depth: depth,
                    hidden: hidden,
                    loadedCount: meta?.loadedCount ?? 0
                ))
            case .launchStatus(let parentID, let machineID, let depth, let state):
                appendEntry(.launchStatus(parentID: parentID, machineID: machineID, depth: depth, state: state))
            }
        }

        var result: [ThreadsListDisplayItem] = []
        if !priorityEntries.isEmpty {
            let rootPriorityCount = priorityEntries.reduce(into: 0) { count, entry in
                if case .row(let row) = entry, row.depth == 0 { count += 1 }
            }
            result.append(.priorityHeader(count: max(priorityCount, rootPriorityCount)))
            result += priorityEntries
        }

        // RN threadListV2ListItems.ts:351-364: under Priority, "Threads" heads the Unsent rows and the active rows,
        // drawn when either follows; the Unsent rows come before the active rows.
        let hasUnsent = !pending.isEmpty || pendingError != nil
        if !priorityEntries.isEmpty && (hasUnsent || !activeEntries.isEmpty) {
            result.append(.threadsDivider)
        }
        if hasUnsent {
            result.append(.unsentHeader)
            for (index, draft) in pending.enumerated() {
                let nextIsPending = index + 1 < pending.count || pendingError != nil
                // A hairline before the next Unsent row or the first active row (:396-401).
                result.append(.pending(draft, showTrailingDivider: nextIsPending || !activeEntries.isEmpty))
            }
            if let pendingError {
                result.append(.pendingLoadError(pendingError))
            }
        }
        result += activeEntries

        for entry in shelves where entry.count > 0 || !entry.entries.isEmpty {
            let rootShelfCount = entry.entries.reduce(into: 0) { count, item in
                if case .row(let row) = item, row.depth == 0 { count += 1 }
            }
            result.append(.shelfHeader(entry.shelf, count: max(entry.count, rootShelfCount), expanded: entry.expanded))
            result += entry.entries
        }
        return result
    }
}
