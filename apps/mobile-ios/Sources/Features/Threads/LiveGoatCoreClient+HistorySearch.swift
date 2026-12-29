import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

public struct LiveHistorySearchFilter: Sendable, Equatable {
    public var ownedAgentsOnly, waitingOnly, includeArchived: Bool
    public var machineID, projectID, defaultMachineID: String?
    public init(ownedAgentsOnly: Bool = false, waitingOnly: Bool = false, includeArchived: Bool = false, machineID: String? = nil, projectID: String? = nil, defaultMachineID: String? = nil) {
        self.ownedAgentsOnly = ownedAgentsOnly; self.waitingOnly = waitingOnly; self.includeArchived = includeArchived
        self.machineID = machineID; self.projectID = projectID; self.defaultMachineID = defaultMachineID
    }
}

public struct LiveProjectedHistoryHit: Sendable, Equatable, Decodable {
    public let threadId, rawThreadId, title, snippet, statusRaw: String
    public let source: HistorySearchHitSource
    public let isOwnedAgent, isArchived: Bool
    public let kind, projectId, machineId, hostName, messageId, messageCreatedAt: String?
    public let updatedAtMs: Int64?

    private enum CodingKeys: String, CodingKey {
        case threadId, rawThreadId, title, snippet, source, isOwnedAgent, isArchived, kind, projectId, machineId, hostName, messageId, messageCreatedAt, updatedAtMs
        case statusRaw = "status"
    }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        threadId = try c.decode(String.self, forKey: .threadId)
        rawThreadId = try c.decode(String.self, forKey: .rawThreadId)
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        snippet = try c.decodeIfPresent(String.self, forKey: .snippet) ?? ""
        source = HistorySearchHitSource(rawValue: (try c.decodeIfPresent(String.self, forKey: .source) ?? "assistant").lowercased()) ?? .assistant
        statusRaw = try c.decodeIfPresent(String.self, forKey: .statusRaw) ?? "ready"
        isOwnedAgent = try c.decodeIfPresent(Bool.self, forKey: .isOwnedAgent) ?? true
        isArchived = try c.decodeIfPresent(Bool.self, forKey: .isArchived) ?? false
        kind = try c.decodeIfPresent(String.self, forKey: .kind)
        projectId = try c.decodeIfPresent(String.self, forKey: .projectId)
        machineId = try c.decodeIfPresent(String.self, forKey: .machineId)
        hostName = try c.decodeIfPresent(String.self, forKey: .hostName)
        messageId = try c.decodeIfPresent(String.self, forKey: .messageId)
        messageCreatedAt = try c.decodeIfPresent(String.self, forKey: .messageCreatedAt)
        updatedAtMs = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs)
    }
    init(threadId: String, rawThreadId: String, title: String, source: HistorySearchHitSource, snippet: String, statusRaw: String, isOwnedAgent: Bool, isArchived: Bool, kind: String?, projectId: String?, machineId: String?, hostName: String?, messageId: String?, messageCreatedAt: String?, updatedAtMs: Int64?) {
        self.threadId = threadId; self.rawThreadId = rawThreadId; self.title = title; self.source = source; self.snippet = snippet
        self.statusRaw = statusRaw; self.isOwnedAgent = isOwnedAgent; self.isArchived = isArchived; self.kind = kind
        self.projectId = projectId; self.machineId = machineId; self.hostName = hostName; self.messageId = messageId
        self.messageCreatedAt = messageCreatedAt; self.updatedAtMs = updatedAtMs
    }
}

public struct LiveProjectedHistoryResult: Sendable, Equatable, Decodable {
    public let hits: [LiveProjectedHistoryHit]
    public let totalCount: Int
    public let hasMore, localOnly, truncated, indexComplete, filteredLocally: Bool
    public let nextOffset: Int?
}

public enum LiveHistorySearchApplyOutcome: Sendable, Equatable {
    case applied(generation: Int64, result: LiveProjectedHistoryResult)
    case failedApplied(generation: Int64, cancelled: Bool, message: String?)
    case staleIgnored(expectedGeneration: Int64, receivedGeneration: Int64)
}

public enum LiveFindInThreadApplyOutcome: Sendable, Equatable {
    case applied(generation: Int64, result: ThreadFindResult)
    case failedApplied(generation: Int64, cancelled: Bool, message: String?)
    case staleIgnored(expectedGeneration: Int64, receivedGeneration: Int64)
}

/// Thread-safe Rust `ConversationFindHandle` facade (`domains_parity_ffi/conversation_find.rs:137-311`).
public final class LiveConversationFindEngine: @unchecked Sendable {
    #if canImport(GoatClientCore)
    private let handle = GoatClientCore.ConversationFindHandle()
    private struct V1Env<P: Decodable>: Decodable { let payload: P }
    private struct WireOutcome<R: Decodable>: Decodable {
        let outcome: String; let generation, expectedGeneration, receivedGeneration: Int64?
        let cancelled: Bool?; let message: String?; let result: R?
    }
    private struct WireFindCoord: Decodable { let entryId: String; let runId, sourceThreadId: String?; let occurrence: Int?; let seq: Int64? }
    private struct WireFindResult: Decodable {
        let threadId: String; let matches: [WireFindCoord]; let total: Int; let truncated, incomplete: Bool
        let scannedThroughSeq: Int64; let machineNodeId: String?
    }
    #else
    private let lock = NSLock()
    private var historyGen: Int64 = 0, findGen: Int64 = 0
    private var historySearching = false, findSearching = false
    #endif

