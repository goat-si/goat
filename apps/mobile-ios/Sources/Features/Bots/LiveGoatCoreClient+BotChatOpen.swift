import Foundation

/// Opens a bot chat on a slow connection the way a thread opens (`LiveGoatCoreClient+ThreadOpen.swift`): the messages
/// saved on this phone, then a short newest page, then the subscription, whose replay is much larger and shares the socket.
extension LiveGoatCoreClient {
    private func savedPageScope(botEnvironmentID: String, chatID: String) -> String {
        HostScopedThreadID.format(environmentID: botEnvironmentID, threadID: chatID)
    }

    /// The messages this phone has of the chat. No request comes with them: only a page from the computer says which are open.
    public func goatBotSavedChat(botID: String, chatID: String) async -> GoatBotChatSnapshot? {
        // Removing a computer leaves its pages in the store; they must not come back through an old bot.
        guard let environmentID = try? liveBotEnvironmentID(botID: botID), isPairedOrRelayed(environmentID) else { return nil }
        let page = mergeLatestPageParsedWithHistoryCache(
            scoped: savedPageScope(botEnvironmentID: environmentID, chatID: chatID), pageJSON: nil
        )
        guard !page.lines.isEmpty, let pageJSON = Self.pageJSON(page, chatID: chatID) else { return nil }
        let projected = GoatBotPageProjection.project(
            pageJSON: pageJSON, activeMarkdownOverride: nil, botID: botID, chatID: chatID, canOperate: false,
            peerBot: peerBots(ofBot: botID, environmentID: environmentID)
        )
        guard !projected.rows.isEmpty else { return nil }
        return GoatBotChatSnapshot(
            botID: botID, chatID: chatID, rows: projected.rows,
            hasMoreHistory: projected.hasMoreHistory, oldestSeq: projected.oldestSeq, activityPlacement: projected.activityPlacement,
            lastRunEnd: projected.lastRunEnd
        )
    }

    private func isPairedOrRelayed(_ environmentID: String) -> Bool {
        let paired = lock.withLock { Array(pairedMachines.keys) }
        return paired.contains(environmentID)
            || paired.contains { frames.botSettings.snapshot(for: $0).poolOwner?.nodeID == environmentID }
    }

    /// The newest page, and the subscription after it. The first page of a chat is short; `chatEvents` asks for the rest.
    func loadBotPage(_ target: ConfirmedBotTarget, chatID: String, feed: LiveBotChatFeed) async throws -> String? {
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
        let raw: String?
        do {
            raw = try await readBotPage(target, chatID: chatID, limit: limit)
        } catch {
            // Live updates can still arrive when the page did not.
            if !(error is CancellationError), !Task.isCancelled, ThreadOpenFailure(error).kind != .deleted { subscribe(target) }
            throw error
        }
        subscribe(target)
        let page = mergeLatestPageParsedWithHistoryCache(
            scoped: savedPageScope(botEnvironmentID: target.botEnvironmentID, chatID: chatID), pageJSON: raw, requestedLimit: limit
        )
        // The saved lines that reach the short page stay on screen above it.
        guard isFirst, page.lines.count > limit else { return raw }
        return Self.pageJSON(page, chatID: chatID) ?? raw
    }

    /// The lines this phone has of the chat, older ones than the newest page included.
    func savedBotLines(_ target: ConfirmedBotTarget, chatID: String) -> [[String: Any]] {
        historyPages.cachedParsedPage(scopedThreadID: savedPageScope(botEnvironmentID: target.botEnvironmentID, chatID: chatID))?.lines ?? []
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
