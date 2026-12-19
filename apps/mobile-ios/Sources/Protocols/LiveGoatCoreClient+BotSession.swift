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
        let bots: [GoatBotFullBot] = profiles.compactMap { profile in
            guard let raw = profile["botId"] as? String, !raw.isEmpty, !raw.contains("::"),
                  let thread = profile["sessionThreadId"] as? String, !thread.isEmpty, !thread.contains("::"),
                  profile["archivedAt"] == nil || profile["archivedAt"] is NSNull else { return nil }
            let name = profile["name"] as? String ?? raw
            return GoatBotFullBot(id: HostScopedThreadID.format(environmentID: env, threadID: raw),
                name: name, machineName: home.targets.first { $0.id == env }?.label ?? env,
                machineID: env, isConnected: true, chats: [GoatBotChat(id: thread, title: name)],
                chatTabsSupported: false, isMain: profile["role"] as? String == "main" || raw == "goat",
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
              let current = profile["sessionThreadId"] as? String, !current.isEmpty, !current.contains("::"),
              thread == nil || current == thread else {
            throw GoatCoreError.rpcFailure(message: "This bot is no longer available on that computer.")
        }
        _ = try requireConnectedBotSettingsEnvironment(env)
        let saved = goatBotSelection().botRef
        let matching = saved?.environmentId == env && saved?.threadId == current
        let project = frames.threadCardMetadata(environmentID: env, rawThreadID: current)?.projectID
            ?? (matching ? saved?.projectId : nil) ?? "goat2-folder:/"
        return SettingsGoatBotRef(environmentId: env, projectId: project, threadId: current)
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
}
