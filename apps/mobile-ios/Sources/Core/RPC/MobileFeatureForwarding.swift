import Foundation

/// Cross the gate in the asynchronous operation, including when the client returns a stream.
protocol MobileBotForwarding: GoatCoreClientProtocol, GoatBotClientCalls {}
extension DeferredLiveGoatCoreClient: MobileBotForwarding {}
extension CutoverGatedGoatCoreClient: MobileBotForwarding {}

extension MobileBotForwarding {
    public func goatBotList() async throws -> [GoatBotFullBot] { try await mobileLiveClient(self).goatBotList() }
    public func goatBotLoadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot { try await mobileLiveClient(self).goatBotLoadChat(botID: botID, chatID: chatID) }
    public func goatBotLoadOlderChat(botID: String, chatID: String, before: UInt64) async throws -> GoatBotChatSnapshot { try await mobileLiveClient(self).goatBotLoadOlderChat(botID: botID, chatID: chatID, before: before) }
    public func goatBotLoadOlderChat(botID: String, chatID: String, before: UInt64, limit: Int) async throws -> GoatBotChatSnapshot { try await mobileLiveClient(self).goatBotLoadOlderChat(botID: botID, chatID: chatID, before: before, limit: limit) }
    public func goatBotChatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    let live = try await mobileLiveClient(self)
                    for try await event in live.goatBotChatEvents(botID: botID, chatID: chatID) { continuation.yield(event) }
                    continuation.finish()
                } catch { continuation.finish(throwing: error) }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }
    public func goatBotSend(botID: String, chatID: String, text: String, attachments: [ComposerAttachmentItem], clientKey: String) async throws { try await mobileLiveClient(self).goatBotSend(botID: botID, chatID: chatID, text: text, attachments: attachments, clientKey: clientKey) }
    public func goatBotStopTurn(botID: String, chatID: String) async throws { try await mobileLiveClient(self).goatBotStopTurn(botID: botID, chatID: chatID) }
    public func goatBotResetSession(botID: String, chatID: String) async throws { try await mobileLiveClient(self).goatBotResetSession(botID: botID, chatID: chatID) }
    public func goatBotResetMemory(botID: String) async throws { try await mobileLiveClient(self).goatBotResetMemory(botID: botID) }
    public func goatBotRespondToApproval(botID: String, chatID: String, requestID: String, decision: GoatBotApprovalDecision) async throws { try await mobileLiveClient(self).goatBotRespondToApproval(botID: botID, chatID: chatID, requestID: requestID, decision: decision) }
    public func goatBotOpenChat(botID: String) async throws -> GoatBotChat { try await mobileLiveClient(self).goatBotOpenChat(botID: botID) }
    public func goatBotCloseChat(botID: String, chatID: String) async throws { try await mobileLiveClient(self).goatBotCloseChat(botID: botID, chatID: chatID) }
    public func goatBotDismissBriefing(botID: String, briefingID: String) async throws { try await mobileLiveClient(self).goatBotDismissBriefing(botID: botID, briefingID: briefingID) }
    public func goatBotSnoozeBriefingItem(botID: String, briefingID: String, causeKey: String, duration: GoatBotSnoozeDuration) async throws { try await mobileLiveClient(self).goatBotSnoozeBriefingItem(botID: botID, briefingID: briefingID, causeKey: causeKey, duration: duration) }
    public func goatBotMuteBriefingItem(botID: String, briefingID: String, causeKey: String) async throws { try await mobileLiveClient(self).goatBotMuteBriefingItem(botID: botID, briefingID: briefingID, causeKey: causeKey) }
    public func goatBotLoadHome(botID: String) async throws -> GoatBotHomeSnapshot { try await mobileLiveClient(self).goatBotLoadHome(botID: botID) }
    public func goatBotSetRoutineEnabled(botID: String, routineID: String, enabled: Bool) async throws -> GoatBotRoutine { try await mobileLiveClient(self).goatBotSetRoutineEnabled(botID: botID, routineID: routineID, enabled: enabled) }
    public func goatBotRunRoutineNow(botID: String, routineID: String) async throws { try await mobileLiveClient(self).goatBotRunRoutineNow(botID: botID, routineID: routineID) }
    public func goatBotUpsertCheckIn(botID: String, botThreadID: String, timeOfDay: String, weekdays: [Int]) async throws { try await mobileLiveClient(self).goatBotUpsertCheckIn(botID: botID, botThreadID: botThreadID, timeOfDay: timeOfDay, weekdays: weekdays) }
    public func goatBotDeleteRoutine(botID: String, routineID: String) async throws { try await mobileLiveClient(self).goatBotDeleteRoutine(botID: botID, routineID: routineID) }
    public func goatBotUpdateModel(botID: String, chatID: String, configuration: ComposerConfiguration) async throws -> GoatBotModelState { try await mobileLiveClient(self).goatBotUpdateModel(botID: botID, chatID: chatID, configuration: configuration) }
    public func goatBotLoadAvatar(environmentID: String, path: String) async throws -> Data { try await mobileLiveClient(self).goatBotLoadAvatar(environmentID: environmentID, path: path) }

    public func goatBotMarkBriefingRead(botID: String, briefingID: String) async throws {
        try await mobileLiveClient(self).goatBotMarkBriefingRead(botID: botID, briefingID: briefingID)
    }
}
