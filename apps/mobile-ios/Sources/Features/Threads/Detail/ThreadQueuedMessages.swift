import Foundation

/// One queued message as the feed shows it (RN renderMessageEntry.tsx:550-551, 584-585): the text as a user bubble,
/// then "Pending" or its time, the wait reason and Retry.
public struct ThreadQueuedMessageRow: Identifiable, Equatable, Sendable {
    public let id: String
    public let entry: OutboxMessageEntry
    public let bubbleText: String
}

/// Messages waiting in the outbox end the thread, in the feed, after everything the host has (RN renders them as
/// feed entries, renderMessageEntry.tsx:550-551, 584-585). They never sit in the capped pending-card slot.
public enum ThreadQueuedMessages {
    public static let messageIDPrefix = "queued-"

    public static func rows(for entries: [OutboxMessageEntry]) -> [ThreadQueuedMessageRow] {
        entries.map { entry in
            ThreadQueuedMessageRow(id: entry.id, entry: entry, bubbleText: entry.text)
        }
    }

    /// The outbox entries as user messages marked queued; their footer reads "Pending" and the wait reason.
    public static func messages(for entries: [OutboxMessageEntry]) -> [ThreadMessageItem] { messages(for: entries, sent: ThreadSentMessages()) }

    /// A message that was on its way already keeps the row it had.
    static func messages(for entries: [OutboxMessageEntry], sent: ThreadSentMessages) -> [ThreadMessageItem] {
        rows(for: entries).map { row in
            var message = ThreadMessageItem(
                id: messageIDPrefix + row.id,
                role: .user,
                authorLabel: "You",
                body: row.bubbleText,
                timestampLabel: QueuedMessagePresentation.statusLabel(for: row.entry),
                isStreaming: false,
                createdAt: row.entry.createdAt,
                localTime: .queued(row.entry),
                attachments: row.entry.attachments.map(ThreadMessageAttachment.init(onPhone:))
            )
            message.quote = row.entry.quote
            return ThreadSentMessages.requestID(ofOutboxEntry: row.entry.id).map { sent.placing(message, sentAs: $0) } ?? message
        }
    }

    /// The loaded thread as the feed shows it: the host's messages, then the queued ones.
    public static func feedDetail(_ detail: ThreadDetailSnapshot, outbox entries: [OutboxMessageEntry]) -> ThreadDetailSnapshot {
        feedDetail(detail, outbox: entries, sent: ThreadSentMessages())
    }

    static func feedDetail(_ detail: ThreadDetailSnapshot, outbox entries: [OutboxMessageEntry], sent: ThreadSentMessages) -> ThreadDetailSnapshot {
        // The host's copy of a message can arrive before the outbox lets go of it.
        let taken = Set(detail.messages.compactMap(\.clientRequestID))
        let queued = messages(for: entries.filter { entry in ThreadSentMessages.requestID(ofOutboxEntry: entry.id).map(taken.contains) != true }, sent: sent)
        guard !queued.isEmpty else { return detail }
        return detail.replacing(
            messages: detail.messages + queued,
            activeModelLabel: detail.activeModelLabel,
            composerConfig: detail.composerConfig,
            outboxEntries: entries,
            isStreamingActive: detail.isStreamingActive,
            runState: detail.runState
        )
    }

    /// Replaces a matching queued entry in place, preserving send order. Never re-inserts an entry
    /// that was already drained or cancelled out of `entries`.
    public static func replacingEntry(_ updated: OutboxMessageEntry, in entries: [OutboxMessageEntry]) -> [OutboxMessageEntry] {
        entries.map { entry -> OutboxMessageEntry in
            entry.id == updated.id ? updated : entry
        }
    }
}

extension ThreadFeedPresenter {
    /// The feed's rows. Queued outbox messages are not part of the running turn: they never become its prompt, never
    /// hide its Thinking row by being last, and sit after every turn and status row, in send order.
    public static func rows(
        for source: ThreadFeedSource,
        disclosure: ThreadFeedDisclosure,
        timingKnown: Bool = true
    ) -> [ThreadFeedRow] {
        var queued: [ThreadFeedMessage] = []
        var turn: [ThreadFeedSourceEntry] = []
        for entry in source.entries {
            if case .message(let message) = entry, case .queued = message.item.localTime {
                queued.append(message)
            } else {
                turn.append(entry)
            }
        }
        guard !queued.isEmpty else { return presentedRows(for: source, disclosure: disclosure, timingKnown: timingKnown) }
        let turnSource = ThreadFeedSource(
            entries: turn,
            latestRun: source.latestRun,
            activeWorkStartedAt: source.activeWorkStartedAt,
            runlessWorkActive: source.runlessWorkActive
        )
        return presentedRows(for: turnSource, disclosure: disclosure, timingKnown: timingKnown)
            + queued.map { .message(ThreadFeedMessageRow(message: $0, showsAssistantMeta: false, checkpoint: nil)) }
    }
}
