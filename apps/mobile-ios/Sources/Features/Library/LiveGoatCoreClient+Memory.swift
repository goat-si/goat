import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Thread-safe Rust `MemoryStoreHandle` facade (`MIG-11`) owning per-environment memory entry
/// hydration, search filtering, and optimistic mutation tracking.
public final class GoatMemoryRustStore: @unchecked Sendable {
    public let environmentID: String
    private let lock = NSLock()
    private var entryByPath: [String: HostMemoryFileEntry] = [:]
    private var revisionByPath: [String: String] = [:]
    #if canImport(GoatClientCore)
    private let handle: GoatClientCore.MemoryStoreHandle
    #endif

    public init(environmentID: String) {
        self.environmentID = environmentID
        #if canImport(GoatClientCore)
        self.handle = GoatClientCore.MemoryStoreHandle(environmentId: environmentID)
        #endif
    }

    public var cachedEntryCount: Int {
        #if canImport(GoatClientCore)
        if let entries = try? handle.listEntries() {
            return entries.count
        }
        #endif
        return lock.withLock { entryByPath.count }
    }

    public func hydrate(
        files: [HostMemoryFileEntry],
        revisions: [String: String] = [:],
        incomplete: Bool,
        incompleteReason: String?
    ) {
        let nowMs = UInt64(max(0, Int64(Date().timeIntervalSince1970 * 1000)))
        let seededRevs: [String: String] = lock.withLock {
            entryByPath = Dictionary(files.map { ($0.path, $0) }, uniquingKeysWith: { _, latest in latest })
            for file in files {
                if let explicit = revisions[file.path], !explicit.isEmpty {
                    revisionByPath[file.path] = explicit
                } else if revisionByPath[file.path] == nil {
                    revisionByPath[file.path] = "v1"
                }
            }
            return revisionByPath
        }
        #if canImport(GoatClientCore)
        let ffiEntries = files.map { file in
            let rev = seededRevs[file.path] ?? "v1"
            return GoatClientCore.FfiMemoryEntry(
                entryId: file.path,
                environmentId: environmentID,
                bucket: .shared,
                scope: .all,
                kind: .fact,
                title: file.title ?? file.path,
                content: file.summary ?? "",
                tags: file.provenance.map { [$0] } ?? [],
                revision: rev,
                updatedAtMs: nowMs,
                readOnly: false
            )
        }
        try? handle.hydrateEntries(entries: ffiEntries, incomplete: incomplete, incompleteReason: incompleteReason)
        #else
        _ = (nowMs, seededRevs)
        #endif
    }

    public func filterEntries(query: String) -> [HostMemoryFileEntry] {
        #if canImport(GoatClientCore)
        if (try? handle.setSearchState(bucketFilter: nil, scope: .all, kindFilter: nil, query: query)) != nil,
           let matched = try? handle.listEntries() {
            let map = lock.withLock { entryByPath }
            return matched.compactMap { map[$0.entryId] }
        }
        #endif
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let entries = lock.withLock { Array(entryByPath.values) }
        guard !needle.isEmpty else { return entries.sorted { $0.path < $1.path } }
        return entries.filter {
            $0.path.lowercased().contains(needle)
                || ($0.title?.lowercased().contains(needle) ?? false)
                || ($0.summary?.lowercased().contains(needle) ?? false)
                || ($0.provenance?.lowercased().contains(needle) ?? false)
        }.sorted { $0.path < $1.path }
    }

    public func recordWriteCommit(path: String, revision: String, content: String = "") {
        let nowMs = UInt64(max(0, Int64(Date().timeIntervalSince1970 * 1000)))
        let prevRev = lock.withLock { () -> String in
            let prev = revisionByPath[path] ?? "v1"
            revisionByPath[path] = revision
            return prev
        }
        #if canImport(GoatClientCore)
        let effectiveContent = content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? path : content
        if let pending = try? handle.queueEdit(
            entryId: path,
            expectedRevision: prevRev,
            newTitle: path,
            newContent: effectiveContent,
            newTags: [],
            nowMs: nowMs
        ) {
            try? handle.markMutationInFlight(mutationId: pending.mutationId)
            try? handle.ackMutation(mutationId: pending.mutationId, newRevision: revision, committedAtMs: nowMs)
        } else {
            let entry = GoatClientCore.FfiMemoryEntry(
                entryId: path,
                environmentId: environmentID,
                bucket: .shared,
                scope: .all,
                kind: .fact,
                title: path,
                content: effectiveContent,
                tags: [],
                revision: revision,
                updatedAtMs: nowMs,
                readOnly: false
            )
            try? handle.upsertRemoteEntry(entry: entry)
        }
        #else
        _ = (nowMs, prevRev)
        #endif
    }

