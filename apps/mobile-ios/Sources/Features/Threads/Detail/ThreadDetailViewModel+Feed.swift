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
            if let offsetUTF16, offsetUTF16 > UInt64((isNewItem ? "" : existingBody).utf16.count) { _ = asksForWholeStream(itemID) }
            if offsetUTF16 == 0 || isNewItem || existingBody.isEmpty {
                streamingTail.reset(messageID: rowID, initialText: text)
            } else {
                streamingTail.reset(messageID: rowID, initialText: Self.spliceUTF16(existing: existingBody, offset: offsetUTF16, incoming: text))
            }
        } else if offsetUTF16 == 0 || isNewItem {
            if let offsetUTF16, offsetUTF16 > 0 { _ = asksForWholeStream(itemID) }
            streamingTail.reset(messageID: rowID, initialText: text)
        } else if let offsetUTF16 {
            let currentUTF16 = UInt64(streamingTail.text.utf16.count)
            if offsetUTF16 == currentUTF16 {
                streamingTail.appendChunk(text)
            } else if offsetUTF16 < currentUTF16 {
                let spliced = Self.spliceUTF16(existing: streamingTail.text, offset: offsetUTF16, incoming: text)
                streamingTail.reset(messageID: rowID, initialText: spliced)
            } else if asksForWholeStream(itemID) {
                // A piece is missing. The machine sends the text again from its start, so nothing goes behind the hole.
            } else {
                // Nobody to ask: append what arrived and reconcile from read_page.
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

    /// Asks once per gap, and again when no answer came for a while. False when the text cannot be asked for.
    private func asksForWholeStream(_ itemID: String?) -> Bool {
        guard let itemID, !itemID.isEmpty else { return false }
        if let asked = streamResync, asked.itemID == itemID, ContinuousClock.now - asked.at < .seconds(3) { return true }
        guard Self.readyLiveClient(client)?.resyncStream(threadID: threadID, machineID: machineID, itemID: itemID) == true else { return false }
        streamResync = (itemID, .now)
        return true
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
        if !tailText.isEmpty {
            _ = streamingTail.finish()
        }

        commitStreamingMessageToLoadedState(
            messageID: activeID,
            text: tailText,
            clearAllStreamingFlags: true
        )
        streamingTail.reset(messageID: nil, initialText: "")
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
                recordSentAttachmentPreviews(from: hydrated)
            }
            return hydrated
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
                if draftText == queuedEditText(editing.text) {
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
            if streamingTail.messageID != streaming.id || streamingTail.text.count < streaming.body.count {
                streamingTail.reset(messageID: streaming.id, initialText: streaming.body)
            }
        } else {
            streamingTail.reset(messageID: nil, initialText: "")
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

    func replaceOptimisticMessage(optimisticID: String, with confirmed: ThreadMessageItem) {
        recordSentAttachmentPreviews(from: confirmed)
        guard case .loaded(let existing) = loadState else { return }
        var nextMessages = existing.messages
        let effectiveConfirmed: ThreadMessageItem
        if let existingServer = nextMessages.first(where: { $0.id == confirmed.id && $0.id != optimisticID }),
           !existingServer.attachments.isEmpty
        {
            // A live refresh already delivered the host's authoritative attachment IDs (e.g. remote-forwarded
            // `att_*` IDs); keep the host IDs while hydrating local preview bytes from `confirmed`.
            effectiveConfirmed = Self.preservingLocalPreviews(
                in: existingServer,
                previewsByAttachmentID: sentAttachmentPreviewByID,
                previewsByFingerprint: sentAttachmentPreviewByFingerprint
            )
            recordSentAttachmentPreviews(from: effectiveConfirmed)
        } else {
            effectiveConfirmed = confirmed
        }
        nextMessages.removeAll { $0.id == confirmed.id && $0.id != optimisticID }
        if let idx = nextMessages.firstIndex(where: { $0.id == optimisticID }) {
            nextMessages[idx] = effectiveConfirmed
        } else {
            nextMessages.append(effectiveConfirmed)
        }
        if detachedCountedMessageIDs.remove(optimisticID) != nil {
            detachedCountedMessageIDs.insert(effectiveConfirmed.id)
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
            secretRequest: message.secretRequest,
            humanHandoff: message.humanHandoff,
            usageLimitRecovery: message.usageLimitRecovery,
            proposedPlan: message.proposedPlan,
            attachments: nextAttachments,
            inlineAttachmentIDs: message.inlineAttachmentIDs,
            inputAttribution: message.inputAttribution,
            scheduledTaskId: message.scheduledTaskId, steer: message.steer
        ).sent(byThread: message.senderThreadID)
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
}