    public init() {}

    public func beginHistorySearch(
        reqID: String, clientRequestID: String, query: String, scope: HistorySearchScope?, threadID: String?,
        limit: Int?, offset: Int?, includeArchived: Bool?, excludeSideChats: Bool?, hosts: [String]?, immediate: Bool
    ) throws -> (generation: Int64, shouldDispatch: Bool, paramsJSON: String?) {
        #if canImport(GoatClientCore)
        var p: [String: Any] = ["reqId": reqID, "clientRequestId": clientRequestID, "query": query]
        if let scope { p["scope"] = scope.rawValue }
        if let threadID, !threadID.isEmpty { p["threadId"] = threadID }
        if let limit { p["limit"] = limit }; if let offset, offset >= 0 { p["offset"] = offset }
        if let includeArchived { p["includeArchived"] = includeArchived }
        if let excludeSideChats { p["excludeSideChats"] = excludeSideChats }
        if let hosts, !hosts.isEmpty { p["hosts"] = hosts }
        let env = try Self.decodeV1Payload(try handle.beginHistorySearchJson(requestEnvelopeJson: Self.encodeV1Envelope(p), immediate: immediate))
        return (Self.int64(env["generation"]) ?? 0, (env["shouldDispatch"] as? Bool) ?? false, (env["params"] as? [String: Any]).map(LiveGoatCoreClientProjections.encodeJSON))
        #else
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let blocked = (scope == .thread || scope == .subtree) && ((threadID?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true) || HistorySearchWire.decodeRemoteThreadID(threadID ?? "") != nil)
        let gen: Int64 = lock.withLock { historyGen += 1; historySearching = trimmed.utf16.count >= 2 && !blocked; return historyGen }
        guard trimmed.utf16.count >= 2, !blocked else { return (gen, false, nil) }
        let clamped = LiveGoatCoreClient.clampUTF16Safely(trimmed, maxUnits: 200)
        var params = scope.flatMap { HistorySearchWire.requestParams(query: clamped, scope: $0, threadId: threadID.map(HostScopedThreadID.rawThreadID(from:))) } ?? ["query": clamped]
        params["limit"] = max(1, min(50, limit ?? HistorySearchWire.pageSize))
        if let offset, offset >= 0 { params["offset"] = offset }
        if let includeArchived { params["includeArchived"] = includeArchived }
        if let excludeSideChats { params["excludeSideChats"] = excludeSideChats }
        if let hosts, !hosts.isEmpty { params["hosts"] = hosts }
        return (gen, true, LiveGoatCoreClientProjections.encodeJSON(params))
        #endif
    }

    public func applyHistorySearchResponse(generation: Int64, rawHostJSON: String, filter: LiveHistorySearchFilter? = nil) throws -> LiveHistorySearchApplyOutcome {
        #if canImport(GoatClientCore)
        let fJSON: String? = filter.map { f in
            var o: [String: Any] = ["ownedAgentsOnly": f.ownedAgentsOnly, "waitingOnly": f.waitingOnly, "includeArchived": f.includeArchived]
            if let m = f.machineID?.trimmedNonEmpty { o["machineId"] = m }
            if let p = f.projectID?.trimmedNonEmpty { o["projectId"] = p }
            if let d = f.defaultMachineID?.trimmedNonEmpty { o["defaultMachineId"] = d }
            return Self.encodeV1Envelope(o)
        }
        return try Self.decodeHistoryOutcome(try handle.applyHistorySearchResponseJson(generation: generation, rawHostJson: rawHostJSON, filterEnvelopeJson: fJSON))
        #else
        let stale: (Bool, Int64) = lock.withLock {
            if generation != historyGen || !historySearching { return (true, historyGen) }
            historySearching = false; return (false, historyGen)
        }
        return stale.0 ? .staleIgnored(expectedGeneration: stale.1, receivedGeneration: generation)
            : .applied(generation: generation, result: try Self.fallbackParseHistory(rawHostJSON, filter: filter ?? .init()))
        #endif
    }

    @discardableResult
    public func applyHistorySearchError(generation: Int64, message: String, cancelled: Bool) -> LiveHistorySearchApplyOutcome {
        #if canImport(GoatClientCore)
        return (try? Self.decodeHistoryOutcome(try handle.applyHistorySearchErrorJson(generation: generation, message: message, cancelled: cancelled)))
            ?? .failedApplied(generation: generation, cancelled: cancelled, message: cancelled ? nil : message)
        #else
        let stale: (Bool, Int64) = lock.withLock {
            if generation != historyGen || !historySearching { return (true, historyGen) }
            historySearching = false; return (false, historyGen)
        }
        return stale.0 ? .staleIgnored(expectedGeneration: stale.1, receivedGeneration: generation)
            : .failedApplied(generation: generation, cancelled: cancelled, message: cancelled ? nil : message)
        #endif
    }

