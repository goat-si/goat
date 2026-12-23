import Foundation

/// Answers to the requests only a person can finish, and the edit of a queued message. All of them go to the bot's own
/// computer, through the one that relays it when the bot lives behind a Hub.
extension LiveGoatCoreClient {
    public func goatBotAnswerPersonRequest(
        botID: String, chatID: String, requestID: String, answer: GoatBotPersonAnswer
    ) async throws -> InboxHandoffHuman? {
        var payload: [String: Any] = ["threadId": chatID, "requestId": requestID]
        var method = "resolve_request", fallbackLocation: String?
        switch answer {
        case .declineSecret(let kind):
            method = "answer_secret_request"
            payload["answer"] = try Self.encodeThreadSecretRequestAnswer(submission: InboxSecretSubmission(declined: true), expectedKind: kind)
        case .takeOver(let location):
            method = "handoff_take_over"
            fallbackLocation = location
        case .complete: payload["outcome"] = "accept"
        case .cancel: payload["outcome"] = "cancel"
        case .resend: payload["outcome"] = ThreadResendOutcome.resend.rawValue
        case .drop: payload["outcome"] = ThreadResendOutcome.dropped.rawValue
        }
        let raw = try await sendToBotChat(botID: botID, chatID: chatID, method: method, payload: payload)
        return fallbackLocation.map { Self.parseHandoffHuman(rawJSON: raw, fallbackLocation: $0) }
    }

    /// The host changes the words only. The message keeps its files and its place in the queue.
    public func goatBotEditQueued(botID: String, chatID: String, inputID: String, text: String) async throws {
        let target = try confirmedBotTarget(botID, thread: chatID)
        let wireText = ComposerContextSerializer.prepareForSend(
            text: GoatBotThreadLinks.namingOtherMachines(text, botMachineID: target.botEnvironmentID), currentEnvironmentID: target.botEnvironmentID
        ).text
        var payload: [String: Any] = ["threadId": chatID, "inputId": inputID, "text": wireText]
        // The host refuses the edit when the queue has moved past what this phone last heard.
        let revision = [target.botEnvironmentID, target.transportEnvironmentID].lazy.compactMap {
            self.frames.threadList.lifecycleRecord(forScopedID: HostScopedThreadID.format(environmentID: $0, threadID: chatID))?.queueRevision
        }.first
        if let revision { payload["expectedQueueRevision"] = revision }
        _ = try await sendToBotChat(botID: botID, chatID: chatID, method: "edit_queued", payload: payload)
    }

    private func sendToBotChat(botID: String, chatID: String, method: String, payload: [String: Any]) async throws -> String? {
        let target = try confirmedBotTarget(botID, thread: chatID)
        var payload = payload
        if let machine = target.remoteMachine?.wireObject { payload["machine"] = machine }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: method,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload), clientRequestID: UUID().uuidString
        )
        notifyThreadChanged(environmentID: target.transportEnvironmentID, rawThreadID: chatID)
        return raw
    }
}

extension MobileBotForwarding {
    public func goatBotAnswerPersonRequest(
        botID: String, chatID: String, requestID: String, answer: GoatBotPersonAnswer
    ) async throws -> InboxHandoffHuman? {
        try await mobileLiveClient(self).goatBotAnswerPersonRequest(botID: botID, chatID: chatID, requestID: requestID, answer: answer)
    }

    public func goatBotEditQueued(botID: String, chatID: String, inputID: String, text: String) async throws {
        try await mobileLiveClient(self).goatBotEditQueued(botID: botID, chatID: chatID, inputID: inputID, text: text)
    }
}
