import Foundation

// MARK: - What a thread screen opens with

/// One answer for a thread screen: messages saved on this device, or the newest page from the machine.
public struct ThreadOpenPage: Sendable, Equatable {
    public let detail: ThreadDetailSnapshot
    /// When the machine last sent these messages; nil for a page saved before this was recorded.
    public let savedAt: Date?
    public let isFromHost: Bool
    /// Log lines behind `detail`, saved ones included.
    public let lineCount: Int

    public init(detail: ThreadDetailSnapshot, savedAt: Date?, isFromHost: Bool, lineCount: Int) {
        self.detail = detail
        self.savedAt = savedAt
        self.isFromHost = isFromHost
        self.lineCount = lineCount
    }
}

public enum ThreadSocketStatus: Sendable, Equatable {
    case up(socketID: String)
    case down
    case signInRequired
}

public enum ThreadOpenError: Error, LocalizedError, Sendable, Equatable {
    case timedOut(seconds: Int)
    case signInRequired

    /// For logs and Copy details. The screen shows `ThreadOpenCopy`.
    public var errorDescription: String? {
        switch self {
        case .timedOut(let seconds): "read_page: no answer in \(seconds) s"
        case .signInRequired: "The machine ended this device's session."
        }
    }
}

/// The messages a screen already holds when it asks for the newest ones.
public enum ThreadOpenHeld: Sendable {
    case nothing
    /// From this device. A short page shows sooner, and the lines before it are read too when it does not reach the saved ones.
    case savedPage
    /// From the machine: a full page, so that what was written meanwhile rarely separates it from the messages being read.
    case machinePage
}

/// Opens a thread from this device first and from its machine second. Reached through `ThreadOpenClientResolver`, as history
/// paging is, so `GoatCoreClientProtocol` stays as it is.
public protocol ThreadOpenClient: Sendable {
    func savedThread(threadID: String, machineID: String?) async throws -> ThreadOpenPage?
    /// The newest messages. Without a connection these are the saved ones, with `isFromHost` false.
    /// `shownFrom` is the oldest line on screen, when its reader loaded older messages or is among them. What this device no longer
    /// holds of them is read again.
    func readThread(threadID: String, machineID: String?, over held: ThreadOpenHeld, shownFrom: UInt64?) async throws -> ThreadOpenPage
    /// Keeps every subscription of this thread behind its first page until the returned closure is called.
    func holdSubscription(threadID: String, machineID: String?) -> () -> Void
    /// The `limit` lines before the ones already held; nil when there are none.
    func fillThread(threadID: String, machineID: String?, limit: Int) async throws -> ThreadOpenPage?
    /// Returns once the subscription that follows a first page has caught up.
    func waitForThreadReplay(threadID: String, machineID: String?) async
    func threadSocketStatus(threadID: String, machineID: String?) -> ThreadSocketStatus
    /// The screen waits longer than a working connection needs. Finds out whether the connection is still there.
    func probeIfSlow(threadID: String, machineID: String?)
    func logThreadOpen(threadID: String, machineID: String?, cachedPaint: Duration?, firstPage: Duration?, outcome: String)
}

public extension ThreadOpenClient {
    func probeIfSlow(threadID: String, machineID: String?) {}
}

public enum ThreadOpenClientResolver {
    /// Unwraps the gate and the deferred client; nil for clients that only load whole threads (Preview, test doubles).
    static func resolve(_ client: any GoatCoreClientProtocol) async throws -> (any ThreadOpenClient)? {
        var current = client
        while true {
            if let opener = current as? any ThreadOpenClient { return opener }
            guard let forwarding = current as? any GoatCoreClientForwarding else { return nil }
            current = try await forwarding.forwardingTarget(operation: "loading thread detail")
        }
    }
}

// MARK: - Live client

extension LiveGoatCoreClient.ReadPageTarget {
    var subscriptionKey: String { LiveGoatCoreClient.threadSubscriptionKey(rawThreadID: wireThreadID, remoteNodeID: remoteMachineNodeID) }
    /// The machine as the thread's frames name it: its node ID when a hub relays it, else the paired environment.
    var ownerNodeID: String { remoteMachineNodeID ?? logicalEnvironmentID }
}

extension LiveGoatCoreClient: ThreadOpenClient {
    /// Lines of the first page; about 17 KB on the wire for ordinary lines.
    static let firstPageLimit = 30

