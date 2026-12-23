import Foundation

public protocol GoatBotChatTabRenaming: Sendable {
    func renameChatTab(botID: String, chatID: String, title: String) async throws
}

extension LiveGoatCoreClient {
    public func goatBotRenameChatTab(botID: String, chatID: String, title: String) async throws {
        let trimmedChatID = chatID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedChatID.isEmpty, !trimmedChatID.contains("::") else {
            throw GoatCoreError.rpcFailure(message: "Invalid bot chat tab ID.")
        }
        let cleanTitle = GoatBotChatTabRename.normalizedTitle(title)
        guard GoatBotChatTabRename.validation(for: cleanTitle) == .valid else {
            throw GoatCoreError.rpcFailure(message: "Chat title must be between 1 and 200 characters.")
        }
        let target = try confirmedBotTarget(botID, thread: trimmedChatID)
        _ = try requireOperableBotSettingsEnvironment(
            target.transportEnvironmentID,
            message: "Permission required to rename a bot chat tab."
        )
        var params: [String: Any] = GoatBotChatTabRename.rpcParameters(threadID: target.threadID, title: cleanTitle)
        if let machine = target.remoteMachine?.wireObject { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "rename_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        notifyThreadChanged(environmentID: target.transportEnvironmentID, rawThreadID: target.threadID)
    }
}

extension MobileBotForwarding {
    public func goatBotRenameChatTab(botID: String, chatID: String, title: String) async throws {
        try await mobileLiveClient(self).goatBotRenameChatTab(botID: botID, chatID: chatID, title: title)
    }
}
