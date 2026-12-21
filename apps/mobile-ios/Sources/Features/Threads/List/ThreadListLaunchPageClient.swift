import Foundation
import SwiftUI

/// Result of fetching one page of child threads (launched children or local subagents) for a parent row.
public struct ThreadLaunchPageFetchResult: Sendable, Equatable {
    public let children: [ThreadSummary]
    public let nextTarget: ThreadLaunchPageTarget?

    public init(children: [ThreadSummary], nextTarget: ThreadLaunchPageTarget? = nil) {
        self.children = children
        self.nextTarget = nextTarget
    }
}

/// Optional host client seam for lazily fetching unloaded child threads (depth 1, 2, 3+ — local or remote peer)
/// when the user expands a launch group pill (`v N threads`) or taps `+N more`.
public protocol ThreadLaunchPageClient: Sendable {
    func fetchLaunchChildren(
        parentThreadID: String,
        machineID: String,
        cursor: String?
    ) async throws -> ThreadLaunchPageFetchResult
}

/// Resolves `ThreadLaunchPageClient` across forwarding wrappers (`CutoverGatedGoatCoreClient`,
/// `DeferredLiveGoatCoreClient`) without modifying `Sources/Core/**` or `Sources/App/**`.
public enum ThreadLaunchPageClientResolver {
    public static func resolve(_ client: any GoatCoreClientProtocol) async throws -> (any ThreadLaunchPageClient)? {
        var current: any GoatCoreClientProtocol = client
        var hops = 0
        while hops < 6 {
            if let direct = current as? any ThreadLaunchPageClient {
                return direct
            }
            guard let forwarding = current as? any GoatCoreClientForwarding else {
                return nil
            }
            let next = try await forwarding.forwardingTarget(operation: "loading nested threads")
            if ObjectIdentifier(type(of: next)) == ObjectIdentifier(type(of: current)) {
                return next as? any ThreadLaunchPageClient
            }
            current = next
            hops += 1
        }
        return current as? any ThreadLaunchPageClient
    }

    /// Mirrors `ThreadListPartition.ThreadLookupIndex` folding rules (`foldsUnderLauncherRow` +
    /// `organizedParent` + active `parentThreadID`) so promoted or non-foldable local `delegate_task`
    /// threads never enter `fetchedLaunchChildrenByParentID`.
    static func matchesParent(
        _ candidate: ThreadSummary,
        parentScopedID: String,
        parentRawID: String,
        parentMachineID: String,
        lifecycle: ThreadListLifecycleSnapshot = .empty
    ) -> Bool {
        guard !candidate.isArchived,
              candidate.sideChatOfThreadID == nil,
              candidate.id != parentScopedID,
              !candidate.isPinned,
              candidate.organizedParent != .detached else {
            return false
        }
        if candidate.isHiddenLineageChild && !ThreadListPartition.isActiveLocalSubagent(candidate, lifecycle: lifecycle) {
            return false
        }
        if case .parent(let orgTarget) = candidate.organizedParent {
            return candidate.machineID == parentMachineID
                && HostScopedThreadID.rawThreadID(from: orgTarget) == parentRawID
        }
        if let origin = candidate.launchOrigin {
            let isSubagent = candidate.parentThreadID != nil
            if foldsUnderLauncherRow(
                launchedByKind: origin.kind,
                via: origin.via,
                launcherEnvironmentID: origin.environmentID,
                isSubagentLineage: isSubagent,
                pinned: false
            ) {
                let rawOrigin = HostScopedThreadID.rawThreadID(from: origin.threadID)
                if rawOrigin == parentRawID {
                    let env = (origin.environmentID?.isEmpty == false ? origin.environmentID : nil)
                        ?? HostScopedThreadID.environmentID(from: origin.threadID)
                    if env == nil || env == parentMachineID || candidate.machineID == parentMachineID {
                        return true
                    }
                }
            }
        } else if let launchedBy = candidate.launchedBy,
                  let lineageParent = candidate.lineageParentThreadID,
                  !lineageParent.isEmpty,
                  foldsUnderLauncherRow(
                      launchedByKind: launchedBy,
                      via: candidate.launchedByVia,
                      launcherEnvironmentID: candidate.launchedByEnvironmentID,
                      isSubagentLineage: candidate.parentThreadID != nil || candidate.lineageRelationship?.lowercased() == "subagent",
                      pinned: false
                  ),
                  HostScopedThreadID.rawThreadID(from: lineageParent) == parentRawID {
            let env = (candidate.launchedByEnvironmentID?.isEmpty == false ? candidate.launchedByEnvironmentID : nil)
                ?? HostScopedThreadID.environmentID(from: lineageParent)
            if env == nil || env == parentMachineID || candidate.machineID == parentMachineID {
                return true
            }
        }
        if let directParent = candidate.parentThreadID, !directParent.isEmpty,
           HostScopedThreadID.rawThreadID(from: directParent) == parentRawID {
            let env = HostScopedThreadID.environmentID(from: directParent)
            if env == nil || env == parentMachineID || candidate.machineID == parentMachineID {
                return true
            }
        }
        return false
    }
}

