import Foundation

/// Build 17 RN-parity Bot Chat transport methods (`mark_read`, structured question answer/dismiss,
/// read-state resolution, and chat tab open/close/reopen extracted from `LiveGoatCoreClient+BotSession.swift`
/// so every Swift file stays comfortably under the 800-line ratchet).
extension LiveGoatCoreClient {
    struct BotChatReadState: Sendable {
        let lastVisitedAt: Date?
        let hasUnreadAtOpen: Bool
    }

    /// Resolves the chat's last-visited boundary before recording a visit, and records the latest
    /// observed `seq` from `pageJSON` so `mark_read` works for both local and remote Pool Hub chats.
    func resolveBotChatReadState(
        target: ConfirmedBotTarget,
        pageJSON: String?,
        rows: [GoatBotChatRow]
    ) -> BotChatReadState {
        let botScoped = HostScopedThreadID.format(environmentID: target.botEnvironmentID, threadID: target.threadID)
        let transportScoped = HostScopedThreadID.format(environmentID: target.transportEnvironmentID, threadID: target.threadID)

        let root = LiveGoatCoreClientProjections.parseJSONObject(pageJSON)
        let pageObj = (root?["page"] as? [String: Any]) ?? root
        let rawEntries = (pageObj?["lines"] as? [[String: Any]])
            ?? (pageObj?["items"] as? [[String: Any]])
            ?? (pageObj?["messages"] as? [[String: Any]])
            ?? []

        var observedMaxSeq: UInt64 = 0
        var explicitLastVisitedAt: Date?
        if let rawVisited = (pageObj?["lastVisitedAt"] as? String) ?? (root?["lastVisitedAt"] as? String) {
            explicitLastVisitedAt = RFC3339FastParser.parseDate(rawVisited)
        }
        for entry in rawEntries {
            if let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"]), seq > observedMaxSeq {
                observedMaxSeq = seq
            }
            if ((entry["type"] as? String) ?? "").lowercased() == "checkpoint",
               let fold = entry["fold"] as? [String: Any],
               let rawVisited = fold["lastVisitedAt"] as? String,
               let parsed = RFC3339FastParser.parseDate(rawVisited) {
                explicitLastVisitedAt = parsed
            }
        }
        if observedMaxSeq > 0 {
            lock.withLock {
                if observedMaxSeq > (maxSeqByScopedThread[botScoped] ?? 0) {
                    maxSeqByScopedThread[botScoped] = observedMaxSeq
                }
                if observedMaxSeq > (maxSeqByScopedThread[transportScoped] ?? 0) {
                    maxSeqByScopedThread[transportScoped] = observedMaxSeq
                }
            }
        }

        if let explicitLastVisitedAt {
            let newestBotAt = rows.last(where: \.isBotMessage)?.createdAt
            let hasUnread = newestBotAt.map {
                $0.timeIntervalSinceReferenceDate > explicitLastVisitedAt.timeIntervalSinceReferenceDate
            } ?? false
            return BotChatReadState(lastVisitedAt: explicitLastVisitedAt, hasUnreadAtOpen: hasUnread)
        }

        let (records, localVisitedByScoped) = frames.threadList.allLifecycleRecordsAndLocalVisitedMs()
        let record = records[botScoped] ?? records[transportScoped]
        let localVisitedMs = localVisitedByScoped[botScoped] ?? localVisitedByScoped[transportScoped]
        let localStoreRead = GoatBotLocalReadStore.shared.lastRead(for: botScoped)

