import Foundation

/// W4-1 scoped chat history search capability (RN `useHistorySearchClient.ts` +
/// `packages/client-runtime/src/goat2/historySearchMethods.ts`), modeled as a dedicated side protocol
/// like `ThreadListActionsClient` so dynamic dispatch works cleanly through `CutoverGatedGoatCoreClient`,
/// `DeferredLiveGoatCoreClient`, `LiveGoatCoreClient`, and `PreviewGoatCoreClient`.
public protocol ThreadHistorySearchClient: Sendable {
    var supportsHistorySearch: Bool { get }

    func searchThreadHistory(
        environmentID: String?,
        threadID: String,
        query: String,
        scope: HistorySearchScope
    ) async throws -> HistorySearchResult
}

public enum ThreadHistorySearchClientResolver {
    public static func resolve(_ client: any GoatCoreClientProtocol) -> (any ThreadHistorySearchClient)? {
        guard let searchClient = client as? any ThreadHistorySearchClient,
              searchClient.supportsHistorySearch else {
            return nil
        }
        return searchClient
    }
}

extension CutoverGatedGoatCoreClient: ThreadHistorySearchClient {
    public var supportsHistorySearch: Bool { true }

    public func searchThreadHistory(
        environmentID: String?,
        threadID: String,
        query: String,
        scope: HistorySearchScope
    ) async throws -> HistorySearchResult {
        try await gated("searching chat history") { underlying in
            guard let searchClient = underlying as? any ThreadHistorySearchClient else {
                throw GoatCoreError.coreBindingNotAttached(operation: "searchThreadHistory")
            }
            return try await searchClient.searchThreadHistory(
                environmentID: environmentID,
                threadID: threadID,
                query: query,
                scope: scope
            )
        }
    }
}
