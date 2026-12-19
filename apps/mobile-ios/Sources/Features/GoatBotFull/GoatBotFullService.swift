import Foundation

/// Host operations the native GOAT Bot chat and bot Home need. A later transport wave maps host payloads into these types;
/// this lane ships the protocol and the preview fixture behind it.
public protocol GoatBotFullServicing: Sendable {
    func listBots() async throws -> [GoatBotFullBot]
    func loadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot
    /// Live feed operations for one chat. Ending the consumer (task cancellation) terminates the stream.
    func chatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error>
    func send(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String) async throws
    func stopTurn(botID: String, chatID: String) async throws
    func resetSession(botID: String, chatID: String) async throws
    func resetBotMemory(botID: String) async throws
    func respondToApproval(botID: String, chatID: String, requestID: String, decision: GoatBotApprovalDecision) async throws
    func openChat(botID: String) async throws -> GoatBotChat
    func closeChat(botID: String, chatID: String) async throws
    func dismissBriefing(botID: String, briefingID: String) async throws
    func snoozeBriefingItem(botID: String, briefingID: String, causeKey: String, duration: GoatBotSnoozeDuration) async throws
    func muteBriefingItem(botID: String, briefingID: String, causeKey: String) async throws
    func loadHome(botID: String) async throws -> GoatBotHomeSnapshot
    func setRoutineEnabled(botID: String, routineID: String, enabled: Bool) async throws -> GoatBotRoutine
    func runRoutineNow(botID: String, routineID: String) async throws
}

// MARK: - Preview service

/// In-memory service over GoatBotFullFixtures for previews and the design renders. One stream continuation per chat,
/// finished when its consumer goes away.
public actor PreviewGoatBotFullService: GoatBotFullServicing {
    private var chats: [String: GoatBotChatSnapshot] = [:]
    private var homes: [String: GoatBotHomeSnapshot] = [:]
    private var continuations: [String: (id: Int, continuation: AsyncThrowingStream<GoatBotStreamEvent, any Error>.Continuation)] = [:]
    private var nextStreamID = 0
    private var nextChatNumber = 1

    public init() {}

    private static func key(_ botID: String, _ chatID: String) -> String { "\(botID)/\(chatID)" }

    private func snapshot(_ botID: String, _ chatID: String) -> GoatBotChatSnapshot {
        if let stored = chats[Self.key(botID, chatID)] { return stored }
        let fresh = GoatBotFullFixtures.chat(botID: botID, chatID: chatID)
        chats[Self.key(botID, chatID)] = fresh
        return fresh
    }

    private func home(_ botID: String) -> GoatBotHomeSnapshot {
        if let stored = homes[botID] { return stored }
        let fresh = GoatBotFullFixtures.home(botID: botID)
        homes[botID] = fresh
        return fresh
    }

    private func emit(_ botID: String, _ chatID: String, _ event: GoatBotStreamEvent) {
        continuations[Self.key(botID, chatID)]?.continuation.yield(event)
    }

    public func listBots() async throws -> [GoatBotFullBot] { GoatBotFullFixtures.bots }

    public func loadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot {
        snapshot(botID, chatID)
    }

    public nonisolated func chatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
        let (stream, continuation) = AsyncThrowingStream<GoatBotStreamEvent, any Error>.makeStream()
        let key = Self.key(botID, chatID)
        Task { await self.register(key, continuation) }
        return stream
    }

    /// Replaces the chat's stream; a finished stream later drops only its own slot, never its replacement.
    private func register(_ key: String, _ continuation: AsyncThrowingStream<GoatBotStreamEvent, any Error>.Continuation) {
        nextStreamID += 1
        let id = nextStreamID
        continuation.onTermination = { [weak self] _ in
            guard let self else { return }
            Task { await self.dropContinuation(key, id: id) }
        }
        let previous = continuations[key]
        continuations[key] = (id, continuation)
        previous?.continuation.finish()
    }

    private func dropContinuation(_ key: String, id: Int) {
        if continuations[key]?.id == id { continuations[key] = nil }
    }

    public func send(
        botID: String,
        chatID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        clientKey: String
    ) async throws {
        emit(botID, chatID, .delivery(rowID: clientKey, .sent))
        let reply = GoatBotChatRow(
            id: "reply-\(clientKey)",
            kind: .bot,
            text: "",
            createdAt: GoatBotFullFixtures.referenceDate,
            isStreaming: true
        )
        emit(botID, chatID, .insertRow(reply))
        emit(botID, chatID, .appendText(rowID: reply.id, offset: 0, text: "Got it"))
        emit(botID, chatID, .appendText(rowID: reply.id, offset: 6, text: " — working on it."))
        emit(botID, chatID, .finishRow(rowID: reply.id))
    }

    public func stopTurn(botID: String, chatID: String) async throws {
        emit(botID, chatID, .liveStatus(nil))
        emit(botID, chatID, .turnRunning(false))
    }

    public func resetSession(botID: String, chatID: String) async throws {}

    public func resetBotMemory(botID: String) async throws {}

    public func respondToApproval(
        botID: String,
        chatID: String,
        requestID: String,
        decision: GoatBotApprovalDecision
    ) async throws {
        let current = snapshot(botID, chatID)
        guard current.approvals.contains(where: { $0.requestID == requestID }) else {
            throw GoatBotServiceError.requestNoLongerOpen
        }
        let remaining = current.approvals.filter { $0.requestID != requestID }
        chats[Self.key(botID, chatID)] = GoatBotChatSnapshot(
            botID: botID,
            chatID: chatID,
            rows: current.rows,
            approvals: remaining,
            liveStatus: current.liveStatus,
            turnRunning: current.turnRunning,
            briefing: current.briefing
        )
        emit(botID, chatID, .approvals(remaining))
    }

    public func openChat(botID: String) async throws -> GoatBotChat {
        defer { nextChatNumber += 1 }
        return GoatBotChat(id: "chat-new-\(nextChatNumber)", title: "New chat")
    }

    public func closeChat(botID: String, chatID: String) async throws {
        chats[Self.key(botID, chatID)] = nil
    }

    public func dismissBriefing(botID: String, briefingID: String) async throws {}

    public func snoozeBriefingItem(
        botID: String,
        briefingID: String,
        causeKey: String,
        duration: GoatBotSnoozeDuration
    ) async throws {}

    public func muteBriefingItem(botID: String, briefingID: String, causeKey: String) async throws {}

    public func loadHome(botID: String) async throws -> GoatBotHomeSnapshot { home(botID) }

    public func setRoutineEnabled(botID: String, routineID: String, enabled: Bool) async throws -> GoatBotRoutine {
        let current = home(botID)
        guard let index = current.routines.firstIndex(where: { $0.id == routineID }) else {
            throw GoatBotServiceError.failed("Routine not found")
        }
        var routines = current.routines
        routines[index].enabled = enabled
        homes[botID] = GoatBotHomeSnapshot(
            botID: botID,
            machineLabel: current.machineLabel,
            routines: routines,
            channels: current.channels
        )
        return routines[index]
    }

    public func runRoutineNow(botID: String, routineID: String) async throws {}
}

