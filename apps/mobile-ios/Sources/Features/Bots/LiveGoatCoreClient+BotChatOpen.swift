import Foundation

/// Opens a bot chat on a slow connection the way a thread opens (`LiveGoatCoreClient+ThreadOpen.swift`): the messages
/// saved on this phone, then a short newest page, then the subscription, whose replay is much larger and shares the socket.
extension LiveGoatCoreClient {
    /// The same key as a thread's page has (`resolveReadPageTarget`), so the chat on screen keeps its lines.
    private func savedPageScope(botEnvironmentID: String, chatID: String) -> String {
        let owner = frames.catalog.transportEnvironmentID(forLocalNodeID: botEnvironmentID) ?? botEnvironmentID
        return HostScopedThreadID.format(environmentID: owner, threadID: chatID)
    }

    /// The bot's own route, which can lead through a Hub that no thread list knows.
    private func readPageTarget(_ target: ConfirmedBotTarget, chatID: String) -> ReadPageTarget {
        ReadPageTarget(
            transportEnvironmentID: target.transportEnvironmentID, logicalEnvironmentID: target.botEnvironmentID, wireThreadID: chatID,
            cacheScopedID: savedPageScope(botEnvironmentID: target.botEnvironmentID, chatID: chatID),
            remoteMachineNodeID: target.remoteMachine?.nodeID, remoteMachineName: target.remoteMachine?.name,
            remoteMachineWire: target.remoteMachine?.wireObject
        )
    }

    /// The page with what the computer has before it. A bot chat does not show the thread it was forked from.
    private func ownWindow(_ page: ThreadParsedPage, scoped: String) -> ThreadParsedPage {
        // The store can have read on since. Then there are more lines before these.
        var hasMore = page.hasMore
        if let place = historyPages.readingPosition(scopedThreadID: scoped) {
            if place.oldestSeq == page.oldestSeq {
                hasMore = place.hasOwnMore
            } else if let held = place.oldestSeq, let own = page.oldestSeq, held < own {
                hasMore = true
            }
        }
        return ThreadParsedPage(
            lines: page.lines, hasMore: hasMore, oldestSeq: page.oldestSeq, newestSeq: page.newestSeq, foldedTurns: page.foldedTurns
        )
    }

    /// The messages this phone has of the chat. No request comes with them: only a page from the computer says which are open.
    public func goatBotSavedChat(botID: String, chatID: String) async -> GoatBotChatSnapshot? {
        // Removing a computer leaves its pages in the store; they must not come back through an old bot.
        guard let environmentID = try? liveBotEnvironmentID(botID: botID), isPairedOrRelayed(environmentID) else { return nil }
        let scoped = savedPageScope(botEnvironmentID: environmentID, chatID: chatID)
        let page = mergeLatestPageParsedWithHistoryCache(scoped: scoped, pageJSON: nil)
        guard !page.lines.isEmpty else { return nil }
        let projected = GoatBotPageProjection.project(
            pageJSON: nil, window: ownWindow(page, scoped: scoped), activeMarkdownOverride: nil, botID: botID, chatID: chatID, canOperate: false,
            peerBot: peerBots(ofBot: botID, environmentID: environmentID)
        )
        guard !projected.rows.isEmpty else { return nil }
        var saved = GoatBotChatSnapshot(
            botID: botID, chatID: chatID, rows: projected.rows,
            hasMoreHistory: projected.hasMoreHistory, oldestSeq: projected.oldestSeq, activityPlacement: projected.activityPlacement,
            lastRunEnd: projected.lastRunEnd
        )
        saved.isWindow = true
        saved.newestSeq = page.newestSeq
        return saved
    }

    private func isPairedOrRelayed(_ environmentID: String) -> Bool {
        let paired = lock.withLock { Array(pairedMachines.keys) }
        return paired.contains(environmentID)
            || paired.contains { frames.botSettings.snapshot(for: $0).poolOwner?.nodeID == environmentID }
    }

