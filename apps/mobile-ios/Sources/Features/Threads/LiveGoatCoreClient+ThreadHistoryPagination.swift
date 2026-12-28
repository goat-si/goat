import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

extension LiveGoatCoreClient: ThreadHistoryPaginationClient {
    public var supportsThreadHistoryPagination: Bool { true }

    struct ReadPageTarget {
        let transportEnvironmentID: String
        let logicalEnvironmentID: String
        let wireThreadID: String
        let cacheScopedID: String
        let remoteMachineNodeID: String?
        let remoteMachineName: String?
        let remoteMachineWire: [String: Any]?
    }

    var backfillCoordinator: WireThreadBackfillCoordinator { WireThreadBackfillCoordinator.forClient(self) }

    func resolvedAvailableModels(transportEnvID: String, remoteMachineNodeID: String?) -> [ComposerModelOption] {
        let catalogByEnv = frames.catalog.liveModelsByEnvironment()
        if let remoteNode = remoteMachineNodeID?.trimmingCharacters(in: .whitespacesAndNewlines), !remoteNode.isEmpty {
            let canonicalRemote = frames.catalog.transportEnvironmentID(forLocalNodeID: remoteNode) ?? remoteNode
            if let models = catalogByEnv[remoteNode]?.models, !models.isEmpty { return models }
            if canonicalRemote != remoteNode, let models = catalogByEnv[canonicalRemote]?.models, !models.isEmpty { return models }
            if canonicalRemote != transportEnvID { return [] }
        }
        return catalogByEnv[transportEnvID]?.models ?? []
    }

    /// Resolves `read_page` routing for local and fleet-relayed `goat2-remote:<node>:<id>` threads,
    /// canonicalizing `cacheScopedID` as `<logicalOwner>::<wireThreadID>`.
    func resolveReadPageTarget(threadID: String, machineID: String?) throws -> ReadPageTarget {
        let envID = try resolveEnvironmentID(explicit: HostScopedThreadID.environmentID(from: threadID) ?? machineID)
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        let scoped = HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID)
        let connectedSet = lock.withLock { Set(socketIDByEnv.keys.filter { !revokedEnvIDs.contains($0) }) }

        func makeRemoteTarget(transportEnv: String, logicalEnv: String, remoteNode: String, rawID: String, nameCandidate: String?) -> ReadPageTarget {
            let name = Self.sanitizedReadPageMachineName(nameCandidate ?? remoteNode, fallback: remoteNode)
            let canonicalOwner = frames.catalog.transportEnvironmentID(forLocalNodeID: remoteNode) ?? remoteNode
            return ReadPageTarget(
                transportEnvironmentID: transportEnv, logicalEnvironmentID: logicalEnv,
                wireThreadID: rawID, cacheScopedID: HostScopedThreadID.format(environmentID: canonicalOwner, threadID: rawID),
                remoteMachineNodeID: remoteNode, remoteMachineName: name,
                remoteMachineWire: ["nodeId": remoteNode, "name": name]
            )
        }

        if let remote = Self.parseRemoteThreadPrefix(rawThreadID) {
            let rec = frames.threadList.lifecycleRecord(forScopedID: HostScopedThreadID.format(environmentID: remote.nodeID, threadID: remote.rawThreadID))
            let peer = frames.catalog.fleetPeer(nodeID: remote.nodeID, connectedTransports: connectedSet)
            let canonicalLogical = frames.catalog.transportEnvironmentID(forLocalNodeID: remote.nodeID) ?? remote.nodeID
            let knownName = rec?.remoteMachineName ?? peer?.label ?? lock.withLock {
                pairedMachines[canonicalLogical]?.displayName ?? pairedMachines.values.first(where: { $0.nodeID == remote.nodeID })?.displayName
            }
            return makeRemoteTarget(transportEnv: rec?.transportEnvironmentID ?? peer?.transportEnvironmentID ?? envID, logicalEnv: canonicalLogical, remoteNode: remote.nodeID, rawID: remote.rawThreadID, nameCandidate: knownName)
        }

        if let rec = frames.threadList.lifecycleRecord(forScopedID: scoped) ?? frames.threadList.lifecycleRecord(forScopedID: threadID),
           let remoteNode = rec.remoteMachineNodeID {
            let name = rec.remoteMachineName ?? frames.catalog.fleetPeer(nodeID: remoteNode, connectedTransports: connectedSet)?.label
            return makeRemoteTarget(transportEnv: rec.transportEnvironmentID, logicalEnv: remoteNode, remoteNode: remoteNode, rawID: rec.rawThreadID, nameCandidate: name)
        }