    func beginFindInThread(reqID: String, threadID: String, query: String, machine: RemoteMachineWireTarget?, includeInherited: Bool) throws -> (generation: Int64, shouldDispatch: Bool, paramsJSON: String?) {
        #if canImport(GoatClientCore)
        var p: [String: Any] = ["reqId": reqID, "threadId": threadID, "query": query, "includeInherited": includeInherited]
        if let machine { p["machine"] = machine.wireObject }
        let env = try Self.decodeV1Payload(try handle.beginFindInThreadJson(requestEnvelopeJson: Self.encodeV1Envelope(p)))
        return (Self.int64(env["generation"]) ?? 0, (env["shouldDispatch"] as? Bool) ?? false, (env["params"] as? [String: Any]).map(LiveGoatCoreClientProjections.encodeJSON))
        #else
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let gen: Int64 = lock.withLock { findGen += 1; findSearching = !trimmed.isEmpty; return findGen }
        guard !trimmed.isEmpty, let params = HistorySearchWire.findInThreadRequestParams(query: trimmed, threadId: threadID, machine: machine?.wireObject, includeInherited: includeInherited) else {
            return (gen, false, nil)
        }
        return (gen, true, LiveGoatCoreClientProjections.encodeJSON(params))
        #endif
    }

    public func applyFindInThreadResponse(generation: Int64, rawHostJSON: String) throws -> LiveFindInThreadApplyOutcome {
        #if canImport(GoatClientCore)
        return try Self.decodeFindOutcome(try handle.applyFindInThreadResponseJson(generation: generation, rawHostJson: rawHostJSON))
        #else
        let stale: (Bool, Int64) = lock.withLock {
            if generation != findGen || !findSearching { return (true, findGen) }
            findSearching = false; return (false, findGen)
        }
        return stale.0 ? .staleIgnored(expectedGeneration: stale.1, receivedGeneration: generation)
            : .applied(generation: generation, result: try HistorySearchWire.parseFindInThreadResponseJSON(rawHostJSON))
        #endif
    }

    @discardableResult
    public func applyFindInThreadError(generation: Int64, message: String, cancelled: Bool) -> LiveFindInThreadApplyOutcome {
        #if canImport(GoatClientCore)
        return (try? Self.decodeFindOutcome(try handle.applyFindInThreadErrorJson(generation: generation, message: message, cancelled: cancelled)))
            ?? .failedApplied(generation: generation, cancelled: cancelled, message: cancelled ? nil : message)
        #else
        let stale: (Bool, Int64) = lock.withLock {
            if generation != findGen || !findSearching { return (true, findGen) }
            findSearching = false; return (false, findGen)
        }
        return stale.0 ? .staleIgnored(expectedGeneration: stale.1, receivedGeneration: generation)
            : .failedApplied(generation: generation, cancelled: cancelled, message: cancelled ? nil : message)
        #endif
    }

    static func encodeV1Envelope(_ payload: [String: Any]) -> String {
        LiveGoatCoreClientProjections.encodeJSON(["schemaVersion": 1, "payload": payload])
    }
    static func decodeV1Payload(_ rawJSON: String) throws -> [String: Any] {
        guard let payload = LiveGoatCoreClientProjections.parseJSONObject(rawJSON)?["payload"] as? [String: Any] else {
            throw GoatCoreError.rpcFailure(message: "Invalid ConversationFindHandle JSON envelope.")
        }
        return payload
    }
    static func int64(_ value: Any?) -> Int64? { (value as? Int64) ?? (value as? Int).map(Int64.init) ?? (value as? NSNumber)?.int64Value }

