import Foundation

/// Streaming tail, scroll anchor and loaded-snapshot bookkeeping of the thread feed.
extension ThreadDetailViewModel {
    // MARK: - Leaf Streaming & Scroll Anchor Control

    public func appendStreamingChunk(_ chunk: String, for messageID: String) {
        if let previousID = streamingTail.messageID, previousID != messageID {
            commitStreamingMessageToLoadedState(
                messageID: previousID,
                text: streamingTail.text,
                clearAllStreamingFlags: false
            )
        }

        if streamingTail.messageID != messageID {
            let existingBody = ensureStreamingRowExists(messageID: messageID)
            streamingTail.reset(messageID: messageID, initialText: existingBody + chunk)
        } else {
            streamingTail.appendChunk(chunk)
        }

        // Increment detached unread count at most ONCE per message (never per token chunk).
        if !scrollState.isPinnedToBottom, detachedCountedMessageIDs.insert(messageID).inserted {
            scrollState.unreadWhileDetachedCount += 1
        }
    }

    /// Applies a `VisibleThreadDelta` / `text_append` chunk onto the unified `"streaming-tail"` row
    /// using UTF-16 offset semantics so mid-stream `read_page` refreshes never split bubbles and
    /// late-join/reconnect snapshot resyncs (`offset == 0` or overlapping prefix) never duplicate text.
    public func applyStreamingDelta(_ text: String, offsetUTF16: UInt64?, itemID: String?) {
        let rowID = "streaming-tail"
        let isNewItem = itemID != nil && activeDeltaItemID != nil && itemID != activeDeltaItemID
        if let itemID {
            activeDeltaItemID = itemID
        }
        if streamingTail.messageID != rowID {
            if let previousID = streamingTail.messageID, previousID != rowID {
                commitStreamingMessageToLoadedState(
                    messageID: previousID,
                    text: streamingTail.text,
                    clearAllStreamingFlags: false
                )
            }
            let existingBody = ensureStreamingRowExists(messageID: rowID)
            if offsetUTF16 == 0 || isNewItem || existingBody.isEmpty {
                streamingTail.reset(messageID: rowID, initialText: text)
            } else {
                streamingTail.reset(messageID: rowID, initialText: Self.spliceUTF16(existing: existingBody, offset: offsetUTF16, incoming: text))
            }
        } else if offsetUTF16 == 0 || isNewItem {
            streamingTail.reset(messageID: rowID, initialText: text)
        } else if let offsetUTF16 {
            let currentUTF16 = UInt64(streamingTail.text.utf16.count)
            if offsetUTF16 == currentUTF16 {
                streamingTail.appendChunk(text)
            } else if offsetUTF16 < currentUTF16 {
                let spliced = Self.spliceUTF16(existing: streamingTail.text, offset: offsetUTF16, incoming: text)
                streamingTail.reset(messageID: rowID, initialText: spliced)
            } else {
                // Gap detected (missed earlier UTF-16 bytes): append what arrived and reconcile from read_page.
                streamingTail.appendChunk(text)
                requestLiveRefresh(debounceMs: 100)
            }
        } else {
            streamingTail.appendChunk(text)
        }

        if !scrollState.isPinnedToBottom, detachedCountedMessageIDs.insert(rowID).inserted {
            scrollState.unreadWhileDetachedCount += 1
        }
    }

    private static func spliceUTF16(existing: String, offset: UInt64?, incoming: String) -> String {
        guard let offset else { return existing + incoming }
        if offset == 0 || existing.isEmpty { return incoming }
        let utf16 = existing.utf16
        var clampedOffset = min(Int(clamping: offset), utf16.count)
        var utf16Index = utf16.index(utf16.startIndex, offsetBy: clampedOffset)
        while clampedOffset > 0, utf16Index.samePosition(in: existing) == nil {
            clampedOffset -= 1
            utf16Index = utf16.index(utf16.startIndex, offsetBy: clampedOffset)
        }
        guard let stringIndex = utf16Index.samePosition(in: existing) else {
            return incoming
        }
        return String(existing[..<stringIndex]) + incoming
    }

    public func finalizeStreamingTail() {
        let activeID = streamingTail.messageID
        let tailText = streamingTail.text

        commitStreamingMessageToLoadedState(
            messageID: activeID,
            text: tailText,
            clearAllStreamingFlags: true
        )
        streamingTail.reset(messageID: nil, initialText: "")
        activeDeltaItemID = nil
    }