        if let record {
            if let localVisitedMs, localVisitedMs >= record.updatedAtMs {
                let date = Date(timeIntervalSince1970: Double(localVisitedMs) / 1000.0)
                return BotChatReadState(lastVisitedAt: date, hasUnreadAtOpen: false)
            }
            if record.unread {
                if let localVisitedMs {
                    return BotChatReadState(
                        lastVisitedAt: Date(timeIntervalSince1970: Double(localVisitedMs) / 1000.0),
                        hasUnreadAtOpen: true
                    )
                }
                if let localStoreRead {
                    return BotChatReadState(lastVisitedAt: localStoreRead, hasUnreadAtOpen: true)
                }
                if let latestUserMs = record.latestUserMessageAtMs, latestUserMs > 0 {
                    return BotChatReadState(
                        lastVisitedAt: Date(timeIntervalSince1970: Double(latestUserMs) / 1000.0),
                        hasUnreadAtOpen: true
                    )
                }
                // Match RN `shellProjection.ts:342-354`: place `lastVisitedAt` 1ms before the earliest
                // unread marker so opening an unread bot chat surfaces the `"New"` divider.
                var earliestMs = record.updatedAtMs
                for candidate in [record.wokeAtMs, record.needsYouAtMs, record.latestRunCompletedAtMs] {
                    if let candidate, candidate > 0, candidate < earliestMs {
                        earliestMs = candidate
                    }
                }
                if earliestMs > 0 {
                    return BotChatReadState(
                        lastVisitedAt: Date(timeIntervalSince1970: Double(earliestMs - 1) / 1000.0),
                        hasUnreadAtOpen: true
                    )
                }
                return BotChatReadState(lastVisitedAt: nil, hasUnreadAtOpen: true)
            }
            if record.updatedAtMs > 0 {
                return BotChatReadState(
                    lastVisitedAt: Date(timeIntervalSince1970: Double(record.updatedAtMs) / 1000.0),
                    hasUnreadAtOpen: false
                )
            }
        }