    #if canImport(GoatClientCore)
    private static func decodeHistoryOutcome(_ raw: String) throws -> LiveHistorySearchApplyOutcome {
        let p = try JSONDecoder().decode(V1Env<WireOutcome<LiveProjectedHistoryResult>>.self, from: Data(raw.utf8)).payload
        switch p.outcome {
        case "stale_ignored": return .staleIgnored(expectedGeneration: p.expectedGeneration ?? 0, receivedGeneration: p.receivedGeneration ?? 0)
        case "failed_applied": return .failedApplied(generation: p.generation ?? 0, cancelled: p.cancelled ?? false, message: p.message)
        case "applied":
            guard let res = p.result else { throw GoatCoreError.rpcFailure(message: "Host did not return search results") }
            return .applied(generation: p.generation ?? 0, result: res)
        default: throw GoatCoreError.rpcFailure(message: "Unexpected history search outcome.")
        }
    }
    private static func decodeFindOutcome(_ raw: String) throws -> LiveFindInThreadApplyOutcome {
        let p = try JSONDecoder().decode(V1Env<WireOutcome<WireFindResult>>.self, from: Data(raw.utf8)).payload
        switch p.outcome {
        case "stale_ignored": return .staleIgnored(expectedGeneration: p.expectedGeneration ?? 0, receivedGeneration: p.receivedGeneration ?? 0)
        case "failed_applied": return .failedApplied(generation: p.generation ?? 0, cancelled: p.cancelled ?? false, message: p.message)
        case "applied":
            guard let r = p.result else { throw GoatCoreError.rpcFailure(message: "Host did not return in-thread find matches") }
            return .applied(generation: p.generation ?? 0, result: ThreadFindResult(
                threadId: r.threadId,
                matches: r.matches.map { ThreadFindMatchCoord(entryId: $0.entryId, runId: $0.runId, occurrence: UInt32(clamping: max(0, $0.occurrence ?? 0)), seq: UInt64(clamping: max(0, $0.seq ?? 0)), sourceThreadId: $0.sourceThreadId) },
                total: r.total, truncated: r.truncated, incomplete: r.incomplete, scannedThroughSeq: UInt64(clamping: max(0, r.scannedThroughSeq)), machineNodeId: r.machineNodeId
            ))
        default: throw GoatCoreError.rpcFailure(message: "Unexpected find_in_thread outcome.")
        }
    }
    #else
    private static func fallbackParseHistory(_ rawJSON: String, filter: LiveHistorySearchFilter) throws -> LiveProjectedHistoryResult {
        guard let body = LiveDevSurfacesCodec.unwrapObject(rawJSON, keys: ["searchThreads"]) ?? LiveGoatCoreClientProjections.parseJSONObject(rawJSON),
              let matches = body["matches"] as? [[String: Any]] else { throw GoatCoreError.rpcFailure(message: "Host did not return search results") }
        let all: [LiveProjectedHistoryHit] = matches.compactMap { h in
            guard let rawTid = (h["threadId"] as? String)?.trimmedNonEmpty else { return nil }
            let host = (h["host"] as? String)?.trimmedNonEmpty
            let kind = (h["kind"] as? String)?.trimmedNonEmpty?.lowercased()
            let status: String = switch ((h["status"] as? String) ?? "").lowercased() {
            case "running", "working", "starting": "working"; case "waiting", "queued": "waiting"
            case "needs_you", "approval": "approval"; case "input": "input"; case "request": "request"
            case "failed", "error": "failed"; case "limited", "usage_limit": "limited"; default: "ready"
            }
            return LiveProjectedHistoryHit(
                threadId: host.map { "goat2-remote:\($0):\(rawTid)" } ?? rawTid, rawThreadId: rawTid,
                title: (h["title"] as? String) ?? "", source: HistorySearchHitSource(rawValue: ((h["source"] as? String) ?? "assistant").lowercased()) ?? .assistant,
                snippet: (h["snippet"] as? String) ?? "", statusRaw: status, isOwnedAgent: kind != "worker",
                isArchived: (h["archived"] as? Bool) ?? false, kind: kind, projectId: (h["projectId"] as? String)?.trimmedNonEmpty,
                machineId: host ?? filter.defaultMachineID, hostName: (h["hostName"] as? String)?.trimmedNonEmpty,
                messageId: (h["messageId"] as? String)?.trimmedNonEmpty, messageCreatedAt: h["messageCreatedAt"] as? String,
                updatedAtMs: LiveGoatCoreClientFrames.parseRFC3339Ms(h["updatedAt"] as? String)
            )
        }
        let hits = all.filter { h in
            (!filter.ownedAgentsOnly || h.isOwnedAgent)
                && (!filter.waitingOnly || h.statusRaw == "waiting")
                && (filter.includeArchived || !h.isArchived)
                && (filter.machineID?.trimmedNonEmpty.map { h.machineId == $0 } ?? true)
                && (filter.projectID?.trimmedNonEmpty.map { h.projectId == $0 } ?? true)
        }
        let filtered = hits.count != all.count
        return LiveProjectedHistoryResult(
            hits: hits, totalCount: filtered ? hits.count : ((body["total"] as? Int) ?? hits.count),
            hasMore: (body["hasMore"] as? Bool) ?? false, localOnly: (body["localOnly"] as? Bool) ?? false,
            truncated: (body["truncated"] as? Bool) ?? false, indexComplete: (body["indexComplete"] as? Bool) ?? true,
            filteredLocally: filtered, nextOffset: LiveGoatCoreClientProjections.uint64Value(body["nextOffset"]).map { Int(clamping: $0) }
        )
    }
    #endif
}

/// Live W4-1 `search_threads` and `find_in_thread` RPC implementation delegated to `LiveConversationFindEngine`.
extension LiveGoatCoreClient: ThreadHistorySearchClient {
    public var supportsHistorySearch: Bool { true }