    public func updateScrollPinnedToBottom(_ isPinned: Bool) {
        scrollState.isPinnedToBottom = isPinned
        if isPinned {
            scrollState.unreadWhileDetachedCount = 0
            detachedCountedMessageIDs.removeAll()
        }
    }

    /// What Latest reads, from the feed's measured layout: at the end when the content fits, when the end is in view, or while
    /// the feed follows the end (RN shows the button only when the reader is away from the end, `ThreadFeed.tsx:855-856`).
    public func updateFeedEnd(contentFits: Bool, nearEnd: Bool, following: Bool) {
        let pinned = contentFits || nearEnd || following
        guard pinned != scrollState.isPinnedToBottom || pinned else { return }
        updateScrollPinnedToBottom(pinned)
    }

    public func updateScrollDragging(_ isDragging: Bool) {
        scrollState.isUserDragging = isDragging
    }

    public func markJumpedToBottom() {
        scrollState.isPinnedToBottom = true
        scrollState.unreadWhileDetachedCount = 0
        scrollState.latestJumps += 1
        detachedCountedMessageIDs.removeAll()
    }

    /// Find in thread moved the feed to a match (RN suspends following the end for a find jump, `ThreadFeed.tsx:430-433`).
    /// The find bar's reveal calls this next to setting the scroll target.
    public func markFindReveal() {
        scrollState.findReveals += 1
    }

    // MARK: - Internal State Helpers

    func recordRecentlyConfirmed(_ message: ThreadMessageItem) {
        recentlyConfirmedMessages.removeAll { $0.id == message.id }
        recentlyConfirmedMessages.append(message)
        if recentlyConfirmedMessages.count > 16 {
            recentlyConfirmedMessages.removeFirst(recentlyConfirmedMessages.count - 16)
        }
    }

    func ensureStreamingRowExists(messageID: String) -> String {
        guard case .loaded(let existing) = loadState else { return "" }
        if let idx = existing.messages.firstIndex(where: { $0.id == messageID }) {
            let msg = existing.messages[idx]
            if !msg.isStreaming || !existing.isStreamingActive {
                var nextMessages = existing.messages
                nextMessages[idx] = msg.replacing(isStreaming: true)
                loadState = .loaded(
                    existing.replacing(
                        messages: nextMessages,
                        activeModelLabel: existing.activeModelLabel,
                        composerConfig: composerConfig,
                        outboxEntries: outboxEntries,
                        isStreamingActive: true,
                        runState: existing.runState
                    )
                )
            }
            return msg.body
        }

        let newRow = ThreadMessageItem(
            id: messageID,
            role: .assistant,
            authorLabel: "Assistant",
            body: "",
            timestampLabel: "Now",
            isStreaming: true,
            localTime: .now
        )
        loadState = .loaded(
            existing.replacing(
                messages: existing.messages + [newRow],
                activeModelLabel: existing.activeModelLabel,
                composerConfig: composerConfig,
                outboxEntries: outboxEntries,
                isStreamingActive: true,
                runState: existing.runState
            )
        )
        return ""
    }

    func commitStreamingMessageToLoadedState(
        messageID: String?,
        text: String,
        clearAllStreamingFlags: Bool
    ) {
        guard case .loaded(let existing) = loadState else { return }
        let updatedMessages = existing.messages.map { msg -> ThreadMessageItem in
            if let messageID, msg.id == messageID {
                let finalBody = text.isEmpty ? msg.body : text
                return msg.replacing(body: finalBody, isStreaming: false)
            }
            if clearAllStreamingFlags && msg.isStreaming {
                return msg.replacing(isStreaming: false)
            }
            return msg
        }
        // Prime shared block cache with canonical parse once at turn completion (zero stale-block poisoning).
        if !text.isEmpty {
            let canonicalBlocks = MarkdownBlockParser.parse(text)
            MarkdownBlockParser.primeCache(source: text, blocks: canonicalBlocks)
        }
        let stillStreaming = clearAllStreamingFlags
            ? false
            : updatedMessages.contains(where: \.isStreaming)
        loadState = .loaded(
            existing.replacing(
                messages: updatedMessages,
                activeModelLabel: existing.activeModelLabel,
                composerConfig: composerConfig,
                outboxEntries: outboxEntries,
                isStreamingActive: stillStreaming,
                // The run state stays until the host reports it; the view model keeps the same one.
                runState: existing.runState
            )
        )
    }

