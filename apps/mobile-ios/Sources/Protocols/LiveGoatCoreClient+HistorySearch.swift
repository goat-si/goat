import Foundation

/// Live W4-1 `search_threads` RPC implementation for `HistorySearchSheetView`.
extension LiveGoatCoreClient: ThreadHistorySearchClient {
    public var supportsHistorySearch: Bool { true }

    public func searchThreadHistory(
        environmentID: String?,
        threadID: String,
        query: String,
        scope: HistorySearchScope
    ) async throws -> HistorySearchResult {
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        guard let params = HistorySearchWire.requestParams(
            query: query,
            scope: scope,
            threadId: rawThreadID.isEmpty ? nil : rawThreadID
        ) else {
            return .empty
        }
        let resolvedEnv = (environmentID?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
            ?? HostScopedThreadID.environmentID(from: threadID)
            ?? lock.withLock { activeMachineID ?? machineOrder.first }
        guard let envID = resolvedEnv, !envID.isEmpty else {
            throw GoatCoreError.environmentOffline(environmentID: "")
        }
        let rawJSON = try await performCanonicalRPC(
            environmentID: envID,
            method: "search_threads",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        return try HistorySearchWire.parseResponseJSON(rawJSON)
    }

    /// Calls canonical host `search_threads` RPC for Threads tab search (2..=200 UTF-16 units)
    /// when a host socket is connected; returns `nil` to allow local fallback when offline or unavailable.
    func searchThreadsViaServerIfAvailable(query: ThreadSearchQuery) async -> ThreadPageResult? {
        let trimmed = query.query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.utf16.count >= 2 else { return nil }
        let boundedQuery: String = {
            if trimmed.utf16.count <= 200 { return trimmed }
            let endIdx = trimmed.utf16.index(trimmed.utf16.startIndex, offsetBy: 200)
            return String(trimmed[..<endIdx])
        }()

        let target: (transportEnvID: String, remoteHostFilter: String?)? = lock.withLock {
            let connected = Set(socketIDByEnv.keys)
            guard !connected.isEmpty else { return nil }
            if let explicit = query.machineID?.trimmingCharacters(in: .whitespacesAndNewlines), !explicit.isEmpty {
                if connected.contains(explicit) {
                    return (explicit, nil)
                }
                if let peer = frames.catalog.fleetPeer(nodeID: explicit, connectedTransports: connected),
                   connected.contains(peer.transportEnvironmentID) {
                    return (peer.transportEnvironmentID, peer.nodeID)
                }
                return nil
            }
            if let active = activeMachineID, connected.contains(active) {
                return (active, nil)
            }
            if let first = machineOrder.first(where: { connected.contains($0) }) {
                return (first, nil)
            }
            return nil
        }
        guard let target else { return nil }

        var params: [String: Any] = [
            "query": boundedQuery,
            "limit": max(1, min(50, query.limit)),
        ]
        if query.includeArchived {
            params["includeArchived"] = true
        }
        if let cursor = query.cursor?.trimmingCharacters(in: .whitespacesAndNewlines),
           let offset = UInt32(cursor) {
            params["offset"] = offset
        }
        if let remoteHost = target.remoteHostFilter {
            params["hosts"] = [remoteHost]
        }

        guard let rawJSON = try? await performCanonicalRPC(
            environmentID: target.transportEnvID,
            method: "search_threads",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString,
            timeoutMs: 8_000
        ) else {
            return nil
        }

        guard let container = LiveDevSurfacesCodec.unwrapObject(rawJSON, keys: ["searchThreads"]),
              let matches = container["matches"] as? [[String: Any]] else {
            return nil
        }

        let liveByScopedID = Dictionary(
            frames.liveThreads().map { ($0.id, $0) },
            uniquingKeysWith: { first, _ in first }
        )
        var projected: [ThreadSummary] = matches.compactMap { hit -> ThreadSummary? in
            guard let rawThreadID = (hit["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !rawThreadID.isEmpty else {
                return nil
            }
            let hitMachineID = ((hit["host"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines))
                .flatMap { $0.isEmpty ? nil : $0 } ?? target.transportEnvID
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
                case "needs_you", "approval", "waiting": return .approval
                case "input": return .input
                case "failed", "error": return .failed
                case "limited": return .limited
                default: return live?.status ?? .ready
                }
            }()
            let runState = listStatus.runState
            let updatedAt = (hit["updatedAt"] as? String)
                .flatMap { ISO8601DateFormatter().date(from: $0) } ?? live?.updatedAt
            let projectID = (hit["projectId"] as? String) ?? live?.projectID ?? ""
            let projectName = live?.projectName ?? ""
            return ThreadSummary(
                id: scopedID,
                title: title,
                projectName: projectName,
                machineName: machineName,
                previewText: snippet,
                runState: runState,
                unreadCount: live?.unreadCount ?? 0,
                isPinned: live?.isPinned ?? false,
                isArchived: archived,
                isOwnedAgent: live?.isOwnedAgent ?? (kindStr == "bot" || kindStr == "worker"),
                machineID: hitMachineID,
                status: listStatus,
                projectID: projectID,
                projectTitle: live?.projectTitle,
                updatedAt: updatedAt,
                botSession: kindStr == "bot" ? true : live?.botSession
            )
        }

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

        let hasMore = (container["hasMore"] as? Bool) ?? false
        let nextCursor = LiveGoatCoreClientProjections.uint64Value(container["nextOffset"]).map(String.init)
        let serverTotal = (container["total"] as? Int) ?? projected.count
        let totalCount = filteredLocally ? projected.count : serverTotal
        return ThreadPageResult(
            items: projected,
            nextCursor: nextCursor,
            hasMore: hasMore,
            totalCount: totalCount
        )
    }
}