        let (isPaired, isConnected) = lock.withLock { (pairedMachines[envID] != nil, socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID)) }
        if let peer = frames.catalog.fleetPeer(nodeID: envID, connectedTransports: connectedSet),
           !isPaired || (!isConnected && peer.transportEnvironmentID != envID && connectedSet.contains(peer.transportEnvironmentID) && peer.isEnabled && peer.isOnline) {
            return makeRemoteTarget(transportEnv: peer.transportEnvironmentID, logicalEnv: peer.nodeID, remoteNode: peer.nodeID, rawID: rawThreadID, nameCandidate: peer.label)
        }
        // A new thread whose card is still on the way goes the way of the other threads of its machine.
        if !isPaired, let sibling = frames.threadList.allLifecycleRecords().values
            .filter({ $0.remoteMachineNodeID == envID && connectedSet.contains($0.transportEnvironmentID) })
            .min(by: { $0.transportEnvironmentID < $1.transportEnvironmentID }) {
            return makeRemoteTarget(transportEnv: sibling.transportEnvironmentID, logicalEnv: envID, remoteNode: envID, rawID: rawThreadID, nameCandidate: sibling.remoteMachineName)
        }

        return ReadPageTarget(
            transportEnvironmentID: envID, logicalEnvironmentID: envID, wireThreadID: rawThreadID,
            cacheScopedID: HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID),
            remoteMachineNodeID: nil, remoteMachineName: nil, remoteMachineWire: nil
        )
    }

    func buildReadPageParamsJSON(
        target: ReadPageTarget, before: UInt64, limit: Int,
        includeInherited: Bool = false, inheritedCursor: [String: Any]? = nil
    ) -> String {
        var params: [String: Any] = ["threadId": target.wireThreadID, "before": before, "limit": limit]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        if includeInherited || inheritedCursor != nil { params["includeInherited"] = true }
        if let inheritedCursor { params["inheritedCursor"] = inheritedCursor }
        return LiveGoatCoreClientProjections.encodeJSON(params)
    }

    /// Parses canonical `goat2-remote:<nodeId>:<rawThreadId>` via Rust `wire_parse_remote_thread_id`.
    static func parseRemoteThreadPrefix(_ value: String) -> (nodeID: String, rawThreadID: String)? {
        #if canImport(GoatClientCore)
        return GoatClientCore.wireParseRemoteThreadId(threadId: value).map { ($0.machineNodeId, $0.rawThreadId) }
        #else
        guard value.hasPrefix("goat2-remote:") else { return nil }
        let rest = value.dropFirst("goat2-remote:".count)
        guard let colon = rest.firstIndex(of: ":") else { return nil }
        let rawNode = String(rest[..<colon])
        let nodeID = (rawNode.removingPercentEncoding ?? rawNode).trimmingCharacters(in: .whitespacesAndNewlines)
        let inner = String(rest[rest.index(after: colon)...]).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !nodeID.isEmpty, !inner.isEmpty else { return nil }
        return (nodeID, inner)
        #endif
    }

    private static func sanitizedReadPageMachineName(_ candidate: String, fallback: String) -> String {
        let trimmed = candidate.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? fallback : trimmed
    }

    // MARK: - R-17B Latest-First `replayGap` & Bounded `history_backfill` Coordination

    @discardableResult
    func recordThreadCaughtUpForBackfill(environmentID: String, caughtUpJSON: String) throws -> WireThreadBackfillState {
        try backfillCoordinator.applyThreadCaughtUpJSON(environmentID: environmentID, caughtUpJSON: caughtUpJSON)
    }

    func replayGapState(environmentID: String, threadID: String) throws -> WireThreadBackfillState? {
        try backfillCoordinator.replayGapState(environmentID: environmentID, threadID: threadID)
    }

    @discardableResult
    func noteThreadWindowEvicted(environmentID: String, threadID: String, oldestRetainedSeq: UInt64) throws -> WireThreadBackfillState? {
        try backfillCoordinator.noteThreadWindowEvicted(environmentID: environmentID, threadID: threadID, oldestRetainedSeq: oldestRetainedSeq)
    }

    @discardableResult
    func clearReplayGap(environmentID: String, threadID: String) throws -> Bool {
        try backfillCoordinator.clearReplayGap(environmentID: environmentID, threadID: threadID)
    }

    /// Executes one bounded `history_backfill` slice for an active `replayGap` using Rust `R-17B`
    /// `ThreadSessionHandle` (`begin_history_backfill` -> RPC -> `apply_history_backfill_json` / `fail_history_backfill`).
    func loadBackfillHistory(
        threadID: String,
        machineID: String?,
        limit: UInt32 = 100,
        maxBytes: UInt32? = nil
    ) async throws -> WireHistoryBackfillApplyResult {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        guard lock.withLock({ socketIDByEnv[target.transportEnvironmentID] != nil }) else {
            throw GoatCoreError.environmentOffline(environmentID: target.transportEnvironmentID)
        }
        let reqID = "backfill-\(UUID().uuidString)"
        let machineRef = target.remoteMachineNodeID.map { ($0, target.remoteMachineName ?? $0) }
        let cmd = try backfillCoordinator.beginHistoryBackfill(
            environmentID: target.logicalEnvironmentID,
            threadID: target.wireThreadID,
            reqID: reqID,
            machine: machineRef,
            limit: limit,
            maxBytes: maxBytes
        )
        var rpcParams: [String: Any] = [
            "threadId": cmd.threadID,
            "fromSeq": cmd.fromSeq,
            "beforeSeq": cmd.beforeSeq,
            "limit": cmd.limit,
        ]
        if let nodeID = cmd.machineNodeID { rpcParams["machine"] = ["nodeId": nodeID, "name": cmd.machineName ?? nodeID] }
        if let maxBytes = cmd.maxBytes { rpcParams["maxBytes"] = maxBytes }
        do {
            guard let responseJSON = try await performCanonicalRPC(
                environmentID: target.transportEnvironmentID,
                method: "history_backfill",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(rpcParams)
            ), var responseObj = LiveGoatCoreClientProjections.parseJSONObject(responseJSON) else {
                throw GoatCoreError.rpcFailure(message: "Malformed history_backfill response.")
            }
            if let respThread = (responseObj["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !respThread.isEmpty, respThread != cmd.threadID {
                throw GoatCoreError.rpcFailure(message: "Mismatched threadId in history_backfill response.")
            }
            // `performCanonicalRPC` allocates its own transport wire `reqId` and correlates the reply,
            // so stamp `cmd.reqID` onto the validated reply before applying to the backfill state machine.
            responseObj["reqId"] = cmd.reqID
            if responseObj["threadId"] == nil { responseObj["threadId"] = cmd.threadID }
            if responseObj["type"] == nil { responseObj["type"] = "history_backfill" }
            if responseObj["hasMore"] == nil { responseObj["hasMore"] = false }
            if let nodeID = cmd.machineNodeID, responseObj["machine"] == nil {
                responseObj["machine"] = ["nodeId": nodeID, "name": cmd.machineName ?? nodeID]
            }
            let normalizedJSON = LiveGoatCoreClientProjections.encodeJSON(responseObj)
            let result = try backfillCoordinator.applyHistoryBackfillJSON(
                environmentID: target.logicalEnvironmentID,
                backfillJSON: normalizedJSON
            )
            guard result.applied else {
                _ = try? backfillCoordinator.failHistoryBackfill(
                    environmentID: target.logicalEnvironmentID,
                    threadID: target.wireThreadID,
                    reqID: cmd.reqID,
                    errorMessage: "history_backfill response did not match active request"
                )
                return result
            }
            if let lines = responseObj["lines"] as? [[String: Any]], !lines.isEmpty {
                let pageJSON = LiveGoatCoreClientProjections.encodeJSON([
                    "type": "page", "threadId": cmd.threadID, "lines": lines, "hasMore": result.hasOlder,
                ])
                _ = historyPages.prependOlderPageParsed(
                    scopedThreadID: target.cacheScopedID,
                    requestedBeforeSeq: cmd.beforeSeq,
                    olderPageJSON: pageJSON,
                    includedInherited: false
                )
            }
            return result
        } catch {
            _ = try? backfillCoordinator.failHistoryBackfill(
                environmentID: target.logicalEnvironmentID,
                threadID: target.wireThreadID,
                reqID: cmd.reqID,
                errorMessage: error.localizedDescription
            )
            throw error
        }
    }

    // MARK: - Baseline Persistence & Cache Merge

    public func threadBaselineScopeKey(environmentID: String, threadID: String) -> String {
        (bridge as? any NativeThreadBaselineCacheBridge)?.threadBaselineScopeKey(environmentID: environmentID, threadID: threadID)
            ?? "\(environmentID):\(threadID)"
    }

    public func loadPersistedThreadBaseline(environmentID: String, threadID: String) throws -> NativeThreadBaselineRecord? {
        try (bridge as? any NativeThreadBaselineCacheBridge)?.loadThreadBaseline(environmentID: environmentID, threadID: threadID)
    }

    public func savePersistedThreadBaseline(environmentID: String, threadID: String, seq: UInt64, payloadJSON: String, essential: Bool = false) throws {
        try (bridge as? any NativeThreadBaselineCacheBridge)?.saveThreadBaseline(environmentID: environmentID, threadID: threadID, seq: seq, payloadJSON: payloadJSON, essential: essential)
    }

    public func removePersistedThreadBaseline(environmentID: String, threadID: String) throws {
        try (bridge as? any NativeThreadBaselineCacheBridge)?.removeThreadBaseline(environmentID: environmentID, threadID: threadID)
    }

    private static let baselinePersistQueue = DispatchQueue(label: "si.goat.native.conversation-cache.baseline-persist", qos: .utility)

    private static func isValidBaselineScope(envID: String?, rawThreadID: String) -> Bool {
        guard let envID else { return false }
        return !envID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !envID.contains("\0") && !envID.contains(":")
            && !rawThreadID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !rawThreadID.contains("\0")
    }

    /// `requestedLimit` is the size the page was asked with. A short page is saved with the lines already held before it, so
    /// refreshing a thread never shrinks what an offline open shows.
    func mergeLatestPageParsedWithHistoryCache(
        scoped: String, pageJSON: String?, requestedLimit: Int = ThreadHistoryPageMerger.defaultPageLimit
    ) -> ThreadParsedPage {
        let envID = HostScopedThreadID.environmentID(from: scoped)
        let rawThreadID = HostScopedThreadID.rawThreadID(from: scoped)
        let validScope = Self.isValidBaselineScope(envID: envID, rawThreadID: rawThreadID)

        if let pageJSON, !pageJSON.isEmpty {
            let parsed = historyPages.mergeLatestPageParsed(scopedThreadID: scoped, pageJSON: pageJSON)
            if parsed.lines.isEmpty && parsed.inheritedSegments.isEmpty && parsed.inheritedNextCursor == nil {
                // Lines this machine cannot decode are still a conversation. The caller reads past them.
                if parsed.isUndecodable { return parsed }
                if pageJSON.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix("{") {
                    historyPages.clearThread(scoped)
                    if validScope, let envID { try? removePersistedThreadBaseline(environmentID: envID, threadID: rawThreadID) }
                }
                return parsed
            }
            // An answer that a newer one overtook would be saved as the newest page.
            if validScope, let envID, !parsed.lines.isEmpty, !parsed.isOvertaken {
                let now = Date(), seq = parsed.newestSeq ?? 0, byteCount = pageJSON.utf8.count
                threadOpens.noteSaved(scoped, at: now)
                if historyPages.shouldPersistBaseline(scopedThreadID: scoped, seq: seq, byteCount: byteCount)
                    || threadOpens.persistedPageIsOld(scoped, now: now) {
                    let holdsMore = requestedLimit < ThreadHistoryPageMerger.defaultPageLimit && parsed.lines.count > requestedLimit
                    let merged = holdsMore ? Self.savablePageJSON(parsed, threadID: rawThreadID) : nil
                    persistPage(merged ?? pageJSON, scoped: scoped, environmentID: envID, threadID: rawThreadID, seq: seq, signature: byteCount, at: now)
                }
            }
            return parsed
        }

        if let envID, lock.withLock({ revokedEnvIDs.contains(envID) }) || ((try? isNotesEnvironmentRevoked(environmentID: envID)) == true) {
            historyPages.clearEnvironment(envID)
            return .empty
        }
        if let cached = historyPages.cachedParsedPage(scopedThreadID: scoped), !cached.lines.isEmpty || !cached.inheritedSegments.isEmpty {
            return cached
        }
        if validScope, let envID {
            do {
                if let persisted = try loadPersistedThreadBaseline(environmentID: envID, threadID: rawThreadID), !persisted.payloadJSON.isEmpty {
                    threadOpens.noteSaved(scoped, at: Self.savedDate(ofPage: persisted.payloadJSON))
                    return historyPages.mergeLatestPageParsed(scopedThreadID: scoped, pageJSON: persisted.payloadJSON, isSaved: true)
                }
            } catch { GoatCoreLog.warning("ConversationCache.loadThreadBaseline failed for \(scoped): \(error)") }
        }
        return .empty
    }

    private func persistPage(
        _ pageJSON: String, scoped: String, environmentID: String, threadID: String, seq: UInt64, signature: Int, at date: Date
    ) {
        let work: @Sendable () -> Void = { [weak self] in
            guard let self else { return }
            do {
                try self.savePersistedThreadBaseline(
                    environmentID: environmentID, threadID: threadID, seq: seq, payloadJSON: Self.stamped(pageJSON, at: date), essential: false
                )
                self.historyPages.recordPersistedBaseline(scopedThreadID: scoped, seq: seq, byteCount: signature)
                self.threadOpens.notePersisted(scoped, at: date)
            } catch { GoatCoreLog.warning("ConversationCache.saveThreadBaseline skipped for \(scoped): \(error)") }
        }
        if Thread.isMainThread { Self.baselinePersistQueue.async(execute: work) } else { work() }
    }

    /// Saves the lines held for a thread after older ones were read, up to one default page.
    func persistMergedPage(_ page: ThreadParsedPage, scoped: String) {
        let rawThreadID = HostScopedThreadID.rawThreadID(from: scoped)
        guard let envID = HostScopedThreadID.environmentID(from: scoped), Self.isValidBaselineScope(envID: envID, rawThreadID: rawThreadID),
              let pageJSON = Self.savablePageJSON(page, threadID: rawThreadID) else { return }
        // The time stays the newest page's: reading older lines says nothing about how current the thread is.
        persistPage(
            pageJSON, scoped: scoped, environmentID: envID, threadID: rawThreadID, seq: page.newestSeq ?? 0,
            signature: threadOpens.replyBytes(scoped: scoped), at: threadOpens.savedAt(scoped) ?? Date()
        )
    }

    private static func savablePageJSON(_ page: ThreadParsedPage, threadID: String) -> String? {
        // Lines of another place, such as an opened turn far above, would come back as one page with a hole in it.
        let connected = page.lines.filter { line in
            guard let oldest = page.oldestSeq, let seq = LiveGoatCoreClientProjections.uint64Value(line["seq"]) else { return true }
            return seq >= oldest
        }
        let lines = Array(connected.suffix(ThreadHistoryPageMerger.defaultPageLimit))
        // Inherited messages sit above the thread's first line, so they go when that line does.
        let isWhole = lines.count == connected.count
        return ThreadHistoryPageMerger.encodeMergedPageJSON(
            lines: lines, hasMore: isWhole ? page.hasMore : true, threadID: threadID, foldedTurns: page.foldedTurns,
            inheritedSegments: isWhole ? page.inheritedSegments : [], inheritedNextCursor: isWhole ? page.inheritedNextCursor : nil,
            inheritedStatus: isWhole ? page.inheritedStatus : nil, epoch: page.epoch
        )
    }

    private static let savedAtPrefix = #"{"savedAtMs":"#

    /// The store keeps no time with a page, so the page carries it as its first field.
    static func stamped(_ pageJSON: String, at date: Date) -> String {
        guard pageJSON.first == "{", pageJSON.dropFirst().first(where: { !$0.isWhitespace }) == "\"" else { return pageJSON }
        return "\(savedAtPrefix)\(Int64(date.timeIntervalSince1970 * 1_000)),\(pageJSON.dropFirst())"
    }

    static func savedDate(ofPage pageJSON: String) -> Date? {
        guard pageJSON.hasPrefix(savedAtPrefix) else { return nil }
        return Double(pageJSON.dropFirst(savedAtPrefix.count).prefix { $0.isASCII && $0.isNumber }).map { Date(timeIntervalSince1970: $0 / 1_000) }
    }

    func mergeLatestPageWithHistoryCache(scoped: String, rawThreadID: String, pageJSON: String?) -> (mergedPageJSON: String?, hasMoreHistory: Bool, oldestSeq: UInt64?) {
        let parsed = mergeLatestPageParsedWithHistoryCache(scoped: scoped, pageJSON: pageJSON)
        guard !parsed.lines.isEmpty || !parsed.inheritedSegments.isEmpty || parsed.inheritedNextCursor != nil else {
            return (pageJSON, parsed.hasMore, parsed.oldestSeq)
        }
        let encoded = ThreadHistoryPageMerger.encodeMergedPageJSON(
            lines: parsed.lines, hasMore: parsed.hasMore, threadID: rawThreadID,
            foldedTurns: parsed.foldedTurns, inheritedSegments: parsed.inheritedSegments,
            inheritedNextCursor: parsed.inheritedNextCursor, inheritedStatus: parsed.inheritedStatus, epoch: parsed.epoch
        ) ?? pageJSON
        return (encoded, parsed.hasMore, parsed.oldestSeq)
    }

    // MARK: - Pagination & Snapshot Assembly

    public func loadOlderThreadHistory(
        threadID: String, machineID: String?, beforeSeq: UInt64,
        limit: Int = ThreadHistoryPageMerger.defaultPageLimit
    ) async throws -> ThreadHistoryPageResult {
        try await loadOlderLines(threadID: threadID, machineID: machineID, beforeSeq: beforeSeq, limit: limit, isReader: true)
    }

    /// A page can fill a gap that the thread's replay left open.
    func noteReplayGap(_ target: ReadPageTarget, before: UInt64, pageJSON: String?) {
        guard (try? backfillCoordinator.replayGapState(environmentID: target.logicalEnvironmentID, threadID: target.wireThreadID)?.replayGap) != nil,
              let root = LiveGoatCoreClientProjections.parseJSONObject(pageJSON) else { return }
        let page = (root["page"] as? [String: Any]) ?? root
        let lines = (page["lines"] as? [[String: Any]]) ?? (page["items"] as? [[String: Any]]) ?? []
        let hasMore = (page["hasMore"] as? Bool) ?? (page["has_more"] as? Bool) ?? (root["hasMore"] as? Bool) ?? (root["has_more"] as? Bool) ?? false
        _ = try? backfillCoordinator.reconcilePageReadWithReplayGap(
            environmentID: target.logicalEnvironmentID, threadID: target.wireThreadID, requestedBeforeSeq: before,
            lineSeqs: lines.compactMap { LiveGoatCoreClientProjections.uint64Value($0["seq"]) }, hasMore: hasMore, isInternal: false
        )
    }

    public func loadDeferredTurnWork(threadID: String, machineID: String?, runID: String) async throws -> ThreadHistoryPageResult? {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        guard let range = historyPages.deferredTurnRange(scopedThreadID: target.cacheScopedID, runID: runID) else { return nil }
        guard let socketID = lock.withLock({ socketIDByEnv[target.transportEnvironmentID] }) else {
            throw GoatCoreError.environmentOffline(environmentID: target.transportEnvironmentID)
        }
        let span = range.toSeq >= range.fromSeq ? Int(min(500, range.toSeq - range.fromSeq + 1)) : ThreadHistoryPageMerger.defaultPageLimit
        let maxSafe = UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger)
        let params = buildReadPageParamsJSON(target: target, before: range.toSeq < maxSafe ? range.toSeq + 1 : maxSafe, limit: max(1, span))
        let rangePageJSON = try await readPagePatiently(environmentID: target.transportEnvironmentID, socketID: socketID, paramsJSON: params)
        let merged = historyPages.mergeDeferredTurnPageParsed(scopedThreadID: target.cacheScopedID, runID: runID, rangePageJSON: rangePageJSON)
        return try await buildHistoryPageResult(target: target, threadID: threadID, machineID: machineID, page: merged.page, loadedLineCount: merged.loadedLineCount)
    }

    func buildHistoryPageResult(
        target: ReadPageTarget, threadID: String, machineID: String?,
        page: ThreadParsedPage, loadedLineCount: Int
    ) async throws -> ThreadHistoryPageResult {
        let overrideID: String? = (machineID == target.transportEnvironmentID && target.remoteMachineNodeID != nil
            && Self.parseRemoteThreadPrefix(HostScopedThreadID.rawThreadID(from: threadID)) != nil) ? target.transportEnvironmentID : nil
        let detail = try await buildThreadDetailSnapshot(
            environmentID: target.logicalEnvironmentID, transportEnvironmentID: target.transportEnvironmentID,
            remoteMachineNodeID: target.remoteMachineNodeID, remoteMachineName: target.remoteMachineName,
            summaryMachineIDOverride: overrideID, rawThreadID: target.wireThreadID, wireThreadID: target.wireThreadID,
            scoped: target.cacheScopedID, isOffline: false, parsedPage: page
        )
        return ThreadHistoryPageResult(
            detail: detail, loadedLineCount: loadedLineCount, hasMoreHistory: page.shownHasMore, oldestHistorySeq: page.shownOldestSeq
        )
    }

    func buildThreadDetailSnapshot(
        environmentID envID: String, transportEnvironmentID: String? = nil,
        remoteMachineNodeID: String? = nil, remoteMachineName: String? = nil,
        summaryMachineIDOverride: String? = nil, rawThreadID: String,
        wireThreadID: String? = nil, scoped: String, isOffline: Bool, parsedPage: ThreadParsedPage
    ) async throws -> ThreadDetailSnapshot {
        let transportEnvID = transportEnvironmentID ?? envID
        let resolvedWireID = wireThreadID ?? rawThreadID
        let activeMarkdown = bridge.activeMarkdownSnapshot(environmentID: transportEnvID, threadID: resolvedWireID)
            ?? (envID != transportEnvID ? bridge.activeMarkdownSnapshot(environmentID: envID, threadID: resolvedWireID) : nil)
            ?? remoteMachineNodeID.flatMap { $0 != envID ? bridge.activeMarkdownSnapshot(environmentID: $0, threadID: resolvedWireID) : nil }
            ?? (resolvedWireID != rawThreadID ? bridge.activeMarkdownSnapshot(environmentID: transportEnvID, threadID: rawThreadID) : nil)
        let card = frames.threadList.lifecycleRecord(forScopedID: scoped)
        let shownLines = parsedPage.shownLines(
            currentRunID: card?.activeRunID ?? LiveGoatCoreClientFeedProjection.lastRunID(in: parsedPage.lines),
            openRequests: card.map { max($0.openAsks, $0.needsInput || $0.hasOpenApprovalOrOtherRequest ? 1 : 0) } ?? 0
        )
        let inheritedLines = LiveGoatCoreClientProjections.extractInheritedHistoryLines(fromSegments: parsedPage.shownInheritedSegments)
        let projected = LiveGoatCoreClientProjections.projectThreadPage(lines: shownLines, inheritedLines: inheritedLines, activeMarkdownOverride: activeMarkdown)
        let hydratedMessages = hydrateCachedAttachmentPreviews(environmentID: transportEnvID, messages: projected.messages)
        let requestTargetEnvID = remoteMachineNodeID ?? envID
        for msg in hydratedMessages {
            for reqID in [msg.inlineApproval?.decisionID, msg.askRequest?.decisionID, msg.secretRequest?.decisionID, msg.humanHandoff?.decisionID].compactMap({ $0 }) {
                frames.recordThreadRequestTarget(requestID: reqID, environmentID: requestTargetEnvID, threadID: resolvedWireID)
            }
        }
        if projected.maxSeq > 0 { lock.withLock { maxSeqByScopedThread[scoped] = max(maxSeqByScopedThread[scoped] ?? 0, projected.maxSeq) } }

        var outboxRecords: [NativeOutboxEntryRecord] = [], seenOutboxIDs = Set<String>()
        for (outEnv, outScope) in [(transportEnvID, resolvedWireID), (envID, resolvedWireID), (transportEnvID, rawThreadID)] {
            for rec in ((try? bridge.listOutbox(environmentID: outEnv, scopeID: outScope)) ?? []) where seenOutboxIDs.insert(rec.entryID).inserted {
                outboxRecords.append(rec)
            }
        }
        let rawSummary = try await fetchThreadSummary(
            environmentID: envID, rawThreadID: resolvedWireID, fallbackPinned: nil,
            fallbackArchived: nil, remoteMachineName: remoteMachineName, parsedPageLines: parsedPage.lines
        )
        let summary = summaryMachineIDOverride.map { Self.threadSummary(rawSummary, withMachineID: $0) } ?? rawSummary
        let cardMeta = frames.threadCardMetadata(environmentID: transportEnvID, rawThreadID: resolvedWireID, remoteMachineNodeID: remoteMachineNodeID)
        let availableModels = resolvedAvailableModels(transportEnvID: transportEnvID, remoteMachineNodeID: remoteMachineNodeID)
        let liveLifecycle = frames.threadList.lifecycleRecord(forScopedID: summary.id) ?? frames.threadList.lifecycleRecord(forScopedID: scoped)
        let config = resolveComposerConfig(scoped: scoped, cardMeta: cardMeta, lines: parsedPage.lines, availableModels: availableModels, appliedSeq: liveLifecycle?.appliedSeq ?? projected.maxSeq)
        // Across a hole the lines do not say whether a turn goes on: it can have started or ended in there. The machine's card does.
        let logDecides = parsedPage.behind == nil || summary.runState != .running
        // The page can start after the line that says the turn started. It runs also while it waits for an answer.
        let runsWithoutStart = !projected.sawRunLifecycle && card?.activeRunID != nil
        let isStreaming = (projected.sawRunLifecycle && !projected.hasOpenRun && logDecides) ? false : (projected.hasOpenRun || runsWithoutStart || summary.runState == .running || hydratedMessages.contains(where: \.isStreaming))
        let rawFeed = LiveGoatCoreClientFeedProjection.projectFeedSource(
            lines: shownLines, inheritedLines: inheritedLines, foldedTurns: parsedPage.foldedTurns,
            messages: hydratedMessages, isStreamingActive: isStreaming, threadID: resolvedWireID,
            runningTools: isOffline ? [] : frames.botSettings.runtimeStore.runningToolItems(environmentID: requestTargetEnvID, rawThreadID: resolvedWireID),
            activeRun: card?.activeRunID.map { ($0, cardMeta?.activeRunStartedAt) }
        )
        let queueAndHold = LiveGoatCoreClientProjections.extractQueueAndHoldState(from: parsedPage.lines)
        for resend in queueAndHold.openResendRequests {
            frames.recordThreadRequestTarget(requestID: resend.requestID, environmentID: requestTargetEnvID, threadID: resolvedWireID)
        }
        return ThreadDetailSnapshot(
            summary: summary, messages: hydratedMessages, activeModelLabel: config.modelLabel,
            composerConfig: config, availableModels: availableModels, autocompleteItems: [],
            outboxEntries: LiveGoatCoreClientProjections.projectOutboxEntries(outboxRecords),
            isStreamingActive: isStreaming, isMachineOffline: isOffline,
            providerSlashCommands: parsedPage.providerSlashCommands,
            sideChatAllowed: !isOffline && (cardMeta?.sideChatOfThreadID ?? summary.sideChatOfThreadID) == nil,
            feed: hydrateCachedAttachmentPreviews(environmentID: transportEnvID, feed: rawFeed),
            workspaceRoot: cardMeta?.workspaceRoot ?? summary.projectWorkspaceRoot,
            hasMoreHistory: parsedPage.shownHasMore, oldestHistorySeq: parsedPage.shownOldestSeq,
            hostQueuedInputs: queueAndHold.queuedInputs,
            hostQueueRevision: liveLifecycle?.queueRevision ?? queueAndHold.queueRevision,
            heldNativeTurnID: liveLifecycle?.heldNativeTurnID ?? queueAndHold.heldNativeTurnID,
            openResendRequests: queueAndHold.openResendRequests
        )
    }

    private func resolveComposerConfig(
        scoped: String, cardMeta: LiveThreadCardMetadata?, lines: [[String: Any]],
        availableModels: [ComposerModelOption], appliedSeq: UInt64
    ) -> ComposerConfiguration {
        let storedConfig = lock.withLock { composerConfigByScopedThread[scoped] }
        let storedBaseline = frames.catalog.composerConfigBaseline(forScopedThread: scoped)
        guard let engine = cardMeta?.engine ?? LiveThreadEngineConfig.extractFromLogLines(lines) else {
            return storedConfig.map { LiveThreadEngineConfig.enrichLabel(for: $0, availableModels: availableModels) } ?? ComposerConfiguration()
        }
        if let pending = LivePendingComposerConfigStore.shared.resolvePending(client: self, scoped: scoped, engine: engine, currentAppliedSeq: appliedSeq) {
            return LiveThreadEngineConfig.enrichLabel(for: pending, availableModels: availableModels)
        }
        if let storedConfig, let storedBaseline, storedBaseline.matchesPendingWrite(current: engine, pending: storedConfig) {
            return LiveThreadEngineConfig.enrichLabel(for: storedConfig, availableModels: availableModels)
        }
        if storedConfig != nil || storedBaseline != nil {
            lock.withLock { _ = composerConfigByScopedThread.removeValue(forKey: scoped) }
            frames.catalog.setComposerConfigBaseline(nil, forScopedThread: scoped)
        }
        return engine.toComposerConfiguration(availableModels: availableModels)
    }
}

