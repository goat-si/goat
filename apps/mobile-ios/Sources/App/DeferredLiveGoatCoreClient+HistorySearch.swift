import Foundation

/// Forwards W4-1 `ThreadHistorySearchClient` through `DeferredLiveGoatCoreClient`.
extension DeferredLiveGoatCoreClient: ThreadHistorySearchClient {
    var supportsHistorySearch: Bool {
        guard let ready = resolvedClientIfReady() else { return true }
        return (ready as? any ThreadHistorySearchClient)?.supportsHistorySearch ?? false
    }

    func searchThreadHistory(
        environmentID: String?,
        threadID: String,
        query: String,
        scope: HistorySearchScope
    ) async throws -> HistorySearchResult {
        guard let client = resolveForPenPairing() as? any ThreadHistorySearchClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "searchThreadHistory")
        }
        return try await client.searchThreadHistory(
            environmentID: environmentID,
            threadID: threadID,
            query: query,
            scope: scope
        )
    }
}
