import Foundation

/// A client which can bind an outbox write to the machine that owns the conversation.
public protocol GoatCoreMachineOutboxClient: Sendable {
    func queueOutboxMessage(threadID: String, machineID: String, text: String) async throws -> OutboxMessageEntry
}

extension ThreadDetailViewModel {
    /// Queues an app-proposed message without consuming or changing the composer's draft.
    func queueMcpAppMessage(_ text: String) async throws {
        guard case .loaded(let detail) = loadState,
              machineID == nil || detail.summary.machineID == machineID else {
            throw ThreadMcpAppHostRefusal(message: "The conversation changed. Try again.")
        }
        let entry: OutboxMessageEntry
        if let machineID {
            guard let scoped = client as? any GoatCoreMachineOutboxClient else {
                throw ThreadMcpAppHostRefusal(message: "This host cannot queue a machine-scoped message.")
            }
            entry = try await scoped.queueOutboxMessage(threadID: threadID, machineID: machineID, text: text)
        } else {
            entry = try await client.queueOutboxMessage(threadID: threadID, text: text, attachments: [])
        }
        locallyQueuedOutboxEntries.append(LocallyQueuedOutboxEntry(entry: entry, queuedAfter: snapshotRequestCounter))
        outboxEntries.append(entry)
    }
}