extension CutoverGatedGoatCoreClient: ThreadHistoryPaginationClient {
    public var supportsThreadHistoryPagination: Bool { true }
    public func loadOlderThreadHistory(threadID: String, machineID: String?, beforeSeq: UInt64, limit: Int) async throws -> ThreadHistoryPageResult {
        try await gated("loading earlier thread history") { underlying in
            guard let paginator = underlying as? any ThreadHistoryPaginationClient else { throw GoatCoreError.coreBindingNotAttached(operation: "loadOlderThreadHistory") }
            return try await paginator.loadOlderThreadHistory(threadID: threadID, machineID: machineID, beforeSeq: beforeSeq, limit: limit)
        }
    }
    public func loadDeferredTurnWork(threadID: String, machineID: String?, runID: String) async throws -> ThreadHistoryPageResult? {
        try await gated("loading earlier turn work") { underlying in
            try await (underlying as? any ThreadHistoryPaginationClient)?.loadDeferredTurnWork(threadID: threadID, machineID: machineID, runID: runID)
        }
    }
}

extension DeferredLiveGoatCoreClient: ThreadHistoryPaginationClient {
    var supportsThreadHistoryPagination: Bool {
        resolvedClientIfReady().map { ($0 as? any ThreadHistoryPaginationClient)?.supportsThreadHistoryPagination ?? false } ?? true
    }
    func loadOlderThreadHistory(threadID: String, machineID: String?, beforeSeq: UInt64, limit: Int) async throws -> ThreadHistoryPageResult {
        guard let paginator = resolveForPenPairing() as? any ThreadHistoryPaginationClient else { throw GoatCoreError.coreBindingNotAttached(operation: "loadOlderThreadHistory") }
        return try await paginator.loadOlderThreadHistory(threadID: threadID, machineID: machineID, beforeSeq: beforeSeq, limit: limit)
    }
    func loadDeferredTurnWork(threadID: String, machineID: String?, runID: String) async throws -> ThreadHistoryPageResult? {
        try await (resolveForPenPairing() as? any ThreadHistoryPaginationClient)?.loadDeferredTurnWork(threadID: threadID, machineID: machineID, runID: runID)
    }
}
