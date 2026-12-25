import Foundation

extension GoatBotFullViewModel {
    /// Reconciles an incoming `.snapshot` against currently displayed rows so live thinking/streaming
    /// refreshes NEVER blank the viewport, drop earlier loaded pages, or oscillate active streaming row IDs:
    /// 1. Transient empty snapshot while `hasMoreHistory || turnRunning` preserves existing non-empty rows
    ///    (e.g. 100+ tool/reasoning lines pushed visible messages past the latest `read_page` window).
    /// 2. Preserves non-overlapping older rows whenever `hasLoadedOlderPages || hasMoreHistory`.
    /// 3. Preserves active delta streaming row identity (`id` + `createdAt`) when a coalesced snapshot
    ///    emits synthetic `"streaming-tail"` or lags slightly behind the live delta stream.
    static func reconcileSnapshotRows(
        existing: [GoatBotChatRow],
        incoming: [GoatBotChatRow],
        hasMoreHistory: Bool,
        turnRunning: Bool,
        hasLoadedOlderPages: Bool,
        baselineCounts: [String: Int],
        sentAfter: [String: UInt64] = [:],
        keepsSent: Bool = false
    ) -> [GoatBotChatRow] {
        // A result once recognized stays one: the page can have moved past the report that explained it.
        let results = Dictionary(existing.filter { $0.workResult != nil }.map { ($0.id, $0) }, uniquingKeysWith: { $1 })
        var reconciledLatest = reconcileOptimisticRows(
            existing: existing,
            incoming: results.isEmpty ? incoming : incoming.map { $0.workResult == nil ? results[$0.id] ?? $0 : $0 },
            baselineCounts: baselineCounts,
            sentAfter: sentAfter,
            keepsSent: keepsSent
        )

        // Never wipe a populated chat to empty when the latest page only held tool/reasoning/system lines
        // during a live turn or paginated history.
        if reconciledLatest.isEmpty, !existing.isEmpty, (hasMoreHistory || turnRunning) {
            return existing
        }

        // Preserve active live streaming row identity across coalesced snapshots while a turn is running.
        if turnRunning,
           let activeExisting = existing.last(where: { $0.kind == .bot && $0.isStreaming }) {
            let trimmedExisting = activeExisting.text.trimmingCharacters(in: .whitespacesAndNewlines)
            if let syntheticIdx = reconciledLatest.lastIndex(where: { $0.id == "streaming-tail" && $0.kind == .bot }) {
                let incomingText = reconciledLatest[syntheticIdx].text
                let effectiveText = incomingText.utf16.count >= activeExisting.text.utf16.count
                    ? incomingText
                    : activeExisting.text
                reconciledLatest[syntheticIdx] = GoatBotChatRow(
                    id: activeExisting.id,
                    kind: .bot,
                    text: effectiveText,
                    createdAt: activeExisting.createdAt,
                    isStreaming: true,
                    isProactive: activeExisting.isProactive,
                    isFailure: activeExisting.isFailure,
                    delivery: activeExisting.delivery
                )
            } else if !reconciledLatest.contains(where: { $0.id == activeExisting.id }) {
                let alreadySettled = !trimmedExisting.isEmpty && reconciledLatest.contains(where: {
                    $0.kind == .bot && $0.text.trimmingCharacters(in: .whitespacesAndNewlines) == trimmedExisting
                })
                if !alreadySettled {
                    reconciledLatest.append(activeExisting)
                }
            }
        }

        // Preserve already-loaded earlier history rows when a sliding page window advances past them
        // (including when 100+ tool/reasoning lines push earlier rows past `read_page` and only a
        // synthetic `"streaming-tail"` or optimistic `"local-*"` row appears in `reconciledLatest`).
        let latestWindowStart = reconciledLatest.first(where: {
            $0.id != "streaming-tail" && !($0.kind == .user && $0.id.hasPrefix("local-"))
        })?.createdAt
        let incomingHasOnlyTransientRows = latestWindowStart == nil
        if (hasLoadedOlderPages || hasMoreHistory || (turnRunning && incomingHasOnlyTransientRows)),
           !existing.isEmpty,
           !reconciledLatest.isEmpty {
            let latestIDs = Set(reconciledLatest.map(\.id))
            let stableExisting = existing.filter {
                $0.id != "streaming-tail" && !($0.kind == .user && $0.id.hasPrefix("local-"))
            }
            let firstOverlapIndex = stableExisting.firstIndex(where: { latestIDs.contains($0.id) })
            let olderPrefixCandidates: ArraySlice<GoatBotChatRow>
            if let firstOverlapIndex {
                olderPrefixCandidates = stableExisting[..<firstOverlapIndex]
            } else if let latestWindowStart {
                olderPrefixCandidates = ArraySlice(stableExisting.filter { !(latestWindowStart < $0.createdAt) })
            } else {
                // `reconciledLatest` holds only `"streaming-tail"` and/or `"local-*"` rows: keep all prior rows.
                olderPrefixCandidates = stableExisting[...]
            }
            let preservedOlder = olderPrefixCandidates.filter { !latestIDs.contains($0.id) }
            if !preservedOlder.isEmpty {
                return preservedOlder + reconciledLatest
            }
        }
        return reconciledLatest
    }

