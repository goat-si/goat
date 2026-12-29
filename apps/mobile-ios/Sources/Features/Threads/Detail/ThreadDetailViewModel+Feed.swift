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
            resetStreamingTail(messageID: messageID, initialText: existingBody + chunk)
        } else {
            appendStreamingTailChunk(chunk)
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
        if offsetUTF16 == 0 { streamResync = nil }
        if let itemID, itemID != activeDeltaItemID {
            activeDeltaItemID = itemID
            noteStreamShown(itemID: itemID)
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
            let existingUTF16 = isNewItem ? UInt64(0) : UInt64(existingBody.utf16.count)
            if let offsetUTF16, offsetUTF16 > existingUTF16 { _ = asksForWholeStream(itemID) }
            if offsetUTF16 == 0 || isNewItem || existingBody.isEmpty {
                resetStreamingTail(messageID: rowID, initialText: text)
            } else {
                let spliced = Self.spliceUTF16(existing: existingBody, offset: offsetUTF16, incoming: text)
                resetStreamingTail(messageID: rowID, initialText: spliced.text, knownUTF16Count: spliced.utf16Count)
            }
        } else if offsetUTF16 == 0 || isNewItem {
            if let offsetUTF16, offsetUTF16 > 0 { _ = asksForWholeStream(itemID) }
            resetStreamingTail(messageID: rowID, initialText: text)
        } else if let offsetUTF16 {
            let currentUTF16 = currentStreamingTailUTF16Count()
            if offsetUTF16 == currentUTF16 {
                appendStreamingTailChunk(text)
            } else if offsetUTF16 < currentUTF16 {
                let spliced = Self.spliceUTF16(existing: streamingTail.text, offset: offsetUTF16, incoming: text)
                resetStreamingTail(messageID: rowID, initialText: spliced.text, knownUTF16Count: spliced.utf16Count)
            } else if asksForWholeStream(itemID) {
                // A piece is missing. The machine sends the text again from its start, so nothing goes behind the hole.
            } else {
                // Nobody to ask: append what arrived and reconcile from read_page.
                appendStreamingTailChunk(text)
                requestLiveRefresh(debounceMs: 100, urgent: false)
            }
        } else {
            appendStreamingTailChunk(text)
        }

        if !scrollState.isPinnedToBottom, detachedCountedMessageIDs.insert(rowID).inserted {
            scrollState.unreadWhileDetachedCount += 1
        }
    }

    /// Asks once per gap, and again when no answer came for a while. False when the text cannot be asked for.
    private func asksForWholeStream(_ itemID: String?) -> Bool {
        guard let itemID, !itemID.isEmpty else { return false }
        if let asked = streamResync, asked.itemID == itemID, ContinuousClock.now - asked.at < .seconds(3) { return true }
        guard Self.readyLiveClient(client)?.resyncStream(threadID: threadID, machineID: machineID, itemID: itemID) == true else { return false }
        streamResync = (itemID, .now)
        return true
    }

    private static func spliceUTF16(existing: String, offset: UInt64?, incoming: String) -> (text: String, utf16Count: UInt64) {
        let incomingUTF16 = UInt64(incoming.utf16.count)
        guard let offset else { return (existing + incoming, UInt64(existing.utf16.count) + incomingUTF16) }
        if offset == 0 || existing.isEmpty { return (incoming, incomingUTF16) }
        let utf16 = existing.utf16
        var clampedOffset = min(Int(clamping: offset), utf16.count)
        var utf16Index = utf16.index(utf16.startIndex, offsetBy: clampedOffset)
        while clampedOffset > 0, utf16Index.samePosition(in: existing) == nil {
            clampedOffset -= 1
            utf16Index = utf16.index(utf16.startIndex, offsetBy: clampedOffset)
        }
        guard let stringIndex = utf16Index.samePosition(in: existing) else {
            return (incoming, incomingUTF16)
        }
        return (String(existing[..<stringIndex]) + incoming, UInt64(clampedOffset) + incomingUTF16)
    }

    public func finalizeStreamingTail() {
        let activeID = streamingTail.messageID
        let tailText = streamingTail.text
        if !tailText.isEmpty {
            // The only parse of the finished reply. It fills the document cache the settled row reads, and it stays on the
            // main actor because that row is drawn in the next frame and would otherwise parse the text a second time.
            _ = streamingTail.finish()
        }

        commitStreamingMessageToLoadedState(
            messageID: activeID,
            text: tailText,
            clearAllStreamingFlags: true
        )
        resetStreamingTail(messageID: nil, initialText: "")
        activeDeltaItemID = nil
    }

    public func updateScrollPinnedToBottom(_ isPinned: Bool) {
        if scrollState.isPinnedToBottom != isPinned {
            scrollState.isPinnedToBottom = isPinned
        }
        if isPinned {
            if scrollState.unreadWhileDetachedCount != 0 {
                scrollState.unreadWhileDetachedCount = 0
            }
            if !detachedCountedMessageIDs.isEmpty {
                detachedCountedMessageIDs.removeAll()
            }
        }
    }

    /// What Latest reads, from the feed's measured layout: at the end when the content fits, when the end is in view, or while
    /// the feed follows the end (RN shows the button only when the reader is away from the end, `ThreadFeed.tsx:855-856`).
    public func updateFeedEnd(contentFits: Bool, nearEnd: Bool, following: Bool) {
        let pinned = contentFits || nearEnd || following
        let needsUnreadClear = pinned && (scrollState.unreadWhileDetachedCount > 0 || !detachedCountedMessageIDs.isEmpty)
        guard pinned != scrollState.isPinnedToBottom || needsUnreadClear else { return }
        updateScrollPinnedToBottom(pinned)
        // Away from the end nothing may leave the thread, also before the reader loaded an older page.
        holdHistory()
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
    public func markFindReveal(_ match: ConversationFindMatch? = nil) {
        scrollState.findMatch = match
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

    func recordSentAttachmentPreviews(from message: ThreadMessageItem) {
        for att in message.attachments {
            guard att.kind == .image, let data = att.localPreviewData, !data.isEmpty else { continue }
            storeSentAttachmentPreview(id: att.id, name: att.name, sizeBytes: att.sizeBytes, data: data)
            // Warm `GoatImageCache` off the main thread so newly sent photo bubbles render without decode pop.
            let maxDim = ThreadMessageAttachmentsView.attachmentMaxPixelDimension
            let key = GoatImageCache.dataCacheKey(for: data, maxPixelDimension: maxDim)
            if GoatImageCache.shared.cachedImage(forKey: key) == nil,
               GoatImageCache.hasValidImageHeader(in: data) {
                Task.detached(priority: .userInitiated) {
                    _ = await GoatImageCache.shared.decode(data: data, key: key, maxPixelDimension: maxDim)
                }
            }
        }
    }

    func storeSentAttachmentPreview(id: String, name: String, sizeBytes: Int, data: Data) {
        guard !id.isEmpty, !data.isEmpty, data.count <= Self.maxSentAttachmentPreviewTotalBytes else { return }
        if let existing = sentAttachmentPreviewByID.removeValue(forKey: id) {
            sentAttachmentPreviewTotalBytes = max(0, sentAttachmentPreviewTotalBytes - existing.count)
            sentAttachmentPreviewOrder.removeAll { $0 == id }
        }
        sentAttachmentPreviewByID[id] = data
        sentAttachmentPreviewOrder.append(id)
        sentAttachmentPreviewTotalBytes += data.count
        if !name.isEmpty, sizeBytes > 0 {
            sentAttachmentPreviewByFingerprint[AttachmentPreviewFingerprint(name: name, sizeBytes: sizeBytes)] = data
        }
        while sentAttachmentPreviewOrder.count > Self.maxSentAttachmentPreviewEntries
            || sentAttachmentPreviewTotalBytes > Self.maxSentAttachmentPreviewTotalBytes
        {
            guard let evictedID = sentAttachmentPreviewOrder.first else { break }
            sentAttachmentPreviewOrder.removeFirst()
            if let removed = sentAttachmentPreviewByID.removeValue(forKey: evictedID) {
                sentAttachmentPreviewTotalBytes = max(0, sentAttachmentPreviewTotalBytes - removed.count)
            }
        }
        if sentAttachmentPreviewByFingerprint.count > Self.maxSentAttachmentPreviewEntries * 2 {
            let liveBytes = Set(sentAttachmentPreviewByID.values)
            sentAttachmentPreviewByFingerprint = sentAttachmentPreviewByFingerprint.filter { liveBytes.contains($0.value) }
        }
    }

    /// `requestedAt` is the `beginSnapshotRequest()` number taken when the fetch started; 0 means older than any queue.
    func applyLoadedDetail(_ detail: ThreadDetailSnapshot, requestedAt: UInt64 = 0) {
        feedUpdateGeneration &+= 1
        restoreWaitingPlanAnswers(outbox: detail.outboxEntries)
        // Preserve already-loaded local preview image bytes across server refreshes so newly sent photos
        // never flicker to a spinner or "Image unavailable" when the server echo omits inline bytes
        // or rewrites remote-forwarded attachment IDs (`remote_attachments::forward`).
        var existingPreviewsByAttachmentID = sentAttachmentPreviewByID
        var existingPreviewsByFingerprint = sentAttachmentPreviewByFingerprint
        func collectPreviews(from msg: ThreadMessageItem) {
            for att in msg.attachments {
                guard att.kind == .image, let data = att.localPreviewData, !data.isEmpty else { continue }
                existingPreviewsByAttachmentID[att.id] = data
                if !att.name.isEmpty, att.sizeBytes > 0 {
                    existingPreviewsByFingerprint[AttachmentPreviewFingerprint(name: att.name, sizeBytes: att.sizeBytes)] = data
                }
            }
        }
        if case .loaded(let current) = loadState {
            for msg in current.messages { collectPreviews(from: msg) }
            if let currentFeed = current.feed {
                for entry in currentFeed.entries {
                    if case .message(let feedMsg) = entry { collectPreviews(from: feedMsg.item) }
                }
            }
        }
        for confirmed in recentlyConfirmedMessages { collectPreviews(from: confirmed) }
        for incoming in detail.messages { collectPreviews(from: incoming) }

        var merged = Self.deduplicatedMessages(detail.messages).map { message -> ThreadMessageItem in
            var hydrated = Self.preservingLocalPreviews(
                in: message,
                previewsByAttachmentID: existingPreviewsByAttachmentID,
                previewsByFingerprint: existingPreviewsByFingerprint
            )
            if let plan = hydrated.proposedPlan,
               let localStatus = settledProposedPlanStatusByID[plan.planID],
               plan.status == .pending {
                hydrated = hydrated.replacing(proposedPlan: plan.withStatus(localStatus))
            }
            if let usage = hydrated.usageLimitRecovery,
               dismissedUsageLimitIDs.contains(usage.id),
               usage.isPending {
                hydrated = hydrated.replacing(usageLimitRecovery: usage.resolved("Dismissed"))
            }
            if let handoff = hydrated.humanHandoff {
                if !handoff.isPending {
                    openedHumanHandoffIDs.remove(handoff.decisionID)
                } else if handoff.state == .pending, openedHumanHandoffIDs.contains(handoff.decisionID) {
                    hydrated = hydrated.replacing(humanHandoff: handoff.withState(.opened))
                }
            }
            // Cache any newly matched server attachment IDs (e.g. remote-forwarded `att_*` IDs) so
            // subsequent refreshes hit O(1) by ID even after `recentlyConfirmedMessages` is pruned.
            if hydrated.role == .user {
                hydrated = sentMessages.adopting(hydrated)
                recordSentAttachmentPreviews(from: hydrated)
            }
            return hydrated
        }
        settleEchoedMessages(in: merged)
        // Drop confirmed entries that the server snapshot now contains; retain any not yet visible in a stale load.
        let serverIDs = Set(merged.map(\.id))
        let echoed = Set(merged.compactMap(\.clientRequestID))
        recentlyConfirmedMessages.removeAll { serverIDs.contains($0.id) || $0.clientRequestID.map(echoed.contains) == true }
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
        let hydratedFeed = Self.preservingLocalPreviews(
            inFeed: detail.feed,
            previewsByAttachmentID: sentAttachmentPreviewByID.merging(existingPreviewsByAttachmentID) { current, _ in current },
            previewsByFingerprint: existingPreviewsByFingerprint
        )
        let detailWithFeed: ThreadDetailSnapshot
        if hydratedFeed != detail.feed {
            detailWithFeed = ThreadDetailSnapshot(
                summary: detail.summary,
                messages: detail.messages,
                activeModelLabel: detail.activeModelLabel,
                composerConfig: detail.composerConfig,
                availableModels: detail.availableModels,
                autocompleteItems: detail.autocompleteItems,
                outboxEntries: detail.outboxEntries,
                isStreamingActive: detail.isStreamingActive,
                isMachineOffline: detail.isMachineOffline,
                runState: detail.runState,
                connection: detail.connection,
                pendingApprovalSupportsFeedback: detail.pendingApprovalSupportsFeedback,
                attachmentCapabilities: detail.attachmentCapabilities,
                providerSlashCommands: detail.providerSlashCommands,
                sideChatAllowed: detail.sideChatAllowed,
                feed: hydratedFeed,
                workspaceRoot: detail.workspaceRoot,
                hasMoreHistory: detail.hasMoreHistory,
                oldestHistorySeq: detail.oldestHistorySeq,
                hostQueuedInputs: detail.hostQueuedInputs,
                hostQueueRevision: detail.hostQueueRevision,
                heldNativeTurnID: detail.heldNativeTurnID,
                openResendRequests: detail.openResendRequests
            )
        } else {
            detailWithFeed = detail
        }
        let shouldAdoptServerConfig = activeConfigWriteCount == 0
            && (lastConfigWriteSnapshotMark == 0 || requestedAt > lastConfigWriteSnapshotMark)
        let effectiveComposerConfig = shouldAdoptServerConfig ? detail.composerConfig : composerConfig
        let effectiveModelLabel = shouldAdoptServerConfig ? detail.activeModelLabel : composerConfig.modelLabel
        let normalizedDetail = detailWithFeed.replacing(
            messages: merged,
            activeModelLabel: effectiveModelLabel,
            composerConfig: effectiveComposerConfig,
            outboxEntries: mergedOutbox,
            isStreamingActive: detail.isStreamingActive,
            runState: detail.runState
        )
        loadState = .loaded(normalizedDetail)
        releaseResolvedDecisions()
        if shouldAdoptServerConfig {
            composerConfig = detail.composerConfig
            confirmedComposerConfig = detail.composerConfig
        }
        outboxEntries = mergedOutbox
        hostQueuedInputs = detail.hostQueuedInputs
        queueRevision = detail.hostQueueRevision
        heldNativeTurnID = detail.heldNativeTurnID
        openResendRequests = detail.openResendRequests.filter { !resolvedResendRequestIDs.contains($0.requestID) }
        if let editing = editingQueuedEntry {
            let stillExists = mergedOutbox.contains(where: { $0.id == editing.id })
                || detail.hostQueuedInputs.contains(where: { $0.inputID == editing.id })
            if !stillExists {
                editingQueuedEntry = nil
                let stashed = stashedDraftBeforeQueuedEdit
                stashedDraftBeforeQueuedEdit = nil
                if draftText == queuedEditText(editing.quotedText.body) {
                    draftText = stashed ?? ""
                }
            }
        }
        runState = detail.runState
        applyTurnControl()
        liveReconnectStartedAt = ComposerConnectionNotice.liveReconnectStart(
            previous: hasAppliedDetail ? connection.phase : nil,
            next: detail.connection.phase,
            previousStart: liveReconnectStartedAt,
            now: Date()
        )
        connection = detail.connection
        hasAppliedDetail = true
        syncActionableProposedPlanBridge()
        if let streaming = merged.last(where: \.isStreaming) {
            if streamingTail.messageID != streaming.id || streamingTail.text.utf8.count < streaming.body.utf8.count {
                resetStreamingTail(messageID: streaming.id, initialText: streaming.body)
            }
        } else {
            resetStreamingTail(messageID: nil, initialText: "")
            activeDeltaItemID = nil
            lastAppliedZeroRevDeltaSignature = nil
            lastAppliedDeltaRevision = 0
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

    /// The host took the message. Its own copy may be in the feed already, from the live log: that one stays where it is.
    func replaceOptimisticMessage(optimisticID: String, with confirmed: ThreadMessageItem) {
        recordSentAttachmentPreviews(from: confirmed)
        guard case .loaded(let existing) = loadState else { return }
        var nextMessages = existing.messages
        let shown: ThreadMessageItem
        if let hostIndex = nextMessages.firstIndex(where: { $0.id != optimisticID && confirmed.isSameSend(as: $0) }) {
            var host = nextMessages[hostIndex]
            if host.attachments.isEmpty { host.attachments = confirmed.attachments }
            if host.sentRowID == nil { host.sentRowID = confirmed.sentRowID }
            shown = Self.preservingLocalPreviews(
                in: host, previewsByAttachmentID: sentAttachmentPreviewByID, previewsByFingerprint: sentAttachmentPreviewByFingerprint
            )
            recordSentAttachmentPreviews(from: shown)
            nextMessages[hostIndex] = shown
            nextMessages.removeAll { $0.id == optimisticID }
        } else {
            shown = confirmed
            if let index = nextMessages.firstIndex(where: { $0.id == optimisticID }) {
                nextMessages[index] = confirmed
            } else {
                nextMessages.append(confirmed)
            }
        }
        if detachedCountedMessageIDs.remove(optimisticID) != nil {
            detachedCountedMessageIDs.insert(shown.id)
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
        previewsByAttachmentID: [String: Data],
        previewsByFingerprint: [AttachmentPreviewFingerprint: Data] = [:]
    ) -> ThreadMessageItem {
        guard (!previewsByAttachmentID.isEmpty || !previewsByFingerprint.isEmpty),
              !message.attachments.isEmpty else { return message }
        var changed = false
        let nextAttachments = message.attachments.map { att -> ThreadMessageAttachment in
            guard att.kind == .image, att.localPreviewData == nil else {
                return att
            }
            let preview = previewsByAttachmentID[att.id]
                ?? (message.role == .user && !att.name.isEmpty && att.sizeBytes > 0
                    ? previewsByFingerprint[AttachmentPreviewFingerprint(name: att.name, sizeBytes: att.sizeBytes)]
                    : nil)
            guard let preview else { return att }
            changed = true
            return att.showing(preview)
        }
        guard changed else { return message }
        var hydrated = message
        hydrated.attachments = nextAttachments
        return hydrated
    }

    static func preservingLocalPreviews(
        inFeed feed: ThreadFeedSource?,
        previewsByAttachmentID: [String: Data],
        previewsByFingerprint: [AttachmentPreviewFingerprint: Data] = [:]
    ) -> ThreadFeedSource? {
        guard let feed, (!previewsByAttachmentID.isEmpty || !previewsByFingerprint.isEmpty) else { return feed }
        var changed = false
        let nextEntries: [ThreadFeedSourceEntry] = feed.entries.map { entry in
            guard case .message(let msg) = entry else { return entry }
            let hydrated = preservingLocalPreviews(
                in: msg.item,
                previewsByAttachmentID: previewsByAttachmentID,
                previewsByFingerprint: previewsByFingerprint
            )
            guard hydrated != msg.item else { return entry }
            changed = true
            return .message(ThreadFeedMessage(
                item: hydrated,
                runID: msg.runID,
                intent: msg.intent,
                phase: msg.phase,
                createdAt: msg.createdAt,
                updatedAt: msg.updatedAt,
                checkpoint: msg.checkpoint,
                artifacts: msg.artifacts,
                attachmentCount: msg.attachmentCount
            ))
        }
        guard changed else { return feed }
        return ThreadFeedSource(
            entries: nextEntries,
            latestRun: feed.latestRun,
            activeWorkStartedAt: feed.activeWorkStartedAt,
            runlessWorkActive: feed.runlessWorkActive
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
        quote: GoatQuotedMessage?,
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
            // Nothing new was written, so the message comes back as it was, with its own quote.
            draftText = rawDraft
            composerQuote = quote
        } else {
            // The newer words keep the quote chosen for them. Another one stays above the words it was sent with.
            let isOther = composerQuote != nil && composerQuote != quote
            draftText = "\(isOther ? quote?.fallbackText(rawDraft) ?? rawDraft : rawDraft)\n\(draftText)"
            if composerQuote == nil { composerQuote = quote }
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

    /// Auto-reloads an offline/uncached or failed thread as soon as host connectivity recovers (Board seq 920 P0).
    public func handleLiveWorkspaceDidChangeNotification() {
        switch loadState {
        case .failed:
            requestLiveRefresh(debounceMs: 150)
        case .loaded(let detail):
            guard detail.isMachineOffline || detail.connection.phase != .connected else { return }
            requestLiveRefresh(debounceMs: 150)
        case .idle, .loading:
            break
        }
    }

    // MARK: - O(1) Streaming Tail UTF-16 Length Tracking

    func resetStreamingTail(messageID: String?, initialText: String, knownUTF16Count: UInt64? = nil) {
        streamingTail.reset(messageID: messageID, initialText: initialText)
        let utf16Count = knownUTF16Count ?? (initialText.isEmpty ? 0 : UInt64(initialText.utf16.count))
        StreamingTailUTF16Tracker.shared.set(
            for: self, messageID: messageID, utf8Count: initialText.utf8.count, utf16Count: utf16Count
        )
    }

    func appendStreamingTailChunk(_ chunk: String) {
        guard !chunk.isEmpty else { return }
        let addedUTF8 = chunk.utf8.count
        let addedUTF16 = UInt64(chunk.utf16.count)
        streamingTail.appendChunk(chunk)
        StreamingTailUTF16Tracker.shared.append(
            for: self,
            messageID: streamingTail.messageID,
            expectedUTF8: streamingTail.text.utf8.count,
            addedUTF8: addedUTF8,
            addedUTF16: addedUTF16,
            fallbackFullUTF16: { UInt64(self.streamingTail.text.utf16.count) }
        )
    }

    func currentStreamingTailUTF16Count() -> UInt64 {
        StreamingTailUTF16Tracker.shared.currentUTF16(
            for: self,
            messageID: streamingTail.messageID,
            utf8Count: streamingTail.text.utf8.count,
            fallbackFullUTF16: { UInt64(self.streamingTail.text.utf16.count) }
        )
    }

    #if DEBUG
    var perfStreamingUTF16FullScanCount: Int {
        StreamingTailUTF16Tracker.shared.fullScanCount(for: self)
    }
    #endif
}

/// Weak-keyed `@MainActor` O(1) UTF-16 length cache for `ThreadDetailViewModel.streamingTail`,
/// validated against Swift's O(1) `String.utf8.count` without retaining `streamingTail.text` (zero CoW copy).
@MainActor
private final class StreamingTailUTF16Tracker {
    static let shared = StreamingTailUTF16Tracker()
    private struct Entry {
        weak var vm: ThreadDetailViewModel?
        var messageID: String?
        var utf8Count: Int
        var utf16Count: UInt64
        var fullScans: Int
    }
    private var entries: [ObjectIdentifier: Entry] = [:]

    func set(for vm: ThreadDetailViewModel, messageID: String?, utf8Count: Int, utf16Count: UInt64) {
        let key = ObjectIdentifier(vm)
        if messageID == nil && utf8Count == 0 {
            entries.removeValue(forKey: key)
            pruneIfNeeded()
            return
        }
        let prevScans = entries[key]?.fullScans ?? 0
        entries[key] = Entry(vm: vm, messageID: messageID, utf8Count: utf8Count, utf16Count: utf16Count, fullScans: prevScans)
        pruneIfNeeded()
    }

    func append(
        for vm: ThreadDetailViewModel, messageID: String?, expectedUTF8: Int,
        addedUTF8: Int, addedUTF16: UInt64, fallbackFullUTF16: () -> UInt64
    ) {
        let key = ObjectIdentifier(vm)
        if var entry = entries[key], entry.vm === vm, entry.messageID == messageID, entry.utf8Count + addedUTF8 == expectedUTF8 {
            entry.utf8Count = expectedUTF8
            entry.utf16Count &+= addedUTF16
            entries[key] = entry
            return
        }
        let full = fallbackFullUTF16()
        let prevScans = entries[key]?.fullScans ?? 0
        entries[key] = Entry(vm: vm, messageID: messageID, utf8Count: expectedUTF8, utf16Count: full, fullScans: prevScans + 1)
    }

    func currentUTF16(
        for vm: ThreadDetailViewModel, messageID: String?, utf8Count: Int, fallbackFullUTF16: () -> UInt64
    ) -> UInt64 {
        let key = ObjectIdentifier(vm)
        if let entry = entries[key], entry.vm === vm, entry.messageID == messageID, entry.utf8Count == utf8Count {
            return entry.utf16Count
        }
        let full = fallbackFullUTF16()
        let prevScans = entries[key]?.fullScans ?? 0
        entries[key] = Entry(vm: vm, messageID: messageID, utf8Count: utf8Count, utf16Count: full, fullScans: prevScans + 1)
        return full
    }

    func fullScanCount(for vm: ThreadDetailViewModel) -> Int {
        entries[ObjectIdentifier(vm)]?.fullScans ?? 0
    }

    private func pruneIfNeeded() {
        guard entries.count > 16 else { return }
        entries = entries.filter { $0.value.vm != nil }
    }
}