extension LiveGoatCoreClient: ThreadLaunchPageClient {
    /// Prefix aligned with `LiveFleetCardPagesStore` (`fleet-list-`) so one-shot child fetches are
    /// accepted by `checkStaleCardsSubID` and never wipe live project/launch pages on `card_page`.
    static let oneShotLaunchChildrenSubIDPrefix = "fleet-list-launch-children-"

    public func fetchLaunchChildren(
        parentThreadID: String,
        machineID: String,
        cursor: String?
    ) async throws -> ThreadLaunchPageFetchResult {
        let rawParentID = HostScopedThreadID.rawThreadID(from: parentThreadID)
        let resolvedMachineID = machineID.isEmpty
            ? (HostScopedThreadID.environmentID(from: parentThreadID) ?? "")
            : machineID
        let parentScopedID = resolvedMachineID.isEmpty
            ? parentThreadID
            : HostScopedThreadID.format(environmentID: resolvedMachineID, threadID: rawParentID)

        // 1. Resolve direct or hub-relayed socket:
        //    - Direct home-hub socket uses `includeRemote: true` so `launch_pages/2` hosts use
        //      `LaunchCursorKind::Cross` and return cross-machine children too (P1-3).
        //    - Hub-relayed peer resolves `frames.catalog.localNodeID(forTransport:)` / paired `nodeID`
        //      so `projectPage["nodeId"]` carries the peer's real node ID rather than transport env ID.
        let homeEnvID = socketGovernor.currentHomeEnvironmentID
            ?? lock.withLock { activeMachineID ?? machineOrder.first }
        let dispatchTarget: (socketID: String, includeRemote: Bool, remoteNodeID: String?)? = lock.withLock {
            if !resolvedMachineID.isEmpty, let directSocket = socketIDByEnv[resolvedMachineID], !directSocket.isEmpty {
                let isHub = (homeEnvID == nil || homeEnvID == resolvedMachineID)
                return (directSocket, isHub, nil)
            }
            if let hubEnvID = homeEnvID, let hubSocket = socketIDByEnv[hubEnvID], !hubSocket.isEmpty {
                if !resolvedMachineID.isEmpty && resolvedMachineID != hubEnvID {
                    let peerNodeID = frames.catalog.localNodeID(forTransport: resolvedMachineID)
                        ?? pairedMachines[resolvedMachineID]?.nodeID
                        ?? resolvedMachineID
                    return (hubSocket, true, peerNodeID)
                }
                return (hubSocket, true, nil)
            }
            return nil
        }

        if let target = dispatchTarget {
            let subID = "\(Self.oneShotLaunchChildrenSubIDPrefix)\(UUID().uuidString)"
            var projectPage: [String: Any] = [
                "kind": "children",
                "parentThreadId": rawParentID,
                "before": cursor ?? NSNull(),
            ]
            if let remoteNodeID = target.remoteNodeID {
                projectPage["nodeId"] = remoteNodeID
            }
            let frameJSON = LiveGoatCoreClientProjections.encodeJSON([
                "type": "subscribe_cards",
                "subId": subID,
                "includeRemote": target.includeRemote,
                "projectPage": projectPage,
            ])
            try bridge.sendRawText(socketID: target.socketID, text: frameJSON)
            defer {
                let unsub = LiveGoatCoreClientProjections.encodeJSON([
                    "type": "unsubscribe",
                    "subId": subID,
                ])
                try? bridge.sendRawText(socketID: target.socketID, text: unsub)
            }
            await waitForStreamedChildrenSettle(maxWaitSeconds: 1.2, settleDebounceSeconds: 0.12)
        }

        var matched = frames.liveThreads().filter {
            ThreadLaunchPageClientResolver.matchesParent(
                $0,
                parentScopedID: parentScopedID,
                parentRawID: rawParentID,
                parentMachineID: resolvedMachineID
            )
        }

        // 2. Local SQLite/index fallback when `frames` has no live cards yet (e.g., cold start).
        if matched.isEmpty && !resolvedMachineID.isEmpty {
            if let page = try? await searchThreads(
                query: ThreadSearchQuery(
                    query: "",
                    machineID: resolvedMachineID,
                    includeArchived: false,
                    limit: 200,
                    rootOnly: false
                )
            ) {
                matched = page.items.filter {
                    ThreadLaunchPageClientResolver.matchesParent(
                        $0,
                        parentScopedID: parentScopedID,
                        parentRawID: rawParentID,
                        parentMachineID: resolvedMachineID
                    )
                }
            }
        }

        if dispatchTarget == nil && matched.isEmpty {
            throw GoatCoreError.rpcFailure(message: "Machine is offline.")
        }

        // Return `nextTarget: nil` so callers preserve existing host `launchPages[parentID]` cursors
        // (never overwriting `unsent`/`hostTotal`/`beforeCursor` with fake zeroes) and never fabricate
        // a `launchPage` entry that would hide active `hostCounts` groups (C-Gate R1 P0-2).
        return ThreadLaunchPageFetchResult(children: matched, nextTarget: nil)
    }

