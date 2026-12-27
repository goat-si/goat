import Foundation

// Which connection a bot chat runs on. A new one means that the chat's computer is back, so nothing waits any longer.

extension LiveGoatCoreClient {
    /// The socket this chat is read through, also when a Hub relays it. Nil while its computer cannot be asked.
    public func goatBotConnectionID(botID: String, chatID: String) -> String? {
        guard let target = try? confirmedBotTarget(botID, thread: chatID) else { return nil }
        if let node = target.remoteMachine?.nodeID, frames.catalog.fleetPeer(nodeID: node)?.isOnline == false { return nil }
        return lock.withLock { socketIDByEnv[target.transportEnvironmentID] }
    }
}

extension MobileBotForwarding {
    public func goatBotConnectionID(botID: String, chatID: String) -> String? {
        unwrapReadySyncLiveBotClient(self)?.goatBotConnectionID(botID: botID, chatID: chatID)
    }
}

extension GoatBotFullViewModel {
    /// The connection to the chat's computer as it is now.
    func currentConnection() -> String? {
        guard let bot, let chatID else { return nil }
        return service.connectionID(botID: canonicalServiceBotID(for: bot), chatID: chatID)
    }

    /// Whether the chat got another connection than the one a load or a stream started on.
    func isBackCheck(startedOn connection: String?) -> (@Sendable () -> Bool)? {
        guard let bot, let chatID else { return nil }
        let service = service, botID = canonicalServiceBotID(for: bot)
        return {
            guard let now = service.connectionID(botID: botID, chatID: chatID) else { return false }
            return now != connection
        }
    }

    /// Tells the chat's pictures about a new connection, for as long as the chat is open.
    func followConnection() {
        noteAttachmentConnection()
        guard connectionTask == nil else { return }
        let changes = GoatBotWorkspaceChanges()
        connectionTask = Task { [weak self] in
            defer { withExtendedLifetime(changes) {} }
            for await _ in changes.stream {
                guard !Task.isCancelled else { return }
                self?.noteAttachmentConnection()
                // Changes can come many times a second.
                try? await Task.sleep(for: .milliseconds(500))
            }
        }
    }

    private func noteAttachmentConnection() {
        // Until the computer said what this phone may read, a picture could only fail.
        guard hostAttachmentLoader != nil, let id = currentConnection(), id != attachmentConnection else { return }
        attachmentConnection = id
    }
}