        if let localStoreRead {
            let newestBotAt = rows.last(where: \.isBotMessage)?.createdAt
            let hasUnread = newestBotAt.map {
                $0.timeIntervalSinceReferenceDate > localStoreRead.timeIntervalSinceReferenceDate
            } ?? false
            return BotChatReadState(lastVisitedAt: localStoreRead, hasUnreadAtOpen: hasUnread)
        }
        return BotChatReadState(lastVisitedAt: nil, hasUnreadAtOpen: false)
    }

    /// Persists `visit` / `mark_read` for a bot chat on its owning host (local or remote Pool Hub).
    public func goatBotMarkRead(botID: String, chatID: String, visitedAt: Date?) async throws {
        let botScoped = HostScopedThreadID.format(environmentID: try liveBotEnvironmentID(botID: botID), threadID: chatID)
        let target: ConfirmedBotTarget
        do {
            target = try confirmedBotTarget(botID, thread: chatID)
        } catch {
            // No computer answers for the bot now. The read waits for the one that sent the card.
            guard let held = heldReadTarget(scopedID: botScoped) else { throw error }
            if let visitedAt { GoatBotLocalReadStore.shared.recordRead(for: botScoped, at: visitedAt) }
            return try await queueReads([held], threadIDs: [botScoped: chatID]).send(visitedAt ?? Date())
        }
        if let visitedAt {
            GoatBotLocalReadStore.shared.recordRead(for: botScoped, at: visitedAt)
        }
        if let machine = target.remoteMachine {
            let cardSeq = frames.threadList.lifecycleRecord(forScopedID: botScoped)?.appliedSeq
            let cachedMaxSeq = lock.withLock {
                maxSeqByScopedThread[botScoped] ?? maxSeqByScopedThread[
                    HostScopedThreadID.format(environmentID: target.transportEnvironmentID, threadID: chatID)
                ]
            }
            let observedSeq = max(cardSeq ?? 0, cachedMaxSeq ?? 0)
            guard observedSeq > 0 else { return }
            guard frames.threadList.hostStatus(for: target.transportEnvironmentID).remoteMarkRead else {
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Update the paired GOAT 2 host to perform this action on threads running on another machine."))
            }
            // A computer that is away gets it when it is back.
            let read = ThreadReadTarget(
                scopedID: botScoped, environmentID: target.transportEnvironmentID, rawThreadID: chatID,
                machine: .init(nodeID: machine.nodeID, name: machine.name), sequence: observedSeq,
                hostTimeMs: heldReadTarget(scopedID: botScoped)?.hostTimeMs
            )
            try await queueReads([read], threadIDs: [botScoped: chatID]).send(visitedAt ?? Date())
            return
        }
        try await markThreadRead(threadID: botScoped, visitedAt: visitedAt)
    }

    /// Submits structured single-select, multi-select, or custom-text answers for a pending bot chat question
    /// via canonical `ClientFrame::ResolveRequest` (`resolve_request`).
    public func goatBotAnswerQuestion(
        botID: String,
        chatID: String,
        requestID: String,
        answers: [String: ThreadUserInputAnswer]
    ) async throws {
        guard !answers.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Enter an answer before submitting.")
        }
        let target = try confirmedBotTarget(botID, thread: chatID)
        var payload: [String: Any] = [
            "threadId": chatID,
            "requestId": requestID,
        ]
        if let machine = target.remoteMachine?.wireObject {
            payload["machine"] = machine
        }
        if answers.count == 1, let (questionID, value) = answers.first, questionID == "goat2:decision:text" {
            let trimmed: String
            switch value {
            case .text(let v): trimmed = v.trimmingCharacters(in: .whitespacesAndNewlines)
            case .choices(let vs): trimmed = vs.first?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            }
            guard !trimmed.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Enter an answer before submitting.")
            }
            // Rust `resolve.rs:265-284`: typed decision answer MUST send `outcome: "answered"` and `text`
            // with NO `optionId` and NO `answers`.
            payload["outcome"] = "answered"
            payload["text"] = trimmed
        } else if answers.count == 1, let (questionID, value) = answers.first, questionID == "goat2:decision" {
            let optionID: String
            switch value {
            case .text(let v): optionID = v.trimmingCharacters(in: .whitespacesAndNewlines)
            case .choices(let vs): optionID = vs.first?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            }
            guard !optionID.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Decision answer requires a non-empty option.")
            }
            // Rust `resolve.rs:286-291`: offered decision option sends `outcome: "decided"` + `optionId`.
            payload["outcome"] = "decided"
            payload["optionId"] = optionID
        } else {
            var wireAnswers: [String: Any] = [:]
            for (questionID, answer) in answers {
                switch answer {
                case .text(let value):
                    wireAnswers[questionID] = value
                case .choices(let values):
                    wireAnswers[questionID] = values
                }
            }
            payload["outcome"] = "answered"
            payload["answers"] = wireAnswers
        }
        let clientReqID = UUID().uuidString
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "resolve_request",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: clientReqID
        )
        notifyThreadChanged(environmentID: target.transportEnvironmentID, rawThreadID: chatID)
    }

    /// Dismisses a dismissible bot chat question (`resolve_request` `outcome: "cancel"`).
    public func goatBotDismissQuestion(botID: String, chatID: String, requestID: String) async throws {
        let target = try confirmedBotTarget(botID, thread: chatID)
        var payload: [String: Any] = [
            "threadId": chatID,
            "requestId": requestID,
            "outcome": "cancel",
        ]
        if let machine = target.remoteMachine?.wireObject {
            payload["machine"] = machine
        }
        let clientReqID = UUID().uuidString
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "resolve_request",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: clientReqID
        )
        notifyThreadChanged(environmentID: target.transportEnvironmentID, rawThreadID: chatID)
    }

    // MARK: - Bot Chat Tabs (extracted from LiveGoatCoreClient+BotSession.swift for < 800 line cap)

    public func goatBotOpenChat(botID: String) async throws -> GoatBotChat {
        let target = try confirmedBotTarget(botID, thread: nil)
        _ = try requireOperableBotSettingsEnvironment(target.transportEnvironmentID, message: "Permission required to open a bot chat tab.")
        let reqID = UUID().uuidString
        let paramsJSON = try frames.botSettings.sessionStore.buildBotChatTabParamsJSON(
            reqID: reqID, clientRequestID: reqID, botID: target.rawBotID, op: "open",
            threadID: nil, sessionThreadID: nil,
            machine: target.remoteMachine?.wireObject,
            expectedPoolOwner: target.remoteMachine != nil ? target.expectedPoolOwner : nil
        )
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: "bot_chat_tab", paramsJSON: paramsJSON, clientRequestID: reqID
        )
        if let raw {
            _ = frames.botSettings.sessionStore.applyBotChatTabResponseJSON(
                environmentID: target.transportEnvironmentID, rawResponseJSON: raw, nowMs: Int64(Date().timeIntervalSince1970 * 1_000)
            )
        }
        applyUpdatedBotProfile(fromRawJSON: raw, target: target)
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        guard let threadID = (root?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !threadID.isEmpty, !threadID.contains("::") else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a valid thread ID for the new bot chat tab.")
        }
        let title = BotL10n.ownTitle(frames.liveThreads(environmentID: target.botEnvironmentID)
            .first(where: { HostScopedThreadID.rawThreadID(from: $0.id) == threadID })?.title)
            ?? ((root?["bot"] as? [String: Any])?["name"] as? String)
            ?? BotL10n.newChat(GoatL10n.activeLocale)
        return GoatBotChat(id: threadID, title: title)
    }

    public func goatBotCloseChat(botID: String, chatID: String) async throws {
        let trimmedChatID = chatID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedChatID.isEmpty, !trimmedChatID.contains("::") else {
            throw GoatCoreError.rpcFailure(message: "Invalid bot chat tab ID.")
        }
        let target = try confirmedBotTarget(botID, thread: trimmedChatID)
        _ = try requireOperableBotSettingsEnvironment(target.transportEnvironmentID, message: "Permission required to close a bot chat tab.")
        let reqID = UUID().uuidString
        let paramsJSON = try frames.botSettings.sessionStore.buildBotChatTabParamsJSON(
            reqID: reqID, clientRequestID: reqID, botID: target.rawBotID, op: "close",
            threadID: trimmedChatID, sessionThreadID: target.sessionThreadID,
            machine: target.remoteMachine?.wireObject,
            expectedPoolOwner: target.remoteMachine != nil ? target.expectedPoolOwner : nil
        )
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: "bot_chat_tab", paramsJSON: paramsJSON, clientRequestID: reqID
        )
        if let raw {
            _ = frames.botSettings.sessionStore.applyBotChatTabResponseJSON(
                environmentID: target.transportEnvironmentID, rawResponseJSON: raw, nowMs: Int64(Date().timeIntervalSince1970 * 1_000)
            )
        }
        applyUpdatedBotProfile(fromRawJSON: raw, target: target)
    }

    public func goatBotReopenChat(botID: String, chatID: String?) async throws -> GoatBotChat {
        let target = try confirmedBotTarget(botID, thread: nil)
        _ = try requireOperableBotSettingsEnvironment(target.transportEnvironmentID, message: "Permission required to reopen a bot chat tab.")
        let trimmed: String?
        if let chatID {
            let t = chatID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !t.isEmpty, !t.contains("::") else { throw GoatCoreError.rpcFailure(message: "Invalid bot chat tab ID.") }
            trimmed = t
        } else {
            trimmed = nil
        }
        let reqID = UUID().uuidString
        let paramsJSON = try frames.botSettings.sessionStore.buildBotChatTabParamsJSON(
            reqID: reqID, clientRequestID: reqID, botID: target.rawBotID, op: "reopen",
            threadID: trimmed, sessionThreadID: nil,
            machine: target.remoteMachine?.wireObject,
            expectedPoolOwner: target.remoteMachine != nil ? target.expectedPoolOwner : nil
        )
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: "bot_chat_tab", paramsJSON: paramsJSON, clientRequestID: reqID
        )
        if let raw {
            _ = frames.botSettings.sessionStore.applyBotChatTabResponseJSON(
                environmentID: target.transportEnvironmentID, rawResponseJSON: raw, nowMs: Int64(Date().timeIntervalSince1970 * 1_000)
            )
        }
        applyUpdatedBotProfile(fromRawJSON: raw, target: target)
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        guard let threadID = (root?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !threadID.isEmpty, !threadID.contains("::") else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a valid thread ID for the reopened bot chat tab.")
        }
        let title = BotL10n.ownTitle(frames.liveThreads(environmentID: target.botEnvironmentID)
            .first(where: { HostScopedThreadID.rawThreadID(from: $0.id) == threadID })?.title)
            ?? ((root?["bot"] as? [String: Any])?["name"] as? String)
            ?? BotL10n.newChat(GoatL10n.activeLocale)
        return GoatBotChat(id: threadID, title: title)
    }
}