    /// Event-driven settle wait on `.goatLiveWorkspaceDidChange` (zero full-fleet polling loops):
    /// waits until streamed `card_changed` frames arrive and settle for `settleDebounceSeconds`
    /// so all cards in a 25-card page land in `frames` before unsubscribing (C-Gate R1 P1-1, R2 P1-R2-1).
    private func waitForStreamedChildrenSettle(
        maxWaitSeconds: Double,
        settleDebounceSeconds: Double
    ) async {
        final class SettleSignal: @unchecked Sendable {
            private let lock = NSLock()
            private var eventVersion: UInt64 = 0
            private var lastNotificationAt: Date?
            private var waiters: [UUID: CheckedContinuation<Void, Never>] = [:]
            private var firedWaiterIDs = Set<UUID>()

            func recordEvent() {
                let toResume: [CheckedContinuation<Void, Never>] = lock.withLock {
                    eventVersion &+= 1
                    lastNotificationAt = Date()
                    let current = Array(waiters.values)
                    waiters.removeAll()
                    return current
                }
                for cont in toResume { cont.resume() }
            }

            func snapshot() -> (version: UInt64, lastEvent: Date?) {
                lock.withLock { (eventVersion, lastNotificationAt) }
            }

            func wake(id: UUID) {
                let cont: CheckedContinuation<Void, Never>? = lock.withLock {
                    if let pending = waiters.removeValue(forKey: id) {
                        return pending
                    }
                    firedWaiterIDs.insert(id)
                    return nil
                }
                cont?.resume()
            }

            func cleanup(id: UUID) {
                lock.withLock {
                    _ = firedWaiterIDs.remove(id)
                    _ = waiters.removeValue(forKey: id)
                }
            }

            func waitForEvent(expectedVersion: UInt64, timeoutNanoseconds: UInt64) async {
                let waiterID = UUID()
                let timerTask = Task {
                    try? await Task.sleep(nanoseconds: timeoutNanoseconds)
                    self.wake(id: waiterID)
                }
                await withTaskCancellationHandler {
                    await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                        let shouldResumeImmediately: Bool = lock.withLock {
                            if eventVersion != expectedVersion
                                || Task.isCancelled
                                || firedWaiterIDs.remove(waiterID) != nil {
                                return true
                            }
                            waiters[waiterID] = continuation
                            return false
                        }
                        if shouldResumeImmediately {
                            continuation.resume()
                        }
                    }
                } onCancel: {
                    self.wake(id: waiterID)
                }
                timerTask.cancel()
                cleanup(id: waiterID)
            }

            func wakeAll() {
                let toResume: [CheckedContinuation<Void, Never>] = lock.withLock {
                    let current = Array(waiters.values)
                    waiters.removeAll()
                    return current
                }
                for cont in toResume { cont.resume() }
            }
        }

