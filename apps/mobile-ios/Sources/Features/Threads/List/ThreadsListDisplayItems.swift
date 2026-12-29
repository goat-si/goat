import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// One rendered row or section header in `ThreadsTabView` (RN `ThreadListV2ListItem`,
/// `threadListV2ListItems.ts:20-108`).
enum ThreadsListDisplayItem: Identifiable, Equatable, Sendable {
    case pinnedHeader(count: Int)
    case priorityHeader(count: Int)
    case threadsDivider
    case unsentHeader
    case pending(NewTaskPendingDraft, showTrailingDivider: Bool)
    case pendingLoadError(String)
    case row(ThreadListRowModel)
    case launchGroup(ThreadListLaunchGroupModel)
    /// A job an external client started, among the coordinators.
    case externalJob(ExternalJobItem)
    case shelfHeader(ThreadListShelf, count: Int, expanded: Bool)
    case projectHeader(ThreadProjectHeaderModel)
    case projectMore(ThreadProjectMoreModel)

    var id: String {
        switch self {
        case .pinnedHeader: return "pinned-header"
        case .priorityHeader: return "priority-header"
        case .threadsDivider: return "threads-divider"
        case .unsentHeader: return "unsent-header"
        case .pending(let draft, _): return "pending:\(draft.id)"
        case .pendingLoadError: return "pending-load-error"
        case .row(let row): return "row:\(row.id)"
        case .launchGroup(let group): return "launch-group:\(group.parentID)"
        case .externalJob(let item): return "job:\(item.id)"
        case .shelfHeader(let shelf, _, _): return "shelf:\(shelf.rawValue)"
        case .projectHeader(let header): return "project:\(header.key)"
        case .projectMore(let more): return "project-more:\(more.key)"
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
            switch (item, next) {
            case (.row(let row), .row), (.row(let row), .externalJob): row.id
            case (.externalJob(let job), .row), (.externalJob(let job), .externalJob): job.id
            default: nil
            }
        })
    }

    private enum Section { case none, pinned, priority, active, shelf, projects }

    /// The jobs among the threads, by urgency and then the newest first. The threads keep their own order.
    private static func placing(_ jobs: [ExternalJobItem], among entries: [ThreadsListDisplayItem]) -> [ThreadsListDisplayItem] {
        guard !jobs.isEmpty else { return entries }
        // The times stand on the other side, which puts the newest first. The smallest time has no negative.
        let ordered = jobs.enumerated().map { (rank: $1.priorityRank, at: $1.updatedAtMs, offset: $0, item: $1) }
            .sorted { ($0.rank, $1.at, $0.offset) < ($1.rank, $0.at, $1.offset) }
        var placed: [ThreadsListDisplayItem] = [], rest = entries[...]
        for job in ordered {
            while case .row(let row)? = rest.first, (row.priorityRank, job.at) <= (job.rank, row.promptedAtMs) {
                placed.append(rest.removeFirst())
                // The line of its group stays under the row.
                while case .launchGroup? = rest.first { placed.append(rest.removeFirst()) }
            }
            placed.append(.externalJob(job.item))
        }
        return placed + rest
    }

    /// `pendingError` is a failed pending-creations listing, shown under Unsent with a retry.
    static func build(
        items: [ThreadListItem], pending: [NewTaskPendingDraft], pendingError: String? = nil, jobs: [ExternalJobItem] = []
    ) -> [ThreadsListDisplayItem] {
        var section: Section = .none
        var pinnedCount = 0
        var pinnedEntries: [ThreadsListDisplayItem] = []
        var priorityCount = 0
        var priorityEntries: [ThreadsListDisplayItem] = []
        var activeEntries: [ThreadsListDisplayItem] = []
        var projectEntries: [ThreadsListDisplayItem] = []
        var shelves: [(shelf: ThreadListShelf, count: Int, expanded: Bool, entries: [ThreadsListDisplayItem])] = []

        func appendEntry(_ entry: ThreadsListDisplayItem) {
            switch section {
            case .pinned:
                pinnedEntries.append(entry)
            case .priority:
                priorityEntries.append(entry)
            case .none, .active:
                activeEntries.append(entry)
            case .projects:
                projectEntries.append(entry)
            case .shelf:
                if !shelves.isEmpty {
                    shelves[shelves.count - 1].entries.append(entry)
                } else {
                    activeEntries.append(entry)
                }
            }
        }

        for item in items {
            switch item {
            case .pinnedHeader(let count):
                section = .pinned
                pinnedCount = count
            case .priorityHeader(let count):
                section = .priority
                priorityCount = count
            case .threadsDivider:
                section = .active
            case .shelfHeader(let shelf, let count, let expanded):
                section = .shelf
                shelves.append((shelf: shelf, count: count, expanded: expanded, entries: []))
            case .projectHeader(let header):
                section = .projects
                appendEntry(.projectHeader(header))
            case .projectMore(let more):
                appendEntry(.projectMore(more))
            case .row(let row):
                appendEntry(.row(row))
            case .launchGroup(let group):
                appendEntry(.launchGroup(group))
            }
        }

        priorityCount += jobs.count
        priorityEntries = placing(jobs, among: priorityEntries)
        var result: [ThreadsListDisplayItem] = []
        // Pinned sits above Priority (web `ThreadSidebarProjectsView.tsx`).
        if !pinnedEntries.isEmpty {
            let rootPinnedCount = pinnedEntries.reduce(into: 0) { count, entry in
                if case .row = entry { count += 1 }
            }
            result.append(.pinnedHeader(count: max(pinnedCount, rootPinnedCount)))
            result += pinnedEntries
        }
        if !priorityEntries.isEmpty {
            let rootPriorityCount = priorityEntries.reduce(into: 0) { count, entry in
                switch entry { case .row, .externalJob: count += 1; default: break }
            }
            // By project there is no Priority. The jobs of external clients stand above the projects.
            if projectEntries.isEmpty { result.append(.priorityHeader(count: max(priorityCount, rootPriorityCount))) }
            result += priorityEntries
        }

        // RN threadListV2ListItems.ts:351-364: under Priority (or Pinned), "Threads" heads the Unsent rows and the active
        // rows, drawn when either follows; the Unsent rows come before the active rows.
        let hasUnsent = !pending.isEmpty || pendingError != nil
        if projectEntries.isEmpty && (!pinnedEntries.isEmpty || !priorityEntries.isEmpty) && (hasUnsent || !activeEntries.isEmpty) {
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
        result += projectEntries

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

private extension ThreadListRowModel {
    /// 0 needs the person, 1 works, 2 has news or is held in Priority.
    var priorityRank: Int {
        let own = ThreadListPartition.priorityRank(thread, lifecycle: lifecycle, settled: lifecycle.settled, heldSettled: nil)
        return liftedPriorityRank(own, lift: lift) ?? 2
    }

    /// What orders the threads of one rank.
    var promptedAtMs: Int64 { Int64(saturating: ((thread.lastPromptAt ?? thread.updatedAt)?.timeIntervalSince1970 ?? 0) * 1000) }
}

private extension ExternalJobItem {
    /// As for a thread.
    var priorityRank: Int {
        switch job.status {
        case .needsYou: 0
        case .running: 1
        default: 2
        }
    }

    var updatedAtMs: Int64 { LiveGoatCoreClientFrames.parseRFC3339Ms(job.updatedAt) ?? 0 }
}
