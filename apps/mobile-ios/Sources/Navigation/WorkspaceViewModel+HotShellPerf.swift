import Foundation

/// Coordinates cold-start critical-path deferral (`B18-PERF-07`) so eager secondary RPCs
/// (such as batch linked-PR fetches on mount) wait until after the first frame + idle grace
/// or immediate user interaction, with zero overhead once released.
public final class ColdStartCriticalPathGate: @unchecked Sendable {
    private let lock = NSLock()
    private var firstFrameRendered = false
    private var released = false
    private var idleDelayNanoseconds: UInt64
    private var idleReleaseTask: Task<Void, Never>?
    private var waiters: [UUID: CheckedContinuation<Void, Never>] = [:]

    public init(idleDelayNanoseconds: UInt64 = 400_000_000) {
        self.idleDelayNanoseconds = idleDelayNanoseconds
    }

    deinit {
        let (pending, timer): ([CheckedContinuation<Void, Never>], Task<Void, Never>?) = lock.withLock {
            released = true
            let all = Array(waiters.values)
            waiters.removeAll()
            let t = idleReleaseTask
            idleReleaseTask = nil
            return (all, t)
        }
        timer?.cancel()
        for continuation in pending {
            continuation.resume()
        }
    }

    public var isFirstFrameReady: Bool {
        lock.withLock { firstFrameRendered }
    }

    public var isDeferredWorkReleased: Bool {
        lock.withLock { released }
    }

    public func configureIdleDelayNanoseconds(_ nanoseconds: UInt64) {
        lock.withLock { idleDelayNanoseconds = nanoseconds }
    }

    /// Signals that the first SwiftUI frame has painted and arms the bounded idle release timer.
    public func markFirstFrameRendered() {
        let (shouldSchedule, delayNs): (Bool, UInt64) = lock.withLock {
            firstFrameRendered = true
            guard !released, idleReleaseTask == nil else { return (false, 0) }
            return (true, idleDelayNanoseconds)
        }
        guard shouldSchedule else { return }
        if delayNs == 0 {
            release()
            return
        }
        let task = Task.detached(priority: .utility) { [weak self] in
            try? await Task.sleep(nanoseconds: delayNs)
            guard !Task.isCancelled else { return }
            self?.release()
        }
        let shouldCancelNewTask = lock.withLock { () -> Bool in
            if released || idleReleaseTask != nil { return true }
            idleReleaseTask = task
            return false
        }
        if shouldCancelNewTask {
            task.cancel()
        }
    }

    /// Immediately releases deferred cold-start RPCs on user navigation or interaction.
    public func markUserInteraction() {
        release()
    }

    /// Releases all current and future deferred callers immediately.
    public func release() {
        let (pending, timer): ([CheckedContinuation<Void, Never>], Task<Void, Never>?) = lock.withLock {
            firstFrameRendered = true
            guard !released else { return ([], nil) }
            released = true
            let all = Array(waiters.values)
            waiters.removeAll()
            let t = idleReleaseTask
            idleReleaseTask = nil
            return (all, t)
        }
        timer?.cancel()
        for continuation in pending {
            continuation.resume()
        }
    }

    /// Suspends until cold-start critical path completes (or returns immediately once released).
    /// Respects Swift task cancellation without leaking continuations.
    public func awaitDeferredWorkReady() async {
        if lock.withLock({ released }) { return }
        if Task.isCancelled { return }
        let waiterID = UUID()
        await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                let resumeNow = lock.withLock { () -> Bool in
                    if released || Task.isCancelled { return true }
                    waiters[waiterID] = continuation
                    return false
                }
                if resumeNow {
                    continuation.resume()
                }
            }
        } onCancel: { [weak self] in
            guard let self else { return }
            let cancelled = self.lock.withLock { self.waiters.removeValue(forKey: waiterID) }
            cancelled?.resume()
        }
    }
}

/// Pre-computed off-`@MainActor` snapshot diff eliminating triple O(9,639) MainActor work (`B18-PERF-05`).
enum WorkspaceTitleIndexUpdate: Sendable {
    case unchanged
    case incremental([(id: String, title: String?)])
    case replace([String: String])
}

struct PreparedWorkspaceSnapshotUpdate: Sendable {
    let isIdentical: Bool
    let snapshot: WorkspaceSnapshot
    let liveToken: LiveWorkspaceRevisionToken?
    let machinesChanged: Bool
    let activeMachineChanged: Bool
    let botsChanged: Bool
    let threadsChanged: Bool
    let titleUpdate: WorkspaceTitleIndexUpdate
    let inboxChanged: Bool
    let needsYouChanged: Bool
    let libraryChanged: Bool
}