        let signal = SettleSignal()
        let observer = NotificationCenter.default.addObserver(
            forName: .goatLiveWorkspaceDidChange,
            object: nil,
            queue: nil
        ) { _ in
            signal.recordEvent()
        }
        defer {
            NotificationCenter.default.removeObserver(observer)
            signal.wakeAll()
        }

        let hardDeadline = Date().addingTimeInterval(maxWaitSeconds)
        while !Task.isCancelled {
            let now = Date()
            let remainingToHard = hardDeadline.timeIntervalSince(now)
            guard remainingToHard > 0 else { break }

            let state = signal.snapshot()
            if let lastEvent = state.lastEvent {
                let sinceEvent = now.timeIntervalSince(lastEvent)
                if sinceEvent >= settleDebounceSeconds {
                    break
                }
                let waitSec = min(remainingToHard, settleDebounceSeconds - sinceEvent)
                await signal.waitForEvent(
                    expectedVersion: state.version,
                    timeoutNanoseconds: UInt64(max(0.01, waitSec) * 1_000_000_000)
                )
            } else {
                await signal.waitForEvent(
                    expectedVersion: state.version,
                    timeoutNanoseconds: UInt64(max(0.01, remainingToHard) * 1_000_000_000)
                )
            }
        }
    }
}

// MARK: - ThreadsViewModel Lazy Launch-Page Fetch Orchestration

extension ThreadsViewModel {
    /// Toggles a launch group AND triggers a lazy host/peer child fetch when expanding a group
    /// that still has unloaded children (`loadedCount == 0 && summaryCount > 0`, or host `unsent > 0`).
    public func toggleLaunchGroup(
        parentID: String,
        machineID: String,
        isExpanded: Bool,
        onRoute: Bool,
        selectedThreadID: String? = nil,
        loadedCount: Int,
        summaryCount: Int,
        client: any GoatCoreClientProtocol
    ) {
        let willExpand = !isExpanded
        toggleLaunchGroup(
            parentID: parentID,
            isExpanded: isExpanded,
            onRoute: onRoute,
            selectedThreadID: selectedThreadID
        )
        if !willExpand {
            cancelLaunchPageFetch(parentID: parentID)
            initialEmptyHydrationRevisionByParentID.removeValue(forKey: parentID)
            return
        }
        loadLaunchPageIfNeeded(
            parentID: parentID,
            machineID: machineID,
            loadedCount: loadedCount,
            summaryCount: summaryCount,
            client: client
        )
    }

    /// Grows the visible launch-group page window by 25 AND fetches the next host page if unloaded
    /// children remain (`unsent > 0` or `loadedCount < newLimit`).
    public func showMoreLaunchChildren(
        parentID: String,
        machineID: String,
        loadedCount: Int,
        client: any GoatCoreClientProtocol
    ) {
        showMoreLaunchChildren(parentID: parentID)
        let newLimit = launchGroupLimits[parentID] ?? LaunchFoldConstants.page
        let target = launchPages[parentID]
        let hasUnsent = (target?.unsent ?? 0) > 0
        if hasUnsent || loadedCount < newLimit {
            loadLaunchPage(parentID: parentID, machineID: machineID, client: client)
        }
    }

    /// Starts a lazy fetch for `parentID` when expanding reveals fewer than one page locally and
    /// either the host reported `unsent > 0` or `loadedCount == 0 && summaryCount > 0`.
    public func loadLaunchPageIfNeeded(
        parentID: String,
        machineID: String,
        loadedCount: Int,
        summaryCount: Int,
        client: any GoatCoreClientProtocol
    ) {
        guard !loadingLaunchGroupParentIDs.contains(parentID) else { return }
        let target = launchPages[parentID]
        let sqliteTotal = effectiveLauncherRollups[parentID]?.totalCards
        let needsHostPage = target != nil
            && (target?.unsent ?? 0) > 0
            && ThreadLaunchPageResolver.opensWithLaunchRead(loaded: loadedCount, sqliteTotal: sqliteTotal)
        let needsEmptyHydration = loadedCount == 0 && summaryCount > 0
        guard needsHostPage || needsEmptyHydration else { return }
        loadLaunchPage(parentID: parentID, machineID: machineID, client: client)
    }

