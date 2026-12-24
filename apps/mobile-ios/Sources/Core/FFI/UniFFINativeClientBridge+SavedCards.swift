#if canImport(GoatClientCore)
import Foundation
import GoatClientCore

extension UniFFINativeClientBridge: NativeSavedCardsBridge {
    func savedThreadIDs(machineID: String) throws -> [String] {
        var query = defaultRootCardsPageQuery(), found: [String] = []
        query.environmentId = machineID
        query.rootOnly = nil
        query.archived = nil
        query.limit = 256
        repeat {
            let page = try handle.queryRootCardsPage(query: query)
            found += page.cards.map(\.threadId)
            query.cursor = page.hasMore && !page.cards.isEmpty ? page.nextCursor : nil
        } while query.cursor != nil
        return found
    }

    func removeSavedCard(threadID: String, nodeID: String?, environmentID: String, socketID: String) throws {
        var frame: [String: Any] = ["type": "card_removed", "threadId": threadID]
        if let nodeID { frame["machine"] = ["nodeId": nodeID, "name": nodeID] }
        // The core orders this with the cards it still has to save, and drops it when another socket took over. No frame comes back.
        _ = try handle.ingestRawFrame(
            environmentId: environmentID, socketId: socketID, attachmentEpoch: resolvedAttachmentEpoch(environmentID: environmentID, socketID: socketID),
            rawJson: LiveGoatCoreClientProjections.encodeJSON(frame), nowMs: Self.nowMs()
        )
    }
}
#endif