    public func searchThreadHistory(environmentID: String?, threadID: String, query: String, scope: HistorySearchScope) async throws -> HistorySearchResult {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count >= 2 else { return .empty }
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        if scope == .thread,
           (HistorySearchWire.decodeRemoteThreadID(threadID) != nil || (try? resolveReadPageTarget(threadID: threadID, machineID: environmentID).remoteMachineWire) != nil) {
            let found = try await findInThread(environmentID: environmentID, threadID: threadID, query: trimmed, includeInherited: true)
            let remoteHost = found.machineNodeId ?? HistorySearchWire.decodeRemoteThreadID(threadID)?.nodeId
            let wireID = found.threadId.isEmpty ? rawThreadID : found.threadId
            let hitThreadID = (remoteHost?.isEmpty == false) ? "goat2-remote:\(remoteHost!):\(wireID)" : wireID
            var seen = Set<String>()
            let hits = found.matches.compactMap { c -> HistorySearchHit? in
                seen.insert(c.entryId).inserted ? HistorySearchHit(threadId: hitThreadID, title: "", source: .assistant, snippet: trimmed, messageId: c.entryId, hostName: remoteHost.map { machineDisplayName(for: $0) }) : nil
            }
            return HistorySearchResult(hits: hits, localOnly: false, truncated: found.truncated, indexComplete: !found.incomplete)
        }
        guard let targetEnv = environmentID?.trimmedNonEmpty ?? HostScopedThreadID.environmentID(from: threadID) ?? lock.withLock({ activeMachineID ?? machineOrder.first }) else {
            throw GoatCoreError.environmentOffline(environmentID: "")
        }
        let lifecycle = frames.threadList.lifecycleRecord(forScopedID: HostScopedThreadID.format(environmentID: targetEnv, threadID: rawThreadID))
            ?? frames.threadList.lifecycleRecord(forScopedID: threadID)
        let fleetPeer = lock.withLock { pairedMachines[targetEnv] != nil } ? nil : frames.catalog.fleetPeer(nodeID: targetEnv, connectedTransports: lock.withLock { Set(socketIDByEnv.keys) })
        let isRelayed = (lifecycle?.remoteMachineNodeID != nil) || (fleetPeer != nil)
        let transportEnvID = lifecycle?.transportEnvironmentID ?? fleetPeer?.transportEnvironmentID ?? targetEnv
        if isRelayed && scope != .all { return .empty }

        let engine = LiveConversationFindEngine(); let reqID = UUID().uuidString
        let ticket = try engine.beginHistorySearch(
            reqID: reqID, clientRequestID: reqID, query: query, scope: scope,
            threadID: (isRelayed || rawThreadID.isEmpty || scope == .all) ? nil : rawThreadID,
            limit: HistorySearchWire.pageSize, offset: nil, includeArchived: nil, excludeSideChats: nil, hosts: nil, immediate: true
        )
        guard ticket.shouldDispatch, let paramsJSON = ticket.paramsJSON else { return .empty }
        do {
            let rawJSON = try await performCanonicalRPC(environmentID: transportEnvID, method: "search_threads", paramsJSON: paramsJSON, clientRequestID: reqID)
            guard case .applied(_, let projected) = try engine.applyHistorySearchResponse(generation: ticket.generation, rawHostJSON: rawJSON ?? "", filter: LiveHistorySearchFilter(includeArchived: true)) else { return .empty }
            for hit in projected.hits {
                guard let hitHost = hit.machineId?.trimmedNonEmpty else { continue }
                let canonical = frames.catalog.transportEnvironmentID(forLocalNodeID: hitHost) ?? hitHost
                if canonical != transportEnvID && lock.withLock({ pairedMachines[canonical] == nil }) {
                    seedFederatedHitLifecycle(transportEnvID: transportEnvID, hitHost: canonical, hostName: hit.hostName ?? canonical, rawThreadID: hit.rawThreadId, status: .ready, isQueued: false, updatedAtMs: hit.updatedAtMs ?? 0)
                }
            }
            return HistorySearchResult(
                hits: projected.hits.map { HistorySearchHit(threadId: $0.threadId, title: $0.title, source: $0.source, snippet: $0.snippet, messageId: $0.messageId, messageCreatedAt: $0.messageCreatedAt, hostName: $0.hostName) },
                localOnly: projected.localOnly, truncated: projected.truncated, indexComplete: projected.indexComplete,
                unavailableHosts: HistorySearchUnavailableHost.list(fromRawJSON: rawJSON)
            )
        } catch {
            engine.applyHistorySearchError(generation: ticket.generation, message: error.localizedDescription, cancelled: error is CancellationError)
            throw error
        }
    }

    public func findInThread(environmentID: String?, threadID: String, query: String, includeInherited: Bool = true) async throws -> ThreadFindResult {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return .empty(threadId: HostScopedThreadID.rawThreadID(from: threadID)) }