extension WorkspaceViewModel {
    /// Exposes the resolved cold-start hot-shell file URL for regression tests.
    internal var coldStartHotShellFileURLForTesting: URL? {
        coldStartHotShellStore?.storageFileURL
    }

    /// Waits for any in-flight off-MainActor cold-start hot-shell hydration task to finish.
    internal func waitForHotShellHydrationForTesting() async {
        if let task = hotShellHydrationTask {
            await task.value
        }
    }

    /// Signals that the root view has painted its first frame, eliminating the 250ms bot hydration
    /// grace stall (`B18-PERF-08`) and arming the bounded idle release for deferred PR RPCs (`B18-PERF-07`).
    public func markColdStartFirstFrameRendered() {
        cutoverGate?.markFirstFrameReady()
        coldStartGate.markFirstFrameRendered()
        tuneLiveClientBotHydrationGrace(hasCachedState: didHydrateFromHotShell || _latestSnapshot != nil, firstFrameReady: true)
    }

    /// Signals explicit user interaction (tab switch, thread open, deep link), immediately releasing
    /// deferred cold-start PR RPCs (`B18-PERF-07`).
    public func markColdStartUserInteraction() {
        cutoverGate?.markFirstFrameReady()
        coldStartGate.markUserInteraction()
        tuneLiveClientBotHydrationGrace(hasCachedState: didHydrateFromHotShell || _latestSnapshot != nil, firstFrameReady: true)
    }

    /// Cold-start-aware wrapper for `loadThreadLinkedPullRequests(thread:)` (`B18-PERF-07`):
    /// defers eager mount-time PR RPCs until after the first frame / idle window or user interaction.
    public func loadThreadLinkedPullRequestsDeferred(
        thread: GoatThreadRef
    ) async throws -> [ThreadLinkedPullRequestRecord] {
        await coldStartGate.awaitDeferredWorkReady()
        try Task.checkCancellation()
        return try await client.loadThreadLinkedPullRequests(thread: thread)
    }

    func tuneLiveClientBotHydrationGrace(hasCachedState: Bool, firstFrameReady: Bool) {
        guard hasCachedState || firstFrameReady else { return }
        if let live = Self.unwrapReadyLiveClient(client) {
            live.applyColdStartBotHydrationTuning(
                hasCachedState: hasCachedState,
                firstFrameReady: firstFrameReady
            )
        }
    }

    nonisolated static func currentLiveRevisionToken(
        for client: any GoatCoreClientProtocol
    ) -> LiveWorkspaceRevisionToken? {
        unwrapReadyLiveClient(client)?.currentWorkspaceRevisionToken()
    }

    /// O(1) CoW storage-identity check: two Swift `Array`s sharing the same non-nil contiguous buffer
    /// pointer and element count are guaranteed element-wise identical without scanning N elements.
    nonisolated static func arraysShareIdenticalStorage<T>(_ lhs: [T], _ rhs: [T]) -> Bool {
        guard lhs.count == rhs.count else { return false }
        if lhs.isEmpty { return true }
        return lhs.withUnsafeBufferPointer { lBuf in
            rhs.withUnsafeBufferPointer { rBuf in
                lBuf.baseAddress != nil && lBuf.baseAddress == rBuf.baseAddress
            }
        }
    }

    nonisolated static func snapshotsShareIdenticalStorage(
        _ lhs: WorkspaceSnapshot,
        _ rhs: WorkspaceSnapshot
    ) -> Bool {
        lhs.accountInitials == rhs.accountInitials
            && lhs.hasMoreThreads == rhs.hasMoreThreads
            && lhs.nextThreadsCursor == rhs.nextThreadsCursor
            && lhs.isBotsSyncing == rhs.isBotsSyncing
            && lhs.activeMachine == rhs.activeMachine
            && arraysShareIdenticalStorage(lhs.machines, rhs.machines)
            && arraysShareIdenticalStorage(lhs.bots, rhs.bots)
            && arraysShareIdenticalStorage(lhs.threads, rhs.threads)
            && arraysShareIdenticalStorage(lhs.inboxItems, rhs.inboxItems)
            && arraysShareIdenticalStorage(lhs.librarySections, rhs.librarySections)
    }

