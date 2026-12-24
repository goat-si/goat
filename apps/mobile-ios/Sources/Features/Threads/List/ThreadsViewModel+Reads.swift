import Foundation

/// The threads of one coordinator that a tap reads.
public struct ThreadGroupReadPlan: Sendable, Equatable {
    public let threadID: String
    public let machineID: String
    /// Its unread threads that the phone holds.
    let children: [Child]
    /// The groups that were added up for the counts on screen.
    let groups: [CountedGroup]
    /// The counts on screen came from a host. Without `groups` they are saved ones, which can not be read.
    let isCountedByHost: Bool

    struct Child: Sendable, Equatable {
        let id, machineID: String
        /// Where its card on screen ended, or zero.
        let sequence: UInt64
        var target: ThreadReadTarget?
    }
}

/// Reading from Priority and from a sheet. A tap notes every sequence before the first call goes out.
extension ThreadsViewModel {
    /// A read call, and the row that comes back when it fails.
    struct NotedRead {
        let rowID: String
        let request: ThreadReadRequest
    }

    /// Clear read threads: release the plan's rows, then mark its rows read.
    public func clearReadThreads(threads: [ThreadSummary], client: any GoatCoreClientProtocol,
                                 refresh: @escaping @MainActor () async -> Void) async {
        await runPriorityRead(priorityClearPlan(threads: threads), threads: threads, client: client, refresh: refresh)
    }

    /// RN `selectPriorityMarkReadTargets` (`threadListPriority.ts:228-248`): every Priority row, whatever its rank, with an
    /// unseen completion or a wake (or folded unseen descendants) that this connection may operate; each is released.
    public func priorityMarkAllPlan(threads: [ThreadSummary]) -> ThreadsPriorityClearPlan {
        guard lifecycle.calls.contains(.markRead) else { return ThreadsPriorityClearPlan(releaseIDs: [], markReadIDs: []) }
        let currentLayout = layout(threads: threads, selectedThreadID: nil)
        let threadsByID = Dictionary(threads.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        var plan = PriorityReadPlanBuilder()
        for id in currentLayout.priorityThreadIDs {
            guard let thread = threadsByID[id] else { continue }
            plan.add(thread, lifecycle: lifecycle, foldedUnseen: (currentLayout.foldedUnseenByParentID[id] ?? []).compactMap { threadsByID[$0] })
        }
        return plan.plan
    }

    public func canMarkAllRead(threads: [ThreadSummary]) -> Bool {
        !priorityMarkAllPlan(threads: threads).isEmpty
    }

    public func canClearRead(threads: [ThreadSummary]) -> Bool {
        !priorityClearPlan(threads: threads).isEmpty
    }

    /// Mark all as read: release the plan's rows, then mark its rows read.
    public func markAllRead(threads: [ThreadSummary], client: any GoatCoreClientProtocol,
                            refresh: @escaping @MainActor () async -> Void) async {
        await runPriorityRead(priorityMarkAllPlan(threads: threads), threads: threads, client: client, refresh: refresh)
    }

    /// RN `markPriorityRead` with the visit time RN's header picks (`thread-list-v2-priority-header.tsx:49-73`,
    /// `threadListPriority.ts:294-310`): rows leave Priority at once, each is visited at the latest wake still ahead of
    /// now among every row the header shows (else now), and a row whose visit fails comes back.
    private func runPriorityRead(_ plan: ThreadsPriorityClearPlan, threads: [ThreadSummary], client: any GoatCoreClientProtocol,
                                 refresh: @escaping @MainActor () async -> Void) async {
        let shown = layout(threads: threads, selectedThreadID: nil).priorityThreadIDs
        let released = Dictionary(uniqueKeysWithValues: plan.releaseIDs.compactMap { id in priorityHolds[id].map { (id, $0) } })
        let sequences = Dictionary(threads.map { ($0.id, $0.cardSequence) }, uniquingKeysWith: { first, _ in first })
        let reads = noteReads(of: plan.markReadIDs, sequences: sequences, client: client) + plan.groups.flatMap { noteReads(of: $0, client: client) }
        releasePriorityHolds(plan.releaseIDs)
        guard !reads.isEmpty else { return }
        let start = now()
        let visitedAt = shown.compactMap { lifecycle.lifecycle(for: $0).wokeAt }.filter { $0 > start }.max()
        let failed = await send(reads, visitedAt: visitedAt, refresh: refresh)
        for id in failed { holdInPriority(id, settled: released[id] ?? lifecycle.lifecycle(for: id).settled) }
    }

    /// Reads one row, up to its card on screen.
    func markRead(_ thread: ThreadSummary, visitedAt: Date?, client: any GoatCoreClientProtocol, refresh: @escaping @MainActor () async -> Void) async {
        let reads = noteReads(of: [thread.id], sequences: [thread.id: thread.cardSequence], client: client)
        guard !reads.isEmpty else { return }
        await run(GoatL10n.sourceText("Mark thread as read"), refresh) { for read in reads { try await read.request.send(visitedAt) } }
    }

    // MARK: - Noting

    /// One call for each thread, up to the card on screen.
    func noteReads(of ids: [String], sequences: [String: UInt64], rowID: String? = nil, targets: [String: ThreadReadTarget] = [:],
                   client: any GoatCoreClientProtocol) -> [NotedRead] {
        guard !ids.isEmpty else { return [] }
        let requests: [ThreadReadRequest]
        if let noting = ReadyClient.find(client, as: (any ThreadReadNotingClient).self) {
            requests = noting.noteReads(threadIDs: ids, sequences: sequences, targets: targets)
        } else if let list = ThreadListClientResolver.resolve(client) {
            requests = ids.map { id in
                ThreadReadRequest(threadIDs: [id]) { visitedAt in try await list.markThreadRead(threadID: id, visitedAt: visitedAt) }
            }
        } else {
            requests = []
        }
        return requests.map { NotedRead(rowID: rowID ?? $0.threadIDs.first ?? "", request: $0) }
    }

    /// One call for each group a host counted, and one for each thread that these do not cover.
    func noteReads(of plan: ThreadGroupReadPlan, client: any GoatCoreClientProtocol) -> [NotedRead] {
        if plan.isCountedByHost, plan.groups.isEmpty {
            let machineID = plan.machineID
            return [NotedRead(rowID: plan.threadID, request: ThreadReadRequest(threadIDs: plan.children.map(\.id)) { _ in
                throw GoatCoreError.environmentOffline(environmentID: machineID)
            })]
        }
        let whole = ReadyClient.find(client, as: (any ThreadReadNotingClient).self)?.noteGroupReads(plan) ?? []
        let covered = Set(whole.flatMap(\.threadIDs))
        let others = plan.children.filter { !covered.contains($0.id) }
        return whole.map { NotedRead(rowID: plan.threadID, request: $0) } + noteReads(
            of: others.map(\.id), sequences: others.reduce(into: [:]) { $0[$1.id] = $1.sequence },
            targets: others.reduce(into: [:]) { $0[$1.id] = $1.target }, client: client
        )
    }

    // MARK: - Sending

    /// Sends the calls one after the other, and gives the rows whose call failed. A full queue stops the rest.
    func send(_ reads: [NotedRead], visitedAt: Date?, refresh: @escaping @MainActor () async -> Void) async -> Set<String> {
        var failed: Set<String> = []
        var isAnyRead = false, isHalted = false
        for read in reads {
            if isHalted {
                failed.insert(read.rowID)
                continue
            }
            do {
                try await read.request.send(visitedAt)
                isAnyRead = true
            } catch {
                failed.insert(read.rowID)
                let message = GoatCoreError.userFacingMessage(for: error, fallback: ThreadOrganizeCopy.tryAgain)
                alert = ThreadsAlert(title: GoatL10n.sourceText("Mark thread as read"), message: message)
                isHalted = GoatCoreError.isTransportBackpressure(error)
            }
        }
        if isAnyRead {
            effects.lightImpact()
            await refresh()
        }
        return failed
    }
}

/// Collects what Mark all as read and Clear read threads read.
struct PriorityReadPlanBuilder {
    private var release: Set<String> = []
    private var markRead: [String] = []
    private var groups: [ThreadGroupReadPlan] = []
    private var seen: Set<String> = []