    // MARK: - Streaming & Feed operations

    func subscribe(generation captured: Int) {
        guard let bot, let chatID else { return }
        streamTask?.cancel()
        streamEpoch += 1
        let epoch = streamEpoch
        let stream = service.chatEvents(botID: canonicalServiceBotID(for: bot), chatID: chatID)
        streamTask = Task { [weak self] in
            do {
                for try await event in stream {
                    guard let self, captured == self.generation, epoch == self.streamEpoch, !Task.isCancelled else { return }
                    self.recovery.noteStreamEvent()
                    self.apply(event)
                }
                // The stream has nothing more to say, but the chat is still open.
                guard let self, captured == self.generation, epoch == self.streamEpoch, !Task.isCancelled else { return }
                self.recoverChat(after: GoatBotRosterSyncing(), generation: captured)
            } catch {
                guard let self, captured == self.generation, epoch == self.streamEpoch,
                      !(error is CancellationError), !Task.isCancelled else { return }
                self.showRecoveryBanner(error)
                self.recoverChat(after: error, generation: captured)
            }
        }
    }

    /// A feed operation that does not fit what is held: drop the stream, reload the chat, subscribe again.
    func resync() {
        resyncCount += 1
        streamEpoch += 1
        streamTask?.cancel()
        streamTask = nil
        let captured = generation
        loadTask?.cancel()
        loadTask = Task { [weak self] in await self?.loadChat(generation: captured) }
    }