    /// Runs ALL O(N) snapshot equality checks and title index diffs strictly OFF `@MainActor`,
    /// short-circuiting in O(1) via revision token or CoW buffer pointer identity whenever unchanged.
    nonisolated static func prepareSnapshotUpdate(
        previous: WorkspaceSnapshot?,
        previousTitles: [String: String],
        previousLiveToken: LiveWorkspaceRevisionToken?,
        wasHotShell: Bool,
        isCurrentlyLoaded: Bool,
        next: WorkspaceSnapshot,
        nextLiveToken: LiveWorkspaceRevisionToken?
    ) -> PreparedWorkspaceSnapshotUpdate {
        if isCurrentlyLoaded, let previous {
            if let nextLiveToken, !wasHotShell, nextLiveToken == previousLiveToken {
                return PreparedWorkspaceSnapshotUpdate(
                    isIdentical: true,
                    snapshot: next,
                    liveToken: nextLiveToken,
                    machinesChanged: false,
                    activeMachineChanged: false,
                    botsChanged: false,
                    threadsChanged: false,
                    titleUpdate: .unchanged,
                    inboxChanged: false,
                    needsYouChanged: false,
                    libraryChanged: false
                )
            }
            if snapshotsShareIdenticalStorage(previous, next) {
                return PreparedWorkspaceSnapshotUpdate(
                    isIdentical: true,
                    snapshot: next,
                    liveToken: nextLiveToken,
                    machinesChanged: false,
                    activeMachineChanged: false,
                    botsChanged: false,
                    threadsChanged: false,
                    titleUpdate: .unchanged,
                    inboxChanged: false,
                    needsYouChanged: false,
                    libraryChanged: false
                )
            }
        }

        guard let previous else {
            var initialTitles: [String: String] = [:]
            initialTitles.reserveCapacity(next.threads.count)
            for t in next.threads { initialTitles[t.id] = t.title }
            return PreparedWorkspaceSnapshotUpdate(
                isIdentical: false,
                snapshot: next,
                liveToken: nextLiveToken,
                machinesChanged: !next.machines.isEmpty,
                activeMachineChanged: next.activeMachine != nil,
                botsChanged: !next.bots.isEmpty,
                threadsChanged: !next.threads.isEmpty,
                titleUpdate: initialTitles.isEmpty ? .unchanged : .replace(initialTitles),
                inboxChanged: !next.inboxItems.isEmpty,
                needsYouChanged: next.needsYouCount != 0,
                libraryChanged: !next.librarySections.isEmpty
            )
        }

        let machinesChanged = !arraysShareIdenticalStorage(previous.machines, next.machines)
            && previous.machines != next.machines
        let activeMachineChanged = previous.activeMachine != next.activeMachine
        let botsChanged = !arraysShareIdenticalStorage(previous.bots, next.bots)
            && previous.bots != next.bots
        let threadsChanged = !arraysShareIdenticalStorage(previous.threads, next.threads)
            && previous.threads != next.threads
        let inboxChanged = !arraysShareIdenticalStorage(previous.inboxItems, next.inboxItems)
            && previous.inboxItems != next.inboxItems
        let needsYouChanged = previous.needsYouCount != next.needsYouCount
        let libraryChanged = !arraysShareIdenticalStorage(previous.librarySections, next.librarySections)
            && previous.librarySections != next.librarySections
        let scalarsChanged = previous.accountInitials != next.accountInitials
            || previous.hasMoreThreads != next.hasMoreThreads
            || previous.nextThreadsCursor != next.nextThreadsCursor
            || previous.isBotsSyncing != next.isBotsSyncing

        if isCurrentlyLoaded
            && !machinesChanged && !activeMachineChanged && !botsChanged && !threadsChanged
            && !inboxChanged && !needsYouChanged && !libraryChanged && !scalarsChanged
        {
            return PreparedWorkspaceSnapshotUpdate(
                isIdentical: true,
                snapshot: next,
                liveToken: nextLiveToken,
                machinesChanged: false,
                activeMachineChanged: false,
                botsChanged: false,
                threadsChanged: false,
                titleUpdate: .unchanged,
                inboxChanged: false,
                needsYouChanged: false,
                libraryChanged: false
            )
        }

        let titleUpdate: WorkspaceTitleIndexUpdate = threadsChanged
            ? computeTitleIndexUpdate(
                previousThreads: previous.threads,
                previousTitles: previousTitles,
                nextThreads: next.threads
            )
            : .unchanged

        return PreparedWorkspaceSnapshotUpdate(
            isIdentical: false,
            snapshot: next,
            liveToken: nextLiveToken,
            machinesChanged: machinesChanged,
            activeMachineChanged: activeMachineChanged,
            botsChanged: botsChanged,
            threadsChanged: threadsChanged,
            titleUpdate: titleUpdate,
            inboxChanged: inboxChanged,
            needsYouChanged: needsYouChanged,
            libraryChanged: libraryChanged
        )
    }