/// Shipping-app forwarding (`P0-1`): `CutoverGatedGoatCoreClient` and `DeferredLiveGoatCoreClient` both
/// conform to `MobileBotForwarding`. Extending it here (inside Bots ownership) ensures `goatBotMarkRead`,
/// `goatBotAnswerQuestion`, and `goatBotDismissQuestion` reach `LiveGoatCoreClient` instead of falling
/// back to `GoatBotClientCalls` defaults.
extension MobileBotForwarding {
    public func goatBotSend(
        botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String, mode: String?
    ) async throws {
        try await mobileLiveClient(self).goatBotSend(
            botID: botID, chatID: chatID, text: text, attachments: attachments, clientKey: clientKey, mode: mode
        )
    }
    public func goatBotSend(
        botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String, mode: String?, quote: GoatQuotedMessage?
    ) async throws {
        try await mobileLiveClient(self).goatBotSend(
            botID: botID, chatID: chatID, text: text, attachments: attachments, clientKey: clientKey, mode: mode, quote: quote
        )
    }
    public func goatBotCanReach(botID: String, chatID: String) async -> Bool {
        guard let live = try? await mobileLiveClient(self) else { return false }
        return await live.goatBotCanReach(botID: botID, chatID: chatID)
    }
    public func goatBotSteerQueued(botID: String, chatID: String, inputID: String) async throws {
        try await mobileLiveClient(self).goatBotSteerQueued(botID: botID, chatID: chatID, inputID: inputID)
    }
    public func goatBotCancelQueued(botID: String, chatID: String, inputID: String) async throws {
        try await mobileLiveClient(self).goatBotCancelQueued(botID: botID, chatID: chatID, inputID: inputID)
    }
    public func goatBotIsSyncing(machineID: String?) -> Bool {
        unwrapReadySyncLiveBotClient(self)?.goatBotIsSyncing(machineID: machineID) ?? false
    }
    public func goatBotReopenChat(botID: String, chatID: String?) async throws -> GoatBotChat {
        try await mobileLiveClient(self).goatBotReopenChat(botID: botID, chatID: chatID)
    }

    public func goatBotMarkRead(botID: String, chatID: String, visitedAt: Date?) async throws {
        try await mobileLiveClient(self).goatBotMarkRead(botID: botID, chatID: chatID, visitedAt: visitedAt)
    }

    public func goatBotAnswerQuestion(
        botID: String,
        chatID: String,
        requestID: String,
        answers: [String: ThreadUserInputAnswer]
    ) async throws {
        try await mobileLiveClient(self).goatBotAnswerQuestion(
            botID: botID,
            chatID: chatID,
            requestID: requestID,
            answers: answers
        )
    }

    public func goatBotDismissQuestion(botID: String, chatID: String, requestID: String) async throws {
        try await mobileLiveClient(self).goatBotDismissQuestion(
            botID: botID,
            chatID: chatID,
            requestID: requestID
        )
    }
}