    /// Fetches children for `parentID` (at any depth: 0, 1, 2, 3+) and stores them in
    /// `fetchedLaunchChildrenByParentID` + updates `launchPages[parentID]` so `childrenByParentID` populates.
    public func loadLaunchPage(
        parentID: String,
        machineID: String,
        client: any GoatCoreClientProtocol
    ) {
        let resolvedMachine = machineID.isEmpty
            ? (launchPages[parentID]?.machineID ?? HostScopedThreadID.environmentID(from: parentID) ?? "")
            : machineID
        let cursor = launchPages[parentID]?.beforeCursor
        let generation = (launchPageFetchGenerationByParentID[parentID] ?? 0) &+ 1
        launchPageFetchGenerationByParentID[parentID] = generation
        launchPageFetchTasks[parentID]?.cancel()
        failedLaunchGroupParentIDs.remove(parentID)
        loadingLaunchGroupParentIDs.insert(parentID)
        if let existingTarget = launchPages[parentID] {
            launchPages[parentID] = existingTarget.withStatus(loading: true, failed: false)
        }

        launchPageFetchTasks[parentID] = Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                let result: ThreadLaunchPageFetchResult
                if let pageClient = try await ThreadLaunchPageClientResolver.resolve(client) {
                    result = try await pageClient.fetchLaunchChildren(
                        parentThreadID: parentID,
                        machineID: resolvedMachine,
                        cursor: cursor
                    )
                } else {
                    let rawParentID = HostScopedThreadID.rawThreadID(from: parentID)
                    let page = try await client.searchThreads(
                        query: ThreadSearchQuery(
                            query: "",
                            machineID: resolvedMachine.isEmpty ? nil : resolvedMachine,
                            includeArchived: false,
                            limit: 200,
                            rootOnly: false
                        )
                    )
                    let matched = page.items.filter {
                        ThreadLaunchPageClientResolver.matchesParent(
                            $0,
                            parentScopedID: parentID,
                            parentRawID: rawParentID,
                            parentMachineID: resolvedMachine,
                            lifecycle: self.lifecycle
                        )
                    }
                    result = ThreadLaunchPageFetchResult(children: matched, nextTarget: nil)
                }
                guard !Task.isCancelled, self.launchPageFetchGenerationByParentID[parentID] == generation else { return }
                self.launchPageFetchTasks.removeValue(forKey: parentID)
                self.loadingLaunchGroupParentIDs.remove(parentID)
                self.failedLaunchGroupParentIDs.remove(parentID)
                let addedCount = self.mergeFetchedLaunchChildren(result.children, forParentID: parentID)
                if let nextTarget = result.nextTarget {
                    self.launchPages[parentID] = nextTarget
                } else if let existing = self.launchPages[parentID] {
                    // Preserve existing hostTotal & beforeCursor when client returned nil nextTarget,
                    // decrementing `unsent` strictly by newly fetched children (C-Gate R1 P0-2).
                    let remaining = max(0, existing.unsent - addedCount)
                    self.launchPages[parentID] = ThreadLaunchPageTarget(
                        pagerGeneration: existing.pagerGeneration,
                        parentID: existing.parentID,
                        machineID: existing.machineID,
                        beforeCursor: remaining > 0 ? existing.beforeCursor : nil,
                        unsent: remaining,
                        hostTotal: existing.hostTotal,
                        crossMachineLaunchChildren: existing.crossMachineLaunchChildren,
                        loading: false,
                        failed: false
                    )
                }
            } catch {
                guard !Task.isCancelled, self.launchPageFetchGenerationByParentID[parentID] == generation else { return }
                self.launchPageFetchTasks.removeValue(forKey: parentID)
                self.loadingLaunchGroupParentIDs.remove(parentID)
                self.failedLaunchGroupParentIDs.insert(parentID)
                if let existing = self.launchPages[parentID] {
                    self.launchPages[parentID] = existing.withStatus(loading: false, failed: true)
                }
            }
        }
    }

    public func cancelLaunchPageFetch(parentID: String) {
        launchPageFetchGenerationByParentID[parentID] = (launchPageFetchGenerationByParentID[parentID] ?? 0) &+ 1
        launchPageFetchTasks.removeValue(forKey: parentID)?.cancel()
        loadingLaunchGroupParentIDs.remove(parentID)
        failedLaunchGroupParentIDs.remove(parentID)
    }

    /// Prunes cached fetched children and cancels in-flight fetches for removed machines (C-Gate R1 P1-2).
    func pruneLaunchPageState(validMachineIDs: Set<String>) {
        var didChangeChildren = false
        for (parentID, children) in fetchedLaunchChildrenByParentID {
            let parentEnv = HostScopedThreadID.environmentID(from: parentID)
            if let parentEnv, !validMachineIDs.contains(parentEnv) {
                fetchedLaunchChildrenByParentID.removeValue(forKey: parentID)
                didChangeChildren = true
                continue
            }
            let filtered = children.filter { validMachineIDs.contains($0.machineID) }
            if filtered.count != children.count {
                if filtered.isEmpty {
                    fetchedLaunchChildrenByParentID.removeValue(forKey: parentID)
                } else {
                    fetchedLaunchChildrenByParentID[parentID] = filtered
                }
                didChangeChildren = true
            }
        }
        if didChangeChildren {
            fetchedLaunchChildrenRevision &+= 1
        }
        for parentID in Array(launchPageFetchTasks.keys) {
            if let env = HostScopedThreadID.environmentID(from: parentID), !validMachineIDs.contains(env) {
                cancelLaunchPageFetch(parentID: parentID)
            }
        }
        loadingLaunchGroupParentIDs = loadingLaunchGroupParentIDs.filter {
            HostScopedThreadID.environmentID(from: $0).map { validMachineIDs.contains($0) } ?? true
        }
        failedLaunchGroupParentIDs = failedLaunchGroupParentIDs.filter {
            HostScopedThreadID.environmentID(from: $0).map { validMachineIDs.contains($0) } ?? true
        }
        initialEmptyHydrationRevisionByParentID = initialEmptyHydrationRevisionByParentID.filter { key, _ in
            HostScopedThreadID.environmentID(from: key).map { validMachineIDs.contains($0) } ?? true
        }
    }

    /// Awaits an in-flight launch-page fetch for `parentID` (deterministic test hook).
    func waitForLaunchPageFetch(parentID: String) async {
        if let task = launchPageFetchTasks[parentID] {
            await task.value
        }
    }

    @discardableResult
    func mergeFetchedLaunchChildren(_ incoming: [ThreadSummary], forParentID parentID: String) -> Int {
        guard !incoming.isEmpty else { return 0 }
        var merged = fetchedLaunchChildrenByParentID[parentID] ?? []
        var indexByID: [String: Int] = [:]
        indexByID.reserveCapacity(merged.count)
        for (idx, row) in merged.enumerated() {
            indexByID[row.id] = idx
        }
        var changed = false
        var added = 0
        for child in incoming {
            if let idx = indexByID[child.id] {
                if merged[idx] != child {
                    merged[idx] = child
                    changed = true
                }
            } else {
                indexByID[child.id] = merged.count
                merged.append(child)
                changed = true
                added += 1
            }
        }
        if changed {
            fetchedLaunchChildrenByParentID[parentID] = merged
            fetchedLaunchChildrenRevision &+= 1
        }
        return added
    }

    /// Dispatches single-shot initial reads for visible saved/route-expanded launch groups that still
    /// hold zero loaded rows (`unsent > 0` or host `summary.count > 0`), re-arming cleanly on reconnect/reload.
    func triggerPendingLaunchGroupInitialReads(
        visible: Bool,
        layout: ThreadListLayout,
        client: any GoatCoreClientProtocol
    ) {
        guard visible else { return }
        let targets = nextLaunchGroupInitialReads(visible: true, layout: layout)
        var dispatched = Set<String>()
        for target in targets {
            let machine = target.machineID ?? HostScopedThreadID.environmentID(from: target.parentID) ?? ""
            dispatched.insert(target.parentID)
            loadLaunchPage(parentID: target.parentID, machineID: machine, client: client)
        }
        // Key strictly on `reloadToken` (explicit pull-to-refresh / retry; cleared on collapse &
        // machine removal), NEVER `hostRevision`, so unrelated fleet updates never trigger refetch storms (P1-R2-2).
        let hydrationEpoch = reloadToken
        for item in layout.items {
            guard case .launchGroup(let group) = item,
                  group.expanded,
                  group.loadedCount == 0,
                  group.summary.count > 0,
                  !group.isLoading,
                  !group.isFailed,
                  !dispatched.contains(group.parentID),
                  initialEmptyHydrationRevisionByParentID[group.parentID] != hydrationEpoch else {
                continue
            }
            initialEmptyHydrationRevisionByParentID[group.parentID] = hydrationEpoch
            loadLaunchPage(parentID: group.parentID, machineID: group.machineID, client: client)
        }
    }

    /// Key summarizing visible expanded launch groups that still hold zero loaded rows, so
    /// `ThreadsLiveObservers` triggers single-shot initial reads after cold-start, hydration, or reload.
    func launchGroupInitialReadKey(active: Bool, layout: ThreadListLayout) -> String {
        guard active else { return "inactive" }
        let hydrationEpoch = reloadToken
        var parts: [String] = []
        for item in layout.items {
            guard case .launchGroup(let group) = item,
                  group.expanded,
                  group.loadedCount == 0,
                  (group.unsentCount > 0 || group.summary.count > 0),
                  !group.isLoading,
                  !group.isFailed else {
                continue
            }
            let gen = launchPages[group.parentID]?.pagerGeneration ?? 0
            parts.append("\(group.parentID):\(group.unsentCount):\(group.summary.count):\(gen):\(hydrationEpoch)")
        }
        return parts.joined(separator: "|")
    }

    nonisolated static func flattenFetchedLaunchChildren(
        _ map: [String: [ThreadSummary]]
    ) -> [ThreadSummary] {
        guard !map.isEmpty else { return [] }
        var out: [ThreadSummary] = []
        for key in map.keys.sorted() {
            if let list = map[key] {
                out.append(contentsOf: list)
            }
        }
        return out
    }
}