    public func recordRemoveCommit(path: String, baseRevision: String) {
        let nowMs = UInt64(max(0, Int64(Date().timeIntervalSince1970 * 1000)))
        let expectedRev: String = lock.withLock {
            entryByPath.removeValue(forKey: path)
            let tracked = revisionByPath.removeValue(forKey: path)
            return baseRevision.isEmpty ? (tracked ?? "v1") : baseRevision
        }
        #if canImport(GoatClientCore)
        if let pending = try? handle.queueDelete(entryId: path, expectedRevision: expectedRev, reason: nil, nowMs: nowMs) {
            try? handle.markMutationInFlight(mutationId: pending.mutationId)
            try? handle.ackMutation(mutationId: pending.mutationId, newRevision: nil, committedAtMs: nowMs)
        }
        #else
        _ = (nowMs, expectedRev)
        #endif
    }

    public func lastRevision(forPath path: String) -> String? {
        lock.withLock { revisionByPath[path] }
    }
}

private final class LiveMemoryStoreRegistry: @unchecked Sendable {
    static let shared = LiveMemoryStoreRegistry()
    private let lock = NSLock()
    private var storesByEnv: [String: GoatMemoryRustStore] = [:]

    func store(for environmentID: String) -> GoatMemoryRustStore {
        lock.withLock {
            if let existing = storesByEnv[environmentID] { return existing }
            let created = GoatMemoryRustStore(environmentID: environmentID)
            storesByEnv[environmentID] = created
            return created
        }
    }
}

extension LiveGoatCoreClient {
    public var canLoadMemory: Bool { true }

    func memoryAttachment(_ id: String) -> LiveMemorySession? {
        let socket = lock.withLock {
            connectionStatusByEnv[id] == .online && !revokedEnvIDs.contains(id) ? socketIDByEnv[id] : nil
        }
        return socket.flatMap { frames.memory.session(id, socketID: $0) }
    }

    func memorySession(_ id: String, requiring scope: String = "memory:read") throws -> LiveMemorySession {
        try Task.checkCancellation()
        guard let session = memoryAttachment(id) else {
            throw GoatCoreError.environmentOffline(environmentID: id)
        }
        guard session.readable, session.scopes.contains(scope) else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("This phone does not have permission to use memory on this computer."))
        }
        return session
    }

    func checkMemorySession(_ session: LiveMemorySession) throws {
        try Task.checkCancellation()
        guard memoryAttachment(session.environmentID) == session else {
            throw GoatCoreError.environmentOffline(environmentID: session.environmentID)
        }
    }

    public func loadMemoryReachability() async throws -> [String: Bool] {
        let ids = lock.withLock { Set(pairedMachines.keys).union(socketIDByEnv.keys) }
        return Dictionary(uniqueKeysWithValues: ids.map { ($0, memoryAttachment($0)?.readable == true) })
    }

    public func subscribeLegacyMemoryAccess(environmentID: String) async throws
        -> AsyncThrowingStream<GoatCoreLegacyMemoryAccessSnapshot, any Error> {
        let session = try memorySession(environmentID)
        return AsyncThrowingStream {
            $0.yield(.init(authenticated: true, scopes: session.scopes.sorted(), proxiedByHub: false, isGoat2Pen: true))
            $0.finish()
        }
    }

    private func memoryCommand<Value: Decodable>(
        _ id: String, _ method: String, _ key: String, _ params: [String: Any] = [:], write: Bool = false
    ) async throws -> Value {
        let session = try memorySession(id, requiring: write ? "memory:write" : "memory:read")
        let raw = try await performCanonicalRPC(
            environmentID: id, method: method, paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString, expectedSocketID: session.socketID
        )
        try checkMemorySession(session)
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw), let value = root[key] else {
            throw GoatCoreError.rpcFailure(message: "Host did not return \(key).")
        }
        return try Self.decodeMemory(value)
    }

    static func decodeMemory<Value: Decodable>(_ value: Any) throws -> Value {
        try JSONDecoder().decode(Value.self, from: JSONSerialization.data(withJSONObject: value, options: .fragmentsAllowed))
    }

    public func listMemoryFiles(environmentID: String, includeConflicts: Bool) async throws -> [GoatCoreMemoryFileEntry] {
        let entries: [GoatCoreMemoryFileEntry] = try await memoryCommand(
            environmentID, "memory_list_files", "memoryFiles", ["includeConflicts": includeConflicts]
        )
        let store = LiveMemoryStoreRegistry.shared.store(for: environmentID)
        let revisions = Dictionary(entries.map { ($0.path, $0.revision) }, uniquingKeysWith: { _, latest in latest })
        store.hydrate(
            files: entries.map {
                HostMemoryFileEntry(
                    path: $0.path, bytes: $0.bytes, hasConflict: $0.hasConflict,
                    provenance: $0.provenance, title: $0.title, subtitle: $0.subtitle, summary: $0.summary
                )
            },
            revisions: revisions,
            incomplete: false,
            incompleteReason: nil
        )
        return entries
    }

    public func readMemoryFile(environmentID: String, path: String, includeHistory: Bool) async throws -> GoatCoreMemoryFileDocument {
        let doc: GoatCoreMemoryFileDocument = try await memoryCommand(
            environmentID, "memory_read_file", "memoryFile", ["path": path, "includeHistory": includeHistory]
        )
        guard doc.path == path else { throw HostMemoryLocalError.readFailed }
        return doc
    }

    public func readHostMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryFileDocument {
        try await readMemoryFile(environmentID: environmentID, path: path, includeHistory: false)
    }

    public func listMemoryHistoryRuns(environmentID: String, limit: Int) async throws -> [GoatCoreMemoryHistoryRun] {
        try await memoryCommand(environmentID, "memory_list_history_runs", "memoryHistoryRuns", ["limit": limit])
    }

    public func loadMemoryEffectivePrompt(environmentID: String) async throws -> GoatCoreMemoryEffectivePrompt {
        try await memoryCommand(environmentID, "memory_effective_prompt", "memoryEffectivePrompt")
    }

    public func loadMemoryExternalSources(environmentID: String) async throws -> GoatCoreMemoryExternalSources {
        try await memoryCommand(environmentID, "memory_external_sources", "memoryExternalSources")
    }

    public func searchMemory(environmentID: String, query: String) async throws -> GoatCoreMemoryFullSearchResult {
        try await memoryCommand(environmentID, "memory_search", "memorySearch", ["query": query])
    }

    public func writeMemoryFile(environmentID: String, path: String, content: String, baseRevision: String) async throws -> GoatCoreMemoryEditResult {
        let edit: GoatCoreMemoryEditResult = try await memoryCommand(environmentID, "memory_write_file", "memoryEdit", [
            "path": path, "content": content, "baseRevision": baseRevision,
        ], write: true)
        guard edit.path == path else { throw GoatCoreError.rpcFailure(message: "Host returned a different memory file.") }
        LiveMemoryStoreRegistry.shared.store(for: environmentID).recordWriteCommit(path: path, revision: edit.revision, content: content)
        return edit
    }

    public func removeMemoryFile(environmentID: String, path: String, baseRevision: String) async throws -> GoatCoreMemoryRemoveResult {
        let result: GoatCoreMemoryRemoveResult = try await memoryCommand(environmentID, "memory_remove_file", "memoryRemove", [
            "path": path, "baseRevision": baseRevision,
        ], write: true)
        guard result.path == path, result.removed else { throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Memory file was not removed.")) }
        LiveMemoryStoreRegistry.shared.store(for: environmentID).recordRemoveCommit(path: path, baseRevision: baseRevision)
        return result
    }

    public func forgetMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryForgetResult {
        let res: GoatCoreMemoryForgetResult = try await memoryCommand(environmentID, "memory_forget", "memoryForget", ["path": path], write: true)
        LiveMemoryStoreRegistry.shared.store(for: environmentID).recordRemoveCommit(path: path, baseRevision: "")
        return res
    }

    public func resetBotMemory(environmentID: String, botID: String) async throws -> GoatCoreMemoryBotResetResult {
        let result: GoatCoreMemoryBotResetResult = try await memoryCommand(
            environmentID, "reset_bot_memory", "botMemoryReset", ["botId": botID], write: true
        )
        guard result.botId == botID else { throw GoatCoreError.rpcFailure(message: "Host returned a different bot.") }
        return result
    }

    public func revertMemoryRun(environmentID: String, runID: String) async throws -> GoatCoreMemoryRevertResult {
        let cleanRunID = runID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanRunID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "History run ID is required.")
        }
        return try await memoryCommand(
            environmentID, "memory_revert_run", "memoryRevert", ["runId": cleanRunID], write: true
        )
    }
}