        var transportEnvID: String; let wireThreadID: String; let remoteMachine: RemoteMachineWireTarget?
        if let target = try? resolveReadPageTarget(threadID: threadID, machineID: environmentID) {
            transportEnvID = target.transportEnvironmentID; wireThreadID = target.wireThreadID
            remoteMachine = (target.remoteMachineWire?["nodeId"] as? String).map { RemoteMachineWireTarget(nodeID: $0, name: (target.remoteMachineWire?["name"] as? String) ?? $0) }
        } else if let decoded = HistorySearchWire.decodeRemoteThreadID(threadID) {
            guard let envID = environmentID?.trimmedNonEmpty ?? HostScopedThreadID.environmentID(from: threadID)
                ?? lock.withLock({ frames.catalog.fleetPeer(nodeID: decoded.nodeId, connectedTransports: Set(socketIDByEnv.keys))?.transportEnvironmentID ?? activeMachineID ?? machineOrder.first })
            else { throw GoatCoreError.environmentOffline(environmentID: "") }
            transportEnvID = envID; wireThreadID = decoded.rawThreadId
            let label = machineDisplayName(for: decoded.nodeId)
            remoteMachine = RemoteMachineWireTarget(nodeID: decoded.nodeId, name: label.isEmpty ? decoded.nodeId : label)
        } else {
            guard let envID = environmentID?.trimmedNonEmpty ?? HostScopedThreadID.environmentID(from: threadID) ?? lock.withLock({ activeMachineID ?? machineOrder.first })
            else { throw GoatCoreError.environmentOffline(environmentID: "") }
            transportEnvID = envID; wireThreadID = HostScopedThreadID.rawThreadID(from: threadID); remoteMachine = nil
        }
        if let remoteNode = remoteMachine?.nodeID ?? HistorySearchWire.decodeRemoteThreadID(threadID)?.nodeId, !remoteNode.isEmpty,
           let rerouted = lock.withLock({ socketIDByEnv[transportEnvID] == nil ? frames.catalog.fleetPeer(nodeID: remoteNode, connectedTransports: Set(socketIDByEnv.keys))?.transportEnvironmentID : nil }), !rerouted.isEmpty {
            transportEnvID = rerouted
        }

