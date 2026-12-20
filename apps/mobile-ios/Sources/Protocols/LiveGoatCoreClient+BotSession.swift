import Foundation

extension LiveGoatCoreClient: GoatBotClientCalls {
    /// RN ensureGoat2Bot resolves the main session from the host's cards snapshot.
    public func goatBotList() async throws -> [GoatBotFullBot] {
        let home = resolveBotSettingsHomeState()
        guard home.resolutionKnown, let env = home.channelsTargetID else { return [] }
        _ = try requireConnectedBotSettingsEnvironment(env)
        let socket = try requireAttachedSocket(for: env)
        let saved = goatBotSelection()
        let profiles = try await fetchRawBotProfiles(environmentID: env)
        try Task.checkCancellation()
        guard try requireAttachedSocket(for: env) == socket, resolveBotSettingsHomeState().channelsTargetID == env,
              saved == goatBotSelection() else { throw CancellationError() }
        let liveThreadsByRawID = Dictionary(
            frames.liveThreads(environmentID: env).map { (HostScopedThreadID.rawThreadID(from: $0.id), $0) },
            uniquingKeysWith: { first, _ in first }
        )
        let hostSupportsChatTabs = frames.catalog.botChatTabsSupported(for: env)
        let bots: [GoatBotFullBot] = profiles.compactMap { profile in
            guard let raw = profile["botId"] as? String, !raw.isEmpty, !raw.contains("::"),
                  let thread = profile["sessionThreadId"] as? String, !thread.isEmpty, !thread.contains("::"),
                  profile["archivedAt"] == nil || profile["archivedAt"] is NSNull else { return nil }
            let name = profile["name"] as? String ?? raw
            let chats = Self.decodeOpenChats(
                profile: profile,
                sessionThreadID: thread,
                botName: name,
                liveThreadsByRawID: liveThreadsByRawID
            )
            let supportsTabs = hostSupportsChatTabs || chats.count > 1
            return GoatBotFullBot(id: HostScopedThreadID.format(environmentID: env, threadID: raw),
                name: name, machineName: home.targets.first { $0.id == env }?.label ?? env,
                machineID: env, isConnected: true, chats: chats,
                chatTabsSupported: supportsTabs, isMain: profile["role"] as? String == "main" || raw == "goat",
                acceptsAttachments: false, maxUploadBytes: nil)
        }
        guard let main = bots.first(where: \.isMain), let thread = main.chats.first?.id else { return bots }
        let snapshot = frames.botSettings.snapshot(for: env)
        if !snapshot.poolBrainSupported {
            let prior = saved.botRef.flatMap { $0.environmentId == env && $0.threadId == thread ? $0 : nil }
            let project = frames.threadCardMetadata(environmentID: env, rawThreadID: thread)?.projectID
                ?? prior?.projectId ?? "goat2-folder:/"
            let ref = SettingsGoatBotRef(environmentId: env, projectId: project, threadId: thread)
            try await MainActor.run {
                guard !Task.isCancelled, saved == goatBotSelection(), resolveBotSettingsHomeState().channelsTargetID == env,
                      try requireAttachedSocket(for: env) == socket else { throw CancellationError() }
                if ref != prior { botPreferences()?.saveGoatBot(ref) }
            }
        }
        return [main] + bots.filter { $0.id != main.id }
    }

    func confirmedBot(_ id: String, thread: String? = nil) throws -> SettingsGoatBotRef {
        let env = try liveBotEnvironmentID(botID: id)
        let raw = HostScopedThreadID.rawThreadID(from: id)
        let state = resolveBotSettingsHomeState()
        guard state.resolutionKnown, state.channelsTargetID == env,
              let json = frames.botSettings.snapshot(for: env).botsByID[raw],
              let profile = LiveGoatCoreClientProjections.parseJSONObject(json),
              profile["archivedAt"] == nil || profile["archivedAt"] is NSNull,
              let current = profile["sessionThreadId"] as? String, !current.isEmpty, !current.contains("::") else {
            throw GoatCoreError.rpcFailure(message: "This bot is no longer available on that computer.")
        }
        let openChatIDs = Self.openChatThreadIDs(profile: profile, sessionThreadID: current)
        let resolvedThread: String
        if let thread {
            guard openChatIDs.contains(thread) else {
                throw GoatCoreError.rpcFailure(message: "This bot is no longer available on that computer.")
            }
            resolvedThread = thread
        } else {
            resolvedThread = current
        }
        _ = try requireConnectedBotSettingsEnvironment(env)
        let saved = goatBotSelection().botRef
        let matching = saved?.environmentId == env && saved?.threadId == resolvedThread
        let project = frames.threadCardMetadata(environmentID: env, rawThreadID: resolvedThread)?.projectID
            ?? (matching ? saved?.projectId : nil) ?? "goat2-folder:/"
        return SettingsGoatBotRef(environmentId: env, projectId: project, threadId: resolvedThread)
    }