    /// `requestedAt` is the `beginSnapshotRequest()` number taken when the fetch started; 0 means older than any queue.
    func applyLoadedDetail(_ detail: ThreadDetailSnapshot, requestedAt: UInt64 = 0) {
        feedUpdateGeneration &+= 1
        // Preserve already-loaded local preview image bytes across server refreshes so newly sent photos
        // never flicker to a spinner or "Image unavailable" when the server echo omits inline bytes.
        var existingPreviewsByAttachmentID: [String: Data] = [:]
        if case .loaded(let current) = loadState {
            for msg in current.messages {
                for att in msg.attachments where att.localPreviewData != nil {
                    existingPreviewsByAttachmentID[att.id] = att.localPreviewData
                }
            }
        }
        for confirmed in recentlyConfirmedMessages {
            for att in confirmed.attachments where att.localPreviewData != nil {
                existingPreviewsByAttachmentID[att.id] = att.localPreviewData
            }
        }
        var merged = Self.deduplicatedMessages(detail.messages).map { message in
            Self.preservingLocalPreviews(in: message, previewsByAttachmentID: existingPreviewsByAttachmentID)
        }
        // Drop confirmed entries that the server snapshot now contains; retain any not yet visible in a stale load.
        let serverIDs = Set(merged.map(\.id))
        recentlyConfirmedMessages.removeAll { serverIDs.contains($0.id) }
        for confirmed in recentlyConfirmedMessages where !merged.contains(where: { $0.id == confirmed.id }) {
            merged.append(confirmed)
        }
        for pending in pendingOptimisticMessages where !merged.contains(where: { $0.id == pending.id }) {
            merged.append(pending)
        }
        // Entries queued in this process stay until a snapshot lists them, so a refresh read before the queue
        // cannot drop one (and release its attachment pin).
        // Outbox snapshots apply in request order: one requested before the newest applied snapshot keeps the current
        // outbox. A snapshot requested after an entry was queued is authoritative for it; an older one merges it back.
        let mergedOutbox: [OutboxMessageEntry]
        if requestedAt >= lastAppliedOutboxRequest {
            lastAppliedOutboxRequest = requestedAt
            locallyQueuedOutboxEntries.removeAll { requestedAt > $0.queuedAfter }
            let serverOutboxIDs = Set(detail.outboxEntries.map(\.id))
            mergedOutbox = detail.outboxEntries
                + locallyQueuedOutboxEntries.map(\.entry).filter { !serverOutboxIDs.contains($0.id) }
        } else {
            mergedOutbox = outboxEntries
        }
        let normalizedDetail = detail.replacing(
            messages: merged,
            activeModelLabel: detail.activeModelLabel,
            composerConfig: detail.composerConfig,
            outboxEntries: mergedOutbox,
            isStreamingActive: detail.isStreamingActive,
            runState: detail.runState
        )
        loadState = .loaded(normalizedDetail)
        releaseResolvedDecisions()
        composerConfig = detail.composerConfig
        confirmedComposerConfig = detail.composerConfig
        outboxEntries = mergedOutbox
        runState = detail.runState
        liveReconnectStartedAt = ComposerConnectionNotice.liveReconnectStart(
            previous: hasAppliedDetail ? connection.phase : nil,
            next: detail.connection.phase,
            previousStart: liveReconnectStartedAt,
            now: Date()
        )
        connection = detail.connection
        hasAppliedDetail = true
        if let streaming = merged.last(where: \.isStreaming) {
            if streamingTail.messageID != streaming.id || streamingTail.text.count < streaming.body.count {
                streamingTail.reset(messageID: streaming.id, initialText: streaming.body)
            }
        } else {
            streamingTail.reset(messageID: nil, initialText: "")
            activeDeltaItemID = nil
        }
    }

    func upsertMessage(_ message: ThreadMessageItem, countAsUnread: Bool = true) {
        guard case .loaded(let existing) = loadState else { return }
        var nextMessages = existing.messages
        if let existingIdx = nextMessages.firstIndex(where: { $0.id == message.id }) {
            nextMessages[existingIdx] = message
        } else {
            nextMessages.append(message)
        }
        let updated = existing.replacing(
            messages: nextMessages,
            activeModelLabel: composerConfig.modelLabel,
            composerConfig: composerConfig,
            outboxEntries: outboxEntries,
            isStreamingActive: existing.isStreamingActive,
            runState: existing.runState
        )
        loadState = .loaded(updated)
        if countAsUnread, !scrollState.isPinnedToBottom, detachedCountedMessageIDs.insert(message.id).inserted {
            scrollState.unreadWhileDetachedCount += 1
        }
    }