// MARK: - Subtle Indented Loading / Syncing / Retry Row Under Expanded Launch Groups

/// Recessed-precision indented status row shown beneath an expanded `v N threads` pill while
/// nested child threads are fetching/syncing or when a retry is available (never an empty void).
struct ThreadLaunchGroupStatusRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let depth: Int
    let state: ThreadListLaunchStatusState
    let onRetry: () -> Void

    private var clampedDepth: Int {
        min(max(depth, 0), LaunchFoldConstants.maxIndent)
    }

    var body: some View {
        let isKo = GoatL10n.isKoreanLocale(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        Group {
            switch state {
            case .loading, .syncing:
                HStack(spacing: 0) {
                    LaunchIndentGuideView(depth: clampedDepth + 1)
                    HStack(spacing: 6) {
                        ProgressView()
                            .controlSize(.mini)
                            .tint(palette.foregroundMuted.color)
                        Text(state == .loading
                             ? (isKo ? "스레드 불러오는 중…" : "Loading threads…")
                             : (isKo ? "스레드 동기화 중…" : "Syncing threads…"))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                    .padding(.leading, 4)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 20)
                .frame(maxWidth: .infinity, minHeight: 36, alignment: .leading)
            case .failed:
                Button(action: onRetry) {
                    HStack(spacing: 0) {
                        LaunchIndentGuideView(depth: clampedDepth + 1)
                        HStack(spacing: 6) {
                            Image(systemName: "arrow.clockwise")
                                .font(.caption2.weight(.semibold))
                            Text(isKo ? "스레드를 불러오지 못했습니다 · 다시 시도" : "Couldn't load threads · Retry")
                                .font(.caption.weight(.medium))
                                .lineLimit(1)
                        }
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.leading, 4)
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 20)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
    }
}
