import Foundation

/// RN `ThreadPriorityReadPlan` for Clear read threads (`threadListPriority.ts:256-291`): rows Priority releases and
/// rows it marks read.
public struct ThreadsPriorityClearPlan: Sendable, Equatable {
    public var releaseIDs: [String]
    public var markReadIDs: [String]
    /// Coordinators whose host reads the whole group with one call.
    public var groups: [ThreadGroupReadPlan] = []
    /// The Priority row that a folded thread or coordinator is under. That row comes back when the read fails.
    var rowIDs: [String: String] = [:]

    public var isEmpty: Bool { releaseIDs.isEmpty && markReadIDs.isEmpty && groups.isEmpty }
}

/// A coordinator whose host counts unread threads in its group, and those of them that the list holds.
struct ThreadListUnreadGroup: Sendable, Equatable {
    let coordinator: ThreadSummary
    /// A read of the group covers only what the coordinator started itself.
    let unseenChildren: [ThreadSummary]
}

extension ThreadListPartition {
    /// The unread groups of a row: its own, and those of the coordinators folded anywhere under it.
    static func unreadGroups(under root: ThreadSummary, fold: FoldResult) -> [ThreadListUnreadGroup] {
        var found: [ThreadListUnreadGroup] = [], queue = [root], seen: Set<String> = [root.id], next = 0
        while next < queue.count {
            let thread = queue[next], children = fold.childrenByParentID[thread.id] ?? []
            next += 1
            if let group = thread.childCounts.group, group.unread > 0 {
                found.append(ThreadListUnreadGroup(coordinator: thread, unseenChildren: children.filter { fold.unseenChildIDs.contains($0.id) }))
            }
            queue += children.filter { seen.insert($0.id).inserted }
        }
        return found
    }
}

/// Collects what Mark all as read and Clear read threads read.
struct PriorityReadPlanBuilder {
    private let layout: ThreadListLayout
    private let lifecycle: ThreadListLifecycleSnapshot
    private let threadsByID: [String: ThreadSummary]
    private var release: Set<String> = []
    private var markRead: [String] = []
    private var groups: [ThreadGroupReadPlan] = []
    private var rowIDs: [String: String] = [:]
    private var seen: Set<String> = []

    init(layout: ThreadListLayout, lifecycle: ThreadListLifecycleSnapshot, threadsByID: [String: ThreadSummary]) {
        (self.layout, self.lifecycle, self.threadsByID) = (layout, lifecycle, threadsByID)
    }

    /// Notes a row with everything unread under it. A row that stays in Priority, as a running one does when read threads are
    /// cleared, keeps its own state, and only what it started is read.
    mutating func add(_ thread: ThreadSummary, stays: Bool = false) {
        func canOperate(_ id: String) -> Bool { lifecycle.lifecycle(for: id).canOperate }
        func canRead(_ id: String) -> Bool { canOperate(id) || lifecycle.lifecycle(for: id).keepsReads }
        let own = lifecycle.lifecycle(for: thread.id)
        let isUnread = !stays && (own.canOperate || own.keepsReads) && (thread.unreadCount > 0 || own.isWoke || own.isMarkedUnread)
        let folded = (layout.foldedUnseenByParentID[thread.id] ?? []).filter { canRead($0) && !seen.contains($0) }.compactMap { threadsByID[$0] }
        let unread = (layout.unreadGroupsByRowID[thread.id] ?? []).filter { canOperate($0.coordinator.id) }
        guard isUnread || !folded.isEmpty || !unread.isEmpty else { return }
        if !stays { release.insert(thread.id) }
        if isUnread, seen.insert(thread.id).inserted { markRead.append(thread.id) }
        seen.formUnion(folded.map(\.id))
        for id in folded.map(\.id) + unread.map(\.coordinator.id) { rowIDs[id] = thread.id }
        var single = Set(folded.map(\.id))
        for group in unread {
            let children = group.unseenChildren.filter { single.remove($0.id) != nil }
            groups.append(ThreadGroupReadPlan(
                threadID: group.coordinator.id, machineID: group.coordinator.machineID,
                children: children.map { .init(id: $0.id, machineID: $0.machineID, sequence: $0.cardSequence) },
                groups: group.coordinator.childCounts.counted, isCountedByHost: true
            ))
        }
        markRead += folded.map(\.id).filter(single.contains)
    }

    mutating func release(_ ids: some Sequence<String>) { release.formUnion(ids) }

    var plan: ThreadsPriorityClearPlan {
        ThreadsPriorityClearPlan(releaseIDs: release.sorted(), markReadIDs: markRead, groups: groups, rowIDs: rowIDs)
    }
}