    private nonisolated static func computeTitleIndexUpdate(
        previousThreads: [ThreadSummary],
        previousTitles: [String: String],
        nextThreads: [ThreadSummary]
    ) -> WorkspaceTitleIndexUpdate {
        if previousTitles.isEmpty {
            guard !nextThreads.isEmpty else { return .unchanged }
            var built: [String: String] = [:]
            built.reserveCapacity(nextThreads.count)
            for t in nextThreads { built[t.id] = t.title }
            return .replace(built)
        }

        // Fast O(N) zero-allocation positional check for streaming preview/status ticks where thread
        // IDs stay unique (`previousTitles.count == previousThreads.count`) and keep their exact order.
        if previousTitles.count == previousThreads.count && previousThreads.count == nextThreads.count {
            var orderPreserved = true
            var positionalRenames: [(id: String, title: String?)] = []
            for idx in 0..<nextThreads.count {
                let prev = previousThreads[idx]
                let curr = nextThreads[idx]
                if prev.id != curr.id {
                    orderPreserved = false
                    break
                }
                if prev.title != curr.title {
                    positionalRenames.append((curr.id, curr.title))
                }
            }
            if orderPreserved {
                if positionalRenames.isEmpty { return .unchanged }
                if positionalRenames.count <= max(64, nextThreads.count / 4) {
                    return .incremental(positionalRenames)
                }
            }
        }

        // General delta off `@MainActor`: iterate in reverse so duplicate IDs follow exact last-wins
        // dictionary semantics (`for t in nextThreads { dict[t.id] = t.title }`).
        var mutations: [(id: String, title: String?)] = []
        var seenIDs = Set<String>()
        seenIDs.reserveCapacity(nextThreads.count)
        for t in nextThreads.reversed() {
            guard seenIDs.insert(t.id).inserted else { continue }
            if previousTitles[t.id] != t.title {
                mutations.append((t.id, t.title))
            }
        }
        for existingID in previousTitles.keys where !seenIDs.contains(existingID) {
            mutations.append((existingID, nil))
        }
        if mutations.isEmpty { return .unchanged }
        if mutations.count <= max(64, nextThreads.count / 4) {
            return .incremental(mutations)
        }
        var rebuilt: [String: String] = [:]
        rebuilt.reserveCapacity(nextThreads.count)
        for t in nextThreads { rebuilt[t.id] = t.title }
        return .replace(rebuilt)
    }

