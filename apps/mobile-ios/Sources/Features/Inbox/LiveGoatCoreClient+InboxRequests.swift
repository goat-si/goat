import Foundation

extension LiveGoatCoreClient: InboxRequestLoading {
    func inboxRequestAccess(for item: InboxDecisionItem) -> InboxRequestAccess { .complete(item) }

    func loadInboxRequest(
        for item: InboxDecisionItem, threadID: String, machineID: String?, keeping: String?, answered: Set<String>
    ) async throws -> InboxLoadedRequest {
        throw InboxRequestLoadError.closed
    }
}
