import Foundation

public enum OutboxEntryStatus: Sendable, Equatable, Hashable {
    case queued
    case sending
    case failed(String)
}

/// Typed reason a queued message is waiting (RN `state/threadOutboxWaitReasons.ts`,
/// `features/threads/PendingMessageWaitReason.tsx`). Worded in the view layer, never hardcoded in the model.
public enum OutboxMessageWaitReason: Sendable, Equatable, Hashable {
    case offline
    case uploadRetryExhausted
    case planUnavailable(machine: String)
    case serverReason(String)
    case deliveryUncertain
    case conflict(String)
}

public struct OutboxMessageEntry: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let threadID: String
    public let text: String
    public let attachments: [ComposerAttachmentItem]
    public let createdAt: Date
    public let waitReason: OutboxMessageWaitReason?
    public let status: OutboxEntryStatus
    /// The message this one quotes.
    public let quote: GoatQuotedMessage?

    public init(
        id: String,
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem] = [],
        createdAt: Date = Date(),
        waitReason: OutboxMessageWaitReason? = nil,
        status: OutboxEntryStatus = .queued,
        quote: GoatQuotedMessage? = nil
    ) {
        self.id = id
        self.threadID = threadID
        self.text = text
        self.attachments = attachments
        self.createdAt = createdAt
        self.waitReason = waitReason
        self.status = status
        self.quote = quote
    }
}

public extension Notification.Name {
    /// Posted whenever durable pending new-thread outbox entries change (enqueue, status/wait transition, retry, cancel, delivery).
    static let goatPendingOutboxDidChange = Notification.Name("si.goat.native.pendingOutboxDidChange")
}