    /// Runs an async snapshot fetch (`loadWorkspaceSnapshot` or `selectMachine`) off `@MainActor`,
    /// sampling `LiveWorkspaceRevisionToken` BOTH before and after the fetch so concurrent inbound
    /// frames during snapshot construction can never stamp a newer revision token onto an older snapshot.
    func fetchAndCommitSnapshotUpdate(
        requestGen: UInt64,
        operation: @escaping @Sendable (any GoatCoreClientProtocol) async throws -> WorkspaceSnapshot
    ) async throws -> Bool {
        let clientRef = self.client
        let previousSnapshot = _latestSnapshot
        let previousTitles = threadTitlesByID
        let previousLiveToken = lastAppliedLiveRevisionToken
        let wasHotShell = didHydrateFromHotShell
        let isCurrentlyLoaded = (loadPhase == .loaded)
        let startCommitGen = snapshotCommitGeneration
        let firstFrameReady = coldStartGate.isFirstFrameReady
        let prepared = try await Self.loadOffMainActor { () async throws -> PreparedWorkspaceSnapshotUpdate in
            if let live = Self.unwrapReadyLiveClient(clientRef), (wasHotShell || firstFrameReady) {
                live.applyColdStartBotHydrationTuning(
                    hasCachedState: wasHotShell || previousSnapshot != nil,
                    firstFrameReady: firstFrameReady
                )
            }
            let tokenBefore = Self.currentLiveRevisionToken(for: clientRef)
            let next = try await operation(clientRef)
            let tokenAfter = Self.currentLiveRevisionToken(for: clientRef)
            let stableToken = (tokenBefore != nil && tokenBefore == tokenAfter) ? tokenBefore : nil
            return Self.prepareSnapshotUpdate(
                previous: previousSnapshot,
                previousTitles: previousTitles,
                previousLiveToken: previousLiveToken,
                wasHotShell: wasHotShell,
                isCurrentlyLoaded: isCurrentlyLoaded,
                next: next,
                nextLiveToken: stableToken
            )
        }
        guard requestGen == currentWorkspaceGeneration else { return false }
        hotShellHydrationTask?.cancel()
        hotShellHydrationTask = nil
        let previousMachineID = _latestSnapshot?.activeMachine?.id
        if snapshotCommitGeneration == startCommitGen {
            applyPreparedSnapshotUpdate(prepared, previousMachineID: previousMachineID)
        } else {
            let latestSnap = _latestSnapshot
            let latestTitles = threadTitlesByID
            let latestToken = lastAppliedLiveRevisionToken
            let latestHotShell = didHydrateFromHotShell
            let latestLoaded = (loadPhase == .loaded)
            let rebased = try await Self.loadOffMainActor {
                Self.prepareSnapshotUpdate(
                    previous: latestSnap,
                    previousTitles: latestTitles,
                    previousLiveToken: latestToken,
                    wasHotShell: latestHotShell,
                    isCurrentlyLoaded: latestLoaded,
                    next: prepared.snapshot,
                    nextLiveToken: prepared.liveToken
                )
            }
            guard requestGen == currentWorkspaceGeneration else { return false }
            applyPreparedSnapshotUpdate(rebased, previousMachineID: _latestSnapshot?.activeMachine?.id)
        }
        didHydrateFromHotShell = false
        return true
    }

    /// Commits a pre-diffed update on `@MainActor` in O(1) + O(K) title mutations, with zero
    /// O(9,639) `existing == next`, `threads != next.threads`, or full `threadTitlesByID` rebuilds.
    func applyPreparedSnapshotUpdate(
        _ prepared: PreparedWorkspaceSnapshotUpdate,
        previousMachineID: String?
    ) {
        if prepared.isIdentical {
            perfSnapshotSkippedIdenticalCount &+= 1
            if let token = prepared.liveToken {
                lastAppliedLiveRevisionToken = token
            }
            return
        }
        let next = prepared.snapshot
        perfSnapshotApplyCount &+= 1
        snapshotCommitGeneration &+= 1
        _latestSnapshot = next
        lastAppliedLiveRevisionToken = prepared.liveToken
        if loadPhase != .loaded { loadPhase = .loaded }
        if prepared.machinesChanged { machines = next.machines }
        if prepared.activeMachineChanged { activeMachine = next.activeMachine }
        if prepared.botsChanged { bots = next.bots }
        if prepared.threadsChanged { threads = next.threads }
        if prepared.machinesChanged || prepared.threadsChanged {
            deliveryThreadIndex = ThreadDeliveryThreadIndex(threads: next.threads, machines: next.machines)
        }
        switch prepared.titleUpdate {
        case .unchanged:
            break
        case .incremental(let mutations):
            perfTitleIndexIncrementalUpdates &+= 1
            for mutation in mutations {
                if let title = mutation.title {
                    threadTitlesByID[mutation.id] = title
                } else {
                    threadTitlesByID.removeValue(forKey: mutation.id)
                }
            }
        case .replace(let rebuiltOffMainActor):
            threadTitlesByID = rebuiltOffMainActor
        }
        if prepared.inboxChanged { inboxItems = next.inboxItems }
        if prepared.needsYouChanged { needsYouCount = next.needsYouCount }
        if prepared.libraryChanged { librarySections = next.librarySections }
        snapshotRevision &+= 1

        let validMachineIDs = Set(next.machines.map(\.id))
        let nextMachineID = next.activeMachine?.id
        if let previousMachineID, previousMachineID != nextMachineID {
            selectedThreadID = nil
            selectedThreadMachineID = nil
        } else if let selectedMachine = selectedThreadMachineID, !validMachineIDs.contains(selectedMachine) {
            selectedThreadID = nil
            selectedThreadMachineID = nil
        }
        detailViewModels = detailViewModels.filter { key, _ in
            guard let machineID = key.machineID else { return true }
            return validMachineIDs.contains(machineID)
        }
        detailAccessOrder.removeAll { detailViewModels[$0] == nil }
    }
}
