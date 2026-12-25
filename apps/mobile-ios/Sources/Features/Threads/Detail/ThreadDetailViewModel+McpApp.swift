import Foundation

extension ThreadDetailViewModel {
    /// Queues an app-proposed message on this conversation without touching the composer's draft, through the same client call
    /// the composer's queued send uses (RN `enqueueThreadOutboxMessage` with `dispatchMode: "queue"`, `McpAppWebView.tsx:542-565`).
    /// The conversation must still be the one the app was shown in.
    func queueMcpAppMessage(_ text: String, in scope: String? = nil) async throws {
        guard await agreesToAIData(in: scope ?? aiDataFeedScope) else {
            throw ThreadMcpAppHostRefusal(message: "The message was not sent. The person did not agree to the AI provider.")
        }
        guard case .loaded(let detail) = loadState,
              machineID == nil || detail.summary.machineID == machineID else {
            throw ThreadMcpAppHostRefusal(message: GoatL10n.sourceText("The conversation changed. Try again."))
        }
        let entry = try await client.queueOutboxMessage(threadID: actionThreadID, text: text, attachments: [])
        locallyQueuedOutboxEntries.append(LocallyQueuedOutboxEntry(entry: entry, queuedAfter: snapshotRequestCounter))
        outboxEntries.append(entry)
    }
}
