import Foundation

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
            throw GoatCoreError.rpcFailure(message: "This phone does not have permission to use memory on this computer.")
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

    /// The existing Settings route uses this first event to choose Pen vs legacy.
    /// For Pen, the socket's status subscription owns subsequent connection failures.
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
        try await memoryCommand(environmentID, "memory_list_files", "memoryFiles", ["includeConflicts": includeConflicts])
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
        return edit
    }

    public func removeMemoryFile(environmentID: String, path: String, baseRevision: String) async throws -> GoatCoreMemoryRemoveResult {
        let result: GoatCoreMemoryRemoveResult = try await memoryCommand(environmentID, "memory_remove_file", "memoryRemove", [
            "path": path, "baseRevision": baseRevision,
        ], write: true)
        guard result.path == path, result.removed else { throw GoatCoreError.rpcFailure(message: "Memory file was not removed.") }
        return result
    }

    public func forgetMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryForgetResult {
        try await memoryCommand(environmentID, "memory_forget", "memoryForget", ["path": path], write: true)
    }

    public func resetBotMemory(environmentID: String, botID: String) async throws -> GoatCoreMemoryBotResetResult {
        let result: GoatCoreMemoryBotResetResult = try await memoryCommand(
            environmentID, "reset_bot_memory", "botMemoryReset", ["botId": botID], write: true
        )
        guard result.botId == botID else { throw GoatCoreError.rpcFailure(message: "Host returned a different bot.") }
        return result
    }
}
