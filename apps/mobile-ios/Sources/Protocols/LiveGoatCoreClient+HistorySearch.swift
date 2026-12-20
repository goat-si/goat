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
}