    /// Applies one host feed operation (goatBotNativeRowMapper.ts:538-548 / feed reducer exact-end rule).
    func apply(_ event: GoatBotStreamEvent) {
        switch event {
        case .snapshot(let snapshot): apply(snapshot: snapshot)
        case .insertRow(let row):
            if let existingIndex = rowIndexByID[row.id] {
                if row.kind == .bot, row.isStreaming,
                   rows[existingIndex].kind == .bot, rows[existingIndex].isStreaming {
                    if row.text.utf16.count >= rows[existingIndex].text.utf16.count {
                        rows[existingIndex].text = row.text
                        heldUTF16[row.id] = row.text.utf16.count
                        parseMarkdown(rows[existingIndex])
                        refreshFeedRow(at: existingIndex)
                    }
                    return
                }
                resync()
                return
            }
            var next = rows
            if row.kind == .bot && row.isStreaming && row.id != "streaming-tail" {
                next.removeAll { $0.id == "streaming-tail" }
            }
            if row.isBotMessage && !row.isProactive {
                for idx in next.indices.reversed() {
                    if next[idx].kind == .user {
                        if next[idx].delivery == .sent {
                            next[idx].delivery = .read(at: row.createdAt)
                        }
                        break
                    }
                }
            }
            next.append(row)
            replaceRows(next)
        case .appendText(let rowID, let offset, let text):
            guard let index = rowIndexByID[rowID], heldUTF16[rowID] == offset else {
                resync()
                return
            }
            rows[index].text += text
            heldUTF16[rowID, default: 0] += text.utf16.count
            parseMarkdown(rows[index])
            refreshFeedRow(at: index)
        case .replaceText(let rowID, let text):
            guard let index = rowIndexByID[rowID] else {
                resync()
                return
            }
            rows[index].text = text
            heldUTF16[rowID] = text.utf16.count
            parseMarkdown(rows[index])
            refreshFeedRow(at: index)
        case .finishRow(let rowID):
            guard let index = rowIndexByID[rowID] else {
                resync()
                return
            }
            rows[index].isStreaming = false
            parseMarkdown(rows[index])
            refreshFeedRow(at: index)
        case .removeRow(let rowID):
            guard rowIndexByID[rowID] != nil else {
                if rowID == "streaming-tail" { return }
                resync()
                return
            }
            replaceRows(rows.filter { $0.id != rowID })
        case .delivery(let rowID, let delivery):
            guard let index = rowIndexByID[rowID] else {
                resync()
                return
            }
            rows[index].delivery = delivery
            refreshFeedRow(at: index)
        case .approvals(let list):
            approvals = list
            let open = Set(list.map(\.requestID))
            approvalsInFlight = approvalsInFlight.intersection(open)
            closedApprovalIDs = closedApprovalIDs.intersection(open)
            approvalErrors = approvalErrors.filter { open.contains($0.key) }
        case .questions(let list):
            applyQuestions(list)
        case .proposals(let list):
            applyProposals(list)
        case .liveStatus(let phase):
            liveStatus = phase
        case .turnRunning(let running):
            turnRunning = running
            syncRunningProviderState(turnRunning: running, snapshotProviderInstanceID: nil)
            if running {
                let readAt = now()
                for idx in rows.indices.reversed() {
                    if rows[idx].kind == .user {
                        if rows[idx].delivery == .sent {
                            rows[idx].delivery = .read(at: readAt)
                            refreshFeedRow(at: idx)
                        }
                        break
                    }
                }
            } else {
                stopPending = false
            }
        }
    }

    /// True when the first rows were left out. They are read again from the first one that stays.
    @discardableResult
    func replaceRows(_ next: [GoatBotChatRow]) -> Bool {
        let capped: [GoatBotChatRow]
        // What the reader asked for stays, or the way up would end at the limit.
        if !hasLoadedOlderPages, next.count > GoatBotChatSnapshot.maxCachedRows {
            capped = Array(next.suffix(GoatBotChatSnapshot.maxCachedRows))
        } else {
            capped = next
        }
        var isCut = false
        if capped.count < next.count, let first = capped.first(where: { $0.origin.seq != nil })?.origin.seq {
            isCut = true
            if oldestSeq != first { oldestSeq = first }
            if !hasMoreHistory { hasMoreHistory = true }
        }
        // Skip redundant `@Observable` mutations on identical coalesced snapshots so the chat
        // is never invalidated during active thinking/streaming ticks.
        if capped == rows && (capped.isEmpty == feedItems.isEmpty) {
            // A row that was written live gets its place in the log from the page. The rows look the same.
            if zip(capped, rows).contains(where: { $0.origin.seq != $1.origin.seq }) { rows = capped }
            return isCut
        }
        let previous = rows
        let previousIndices = rowIndexByID
        noteSavedReplies(from: previous, to: capped)
        rows = capped
        rowsRevision &+= 1
        rowIndexByID = Dictionary(capped.enumerated().map { ($1.id, $0) }, uniquingKeysWith: { _, latest in latest })
        heldUTF16 = Dictionary(capped.map { ($0.id, $0.text.utf16.count) }, uniquingKeysWith: { _, latest in latest })
        let shown = markdownByRowID.filter { rowIndexByID[$0.key] != nil }, cards = cardReplies.filter { rowIndexByID[$0.key] != nil }
        if shown.count != markdownByRowID.count { markdownByRowID = shown }
        if cards.count != cardReplies.count { cardReplies = cards }
        for row in capped {
            if let old = previousIndices[row.id], previous[old] == row { continue }
            parseMarkdown(row)
        }
        if loadPhase == .loaded {
            if let scope = conversationKey {
                newBelowTracker.sync(rows: capped, scope: scope)
            }
            unreadTracker.recomputeMark(rows: capped)
        }
        lastRenderedUnreadDividerRowID = unreadTracker.dividerRowID
        lastRenderedUnreadCount = unreadTracker.unreadCount
        rebuildFeed()
        if loadPhase == .loaded {
            syncUnreadStateAfterRowChange()
        }
        return isCut
    }