    func replaceOptimisticMessage(optimisticID: String, with confirmed: ThreadMessageItem) {
        guard case .loaded(let existing) = loadState else { return }
        var nextMessages = existing.messages
        nextMessages.removeAll { $0.id == confirmed.id && $0.id != optimisticID }
        if let idx = nextMessages.firstIndex(where: { $0.id == optimisticID }) {
            nextMessages[idx] = confirmed
        } else {
            nextMessages.append(confirmed)
        }
        if detachedCountedMessageIDs.remove(optimisticID) != nil {
            detachedCountedMessageIDs.insert(confirmed.id)
        }
        loadState = .loaded(
            existing.replacing(
                messages: nextMessages,
                activeModelLabel: composerConfig.modelLabel,
                composerConfig: composerConfig,
                outboxEntries: outboxEntries,
                isStreamingActive: runState.phase == .running || existing.isStreamingActive,
                runState: runState
            )
        )
    }

    func removeMessage(id: String) {
        if detachedCountedMessageIDs.remove(id) != nil {
            scrollState.unreadWhileDetachedCount = max(0, scrollState.unreadWhileDetachedCount - 1)
        }
        guard case .loaded(let existing) = loadState else { return }
        let nextMessages = existing.messages.filter { $0.id != id }
        loadState = .loaded(
            existing.replacing(
                messages: nextMessages,
                activeModelLabel: existing.activeModelLabel,
                composerConfig: composerConfig,
                outboxEntries: outboxEntries,
                isStreamingActive: existing.isStreamingActive,
                runState: existing.runState
            )
        )
    }

    static func preservingLocalPreviews(
        in message: ThreadMessageItem,
        previewsByAttachmentID: [String: Data]
    ) -> ThreadMessageItem {
        guard !previewsByAttachmentID.isEmpty, !message.attachments.isEmpty else { return message }
        var changed = false
        let nextAttachments = message.attachments.map { att -> ThreadMessageAttachment in
            guard att.kind == .image, att.localPreviewData == nil,
                  let preview = previewsByAttachmentID[att.id] else {
                return att
            }
            changed = true
            return ThreadMessageAttachment(
                id: att.id,
                kind: att.kind,
                name: att.name,
                mimeType: att.mimeType,
                sizeBytes: att.sizeBytes,
                source: att.source,
                localPreviewData: preview
            )
        }
        guard changed else { return message }
        return ThreadMessageItem(
            id: message.id,
            role: message.role,
            authorLabel: message.authorLabel,
            body: message.body,
            timestampLabel: message.timestampLabel,
            isStreaming: message.isStreaming,
            createdAt: message.createdAt,
            updatedAt: message.updatedAt,
            localTime: message.localTime,
            toolCalls: message.toolCalls,
            diffPreview: message.diffPreview,
            inlineApproval: message.inlineApproval,
            askRequest: message.askRequest,
            attachments: nextAttachments,
            inlineAttachmentIDs: message.inlineAttachmentIDs
        )
    }

    static func deduplicatedMessages(_ items: [ThreadMessageItem]) -> [ThreadMessageItem] {
        var indexByID: [String: Int] = [:]
        var result: [ThreadMessageItem] = []
        result.reserveCapacity(items.count)
        for item in items {
            if let existingIndex = indexByID[item.id] {
                result[existingIndex] = item
            } else {
                indexByID[item.id] = result.count
                result.append(item)
            }
        }
        return result
    }

    func restoreFailedDraft(
        rawDraft: String,
        attachments: [ComposerAttachmentItem],
        error: any Error
    ) {
        sendErrorMessage = error.localizedDescription
        // Text and attachments come back as one save: restoring the text alone would save a draft without the
        // attachments and prune their saved copies.
        isRestoringDraft = true
        defer {
            isRestoringDraft = false
            persistDraft()
        }
        if draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            draftText = rawDraft
        } else {
            draftText = "\(rawDraft)\n\(draftText)"
        }
        if stagedAttachments.isEmpty {
            stagedAttachments = attachments
        } else {
            for att in attachments where !stagedAttachments.contains(where: { $0.id == att.id }) {
                stagedAttachments.insert(att, at: 0)
            }
        }
    }
}

/// An outbox entry this process queued, kept until a snapshot requested after the queue reports the outbox.
struct LocallyQueuedOutboxEntry: Sendable, Equatable {
    let entry: OutboxMessageEntry
    let queuedAfter: UInt64
}

extension ThreadDetailViewModel {
    func beginSnapshotRequest() -> UInt64 {
        snapshotRequestCounter &+= 1
        return snapshotRequestCounter
    }
}