    public func goatBotLoadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot {
        let target = try confirmedBot(botID, thread: chatID)
        let scoped = HostScopedThreadID.format(environmentID: target.environmentId, threadID: chatID)
        let detail = try await loadThreadDetail(threadID: scoped, machineID: target.environmentId)
        _ = try confirmedBot(botID, thread: chatID)
        let rows: [GoatBotChatRow] = detail.messages.compactMap { message in
            guard message.role == .user || message.role == .assistant,
                  let date = message.createdAt ?? message.updatedAt else { return nil }
            return GoatBotChatRow(id: message.id, kind: message.role == .user ? .user : .bot,
                text: message.body, createdAt: date, isStreaming: message.isStreaming)
        }
        return GoatBotChatSnapshot(botID: botID, chatID: chatID, rows: rows, turnRunning: detail.isStreamingActive)
    }

    public func goatBotChatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    let env = try confirmedBot(botID, thread: chatID).environmentId
                    let scoped = HostScopedThreadID.format(environmentID: env, threadID: chatID)
                    let changes = NotificationCenter.default.notifications(named: .goatLiveThreadDidChange)
                        .compactMap { $0.userInfo?["threadId"] as? String }
                    for await id in changes where id == scoped {
                        try Task.checkCancellation()
                        continuation.yield(.snapshot(try await goatBotLoadChat(botID: botID, chatID: chatID)))
                    }
                    continuation.finish()
                } catch { continuation.finish(throwing: error) }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    public func goatBotSend(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String) async throws {
        let target = try confirmedBot(botID, thread: chatID)
        _ = try await sendMessage(threadID: HostScopedThreadID.format(environmentID: target.environmentId, threadID: chatID),
                                  text: text, attachments: attachments, configuration: nil)
    }

    public func goatBotStopTurn(botID: String, chatID: String) async throws {
        let target = try confirmedBot(botID, thread: chatID)
        _ = try await stopThreadRun(threadID: HostScopedThreadID.format(environmentID: target.environmentId, threadID: chatID))
    }

    public func goatBotOpenChat(botID: String) async throws -> GoatBotChat {
        let env = try liveBotEnvironmentID(botID: botID)
        _ = try requireOperableBotSettingsEnvironment(env, message: "Permission required to open a bot chat tab.")
        let rawBotID = HostScopedThreadID.rawThreadID(from: botID)
        _ = try confirmedBot(botID, thread: nil)
        let params: [String: Any] = [
            "botId": rawBotID,
            "action": ["op": "open"],
        ]
        let raw = try await performCanonicalRPC(
            environmentID: env,
            method: "bot_chat_tab",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        if let updatedBot = root?["bot"] as? [String: Any],
           (updatedBot["botId"] as? String) == rawBotID {
            frames.botSettings.upsertBotProfileObject(environmentID: env, botObject: updatedBot)
            notifyWorkspaceChanged()
        }
        guard let threadID = (root?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !threadID.isEmpty, !threadID.contains("::") else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a valid thread ID for the new bot chat tab.")
        }
        let title = frames.liveThreads(environmentID: env)
            .first(where: { HostScopedThreadID.rawThreadID(from: $0.id) == threadID })?.title
            ?? ((root?["bot"] as? [String: Any])?["name"] as? String)
            ?? "New chat"
        return GoatBotChat(id: threadID, title: title)
    }

    public func goatBotCloseChat(botID: String, chatID: String) async throws {
        let trimmedChatID = chatID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedChatID.isEmpty, !trimmedChatID.contains("::") else {
            throw GoatCoreError.rpcFailure(message: "Invalid bot chat tab ID.")
        }
        let target = try confirmedBot(botID, thread: trimmedChatID)
        _ = try requireOperableBotSettingsEnvironment(target.environmentId, message: "Permission required to close a bot chat tab.")
        let rawBotID = HostScopedThreadID.rawThreadID(from: botID)
        let sessionThreadID = frames.botSettings.snapshot(for: target.environmentId).botsByID[rawBotID]
            .flatMap { LiveGoatCoreClientProjections.parseJSONObject($0)?["sessionThreadId"] as? String }
        if sessionThreadID == trimmedChatID {
            throw GoatCoreError.rpcFailure(message: "The bot's main session thread cannot be closed.")
        }
        let params: [String: Any] = [
            "botId": rawBotID,
            "action": ["op": "close", "threadId": trimmedChatID],
        ]
        let raw = try await performCanonicalRPC(
            environmentID: target.environmentId,
            method: "bot_chat_tab",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        if let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
           let updatedBot = root["bot"] as? [String: Any],
           (updatedBot["botId"] as? String) == rawBotID {
            frames.botSettings.upsertBotProfileObject(environmentID: target.environmentId, botObject: updatedBot)
            notifyWorkspaceChanged()
        }
    }

    func goatBotReopenChat(botID: String, chatID: String? = nil) async throws -> GoatBotChat {
        let env = try liveBotEnvironmentID(botID: botID)
        _ = try requireOperableBotSettingsEnvironment(env, message: "Permission required to reopen a bot chat tab.")
        let rawBotID = HostScopedThreadID.rawThreadID(from: botID)
        _ = try confirmedBot(botID, thread: nil)
        var action: [String: Any] = ["op": "reopen"]
        if let chatID {
            let trimmed = chatID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty, !trimmed.contains("::") else {
                throw GoatCoreError.rpcFailure(message: "Invalid bot chat tab ID.")
            }
            action["threadId"] = trimmed
        }
        let params: [String: Any] = ["botId": rawBotID, "action": action]
        let raw = try await performCanonicalRPC(
            environmentID: env,
            method: "bot_chat_tab",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        if let updatedBot = root?["bot"] as? [String: Any],
           (updatedBot["botId"] as? String) == rawBotID {
            frames.botSettings.upsertBotProfileObject(environmentID: env, botObject: updatedBot)
            notifyWorkspaceChanged()
        }
        guard let threadID = (root?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !threadID.isEmpty, !threadID.contains("::") else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a valid thread ID for the reopened bot chat tab.")
        }
        let title = frames.liveThreads(environmentID: env)
            .first(where: { HostScopedThreadID.rawThreadID(from: $0.id) == threadID })?.title
            ?? ((root?["bot"] as? [String: Any])?["name"] as? String)
            ?? threadID
        return GoatBotChat(id: threadID, title: title)
    }

    /// Decodes the session thread plus ALL open `chatTabs` in wire order with zero client-side cap.
    private static func decodeOpenChats(
        profile: [String: Any],
        sessionThreadID: String,
        botName: String,
        liveThreadsByRawID: [String: ThreadSummary]
    ) -> [GoatBotChat] {
        var chats: [GoatBotChat] = [GoatBotChat(id: sessionThreadID, title: botName)]
        var seen: Set<String> = [sessionThreadID]
        guard let rawTabs = profile["chatTabs"] as? [[String: Any]] else { return chats }
        for tab in rawTabs {
            if let closedAt = tab["closedAt"] as? String,
               !closedAt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                continue
            }
            guard let tabThread = (tab["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !tabThread.isEmpty,
                  !tabThread.contains("::"),
                  seen.insert(tabThread).inserted else { continue }
            let cardTitle = liveThreadsByRawID[tabThread]?.title.trimmingCharacters(in: .whitespacesAndNewlines)
            let resolvedTitle = (cardTitle?.isEmpty == false ? cardTitle : nil)
                ?? (tab["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                ?? botName
            chats.append(GoatBotChat(id: tabThread, title: resolvedTitle))
        }
        return chats
    }

    private static func openChatThreadIDs(profile: [String: Any], sessionThreadID: String) -> Set<String> {
        var ids: Set<String> = [sessionThreadID]
        if let rawTabs = profile["chatTabs"] as? [[String: Any]] {
            for tab in rawTabs {
                if let closedAt = tab["closedAt"] as? String,
                   !closedAt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    continue
                }
                if let tabThread = (tab["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                   !tabThread.isEmpty, !tabThread.contains("::") {
                    ids.insert(tabThread)
                }
            }
        }
        return ids
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