    func rebuildFeed() {
        feedItems = goatBotFeedItems(rows, calendar: clock.calendar)
        chatListItems = goatBotChatListItems(
            rows,
            calendar: clock.calendar,
            unreadFirstRowID: unreadTracker.dividerRowID,
            unreadCount: unreadTracker.unreadCount
        )
        let lastBubbles = goatBotLastBubbleIDs(chatListItems)
        if lastBubbleIDs != lastBubbles { lastBubbleIDs = lastBubbles }
        var index: [String: Int] = [:]
        for (position, item) in feedItems.enumerated() {
            if case .row(let row, _) = item { index[row.id] = position }
        }
        feedIndexByRowID = index
        var listIndex: [String: Int] = [:]
        for (position, item) in chatListItems.enumerated() {
            switch item {
            case .row(let row, _):
                listIndex[row.id] = position
                // One row holds all the messages another bot sent back to back.
                if case .peer(let update) = row.kind { for message in update.messages { listIndex[message.id] = position } }
            case .workResults(let rows, _): for row in rows { listIndex[row.id] = position }
            case .dayStamp, .unreadDivider: break
            }
        }
        chatListIndexByRowID = listIndex
    }

    /// Text and delivery changes keep the feed's structure, so only the one item is rewritten (no regrouping per delta).
    func refreshFeedRow(at rowIndex: Int) {
        let row = rows[rowIndex]
        rowsRevision &+= 1
        // A folded row stands for several messages.
        guard !row.isPeer, let position = feedIndexByRowID[row.id],
              case .row(_, let group) = feedItems[position],
              let listPosition = chatListIndexByRowID[row.id],
              case .row(_, let listGroup) = chatListItems[listPosition] else {
            rebuildFeed()
            return
        }
        feedItems[position] = .row(row, group)
        chatListItems[listPosition] = .row(row, listGroup)
    }

    func parseMarkdown(_ row: GoatBotChatRow) {
        let parts: [GoatBotReplyPart]?
        if row.isStreaming && !row.text.contains("`") && !row.text.contains("~") {
            parts = nil
        } else {
            parts = GoatBotReplyPart.split(row)
        }
        let blocks = row.kind == .bot && parts == nil && !row.isStreaming ? MarkdownBlockParser.parseCached(row.text) : nil
        // Every row on screen reads these two, so a piece of a reply that changes neither must not write them.
        if cardReplies[row.id] != parts { cardReplies[row.id] = parts }
        if markdownByRowID[row.id] != blocks { markdownByRowID[row.id] = blocks }
    }

    static func message(for error: any Error) -> String {
        if let serviceError = error as? GoatBotServiceError { return serviceError.message }
        return translated(error) ?? error.localizedDescription
    }

    /// The client's own sentences stay English in the error, because send failures are sorted by their words. Nil for any
    /// other error.
    static func translated(_ error: any Error) -> String? {
        let locale = GoatL10n.activeLocale
        // The host's own words for a phone are not for the person.
        if GoatBotRefusal.isRefusal(error) { return BotL10n.notPermitted(locale) }
        switch error {
        case GoatCoreError.environmentOffline(let name): return BotL10n.computerOffline(name, locale)
        case GoatCoreError.rpcFailure(BotL10n.botUnavailable(Locale(identifier: "en"))): return BotL10n.botUnavailable(locale)
        case GoatCoreError.rpcFailure(let message) where message.hasPrefix("Permission required to "):
            // English names the action.
            return GoatSupportedLocale.resolve(from: locale) == .en ? message : BotL10n.notPermitted(locale)
        default: return nil
        }
    }
}