/// Wire model for `MemoryRevertResult` returned by `memory_revert_run` (`crates/goat2-contracts/src/memory.rs:587`).
public struct GoatCoreMemoryRevertResult: Codable, Equatable, Sendable {
    public let revertRunId: String
    public let targetRunId: String
    public let restoredFiles: [String]
    public let skippedTombstoned: Int
    public let mergedWithLaterEdits: [String]

    enum CodingKeys: String, CodingKey {
        case revertRunId
        case targetRunId
        case restoredFiles
        case skippedTombstoned
        case mergedWithLaterEdits
    }

    public init(
        revertRunId: String,
        targetRunId: String,
        restoredFiles: [String] = [],
        skippedTombstoned: Int = 0,
        mergedWithLaterEdits: [String] = []
    ) {
        self.revertRunId = revertRunId
        self.targetRunId = targetRunId
        self.restoredFiles = restoredFiles
        self.skippedTombstoned = skippedTombstoned
        self.mergedWithLaterEdits = mergedWithLaterEdits
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        revertRunId = try container.decode(String.self, forKey: .revertRunId)
        targetRunId = try container.decode(String.self, forKey: .targetRunId)
        restoredFiles = try container.decodeIfPresent([String].self, forKey: .restoredFiles) ?? []
        skippedTombstoned = try container.decodeIfPresent(Int.self, forKey: .skippedTombstoned) ?? 0
        mergedWithLaterEdits = try container.decodeIfPresent([String].self, forKey: .mergedWithLaterEdits) ?? []
    }
}

/// Optional capability protocol for reverting GOAT 2 Memory V2 history runs (`S1-P1-8`).
public protocol GoatCoreMemoryRunReverting: Sendable {
    func revertMemoryRun(environmentID: String, runID: String) async throws -> GoatCoreMemoryRevertResult
}

extension LiveGoatCoreClient: GoatCoreMemoryRunReverting {}
