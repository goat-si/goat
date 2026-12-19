import Foundation

extension ThreadDetailViewModel {
    /// Queues an app-proposed message without consuming or changing the composer's draft.
    func queueMcpAppMessage(_ text: String) async throws {
        guard case .loaded(let detail) = loadState,
              machineID == nil || detail.summary.machineID == machineID else {
            throw ThreadMcpAppHostRefusal(message: "The conversation changed. Try again.")
        }
        let entry = try await client.queueOutboxMessage(threadID: threadID, text: text, attachments: [])
        locallyQueuedOutboxEntries.append(LocallyQueuedOutboxEntry(entry: entry, queuedAfter: snapshotRequestCounter))
        outboxEntries.append(entry)
    }
}