        let engine = LiveConversationFindEngine()
        let ticket = try engine.beginFindInThread(reqID: UUID().uuidString, threadID: wireThreadID, query: trimmed, machine: remoteMachine, includeInherited: includeInherited)
        guard ticket.shouldDispatch, let paramsJSON = ticket.paramsJSON else { return .empty(threadId: wireThreadID) }
        do {
            let rawJSON = try await performCanonicalRPC(environmentID: transportEnvID, method: "find_in_thread", paramsJSON: paramsJSON, clientRequestID: nil)
            guard case .applied(_, let result) = try engine.applyFindInThreadResponse(generation: ticket.generation, rawHostJSON: rawJSON ?? "") else { return .empty(threadId: wireThreadID) }
            return result
        } catch {
            engine.applyFindInThreadError(generation: ticket.generation, message: error.localizedDescription, cancelled: error is CancellationError)
            throw error
        }
    }

    enum ServerThreadSearchOutcome { case page(ThreadPageResult), unavailableFallback, failed(any Error) }

    func searchThreadsViaServerOutcome(query: ThreadSearchQuery) async -> ServerThreadSearchOutcome {
        let trimmed = query.query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.utf16.count >= 2 else { return .unavailableFallback }
        let targets: [(transportEnvID: String, remoteHostFilter: String?)] = lock.withLock {
            let connected = Set(socketIDByEnv.keys)
            guard !connected.isEmpty else { return [] }
            if let explicit = query.machineID?.trimmedNonEmpty {
                if connected.contains(explicit) { return [(explicit, nil)] }
                if let p = frames.catalog.fleetPeer(nodeID: explicit, connectedTransports: connected), connected.contains(p.transportEnvironmentID) { return [(p.transportEnvironmentID, p.nodeID)] }
                return []
            }
            var ordered = activeMachineID.flatMap { connected.contains($0) ? [$0] : nil } ?? []
            for envID in machineOrder where connected.contains(envID) && !ordered.contains(envID) { ordered.append(envID) }
            return ordered.map { ($0, nil) }
        }
        guard !targets.isEmpty else { return .unavailableFallback }

        struct HostBatch: Sendable { let index: Int; let transportEnvID: String; let projected: LiveProjectedHistoryResult?; let sideChatIDs: Set<String>; let error: (any Error)?; let notAvailable: Bool; var gaps: [HistorySearchUnavailableHost] = [] }
        let isMultiHost = targets.count > 1, offsetVal = isMultiHost ? nil : query.cursor?.trimmedNonEmpty.flatMap(UInt32.init).map(Int.init)
        var batches: [HostBatch] = []
        await withTaskGroup(of: HostBatch.self) { group in
            var nextIdx = 0
            func enqueue() {
                guard nextIdx < targets.count else { return }
                let idx = nextIdx; let target = targets[idx]; nextIdx += 1
                group.addTask { [weak self] in
                    guard let self else { return HostBatch(index: idx, transportEnvID: target.transportEnvID, projected: nil, sideChatIDs: [], error: nil, notAvailable: true) }
                    let engine = LiveConversationFindEngine(); let reqID = UUID().uuidString
                    var issuedGen: Int64?
                    do {
                        let ticket = try engine.beginHistorySearch(
                            reqID: reqID, clientRequestID: reqID, query: trimmed, scope: nil, threadID: nil,
                            limit: max(1, min(50, query.limit)), offset: offsetVal, includeArchived: query.includeArchived ? true : nil,
                            excludeSideChats: true, hosts: target.remoteHostFilter.map { [$0] }, immediate: true
                        )
                        issuedGen = ticket.generation
                        guard ticket.shouldDispatch, let paramsJSON = ticket.paramsJSON else {
                            return HostBatch(index: idx, transportEnvID: target.transportEnvID, projected: nil, sideChatIDs: [], error: nil, notAvailable: true)
                        }
                        let raw = try await self.performCanonicalRPCWithStructuredError(environmentID: target.transportEnvID, method: "search_threads", paramsJSON: paramsJSON, clientRequestID: reqID, timeoutMs: 8_000)
                        let sideChats = Set(((raw.flatMap { LiveDevSurfacesCodec.unwrapObject($0, keys: ["searchThreads"]) }?["matches"] as? [[String: Any]]) ?? [])
                            .compactMap { ($0["sideChat"] as? Bool) == true ? ($0["threadId"] as? String)?.trimmedNonEmpty : nil })
                        if case .applied(_, let res) = try engine.applyHistorySearchResponse(generation: ticket.generation, rawHostJSON: raw ?? "", filter: LiveHistorySearchFilter(includeArchived: true, defaultMachineID: target.transportEnvID)) {
                            return HostBatch(index: idx, transportEnvID: target.transportEnvID, projected: res, sideChatIDs: sideChats, error: nil, notAvailable: false, gaps: HistorySearchUnavailableHost.list(fromRawJSON: raw))
                        }
                        return HostBatch(index: idx, transportEnvID: target.transportEnvID, projected: nil, sideChatIDs: [], error: nil, notAvailable: false)
                    } catch is CancellationError {
                        if let gen = issuedGen { engine.applyHistorySearchError(generation: gen, message: "cancelled", cancelled: true) }
                        return HostBatch(index: idx, transportEnvID: target.transportEnvID, projected: nil, sideChatIDs: [], error: CancellationError(), notAvailable: false)
                    } catch {
                        let s = ((error as? LiveStructuredRPCError).map { "\($0.reason) \($0.message)" } ?? error.englishDescription).lowercased()
                        let unavail = s.contains("not_available") || s.contains("unsupported") || s.contains("unknown_method")
                        return HostBatch(index: idx, transportEnvID: target.transportEnvID, projected: nil, sideChatIDs: [], error: error, notAvailable: unavail)
                    }
                }
            }
            for _ in 0..<min(4, targets.count) { enqueue() }
            for await b in group { batches.append(b); enqueue() }
        }
        if Task.isCancelled { return .failed(CancellationError()) }
        batches.sort { $0.index < $1.index }
        // A computer that answered on its own connection, or that the machine filter leaves out, is not a gap.
        let answered = Set(batches.filter { $0.projected != nil }.map(\.transportEnvID))
        var gapHosts = Set<String>()
        let gaps = batches.flatMap(\.gaps).filter { gap in
            let environmentID = frames.catalog.transportEnvironmentID(forLocalNodeID: gap.host) ?? gap.host
            let isWanted = query.machineID?.trimmedNonEmpty.map { $0 == environmentID || $0 == gap.host } ?? true
            return isWanted && !answered.contains(environmentID) && gapHosts.insert(environmentID).inserted
        }
        frames.threadList.recordSearchGaps(gaps, query: trimmed)

        let liveByScopedID = Dictionary(frames.liveThreads().map { ($0.id, $0) }, uniquingKeysWith: { f, _ in f })
        let pairedEnvIDs = lock.withLock { Set(pairedMachines.keys) }
        struct Candidate { let summary: ThreadSummary; let isDirect: Bool; let updatedMs: Int64; let orderIndex: Int }
        var succeeded = 0, orderCounter = 0; var hardFailure: (any Error)?; var anyNotAvailable = false, anyHasMore = false
        var bestByKey: [String: Candidate] = [:]; var singleCursor: String?; var singleTotal: Int?

        for batch in batches {
            if let err = batch.error { if batch.notAvailable { anyNotAvailable = true } else if hardFailure == nil { hardFailure = err }; continue }
            guard let res = batch.projected else { continue }
            succeeded += 1; if res.hasMore { anyHasMore = true }
            if !isMultiHost { singleCursor = res.nextOffset.map(String.init); singleTotal = res.totalCount }
            for hit in res.hits where !batch.sideChatIDs.contains(hit.rawThreadId) {
                let rawHost = hit.machineId?.trimmedNonEmpty
                let hitMachineID = rawHost.flatMap { frames.catalog.transportEnvironmentID(forLocalNodeID: $0) } ?? rawHost ?? batch.transportEnvID
                let isDirect = hitMachineID == batch.transportEnvID
                let scopedID = HostScopedThreadID.format(environmentID: hitMachineID, threadID: hit.rawThreadId)
                frames.threadList.facts.recordSearchMatch(threadID: scopedID, messageID: hit.messageId, query: trimmed)
                let live = liveByScopedID[scopedID]
                let machineName = hit.hostName?.trimmedNonEmpty ?? live?.machineName ?? machineDisplayName(for: hitMachineID)
                let listStatus = Self.threadListStatus(from: hit.statusRaw, fallback: live?.status ?? .ready)
                let updatedAt = hit.updatedAtMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) } ?? live?.updatedAt
                let effectiveMs = hit.updatedAtMs ?? Int64(saturating: (updatedAt?.timeIntervalSince1970 ?? 0) * 1000.0)
                if !isDirect && !pairedEnvIDs.contains(hitMachineID) {
                    seedFederatedHitLifecycle(transportEnvID: batch.transportEnvID, hitHost: hitMachineID, hostName: machineName, rawThreadID: hit.rawThreadId, status: listStatus, isQueued: hit.statusRaw == "waiting", updatedAtMs: effectiveMs)
                }
                let summary = ThreadSummary(
                    id: scopedID, title: hit.title.trimmedNonEmpty ?? live?.title ?? "Untitled thread", projectName: live?.projectName ?? "",
                    machineName: machineName, previewText: hit.snippet.isEmpty ? (live?.previewText ?? "") : hit.snippet, runState: listStatus.runState,
                    unreadCount: live?.unreadCount ?? 0, isPinned: live?.isPinned ?? false, isArchived: hit.isArchived,
                    isOwnedAgent: live?.isOwnedAgent ?? hit.isOwnedAgent, machineID: hitMachineID, status: listStatus,
                    projectID: hit.projectId ?? live?.projectID ?? "", projectTitle: live?.projectTitle, updatedAt: updatedAt,
                    botSession: hit.kind == "bot" ? true : live?.botSession, botID: live?.botID
                )
                let cand = Candidate(summary: summary, isDirect: isDirect, updatedMs: effectiveMs, orderIndex: orderCounter); orderCounter += 1
                if let ex = bestByKey[scopedID] { if (cand.isDirect != ex.isDirect) ? cand.isDirect : (cand.updatedMs > ex.updatedMs) { bestByKey[scopedID] = cand } }
                else { bestByKey[scopedID] = cand }
            }
        }
        guard succeeded > 0 else { return anyNotAvailable ? .unavailableFallback : (hardFailure.map(ServerThreadSearchOutcome.failed) ?? .unavailableFallback) }

        var projected = bestByKey.values.sorted { isMultiHost && $0.updatedMs != $1.updatedMs ? $0.updatedMs > $1.updatedMs : $0.orderIndex < $1.orderIndex }.map(\.summary)
        let before = projected.count
        if let m = query.machineID?.trimmedNonEmpty { projected = projected.filter { $0.machineID == m } }
        if !query.includeArchived { projected = projected.filter { !$0.isArchived } }
        if query.ownedAgentsOnly { projected = projected.filter(\.isOwnedAgent) }
        if let states = query.runStates, !states.isEmpty { projected = projected.filter { states.contains($0.runState) } }
        else if let state = query.runState { projected = projected.filter { $0.runState == state } }

        let limit = max(1, min(50, query.limit))
        if isMultiHost && projected.count > limit { projected = Array(projected.prefix(limit)); anyHasMore = true }
        if isMultiHost && query.limit >= 50 { anyHasMore = false }
        return .page(ThreadPageResult(items: projected, nextCursor: isMultiHost ? nil : singleCursor, hasMore: anyHasMore, totalCount: (projected.count != before || isMultiHost) ? projected.count : (singleTotal ?? projected.count)))
    }

    func searchThreadsViaServerIfAvailable(query: ThreadSearchQuery) async -> ThreadPageResult? {
        if case .page(let result) = await searchThreadsViaServerOutcome(query: query) { return result }
        return nil
    }

    static func clampUTF16Safely(_ text: String, maxUnits: Int) -> String {
        guard text.utf16.count > maxUnits else { return text }
        var units = 0, endIndex = text.unicodeScalars.startIndex
        for s in text.unicodeScalars { if units + s.utf16.count > maxUnits { break }; units += s.utf16.count; endIndex = text.unicodeScalars.index(after: endIndex) }
        return String(text.unicodeScalars[..<endIndex])
    }

    private static func threadListStatus(from raw: String, fallback: ThreadListStatus) -> ThreadListStatus {
        switch raw.lowercased() {
        case "working": .working; case "waiting": .waiting; case "approval": .approval
        case "input": .input; case "request": .request; case "failed": .failed; case "limited": .limited; default: fallback
        }
    }

    private func seedFederatedHitLifecycle(transportEnvID: String, hitHost: String, hostName: String, rawThreadID: String, status: ThreadListStatus, isQueued: Bool, updatedAtMs: Int64) {
        frames.seedProvisionalLifecycle(LiveThreadCardLifecycleRecord(
            transportEnvironmentID: transportEnvID, rawThreadID: rawThreadID, appliedSeq: 0, settled: false,
            snoozedUntil: nil, snoozedAtMs: nil, wokeAt: nil, wokeAtMs: nil, unread: false, openAsks: 0,
            isWorking: status == .working, isWaiting: status == .waiting, needsInput: status == .input,
            hasOpenApprovalOrOtherRequest: status == .approval || status == .request, hasChildAttention: false,
            isQueuedOnHost: isQueued, needsYouAtMs: nil, latestFailedAtMs: nil, latestUserMessageAtMs: nil,
            latestRunCompletedAtMs: nil, updatedAtMs: updatedAtMs, branch: nil, remoteMachineNodeID: hitHost,
            remoteMachineName: hostName.isEmpty ? hitHost : hostName, autoSettleDisabled: false, providerInstanceID: nil
        ), forScopedID: HostScopedThreadID.format(environmentID: hitHost, threadID: rawThreadID))
    }
}
