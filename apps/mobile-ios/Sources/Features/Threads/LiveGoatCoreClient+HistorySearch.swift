import Foundation

/// Live W4-1 `search_threads` RPC implementation for `HistorySearchSheetView` and Threads Tab FTS search.
extension LiveGoatCoreClient: ThreadHistorySearchClient {
    public var supportsHistorySearch: Bool { true }

    public func searchThreadHistory(
        environmentID: String?,
        threadID: String,
        query: String,
        scope: HistorySearchScope
    ) async throws -> HistorySearchResult {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count >= 2 else { return .empty }
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        // For in-thread search on remote fleet threads (`goat2-remote:<node>:<id>` or relayed peer),
        // route through `ClientFrame::FindInThread` (with `machine`) instead of dropping to empty.
        if scope == .thread,
           (HistorySearchWire.decodeRemoteThreadID(threadID) != nil
            || (try? resolveReadPageTarget(threadID: threadID, machineID: environmentID).remoteMachineWire) != nil) {
            let found = try await findInThread(
                environmentID: environmentID,
                threadID: threadID,
                query: trimmed,
                includeInherited: true
            )
            let remoteHost = found.machineNodeId ?? HistorySearchWire.decodeRemoteThreadID(threadID)?.nodeId
            let hostName = remoteHost.map { machineDisplayName(for: $0) }
            let hitThreadID: String = {
                if let remoteHost, !remoteHost.isEmpty {
                    let wireID = found.threadId.isEmpty ? rawThreadID : found.threadId
                    return "goat2-remote:\(remoteHost):\(wireID)"
                }
                return found.threadId.isEmpty ? rawThreadID : found.threadId
            }()
            var seenEntries = Set<String>()
            let hits: [HistorySearchHit] = found.matches.compactMap { coord in
                guard seenEntries.insert(coord.entryId).inserted else { return nil }
                return HistorySearchHit(
                    threadId: hitThreadID,
                    title: "",
                    source: .assistant,
                    snippet: trimmed,
                    messageId: coord.entryId,
                    messageCreatedAt: nil,
                    hostName: hostName
                )
            }
            return HistorySearchResult(
                hits: hits,
                localOnly: false,
                truncated: found.truncated,
                indexComplete: !found.incomplete
            )
        }

        let explicitEnv = (environmentID?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
        let scopedEnv = HostScopedThreadID.environmentID(from: threadID)
        let candidateEnv = explicitEnv ?? scopedEnv ?? lock.withLock { activeMachineID ?? machineOrder.first }
        guard let targetEnv = candidateEnv, !targetEnv.isEmpty else {
            throw GoatCoreError.environmentOffline(environmentID: "")
        }

        // Resolve relayed fleet threads: RN `historySearch.ts:46-63` rejects `.subtree` on remote
        // fleet peers (returning `.empty`) and routes `.all` to the relaying transport host.
        let scopedKey = HostScopedThreadID.format(environmentID: targetEnv, threadID: rawThreadID)
        let lifecycle = frames.threadList.lifecycleRecord(forScopedID: scopedKey)
            ?? frames.threadList.lifecycleRecord(forScopedID: threadID)
        let connected = lock.withLock { Set(socketIDByEnv.keys) }
        let isPairedTarget = lock.withLock { pairedMachines[targetEnv] != nil }
        let fleetPeer = isPairedTarget ? nil : frames.catalog.fleetPeer(nodeID: targetEnv, connectedTransports: connected)
        let isRelayedRemote = (lifecycle?.remoteMachineNodeID != nil) || (fleetPeer != nil)
        let transportEnvID = lifecycle?.transportEnvironmentID
            ?? fleetPeer?.transportEnvironmentID
            ?? targetEnv

        if isRelayedRemote && scope != .all {
            return .empty
        }
        guard let params = HistorySearchWire.requestParams(
            query: query,
            scope: scope,
            threadId: (isRelayedRemote || rawThreadID.isEmpty) ? nil : rawThreadID
        ) else {
            return .empty
        }

        let rawJSON = try await performCanonicalRPC(
            environmentID: transportEnvID,
            method: "search_threads",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        let parsed = try HistorySearchWire.parseResponseJSON(rawJSON)
        // Register federated hit routing from raw wire matches so tapping a remote search hit opens cleanly via `transportEnvID`.
        if let container = LiveDevSurfacesCodec.unwrapObject(rawJSON, keys: ["searchThreads"]),
           let matches = container["matches"] as? [[String: Any]] {
            for hit in matches {
                guard let hitThreadID = (hit["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                      !hitThreadID.isEmpty,
                      let hitHost = (hit["host"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                      !hitHost.isEmpty else { continue }
                let canonicalHost = frames.catalog.transportEnvironmentID(forLocalNodeID: hitHost) ?? hitHost
                if canonicalHost != transportEnvID && lock.withLock({ pairedMachines[canonicalHost] == nil }) {
                    let hitScoped = HostScopedThreadID.format(environmentID: canonicalHost, threadID: hitThreadID)
                    let hitHostName = (hit["hostName"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                    let provisional = LiveThreadCardLifecycleRecord(
                        transportEnvironmentID: transportEnvID,
                        rawThreadID: hitThreadID,
                        appliedSeq: 0,
                        settled: false,
                        snoozedUntil: nil,
                        snoozedAtMs: nil,
                        wokeAt: nil,
                        wokeAtMs: nil,
                        unread: false,
                        openAsks: 0,
                        isWorking: false,
                        isWaiting: false,
                        needsInput: false,
                        hasOpenApprovalOrOtherRequest: false,
                        hasChildAttention: false,
                        isQueuedOnHost: false,
                        needsYouAtMs: nil,
                        latestFailedAtMs: nil,
                        latestUserMessageAtMs: nil,
                        latestRunCompletedAtMs: nil,
                        updatedAtMs: 0,
                        branch: nil,
                        remoteMachineNodeID: canonicalHost,
                        remoteMachineName: (hitHostName?.isEmpty == false ? hitHostName! : canonicalHost),
                        autoSettleDisabled: false,
                        providerInstanceID: nil
                    )
                    frames.seedProvisionalLifecycle(provisional, forScopedID: hitScoped)
                }
            }
        }
        return parsed
    }

    /// Calls canonical `ClientFrame::FindInThread` (`find_in_thread` -> `HostFrame::ThreadFindMatches`),
    /// routing remote fleet threads (`goat2-remote:<nodeId>:<rawThreadId>`) via `machine` on the owning transport.
    public func findInThread(
        environmentID: String?,
        threadID: String,
        query: String,
        includeInherited: Bool = true
    ) async throws -> ThreadFindResult {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            return .empty(threadId: HostScopedThreadID.rawThreadID(from: threadID))
        }

        var transportEnvID: String
        let wireThreadID: String
        let remoteMachineWire: [String: Any]?
        if let target = try? resolveReadPageTarget(threadID: threadID, machineID: environmentID) {
            transportEnvID = target.transportEnvironmentID
            wireThreadID = target.wireThreadID
            remoteMachineWire = target.remoteMachineWire
        } else if let decoded = HistorySearchWire.decodeRemoteThreadID(threadID) {
            let resolvedEnv = (environmentID?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
                ?? HostScopedThreadID.environmentID(from: threadID)
                ?? lock.withLock {
                    let connected = Set(socketIDByEnv.keys)
                    if let peer = frames.catalog.fleetPeer(nodeID: decoded.nodeId, connectedTransports: connected) {
                        return peer.transportEnvironmentID
                    }
                    return activeMachineID ?? machineOrder.first
                }
            guard let envID = resolvedEnv, !envID.isEmpty else {
                throw GoatCoreError.environmentOffline(environmentID: "")
            }
            transportEnvID = envID
            wireThreadID = decoded.rawThreadId
            let displayName = machineDisplayName(for: decoded.nodeId)
            remoteMachineWire = ["nodeId": decoded.nodeId, "name": displayName.isEmpty ? decoded.nodeId : displayName]
        } else {
            let resolvedEnv = (environmentID?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
                ?? HostScopedThreadID.environmentID(from: threadID)
                ?? lock.withLock { activeMachineID ?? machineOrder.first }
            guard let envID = resolvedEnv, !envID.isEmpty else {
                throw GoatCoreError.environmentOffline(environmentID: "")
            }
            transportEnvID = envID
            wireThreadID = HostScopedThreadID.rawThreadID(from: threadID)
            remoteMachineWire = nil
        }

        // If `transportEnvID` is an unpaired fleet peer without a direct socket, route via its connected hub.
        if let remoteNode = (remoteMachineWire?["nodeId"] as? String)
            ?? HistorySearchWire.decodeRemoteThreadID(threadID)?.nodeId,
           !remoteNode.isEmpty {
            let rerouted: String? = lock.withLock {
                guard socketIDByEnv[transportEnvID] == nil else { return nil }
                let connected = Set(socketIDByEnv.keys)
                return frames.catalog.fleetPeer(nodeID: remoteNode, connectedTransports: connected)?.transportEnvironmentID
            }
            if let rerouted, !rerouted.isEmpty {
                transportEnvID = rerouted
            }
        }

        guard let params = HistorySearchWire.findInThreadRequestParams(
            query: trimmed,
            threadId: wireThreadID,
            machine: remoteMachineWire,
            includeInherited: includeInherited
        ) else {
            return .empty(threadId: wireThreadID)
        }

        let rawJSON = try await performCanonicalRPC(
            environmentID: transportEnvID,
            method: "find_in_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: nil
        )
        return try HistorySearchWire.parseFindInThreadResponseJSON(rawJSON)
    }

    enum ServerThreadSearchOutcome {
        case page(ThreadPageResult)
        case unavailableFallback
        case failed(any Error)
    }

    /// Calls canonical host `search_threads` RPC across all connected hosts (bounded parallel fan-out)
    /// for Threads tab search (2..=200 UTF-16 units), merging and deduplicating direct-vs-federated hits.
    func searchThreadsViaServerOutcome(query: ThreadSearchQuery) async -> ServerThreadSearchOutcome {
        let trimmed = query.query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.utf16.count >= 2 else { return .unavailableFallback }
        let boundedQuery = Self.clampUTF16Safely(trimmed, maxUnits: 200)

        let targets: [(transportEnvID: String, remoteHostFilter: String?)] = lock.withLock {
            let connected = Set(socketIDByEnv.keys)
            guard !connected.isEmpty else { return [] }
            if let explicit = query.machineID?.trimmingCharacters(in: .whitespacesAndNewlines), !explicit.isEmpty {
                if connected.contains(explicit) {
                    return [(explicit, nil)]
                }
                if let peer = frames.catalog.fleetPeer(nodeID: explicit, connectedTransports: connected),
                   connected.contains(peer.transportEnvironmentID) {
                    return [(peer.transportEnvironmentID, peer.nodeID)]
                }
                return []
            }
            var ordered: [String] = []
            if let active = activeMachineID, connected.contains(active) {
                ordered.append(active)
            }
            for envID in machineOrder where connected.contains(envID) && !ordered.contains(envID) {
                ordered.append(envID)
            }
            return ordered.map { ($0, nil) }
        }
        guard !targets.isEmpty else { return .unavailableFallback }

        struct HostHitBatch: Sendable {
            let index: Int
            let transportEnvID: String
            let rawJSON: String?
            let error: (any Error)?
            let notAvailable: Bool
        }

        let isMultiHost = targets.count > 1
        let maxConcurrent = 4
        var batches: [HostHitBatch] = []
        await withTaskGroup(of: HostHitBatch.self) { group in
            var nextIdx = 0
            func enqueue() {
                guard nextIdx < targets.count else { return }
                let idx = nextIdx
                let target = targets[idx]
                nextIdx += 1
                group.addTask { [weak self] in
                    guard let self else {
                        return HostHitBatch(index: idx, transportEnvID: target.transportEnvID, rawJSON: nil, error: nil, notAvailable: true)
                    }
                    var params: [String: Any] = [
                        "query": boundedQuery,
                        "limit": max(1, min(50, query.limit)),
                        "excludeSideChats": true,
                    ]
                    if query.includeArchived {
                        params["includeArchived"] = true
                    }
                    if !isMultiHost,
                       let cursor = query.cursor?.trimmingCharacters(in: .whitespacesAndNewlines),
                       let offset = UInt32(cursor) {
                        params["offset"] = offset
                    }
                    if let remoteHost = target.remoteHostFilter {
                        params["hosts"] = [remoteHost]
                    }
                    do {
                        let raw = try await self.performCanonicalRPCWithStructuredError(
                            environmentID: target.transportEnvID,
                            method: "search_threads",
                            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                            clientRequestID: UUID().uuidString,
                            timeoutMs: 8_000
                        )
                        return HostHitBatch(index: idx, transportEnvID: target.transportEnvID, rawJSON: raw, error: nil, notAvailable: false)
                    } catch is CancellationError {
                        return HostHitBatch(index: idx, transportEnvID: target.transportEnvID, rawJSON: nil, error: CancellationError(), notAvailable: false)
                    } catch let err as LiveStructuredRPCError {
                        let reason = err.reason.lowercased()
                        let msgLower = err.message.lowercased()
                        let unavailable = reason == "not_available" || reason == "unsupported" || reason == "unknown_method"
                            || msgLower.contains("not_available") || msgLower.contains("unsupported") || msgLower.contains("unknown_method")
                        return HostHitBatch(index: idx, transportEnvID: target.transportEnvID, rawJSON: nil, error: err, notAvailable: unavailable)
                    } catch {
                        let msgLower = error.localizedDescription.lowercased()
                        let unavailable = msgLower.contains("not_available") || msgLower.contains("unsupported") || msgLower.contains("unknown_method")
                        return HostHitBatch(index: idx, transportEnvID: target.transportEnvID, rawJSON: nil, error: error, notAvailable: unavailable)
                    }
                }
            }
            for _ in 0..<min(maxConcurrent, targets.count) { enqueue() }
            for await batch in group {
                batches.append(batch)
                enqueue()
            }
        }
        if Task.isCancelled {
            return .failed(CancellationError())
        }
        batches.sort { $0.index < $1.index }

        let liveByScopedID = Dictionary(
            frames.liveThreads().map { ($0.id, $0) },
            uniquingKeysWith: { first, _ in first }
        )
        let pairedEnvIDs = lock.withLock { Set(pairedMachines.keys) }

        struct CandidateHit {
            let summary: ThreadSummary
            let isDirect: Bool
            let updatedMs: Int64
            let orderIndex: Int
        }

        var succeededCount = 0
        var hardFailure: (any Error)?
        var anyNotAvailable = false
        var bestByCanonicalKey: [String: CandidateHit] = [:]
        var anyHasMore = false
        var singleHostNextCursor: String?
        var singleHostTotal: Int?
        var orderCounter = 0

        for batch in batches {
            if let error = batch.error {
                if batch.notAvailable {
                    anyNotAvailable = true
                } else if hardFailure == nil {
                    hardFailure = error
                }
                continue
            }
            guard let rawJSON = batch.rawJSON,
                  let container = LiveDevSurfacesCodec.unwrapObject(rawJSON, keys: ["searchThreads"]),
                  let matches = container["matches"] as? [[String: Any]] else {
                continue
            }
            succeededCount += 1
            if (container["hasMore"] as? Bool) == true { anyHasMore = true }
            if !isMultiHost {
                singleHostNextCursor = LiveGoatCoreClientProjections.uint64Value(container["nextOffset"]).map(String.init)
                singleHostTotal = container["total"] as? Int
            }
            for hit in matches {
                if (hit["sideChat"] as? Bool) == true { continue }
                guard let rawThreadID = (hit["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                      !rawThreadID.isEmpty else {
                    continue
                }
                let rawHost = ((hit["host"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines))
                    .flatMap { $0.isEmpty ? nil : $0 }
                let canonicalPaired = rawHost.flatMap { frames.catalog.transportEnvironmentID(forLocalNodeID: $0) }
                let hitMachineID = canonicalPaired ?? rawHost ?? batch.transportEnvID
                let isDirect = (hitMachineID == batch.transportEnvID)
                let scopedID = HostScopedThreadID.format(environmentID: hitMachineID, threadID: rawThreadID)
                let live = liveByScopedID[scopedID]
                let machineName = ((hit["hostName"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines))
                    .flatMap { $0.isEmpty ? nil : $0 } ?? live?.machineName ?? machineDisplayName(for: hitMachineID)
                let title = ((hit["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines))
                    .flatMap { $0.isEmpty ? nil : $0 } ?? live?.title ?? "Untitled thread"
                let snippet = (hit["snippet"] as? String) ?? live?.previewText ?? ""
                let archived = (hit["archived"] as? Bool) ?? live?.isArchived ?? false
                let kindStr = ((hit["kind"] as? String) ?? "").lowercased()
                let statusRaw = ((hit["status"] as? String) ?? "").lowercased()
                let listStatus: ThreadListStatus = {
                    switch statusRaw {
                    case "running", "working", "starting": return .working
                    case "waiting", "queued": return .waiting
                    case "needs_you", "approval": return .approval
                    case "input": return .input
                    case "failed", "error": return .failed
                    case "limited", "usage_limit": return .limited
                    default: return live?.status ?? .ready
                    }
                }()
                let runState = listStatus.runState
                let parsedUpdatedMs = LiveGoatCoreClientFrames.parseRFC3339Ms(hit["updatedAt"] as? String)
                let updatedAt = parsedUpdatedMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) } ?? live?.updatedAt
                let effectiveUpdatedMs = parsedUpdatedMs ?? Int64((updatedAt?.timeIntervalSince1970 ?? 0) * 1000.0)
                let projectID = (hit["projectId"] as? String) ?? live?.projectID ?? ""
                let projectName = live?.projectName ?? ""

                // Seed provisional routing for federated non-paired peer hits so tapping opens via transport host.
                if !isDirect && !pairedEnvIDs.contains(hitMachineID) {
                    let provisional = LiveThreadCardLifecycleRecord(
                        transportEnvironmentID: batch.transportEnvID,
                        rawThreadID: rawThreadID,
                        appliedSeq: 0,
                        settled: false,
                        snoozedUntil: nil,
                        snoozedAtMs: nil,
                        wokeAt: nil,
                        wokeAtMs: nil,
                        unread: false,
                        openAsks: 0,
                        isWorking: listStatus == .working,
                        isWaiting: listStatus == .waiting,
                        needsInput: listStatus == .input,
                        hasOpenApprovalOrOtherRequest: listStatus == .approval || listStatus == .request,
                        hasChildAttention: false,
                        isQueuedOnHost: statusRaw == "queued",
                        needsYouAtMs: nil,
                        latestFailedAtMs: nil,
                        latestUserMessageAtMs: nil,
                        latestRunCompletedAtMs: nil,
                        updatedAtMs: effectiveUpdatedMs,
                        branch: nil,
                        remoteMachineNodeID: hitMachineID,
                        remoteMachineName: machineName,
                        autoSettleDisabled: false,
                        providerInstanceID: nil
                    )
                    frames.seedProvisionalLifecycle(provisional, forScopedID: scopedID)
                }

                let summary = ThreadSummary(
                    id: scopedID,
                    title: title,
                    projectName: projectName,
                    machineName: machineName,
                    previewText: snippet,
                    runState: runState,
                    unreadCount: live?.unreadCount ?? 0,
                    isPinned: live?.isPinned ?? false,
                    isArchived: archived,
                    isOwnedAgent: live?.isOwnedAgent ?? (kindStr != "worker"),
                    machineID: hitMachineID,
                    status: listStatus,
                    projectID: projectID,
                    projectTitle: live?.projectTitle,
                    updatedAt: updatedAt,
                    botSession: kindStr == "bot" ? true : live?.botSession
                )
                let candidate = CandidateHit(
                    summary: summary,
                    isDirect: isDirect,
                    updatedMs: effectiveUpdatedMs,
                    orderIndex: orderCounter
                )
                orderCounter += 1
                if let existing = bestByCanonicalKey[scopedID] {
                    let preferNew = (candidate.isDirect != existing.isDirect)
                        ? candidate.isDirect
                        : (candidate.updatedMs > existing.updatedMs)
                    if preferNew {
                        bestByCanonicalKey[scopedID] = candidate
                    }
                } else {
                    bestByCanonicalKey[scopedID] = candidate
                }
            }
        }

        if succeededCount == 0 {
            if anyNotAvailable { return .unavailableFallback }
            if let hardFailure { return .failed(hardFailure) }
            return .unavailableFallback
        }

        var projected = bestByCanonicalKey.values.sorted { lhs, rhs in
            if isMultiHost {
                if lhs.updatedMs != rhs.updatedMs { return lhs.updatedMs > rhs.updatedMs }
            }
            return lhs.orderIndex < rhs.orderIndex
        }.map(\.summary)

        var filteredLocally = false
        if let explicitMachine = query.machineID?.trimmingCharacters(in: .whitespacesAndNewlines),
           !explicitMachine.isEmpty {
            let before = projected.count
            projected = projected.filter { $0.machineID == explicitMachine }
            if projected.count != before { filteredLocally = true }
        }
        if !query.includeArchived {
            let before = projected.count
            projected = projected.filter { !$0.isArchived }
            if projected.count != before { filteredLocally = true }
        }
        if query.ownedAgentsOnly {
            let before = projected.count
            projected = projected.filter(\.isOwnedAgent)
            if projected.count != before { filteredLocally = true }
        }
        if let states = query.runStates, !states.isEmpty {
            let before = projected.count
            projected = projected.filter { states.contains($0.runState) }
            if projected.count != before { filteredLocally = true }
        } else if let state = query.runState {
            let before = projected.count
            projected = projected.filter { $0.runState == state }
            if projected.count != before { filteredLocally = true }
        }

        let limit = max(1, min(50, query.limit))
        if isMultiHost && projected.count > limit {
            projected = Array(projected.prefix(limit))
            anyHasMore = true
        }
        if isMultiHost && query.limit >= 50 {
            // Multi-host merged FTS caps at 50 with no cross-host cursor, so do not advertise
            // an unpageable `hasMore = true` once the caller already requested the 50-item ceiling.
            anyHasMore = false
        }
        let serverTotal = singleHostTotal ?? projected.count
        let totalCount = (filteredLocally || isMultiHost) ? projected.count : serverTotal
        return .page(ThreadPageResult(
            items: projected,
            nextCursor: isMultiHost ? nil : singleHostNextCursor,
            hasMore: anyHasMore,
            totalCount: totalCount
        ))
    }

    func searchThreadsViaServerIfAvailable(query: ThreadSearchQuery) async -> ThreadPageResult? {
        if case .page(let result) = await searchThreadsViaServerOutcome(query: query) {
            return result
        }
        return nil
    }

    /// Clamps a string to at most `maxUnits` UTF-16 code units without splitting a surrogate pair.
    static func clampUTF16Safely(_ text: String, maxUnits: Int) -> String {
        guard text.utf16.count > maxUnits else { return text }
        var units = 0
        var endIndex = text.unicodeScalars.startIndex
        for scalar in text.unicodeScalars {
            let scalarUnits = scalar.utf16.count
            if units + scalarUnits > maxUnits { break }
            units += scalarUnits
            endIndex = text.unicodeScalars.index(after: endIndex)
        }
        return String(text.unicodeScalars[..<endIndex])
    }
}