    /// The newest page, and the subscription after it. The first page of a chat is short; `chatEvents` asks for the rest. The window
    /// has all lines this phone holds up to it, those the reader scrolled up to included.
    func loadBotPage(
        _ target: ConfirmedBotTarget, chatID: String, feed: LiveBotChatFeed
    ) async throws -> (window: ThreadParsedPage, pageJSON: String?, isGapClosing: Bool, order: UInt64) {
        let environmentID = target.transportEnvironmentID
        let chats = frames.botSettings.botChats
        feed.pageAsked(sharesEarlierRead: chats.beginPageRead(chatID: chatID, environmentID: environmentID))
        defer { chats.endPageRead(chatID: chatID, environmentID: environmentID) }
        let key = Self.threadSubscriptionKey(rawThreadID: chatID, remoteNodeID: target.remoteMachine?.nodeID)
        let isFirst = lock.withLock { subscribedThreadsByEnv[environmentID]?.contains(key) != true }
        let limit = isFirst ? Self.firstPageLimit : ThreadHistoryPageMerger.defaultPageLimit
        if isFirst { threadOpens.holdSubscription(environmentID: environmentID, key: key) }
        defer {
            // Another part of the app may have asked for this chat's updates while the page was on its way.
            if isFirst, threadOpens.releaseSubscription(environmentID: environmentID, key: key) { subscribe(target) }
        }
        var raw: String?
        do {
            raw = try await readBotPage(target, chatID: chatID, limit: limit)
        } catch {
            // Live updates can still arrive when the page did not.
            if !(error is CancellationError), !Task.isCancelled, ThreadOpenFailure(error).kind != .deleted { subscribe(target) }
            throw error
        }
        subscribe(target)
        let read = readPageTarget(target, chatID: chatID), scoped = read.cacheScopedID
        var (page, order) = GoatBotReadOrder.numbered { mergeLatestPageParsedWithHistoryCache(scoped: scoped, pageJSON: raw, requestedLimit: limit) }
        if page.isUndecodable {
            raw = try await readPastUndecodableLines(read, before: UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger), limit: limit)
            (page, order) = GoatBotReadOrder.numbered {
                mergeLatestPageParsedWithHistoryCache(scoped: scoped, pageJSON: raw, requestedLimit: limit)
            }
        }
        var isGapClosing = false
        if historyPages.hasGap(scopedThreadID: scoped), let socketID = lock.withLock({ socketIDByEnv[environmentID] }) {
            let botID = HostScopedThreadID.format(environmentID: target.botEnvironmentID, threadID: target.rawBotID)
            // Many lines are not all read at once. Those the reader had come back when they scroll up.
            if await closesBotGap(botID: botID, chatID: chatID, socketID: socketID) {
                let newest = page
                (page, order) = GoatBotReadOrder.numbered { historyPages.cachedParsedPage(scopedThreadID: scoped) ?? newest }
            } else {
                isGapClosing = true
            }
        }
        // The short page says too little about the turn that runs. The saved lines that reach it say the rest.
        let json = isFirst && page.lines.count > limit ? Self.pageJSON(page, chatID: chatID) ?? raw : raw
        return (ownWindow(page, scoped: scoped), json, isGapClosing, order)
    }

    /// Lines between the newest page and those the reader had are missing.
    func hasBotGap(_ target: ConfirmedBotTarget, chatID: String) -> Bool {
        historyPages.hasGap(scopedThreadID: savedPageScope(botEnvironmentID: target.botEnvironmentID, chatID: chatID))
    }

    /// Reads the lines between the newest page and those the reader had. False while they are on their way. On a slow link they follow
    /// as an update.
    private func closesBotGap(botID: String, chatID: String, socketID: String) async -> Bool {
        let closing = Task {
            guard let target = try? self.confirmedBotTarget(botID, thread: chatID) else { return false }
            return await self.closeGap(self.readPageTarget(target, chatID: chatID), socketID: socketID)
        }
        if await ThreadRefreshRace.finishes(within: threadOpens.timing.gapWait, { _ = await closing.value }) { return true }
        let owner = HostScopedThreadID.environmentID(from: botID) ?? ""
        Task { if await closing.value { self.notifyThreadChanged(environmentID: owner, rawThreadID: chatID) } }
        return false
    }

    /// Reads the lines before "before" and gives back all the phone holds then.
    func loadOlderBotWindow(_ target: ConfirmedBotTarget, chatID: String, before: UInt64, limit: Int) async throws -> ThreadParsedPage {
        let read = readPageTarget(target, chatID: chatID), scoped = read.cacheScopedID
        guard let socketID = lock.withLock({ socketIDByEnv[read.transportEnvironmentID] }) else {
            throw GoatCoreError.environmentOffline(environmentID: read.transportEnvironmentID)
        }
        // From now on nothing trims the chat. Before the request, because a live page meanwhile would move the window away.
        historyPages.beginReadingBack(scopedThreadID: scoped)
        if try await restoreWindow(read, socketID: socketID, downTo: before), let page = historyPages.cachedParsedPage(scopedThreadID: scoped),
           let oldest = page.oldestSeq, oldest < before {
            return ownWindow(page, scoped: scoped)
        }
        let held = historyPages.readingPosition(scopedThreadID: scoped)?.oldestSeq
        let page = try await readPage(read, socketID: socketID, before: max(before, held ?? 0), limit: limit).page
        return ownWindow(page, scoped: scoped)
    }

    /// Whether the chat's page is still the short first one.
    func holdsShortBotPage(_ target: ConfirmedBotTarget, chatID: String) -> Bool {
        let scoped = savedPageScope(botEnvironmentID: target.botEnvironmentID, chatID: chatID)
        guard let page = historyPages.cachedParsedPage(scopedThreadID: scoped) else { return false }
        return page.hasMore && page.lines.count < ThreadHistoryPageMerger.defaultPageLimit
    }

    private func subscribe(_ target: ConfirmedBotTarget) {
        // Registered with the session, so the next socket subscribes again, also for a chat behind a Hub.
        ensureThreadSubscribed(
            environmentID: target.transportEnvironmentID, rawThreadID: target.threadID, remoteMachineWire: target.remoteMachine?.wireObject,
            afterFirstPage: true
        )
    }

    private static func pageJSON(_ page: ThreadParsedPage, chatID: String) -> String? {
        ThreadHistoryPageMerger.encodeMergedPageJSON(
            lines: page.lines, hasMore: page.hasMore, threadID: chatID, foldedTurns: page.foldedTurns,
            inheritedSegments: page.inheritedSegments, inheritedNextCursor: page.inheritedNextCursor, inheritedStatus: page.inheritedStatus
        )
    }

    /// Waits as long as a thread's page does: 30 seconds, or up to 60 while the socket still delivers frames.
    private func readBotPage(_ target: ConfirmedBotTarget, chatID: String, limit: Int) async throws -> String? {
        let environmentID = target.transportEnvironmentID, timing = threadOpens.timing, recovery = connectionRecovery
        let socketID = lock.withLock { socketIDByEnv[environmentID] }
        var params: [String: Any] = [
            "threadId": chatID, "before": UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger), "limit": limit,
        ]
        if let machine = target.remoteMachine?.wireObject { params["machine"] = machine }
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(params)
        // The watch below ends the wait; the request's own limit only has to outlast it.
        let requestLimitMs = UInt64(timing.activePageTimeout.components.seconds) * 1_000 + 5_000
        let stall = watchForStall(environmentID: environmentID)
        defer { stall.cancel() }
        let sync = UUID().uuidString
        beginHostSync(environmentID: environmentID, token: sync)
        defer { endHostSync(environmentID: environmentID, token: sync) }
        return try await withThrowingTaskGroup(of: String?.self) { group in
            defer { group.cancelAll() }
            group.addTask {
                try await self.performCanonicalRPC(
                    environmentID: environmentID, method: "read_page", paramsJSON: paramsJSON, timeoutMs: requestLimitMs
                )
            }
            group.addTask {
                let started = ContinuousClock.now
                try await Task.sleep(for: timing.pageTimeout)
                while ContinuousClock.now - started < timing.activePageTimeout {
                    let window = UInt64(timing.activityWindow.components.seconds) * 1_000_000_000
                    let since = DispatchTime.now().uptimeNanoseconds &- window
                    guard let socketID, recovery.heard(environmentID: environmentID, socketID: socketID, sinceNs: since) else { break }
                    try await Task.sleep(for: timing.poll)
                }
                throw ThreadOpenError.timedOut(seconds: Int((ContinuousClock.now - started).components.seconds))
            }
            return try await group.next() ?? nil
        }
    }
}

extension MobileBotForwarding {
    public func goatBotSavedChat(botID: String, chatID: String) async -> GoatBotChatSnapshot? {
        guard let live = try? await mobileLiveClient(self) else { return nil }
        return await live.goatBotSavedChat(botID: botID, chatID: chatID)
    }
}