    /// True when the row has something to read.
    @discardableResult
    mutating func add(_ thread: ThreadSummary, lifecycle: ThreadListLifecycleSnapshot, foldedUnseen: [ThreadSummary]) -> Bool {
        let own = lifecycle.lifecycle(for: thread.id)
        let isUnread = own.canOperate && (thread.unreadCount > 0 || own.isWoke || own.isMarkedUnread)
        let folded = foldedUnseen.filter { lifecycle.lifecycle(for: $0.id).canOperate && !seen.contains($0.id) }
        let hasUnreadGroup = own.canOperate && (thread.childCounts.group?.unread ?? 0) > 0
        guard isUnread || !folded.isEmpty || hasUnreadGroup else { return false }
        release.insert(thread.id)
        if isUnread, seen.insert(thread.id).inserted { markRead.append(thread.id) }
        seen.formUnion(folded.map(\.id))
        if hasUnreadGroup {
            groups.append(ThreadGroupReadPlan(
                threadID: thread.id, machineID: thread.machineID,
                children: folded.map { .init(id: $0.id, machineID: $0.machineID, sequence: $0.cardSequence) },
                groups: thread.childCounts.counted, isCountedByHost: true
            ))
        } else {
            markRead += folded.map(\.id)
        }
        return true
    }

    mutating func release(_ ids: some Sequence<String>) { release.formUnion(ids) }

    var plan: ThreadsPriorityClearPlan { ThreadsPriorityClearPlan(releaseIDs: release.sorted(), markReadIDs: markRead, groups: groups) }
}