    public func savedThread(threadID: String, machineID: String?) async throws -> ThreadOpenPage? {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        guard !isSignInRequired(target) else {
            historyPages.clearEnvironment(target.logicalEnvironmentID)
            return nil
        }
        // Removing a machine leaves its pages in the store; they must not come back through an old link.
        guard lock.withLock({ pairedMachines[target.transportEnvironmentID] != nil }) else { return nil }
        let page = mergeLatestPageParsedWithHistoryCache(scoped: target.cacheScopedID, pageJSON: nil)
        // A row with no lines is a fragment that streaming wrote over the page (before SN-R1), not an empty thread.
        guard !page.lines.isEmpty || !page.inheritedSegments.isEmpty else { return nil }
        return try await openPage(target, threadID: threadID, machineID: machineID, page: page, isFromHost: false)
    }

    public func holdSubscription(threadID: String, machineID: String?) -> () -> Void {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return {} }
        return holdSubscription(target)
    }

    private func holdSubscription(_ target: ReadPageTarget) -> () -> Void {
        threadOpens.holdSubscription(environmentID: target.transportEnvironmentID, key: target.subscriptionKey)
        return { [weak self] in
            guard let self, self.threadOpens.releaseSubscription(
                environmentID: target.transportEnvironmentID, key: target.subscriptionKey
            ) else { return }
            self.ensureThreadSubscribed(
                environmentID: target.transportEnvironmentID, rawThreadID: target.wireThreadID, remoteMachineWire: target.remoteMachineWire
            )
        }
    }

    public func readThread(threadID: String, machineID: String?, over held: ThreadOpenHeld) async throws -> ThreadOpenPage {
        try await readThread(threadID: threadID, machineID: machineID, over: held, shownFrom: nil)
    }

    public func readThread(
        threadID: String, machineID: String?, over held: ThreadOpenHeld, shownFrom: UInt64?
    ) async throws -> ThreadOpenPage {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        guard !isSignInRequired(target) else { throw ThreadOpenError.signInRequired }
        let environmentID = target.transportEnvironmentID
        guard lock.withLock({ pairedMachines[environmentID] != nil || socketIDByEnv[environmentID] != nil }) else {
            throw GoatCoreError.environmentOffline(environmentID: environmentID)
        }
        let release = holdSubscription(target)
        defer { release() }
        let limit = held == .machinePage ? ThreadHistoryPageMerger.defaultPageLimit : Self.firstPageLimit
        let heldOldest = held == .savedPage ? historyPages.cachedParsedPage(scopedThreadID: target.cacheScopedID)?.oldestSeq : nil
        do {
            let page = try await loadThread(threadID: threadID, machineID: machineID, limit: limit)
            if let shownFrom, page.isFromHost, page.detail.hasMoreHistory, let oldest = page.detail.oldestHistorySeq, oldest > shownFrom {
                return await readDown(to: shownFrom, target, threadID: threadID, machineID: machineID) ?? page
            }
            let missing = ThreadHistoryPageMerger.defaultPageLimit - page.lineCount
            guard page.isFromHost, page.detail.hasMoreHistory, missing > 0,
                  lacksOpenRequest(target, detail: page.detail) || replaced(heldOldest, target) else { return page }
            // The older lines may take as long as the page did. After a moment the page shows, and they follow as an update.
            let filling = Task { try? await self.fillThread(threadID: threadID, machineID: machineID, limit: missing) }
            guard await ThreadRefreshRace.finishes(within: threadOpens.timing.providerWait, { _ = await filling.value }) else {
                let environmentID = target.logicalEnvironmentID, rawThreadID = target.wireThreadID
                Task { if await filling.value != nil { self.notifyThreadChanged(environmentID: environmentID, rawThreadID: rawThreadID) } }
                return page
            }
            return await filling.value ?? page
        } catch {
            if isSignInRequired(target) { throw ThreadOpenError.signInRequired }
            throw error
        }
    }

    /// The new page did not touch the lines held before, so those are gone.
    private func replaced(_ heldOldest: UInt64?, _ target: ReadPageTarget) -> Bool {
        guard let heldOldest, let oldest = historyPages.cachedParsedPage(scopedThreadID: target.cacheScopedID)?.oldestSeq else { return false }
        return heldOldest < oldest
    }

    /// The store dropped lines that are on screen, to free memory. Reads them again. On a slow link the new messages show first.
    private func readDown(to seq: UInt64, _ target: ReadPageTarget, threadID: String, machineID: String?) async -> ThreadOpenPage? {
        let scoped = target.cacheScopedID
        let reading = Task { () -> ThreadOpenPage? in
            guard let older = try? await self.loadOlderLines(threadID: threadID, machineID: machineID, beforeSeq: seq + 1, limit: 1, isReader: true),
                  let page = self.historyPages.cachedParsedPage(scopedThreadID: scoped) else { return nil }
            return ThreadOpenPage(detail: older.detail, savedAt: self.threadOpens.savedAt(scoped), isFromHost: true, lineCount: page.lines.count)
        }
        if await ThreadRefreshRace.finishes(within: threadOpens.timing.gapWait, { _ = await reading.value }) { return await reading.value }
        let environmentID = target.logicalEnvironmentID, rawThreadID = target.wireThreadID
        Task { if await reading.value != nil { self.notifyThreadChanged(environmentID: environmentID, rawThreadID: rawThreadID) } }
        return nil
    }

    /// The card says the thread waits for an answer, and the first page is too short to show what it asks.
    private func lacksOpenRequest(_ target: ReadPageTarget, detail: ThreadDetailSnapshot) -> Bool {
        guard let card = frames.threadList.lifecycleRecord(forScopedID: target.cacheScopedID),
              card.openAsks > 0 || card.needsInput || card.hasOpenApprovalOrOtherRequest else { return false }
        return !ThreadOpenFacts.hasOpenRequest(in: detail.messages)
    }

    public func fillThread(threadID: String, machineID: String?, limit: Int) async throws -> ThreadOpenPage? {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        let scoped = target.cacheScopedID
        guard limit > 0, let page = historyPages.cachedParsedPage(scopedThreadID: scoped), page.hasMore else { return nil }
        let oldest = page.oldestSeq ?? 1
        let older = try await loadOlderLines(threadID: threadID, machineID: machineID, beforeSeq: oldest, limit: limit, isReader: false)
        guard let merged = historyPages.cachedParsedPage(scopedThreadID: scoped) else { return nil }
        // Another request may have brought the same lines meanwhile.
        guard older.loadedLineCount > 0 || merged.lines.count > page.lines.count else { return nil }
        persistMergedPage(merged, scoped: scoped)
        return ThreadOpenPage(detail: older.detail, savedAt: threadOpens.savedAt(scoped), isFromHost: true, lineCount: merged.lines.count)
    }

    public func threadSocketStatus(threadID: String, machineID: String?) -> ThreadSocketStatus {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return .down }
        if isSignInRequired(target) { return .signInRequired }
        return lock.withLock { socketIDByEnv[target.transportEnvironmentID] }.map { .up(socketID: $0) } ?? .down
    }

    private func isSignInRequired(_ target: ReadPageTarget) -> Bool {
        lock.withLock { !revokedEnvIDs.isDisjoint(with: [target.transportEnvironmentID, target.logicalEnvironmentID]) }
            || (try? isNotesEnvironmentRevoked(environmentID: target.logicalEnvironmentID)) == true
    }

    // MARK: Loading

    /// Reads the newest `limit` lines, then subscribes. The replay of a subscription is far larger than the page and shares
    /// its socket, so the page goes first, but only for a moment: on a slow link the live stream starts beside it. Without a
    /// socket this returns what the device has.
    func loadThread(threadID: String, machineID: String?, limit: Int) async throws -> ThreadOpenPage {
        recoverInterruptedUploads()
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        claimSurface(target)
        guard let socketID = lock.withLock({ socketIDByEnv[target.transportEnvironmentID] }) else {
            _ = explicitDialPairedMachineIfNeeded(environmentID: target.transportEnvironmentID)
            let page = mergeLatestPageParsedWithHistoryCache(scoped: target.cacheScopedID, pageJSON: nil)
            return try await openPage(target, threadID: threadID, machineID: machineID, page: page, isFromHost: false)
        }
        followReplays()
        seedRelayedLifecycle(target)
        let providers = hydrateProviders(target)
        let pageJSON: String?
        let wait = threadOpens.timing.subscribeWait
        let slowPage = Task { [weak self] in
            try await Task.sleep(for: wait)
            try Task.checkCancellation()
            guard let self, let target = try? self.resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return }
            self.subscribe(target)
        }
        defer { slowPage.cancel() }
        do {
            pageJSON = try await readNewestPage(target, socketID: socketID, limit: limit)
        } catch {
            // Live updates can still arrive when the page did not.
            if !(error is CancellationError), !Task.isCancelled, ![.deleted, .outdated].contains(ThreadOpenFailure(error).kind) { subscribe(target) }
            throw error
        }
        subscribe(target)
        if let providers { await waitForProviders(providers, target: target) }
        var page = mergeLatestPageParsedWithHistoryCache(scoped: target.cacheScopedID, pageJSON: pageJSON, requestedLimit: limit)
        threadOpens.noteReplyBytes(pageJSON?.utf8.count ?? 0, scoped: target.cacheScopedID)
        if page.isUndecodable {
            let newest = UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger)
            let readable = try await readPastUndecodableLines(target, before: newest, limit: limit)
            page = mergeLatestPageParsedWithHistoryCache(scoped: target.cacheScopedID, pageJSON: readable, requestedLimit: limit)
        }
        if historyPages.hasGap(scopedThreadID: target.cacheScopedID) {
            // A slow link does not hold the new messages up. They show below the older ones, and the lines between follow as an update.
            let closing = threadOpens.closeGap(scoped: target.cacheScopedID, socketID: socketID) {
                guard let target = try? self.resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return false }
                return await self.closeGap(target, socketID: socketID)
            }
            if closing.isNew, await ThreadRefreshRace.finishes(within: threadOpens.timing.gapWait, { _ = await closing.task.value }) {
                page = historyPages.cachedParsedPage(scopedThreadID: target.cacheScopedID) ?? page
            } else {
                // Also when another refresh asked: its answer can be dropped, and the mark between the messages would stay.
                let environmentID = target.logicalEnvironmentID, rawThreadID = target.wireThreadID
                Task { if await closing.task.value { self.notifyThreadChanged(environmentID: environmentID, rawThreadID: rawThreadID) } }
            }
        }
        return try await openPage(target, threadID: threadID, machineID: machineID, page: page, isFromHost: true)
    }

    private func subscribe(_ target: ReadPageTarget) {
        ensureThreadSubscribed(
            environmentID: target.transportEnvironmentID, rawThreadID: target.wireThreadID, remoteMachineWire: target.remoteMachineWire,
            afterFirstPage: true
        )
    }

    /// A focused thread screen owns the active surface (RN `penActiveScope.ts`); a load, also of a covered thread, sets its own
    /// surface only while no screen claimed one. Read and published under the lock a claim takes.
    private func claimSurface(_ target: ReadPageTarget) {
        publishFocusedThreadSurface()
        surfaceLock.withLock {
            let surface = focusedThreadSurface
                ?? NativeClientSurface.thread(environmentID: target.ownerNodeID, threadID: target.wireThreadID)
            bridge.setActiveSurface(surface)
            suspensionParticipant.recordForegroundSurface(surface)
        }
    }

    private func readNewestPage(_ target: ReadPageTarget, socketID: String, limit: Int) async throws -> String? {
        let params = buildReadPageParamsJSON(
            target: target, before: UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger), limit: limit,
            // A fork opens with the conversation before it. The host adds nothing for other threads.
            includeInherited: true
        )
        return try await readPagePatiently(environmentID: target.transportEnvironmentID, socketID: socketID, paramsJSON: params)
    }

    /// Waits 30 s, or up to 60 s while the socket still delivers frames: a slow link is not a dead one.
    func readPagePatiently(environmentID: String, socketID: String, paramsJSON params: String) async throws -> String? {
        let timing = threadOpens.timing, recovery = connectionRecovery
        // The watch below ends the wait; the request's own limit only has to outlast it.
        let requestLimitMs = UInt64(timing.activePageTimeout.milliseconds) + 5_000
        return try await withThrowingTaskGroup(of: String?.self) { group in
            defer { group.cancelAll() }
            group.addTask {
                try await self.performCanonicalRPCWithStructuredError(
                    environmentID: environmentID, method: "read_page", paramsJSON: params, timeoutMs: requestLimitMs
                )
            }
            group.addTask {
                let started = ContinuousClock.now
                try await Task.sleep(for: timing.pageTimeout)
                while ContinuousClock.now - started < timing.activePageTimeout {
                    let since = DispatchTime.now().uptimeNanoseconds &- UInt64(timing.activityWindow.milliseconds) * 1_000_000
                    guard recovery.heard(environmentID: environmentID, socketID: socketID, sinceNs: since) else { break }
                    try await Task.sleep(for: timing.poll)
                }
                throw ThreadOpenError.timedOut(seconds: Int((ContinuousClock.now - started).components.seconds))
            }
            return try await group.next() ?? nil
        }
    }

    private func openPage(
        _ target: ReadPageTarget, threadID: String, machineID: String?, page: ThreadParsedPage, isFromHost: Bool
    ) async throws -> ThreadOpenPage {
        let showsTransport = machineID == target.transportEnvironmentID && target.remoteMachineNodeID != nil
            && Self.parseRemoteThreadPrefix(HostScopedThreadID.rawThreadID(from: threadID)) != nil
        let isOffline = !isFromHost && lock.withLock { socketIDByEnv[target.transportEnvironmentID] == nil }
        let detail = try await buildThreadDetailSnapshot(
            environmentID: target.logicalEnvironmentID, transportEnvironmentID: target.transportEnvironmentID,
            remoteMachineNodeID: target.remoteMachineNodeID, remoteMachineName: target.remoteMachineName,
            summaryMachineIDOverride: showsTransport ? target.transportEnvironmentID : nil,
            rawThreadID: target.wireThreadID, wireThreadID: target.wireThreadID, scoped: target.cacheScopedID,
            isOffline: isOffline, parsedPage: page
        )
        return ThreadOpenPage(
            detail: detail, savedAt: threadOpens.savedAt(target.cacheScopedID), isFromHost: isFromHost, lineCount: page.lines.count
        )
    }

    // MARK: Relayed threads

    private func seedRelayedLifecycle(_ target: ReadPageTarget) {
        guard let remoteNodeID = target.remoteMachineNodeID,
              frames.threadList.lifecycleRecord(forScopedID: target.cacheScopedID) == nil else { return }
        frames.seedProvisionalLifecycle(
            LiveThreadCardLifecycleRecord(
                transportEnvironmentID: target.transportEnvironmentID, rawThreadID: target.wireThreadID, appliedSeq: 0,
                settled: false, snoozedUntil: nil, snoozedAtMs: nil, wokeAt: nil, wokeAtMs: nil, unread: false, openAsks: 0,
                isWorking: false, isWaiting: false, needsInput: false, hasOpenApprovalOrOtherRequest: false,
                hasChildAttention: false, isQueuedOnHost: false, needsYouAtMs: nil, latestFailedAtMs: nil,
                latestUserMessageAtMs: nil, latestRunCompletedAtMs: nil,
                updatedAtMs: Int64(Date().timeIntervalSince1970 * 1000.0), branch: nil, remoteMachineNodeID: remoteNodeID,
                remoteMachineName: target.remoteMachineName ?? remoteNodeID, autoSettleDisabled: false, providerInstanceID: nil
            ),
            forScopedID: target.cacheScopedID
        )
    }

    private func hydrateProviders(_ target: ReadPageTarget) -> Task<Void, Never>? {
        guard let remoteNodeID = target.remoteMachineNodeID,
              frames.catalog.liveModelsByEnvironment()[target.logicalEnvironmentID]?.models.isEmpty ?? true else { return nil }
        let environmentID = target.transportEnvironmentID, name = target.remoteMachineName
        return Task { [weak self] in
            await self?.ensureRemoteProvidersHydrated(transportEnvironmentID: environmentID, remoteNodeID: remoteNodeID, remoteMachineName: name)
        }
    }

    private func waitForProviders(_ hydration: Task<Void, Never>, target: ReadPageTarget) async {
        guard await !ThreadRefreshRace.finishes(within: threadOpens.timing.providerWait, { await hydration.value }) else { return }
        let environmentID = target.logicalEnvironmentID, threadID = target.wireThreadID
        Task { [weak self] in
            await hydration.value
            self?.notifyThreadChanged(environmentID: environmentID, rawThreadID: threadID)
        }
    }

    // MARK: Replays

    /// Notes each `thread_caught_up` after the recovery state read it. The recovery hook is in place since the socket's dial.
    func followReplays() {
        guard let previous = frames.onHostFrameRouted, threadOpens.claimFrameFollow() else { return }
        let opens = threadOpens, streams = threadStreams
        frames.onHostFrameRouted = { [weak self] event in
            previous(event)
            if event.domain == .threadLifecycle { self?.followCursor(event) }
            if event.domain == .threadStream || event.domain == .threadLifecycle, let subID = event.subID, let threadID = event.threadID {
                streams.note(
                    subID, environmentID: event.environmentID,
                    key: Self.threadSubscriptionKey(rawThreadID: threadID, remoteNodeID: event.machineNodeID), socketID: event.socketID
                )
            }
            guard event.kind == .threadCaughtUp || event.kind == .threadReset, let threadID = event.threadID else { return }
            opens.endReplay(environmentID: event.environmentID, key: threadID)
            if let nodeID = event.machineNodeID {
                opens.endReplay(environmentID: event.environmentID, key: Self.threadSubscriptionKey(rawThreadID: threadID, remoteNodeID: nodeID))
            }
        }
    }

    public func waitForThreadReplay(threadID: String, machineID: String?) async {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return }
        let environmentID = target.transportEnvironmentID, key = target.subscriptionKey
        let opens = threadOpens, timing = opens.timing, started = ContinuousClock.now
        while opens.isReplaying(environmentID: environmentID, key: key), !Task.isCancelled {
            let waited = ContinuousClock.now - started
            guard waited < timing.replayLimit, let socketID = lock.withLock({ socketIDByEnv[environmentID] }) else { break }
            let since = DispatchTime.now().uptimeNanoseconds &- UInt64(timing.replaySilence.milliseconds) * 1_000_000
            if waited > timing.replaySilence, !connectionRecovery.heard(environmentID: environmentID, socketID: socketID, sinceNs: since) { break }
            try? await Task.sleep(for: .milliseconds(50))
        }
        opens.endReplay(environmentID: environmentID, key: key)
    }

    // MARK: Subscriptions

    /// The subscription of the thread on screen, which never makes room for another.
    func focusedThreadSubscriptionScopes(environmentID: String) -> Set<String> {
        guard let target = focusedThreadTarget(), target.transportEnvironmentID == environmentID else { return [] }
        return ["\(LiveHostRpcSessionCoordinator.threadScopePrefix)\(environmentID)::\(target.subscriptionKey)"]
    }

    /// Tells the host to stop sending threads that made room, and forgets them so that opening one subscribes again.
    func endEvictedThreadSubscriptions(_ evicted: [EvictedSubscription], socketID: String) {
        for subscription in evicted {
            let environmentID = subscription.environmentID
            let key = String(subscription.scopeID.dropFirst("\(LiveHostRpcSessionCoordinator.threadScopePrefix)\(environmentID)::".count))
            endThreadFeed(
                environmentID: environmentID, key: key, socketID: socketID, topic: subscription.topic, sentParamsJSON: subscription.sentParamsJSON
            )
            // Else a failure of the reopened thread, before it caught up again, would look like another thread's.
            connectionRecovery.forgetThread(environmentID: environmentID, key: key)
        }
    }

    // MARK: Explicit demand dialing & cold-wake inbox sync

    /// Explicitly dials a paired (including non-home) machine when opened from a push tap, thread open,
    /// or lock-screen notification action. Respects disabled overrides, revocations, and in-flight dials.
    @discardableResult
    func explicitDialPairedMachineIfNeeded(environmentID: String) -> Bool {
        _ = retryMachineHydrationIfNeeded()
        let resolvedEnv = pairedEnvironmentID(forPushMachine: environmentID)
        let candidate: PersistedPairedMachineRecord? = lock.withLock {
            let envID: String
            if pairedMachines[resolvedEnv] != nil {
                envID = resolvedEnv
            } else if let peerHub = frames.catalog.fleetPeer(nodeID: resolvedEnv)?.transportEnvironmentID,
                      pairedMachines[peerHub] != nil {
                envID = peerHub
            } else {
                return nil
            }
            guard socketIDByEnv[envID] == nil,
                  pendingSocketIDByEnv[envID] == nil,
                  !revokedEnvIDs.contains(envID) else { return nil }
            return pairedMachines[envID]
        }
        guard let candidate else { return false }
        guard !machineStore.currentOverrides().isDisabled(candidate.environmentID) else { return false }
        return (try? dialOnce(candidate)) != nil
    }

    /// Dials unless another action is dialing this machine or already did.
    func dialOnce(_ machine: PersistedPairedMachineRecord) throws {
        let state = connectionRecovery, envID = machine.environmentID
        guard state.claimExplicitDial(environmentID: envID) else { return }
        defer { state.endExplicitDial(environmentID: envID) }
        guard lock.withLock({ socketIDByEnv[envID] == nil && pendingSocketIDByEnv[envID] == nil }) else { return }
        try connectMachineSocket(machine, demand: .explicitDirect)
    }

    enum ExplicitConnection { case ready, offline, unproven }

    /// Ensures a paired machine (or hub carrying a fleet peer) is attached before a lock-screen action runs.
    func ensureConnectedForExplicitTarget(_ environmentID: String, timeout: Duration) async -> ExplicitConnection {
        _ = retryMachineHydrationIfNeeded()
        let resolvedEnv = pairedEnvironmentID(forPushMachine: environmentID)
        let transportEnv: String = lock.withLock {
            if pairedMachines[resolvedEnv] != nil { return resolvedEnv }
            if let peerHub = frames.catalog.fleetPeer(nodeID: resolvedEnv)?.transportEnvironmentID { return peerHub }
            return resolvedEnv
        }
        guard !lock.withLock({ revokedEnvIDs.contains(transportEnv) }) else { return .offline }
        let deadline = ContinuousClock.now + timeout
        guard await provesKeptSocket(environmentID: transportEnv, budget: timeout) else { return .unproven }
        if isAttached(environmentID: transportEnv) { return .ready }
        _ = explicitDialPairedMachineIfNeeded(environmentID: transportEnv)
        // Asked together: a dial that ends between two questions would look like none.
        guard connectionRecovery.isDialingExplicitly(environmentID: transportEnv)
            || lock.withLock({ socketIDByEnv[transportEnv] != nil || pendingSocketIDByEnv[transportEnv] != nil }) else { return .offline }
        while !isAttached(environmentID: transportEnv), ContinuousClock.now < deadline, !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(50))
        }
        return isAttached(environmentID: transportEnv) ? .ready : .offline
    }

    /// Requests a fresh `subscribe_inbox` snapshot when a cold-woken lock-screen approval has no cached item yet.
    func refreshFreshInboxIfNeeded(environmentID: String, requestID: String, timeout: Duration = .seconds(5)) async {
        let alreadyListed = frames.liveInboxItems(environmentID: environmentID).contains { item in
            item.id == requestID || item.id.hasSuffix(":\(requestID)")
        }
        guard !alreadyListed, let socketID = try? requireAttachedSocket(for: environmentID) else { return }
        let subID = InboxClientMemory.freshListPrefix + UUID().uuidString
        let memory = InboxClientMemory.of(frames)
        func send(_ frame: [String: Any]) throws {
            try bridge.sendRawText(socketID: socketID, text: LiveGoatCoreClientProjections.encodeJSON(frame))
        }
        guard (try? send(["type": "subscribe_inbox", "subId": subID, "acceptParts": true])) != nil else { return }
        defer { try? send(["type": "unsubscribe", "subId": subID]) }
        let deadline = ContinuousClock.now + timeout
        while !memory.takeFreshList(subID), ContinuousClock.now < deadline, !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(50))
        }
    }

    // MARK: Log

    /// Numbers and states only: no title, no message text, no names.
    public func logThreadOpen(threadID: String, machineID: String?, cachedPaint: Duration?, firstPage: Duration?, outcome: String) {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return }
        let socketID = lock.withLock { socketIDByEnv[target.transportEnvironmentID] }
        let path = socketID.map { (bridge as? any PenRoamingBridgeProtocol)?.isSocketOnRelay(socketID: $0) == true ? "relay" : "direct" } ?? "none"
        let grant = socketID.map { LiveTransportGrants.shared.grant(socketID: $0) } ?? "none"
        func ms(_ duration: Duration?) -> String { duration.map { "\($0.milliseconds)" } ?? "-" }
        GoatCoreLog.info(
            "Thread open outcome=\(outcome) compression=\(grant) replyBytes=\(threadOpens.replyBytes(scoped: target.cacheScopedID))"
                + " cachedPaintMs=\(ms(cachedPaint)) firstPageMs=\(ms(firstPage)) path=\(path) hubRelayed=\(target.remoteMachineNodeID != nil)"
        )
    }
}

extension Duration {
    var milliseconds: Int64 { components.seconds * 1_000 + components.attoseconds / 1_000_000_000_000_000 }
}
